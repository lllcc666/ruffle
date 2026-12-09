use crate::cli::OpenUrlMode;
use crate::custom_event::RuffleEvent;
use crate::gui::dialogs::message_dialog::MessageDialogConfiguration;
use crate::gui::{DialogDescriptor, FilePicker, LocalizableText};
use crate::preferences::GlobalPreferences;
use anyhow::{Error, Result, anyhow};
use chrono::{DateTime, Utc};
use egui_winit::clipboard::Clipboard;
use fontdb::{FaceInfo, Family};
use rfd::{
    AsyncFileDialog, FileHandle, MessageButtons, MessageDialog, MessageDialogResult, MessageLevel,
};
use ruffle_core::backend::ui::{
    DialogResultFuture, FileDialogResult, FileDialogSelection, FileFilter, FontDefinition,
    FullscreenError, LanguageIdentifier, MouseCursor, MultiDialogResultFuture,
    MultiFileDialogResult, ProcessMemoryStats, UiBackend,
};
use ruffle_core::font::{FontAtlases, FontFileData, FontQuery};
use std::fs::File;
use std::path::Path;
use std::rc::Rc;
use std::str::FromStr;
use std::sync::Arc;
use tokio::io::AsyncReadExt;
use url::Url;
use winit::event_loop::EventLoopProxy;
use winit::raw_window_handle::HasDisplayHandle;
use winit::window::{Fullscreen, Window};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceFontRenderer {
    Embedded,
    Freetype,
}

impl DeviceFontRenderer {
    pub fn as_str(self) -> &'static str {
        match self {
            DeviceFontRenderer::Embedded => "embedded",
            DeviceFontRenderer::Freetype => "freetype",
        }
    }
}

impl FromStr for DeviceFontRenderer {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "embedded" => Ok(DeviceFontRenderer::Embedded),
            "freetype" => Ok(DeviceFontRenderer::Freetype),
            _ => Err(()),
        }
    }
}

pub struct DesktopFileSelection {
    handle: FileHandle,
    md: Option<std::fs::Metadata>,
    contents: Vec<u8>,
}

impl DesktopFileSelection {
    /// Create a new [`DesktopFileSelection`] from a given file handle.
    pub async fn new(handle: FileHandle) -> Self {
        async fn read_file(path: &Path) -> (Option<std::fs::Metadata>, Vec<u8>) {
            let file = match tokio::fs::File::open(path).await {
                Ok(file) => file,
                Err(err) => {
                    let path = path.to_string_lossy();
                    tracing::error!("Error opening file {path}: {err}");
                    return (None, Vec::new());
                }
            };
            let metadata = match file.metadata().await {
                Ok(metadata) => Some(metadata),
                Err(err) => {
                    let path = path.to_string_lossy();
                    tracing::error!("Error reading metadata of file {path}: {err}");
                    None
                }
            };

            let mut contents = Vec::new();
            let mut file = file;
            if let Err(err) = file.read_to_end(&mut contents).await {
                contents.clear();
                let path = path.to_string_lossy();
                tracing::error!("Error reading file {path}: {err}");
            }
            (metadata, contents)
        }

        let (md, contents) = read_file(handle.path()).await;

        Self {
            handle,
            md,
            contents,
        }
    }
}

impl FileDialogSelection for DesktopFileSelection {
    fn creation_time(&self) -> Option<DateTime<Utc>> {
        self.md
            .as_ref()
            .and_then(|md| md.created().ok())
            .map(DateTime::<Utc>::from)
    }

    fn modification_time(&self) -> Option<DateTime<Utc>> {
        self.md
            .as_ref()
            .and_then(|md| md.modified().ok())
            .map(DateTime::<Utc>::from)
    }

    fn file_name(&self) -> String {
        self.handle.file_name()
    }

    fn size(&self) -> Option<u64> {
        self.md.as_ref().map(|md| md.len())
    }

    fn file_type(&self) -> Option<String> {
        self.handle
            .path()
            .extension()
            .and_then(|x| x.to_str())
            .map(|x| ".".to_owned() + x)
    }

    fn contents(&self) -> &[u8] {
        &self.contents
    }

    fn write_and_refresh(&mut self, data: &[u8]) {
        let _ = std::fs::write(self.handle.path(), data);
        self.md = std::fs::metadata(self.handle.path()).ok();
        self.contents = std::fs::read(self.handle.path()).unwrap_or_default();
    }
}

pub struct DesktopUiBackend {
    // It's important that `clipboard`` gets dropped before `window`, dropping
    // them the other way around causes a segfault inside `smithay_clipboard`.
    // See:
    // - https://github.com/emilk/egui/issues/7660
    // - https://github.com/emilk/egui/issues/7743
    clipboard: Clipboard,
    window: Arc<Window>,

    event_loop: EventLoopProxy<RuffleEvent>,
    cursor_visible: bool,
    dialog_title: &'static str,
    preferences: GlobalPreferences,
    preferred_cursor: MouseCursor,
    font_database: Rc<fontdb::Database>,
    file_picker: FilePicker,

    // It's non-trivial to invalidate all fonts and change the renderer, so
    // do not allow changing it in runtime.
    device_font_renderer: DeviceFontRenderer,

    // Shared atlas pages that every device font loaded by this backend packs
    // its glyphs into, instead of each font getting its own.
    font_atlases: FontAtlases,
}

impl DesktopUiBackend {
    pub fn new(
        window: Arc<Window>,
        event_loop: EventLoopProxy<RuffleEvent>,
        font_database: Rc<fontdb::Database>,
        preferences: GlobalPreferences,
        file_picker: FilePicker,
    ) -> Result<Self, Error> {
        // The window handle is only relevant to linux/wayland
        // If it fails it'll fallback to x11 or wlr-data-control
        let clipboard = Clipboard::new(window.display_handle().ok().map(|handle| handle.as_raw()));
        Ok(Self {
            window,
            event_loop,
            cursor_visible: true,
            // A host value can only reach this point after App validated its HWND.
            dialog_title: if cfg!(target_os = "windows")
                && std::env::var_os("MOLEHERO_PARENT_HWND").is_some()
            {
                "摩尔勇士"
            } else {
                "Ruffle"
            },
            clipboard,
            preferred_cursor: MouseCursor::Arrow,
            font_database,
            file_picker,
            device_font_renderer: preferences
                .device_font_renderer()
                .unwrap_or(DeviceFontRenderer::Embedded),
            preferences,
            font_atlases: FontAtlases::new(),
        })
    }

    fn show_open_dialog<F, O>(&self, filters: &[FileFilter], f: F) -> Option<O>
    where
        F: FnOnce(AsyncFileDialog) -> O,
    {
        let mut dialog = AsyncFileDialog::new();

        for filter in filters {
            let extensions = filter.extensions_for_dialog(cfg!(target_os = "macos"));
            dialog = dialog.add_filter(&filter.description, &extensions);
        }

        self.file_picker.show_dialog(dialog, f)
    }

    pub fn cursor(&self) -> egui::CursorIcon {
        if self.cursor_visible {
            match self.preferred_cursor {
                MouseCursor::Arrow => egui::CursorIcon::Default,
                MouseCursor::Hand => egui::CursorIcon::PointingHand,
                MouseCursor::IBeam => egui::CursorIcon::Text,
                MouseCursor::Grab => egui::CursorIcon::Grab,
            }
        } else {
            egui::CursorIcon::None
        }
    }
}

/// Insert `bytes` into a descending top-8 list in place, dropping the smallest.
///
/// Deliberately allocation-free: the walk stays lock-free, the array is fixed
/// size, and the insertion is a plain shift.
#[cfg(windows)]
fn insert_top_private_region(top: &mut [u64; 8], bytes: u64) {
    if bytes <= top[7] {
        return;
    }
    let mut index = 7;
    while index > 0 && top[index - 1] < bytes {
        top[index] = top[index - 1];
        index -= 1;
    }
    top[index] = bytes;
}

/// Convert the top-8 byte array to MiB, truncating.
#[cfg(windows)]
fn top_regions_mib(top: &[u64; 8]) -> [u32; 8] {
    let mut mib = [0u32; 8];
    for (slot, bytes) in mib.iter_mut().zip(top.iter()) {
        *slot = (*bytes / (1024 * 1024)).min(u64::from(u32::MAX)) as u32;
    }
    mib
}

/// Walk the process address space to split committed memory into `MEM_PRIVATE`,
/// `MEM_MAPPED`, `MEM_IMAGE` and private-region size classes.
///
/// Read-only, lock-free and allocation-free: it only calls `VirtualQuery`, which
/// does not touch any heap lock, and it runs once per 60 s memory sample.
#[cfg(windows)]
fn private_vm_breakdown() -> Option<ruffle_core::backend::ui::PrivateVmBreakdown> {
    use ruffle_core::backend::ui::PrivateVmBreakdown;

    const MEM_COMMIT: u32 = 0x1000;
    const MEM_PRIVATE: u32 = 0x2_0000;
    const MEM_MAPPED: u32 = 0x4_0000;
    const MEM_IMAGE: u32 = 0x100_0000;
    const ONE_MIB: usize = 1024 * 1024;

    /// `MEMORY_BASIC_INFORMATION`. The layout (including `PartitionId`) matches
    /// the current Win32 definition on x64: 8 + 8 + 4 + 2 (+2 pad) + 8 + 4 + 4 + 4.
    #[repr(C)]
    struct MemoryBasicInformation {
        _base_address: *mut std::ffi::c_void,
        _allocation_base: *mut std::ffi::c_void,
        _allocation_protect: u32,
        _partition_id: u16,
        region_size: usize,
        state: u32,
        _protect: u32,
        region_type: u32,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn VirtualQuery(
            address: *const std::ffi::c_void,
            buffer: *mut MemoryBasicInformation,
            length: usize,
        ) -> usize;
    }

    let mut breakdown = PrivateVmBreakdown::default();
    let mut top_private_regions = [0u64; 8];
    let mut address: usize = 0;
    loop {
        let mut info = std::mem::MaybeUninit::<MemoryBasicInformation>::zeroed();
        // SAFETY: `VirtualQuery` only writes into the buffer handed to it, bounded
        // by `length`, and never retains the pointer.
        let written = unsafe {
            VirtualQuery(
                address as *const std::ffi::c_void,
                info.as_mut_ptr(),
                std::mem::size_of::<MemoryBasicInformation>(),
            )
        };
        if written < std::mem::size_of::<MemoryBasicInformation>() {
            break;
        }
        // SAFETY: a full-size return means the whole structure was written.
        let info = unsafe { info.assume_init() };

        // `state` is a bit mask: a committed region may also carry the free
        // or reserve bit depending on the driver, so test the bit, not equality.
        if (info.state & MEM_COMMIT) != 0 {
            let size = info.region_size as u64;
            match info.region_type {
                MEM_PRIVATE => {
                    breakdown.private_commit_bytes =
                        breakdown.private_commit_bytes.saturating_add(size);
                    breakdown.private_region_count =
                        breakdown.private_region_count.saturating_add(1);
                    breakdown.top_private_region_bytes =
                        breakdown.top_private_region_bytes.max(size);
                    insert_top_private_region(&mut top_private_regions, size);
                    if info.region_size < ONE_MIB {
                        breakdown.small_private_bytes =
                            breakdown.small_private_bytes.saturating_add(size);
                    } else if info.region_size < 16 * ONE_MIB {
                        breakdown.mid_private_bytes =
                            breakdown.mid_private_bytes.saturating_add(size);
                    } else if info.region_size < 64 * ONE_MIB {
                        breakdown.large_private_bytes =
                            breakdown.large_private_bytes.saturating_add(size);
                        breakdown.large_private_region_count =
                            breakdown.large_private_region_count.saturating_add(1);
                    } else {
                        breakdown.huge_private_bytes =
                            breakdown.huge_private_bytes.saturating_add(size);
                        breakdown.huge_private_region_count =
                            breakdown.huge_private_region_count.saturating_add(1);
                    }
                }
                MEM_MAPPED => {
                    breakdown.mapped_commit_bytes =
                        breakdown.mapped_commit_bytes.saturating_add(size);
                }
                MEM_IMAGE => {
                    breakdown.image_commit_bytes =
                        breakdown.image_commit_bytes.saturating_add(size);
                }
                _ => {}
            }
        }

        // Regions never overlap, so stepping by the reported size is monotonic;
        // a zero size or address overflow ends the walk.
        let Some(next) = address.checked_add(info.region_size.max(1)) else {
            break;
        };
        if next <= address {
            break;
        }
        address = next;
    }

    breakdown.top_private_regions_mib = top_regions_mib(&top_private_regions);
    Some(breakdown)
}

#[cfg(not(windows))]
fn private_vm_breakdown() -> Option<ruffle_core::backend::ui::PrivateVmBreakdown> {
    None
}

impl UiBackend for DesktopUiBackend {
    fn process_memory_stats(&self) -> Option<ProcessMemoryStats> {
        let (private_bytes, working_set_bytes) = self.process_memory_bytes()?;
        let (rust_heap_live_bytes, rust_heap_peak_bytes) = crate::rust_heap_stats();
        Some(ProcessMemoryStats {
            private_bytes,
            working_set_bytes,
            rust_heap_live_bytes: Some(rust_heap_live_bytes),
            rust_heap_peak_bytes: Some(rust_heap_peak_bytes),
            rust_heap_size_buckets: Some(crate::rust_heap_buckets()),
            private_vm_breakdown: private_vm_breakdown(),
        })
    }

    #[cfg(windows)]
    fn process_memory_bytes(&self) -> Option<(u64, u64)> {
        use windows_sys::Win32::System::ProcessStatus::{
            K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
        };
        use windows_sys::Win32::System::Threading::GetCurrentProcess;

        let mut counters = PROCESS_MEMORY_COUNTERS_EX::default();
        counters.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
        // SAFETY: the current-process pseudo-handle is valid, and the EX structure
        // starts with the complete PROCESS_MEMORY_COUNTERS layout required by the API.
        let ok = unsafe {
            K32GetProcessMemoryInfo(
                GetCurrentProcess(),
                (&mut counters as *mut PROCESS_MEMORY_COUNTERS_EX).cast::<PROCESS_MEMORY_COUNTERS>(),
                counters.cb,
            )
        };
        (ok != 0).then_some((counters.PrivateUsage as u64, counters.WorkingSetSize as u64))
    }

    fn mouse_visible(&self) -> bool {
        self.cursor_visible
    }

    fn set_mouse_visible(&mut self, visible: bool) {
        self.cursor_visible = visible;
    }

    fn set_mouse_cursor(&mut self, cursor: MouseCursor) {
        self.preferred_cursor = cursor;
    }

    fn clipboard_content(&mut self) -> String {
        self.clipboard.get().unwrap_or_default()
    }

    fn set_clipboard_content(&mut self, content: String) {
        self.clipboard.set_text(content);
    }

    fn set_fullscreen(&mut self, is_full: bool) -> Result<(), FullscreenError> {
        self.window.set_fullscreen(if is_full {
            Some(Fullscreen::Borderless(None))
        } else {
            None
        });
        Ok(())
    }

    fn display_root_movie_download_failed_message(&self, _invalid_swf: bool, _fetch_error: String) {
        let _ = self
            .event_loop
            .send_event(RuffleEvent::OpenDialog(DialogDescriptor::ShowMessage(
                MessageDialogConfiguration::new(
                    LocalizableText::LocalizedText("message-dialog-root-movie-load-error-title"),
                    LocalizableText::LocalizedText(
                        "message-dialog-root-movie-load-error-description",
                    ),
                ),
            )));
    }

    fn message(&self, message: &str) {
        let _ = self
            .event_loop
            .send_event(RuffleEvent::OpenDialog(DialogDescriptor::ShowMessage(
                MessageDialogConfiguration::new(
                    LocalizableText::NonLocalizedText(self.dialog_title.into()),
                    LocalizableText::NonLocalizedText(message.to_string().into()),
                ),
            )));
    }

    fn display_unsupported_video(&self, url: Url) {
        if url.scheme() == "javascript" {
            tracing::warn!(
                "SWF tried to run a script on desktop, but javascript calls are not allowed"
            );
            return;
        }

        let open_url_mode = self.preferences.open_url_mode();
        if open_url_mode == OpenUrlMode::Confirm {
            let message = format!("The SWF file wants to open the website {url}");
            // TODO: Add a checkbox with a GUI toolkit
            let confirm = MessageDialog::new()
                .set_title("Open website?")
                .set_level(MessageLevel::Info)
                .set_description(message)
                .set_buttons(MessageButtons::OkCancel)
                .show()
                == MessageDialogResult::Ok;
            if !confirm {
                tracing::info!("SWF tried to open a website, but the user declined the request");
                return;
            }
        } else if open_url_mode == OpenUrlMode::Deny {
            tracing::warn!("SWF tried to open a website, but opening a website is not allowed");
            return;
        }

        // If the user confirmed or if in Allow mode, open the website

        // TODO: This opens local files in the browser while flash opens them
        // in the default program for the respective filetype.
        // This especially includes mailto links. Ruffle opens the browser which opens
        // the preferred program while flash opens the preferred program directly.

        match webbrowser::open(url.as_str()) {
            Ok(_output) => {}
            Err(e) => tracing::error!("Could not open URL {}: {}", url, e),
        };
    }

    fn load_device_font(&self, query: &FontQuery, register: &mut dyn FnMut(FontDefinition)) {
        let name = &query.name;
        let is_bold = query.is_bold;
        let is_italic = query.is_italic;
        let lowercase_name = query.lowercase_name.as_str();

        let weight = if is_bold {
            fontdb::Weight::BOLD
        } else {
            fontdb::Weight::NORMAL
        };
        let style = if is_italic {
            fontdb::Style::Italic
        } else {
            fontdb::Style::Normal
        };

        // fontdb's `query` is case-sensitive; resolve the canonical family name
        // case-insensitively (first match) and re-query so fontdb still selects
        // weight/style. Always resolving case-insensitively avoids order-dependent
        // picks when case-duplicate fonts are installed.
        let canonical = self.font_database.faces().find_map(|face| {
            face.families
                .iter()
                .find(|(fam, _)| fam.to_lowercase() == lowercase_name)
                .map(|(fam, _)| fam.clone())
        });
        let id = canonical.and_then(|canon| {
            if canon.as_str() != name.as_str() {
                tracing::info!("Device font \"{name}\" matched case-insensitively to \"{canon}\"");
            }
            let query = fontdb::Query {
                families: &[Family::Name(&canon)],
                weight,
                style,
                ..Default::default()
            };
            self.font_database.query(&query)
        });
        // Missing families must remain unresolved so layout can try the next
        // requested family before selecting its explicit default/CJK fallback.

        // It'd be nice if we can get the full list of candidates... Feature request?
        if let Some(id) = id
            && let Some(face) = self.font_database.face(id)
        {
            tracing::info!(
                "Loading device font \"{}\" for \"{name}\" (italic: {is_italic}, bold: {is_bold})",
                face.post_script_name
            );

            match load_fontdb_font(
                name.to_string(),
                is_bold,
                is_italic,
                face,
                self.device_font_renderer,
                &self.font_atlases,
            ) {
                Ok(font_definition) => register(font_definition),
                Err(error) => tracing::error!("Error loading font from fontdb: {error}"),
            }
        }
    }

    #[allow(unused_variables)]
    fn sort_device_fonts(
        &self,
        query: &FontQuery,
        register: &mut dyn FnMut(FontDefinition),
    ) -> Vec<FontQuery> {
        cfg_select! {
            all(unix, feature = "fontconfig") => {
                fontconfig::sort_device_fonts(query, register, self.device_font_renderer, &self.font_atlases)
                    .inspect_err(|err| tracing::error!("Cannot sort device fonts: {err}"))
                    .unwrap_or_default()
            }
            _ => Vec::new(),
        }
    }

    // Unused on desktop
    fn open_virtual_keyboard(&self) {}

    fn close_virtual_keyboard(&self) {}

    fn language(&self) -> LanguageIdentifier {
        self.preferences.language()
    }

    fn display_file_open_dialog(&mut self, filters: Vec<FileFilter>) -> Option<DialogResultFuture> {
        let result = self.show_open_dialog(&filters, |d| d.pick_file())?;

        Some(Box::pin(async move {
            Ok(if let Some(handle) = result.await {
                FileDialogResult::Selection(Box::new(DesktopFileSelection::new(handle).await))
            } else {
                FileDialogResult::Canceled
            })
        }))
    }

    fn display_file_open_dialog_multiple(
        &mut self,
        filters: Vec<FileFilter>,
    ) -> Option<MultiDialogResultFuture> {
        let result = self.show_open_dialog(&filters, |d| d.pick_files())?;

        Some(Box::pin(async move {
            Ok(if let Some(handles) = result.await {
                let selections = futures::future::join_all(handles.into_iter().map(|h| async {
                    Box::new(DesktopFileSelection::new(h).await) as Box<dyn FileDialogSelection>
                }))
                .await;

                MultiFileDialogResult::Selection(selections)
            } else {
                MultiFileDialogResult::Canceled
            })
        }))
    }

    fn display_file_save_dialog(
        &mut self,
        file_name: String,
        title: String,
    ) -> Option<DialogResultFuture> {
        // Select the location to save the file to
        let dialog = AsyncFileDialog::new()
            .set_title(&title)
            .set_file_name(&file_name);

        let result = self.file_picker.show_dialog(dialog, |d| d.save_file())?;

        Some(Box::pin(async move {
            Ok(if let Some(handle) = result.await {
                FileDialogResult::Selection(Box::new(DesktopFileSelection::new(handle).await))
            } else {
                FileDialogResult::Canceled
            })
        }))
    }

    fn close_file_dialog(&mut self) {}
}

fn load_font_from_file(
    path: &Path,
    name: String,
    index: u32,
    is_bold: bool,
    is_italic: bool,
    device_font_renderer: DeviceFontRenderer,
    #[allow(unused_variables)] atlases: &FontAtlases,
) -> Result<FontDefinition<'static>> {
    match device_font_renderer {
        #[cfg(all(target_os = "linux", feature = "freetype"))]
        DeviceFontRenderer::Freetype => {
            use ruffle_frontend_utils::backends::ui::FreetypeFontRenderer;

            Ok(FontDefinition::ExternalRenderer {
                name,
                is_bold,
                is_italic,
                font_renderer: Box::new(FreetypeFontRenderer::new(path, index, atlases)?),
            })
        }
        _ => {
            let file = File::open(path)
                .map_err(|e| anyhow!("Couldn't open font file at {path:?}: {e}"))?;

            // SAFETY: We have to assume that the font file won't change.
            // This assumption is realistic, as we're using system fonts only.
            // However, we never store other references to this data, and we reparse
            // the whole file each time we're accessing any font data.
            // Realistically, when the underlying file or memory region changes,
            // we can expect Ruffle to crash due to SIGBUS or errors when parsing.
            let mmap = unsafe { memmap2::Mmap::map(&file) };

            let mmap = mmap.map_err(|e| anyhow!("Failed to mmap font file at {path:?}: {e}"))?;
            let data = FontFileData::new(mmap);
            Ok(FontDefinition::FontFile {
                name,
                is_bold,
                is_italic,
                data,
                index,
            })
        }
    }
}

/// Keeps the style the content asked for rather than the style of the face fontdb happened
/// to settle on.
///
/// The core library looks a device font up again by the exact (name, bold, italic) it asked
/// for and only then gives up. Reporting the face's own weight here made that lookup miss for
/// every family without a bold face - the field log shows
/// `Unknown device font "宋体" (bold: true)` for SimSun, which ships a single regular face -
/// and text drawn with that font had no glyphs at all, the toolbar tooltips among it. Flash
/// synthesises bold and italic from the face it picked, which is what Ruffle does with the
/// font once it is registered under the style that was requested.
fn load_fontdb_font(
    name: String,
    is_bold: bool,
    is_italic: bool,
    face: &FaceInfo,
    device_font_renderer: DeviceFontRenderer,
    atlases: &FontAtlases,
) -> Result<FontDefinition<'static>> {

    match &face.source {
        fontdb::Source::File(path) => load_font_from_file(
            path,
            name,
            face.index,
            is_bold,
            is_italic,
            device_font_renderer,
            atlases,
        ),

        fontdb::Source::Binary(bin) | fontdb::Source::SharedFile(_, bin) => {
            Ok(FontDefinition::FontFile {
                name,
                is_bold,
                is_italic,
                data: FontFileData::new_shared(bin.clone()),
                index: face.index,
            })
        }
    }
}

#[cfg(all(unix, feature = "fontconfig"))]
mod fontconfig {
    use crate::backends::ui::{DeviceFontRenderer, load_font_from_file};
    use ruffle_core::backend::ui::FontDefinition;
    use ruffle_core::font::{FontAtlases, FontQuery};
    use std::path::Path;

    #[derive(Debug, thiserror::Error)]
    pub enum FontconfigError {
        #[error("Malformed font family")]
        MalformedFontFamily,
        #[error("Internal fontconfig error: {0}")]
        Internal(#[from] fontconfig::FontconfigError),
    }

    pub fn sort_device_fonts(
        query: &FontQuery,
        register: &mut dyn FnMut(FontDefinition),
        device_font_renderer: DeviceFontRenderer,
        atlases: &FontAtlases,
    ) -> Result<Vec<FontQuery>, FontconfigError> {
        use fontconfig::{FontFormat, Pattern};
        use std::sync::LazyLock;

        static FONTCONFIG: LazyLock<Option<fontconfig::Fontconfig>> =
            LazyLock::new(fontconfig::Fontconfig::new);

        let Some(fc) = FONTCONFIG.as_ref() else {
            return Ok(Vec::new());
        };

        let Ok(family) = std::ffi::CString::new(query.name.as_str()) else {
            return Err(FontconfigError::MalformedFontFamily);
        };

        let mut pattern: Pattern<'static> = Pattern::new(fc)?;

        pattern.add_string(fontconfig::FC_FAMILY, family.as_c_str())?;

        if query.is_bold {
            pattern.add_integer(fontconfig::FC_WEIGHT, fontconfig::FC_WEIGHT_BOLD)?;
        }
        if query.is_italic {
            pattern.add_integer(fontconfig::FC_SLANT, fontconfig::FC_SLANT_ITALIC)?;
        }

        let font_set = pattern.sort_fonts(fontconfig::UnicodeCoverage::Trim)?;

        let mut font_queries = Vec::new();
        for font in font_set.iter() {
            let is_ttf = font
                .format()
                .is_ok_and(|f| matches!(f, FontFormat::TrueType));
            if !is_ttf {
                if let Ok(name) = font.name() {
                    tracing::info!(
                        "Skipping font '{name}' because it's not a TTF (it doesn't have a name)"
                    );
                }
                continue;
            }

            let (
                Ok(name), //
                Ok(filename),
                Ok(index),
                Ok(weight),
                Ok(slant),
            ) = (
                font.name(),
                font.filename(),
                font.face_index(),
                font.weight(),
                font.slant(),
            )
            else {
                continue;
            };

            let Ok(index) = index.try_into() else {
                continue;
            };

            let is_bold = weight >= fontconfig::FC_WEIGHT_BOLD;
            let is_italic = slant >= fontconfig::FC_SLANT_ITALIC;

            match load_font_from_file(
                Path::new(filename),
                name.to_string(),
                index,
                is_bold,
                is_italic,
                device_font_renderer,
                atlases,
            ) {
                Ok(definition) => register(definition),
                Err(err) => {
                    tracing::error!("Error loading font from fontconfig: {err}");
                    continue;
                }
            }

            let query = FontQuery::new(query.font_type, name.to_string(), is_bold, is_italic);
            font_queries.push(query);
        }

        Ok(font_queries)
    }
}

#[cfg(all(test, windows))]
mod private_vm_tests {
    /// The breakdown is best-effort, but on Windows it must actually walk the
    /// address space: an empty result would silently disable the memory
    /// diagnostics instead of reporting them.
    #[test]
    fn private_vm_breakdown_reports_private_commit() {
        let breakdown = super::private_vm_breakdown().expect("VirtualQuery must succeed");

        assert!(breakdown.private_commit_bytes > 0);
        assert!(breakdown.private_region_count > 0);
        // Every private byte is counted in exactly one of the size classes.
        assert_eq!(
            breakdown.private_commit_bytes,
            breakdown.small_private_bytes
                + breakdown.mid_private_bytes
                + breakdown.large_private_bytes
                + breakdown.huge_private_bytes
        );
        // The 16-64 MiB and >=64 MiB classes are counted, not just summed.
        assert!(
            breakdown.large_private_region_count + breakdown.huge_private_region_count
                <= breakdown.private_region_count
        );
        // The top-8 list is descending and its head is the largest region.
        let top = breakdown.top_private_regions_mib;
        for window in top.windows(2) {
            assert!(window[0] >= window[1], "top regions must be descending");
        }
        assert_eq!(
            top[0],
            (breakdown.top_private_region_bytes / (1024 * 1024)) as u32
        );
    }

    #[test]
    fn top_regions_keep_the_eight_largest_in_descending_order() {
        let mut top = [0u64; 8];
        for bytes in [5u64, 1, 9, 3, 7, 2, 8, 4, 6] {
            super::insert_top_private_region(&mut top, bytes);
        }
        assert_eq!(top, [9, 8, 7, 6, 5, 4, 3, 2]);
        // Smaller than everything already listed: dropped.
        super::insert_top_private_region(&mut top, 1);
        assert_eq!(top, [9, 8, 7, 6, 5, 4, 3, 2]);
        // Larger than everything listed: becomes the new head.
        super::insert_top_private_region(&mut top, 10);
        assert_eq!(top, [10, 9, 8, 7, 6, 5, 4, 3]);
        // Equal to an existing entry is inserted before it (stable order).
        let mut ties = [0u64; 8];
        for bytes in [4u64, 4, 4, 4, 4, 4, 4, 4, 4] {
            super::insert_top_private_region(&mut ties, bytes);
        }
        assert_eq!(ties, [4; 8]);
    }

    #[test]
    fn top_regions_mib_truncates_and_handles_empty_input() {
        let mib = super::top_regions_mib(&[0, 1024 * 1024, 3 * 1024 * 1024 + 511, 64 * 1024 * 1024, 0, 0, 0, 0]);
        assert_eq!(mib, [0, 1, 3, 64, 0, 0, 0, 0]);
        assert_eq!(super::top_regions_mib(&[0; 8]), [0; 8]);
    }
}
