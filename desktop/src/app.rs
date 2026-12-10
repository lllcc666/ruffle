use crate::custom_event::{OpenType, RuffleEvent};
use crate::gui::{GuiController, MENU_HEIGHT, MovieView};
use crate::player::{LaunchOptions, PlayerController};
use crate::preferences::GlobalPreferences;
use crate::util::{
    get_screen_size, gilrs_button_to_gamepad_button, winit_input_to_ruffle_key_descriptor,
    winit_to_ruffle_text_control,
};
use anyhow::Error;
use gilrs::{Event, EventType, Gilrs};
use ruffle_core::FloatDuration;
use ruffle_core::PlayerEvent;
use ruffle_core::events::{ImeEvent, ImeNotification, PlayerNotification};
use ruffle_core::swf::HeaderExt;
use ruffle_frontend_utils::content::ContentDescriptor;
use ruffle_render::backend::ViewportDimensions;
use ruffle_render_wgpu::backend::WgpuRenderBackend;
use ruffle_render_wgpu::target::{RegionCaptureCallback, SwapChainTarget};
use std::any::Any;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize, Size};
use winit::event::{ElementState, Ime, KeyEvent, Modifiers, StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, NamedKey};
use winit::window::{Fullscreen, Icon, WindowAttributes, WindowId};

// The desktop executable may be hosted inside the native MoleHero shell.
// No environment variable means an ordinary, unchanged desktop window.
#[cfg(target_os = "windows")]
fn molehero_parent_window() -> Option<winit::raw_window_handle::RawWindowHandle> {
    use std::num::NonZeroIsize;
    use winit::raw_window_handle::{RawWindowHandle, Win32WindowHandle};

    #[link(name = "user32")]
    unsafe extern "system" {
        fn IsWindow(hwnd: *mut std::ffi::c_void) -> i32;
    }

    let value = std::env::var("MOLEHERO_PARENT_HWND").ok()?.parse::<isize>().ok()?;
    let hwnd = NonZeroIsize::new(value)?;
    // The shell creates and owns this window, and waits for this process before
    // destroying it. Reject stale or malformed handles before passing to winit.
    if unsafe { IsWindow(hwnd.get() as *mut std::ffi::c_void) } == 0 {
        return None;
    }
    Some(RawWindowHandle::Win32(Win32WindowHandle::new(hwnd)))
}
#[cfg(target_os = "windows")]
const MOLEHERO_CAPTURE_RIGHT_STRIP: u32 = 0x8000 + 0x432;
#[cfg(target_os = "windows")]
const MOLEHERO_RIGHT_STRIP_CAPTURED: u32 = 0x8000 + 0x433;
#[cfg(target_os = "windows")]
const MOLEHERO_SET_BACKGROUND: u32 = 0x8000 + 0x434;
#[cfg(target_os = "windows")]
const MOLEHERO_BACKGROUND_APPLIED: u32 = 0x8000 + 0x435;

/// Whether the offscreen movie may render this pass. Background memory
/// mode never blocks this: the normal-rate loop keeps submitting frames
/// into the full-size MovieView so GPU pools drain via per-frame upkeep.
fn should_render_movie(minimized: bool, occluded: bool, needs_render: bool) -> bool {
    !minimized && !occluded && needs_render
}

/// Whether a hidden window may present to the swapchain. Background
/// memory mode suppresses only this present step.
fn should_request_present(background_memory_mode: bool, minimized: bool, occluded: bool) -> bool {
    !background_memory_mode && !minimized && !occluded
}

/// Delay between entering background and the one-shot working-set trim.
const BG_WS_TRIM_DELAY: Duration = Duration::from_secs(3);

fn ws_trim_due(now: Instant, trim_at: Option<Instant>) -> bool {
    trim_at.is_some_and(|at| now >= at)
}

/// Event-loop wake time from the normal frame deadline / surface retry.
fn next_wake_time(frame_time: Option<Instant>, retry: Option<Instant>) -> Option<Instant> {
    match (frame_time, retry) {
        (Some(frame), Some(retry)) => Some(frame.min(retry)),
        (frame, retry) => frame.or(retry),
    }
}

/// Trim this process's working set (Windows): `-1/-1` asks the OS to
/// release every page that can be paged out. Called once, 3 seconds
/// after entering host background (see `bg_ws_trim_at`), only if the
/// window is still backgrounded - never periodically.
#[cfg(target_os = "windows")]
fn trim_process_working_set() -> bool {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut std::ffi::c_void;
        fn SetProcessWorkingSetSizeEx(
            process: *mut std::ffi::c_void,
            minimum: usize,
            maximum: usize,
            flags: u32,
        ) -> i32;
    }
    unsafe { SetProcessWorkingSetSizeEx(GetCurrentProcess(), usize::MAX, usize::MAX, 0) != 0 }
}

#[cfg(not(target_os = "windows"))]
fn trim_process_working_set() -> bool {
    false
}

#[cfg(target_os = "windows")]
fn molehero_process_memory_bytes() -> Option<(u64, u64)> {
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut counters = PROCESS_MEMORY_COUNTERS_EX::default();
    counters.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
    let ok = unsafe {
        K32GetProcessMemoryInfo(
            GetCurrentProcess(),
            (&mut counters as *mut PROCESS_MEMORY_COUNTERS_EX).cast::<PROCESS_MEMORY_COUNTERS>(),
            counters.cb,
        )
    };
    (ok != 0).then_some((counters.PrivateUsage as u64, counters.WorkingSetSize as u64))
}

#[cfg(not(target_os = "windows"))]
fn molehero_process_memory_bytes() -> Option<(u64, u64)> {
    None
}


#[cfg(target_os = "windows")]
fn molehero_host_hwnd() -> Option<isize> {
    std::env::var("MOLEHERO_PARENT_HWND").ok()?.parse::<isize>().ok().filter(|v| *v != 0)
}

#[cfg(not(target_os = "windows"))]
fn molehero_host_hwnd() -> Option<isize> {
    None
}

#[cfg(target_os = "windows")]
fn molehero_post_right_strip_captured(host: isize, success: bool) {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn PostMessageW(hwnd: *mut std::ffi::c_void, msg: u32, wparam: usize, lparam: isize) -> i32;
        fn GetParent(hwnd: *mut std::ffi::c_void) -> *mut std::ffi::c_void;
    }
    unsafe {
        // MOLEHERO_PARENT_HWND is the viewport STATIC; the host main window
        // (its parent) owns the capture-result handler.
        let parent = GetParent(host as *mut std::ffi::c_void);
        let target = if parent.is_null() { host } else { parent as isize };
        PostMessageW(
            target as *mut std::ffi::c_void,
            MOLEHERO_RIGHT_STRIP_CAPTURED,
            std::process::id() as usize,
            if success { 1 } else { 0 },
        );
    }
}

/// Latched host-background requests that could not be delivered as user
/// events yet (event-loop proxy not filled, send failure, or window not
/// created yet). Encoded in a single atomic byte so the Win32 message
/// hook (window thread) can leave the latest request for `App` to
/// consume once `main_window` exists; latest write wins.
const PENDING_HOOK_BG_NONE: u8 = 0;
const PENDING_HOOK_BG_FOREGROUND: u8 = 1;
const PENDING_HOOK_BG_BACKGROUND: u8 = 2;

fn encode_pending_hook_bg(enabled: bool) -> u8 {
    if enabled {
        PENDING_HOOK_BG_BACKGROUND
    } else {
        PENDING_HOOK_BG_FOREGROUND
    }
}

fn decode_pending_hook_bg(value: u8) -> Option<bool> {
    match value {
        PENDING_HOOK_BG_FOREGROUND => Some(false),
        PENDING_HOOK_BG_BACKGROUND => Some(true),
        _ => None,
    }
}

fn store_pending_hook_bg(slot: &AtomicU8, enabled: bool) {
    slot.store(encode_pending_hook_bg(enabled), Ordering::SeqCst);
}

fn take_pending_hook_bg(slot: &AtomicU8) -> Option<bool> {
    decode_pending_hook_bg(slot.swap(PENDING_HOOK_BG_NONE, Ordering::SeqCst))
}

/// Merge the two startup latches: a successfully delivered user event is
/// newer than a hook-side latch left over from a failed send, so it wins.
fn resolve_pending_background(
    hook_pending: Option<bool>,
    event_pending: Option<bool>,
) -> Option<bool> {
    event_pending.or(hook_pending)
}

fn background_applied_lparam(applied: bool) -> isize {
    if applied { 1 } else { 0 }
}

/// Acknowledge an applied background-mode switch to the host main window,
/// mirroring `molehero_post_right_strip_captured`: the target is the
/// parent of the viewport STATIC (`MOLEHERO_PARENT_HWND`), with the
/// viewport itself as fallback. `wParam` carries this process's pid so
/// the host can map the receipt to its session unambiguously.
#[cfg(target_os = "windows")]
fn molehero_post_background_applied(host: isize, applied: bool) {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn PostMessageW(hwnd: *mut std::ffi::c_void, msg: u32, wparam: usize, lparam: isize) -> i32;
        fn GetParent(hwnd: *mut std::ffi::c_void) -> *mut std::ffi::c_void;
    }
    unsafe {
        let parent = GetParent(host as *mut std::ffi::c_void);
        let target = if parent.is_null() { host } else { parent as isize };
        PostMessageW(
            target as *mut std::ffi::c_void,
            MOLEHERO_BACKGROUND_APPLIED,
            std::process::id() as usize,
            background_applied_lparam(applied),
        );
    }
}

#[cfg(not(target_os = "windows"))]
fn molehero_post_background_applied(host: isize, applied: bool) {
    let _ = (host, background_applied_lparam(applied));
}

#[cfg(target_os = "windows")]
fn molehero_capture_callback(host: isize, path: std::path::PathBuf) -> RegionCaptureCallback {
    Box::new(move |result| {
        let mut ok = false;
        if let Some((w, h, rgba)) = result {
            if w > 0 && h > 0 && rgba.len() == (w as usize) * (h as usize) * 4 {
                let mut bytes = Vec::with_capacity(8 + rgba.len());
                bytes.extend_from_slice(&w.to_le_bytes());
                bytes.extend_from_slice(&h.to_le_bytes());
                bytes.extend_from_slice(&rgba);
                let tmp = std::path::PathBuf::from(format!("{}.tmp", path.display()));
                ok = std::fs::write(&tmp, &bytes).is_ok()
                    && (std::fs::rename(&tmp, &path).is_ok() || {
                        let _ = std::fs::remove_file(&path);
                        std::fs::rename(&tmp, &path).is_ok()
                    });
            }
        }
        molehero_post_right_strip_captured(host, ok);
    })
}

// An embedded child does not automatically own Win32 keyboard focus when
// clicked. Perform the focus transfer on the window's own event-loop thread.
#[cfg(target_os = "windows")]
fn focus_molehero_window(window: &winit::window::Window) {
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

    #[link(name = "user32")]
    unsafe extern "system" {
        fn SetFocus(hwnd: *mut std::ffi::c_void) -> *mut std::ffi::c_void;
    }

    if let Ok(window_handle) = window.window_handle()
        && let RawWindowHandle::Win32(handle) = window_handle.as_raw()
    {
        // The valid HWND belongs to this event-loop thread; Windows will send
        // focus notifications, and the original pointer event is still sent.
        unsafe { SetFocus(handle.hwnd.get() as *mut std::ffi::c_void); }
    }
}

struct MainWindow {
    preferences: GlobalPreferences,
    gui: GuiController,
    player: PlayerController,
    minimized: bool,
    /// Set from `WindowEvent::Occluded`, which winit only reports on macOS and X11
    /// (and on X11 only without a compositor). Always false elsewhere.
    occluded: bool,
    mouse_pos: PhysicalPosition<f64>,

    /// Whether `mouse_pos` changed since the last `MouseMove` sent to the player.
    /// Moves are coalesced, so that a movie with slow mouse handlers sees only
    /// the latest position instead of every move queued while it was busy.
    mouse_move_pending: bool,

    modifiers: Modifiers,
    min_window_size: LogicalSize<u32>,
    max_window_size: PhysicalSize<u32>,
    no_gui: bool,
    embedded: bool,
    preferred_width: Option<f64>,
    preferred_height: Option<f64>,
    start_fullscreen: bool,
    loaded: LoadingState,
    time: Instant,
    next_frame_time: Option<Instant>,
    /// Host background memory mode: the normal-rate loop keeps running
    /// and rendering offscreen; only swapchain present is suppressed and
    /// GPU idle bounds are tightened (see `set_background_memory_mode`).
    background_memory_mode: bool,
    /// Delayed one-shot working-set trim, only while staying backgrounded.
    bg_ws_trim_at: Option<Instant>,
    event_loop_proxy: EventLoopProxy<RuffleEvent>,
}

impl MainWindow {
    pub fn window_event(&mut self, event_loop: &ActiveEventLoop, event: WindowEvent) {
        #[cfg(target_os = "windows")]
        if self.embedded
            && matches!(
                &event,
                WindowEvent::MouseInput {
                    state: ElementState::Pressed,
                    button: winit::event::MouseButton::Left,
                    ..
                }
            )
        {
            focus_molehero_window(self.gui.window());
        }

        if matches!(event, WindowEvent::RedrawRequested) {
            // Don't render when nobody can see the result: while minimized, the
            // surface also keeps the size it had before, as `GuiController::resize`
            // refuses to reconfigure it to a zero size.
            if should_request_present(self.background_memory_mode, self.minimized, self.occluded) {
                self.gui.render(self.player.get());
            }

            // Important that we return here, or we'll get a feedback loop with egui
            // (winit says redraw, egui hears redraw and says redraw, we hear redraw and tell winit to redraw...)
            return;
        }

        if self.gui.handle_event(&event) {
            // Event consumed by GUI.
            return;
        }
        match event {
            WindowEvent::CloseRequested => {
                event_loop.exit();
            }
            WindowEvent::Resized(size) => {
                // How minimizing shows up on Windows; winit still has no
                // `WindowEvent::Minimize`. (`Window::is_minimized` does exist by
                // now, but it has to be polled, and it wouldn't tell us anything
                // new: macOS reports minimized windows as occluded instead, and
                // on Wayland it always returns `None`.)
                self.minimized = size.width == 0 && size.height == 0;

                if let Some(mut player) = self.player.get() {
                    let viewport_scale_factor = self.gui.window().scale_factor();
                    player.set_viewport_dimensions(ViewportDimensions {
                        width: size.width,
                        height: size.height.saturating_sub(self.gui.height_offset() as u32),
                        scale_factor: viewport_scale_factor,
                    });
                }
                self.gui.window().request_redraw();
                if matches!(self.loaded, LoadingState::WaitingForResize) {
                    self.loaded = LoadingState::Loaded;
                }
            }
            WindowEvent::Occluded(occluded) => {
                self.occluded = occluded;
                if !occluded {
                    // Nothing repaints us on its own if the movie is paused.
                    self.gui.window().request_redraw();
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                if self.gui.is_context_menu_visible() {
                    return;
                }

                // This is needed because some platforms (like macOS)
                // will fire this event at the same time as WindowEvent::MouseInput,
                // which may cause inaccurate behavior in the movie
                if position == self.mouse_pos {
                    return;
                }

                self.mouse_pos = position;

                // We can't handle mouse move here, doing so would put Ruffle in
                // a busy loop processing every queued CursorMoved event. Flash
                // Player does not queue mouse moves and instead skips them
                // if they happen when the movie is busy.
                self.mouse_move_pending = true;
            }
            WindowEvent::DroppedFile(file) => {
                if let Some(content_descriptor) = ContentDescriptor::new_local(&file, None) {
                    self.gui.create_movie(
                        &mut self.player,
                        LaunchOptions::from(&self.preferences),
                        content_descriptor,
                    );
                }
            }
            WindowEvent::Focused(true) => {
                self.handle_player_event(PlayerEvent::FocusGained);
            }
            WindowEvent::Focused(false) => {
                self.handle_player_event(PlayerEvent::FocusLost);
            }
            WindowEvent::MouseInput { button, state, .. } => {
                if self.gui.is_context_menu_visible() {
                    return;
                }

                use ruffle_core::events::MouseButton as RuffleMouseButton;
                use winit::event::MouseButton;
                let (x, y) = self.gui.window_to_movie_position(self.mouse_pos);
                let button = match button {
                    MouseButton::Left => RuffleMouseButton::Left,
                    MouseButton::Right => RuffleMouseButton::Right,
                    MouseButton::Middle => RuffleMouseButton::Middle,
                    _ => RuffleMouseButton::Unknown,
                };
                let event = match state {
                    // TODO We should get information about click index from the OS,
                    //   but winit does not support that yet.
                    ElementState::Pressed => PlayerEvent::MouseDown {
                        x,
                        y,
                        button,
                        index: None,
                    },
                    ElementState::Released => PlayerEvent::MouseUp { x, y, button },
                };
                let handled = self.handle_player_event(event);
                if !handled && state == ElementState::Pressed && button == RuffleMouseButton::Right
                {
                    // Show context menu.
                    if let Some(mut player) = self.player.get() {
                        let context_menu = player.prepare_context_menu();

                        // MouseUp event will be ignored when the context menu is shown,
                        // but it has to be dispatched when the menu closes.
                        let close_event = PlayerEvent::MouseUp {
                            x,
                            y,
                            button: RuffleMouseButton::Right,
                        };
                        self.gui.show_context_menu(context_menu, close_event);
                    }
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                if self.gui.is_context_menu_visible() {
                    return;
                }

                use ruffle_core::events::MouseWheelDelta;
                use winit::event::MouseScrollDelta;
                let delta = match delta {
                    MouseScrollDelta::LineDelta(_, dy) => MouseWheelDelta::Lines(dy.into()),
                    MouseScrollDelta::PixelDelta(pos) => MouseWheelDelta::Pixels(pos.y),
                };
                let event = PlayerEvent::MouseWheel { delta };
                self.handle_player_event(event);
            }
            WindowEvent::CursorEntered { .. } => {
                if let Some(mut player) = self.player.get() {
                    player.set_mouse_in_stage(true);
                }
            }
            WindowEvent::CursorLeft { .. } => {
                // The movie has to see the latest position while the mouse
                // is still in the stage.
                self.flush_mouse_move();
                if let Some(mut player) = self.player.get() {
                    player.set_mouse_in_stage(false);
                }
                self.handle_player_event(PlayerEvent::MouseLeave);
            }
            WindowEvent::ModifiersChanged(new_modifiers) => {
                self.modifiers = new_modifiers;
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if self.gui.is_context_menu_visible() {
                    return;
                }

                // Handle escaping from fullscreen.
                if let KeyEvent {
                    state: ElementState::Pressed,
                    logical_key: Key::Named(NamedKey::Escape),
                    ..
                } = event
                {
                    let _ = self
                        .event_loop_proxy
                        .send_event(RuffleEvent::ExitFullScreen);
                }

                let key = winit_input_to_ruffle_key_descriptor(&event);
                match event.state {
                    ElementState::Pressed => {
                        self.handle_player_event(PlayerEvent::KeyDown { key });
                        if let Some(control_code) =
                            winit_to_ruffle_text_control(&event, self.modifiers)
                        {
                            self.handle_player_event(PlayerEvent::TextControl {
                                code: control_code,
                            });
                        } else if let Some(text) = event.text {
                            for codepoint in text.chars() {
                                self.handle_player_event(PlayerEvent::TextInput { codepoint });
                            }
                        }
                    }
                    ElementState::Released => {
                        self.handle_player_event(PlayerEvent::KeyUp { key });
                    }
                };
            }
            WindowEvent::Ime(ime) => match ime {
                Ime::Enabled => {}
                Ime::Preedit(text, cursor) => {
                    self.handle_player_event(PlayerEvent::Ime(ImeEvent::Preedit(text, cursor)));
                }
                Ime::Commit(text) => {
                    self.handle_player_event(PlayerEvent::Ime(ImeEvent::Commit(text)));
                }
                Ime::Disabled => {}
            },
            _ => (),
        }
    }

    fn on_metadata(&mut self, swf_header: HeaderExt) {
        let height_offset = if self.gui.window().fullscreen().is_some() || self.no_gui {
            0.0
        } else {
            MENU_HEIGHT as f64
        };

        // To prevent issues like waiting on resize indefinitely (#11364) or desyncing the window state on Windows,
        // do not resize while window is maximized.
        let should_resize = !self.embedded && !self.gui.window().is_maximized();

        let (viewport_size, state) = if should_resize {
            let movie_width = swf_header.stage_size().width().to_pixels();
            let movie_height = swf_header.stage_size().height().to_pixels();

            let window_size: Size = match (self.preferred_width, self.preferred_height) {
                (None, None) => LogicalSize::new(movie_width, movie_height + height_offset).into(),
                (Some(width), None) => {
                    let scale = width / movie_width;
                    let height = movie_height * scale;
                    PhysicalSize::new(
                        width.max(1.0),
                        height.max(1.0) + height_offset * self.gui.window().scale_factor(),
                    )
                    .into()
                }
                (None, Some(height)) => {
                    let scale = height / movie_height;
                    let width = movie_width * scale;
                    PhysicalSize::new(
                        width.max(1.0),
                        height.max(1.0) + height_offset * self.gui.window().scale_factor(),
                    )
                    .into()
                }
                (Some(width), Some(height)) => PhysicalSize::new(
                    width.max(1.0),
                    height.max(1.0) + height_offset * self.gui.window().scale_factor(),
                )
                .into(),
            };

            let window_size = Size::clamp(
                window_size,
                self.min_window_size.into(),
                self.max_window_size.into(),
                self.gui.window().scale_factor(),
            );

            let viewport_size = self.gui.window().inner_size();
            let mut window_resize_denied = false;

            if let Some(new_viewport_size) = self.gui.window().request_inner_size(window_size) {
                if new_viewport_size != viewport_size {
                    self.gui.resize(new_viewport_size);
                } else {
                    tracing::warn!("Unable to resize window");
                    window_resize_denied = true;
                }
            }

            let viewport_size = self.gui.window().inner_size();

            // On X11 (and possibly other platforms), the window size is not updated immediately.
            // On a successful resize request, wait for the window to be resized to the requested size
            // before we start running the SWF (which can observe the viewport size in "noScale" mode)
            let state = if !window_resize_denied && window_size != viewport_size.into() {
                LoadingState::WaitingForResize
            } else {
                LoadingState::Loaded
            };

            (viewport_size, state)
        } else {
            (self.gui.window().inner_size(), LoadingState::Loaded)
        };

        self.loaded = state;

        if !self.embedded {
            self.gui.window().set_fullscreen(if self.start_fullscreen {
                Some(Fullscreen::Borderless(None))
            } else {
                None
            });
        }
        self.gui.window().set_visible(true);

        let viewport_scale_factor = self.gui.window().scale_factor();
        if let Some(mut player) = self.player.get() {
            player.set_viewport_dimensions(ViewportDimensions {
                width: viewport_size.width,
                height: viewport_size.height - (height_offset * viewport_scale_factor) as u32,
                scale_factor: viewport_scale_factor,
            });
        }
    }

    fn about_to_wait(&mut self, gilrs: Option<&mut Gilrs>) {
        // When we don't have any more pending events, flush any pending mouse
        // moves, so that they can get coalesced properly.
        self.flush_mouse_move();

        if let Some(Event { event, .. }) = gilrs.and_then(|gilrs| gilrs.next_event()) {
            match event {
                EventType::ButtonPressed(button, _) => {
                    if let Some(button) = gilrs_button_to_gamepad_button(button) {
                        self.handle_player_event(PlayerEvent::GamepadButtonDown { button });
                    }
                }
                EventType::ButtonReleased(button, _) => {
                    if let Some(button) = gilrs_button_to_gamepad_button(button) {
                        self.handle_player_event(PlayerEvent::GamepadButtonUp { button });
                    }
                }
                _ => {}
            }
        }

        // Core loop
        // [NA] This used to be called `MainEventsCleared`, but I think the behaviour is different now.
        // We should look at changing our tick to happen somewhere else if we see any behavioural problems.
        if ws_trim_due(Instant::now(), self.bg_ws_trim_at) {
            self.bg_ws_trim_at = None;
            let trimmed = trim_process_working_set();
            tracing::info!("host background: delayed working-set trim={trimmed}");
        }
        if matches!(self.loaded, LoadingState::Loaded) {
            let new_time = Instant::now();
            let dt = FloatDuration::from_std(new_time.duration_since(self.time));
            if dt.as_millis() > 0.0 {
                self.time = new_time;
                self.next_frame_time = self.player.get().map(|mut player| {
                    player.tick(dt);
                    new_time + player.time_til_next_frame()
                });
            }
        }

        self.render_movie_if_needed();
    }

    fn handle_player_event(&mut self, event: PlayerEvent) -> bool {
        // Apply any pending mouse moves, so that the movie sees the latest
        // position before e.g. a click.
        self.flush_mouse_move();
        let handled = self.player.handle_event(event);

        // Handling an event may have made the movie need rendering (on demand).
        self.render_movie_if_needed();
        handled
    }

    fn flush_mouse_move(&mut self) {
        if !std::mem::take(&mut self.mouse_move_pending) {
            return;
        }

        let (x, y) = self.gui.window_to_movie_position(self.mouse_pos);
        self.player.handle_event(PlayerEvent::MouseMove { x, y });
        self.render_movie_if_needed();
    }

    /// Host-driven foreground/background memory switch (see
    /// `RuffleEvent::HostBackground`).
    ///
    /// The frame loop always runs at the normal rate. Entering background
    /// suppresses only swapchain present, forwards the mode to the player
    /// renderer (tightened GPU idle bounds, gentle incremental GC debt,
    /// invisible-subtree cache release) and arms a single 3-second-delayed
    /// working-set trim. Leaving background cancels the pending trim,
    /// restores foreground bounds and immediately presents the already
    /// current full-size MovieView frame.
    fn set_background_memory_mode(&mut self, enabled: bool) {
        if self.background_memory_mode == enabled {
            // No state transition (so no pool/GC/trim/redraw side effects),
            // but still acknowledge the currently effective state: the
            // previous receipt may have been lost, and the host must not
            // wait forever for a confirmation of this mode.
            if let Some(host) = molehero_host_hwnd() {
                molehero_post_background_applied(host, self.background_memory_mode);
            }
            return;
        }
        let mib = |bytes: u64| format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0));
        let (private, working_set) = match molehero_process_memory_bytes() {
            Some((private, working_set)) => (mib(private), mib(working_set)),
            None => ("unavailable".to_string(), "unavailable".to_string()),
        };
        if enabled {
            self.background_memory_mode = true;
            self.gui.set_background_memory_mode(true);
            if let Some(mut player) = self.player.get() {
                player.set_background_memory_mode(true);
            }
            self.bg_ws_trim_at = Some(Instant::now() + BG_WS_TRIM_DELAY);
            if let Some(host) = molehero_host_hwnd() {
                molehero_post_background_applied(host, self.background_memory_mode);
            }
            tracing::info!("host background memory mode on: process_private={private} process_ws={working_set}");
            return;
        }
        self.background_memory_mode = false;
        self.bg_ws_trim_at = None;
        self.gui.set_background_memory_mode(false);
        if let Some(mut player) = self.player.get() {
            player.set_background_memory_mode(false);
        }
        tracing::info!("host foreground memory mode off: process_private={private} process_ws={working_set}");
        self.gui.window().request_redraw();
        if let Some(host) = molehero_host_hwnd() {
            molehero_post_background_applied(host, self.background_memory_mode);
        }
    }
    #[cfg(target_os = "windows")]
    fn capture_right_strip(&mut self) {
        let Some(host) = molehero_host_hwnd() else { return; };
        let Some(path_os) = std::env::var_os("MOLEHERO_STRIP_CAPTURE_PATH")
            .filter(|v| !v.is_empty())
        else {
            molehero_post_right_strip_captured(host, false);
            return;
        };
        let path = std::path::PathBuf::from(path_os);

        let Some(mut player) = self.player.get() else {
            molehero_post_right_strip_captured(host, false);
            return;
        };
        let dims = player.viewport_dimensions();
        if dims.width == 0 || dims.height == 0 {
            molehero_post_right_strip_captured(host, false);
            return;
        }
        // The panel logical rect is x=990..1184 of the 990x560 stage.
        // Scaling by the stage-height ratio keeps the rect exact at any
        // window size (identical to width*990/1184 in the default geometry).
        let strip_x = ((dims.height as f64) * 990.0 / 560.0).round() as u32;
        let strip_w = ((dims.height as f64) * 194.0 / 560.0).round() as u32;
        let strip_w = strip_w.min(dims.width.saturating_sub(strip_x));
        if strip_w == 0 {
            molehero_post_right_strip_captured(host, false);
            return;
        }
        let mut handled = false;
        if let Some(backend) =
            <dyn Any>::downcast_mut::<WgpuRenderBackend<MovieView>>(player.renderer_mut())
        {
            handled = true;
            let _ = backend.target_mut().request_region_capture(
                strip_x,
                0,
                strip_w,
                dims.height,
                molehero_capture_callback(host, path.clone()),
            );
        } else if let Some(backend) = <dyn Any>::downcast_mut::<
            WgpuRenderBackend<SwapChainTarget>,
        >(player.renderer_mut())
        {
            handled = true;
            let _ = backend.request_region_capture(
                strip_x,
                0,
                strip_w,
                dims.height,
                molehero_capture_callback(host, path.clone()),
            );
        }
        if !handled {
            molehero_capture_callback(host, path)(None);
        }
        drop(player);
        self.gui.window().request_redraw();
    }

    #[cfg(not(target_os = "windows"))]
    fn capture_right_strip(&mut self) {}
    fn render_movie_if_needed(&self) {
        // Segment 1: offscreen MovieView rendering runs in both modes so
        // per-frame pool maintenance keeps draining in the background.
        let mut player = self.player.get();
        let player_needs_render = player.as_ref().is_some_and(|p| p.needs_render());
        if should_render_movie(self.minimized, self.occluded, player_needs_render)
            && let Some(player) = player.as_deref_mut()
        {
            player.render();
        }
        // Segment 2: presenting to the hidden swapchain is background-only gated.
        if should_request_present(self.background_memory_mode, self.minimized, self.occluded)
            && (player_needs_render || self.gui.needs_render())
        {
            self.gui.window().request_redraw();
        }
    }
}

pub struct App {
    main_window: Option<MainWindow>,
    startup_error: Option<Error>,
    runtime: Option<tokio::runtime::Runtime>,
    gilrs: Option<Gilrs>,
    event_loop_proxy: EventLoopProxy<RuffleEvent>,
    preferences: GlobalPreferences,
    font_database: fontdb::Database,
    /// Background requests latched by the Win32 message hook before the
    /// proxy could deliver them; consumed once `main_window` exists.
    pending_hook_bg: Arc<AtomicU8>,
    /// `HostBackground` user events received before `main_window` existed.
    pending_host_background: Option<bool>,
}

/// Enters the tokio runtime context.
/// This cannot be a method, as the borrow-checker would complain.
macro_rules! enter_runtime {
    ($this:expr) => {
        let _guard = $this.runtime.as_ref().map(|runtime| runtime.enter());
    };
}

impl App {
    pub fn new(preferences: GlobalPreferences) -> Result<(Self, EventLoop<RuffleEvent>), Error> {
        let mut builder = EventLoop::with_user_event();
        #[cfg(target_os = "windows")]
        let host_parent = if std::env::var_os("MOLEHERO_PARENT_HWND").is_some() {
            match molehero_parent_window() {
                Some(parent) => Some(parent),
                None => {
                    tracing::error!("Invalid or unavailable MoleHero host window");
                    return Err(anyhow::anyhow!("Invalid or unavailable MoleHero host window"));
                }
            }
        } else { None };
        let pending_hook_bg = Arc::new(AtomicU8::new(0));
        #[cfg(target_os = "windows")]
        let capture_event_proxy: Arc<std::sync::Mutex<Option<EventLoopProxy<RuffleEvent>>>> =
            Arc::new(std::sync::Mutex::new(None));
        #[cfg(target_os = "windows")]
        if let Some(winit::raw_window_handle::RawWindowHandle::Win32(parent)) = host_parent
        {
            use windows_sys::Win32::UI::WindowsAndMessaging::{
                GetParent, MSG, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos, WM_APP,
            };
            use winit::platform::windows::EventLoopBuilderExtWindows;

            let parent = parent.hwnd.get();
            let hook_proxy = capture_event_proxy.clone();
            let hook_pending_bg = Arc::clone(&pending_hook_bg);
            builder.with_msg_hook(move |message| {
                // Winit supplies a valid MSG pointer only for this callback. The host
                // keeps its parent HWND alive until this child process has exited.
                // Apply the host's resize on the window-owning thread without blocking it.
                let message = unsafe { &*message.cast::<MSG>() };
                if message.message == MOLEHERO_SET_BACKGROUND {
                    if unsafe { GetParent(message.hwnd) } as isize != parent {
                        return false;
                    }
                    let enabled = message.wParam != 0;
                    let delivered = match hook_proxy.lock() {
                        Ok(slot) => match slot.as_ref() {
                            Some(proxy) => proxy
                                .send_event(RuffleEvent::HostBackground(enabled))
                                .is_ok(),
                            None => false,
                        },
                        Err(_) => false,
                    };
                    if !delivered {
                        store_pending_hook_bg(&hook_pending_bg, enabled);
                        tracing::warn!(
                            "host background request before event loop ready; latched enabled={enabled}"
                        );
                    }
                    return true;
                }                if message.message == MOLEHERO_CAPTURE_RIGHT_STRIP {
                    if unsafe { GetParent(message.hwnd) } as isize != parent {
                        return false;
                    }
                    if let Ok(slot) = hook_proxy.lock()
                        && let Some(proxy) = slot.as_ref()
                    {
                        let _ = proxy.send_event(RuffleEvent::HostCaptureRightStrip);
                    }
                    return true;
                }
                if message.message != WM_APP + 0x431
                    || message.wParam == 0
                    || message.wParam > u16::MAX as usize
                    || message.lParam <= 0
                    || message.lParam > u16::MAX as isize
                    || unsafe { GetParent(message.hwnd) } as isize != parent
                {
                    return false;
                }
                let positioned = unsafe {
                    SetWindowPos(
                        message.hwnd,
                        std::ptr::null_mut(),
                        0,
                        0,
                        message.wParam as i32,
                        message.lParam as i32,
                        SWP_NOACTIVATE | SWP_NOZORDER,
                    )
                };
                if positioned == 0 {
                    tracing::warn!("Could not resize the hosted window: {}", std::io::Error::last_os_error());
                }
                true
            });
        }
        let event_loop = builder.build()?;
        #[cfg(target_os = "windows")]
        if let Ok(mut slot) = capture_event_proxy.lock() {
            *slot = Some(event_loop.create_proxy());
        }
        #[cfg(target_os = "windows")]
        if let Some(pending) = decode_pending_hook_bg(pending_hook_bg.load(Ordering::SeqCst)) {
            // Left in the slot for consumption once `main_window` exists in
            // `new_events` (Init); only surfaced here for diagnostics.
            tracing::debug!("host background request latched before window creation: {pending}");
        }

        let mut font_database = fontdb::Database::default();
        font_database.load_system_fonts();

        let gilrs = Gilrs::new()
            .inspect_err(|err| {
                tracing::warn!("Gamepad support could not be initialized: {err}");
            })
            .ok();
        let event_loop_proxy = event_loop.create_proxy();
        let runtime = tokio::runtime::Runtime::new()?;

        Ok((
            Self {
                main_window: None,
                startup_error: None,
                runtime: Some(runtime),
                gilrs,
                event_loop_proxy,
                font_database,
                preferences,
                pending_hook_bg,
                pending_host_background: None,
            },
            event_loop,
        ))
    }

    pub(crate) fn take_startup_error(&mut self) -> Option<Error> {
        self.startup_error.take()
    }
}

impl ApplicationHandler<RuffleEvent> for App {
    fn new_events(&mut self, event_loop: &ActiveEventLoop, cause: StartCause) {
        enter_runtime!(self);

        if cause == StartCause::Init {
            let movie_url = self.preferences.cli.movie_url.clone();
            let icon_bytes = include_bytes!("../assets/favicon-32.rgba");
            let icon =
                Icon::from_rgba(icon_bytes.to_vec(), 32, 32).expect("App icon should be correct");

            let no_gui = self.preferences.cli.no_gui;
            let min_window_size = if no_gui {
                (16, 16)
            } else {
                (350, MENU_HEIGHT + 16)
            }
            .into();
            let preferred_width = self.preferences.cli.width;
            let preferred_height = self.preferences.cli.height;
            let start_fullscreen = self.preferences.cli.fullscreen;
            #[cfg(target_os = "windows")]
            let host_parent = if std::env::var_os("MOLEHERO_PARENT_HWND").is_some() {
                match molehero_parent_window() {
                    Some(parent) => Some(parent),
                    None => {
                        tracing::error!("MoleHero host window became invalid during startup");
                        self.startup_error = Some(anyhow::anyhow!("MoleHero host window became invalid during startup"));
                        event_loop.exit();
                        return;
                    }
                }
            } else { None };
            #[cfg(not(target_os = "windows"))]
            let host_parent: Option<winit::raw_window_handle::RawWindowHandle> = None;
            let embedded = host_parent.is_some();

            #[cfg_attr(not(any(target_os = "linux", target_os = "windows")), allow(unused_mut))]
            let mut window_attributes = WindowAttributes::default()
                .with_visible(false)
                .with_title("Ruffle")
                .with_window_icon(Some(icon))
                .with_min_inner_size(min_window_size);

            if let Some(parent) = host_parent {
                // SAFETY: the host supplied a valid HWND and keeps it alive
                // while this child process runs.
                window_attributes = unsafe { window_attributes.with_parent_window(Some(parent)) }
                    .with_title("")
                    .with_window_icon(None)
                    .with_decorations(false);
                // A hosted movie can only be changed through the shell.
                #[cfg(target_os = "windows")]
                {
                    use winit::platform::windows::WindowAttributesExtWindows;
                    window_attributes = window_attributes.with_drag_and_drop(false);
                }
            }

            #[cfg(target_os = "linux")]
            {
                use winit::platform::startup_notify::{
                    self, EventLoopExtStartupNotify, WindowAttributesExtStartupNotify,
                };
                use winit::platform::wayland::WindowAttributesExtWayland;
                window_attributes = window_attributes.with_name("rs.ruffle.Ruffle", "main");
                if let Some(token) = event_loop.read_token_from_env() {
                    startup_notify::reset_activation_token_env();
                    window_attributes = window_attributes.with_activation_token(token);
                }
            }

            let event_loop_proxy = self.event_loop_proxy.clone();
            let preferences = self.preferences.clone();
            let window = event_loop
                .create_window(window_attributes)
                .expect("Window should be created");
            let max_window_size = get_screen_size(&window);
            window.set_max_inner_size(Some(max_window_size));
            let window = Arc::new(window);
            let font_database = self.font_database.clone();

            let mut gui = GuiController::new(
                window.clone(),
                event_loop_proxy.clone(),
                preferences.clone(),
                &font_database,
                movie_url.clone(),
                no_gui,
                embedded,
            )
            .expect("GUI controller should be created");

            let mut player = PlayerController::new(
                event_loop_proxy.clone(),
                window.clone(),
                gui.descriptors().clone(),
                font_database,
                preferences.clone(),
                gui.file_picker(),
            );

            if let Some(movie_url) = &movie_url {
                gui.create_movie(
                    &mut player,
                    LaunchOptions::from(&preferences),
                    ContentDescriptor {
                        url: movie_url.clone(),
                        root_content_path: None,
                    },
                );
            } else {
                gui.show_open_dialog();
            }

            let mut loaded = LoadingState::Loading;

            if movie_url.is_none() {
                // No SWF provided on command line; show window with dummy movie immediately.
                window.set_visible(true);
                loaded = LoadingState::Loaded;
            } else if embedded {
                // Surface loading errors even when no movie metadata arrives.
                // The movie stays in Loading until the regular metadata event.
                window.set_visible(true);
            }

            self.main_window = Some(MainWindow {
                preferences,
                gui,
                player,
                min_window_size,
                max_window_size,
                no_gui,
                embedded,
                preferred_width,
                preferred_height,
                start_fullscreen,
                loaded,
                minimized: false,
                occluded: false,
                mouse_pos: PhysicalPosition::new(0.0, 0.0),
                mouse_move_pending: false,
                modifiers: Modifiers::default(),
                time: Instant::now(),
                next_frame_time: None,
                background_memory_mode: false,
                bg_ws_trim_at: None,
                event_loop_proxy,
            });
            // Apply any host background request latched before the window
            // existed (hook send failure or racing user event); the later
            // user-event state wins over the earlier hook latch.
            let hook_pending = take_pending_hook_bg(&self.pending_hook_bg);
            let event_pending = self.pending_host_background.take();
            if let Some(pending) = resolve_pending_background(hook_pending, event_pending)
                && let Some(main_window) = &mut self.main_window
            {
                main_window.set_background_memory_mode(pending);
            }
        }
    }

    fn resumed(&mut self, _event_loop: &ActiveEventLoop) {}

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: RuffleEvent) {
        enter_runtime!(self);

        // A host background switch can race window creation: latch it
        // instead of dropping it in the `main_window: None` match below.
        if self.main_window.is_none()
            && let RuffleEvent::HostBackground(enabled) = &event
        {
            self.pending_host_background = Some(*enabled);
            return;
        }

        match (&mut self.main_window, event) {
            (Some(main_window), RuffleEvent::TaskPoll(task)) => main_window.player.poll(task),

            (Some(main_window), RuffleEvent::OnMetadata(swf_header)) => {
                main_window.on_metadata(swf_header)
            }

            (Some(main_window), RuffleEvent::ContextMenuItemClicked(index)) => {
                if let Some(mut player) = main_window.player.get() {
                    player.run_context_menu_callback(index);
                }
            }

            (Some(main_window), RuffleEvent::BrowseAndOpen(options, open_type)) => {
                let event_loop = main_window.event_loop_proxy.clone();
                let picker = main_window.gui.file_picker();
                tokio::spawn(async move {
                    let picked = match open_type {
                        OpenType::File => {
                            picker.pick_ruffle_file(None).await.map(|file| (file, None))
                        }
                        OpenType::Directory => picker
                            .pick_ruffle_directory_and_content(None)
                            .await
                            .map(|(dir, file)| (file, Some(dir))),
                    };

                    if let Some(desc) =
                        picked.and_then(|(file, dir)| ContentDescriptor::new_local(&file, dir))
                    {
                        let _ = event_loop.send_event(RuffleEvent::Open(desc, options));
                    }
                });
            }

            (Some(main_window), RuffleEvent::Open(desc, options)) => {
                main_window
                    .gui
                    .create_movie(&mut main_window.player, *options, desc);
            }

            (Some(main_window), RuffleEvent::OpenDialog(descriptor)) => {
                main_window.gui.open_dialog(descriptor);
            }

            (Some(main_window), RuffleEvent::CloseFile) => {
                main_window.gui.window().set_title("Ruffle"); // Reset title since file has been closed.
                main_window.gui.close_movie(&mut main_window.player);
            }

            (Some(main_window), RuffleEvent::ExportBundle) => {
                main_window.gui.export_bundle();
            }

            (Some(main_window), RuffleEvent::EnterFullScreen) => {
                if let Some(mut player) = main_window.player.get()
                    && player.is_playing()
                {
                    player.set_fullscreen(true);
                }
            }

            (Some(main_window), RuffleEvent::ExitFullScreen) => {
                if let Some(mut player) = main_window.player.get()
                    && player.is_playing()
                {
                    player.set_fullscreen(false);
                }
            }

            (Some(main_window), RuffleEvent::PlayerNotification(notification)) => {
                match notification {
                    PlayerNotification::ImeNotification(ImeNotification::ImeReady {
                        purpose,
                        cursor_area,
                    }) => {
                        let ime_enabled = main_window.preferences.ime_enabled().unwrap_or(false);
                        main_window.gui.set_ime_allowed(ime_enabled);
                        main_window.gui.set_ime_purpose(purpose);
                        main_window.gui.set_ime_cursor_area(cursor_area);
                    }
                    PlayerNotification::ImeNotification(ImeNotification::ImePurposeUpdated(
                        purpose,
                    )) => {
                        main_window.gui.set_ime_purpose(purpose);
                    }
                    PlayerNotification::ImeNotification(ImeNotification::ImeCursorAreaUpdated(
                        cursor_area,
                    )) => {
                        main_window.gui.set_ime_cursor_area(cursor_area);
                    }
                    PlayerNotification::ImeNotification(ImeNotification::ImeNotReady) => {
                        main_window.gui.set_ime_allowed(false);
                    }
                }
            }

            (Some(main_window), RuffleEvent::HostBackground(background)) => {
                main_window.set_background_memory_mode(background);
            }

            (Some(main_window), RuffleEvent::HostCaptureRightStrip) => {
                main_window.capture_right_strip();
            }

            (_, RuffleEvent::ExitRequested) => {
                event_loop.exit();
            }

            _ => {}
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        enter_runtime!(self);

        if let Some(main_window) = &mut self.main_window {
            main_window.window_event(event_loop, event);
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        enter_runtime!(self);

        if let Some(main_window) = &mut self.main_window {
            main_window.about_to_wait(self.gilrs.as_mut());

            // The event loop is finished; let's find out how long we need to wait for.
            // We don't need to worry about earlier update requests, as it's the
            // only place where we're setting control flow, and events cancel wait.
            // Note: the control flow might be set to `ControlFlow::WaitUntil` with a
            // timestamp in the past! Take that into consideration when changing this code.
            let retry = main_window.gui.next_surface_retry().filter(|time| *time > Instant::now());
            // Wake at the delayed working-set trim even when no frame or
            // surface retry is pending (e.g. not yet Playing).
            let ws_trim = main_window.bg_ws_trim_at.filter(|time| *time > Instant::now());
            let next = match (next_wake_time(main_window.next_frame_time, retry), ws_trim) {
                (Some(next), Some(trim)) => Some(next.min(trim)),
                (next, trim) => next.or(trim),
            };
            event_loop.set_control_flow(next.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
        }
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        // `MainWindow` needs a tokio context to properly drop.
        {
            enter_runtime!(self);
            let _ = self.main_window.take();
        }

        // Manually stop the tokio runtime: this makes sure that any pending Player-bound futures
        // are properly cancelled and put back on the winit event loop before it closes, preventing
        // them from being dropped on the wrong thread and causing a panic.
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_timeout(std::time::Duration::from_secs(1));
        }
    }
}

enum LoadingState {
    Loading,
    WaitingForResize,
    Loaded,
}

#[cfg(test)]
mod background_tests {
    use super::{
        AtomicU8, BG_WS_TRIM_DELAY, background_applied_lparam, decode_pending_hook_bg,
        encode_pending_hook_bg, next_wake_time, resolve_pending_background, should_render_movie,
        should_request_present, store_pending_hook_bg, take_pending_hook_bg, ws_trim_due,
    };
    use std::time::{Duration, Instant};

    #[test]
    fn ws_trim_fires_once_after_delay_and_cancels_on_foreground() {
        let now = Instant::now();
        let trim_at = now + BG_WS_TRIM_DELAY;
        assert_eq!(BG_WS_TRIM_DELAY, Duration::from_secs(3));
        assert!(!ws_trim_due(now, Some(trim_at)));
        assert!(!ws_trim_due(now, None));
        assert!(ws_trim_due(trim_at, Some(trim_at)));
        assert!(ws_trim_due(trim_at + Duration::from_secs(1), Some(trim_at)));
        // Foreground within the window clears the deadline: never fires.
        assert!(!ws_trim_due(trim_at + Duration::from_secs(1), None));
    }

    #[test]
    fn background_keeps_rendering_but_suppresses_present() {
        // Background: offscreen rendering keeps running at the normal
        // rate; only the hidden swapchain present is skipped.
        assert!(should_render_movie(false, false, true));
        assert!(!should_request_present(true, false, false));
        // Foreground: both render and present run.
        assert!(should_render_movie(false, false, true));
        assert!(should_request_present(false, false, false));
        // Pre-existing gates are unchanged.
        assert!(!should_render_movie(true, false, true));
        assert!(!should_render_movie(false, true, true));
        assert!(!should_render_movie(false, false, false));
        assert!(!should_request_present(false, true, false));
        assert!(!should_request_present(false, false, true));
    }

    #[test]
    fn wake_uses_normal_frame_deadline() {
        let now = Instant::now();
        let later = now + Duration::from_millis(500);
        assert_eq!(next_wake_time(Some(now), Some(later)), Some(now));
        assert_eq!(next_wake_time(Some(later), Some(now)), Some(now));
        assert_eq!(next_wake_time(None, Some(later)), Some(later));
        assert_eq!(next_wake_time(Some(now), None), Some(now));
        assert_eq!(next_wake_time(None, None), None);
    }

    #[test]
    fn pending_hook_bg_codec_round_trips() {
        assert_eq!(encode_pending_hook_bg(false), 1);
        assert_eq!(encode_pending_hook_bg(true), 2);
        assert_eq!(decode_pending_hook_bg(0), None);
        assert_eq!(decode_pending_hook_bg(1), Some(false));
        assert_eq!(decode_pending_hook_bg(2), Some(true));
        assert_eq!(decode_pending_hook_bg(3), None);
        assert_eq!(decode_pending_hook_bg(u8::MAX), None);
    }

    #[test]
    fn pending_hook_bg_take_consumes_and_latest_write_wins() {
        let slot = AtomicU8::new(0);
        assert_eq!(take_pending_hook_bg(&slot), None);
        store_pending_hook_bg(&slot, true);
        assert_eq!(take_pending_hook_bg(&slot), Some(true));
        // Consumed: a second take sees the empty slot.
        assert_eq!(take_pending_hook_bg(&slot), None);
        store_pending_hook_bg(&slot, false);
        store_pending_hook_bg(&slot, true);
        assert_eq!(take_pending_hook_bg(&slot), Some(true));
        store_pending_hook_bg(&slot, true);
        store_pending_hook_bg(&slot, false);
        assert_eq!(take_pending_hook_bg(&slot), Some(false));
        assert_eq!(take_pending_hook_bg(&slot), None);
    }

    #[test]
    fn resolve_pending_background_prefers_latest_user_event() {
        assert_eq!(resolve_pending_background(None, None), None);
        assert_eq!(resolve_pending_background(Some(true), None), Some(true));
        assert_eq!(resolve_pending_background(Some(false), None), Some(false));
        assert_eq!(resolve_pending_background(None, Some(true)), Some(true));
        assert_eq!(resolve_pending_background(None, Some(false)), Some(false));
        assert_eq!(
            resolve_pending_background(Some(true), Some(false)),
            Some(false)
        );
        assert_eq!(
            resolve_pending_background(Some(false), Some(true)),
            Some(true)
        );
    }

    #[test]
    fn background_applied_lparam_encodes_applied_state() {
        assert_eq!(background_applied_lparam(true), 1);
        assert_eq!(background_applied_lparam(false), 0);
    }
}
