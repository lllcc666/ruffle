use super::dialogs::export_bundle_dialog::ExportBundleDialogConfiguration;
use super::{DialogDescriptor, FilePicker};
use crate::backends::DesktopUiBackend;
use crate::custom_event::RuffleEvent;
use crate::gui::movie::{MovieView, MovieViewRenderer};
use crate::gui::theme::ThemeController;
use crate::gui::{MENU_HEIGHT, RuffleGui};
use crate::player::{LaunchOptions, PlayerController};
use crate::preferences::GlobalPreferences;
use anyhow::anyhow;
use egui::{Context, FontData, FontDefinitions, ViewportId};
use fontdb::{Database, Family, Query, Source};
use ruffle_core::events::{ImeCursorArea, ImePurpose};
use ruffle_core::{Player, PlayerEvent};
use ruffle_frontend_utils::content::ContentDescriptor;
use ruffle_render_wgpu::backend::{
    WgpuRenderBackend, create_wgpu_instance, request_adapter_and_device,
};
use ruffle_render_wgpu::descriptors::Descriptors;
use ruffle_render_wgpu::utils::{format_list, get_backend_names};
use std::any::Any;
use std::fs::File;
use std::path::Path;
use std::sync::{Arc, MutexGuard};
use std::time::{Duration, Instant};
use url::Url;
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::event::WindowEvent;
use winit::event_loop::EventLoopProxy;
use winit::keyboard::{Key, NamedKey};
use winit::window::{ImePurpose as WinitImePurpose, Theme, Window};

const MAX_VALIDATION_RECOVERIES: u8 = 3;
const VALIDATION_RETRY_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Default)]
struct SurfaceRecovery {
    attempts: u8,
    retry_at: Option<Instant>,
    stopped: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum SurfaceRecoveryAction { Reconfigure, Skip, Stop }

impl SurfaceRecovery {
    fn can_acquire(&self, now: Instant, drawable: bool) -> bool {
        drawable && !self.stopped && self.retry_at.is_none_or(|retry| now >= retry)
    }

    fn on_validation(&mut self, now: Instant, drawable: bool) -> SurfaceRecoveryAction {
        if !drawable { return SurfaceRecoveryAction::Skip; }
        if self.stopped || self.attempts >= MAX_VALIDATION_RECOVERIES {
            self.stopped = true;
            self.retry_at = None;
            return SurfaceRecoveryAction::Stop;
        }
        self.attempts += 1;
        self.retry_at = Some(now + VALIDATION_RETRY_INTERVAL);
        SurfaceRecoveryAction::Reconfigure
    }

    // Once a validation recovery is pending, other acquisition failures
    // must not turn its scheduled retry into a tight redraw loop.
    fn defer_pending_retry(&mut self, now: Instant) {
        if self.retry_at.is_some() {
            self.retry_at = Some(now + VALIDATION_RETRY_INTERVAL);
        }
    }

    fn reset(&mut self) { *self = Self::default(); }
}

#[cfg(test)]
mod surface_recovery_tests {
    use super::{SurfaceRecovery, SurfaceRecoveryAction, MAX_VALIDATION_RECOVERIES, VALIDATION_RETRY_INTERVAL};
    use std::time::Instant;

    #[test]
    fn validation_retries_are_delayed_and_success_resets() {
        let now = Instant::now();
        let mut state = SurfaceRecovery::default();
        assert_eq!(state.on_validation(now, true), SurfaceRecoveryAction::Reconfigure);
        assert!(!state.can_acquire(now, true));
        assert!(state.can_acquire(now + VALIDATION_RETRY_INTERVAL, true));
        state.reset();
        assert!(state.can_acquire(now, true));
        assert_eq!(state.attempts, 0);
    }

    #[test]
    fn pending_retry_is_delayed_after_other_acquisition_errors() {
        let now = Instant::now();
        let mut state = SurfaceRecovery::default();
        assert_eq!(state.on_validation(now, true), SurfaceRecoveryAction::Reconfigure);
        let retry = now + VALIDATION_RETRY_INTERVAL;
        state.defer_pending_retry(retry);
        assert!(!state.can_acquire(retry, true));
        assert!(state.can_acquire(retry + VALIDATION_RETRY_INTERVAL, true));
        assert_eq!(state.attempts, 1);
    }

    #[test]
    fn repeated_validation_stops_after_bounded_attempts() {
        let now = Instant::now();
        let mut state = SurfaceRecovery::default();
        for _ in 0..MAX_VALIDATION_RECOVERIES {
            assert_eq!(state.on_validation(now, true), SurfaceRecoveryAction::Reconfigure);
        }
        assert_eq!(state.on_validation(now, true), SurfaceRecoveryAction::Stop);
        assert!(!state.can_acquire(now + VALIDATION_RETRY_INTERVAL, true));
        assert!(state.retry_at.is_none());
        state.reset();
        assert!(state.can_acquire(now, true));
    }

    #[test]
    fn zero_sized_window_is_not_reconfigured_or_retried() {
        let now = Instant::now();
        let mut state = SurfaceRecovery::default();
        assert!(!state.can_acquire(now, false));
        assert_eq!(state.on_validation(now, false), SurfaceRecoveryAction::Skip);
        assert_eq!(state.attempts, 0);
    }
}

/// Integration layer connecting wgpu+winit to egui.
pub struct GuiController {
    descriptors: Arc<Descriptors>,
    egui_winit: egui_winit::State,
    egui_renderer: egui_wgpu::Renderer,
    gui: RuffleGui,
    window: Arc<Window>,
    last_update: Instant,
    repaint_after: Duration,
    surface: wgpu::Surface<'static>,
    surface_format: wgpu::TextureFormat,
    surface_recovery: SurfaceRecovery,
    surface_drawable: bool,
    movie_view_renderer: Arc<MovieViewRenderer>,
    // Note that `window.get_inner_size` can change at any point on x11, even between two lines of code.
    // Use this instead.
    size: PhysicalSize<u32>,
    /// Host background memory mode: skip swapchain acquire/present (and
    /// egui rendering) for the hidden window. Offscreen movie rendering
    /// is unaffected and keeps running at the normal frame rate.
    background_present_suppressed: bool,
    /// If this is set, we should not render the main menu.
    no_gui: bool,
    theme_controller: ThemeController,
    #[cfg(feature = "tracy_images")]
    tracy_frame_captures: crate::tracy::FrameCapturesHolder,
}

impl GuiController {
    pub fn new(
        window: Arc<Window>,
        event_loop: EventLoopProxy<RuffleEvent>,
        preferences: GlobalPreferences,
        font_database: &Database,
        initial_movie_url: Option<Url>,
        no_gui: bool,
        embedded: bool,
    ) -> anyhow::Result<Self> {
        let ProbedWgpuBackend {
            instance,
            surface,
            adapter,
            device,
            queue,
            surface_format,
        } = probe_wgpu_backend(
            &window,
            preferences.graphics_backends().into(),
            graphics_backend_strict_from_env(),
            preferences.graphics_power_preference().into(),
        )?;
        let adapter_info = adapter.get_info();
        tracing::info!(
            "Using graphics API {} on {} (type: {:?})",
            adapter_info.backend.to_str(),
            adapter_info.name,
            adapter_info.device_type
        );
        tracing::info!("Using surface format {:?}", surface_format);
        let window_size = window.inner_size();
        let surface_drawable = window_size.width > 0 && window_size.height > 0;
        let size = PhysicalSize::new(window_size.width.max(1), window_size.height.max(1));
        surface.configure(
            &device,
            &wgpu::SurfaceConfiguration {
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                format: surface_format,
                color_space: wgpu::SurfaceColorSpace::Auto,
                width: size.width,
                height: size.height,
                present_mode: Default::default(),
                desired_maximum_frame_latency: 2,
                alpha_mode: Default::default(),
                view_formats: Default::default(),
            },
        );
        let descriptors = Descriptors::new(instance, adapter, device, queue);
        let egui_ctx = Context::default();
        // The rest of the desktop UI (menu bar offset, movie viewport, egui-wgpu
        // screen descriptor) assumes egui's pixels_per_point equals the window
        // scale factor, so egui's own UI zoom would break the layout.
        egui_ctx.options_mut(|o| o.zoom_with_keyboard = false);

        let theme_controller = futures::executor::block_on(ThemeController::new(
            window.clone(),
            preferences.clone(),
            egui_ctx.clone(),
        ));
        let mut egui_winit = egui_winit::State::new(
            egui_ctx,
            ViewportId::ROOT,
            window.as_ref(),
            None,
            None,
            None,
        );
        egui_winit.set_max_texture_side(descriptors.limits.max_texture_dimension_2d as usize);

        let movie_view_renderer = Arc::new(MovieViewRenderer::new(
            &descriptors.device,
            surface_format,
            window.fullscreen().is_none() && !no_gui,
            size.height,
            window.scale_factor(),
        ));
        let egui_renderer = egui_wgpu::Renderer::new(
            &descriptors.device,
            surface_format,
            egui_wgpu::RendererOptions {
                msaa_samples: 1,
                depth_stencil_format: None,
                dithering: false,
                predictable_texture_filtering: false,
            },
        );
        let descriptors = Arc::new(descriptors);
        let gui = RuffleGui::new(
            Arc::downgrade(&window),
            event_loop,
            initial_movie_url.map(|url| ContentDescriptor {
                url,
                root_content_path: None,
            }),
            LaunchOptions::from(&preferences),
            preferences.clone(),
            embedded,
        );
        let system_fonts = load_system_fonts(font_database, preferences.language());
        egui_winit.egui_ctx().set_fonts(system_fonts);

        egui_extras::install_image_loaders(egui_winit.egui_ctx());

        #[cfg(feature = "tracy_images")]
        let tracy_frame_captures = crate::tracy::FrameCapturesHolder::new(&descriptors.device);

        Ok(Self {
            descriptors,
            egui_winit,
            egui_renderer,
            gui,
            window,
            last_update: Instant::now(),
            repaint_after: Duration::ZERO,
            surface,
            surface_format,
            surface_recovery: SurfaceRecovery::default(),
            surface_drawable,
            movie_view_renderer,
            size,
            background_present_suppressed: false,
            no_gui,
            theme_controller,
            #[cfg(feature = "tracy_images")]
            tracy_frame_captures,
        })
    }

    pub fn set_theme(&self, theme: Theme) {
        self.theme_controller.set_theme(theme);
    }

    pub fn descriptors(&self) -> &Arc<Descriptors> {
        &self.descriptors
    }

    pub fn file_picker(&self) -> FilePicker {
        self.gui.dialogs.file_picker()
    }

    pub fn window(&self) -> &Arc<Window> {
        &self.window
    }

    pub fn resize(&mut self, size: PhysicalSize<u32>) {
        if size.width == 0 || size.height == 0 {
            self.surface_drawable = false;
            return;
        }
        let changed = !self.surface_drawable || self.size != size;
        self.surface_drawable = true;
        if !changed && (self.surface_recovery.retry_at.is_some() || self.surface_recovery.stopped) {
            return;
        }
        if changed {
            self.surface_recovery.reset();
        }
        self.size = size;
        self.reconfigure_surface();
    }

    /// Host background memory mode: suppress only swapchain present.

    /// Offscreen movie rendering continues at the normal frame rate, so
    /// returning to the foreground presents the already-current frame.
    pub fn set_background_memory_mode(&mut self, enabled: bool) {
        self.background_present_suppressed = enabled;
        if !enabled {
            self.repaint_after = Duration::ZERO;
        }
    }

    /// Next delayed validation retry, for event-loop wake scheduling.
    pub fn next_surface_retry(&self) -> Option<Instant> {
        if self.surface_drawable && !self.surface_recovery.stopped {
            self.surface_recovery.retry_at
        } else {
            None
        }
    }

    pub fn reconfigure_surface(&self) {
        self.surface.configure(
            &self.descriptors.device,
            &wgpu::SurfaceConfiguration {
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                format: self.surface_format,
                color_space: wgpu::SurfaceColorSpace::Auto,
                width: self.size.width,
                height: self.size.height,
                present_mode: Default::default(),
                desired_maximum_frame_latency: 2,
                alpha_mode: Default::default(),
                view_formats: Default::default(),
            },
        );
        self.movie_view_renderer.update_resolution(
            &self.descriptors,
            self.window.fullscreen().is_none() && !self.no_gui,
            self.size.height,
            self.window.scale_factor(),
        );
    }

    #[must_use]
    pub fn handle_event(&mut self, event: &WindowEvent) -> bool {
        if let WindowEvent::Resized(size) = &event {
            self.resize(*size);
        }

        if let WindowEvent::ThemeChanged(theme) = &event {
            self.set_theme(*theme);
        }

        if matches!(
            &event,
            WindowEvent::KeyboardInput {
                event: winit::event::KeyEvent {
                    logical_key: Key::Named(NamedKey::Tab),
                    ..
                },
                ..
            }
        ) {
            // Prevent egui from consuming the Tab key.
            return false;
        }

        let response = self.egui_winit.on_window_event(&self.window, event);
        if response.repaint {
            self.window.request_redraw();
        }
        response.consumed
    }

    pub fn close_movie(&mut self, player: &mut PlayerController) {
        player.destroy();
        self.gui.on_player_destroyed();
    }

    pub fn create_movie(
        &mut self,
        player: &mut PlayerController,
        opt: LaunchOptions,
        content_descriptor: ContentDescriptor,
    ) {
        tracing::info!("Opening {}", content_descriptor.describe());

        self.close_movie(player);
        let movie_view = MovieView::new(
            self.movie_view_renderer.clone(),
            &self.descriptors.device,
            self.size.width,
            self.size.height,
            #[cfg(feature = "tracy_images")]
            self.tracy_frame_captures.clone(),
        );
        player.create(&opt, &content_descriptor, movie_view);
        self.gui.on_player_created(
            opt,
            content_descriptor,
            player
                .get()
                .expect("Player must exist after being created."),
        );
    }

    pub fn height_offset(&self) -> f64 {
        if self.window.fullscreen().is_some() || self.no_gui {
            0.0
        } else {
            MENU_HEIGHT as f64 * self.window.scale_factor()
        }
    }

    pub fn window_to_movie_position(&self, position: PhysicalPosition<f64>) -> (f64, f64) {
        let x = position.x;
        let y = position.y - self.height_offset();
        (x, y)
    }

    pub fn movie_to_window_position(&self, x: f64, y: f64) -> PhysicalPosition<f64> {
        let y = y + self.height_offset();
        PhysicalPosition::new(x, y)
    }

    pub fn render(&mut self, mut player: Option<MutexGuard<Player>>) {
        if self.background_present_suppressed { return; }
        if !self.surface_recovery.can_acquire(Instant::now(), self.surface_drawable) { return; }
        let surface_texture = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(surface_texture) => surface_texture,
            wgpu::CurrentSurfaceTexture::Suboptimal(surface_texture) => {
                // The acquired texture is still usable - no reason to waste
                // this frame. The surface should ideally be reconfigured
                // before the next acquire; usually a resize event arrives and
                // does that, but not always (e.g. on a display transform
                // change) - we accept staying suboptimal in that case for now.
                surface_texture
            }
            state @ (wgpu::CurrentSurfaceTexture::Lost | wgpu::CurrentSurfaceTexture::Outdated) => {
                // Reconfigure the surface if lost or outdated.
                // Some sources suggest ignoring `Outdated` and waiting for the next frame,
                // but I suspect this advice is related explicitly to resizing,
                // because the future resize event will reconfigure the surface.
                // However, resizing is not the only possible reason for the surface
                // to become outdated (resolution / refresh rate change, some internal
                // platform-specific reasons, wgpu bugs?).
                // Testing on Vulkan shows that reconfiguring the surface works in that case.
                tracing::warn!("Surface became unavailable: {:?}, reconfiguring", state);
                self.surface_recovery.defer_pending_retry(Instant::now());
                self.reconfigure_surface();
                return;
            }
            wgpu::CurrentSurfaceTexture::Timeout => {
                // Acquiring the frame took too long (a full second, as of wgpu 29).
                // The best thing we can do is skip a frame and wait.
                tracing::warn!("Surface acquisition timed out, skipping a frame");
                self.surface_recovery.defer_pending_retry(Instant::now());
                return;
            }
            wgpu::CurrentSurfaceTexture::Occluded => {
                // The window is occluded (e.g. minimized or fully covered by
                // another window), so there is no point in drawing anything.
                // We normally don't even get here, as `WindowEvent::Occluded`
                // makes us skip rendering entirely - but the two can race, and
                // not every platform reports occlusion through winit.
                // Unlike `Timeout`, this returns immediately, so it would repeat
                // at the movie's frame rate: keep it quiet, it's not an error.
                tracing::trace!("Surface is occluded, skipping a frame");
                self.surface_recovery.defer_pending_retry(Instant::now());
                return;
            }
            wgpu::CurrentSurfaceTexture::Validation => {
                match self.surface_recovery.on_validation(Instant::now(), self.surface_drawable) {
                    SurfaceRecoveryAction::Reconfigure => {
                        tracing::warn!("Surface acquisition Validation: size={}x{} format={:?} usage=RENDER_ATTACHMENT present_mode=default frame_latency=2; reconfiguring (attempt {}/{})",
                            self.size.width, self.size.height, self.surface_format,
                            self.surface_recovery.attempts, MAX_VALIDATION_RECOVERIES);
                        self.reconfigure_surface();
                    }
                    SurfaceRecoveryAction::Stop => tracing::error!("Surface acquisition Validation remains unrecoverable after {} retries: size={}x{} format={:?}; suspending acquisition until resize",
                        MAX_VALIDATION_RECOVERIES, self.size.width, self.size.height, self.surface_format),
                    SurfaceRecoveryAction::Skip => {}
                }
                return;
            }
        };
        self.surface_recovery.reset();

        #[cfg(feature = "tracy_images")]
        if player.is_none() {
            self.tracy_frame_captures
                .set_target(&self.descriptors.device, None);
        }

        let raw_input = self.egui_winit.take_egui_input(&self.window);
        let show_menu = self.window.fullscreen().is_none() && !self.no_gui;
        let mut full_output = self.egui_winit.egui_ctx().run_ui(raw_input, |ui| {
            self.gui.update(
                self.egui_winit.egui_ctx(),
                ui,
                show_menu,
                player.as_deref_mut(),
                if show_menu {
                    MENU_HEIGHT as f64 * self.window.scale_factor()
                } else {
                    0.0
                },
            );
        });
        self.repaint_after = full_output
            .viewport_output
            .get(&ViewportId::ROOT)
            .expect("Root viewport must exist")
            .repaint_delay;

        // If we're not in a UI, tell egui which cursor we prefer to use instead
        if !self.egui_winit.egui_ctx().egui_wants_pointer_input()
            && let Some(player) = player.as_deref()
        {
            full_output.platform_output.cursor_icon =
                <dyn Any>::downcast_ref::<DesktopUiBackend>(player.ui())
                    .unwrap_or_else(|| panic!("UI Backend should be DesktopUiBackend"))
                    .cursor();
        }
        self.egui_winit
            .handle_platform_output(&self.window, full_output.platform_output);

        let clipped_primitives = self
            .egui_winit
            .egui_ctx()
            .tessellate(full_output.shapes, full_output.pixels_per_point);

        let scale_factor = self.window.scale_factor() as f32;
        let screen_descriptor = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [self.size.width, self.size.height],
            pixels_per_point: scale_factor,
        };

        let mut encoder =
            self.descriptors
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("egui encoder"),
                });

        for (id, image_deltas) in full_output.textures_delta.set.drain() {
            for image_delta in &image_deltas {
                self.egui_renderer.update_texture(
                    &self.descriptors.device,
                    &self.descriptors.queue,
                    id,
                    image_delta,
                );
            }
        }

        let mut command_buffers = self.egui_renderer.update_buffers(
            &self.descriptors.device,
            &self.descriptors.queue,
            &mut encoder,
            &clipped_primitives,
            &screen_descriptor,
        );

        // Debug tools draw over the movie and can modify it. While any of them
        // is open, show that right away, instead of waiting for the movie to
        // render on its own. This happens after updating the GUI, so that
        // the changes made in this pass are visible.
        //
        // TODO This does not match how Flash renders the movie, maybe put that
        //      behind a setting?
        if let Some(player) = player.as_deref_mut()
            && player.debug_ui().has_open_windows()
        {
            player.render();
        }

        let movie_view = if let Some(player) = player.as_deref_mut() {
            let renderer =
                <dyn Any>::downcast_ref::<WgpuRenderBackend<MovieView>>(player.renderer_mut())
                    .expect("Renderer must be correct type");
            Some(renderer.target())
        } else {
            None
        };

        {
            let surface_view = surface_texture.texture.create_view(&Default::default());

            let mut render_pass = encoder
                .begin_render_pass(&wgpu::RenderPassDescriptor {
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &surface_view,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: wgpu::StoreOp::Store,
                        },
                        depth_slice: None,
                    })],
                    label: Some("egui_render"),
                    ..Default::default()
                })
                .forget_lifetime();

            if let Some(movie_view) = movie_view {
                movie_view.render(&self.movie_view_renderer, &mut render_pass);
            }

            self.egui_renderer
                .render(&mut render_pass, &clipped_primitives, &screen_descriptor);

            #[cfg(feature = "tracy_images")]
            {
                drop(render_pass);
                self.tracy_frame_captures
                    .capture_frame(&self.descriptors.device, &mut encoder);
            }
        }

        command_buffers.push(encoder.finish());
        self.descriptors.queue.submit(command_buffers);

        // Free textures only after submitting the command buffer that may still
        // reference them.  Destroying a texture before its usage is submitted
        // causes a wgpu validation panic.
        for id in full_output.textures_delta.free.drain() {
            self.egui_renderer.free_texture(&id);
        }

        self.window.pre_present_notify();
        self.descriptors.queue.present(surface_texture);
        #[cfg(feature = "tracy")]
        tracing_tracy::client::frame_mark();
        #[cfg(feature = "tracy_images")]
        self.tracy_frame_captures.finish_frame();
    }

    pub fn show_context_menu(
        &mut self,
        menu: Vec<ruffle_core::ContextMenuItem>,
        close_event: PlayerEvent,
    ) {
        self.gui.show_context_menu(menu, close_event);
    }

    pub fn is_context_menu_visible(&self) -> bool {
        self.gui.is_context_menu_visible()
    }

    pub fn needs_render(&self) -> bool {
        if self.background_present_suppressed { return false; }
        let now = Instant::now();
        if !self.surface_recovery.can_acquire(now, self.surface_drawable) { return false; }
        self.surface_recovery.retry_at.is_some() || now.duration_since(self.last_update) >= self.repaint_after
    }

    pub fn show_open_dialog(&mut self) {
        self.gui.dialogs.open_file_advanced()
    }

    pub fn open_dialog(&mut self, dialog_event: DialogDescriptor) {
        self.gui.dialogs.open_dialog(dialog_event);
    }

    pub fn set_ime_allowed(&self, allowed: bool) {
        self.window.set_ime_allowed(allowed);
    }

    pub fn set_ime_purpose(&self, purpose: ImePurpose) {
        self.window.set_ime_purpose(match purpose {
            ImePurpose::Standard => WinitImePurpose::Normal,
            ImePurpose::Password => WinitImePurpose::Password,
        });
    }

    pub fn set_ime_cursor_area(&self, cursor_area: ImeCursorArea) {
        self.window.set_ime_cursor_area(
            self.movie_to_window_position(cursor_area.x, cursor_area.y),
            PhysicalSize::new(cursor_area.width, cursor_area.height),
        );
    }

    pub fn export_bundle(&mut self) {
        let Some(content_descriptor) = self.gui.dialogs.saved_content_descriptor() else {
            return;
        };

        let launch_options = self.gui.dialogs.saved_launch_options();
        let player_options = launch_options.player.clone();
        self.gui
            .dialogs
            .open_dialog(DialogDescriptor::ExportBundle(Box::new(
                ExportBundleDialogConfiguration::new(content_descriptor, player_options),
            )));
        self.gui.on_player_destroyed();
    }
}

/// Probe order for the automatic (--graphics default / auto) case.
///
/// Vulkan comes first: R7 measured it as the lowest-memory backend on Windows
/// (1.05-1.46 GiB less private memory and 461-611 MiB less working set than
/// DX12, with no quality loss). DX12 and GL stay behind it so a missing or
/// broken Vulkan ICD degrades instead of aborting startup.
#[cfg(windows)]
const PROBE_ORDER: [wgpu::Backends; 3] = [
    wgpu::Backends::VULKAN,
    wgpu::Backends::DX12,
    wgpu::Backends::GL,
];

#[cfg(target_vendor = "apple")]
const PROBE_ORDER: [wgpu::Backends; 2] = [wgpu::Backends::METAL, wgpu::Backends::GL];

#[cfg(all(not(windows), not(target_vendor = "apple")))]
const PROBE_ORDER: [wgpu::Backends; 2] = [wgpu::Backends::VULKAN, wgpu::Backends::GL];

/// Candidate backends for a preference, in the order they are probed.
///
/// A multi-backend preference (default / auto, i.e. wgpu::Backends::PRIMARY) is
/// reordered to PROBE_ORDER so Vulkan is attempted before DX12. A single
/// explicit backend keeps the first slot and, unless strict is set, is followed
/// by the platform's remaining backends as automatic fallbacks.
pub(crate) fn ordered_wgpu_backends(
    preferred: wgpu::Backends,
    strict: bool,
) -> Vec<wgpu::Backends> {
    let mut ordered: Vec<wgpu::Backends> = Vec::new();
    for backend in PROBE_ORDER {
        if preferred.contains(backend) && !ordered.contains(&backend) {
            ordered.push(backend);
        }
    }
    if ordered.is_empty() {
        // A backend this platform's order does not list (for example Metal
        // requested on Windows) still keeps the user's explicit choice first.
        ordered.extend(preferred.iter());
    }
    if !strict {
        for backend in PROBE_ORDER {
            if !ordered.contains(&backend) {
                ordered.push(backend);
            }
        }
    }
    ordered
}

/// MOLEHERO_GRAPHICS_STRICT=1 (or true) pins the probe to the requested backend,
/// so an A/B run fails loudly instead of silently falling back.
fn graphics_backend_strict_from_env() -> bool {
    match std::env::var("MOLEHERO_GRAPHICS_STRICT") {
        Ok(value) => matches!(value.trim().to_ascii_lowercase().as_str(), "1" | "true"),
        Err(_) => false,
    }
}

/// A backend that survived the whole startup probe.
struct ProbedWgpuBackend {
    instance: wgpu::Instance,
    surface: wgpu::Surface<'static>,
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
    surface_format: wgpu::TextureFormat,
}

/// Probes the candidate backends one at a time and returns the first that can
/// actually present. A broken Vulkan ICD therefore falls back to DX12/GL
/// instead of aborting inside create_surface or request_adapter_and_device.
fn probe_wgpu_backend(
    window: &Arc<Window>,
    preferred: wgpu::Backends,
    strict: bool,
    power_preference: wgpu::PowerPreference,
) -> anyhow::Result<ProbedWgpuBackend> {
    let candidates = ordered_wgpu_backends(preferred, strict);
    let mut failures: Vec<String> = Vec::new();
    let mut warned = false;

    for backend in candidates {
        let names = format_list(&get_backend_names(backend), "and");
        // Backends inside the preference stay "preferred" even when an earlier
        // one of the same preference failed; anything past it is a fallback.
        let is_preferred = preferred.contains(backend);
        if !is_preferred && !warned {
            warned = true;
            tracing::warn!(
                "Preferred backend(s) of {} not available; falling back to any",
                format_list(&get_backend_names(preferred), "or")
            );
        }
        match probe_wgpu_backend_once(window, backend, power_preference) {
            Ok(probed) => {
                if is_preferred {
                    tracing::info!("Using preferred backend {names}");
                } else {
                    tracing::info!("Using fallback backend {names}");
                }
                return Ok(probed);
            }
            Err(stage) => {
                tracing::warn!("Backend {names} unusable ({stage}); trying the next one");
                failures.push(format!("{names}: {stage}"));
            }
        }
    }

    let details = if failures.is_empty() {
        String::new()
    } else {
        format!(" ({})", failures.join("; "))
    };
    Err(anyhow!(
        "No compatible graphics backends of any kind were available{details}"
    ))
}

/// One backend attempt: every step is fallible and mapped to a stage label so
/// the caller can log exactly where the chain broke.
fn probe_wgpu_backend_once(
    window: &Arc<Window>,
    backend: wgpu::Backends,
    power_preference: wgpu::PowerPreference,
) -> Result<ProbedWgpuBackend, String> {
    // (1) Instance plus adapter enumeration. No surface or device is created for
    //     a backend the platform cannot even enumerate.
    let instance = try_wgpu_backend(backend, window.clone())
        .ok_or_else(|| "adapter enumeration found no adapters".to_string())?;

    // (2) Surface creation; a broken ICD can fail here.
    let surface = instance
        .create_surface(window.clone())
        .map_err(|error| format!("create_surface: {error}"))?;

    // (3) Adapter and device bound to that surface.
    let (adapter, device, queue) = futures::executor::block_on(request_adapter_and_device(
        backend,
        &instance,
        Some(&surface),
        power_preference,
    ))
    .map_err(|error| format!("request_adapter_and_device: {error}"))?;

    // (4) Surface formats. Never expect() here: an empty list is just another
    //     reason this backend cannot present.
    let supported_formats = surface.get_capabilities(&adapter).formats;
    let surface_format = preferred_surface_format(&supported_formats)
        .ok_or_else(|| "surface reported no supported formats".to_string())?;

    Ok(ProbedWgpuBackend {
        instance,
        surface,
        adapter,
        device,
        queue,
        surface_format,
    })
}

/// egui-compatible surface formats first, then whatever the surface reports.
fn preferred_surface_format(supported: &[wgpu::TextureFormat]) -> Option<wgpu::TextureFormat> {
    const PREFERRED: [wgpu::TextureFormat; 2] = [
        // by egui
        wgpu::TextureFormat::Rgba8Unorm,
        wgpu::TextureFormat::Bgra8Unorm,
    ];
    PREFERRED
        .iter()
        .find(|format| supported.contains(*format))
        .copied()
        .or_else(|| supported.first().copied())
}

/// Lightweight availability check: creates an instance and enumerates adapters,
/// but never a surface or a device. Kept for availability probes such as the
/// preferences dialog's backend list.
fn try_wgpu_backend(backend: wgpu::Backends, window: Arc<Window>) -> Option<wgpu::Instance> {
    let instance = create_wgpu_instance(
        backend,
        wgpu::BackendOptions::default(),
        Some(Box::new(window)),
    );
    if futures::executor::block_on(instance.enumerate_adapters(backend)).is_empty() {
        None
    } else {
        Some(instance)
    }
}

// Load fallback fonts
fn load_system_fonts(
    font_database: &Database,
    locale: unic_langid::LanguageIdentifier,
) -> egui::FontDefinitions {
    let mut fd: FontDefinitions = egui::FontDefinitions::default();

    let lang = locale.language.as_str();
    let is_ja = lang == "ja";
    let is_ko = lang == "ko";
    let is_zh = lang == "zh";
    let is_sc = is_zh && locale.to_string().as_str() == "zh-CN";
    let is_tc = is_zh && !is_sc;

    let mut queries: PrioritizedQueries = Vec::new();

    // The main font
    queries.push((1, vec![Family::SansSerif]));

    // Pan-CJK fonts
    queries.push((
        2,
        vec![
            Family::Name("Noto Sans CJK"),     // Open font
            Family::Name("Source Han Sans"),   // Open font, same as Noto Sans CJK
            Family::Name("WenQuanYi Zen Hei"), // Open font
            Family::Name("Arial Unicode MS"),  // MacOS
        ],
    ));

    // Korean
    queries.push((
        3 + if is_ko { 0 } else { 1 },
        vec![
            Family::Name("Noto Sans CJK KR"), // Open font
            Family::Name("Malgun Gothic"),    // Windows
        ],
    ));

    // Japanese
    queries.push((
        3 + if is_ja { 0 } else { 1 },
        vec![
            Family::Name("Noto Sans CJK JP"), // Open font
            Family::Name("MS UI Gothic"),     // Windows
        ],
    ));

    // Chinese Simplified
    queries.push((
        3 + if is_sc { 0 } else { 1 },
        vec![
            Family::Name("Noto Sans CJK SC"), // Open font
            Family::Name("Microsoft YaHei"),  // Windows
        ],
    ));

    // Chinese Traditional
    queries.push((
        3 + if is_tc { 0 } else { 1 },
        vec![
            Family::Name("Noto Sans CJK TC"),   // Open font
            Family::Name("Microsoft JhengHei"), // Windows
        ],
    ));

    // Hebrew
    queries.push((
        4,
        vec![
            Family::Name("Noto Sans Hebrew"), // Open font
            Family::Name("Tahoma"),           // Windows
        ],
    ));

    // Arabic
    queries.push((
        5,
        vec![
            Family::Name("Noto Sans Arabic"), // Open font
            Family::Name("Tahoma"),           // Windows
        ],
    ));

    // Thai
    queries.push((
        6,
        vec![
            Family::Name("Noto Sans Thai"), // Open font
            Family::Name("Tahoma"),         // Windows
        ],
    ));

    register_family(
        font_database,
        &mut fd,
        egui::FontFamily::Proportional,
        queries,
    );

    fd
}

type FamilyQuery<'a> = Vec<Family<'a>>;
type PrioritizedQueries<'a> = Vec<(usize, FamilyQuery<'a>)>;

fn register_family(
    font_database: &Database,
    fd: &mut FontDefinitions,
    family: egui::FontFamily,
    mut queries: PrioritizedQueries<'_>,
) {
    queries.sort_by_key(|(priority, _)| *priority);
    for (_, query) in queries {
        register_family_font(font_database, fd, family.clone(), &query);
    }
}

fn register_family_font(
    font_database: &Database,
    fd: &mut FontDefinitions,
    family: egui::FontFamily,
    query: &FamilyQuery<'_>,
) {
    let (name, fontdata) = match load_system_font(font_database, query) {
        Ok((name, fontdata)) => (name, fontdata),
        Err(e) => {
            tracing::warn!("Failed to register {query:?} as {family}: {e}");
            return;
        }
    };

    tracing::debug!("Registering font {name} as {family}");

    fd.font_data.insert(name.clone(), fontdata.into());
    fd.families.entry(family).or_default().push(name);
}

fn load_system_font(
    font_database: &Database,
    families: &Vec<Family<'_>>,
) -> anyhow::Result<(String, FontData)> {
    let system_unicode_fonts = Query {
        families,
        ..Query::default()
    };

    let id = font_database
        .query(&system_unicode_fonts)
        .ok_or(anyhow!("no unicode fonts found!"))?;
    let (name, src, index) = font_database
        .face(id)
        .map(|f| (f.post_script_name.clone(), f.source.clone(), f.index))
        .expect("id not found in font database");

    let mut fontdata = match src {
        Source::File(path) | Source::SharedFile(path, _) => {
            let data = mmap_system_font(&path)?;

            // egui accepts only static data, so we have to leak mmapped fonts.
            // This is acceptable, as we're doing it only once.
            let data = Box::leak(Box::new(data));

            egui::FontData::from_static(data)
        }
        Source::Binary(bin) => {
            let data = bin.as_ref().as_ref().to_vec();
            egui::FontData::from_owned(data)
        }
    };
    fontdata.index = index;

    Ok((name, fontdata))
}

fn mmap_system_font(path: &Path) -> anyhow::Result<memmap2::Mmap> {
    let file = File::open(path).map_err(|e| anyhow!("Couldn't open font file at {path:?}: {e}"))?;

    // SAFETY: We have to assume that the font file won't change.
    // This assumption is realistic, as we're using system fonts only.
    let mmap = unsafe { memmap2::Mmap::map(&file) };

    let mmap = mmap.map_err(|e| anyhow!("Failed to mmap font file at {path:?}: {e}"))?;
    Ok(mmap)
}

#[cfg(test)]
mod backend_probe_tests {
    use super::{ordered_wgpu_backends, preferred_surface_format};
    use wgpu::Backends;

    #[test]
    fn candidates_never_repeat_a_backend() {
        for preferred in [
            Backends::PRIMARY,
            Backends::all(),
            Backends::VULKAN,
            Backends::DX12,
            Backends::GL,
            Backends::empty(),
        ] {
            for strict in [false, true] {
                let ordered = ordered_wgpu_backends(preferred, strict);
                let mut unique = ordered.clone();
                unique.sort_by_key(|backend| backend.bits());
                unique.dedup();
                assert_eq!(unique.len(), ordered.len(), "duplicate in {ordered:?}");
                assert!(ordered.iter().all(|backend| !backend.is_empty()));
            }
        }
    }

    #[test]
    fn explicit_backend_is_probed_first() {
        for backend in [Backends::VULKAN, Backends::DX12, Backends::GL] {
            let ordered = ordered_wgpu_backends(backend, false);
            assert_eq!(ordered.first().copied(), Some(backend), "got {ordered:?}");
        }
    }

    #[test]
    fn strict_keeps_only_the_requested_backend() {
        for backend in [Backends::VULKAN, Backends::DX12, Backends::GL] {
            assert_eq!(ordered_wgpu_backends(backend, true), vec![backend]);
        }
    }

    #[cfg(windows)]
    #[test]
    fn auto_probes_vulkan_then_dx12_then_gl() {
        assert_eq!(
            ordered_wgpu_backends(Backends::PRIMARY, false),
            vec![Backends::VULKAN, Backends::DX12, Backends::GL]
        );
    }

    #[cfg(windows)]
    #[test]
    fn explicit_dx12_stays_first_and_keeps_fallbacks() {
        assert_eq!(
            ordered_wgpu_backends(Backends::DX12, false),
            vec![Backends::DX12, Backends::VULKAN, Backends::GL]
        );
        assert_eq!(
            ordered_wgpu_backends(Backends::DX12, true),
            vec![Backends::DX12]
        );
        // A strict multi-backend preference drops backends outside it.
        assert_eq!(
            ordered_wgpu_backends(Backends::PRIMARY, true),
            vec![Backends::VULKAN, Backends::DX12]
        );
    }

    #[test]
    fn surface_format_prefers_egui_formats_and_never_panics() {
        use wgpu::TextureFormat;
        assert_eq!(
            preferred_surface_format(&[TextureFormat::Bgra8Unorm, TextureFormat::Rgba8Unorm]),
            Some(TextureFormat::Rgba8Unorm)
        );
        assert_eq!(
            preferred_surface_format(&[TextureFormat::Rgba16Float, TextureFormat::Bgra8Unorm]),
            Some(TextureFormat::Bgra8Unorm)
        );
        assert_eq!(
            preferred_surface_format(&[TextureFormat::Rgb10a2Unorm]),
            Some(TextureFormat::Rgb10a2Unorm)
        );
        assert_eq!(preferred_surface_format(&[]), None);
    }
}
