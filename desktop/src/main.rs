#![deny(clippy::unwrap_used)]
// By default, Windows creates an additional console window for our program.
//
//
// This is silently ignored on non-windows systems.
// See https://docs.microsoft.com/en-us/cpp/build/reference/subsystem?view=msvc-160 for details.
#![windows_subsystem = "windows"]

mod app;
mod backends;
mod cli;
mod custom_event;
mod dbus;
mod gui;
mod log;
mod player;
mod preferences;
#[cfg(feature = "tracy")]
mod tracy;
mod util;
#[cfg(windows)]
mod windows;

use crate::preferences::GlobalPreferences;
use anyhow::{Context, Error};
use app::App;
#[cfg(feature = "shell-completions")]
use clap::CommandFactory;
use clap::Parser;
use cli::Opt;
use rfd::MessageDialogResult;
use ruffle_core::StaticCallstack;
use std::cell::RefCell;
use std::env;
use std::panic::PanicHookInfo;
use tracing_subscriber::fmt::Layer;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use url::Url;

thread_local! {
    static CALLSTACK: RefCell<Option<StaticCallstack>> = RefCell::default();
    static RENDER_INFO: RefCell<Option<String>> = RefCell::default();
    static SWF_INFO: RefCell<Option<String>> = RefCell::default();
}

/// Number of power-of-two size buckets tracked by [`TrackingAllocator`].
const HEAP_BUCKET_COUNT: usize = 16;

/// Bucket index for an allocation size: `<=16B, 32B, ... , 256K, >256K`.
#[inline]
fn heap_bucket_index(size: usize) -> usize {
    let aligned = size.max(1);
    let bits = (usize::BITS - (aligned - 1).leading_zeros()) as usize;
    bits.saturating_sub(4).min(HEAP_BUCKET_COUNT - 1)
}

/// Process-wide switch for allocator accounting.
///
/// Accounting costs three atomics per allocation and two CAS loops per free
/// (R3-R5 field logs showed a real `gc_step` tax), so it defaults to off. It
/// lives on its own cache line and is only ever read on the hot path: the
/// disabled path is one relaxed load with no writes.
#[repr(align(64))]
struct TrackingGate(std::sync::atomic::AtomicBool);

static TRACKING_ENABLED: TrackingGate = TrackingGate(std::sync::atomic::AtomicBool::new(false));

/// Private always-on gate for unit tests, so tests never mutate the runtime switch.
#[cfg(test)]
static TEST_GATE: TrackingGate = TrackingGate(std::sync::atomic::AtomicBool::new(true));

/// Live/peak counters on their own cache line so they never share a line with the buckets.
#[repr(align(64))]
struct LiveCounters {
    live: std::sync::atomic::AtomicUsize,
    peak: std::sync::atomic::AtomicUsize,
}

/// Per-bucket live bytes on their own cache line, separate from `LiveCounters`.
#[repr(align(64))]
struct BucketCounters([std::sync::atomic::AtomicUsize; HEAP_BUCKET_COUNT]);

/// Tracks requested allocation sizes without allocating or logging in allocator callbacks.
struct TrackingAllocator<A> {
    inner: A,
    enabled: &'static TrackingGate,
    live: LiveCounters,
    /// Live requested bytes per power-of-two size bucket.
    buckets: BucketCounters,
}

impl<A> TrackingAllocator<A> {
    #[cfg(test)]
    const fn new(inner: A) -> Self {
        Self::with_gate(inner, Self::default_gate())
    }

    /// Unit tests always track; the shipped binary follows `MOLEHERO_HEAP_STATS`.
    #[cfg(test)]
    const fn default_gate() -> &'static TrackingGate {
        #[cfg(test)]
        {
            &TEST_GATE
        }
        #[cfg(not(test))]
        {
            &TRACKING_ENABLED
        }
    }

    const fn with_gate(inner: A, enabled: &'static TrackingGate) -> Self {
        Self {
            inner,
            enabled,
            live: LiveCounters {
                live: std::sync::atomic::AtomicUsize::new(0),
                peak: std::sync::atomic::AtomicUsize::new(0),
            },
            buckets: BucketCounters([const { std::sync::atomic::AtomicUsize::new(0) }; HEAP_BUCKET_COUNT]),
        }
    }

    fn add(&self, size: usize) {
        use std::sync::atomic::Ordering::Relaxed;
        let live = self.live.live.fetch_add(size, Relaxed).saturating_add(size);
        self.live.peak.fetch_max(live, Relaxed);
    }

    fn subtract(&self, size: usize) {
        use std::sync::atomic::Ordering::Relaxed;
        let mut previous = self.live.live.load(Relaxed);
        loop {
            match self.live.live.compare_exchange_weak(previous, previous.saturating_sub(size), Relaxed, Relaxed) {
                Ok(_) => break,
                Err(actual) => previous = actual,
            }
        }
    }

    fn snapshot(&self) -> (u64, u64) {
        use std::sync::atomic::Ordering::Relaxed;
        (self.live.live.load(Relaxed) as u64, self.live.peak.load(Relaxed) as u64)
    }

    /// Record `size` live bytes in its size bucket.
    fn add_bucket(&self, size: usize) {
        use std::sync::atomic::Ordering::Relaxed;
        self.buckets.0[heap_bucket_index(size)].fetch_add(size, Relaxed);
    }

    /// Release `size` live bytes from its size bucket, saturating at zero so a
    /// mismatched pair can never wrap the counter.
    fn subtract_bucket(&self, size: usize) {
        use std::sync::atomic::Ordering::Relaxed;
        let bucket = &self.buckets.0[heap_bucket_index(size)];
        let mut previous = bucket.load(Relaxed);
        loop {
            let next = previous.saturating_sub(size);
            match bucket.compare_exchange_weak(previous, next, Relaxed, Relaxed) {
                Ok(_) => break,
                Err(actual) => previous = actual,
            }
        }
    }

    fn bucket_snapshot(&self) -> [u64; 16] {
        use std::sync::atomic::Ordering::Relaxed;
        std::array::from_fn(|index| self.buckets.0[index].load(Relaxed) as u64)
    }
}

// SAFETY: Every operation delegates to the wrapped allocator with the original
// pointers and layouts; accounting never changes the allocation result.
unsafe impl<A: std::alloc::GlobalAlloc> std::alloc::GlobalAlloc for TrackingAllocator<A> {
    unsafe fn alloc(&self, layout: std::alloc::Layout) -> *mut u8 {
        if !self.enabled.0.load(std::sync::atomic::Ordering::Relaxed) {
            return unsafe { self.inner.alloc(layout) };
        }
        let pointer = unsafe { self.inner.alloc(layout) };
        if !pointer.is_null() {
            self.add(layout.size());
            self.add_bucket(layout.size());
        }
        pointer
    }

    unsafe fn alloc_zeroed(&self, layout: std::alloc::Layout) -> *mut u8 {
        if !self.enabled.0.load(std::sync::atomic::Ordering::Relaxed) {
            return unsafe { self.inner.alloc_zeroed(layout) };
        }
        let pointer = unsafe { self.inner.alloc_zeroed(layout) };
        if !pointer.is_null() {
            self.add(layout.size());
            self.add_bucket(layout.size());
        }
        pointer
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: std::alloc::Layout) {
        if !self.enabled.0.load(std::sync::atomic::Ordering::Relaxed) {
            unsafe { self.inner.dealloc(pointer, layout) };
            return;
        }
        self.subtract(layout.size());
        self.subtract_bucket(layout.size());
        unsafe { self.inner.dealloc(pointer, layout) };
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: std::alloc::Layout, new_size: usize) -> *mut u8 {
        if !self.enabled.0.load(std::sync::atomic::Ordering::Relaxed) {
            return unsafe { self.inner.realloc(pointer, layout, new_size) };
        }
        let resized = unsafe { self.inner.realloc(pointer, layout, new_size) };
        if !resized.is_null() {
            if new_size >= layout.size() {
                self.add(new_size - layout.size());
            } else {
                self.subtract(layout.size() - new_size);
            }
            // The allocation moved between size buckets, so move its bytes too.
            self.subtract_bucket(layout.size());
            self.add_bucket(new_size);
        }
        resized
    }
}

/// Only `1` and case-insensitive `true` enable allocator accounting; unset or
/// anything else leaves the hot path untracked.
fn heap_stats_enabled_from_value(value: Option<&std::ffi::OsStr>) -> bool {
    match value.and_then(|value| value.to_str()) {
        Some("1") => true,
        Some(text) => text.eq_ignore_ascii_case("true"),
        None => false,
    }
}

#[cfg(not(feature = "tracy"))]
#[global_allocator]
static GLOBAL: TrackingAllocator<std::alloc::System> =
    TrackingAllocator::with_gate(std::alloc::System, &TRACKING_ENABLED);

#[cfg(feature = "tracy")]
#[global_allocator]
static GLOBAL: TrackingAllocator<tracing_tracy::client::ProfiledAllocator<std::alloc::System>> =
    TrackingAllocator::with_gate(
        tracing_tracy::client::ProfiledAllocator::new(std::alloc::System, 0),
        &TRACKING_ENABLED,
    );

/// Live and peak requested bytes, or `(0, 0)` while accounting is disabled.
pub(crate) fn rust_heap_stats() -> (u64, u64) {
    if !TRACKING_ENABLED.0.load(std::sync::atomic::Ordering::Relaxed) {
        return (0, 0);
    }
    GLOBAL.snapshot()
}

/// Live bytes per power-of-two size bucket (`<=16B ... >256K`), or all zeroes
/// while accounting is disabled.
pub(crate) fn rust_heap_buckets() -> [u64; 16] {
    if !TRACKING_ENABLED.0.load(std::sync::atomic::Ordering::Relaxed) {
        return [0; 16];
    }
    GLOBAL.bucket_snapshot()
}

#[cfg(test)]
mod tracking_allocator_tests {
    use super::{HEAP_BUCKET_COUNT, TrackingAllocator, heap_bucket_index, heap_stats_enabled_from_value};
    use std::alloc::{GlobalAlloc, Layout, System};

    struct TestAllocator { fail_alloc: bool, fail_realloc: bool }
    unsafe impl GlobalAlloc for TestAllocator {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            if self.fail_alloc { std::ptr::null_mut() } else { unsafe { System.alloc(layout) } }
        }
        unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
            if self.fail_alloc { std::ptr::null_mut() } else { unsafe { System.alloc_zeroed(layout) } }
        }
        unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
            unsafe { System.dealloc(pointer, layout) };
        }
        unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
            if self.fail_realloc { std::ptr::null_mut() } else { unsafe { System.realloc(pointer, layout, size) } }
        }
    }

    #[test]
    fn heap_stats_switch_only_accepts_one_or_true() {
        use std::ffi::OsStr;
        assert!(heap_stats_enabled_from_value(Some(OsStr::new("1"))));
        assert!(heap_stats_enabled_from_value(Some(OsStr::new("true"))));
        assert!(heap_stats_enabled_from_value(Some(OsStr::new("TRUE"))));
        assert!(!heap_stats_enabled_from_value(Some(OsStr::new("0"))));
        assert!(!heap_stats_enabled_from_value(Some(OsStr::new("yes"))));
        assert!(!heap_stats_enabled_from_value(Some(OsStr::new(""))));
        assert!(!heap_stats_enabled_from_value(None));
    }

    #[test]
    fn tracks_allocation_reallocation_and_peak() {
        let allocator = TrackingAllocator::new(TestAllocator { fail_alloc: false, fail_realloc: false });
        let small = Layout::from_size_align(32, 8).expect("valid layout");
        let large = Layout::from_size_align(64, 8).expect("valid layout");
        let tiny = Layout::from_size_align(16, 8).expect("valid layout");
        let pointer = unsafe { allocator.alloc_zeroed(small) };
        assert!(!pointer.is_null());
        assert_eq!(allocator.snapshot(), (32, 32));
        let pointer = unsafe { allocator.realloc(pointer, small, 64) };
        assert!(!pointer.is_null());
        assert_eq!(allocator.snapshot(), (64, 64));
        let pointer = unsafe { allocator.realloc(pointer, large, 16) };
        assert!(!pointer.is_null());
        assert_eq!(allocator.snapshot(), (16, 64));
        unsafe { allocator.dealloc(pointer, tiny) };
        assert_eq!(allocator.snapshot(), (0, 64));
        allocator.subtract(1);
        assert_eq!(allocator.snapshot(), (0, 64));
    }

    #[test]
    fn failed_allocations_and_realloc_do_not_change_accounting() {
        let failing = TrackingAllocator::new(TestAllocator { fail_alloc: true, fail_realloc: true });
        let layout = Layout::from_size_align(32, 8).expect("valid layout");
        assert!(unsafe { failing.alloc(layout) }.is_null());
        assert!(unsafe { failing.alloc_zeroed(layout) }.is_null());
        assert_eq!(failing.snapshot(), (0, 0));
        let allocator = TrackingAllocator::new(TestAllocator { fail_alloc: false, fail_realloc: true });
        let pointer = unsafe { allocator.alloc(layout) };
        assert!(!pointer.is_null());
        assert!(unsafe { allocator.realloc(pointer, layout, 64) }.is_null());
        assert_eq!(allocator.snapshot(), (32, 32));
        unsafe { allocator.dealloc(pointer, layout) };
        assert_eq!(allocator.snapshot(), (0, 32));
    }

    #[test]
    fn heap_bucket_index_covers_power_of_two_boundaries() {
        // `<=16B` is bucket 0, then one bucket per power of two up to 256 KiB.
        assert_eq!(heap_bucket_index(0), 0);
        assert_eq!(heap_bucket_index(1), 0);
        assert_eq!(heap_bucket_index(16), 0);
        assert_eq!(heap_bucket_index(17), 1);
        assert_eq!(heap_bucket_index(32), 1);
        assert_eq!(heap_bucket_index(33), 2);
        assert_eq!(heap_bucket_index(64), 2);
        assert_eq!(heap_bucket_index(256 * 1024), HEAP_BUCKET_COUNT - 2);
        assert_eq!(heap_bucket_index(256 * 1024 + 1), HEAP_BUCKET_COUNT - 1);
        // Oversized and pathological sizes clamp to the last bucket.
        assert_eq!(heap_bucket_index(usize::MAX), HEAP_BUCKET_COUNT - 1);
        assert_eq!(HEAP_BUCKET_COUNT, 16);
    }

    #[test]
    fn heap_bucket_histogram_tracks_alloc_dealloc_and_realloc_migrations() {
        let allocator = TrackingAllocator::new(TestAllocator {
            fail_alloc: false,
            fail_realloc: false,
        });
        let small = Layout::from_size_align(16, 8).expect("valid layout");
        // 16 and 100 bytes live in different buckets.
        let resized = Layout::from_size_align(100, 8).expect("valid layout");
        assert_ne!(heap_bucket_index(small.size()), heap_bucket_index(100));

        let pointer = unsafe { allocator.alloc(small) };
        assert!(!pointer.is_null());
        let buckets = allocator.bucket_snapshot();
        assert_eq!(buckets[heap_bucket_index(16)], 16);

        let pointer = unsafe { allocator.realloc(pointer, small, 100) };
        assert!(!pointer.is_null());
        // The allocation migrated buckets, so the old bucket is empty again.
        let buckets = allocator.bucket_snapshot();
        assert_eq!(buckets[heap_bucket_index(16)], 0);
        assert_eq!(buckets[heap_bucket_index(100)], 100);
        // The histogram and the global live counter agree.
        assert_eq!(allocator.snapshot().0, buckets.iter().sum::<u64>());

        unsafe { allocator.dealloc(pointer, resized) };
        let buckets = allocator.bucket_snapshot();
        assert_eq!(buckets[heap_bucket_index(100)], 0);
        assert_eq!(allocator.snapshot().0, 0);
        assert_eq!(buckets.iter().sum::<u64>(), 0);
    }

    #[test]
    fn heap_bucket_release_saturates_instead_of_underflowing() {
        let allocator = TrackingAllocator::new(TestAllocator {
            fail_alloc: false,
            fail_realloc: false,
        });
        let bucket = heap_bucket_index(1024);

        // Releasing a bucket that was never filled clamps at zero instead of
        // wrapping to a huge value.
        allocator.subtract_bucket(1024);
        assert_eq!(allocator.bucket_snapshot()[bucket], 0);

        let layout = Layout::from_size_align(1024, 8).expect("valid layout");
        let pointer = unsafe { allocator.alloc(layout) };
        assert!(!pointer.is_null());
        assert_eq!(allocator.bucket_snapshot()[bucket], 1024);

        // A double release (mismatched allocator pair) keeps the histogram at
        // zero rather than underflowing.
        allocator.subtract_bucket(1024);
        allocator.subtract_bucket(1024);
        assert_eq!(allocator.bucket_snapshot()[bucket], 0);

        unsafe { allocator.dealloc(pointer, layout) };
        assert_eq!(allocator.bucket_snapshot()[bucket], 0);
        assert_eq!(allocator.snapshot().0, 0);
    }
}

static RUFFLE_VERSION: &str = concat!(
    env!("CARGO_PKG_VERSION"),
    "-",
    env!("CFG_RELEASE_CHANNEL"),
    " (",
    env!("VERGEN_GIT_SHA"),
    " ",
    env!("VERGEN_GIT_COMMIT_DATE"),
    ")"
);

fn truncate_to_line_boundary(text: String, max_len: usize) -> String {
    if text.len() <= max_len {
        return text;
    }
    let mut truncated = String::with_capacity(max_len + 10);
    for line in text.lines() {
        if truncated.len() + line.len() > max_len {
            break;
        }
        truncated.push_str(line);
        truncated.push('\n');
    }
    format!("{truncated}[...]")
}

fn panic_hook(info: &PanicHookInfo) {
    CALLSTACK.with(|callstack| {
        if let Some(callstack) = &*callstack.borrow() {
            callstack.avm2(|callstack| println!("AVM2 stack trace: {callstack}"))
        }
    });

    let message = info.payload_as_str().unwrap_or("panic occurred");

    if rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Error)
        .set_title("Ruffle")
        .set_description(format!(
            "Ruffle has encountered a fatal error, this is a bug.\n\n\
            {message}\n\n\
            Please report this to us so that we can fix it. Thank you!\n\
            Pressing Yes will open a browser window."
        ))
        .set_buttons(rfd::MessageButtons::YesNo)
        .show()
        == MessageDialogResult::Yes
    {
        let backtrace = std::backtrace::Backtrace::force_capture();
        let panic_text = format!("```\n{info}\n\nStack trace:\n{backtrace}\n```");

        // The URL cannot be too long.
        let panic_text = truncate_to_line_boundary(panic_text, 2048);

        let mut params = vec![
            ("panic_text", panic_text),
            ("platform", "Desktop app".to_string()),
            ("operating_system", os_info::get().to_string()),
            ("ruffle_version", RUFFLE_VERSION.to_string()),
        ];
        let mut extra_info = vec![];
        SWF_INFO.with(|i| {
            if let Some(swf_name) = i.take() {
                extra_info.push(format!("Filename: {swf_name}\n"));
                params.push(("title", format!("Crash on {swf_name}")));
            }
        });
        CALLSTACK.with(|callstack| {
            if let Some(callstack) = &*callstack.borrow() {
                callstack.avm2(|callstack| {
                    extra_info.push(format!("### AVM2 Callstack\n```{callstack}\n```\n"));
                });
            }
        });
        RENDER_INFO.with(|i| {
            if let Some(render_info) = i.take() {
                extra_info.push(format!("### Render Info\n{render_info}\n"));
            }
        });
        if !extra_info.is_empty() {
            params.push(("extra_info", extra_info.join("\n")));
        }
        if let Ok(url) = Url::parse_with_params(
            "https://github.com/ruffle-rs/ruffle/issues/new?assignees=&labels=bug&template=crash_report.yml",
            &params,
        ) {
            let _ = webbrowser::open(url.as_str());
        }
    }
}

#[cfg(any(target_os = "windows", test))]
fn panic_message(payload: Option<&str>) -> String {
    const LIMIT: usize = 8192;
    const SUFFIX: &str = "...[truncated]";
    let message = payload.unwrap_or("<non-string panic payload>");
    if message.len() <= LIMIT {
        return message.to_owned();
    }
    let mut end = LIMIT - SUFFIX.len();
    while !message.is_char_boundary(end) { end -= 1; }
    format!("{}{SUFFIX}", &message[..end])
}

#[cfg(any(target_os = "windows", test))]
fn json_panic_message(message: &str) -> String {
    use std::fmt::Write as _;
    let mut output = String::from("\"");
    for ch in message.chars() {
        match ch {
            '"' => output.push_str("\\\""),
            '\\' => output.push_str("\\\\"),
            '\n' => output.push_str("\\n"),
            '\r' => output.push_str("\\r"),
            '\t' => output.push_str("\\t"),
            '\u{0008}' => output.push_str("\\b"),
            '\u{000c}' => output.push_str("\\f"),
            ch if ch <= '\u{001f}' => { let _ = write!(output, "\\u{:04x}", ch as u32); }
            ch => output.push(ch),
        }
    }
    output.push('"');
    output
}

#[cfg(any(target_os = "windows", test))]
fn embedded_panic_record(
    process_id: u32,
    now: chrono::DateTime<chrono::Utc>,
    local_offset: chrono::FixedOffset,
    location: Option<&std::panic::Location<'_>>,
    payload: Option<&str>,
) -> String {
    let utc = chrono::DateTime::<chrono::Utc>::from_timestamp(now.timestamp().max(0), 0).unwrap_or(now);
    let local = utc.with_timezone(&local_offset);
    let location = location.map(|loc| format!("{}:{}:{}", loc.file(), loc.line(), loc.column()))
        .unwrap_or_else(|| "unknown".to_owned())
        .chars().map(|ch| if ch.is_control() { '?' } else { ch }).collect::<String>();
    let message = json_panic_message(&panic_message(payload));
    format!("[molehero-panic] pid={process_id} utc_epoch_seconds={} utc={} local={} location={location} message={message}\n",
        utc.timestamp(), utc.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        local.to_rfc3339_opts(chrono::SecondsFormat::Secs, false))
}

#[cfg(test)]
mod molehero_panic_record_tests {
    use super::{embedded_panic_record, json_panic_message, panic_message};
    use chrono::{DateTime, FixedOffset, Utc};

    #[test]
    fn json_message_escapes_controls_quotes_and_backslashes() {
        let value = "line\n\"\\\r\t\u{0001}\u{0008}\u{000c}";
        assert_eq!(json_panic_message(value), r#""line\n\"\\\r\t\u0001\b\f""#);
    }

    #[test]
    fn non_string_and_long_payloads_are_marked_and_utf8_safe() {
        assert_eq!(panic_message(None), "<non-string panic payload>");
        let original = format!("{}中", "a".repeat(8191));
        let shortened = panic_message(Some(&original));
        assert!(shortened.len() <= 8192);
        assert!(shortened.ends_with("...[truncated]"));
        assert!(original.starts_with(shortened.trim_end_matches("...[truncated]")));
    }

    #[test]
    fn single_line_timestamps_represent_the_same_second() {
        let utc = DateTime::<Utc>::from_timestamp(1_234_567, 123).expect("valid timestamp");
        let offset = FixedOffset::east_opt(8 * 3600).expect("valid offset");
        let record = embedded_panic_record(42, utc, offset, Some(std::panic::Location::caller()), Some("one\ntwo"));
        assert_eq!(record.lines().count(), 1);
        let fields: Vec<_> = record.split_whitespace().collect();
        assert_eq!(fields[0], "[molehero-panic]");
        assert_eq!(fields[1], "pid=42");
        let seconds = fields[2].strip_prefix("utc_epoch_seconds=").expect("epoch").parse::<i64>().expect("integer epoch");
        let utc = DateTime::parse_from_rfc3339(fields[3].strip_prefix("utc=").expect("utc")).expect("UTC time");
        let local = DateTime::parse_from_rfc3339(fields[4].strip_prefix("local=").expect("local")).expect("local time");
        assert_eq!(seconds, utc.timestamp());
        assert_eq!(seconds, local.timestamp());
        assert!(fields[3].ends_with('Z'));
        assert!(fields[4].ends_with("+08:00"));
        assert!(record.ends_with("message=\"one\\ntwo\"\n"));
    }
}

#[cfg(target_os = "windows")]
fn embedded_panic(info: &PanicHookInfo) -> ! {
    use std::io::Write;
    static PANIC_LOG_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = PANIC_LOG_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    let now = chrono::Utc::now();
    let offset = *now.with_timezone(&chrono::Local).offset();
    let record = embedded_panic_record(std::process::id(), now, offset, info.location(), info.payload_as_str());
    let written = env::var_os("MOLEHERO_PANIC_LOG").is_some_and(|path| {
        std::fs::OpenOptions::new().create(true).append(true).open(path)
            .and_then(|mut file| { file.write_all(record.as_bytes())?; file.sync_all() }).is_ok()
    });
    if !written {
        let _ = std::io::stderr().write_all(record.as_bytes());
    }
    std::process::exit(101);
}

fn main() -> Result<(), Error> {
    TRACKING_ENABLED.0.store(
        heap_stats_enabled_from_value(env::var_os("MOLEHERO_HEAP_STATS").as_deref()),
        std::sync::atomic::Ordering::Relaxed,
    );

    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        #[cfg(target_os = "windows")]
        if env::var_os("MOLEHERO_PARENT_HWND").is_some() {
            embedded_panic(info);
        }
        prev_hook(info);
        panic_hook(info);
    }));

    #[cfg(windows)]
    let _console = windows::Console::attach();

    let opt = Opt::parse();

    #[cfg(feature = "shell-completions")]
    if let Some(shell) = opt.completions {
        let mut cmd = Opt::command();
        clap_complete::generate(shell, &mut cmd, "ruffle", &mut std::io::stdout());
        return Ok(());
    }

    let preferences = GlobalPreferences::load(opt)?;

    let logs_path = &preferences.cli.cache_directory.join("log");
    let log_path = preferences.log_filename_pattern().create_path(logs_path);
    if let Some(parent) = log_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if let Err(err) = migrate_logs(&preferences, logs_path) {
        tracing::warn!("Failed to migrate logs: {}", err);
    }

    // [NA] `_guard` cannot be `_` or it'll immediately drop
    // https://docs.rs/tracing-appender/latest/tracing_appender/non_blocking/index.html
    log::rotate_log(&log_path);
    let (non_blocking_file, _file_guard) = tracing_appender::non_blocking::NonBlockingBuilder::default()
        .buffered_lines_limit(4096)
        .finish(std::fs::OpenOptions::new().create(true).append(true).open(log_path)?);
    let (non_blocking_stdout, _stdout_guard) = tracing_appender::non_blocking::NonBlockingBuilder::default()
        .buffered_lines_limit(4096)
        .finish(std::io::stdout());

    let env_filter = tracing_subscriber::EnvFilter::builder().parse_lossy(
        env::var("RUST_LOG")
            .as_deref()
            .unwrap_or("warn,ruffle=info,avm_trace=info"),
    );

    let subscriber = tracing_subscriber::registry()
        .with(env_filter)
        .with(Layer::new().with_writer(non_blocking_stdout))
        .with(Layer::new().with_writer(non_blocking_file).with_ansi(false));

    #[cfg(feature = "tracy")]
    let subscriber = {
        let tracy_subscriber = tracing_tracy::TracyLayer::new(tracy::RuffleTracyConfig::default());
        subscriber.with(tracy_subscriber)
    };

    subscriber.init();

    let result = App::new(preferences).and_then(|(mut app, event_loop)| {
        let result = event_loop.run_app(&mut app).context("Event loop failure");
        if let Some(error) = app.take_startup_error() {
            return Err(error);
        }
        result
    });

    #[cfg(windows)]
    if let Err(error) = &result {
        eprintln!("{:?}", error)
    }

    result
}

/// Move logs from config directory into proper log directory.
///
/// This exists because in older versions Ruffle created log files in the config directory.
///
/// TODO Remove this after some time.
fn migrate_logs(
    preferences: &GlobalPreferences,
    log_path: &std::path::Path,
) -> std::io::Result<()> {
    tracing::debug!("Migrating logs from config directory to log directory");
    let config_path = &preferences.cli.config;
    let paths = std::fs::read_dir(config_path)?;

    for dir in paths.flatten() {
        if dir.file_name().as_encoded_bytes().ends_with(b".log") {
            let src = dir.path();
            let dest = log_path.join(dir.file_name());
            tracing::info!(
                "Moving log file {} -> {}",
                src.to_string_lossy(),
                dest.to_string_lossy()
            );
            if let Err(err) = std::fs::rename(&src, &dest) {
                tracing::warn!(
                    "Failed to move log file {} -> {}: {err}",
                    src.to_string_lossy(),
                    dest.to_string_lossy()
                )
            }
        }
    }

    Ok(())
}
