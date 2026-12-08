use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use super::method::{Method, NativeMethodImpl};
use super::function::display_function;
use crate::string::WString;

static ENABLED: OnceLock<bool> = OnceLock::new();
static WINDOW_FRAMES: OnceLock<u64> = OnceLock::new();
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

pub fn is_enabled() -> bool {
    *ENABLED.get_or_init(|| {
        std::env::var("MOLEHERO_AVM2_PROFILE")
            .is_ok_and(|value| value == "1" || value.eq_ignore_ascii_case("true"))
    })
}

/// Number of player frames per profiling window; invalid or zero values use 1800.
pub fn profile_window_frames() -> u64 {
    *WINDOW_FRAMES.get_or_init(|| {
        std::env::var("MOLEHERO_AVM2_PROFILE_FRAMES")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .filter(|frames| *frames > 0)
            .unwrap_or(1800)
    })
}

pub(super) fn next_method_id() -> u64 {
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

#[derive(Default)]
struct Stats {
    name: String,
    calls: u64,
    inclusive: Duration,
    own: Duration,
}

struct Frame {
    id: u64,
    children: Duration,
}

#[derive(Default)]
struct State {
    stack: Vec<Frame>,
    methods: HashMap<u64, Stats>,
    native_ids: HashMap<usize, u64>,
    native_names: HashMap<usize, String>,
}

impl State {
    fn native_id(&mut self, address: usize) -> u64 {
        *self.native_ids.entry(address).or_insert_with(next_method_id)
    }

    fn enter(&mut self, id: u64) {
        self.stack.push(Frame { id, children: Duration::ZERO });
    }

    fn finish(&mut self, elapsed: Duration) {
        let Some(frame) = self.stack.pop() else { return };
        if let Some(parent) = self.stack.last_mut() {
            parent.children += elapsed;
        }
        if let Some(stats) = self.methods.get_mut(&frame.id) {
            stats.calls += 1;
            stats.inclusive += elapsed;
            stats.own += elapsed.saturating_sub(frame.children);
        }
    }

    fn take_rows(&mut self) -> Vec<(u64, Stats)> {
        let methods = std::mem::take(&mut self.methods);
        // Active frames still need a name and a destination when they finish.
        for frame in &self.stack {
            if let Some(stats) = methods.get(&frame.id) {
                self.methods.entry(frame.id).or_insert_with(|| Stats {
                    name: stats.name.clone(),
                    ..Stats::default()
                });
            }
        }
        methods.into_iter().filter(|(_, stats)| stats.calls != 0).collect()
    }
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

/// Associate a fast-call address with the first AVM2 method that resolves to it.
pub(super) fn register_native(method: NativeMethodImpl, avm_method: Method<'_>) {
    STATE.with(|state| {
        let mut state = state.borrow_mut();
        state.native_names.entry(method as usize).or_insert_with(|| {
            let mut name = WString::new();
            display_function(&mut name, avm_method);
            name.to_utf8_lossy().into_owned()
        });
    });
}

pub(super) struct Guard {
    start: Instant,
}

impl Guard {
    pub(super) fn enter(method: Method<'_>) -> Self {
        let id = method.profile_id();
        STATE.with(|state| {
            let mut state = state.borrow_mut();
            state.methods.entry(id).or_insert_with(|| {
                let mut name = WString::new();
                display_function(&mut name, method);
                Stats { name: name.to_utf8_lossy().into_owned(), ..Stats::default() }
            });
            state.enter(id);
        });
        Self { start: Instant::now() }
    }

    pub(super) fn enter_native(method: NativeMethodImpl) -> Self {
        let address = method as usize;
        STATE.with(|state| {
            let mut state = state.borrow_mut();
            let id = state.native_id(address);
            if !state.methods.contains_key(&id) {
                let name = state.native_names.get(&address)
                    .map(|name| format!("native {name}@0x{address:x}"))
                    .unwrap_or_else(|| format!("native@0x{address:x}"));
                state.methods.insert(id, Stats { name, ..Stats::default() });
            }
            state.enter(id);
        });
        Self { start: Instant::now() }
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        let elapsed = self.start.elapsed();
        STATE.with(|state| state.borrow_mut().finish(elapsed));
    }
}

pub fn take_top_hotspots_summary(top_n: usize) -> Option<String> {
    if !is_enabled() { return None; }
    STATE.with(|state| {
        let mut state = state.borrow_mut();
        let mut rows = state.take_rows();
        if rows.is_empty() { return None; }
        rows.sort_unstable_by(|a, b| b.1.own.cmp(&a.1.own).then_with(|| b.1.inclusive.cmp(&a.1.inclusive)));
        rows.truncate(top_n);
        let mut output = String::from("AVM2 hotspots (Function::exec and direct native calls; current thread; microseconds):");
        for (id, stats) in rows {
            use std::fmt::Write;
            let _ = write!(output, "\n{id} {} calls={} inclusive_us={} self_us={}", stats.name, stats.calls, stats.inclusive.as_micros(), stats.own.as_micros());
        }
        Some(output)
    })
}

/// Take this thread's current window and label it with the requesting player.
pub fn take_top_hotspots_summary_for_player(player_id: u64, top_n: usize) -> Option<String> {
    take_top_hotspots_summary(top_n).map(|summary| format!("player_id={player_id} {summary}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_self_time_excludes_children() {
        let mut state = State::default();
        state.methods.insert(1, Stats::default());
        state.methods.insert(2, Stats::default());
        state.enter(1);
        state.enter(2);
        state.finish(Duration::from_micros(30));
        state.finish(Duration::from_micros(100));
        assert_eq!(state.methods[&1].inclusive, Duration::from_micros(100));
        assert_eq!(state.methods[&1].own, Duration::from_micros(70));
        assert_eq!(state.methods[&2].own, Duration::from_micros(30));
        assert_eq!(state.methods[&1].calls, 1);
    }

    #[test]
    fn direct_native_time_is_separate_and_subtracted_from_parent() {
        let mut state = State::default();
        let parent = next_method_id();
        let native = state.native_id(0x1234);
        assert_ne!(parent, native);
        assert_eq!(state.native_id(0x1234), native);
        state.methods.insert(parent, Stats::default());
        state.methods.insert(native, Stats::default());
        state.enter(parent);
        state.enter(native);
        state.finish(Duration::from_micros(30));
        state.finish(Duration::from_micros(100));
        assert_eq!(state.methods[&parent].own, Duration::from_micros(70));
        assert_eq!(state.methods[&native].own, Duration::from_micros(30));
        assert_eq!(state.take_rows().len(), 2);
        assert!(state.methods.is_empty());
        assert_eq!(state.native_id(0x1234), native);
    }

    #[test]
    fn window_discards_inactive_methods_and_preserves_recursive_frames() {
        let mut state = State::default();
        state.methods.insert(1, Stats { name: "recursive".into(), ..Stats::default() });
        state.methods.insert(2, Stats { name: "completed".into(), ..Stats::default() });
        state.enter(1);
        state.enter(1);
        state.finish(Duration::from_micros(30));
        state.enter(2);
        state.finish(Duration::from_micros(10));

        let rows = state.take_rows();
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().any(|(id, stats)| *id == 1 && stats.calls == 1));
        assert!(rows.iter().any(|(id, stats)| *id == 2 && stats.calls == 1));
        assert_eq!(state.methods.len(), 1);
        assert_eq!(state.methods[&1].name, "recursive");
        assert_eq!(state.methods[&1].calls, 0);

        state.finish(Duration::from_micros(100));
        assert_eq!(state.methods[&1].calls, 1);
        assert_eq!(state.methods[&1].own, Duration::from_micros(60));
        assert_eq!(state.methods[&1].inclusive, Duration::from_micros(100));
        assert_eq!(state.take_rows().len(), 1);
        assert!(state.methods.is_empty());
    }
}
