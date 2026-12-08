use crate::avm1::{
    Activation as Avm1Activation, ActivationIdentifier, ExecutionReason, Object as Avm1Object,
    globals::xml_socket::XmlSocket,
};
use crate::avm2::object::{EventObject, SocketObject};
use crate::avm2::{Activation as Avm2Activation, Avm2};
use crate::backend::navigator::NavigatorBackend;
use crate::context::UpdateContext;
use crate::string::AvmString;

use async_channel::{Receiver, Sender, unbounded};
use gc_arena::Collect;
use ruffle_macros::istr;
use slotmap::{SlotMap, new_key_type};
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    sync::OnceLock,
    time::{Duration, Instant},
};

new_key_type! {
    pub struct SocketHandle;
}

#[derive(Copy, Clone, Collect)]
#[collect(no_drop)]
enum SocketKind<'gc> {
    Avm2(SocketObject<'gc>),
    Avm1(Avm1Object<'gc>),
}

#[derive(Collect)]
#[collect(no_drop)]
struct Socket<'gc> {
    target: SocketKind<'gc>,
    sender: RefCell<Sender<Vec<u8>>>,
    connected: Cell<bool>,
}

impl<'gc> Socket<'gc> {
    fn new(target: SocketKind<'gc>, sender: Sender<Vec<u8>>) -> Self {
        Self {
            target,
            sender: RefCell::new(sender),
            connected: Cell::new(false),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum ConnectionState {
    Connected,
    Failed,
    TimedOut,
}

#[derive(Debug, PartialEq, Eq)]
pub enum SocketAction {
    Connect(SocketHandle, ConnectionState),
    Data(SocketHandle, Vec<u8>),
    Close(SocketHandle),
}

/// Per-tick limits used when draining queued [`SocketAction`]s.
///
/// Sockets deliver data on their own threads into an unbounded channel. If the
/// player stalls for a frame (or the network bursts), several megabytes of
/// packets can pile up; draining all of them in one tick runs every
/// ActionScript `socketData` handler back to back and pushes that frame far
/// past its budget. Spreading the dispatch over several ticks keeps frames
/// stable without dropping or reordering anything.
#[derive(Copy, Clone)]
struct SocketDrainLimits {
    /// Wall-clock budget for a single tick's dispatch.
    time: Duration,
    /// Maximum number of actions dispatched in a single tick.
    max_actions: usize,
    /// Maximum number of `Data` payload bytes dispatched in a single tick.
    max_bytes: usize,
}

impl SocketDrainLimits {
    /// 2.5 ms is roughly 7% of a 30 FPS frame.
    const DEFAULT_TIME: Duration = Duration::from_micros(2_500);
    const DEFAULT_MAX_ACTIONS: usize = 32;
    const DEFAULT_MAX_BYTES: usize = 256 * 1024;

    /// Reads the limits from the environment, falling back to the defaults.
    ///
    /// `MOLEHERO_SOCKET_BUDGET_MS` overrides the time budget and
    /// `MOLEHERO_SOCKET_MAX_ACTIONS` overrides the action budget.
    fn from_env() -> Self {
        static LIMITS: OnceLock<SocketDrainLimits> = OnceLock::new();
        *LIMITS.get_or_init(|| {
            let time = std::env::var("MOLEHERO_SOCKET_BUDGET_MS")
                .ok()
                .and_then(|value| value.trim().parse::<f64>().ok())
                .filter(|millis| millis.is_finite() && *millis > 0.0)
                .map(|millis| Duration::from_secs_f64(millis / 1000.0))
                .unwrap_or(Self::DEFAULT_TIME);
            let max_actions = std::env::var("MOLEHERO_SOCKET_MAX_ACTIONS")
                .ok()
                .and_then(|value| value.trim().parse::<usize>().ok())
                .filter(|actions| *actions > 0)
                .unwrap_or(Self::DEFAULT_MAX_ACTIONS);
            Self {
                time,
                max_actions,
                max_bytes: Self::DEFAULT_MAX_BYTES,
            }
        })
    }

    #[cfg(test)]
    fn for_test(time: Duration, max_actions: usize, max_bytes: usize) -> Self {
        Self {
            time,
            max_actions,
            max_bytes,
        }
    }
}

/// Upper bound on the queued actions, so a long stall cannot buffer an unbounded
/// number of packets. Anything above this stays in the channel and is picked up by
/// a later tick, which keeps the order intact.
const MAX_PENDING_SOCKET_ACTIONS: usize = 512;

/// Moves every already-received action into the pending queue.
///
/// This is a pure queue move, so the dispatch order still matches the order in
/// which the socket threads sent the actions.
fn refill_socket_pending(pending: &mut VecDeque<SocketAction>, receiver: &Receiver<SocketAction>) {
    while pending.len() < MAX_PENDING_SOCKET_ACTIONS {
        match receiver.try_recv() {
            Ok(action) => pending.push_back(action),
            Err(_) => break,
        }
    }
}

/// Returns `true` once this tick's socket dispatch budget is spent.
///
/// This is checked `after` each dispatch, so the time spent inside the
/// ActionScript `socketData` handlers is what counts. Measuring only the queue
/// pop always reported a few microseconds, which let a whole frame's worth of
/// work - including a synchronous `Loader.loadBytes` - through in one tick.
fn socket_budget_exhausted(
    dispatched: usize,
    data_bytes: usize,
    limits: SocketDrainLimits,
    elapsed: Duration,
) -> bool {
    dispatched >= limits.max_actions
        || data_bytes >= limits.max_bytes
        || elapsed >= limits.time
}

/// Manages the collection of Sockets.
#[derive(Collect)]
#[collect(no_drop)]
pub struct Sockets<'gc> {
    sockets: SlotMap<SocketHandle, Socket<'gc>>,

    /// Actions that were received but did not fit in a tick's budget.
    ///
    /// They are dispatched before anything still in `receiver`, which keeps the
    /// overall order identical to the order the socket threads sent them.
    #[collect(require_static)]
    pending: RefCell<VecDeque<SocketAction>>,

    #[collect(require_static)]
    receiver: Receiver<SocketAction>,
    #[collect(require_static)]
    sender: Sender<SocketAction>,
}

impl<'gc> Sockets<'gc> {
    pub fn empty() -> Self {
        let (sender, receiver) = unbounded();

        Self {
            sockets: SlotMap::with_key(),
            pending: RefCell::new(VecDeque::new()),
            receiver,
            sender,
        }
    }

    pub fn connect_avm2(
        &mut self,
        backend: &mut dyn NavigatorBackend,
        target: SocketObject<'gc>,
        host: String,
        port: u16,
    ) {
        let (sender, receiver) = unbounded();

        let socket = Socket::new(SocketKind::Avm2(target), sender);
        let handle = self.sockets.insert(socket);

        // NOTE: This call will send SocketAction::Connect to sender with connection status.
        backend.connect_socket(
            sanitize_host(&host).to_string(),
            port,
            Duration::from_millis(target.timeout().into()),
            handle,
            receiver,
            self.sender.clone(),
        );

        if let Some(existing_handle) = target.set_handle(handle) {
            // As written in the AS3 docs, we are supposed to close the existing connection,
            // when a new one is created.
            self.close(existing_handle)
        }
    }

    pub fn connect_avm1(
        &mut self,
        backend: &mut dyn NavigatorBackend,
        target: Avm1Object<'gc>,
        host: String,
        port: u16,
    ) {
        let (sender, receiver) = unbounded();

        let xml_socket = match XmlSocket::cast(target.into()) {
            Some(xml_socket) => xml_socket,
            None => return,
        };

        let socket = Socket::new(SocketKind::Avm1(target), sender);
        let handle = self.sockets.insert(socket);

        // NOTE: This call will send SocketAction::Connect to sender with connection status.
        backend.connect_socket(
            sanitize_host(&host).to_string(),
            port,
            Duration::from_millis(xml_socket.timeout().into()),
            handle,
            receiver,
            self.sender.clone(),
        );

        if let Some(existing_handle) = xml_socket.set_handle(handle) {
            // NOTE: AS2 docs don't specify what happens when connect is called with open connection,
            //       but we will close the existing connection anyway.
            self.close(existing_handle)
        }
    }

    pub fn is_connected(&self, handle: SocketHandle) -> bool {
        if let Some(socket) = self.sockets.get(handle) {
            socket.connected.get()
        } else {
            false
        }
    }

    pub fn send(&mut self, handle: SocketHandle, data: Vec<u8>) {
        if let Some(Socket { sender, .. }) = self.sockets.get_mut(handle) {
            // We use an unbounded socket, so this should only ever error if the channel is closed
            // (the receiver was dropped)
            if let Err(e) = sender.borrow().try_send(data) {
                tracing::error!("Failed to send data to socket: {:?}", e);
            }
        }
    }

    pub fn close_all(&mut self) {
        for (_, socket) in self.sockets.drain() {
            Self::close_internal(socket);
        }
    }

    pub fn close(&mut self, handle: SocketHandle) {
        if let Some(socket) = self.sockets.remove(handle) {
            Self::close_internal(socket);
        }
    }

    fn close_internal(socket: Socket) {
        let Socket {
            sender,
            target,
            connected: _,
        } = socket;

        drop(sender); // NOTE: By dropping the sender, the reading task will close automatically.

        // Clear the buffers if the connection was closed.
        match target {
            SocketKind::Avm1(target) => {
                let target = XmlSocket::cast(target.into()).expect("target should be XmlSocket");

                target.read_buffer().clear();
            }
            SocketKind::Avm2(target) => {
                target.read_buffer().clear();
                target.write_buffer().clear();
            }
        }
    }

    pub fn update_sockets(context: &mut UpdateContext<'gc>) {
        let limits = SocketDrainLimits::from_env();
        let started = Instant::now();

        // Move everything that has already been received into the queue first. The
        // queue is then drained one action at a time so that the time spent inside
        // each ActionScript callback can be charged against this tick's budget.
        {
            let mut pending = context.sockets.pending.borrow_mut();
            refill_socket_pending(&mut *pending, &context.sockets.receiver);
        }

        let mut dispatched = 0usize;
        let mut data_bytes = 0usize;

        loop {
            // Checked after the previous dispatch (and after any `continue`), so a
            // slow callback ends the tick instead of letting the rest of the queue
            // pile onto the same frame. The first action always runs, so an
            // exhausted budget can never starve the queue.
            if dispatched > 0
                && socket_budget_exhausted(dispatched, data_bytes, limits, started.elapsed())
            {
                break;
            }

            // Only borrow the queue for the pop: a callback can re-enter socket
            // code (close/write), so the borrow must never be held across dispatch.
            let action = {
                let mut pending = context.sockets.pending.borrow_mut();
                pending.pop_front()
            };

            let Some(action) = action else {
                break;
            };

            if let SocketAction::Data(_, data) = &action {
                data_bytes = data_bytes.saturating_add(data.len());
            }
            dispatched += 1;

            match action {
                SocketAction::Connect(handle, ConnectionState::Connected) => {
                    let target = match context.sockets.sockets.get(handle) {
                        Some(socket) => {
                            socket.connected.set(true);
                            socket.target
                        }
                        // Socket must have been closed before we could send event.
                        None => continue,
                    };

                    match target {
                        SocketKind::Avm2(target) => {
                            let activation = Avm2Activation::from_nothing(context);

                            let connect_evt =
                                EventObject::bare_default_event(activation.context, "connect");
                            Avm2::dispatch_event(activation.context, connect_evt, target.into());
                        }
                        SocketKind::Avm1(target) => {
                            let mut activation = Avm1Activation::from_stub(
                                context,
                                ActivationIdentifier::root("[XMLSocket]"),
                            );

                            let _ = target.call_method(
                                istr!("onConnect"),
                                &[true.into()],
                                &mut activation,
                                ExecutionReason::Special,
                            );
                        }
                    }
                }
                SocketAction::Connect(
                    handle,
                    ConnectionState::Failed | ConnectionState::TimedOut,
                ) => {
                    let target = match context.sockets.sockets.get(handle) {
                        Some(socket) => socket.target,
                        // Socket must have been closed before we could send event.
                        None => continue,
                    };

                    match target {
                        SocketKind::Avm2(target) => {
                            let mut activation = Avm2Activation::from_nothing(context);

                            let io_error_evt = EventObject::io_error_event(
                                &mut activation,
                                "Error #2031: Socket Error.",
                                2031,
                            );

                            Avm2::dispatch_event(activation.context, io_error_evt, target.into());
                        }
                        // TODO: Not sure if avm1 xmlsocket has a way to notify a error. (Probably should just fire connect event with success as false).
                        SocketKind::Avm1(target) => {
                            let mut activation = Avm1Activation::from_stub(
                                context,
                                ActivationIdentifier::root("[XMLSocket]"),
                            );

                            let _ = target.call_method(
                                istr!("onConnect"),
                                &[false.into()],
                                &mut activation,
                                ExecutionReason::Special,
                            );
                        }
                    }
                }
                SocketAction::Data(handle, data) => {
                    let target = match context.sockets.sockets.get(handle) {
                        Some(socket) => socket.target,
                        // Socket must have been closed before we could send event.
                        None => continue,
                    };

                    match target {
                        SocketKind::Avm2(target) => {
                            let mut activation = Avm2Activation::from_nothing(context);

                            let bytes_loaded = data.len();
                            {
                                let mut buffer = target.read_buffer();
                                // Reserve once so a burst doesn't reallocate the
                                // read buffer once per chunk.
                                buffer.reserve(data.len());
                                buffer.extend(data);
                            }

                            let progress_evt = EventObject::progress_event(
                                &mut activation,
                                "socketData",
                                bytes_loaded,
                                0, // NOTE: bytesTotal is not used by socketData event.
                            );

                            Avm2::dispatch_event(activation.context, progress_evt, target.into());
                        }
                        SocketKind::Avm1(target) => {
                            let mut activation = Avm1Activation::from_stub(
                                context,
                                ActivationIdentifier::root("[XMLSocket]"),
                            );

                            // NOTE: This is enforced in connect_avm1() function.
                            let xml_socket =
                                XmlSocket::cast(target.into()).expect("target should be XmlSocket");

                            // The read buffer should never contain null bytes at this point,
                            // since they are always processed immediately. Therefore, we
                            // only need to check the new data for null bytes.
                            let has_null = data.contains(&0);
                            {
                                let mut buffer = xml_socket.read_buffer();
                                buffer.reserve(data.len());
                                buffer.extend(data);
                            }

                            if has_null {
                                // Split the buffer into complete null-terminated messages in
                                // a single pass. Draining the front of the buffer once per
                                // message (as this used to do) memmoves the whole remaining
                                // buffer every time, which is quadratic on large, message
                                // dense payloads; compacting once at the end is linear and
                                // leaves the same unprocessed remainder behind.
                                let mut messages: Vec<Vec<u8>> = Vec::new();
                                {
                                    let mut buffer = std::mem::take(&mut *xml_socket.read_buffer());
                                    let mut consumed = 0;
                                    while let Some(offset) =
                                        buffer.range(consumed..).position(|&b| b == 0)
                                    {
                                        let end = consumed + offset;
                                        messages.push(
                                            buffer.range(consumed..end).copied().collect(),
                                        );
                                        consumed = end + 1;
                                    }
                                    buffer.drain(..consumed);
                                    *xml_socket.read_buffer() = buffer;
                                }

                                // We release the buffer borrow before each AS call to avoid
                                // conflicts if AS code accesses the socket.
                                for msg in messages {
                                    let msg = AvmString::new_utf8_bytes(activation.gc(), &msg);
                                    let _ = target.call_method(
                                        istr!("onData"),
                                        &[msg.into()],
                                        &mut activation,
                                        ExecutionReason::Special,
                                    );
                                }
                            }
                        }
                    }
                }
                SocketAction::Close(handle) => {
                    let target = match context.sockets.sockets.remove(handle) {
                        Some(socket) => {
                            socket.connected.set(false);
                            socket.target
                        }
                        // Socket must have been closed before we could send event.
                        None => continue,
                    };

                    match target {
                        SocketKind::Avm2(target) => {
                            // Clear the buffers if the connection was closed.
                            target.read_buffer().clear();
                            target.write_buffer().clear();

                            let close_evt = EventObject::bare_default_event(context, "close");
                            Avm2::dispatch_event(context, close_evt, target.into());
                        }
                        SocketKind::Avm1(target) => {
                            let mut activation = Avm1Activation::from_stub(
                                context,
                                ActivationIdentifier::root("[XMLSocket]"),
                            );

                            // Clear the read buffer if the connection was closed.
                            let socket =
                                XmlSocket::cast(target.into()).expect("target should be XmlSocket");

                            socket.read_buffer().clear();

                            let _ = target.call_method(
                                istr!("onClose"),
                                &[],
                                &mut activation,
                                ExecutionReason::Special,
                            );
                        }
                    }
                }
            }
        }
    }
}

/// Flash treats a socket host as a cstring, and stops reading at a null byte.
/// We need to account for this here.
fn sanitize_host(host: &str) -> &str {
    host.split('\0').next().unwrap()
}

#[cfg(test)]
mod tests {
    use super::{
        SocketAction, SocketDrainLimits, SocketHandle, refill_socket_pending, sanitize_host,
        socket_budget_exhausted,
    };
    use async_channel::unbounded;
    use slotmap::SlotMap;
    use std::collections::VecDeque;
    use std::time::Duration;

    /// An opaque handle for the batches below; they only care about identity.
    fn test_handle() -> SocketHandle {
        let mut sockets: SlotMap<SocketHandle, ()> = SlotMap::with_key();
        sockets.insert(())
    }

    /// Mirrors the dispatch loop of `Sockets::update_sockets` so that the budget
    /// behavior can be tested without an `UpdateContext`.
    fn simulate_tick(
        pending: &mut VecDeque<SocketAction>,
        limits: SocketDrainLimits,
        elapsed: &mut Duration,
        dispatch_cost: Duration,
    ) -> Vec<SocketAction> {
        let mut dispatched = Vec::new();
        let mut data_bytes = 0usize;

        loop {
            // Checked after the previous dispatch, exactly like `update_sockets`, so
            // callback time counts against this tick.
            if !dispatched.is_empty()
                && socket_budget_exhausted(dispatched.len(), data_bytes, limits, *elapsed)
            {
                break;
            }

            let Some(action) = pending.pop_front() else {
                break;
            };

            if let SocketAction::Data(_, data) = &action {
                data_bytes = data_bytes.saturating_add(data.len());
            }

            // Stand-in for dispatching the action to ActionScript.
            *elapsed += dispatch_cost;
            dispatched.push(action);
        }

        dispatched
    }

    #[test]
    fn truncate_host_at_null() {
        assert_eq!(
            sanitize_host("1.2.3.4\0nonsense that gets dropped\0"),
            "1.2.3.4"
        );
        assert_eq!(sanitize_host("\0nonsense"), "");
        assert_eq!(sanitize_host("host\0"), "host");
    }

    #[test]
    fn normal_host() {
        assert_eq!(sanitize_host("1.2.3.4"), "1.2.3.4");
    }

    #[test]
    fn fifo_order_is_preserved_across_ticks() {
        let handle = test_handle();
        let (sender, receiver) = unbounded();

        // Two actions were deferred by an earlier tick, one is still in the channel.
        let mut pending = VecDeque::from([
            SocketAction::Data(handle, vec![1, 2]),
            SocketAction::Close(handle),
        ]);
        sender
            .try_send(SocketAction::Data(handle, vec![3]))
            .unwrap();

        refill_socket_pending(&mut pending, &receiver);

        // Newly received actions are appended behind the deferred ones, and
        // nothing is reordered or lost.
        assert_eq!(
            Vec::from(pending),
            vec![
                SocketAction::Data(handle, vec![1, 2]),
                SocketAction::Close(handle),
                SocketAction::Data(handle, vec![3]),
            ]
        );
        assert!(receiver.try_recv().is_err());
    }

    #[test]
    fn dispatch_time_budget_defers_the_rest_of_the_queue() {
        let handle = test_handle();
        let (sender, receiver) = unbounded();
        let limits = SocketDrainLimits::for_test(Duration::from_millis(2), 32, 1024 * 1024);

        for byte in 0..3u8 {
            sender
                .try_send(SocketAction::Data(handle, vec![byte]))
                .unwrap();
        }

        let mut pending = VecDeque::new();
        refill_socket_pending(&mut pending, &receiver);

        // The callbacks are far more expensive than the whole tick's budget, as a
        // `socketData` handler that synchronously parses a SWF would be.
        let mut elapsed = Duration::ZERO;
        let first = simulate_tick(&mut pending, limits, &mut elapsed, Duration::from_millis(50));
        assert_eq!(first, vec![SocketAction::Data(handle, vec![0])]);
        assert_eq!(
            pending.len(),
            2,
            "the rest of the queue must wait for a later tick"
        );

        let mut elapsed = Duration::ZERO;
        let second = simulate_tick(&mut pending, limits, &mut elapsed, Duration::from_millis(50));
        assert_eq!(second, vec![SocketAction::Data(handle, vec![1])]);
        assert_eq!(
            Vec::from(pending),
            vec![SocketAction::Data(handle, vec![2])]
        );
    }

    #[test]
    fn action_budget_spreads_the_queue_over_ticks() {
        let handle = test_handle();
        let (sender, receiver) = unbounded();
        let limits = SocketDrainLimits::for_test(Duration::from_secs(60), 3, 1024 * 1024);

        for byte in 0..8u8 {
            sender
                .try_send(SocketAction::Data(handle, vec![byte]))
                .unwrap();
        }

        let mut pending = VecDeque::new();
        refill_socket_pending(&mut pending, &receiver);

        let mut dispatched = Vec::new();
        let mut elapsed = Duration::ZERO;
        loop {
            let tick = simulate_tick(&mut pending, limits, &mut elapsed, Duration::ZERO);
            if tick.is_empty() {
                break;
            }
            assert!(
                tick.len() <= 3,
                "a tick dispatched {} actions, over its budget",
                tick.len()
            );
            dispatched.extend(tick);
        }

        assert_eq!(dispatched.len(), 8);
        for (index, action) in dispatched.iter().enumerate() {
            assert_eq!(*action, SocketAction::Data(handle, vec![index as u8]));
        }
    }

    #[test]
    fn byte_budget_stops_after_crossing_the_limit() {
        let handle = test_handle();
        let (sender, receiver) = unbounded();
        let limits = SocketDrainLimits::for_test(Duration::from_secs(60), 32, 4);

        for byte in 0..3u8 {
            sender
                .try_send(SocketAction::Data(handle, vec![byte; 3]))
                .unwrap();
        }

        let mut pending = VecDeque::new();
        refill_socket_pending(&mut pending, &receiver);

        // Two 3-byte payloads are dispatched (6 bytes) before the 4-byte budget is
        // noticed; the third waits for the next tick.
        let mut elapsed = Duration::ZERO;
        let first = simulate_tick(&mut pending, limits, &mut elapsed, Duration::ZERO);
        assert_eq!(first.len(), 2);

        let second = simulate_tick(&mut pending, limits, &mut elapsed, Duration::ZERO);
        assert_eq!(second, vec![SocketAction::Data(handle, vec![2; 3])]);
        assert!(pending.is_empty());
    }

    #[test]
    fn at_least_one_action_runs_when_the_time_budget_is_zero() {
        let handle = test_handle();
        let (sender, receiver) = unbounded();
        let limits = SocketDrainLimits::for_test(Duration::ZERO, 32, 1024 * 1024);
        for byte in 0..4u8 {
            sender
                .try_send(SocketAction::Data(handle, vec![byte]))
                .unwrap();
        }

        let mut pending = VecDeque::new();
        refill_socket_pending(&mut pending, &receiver);

        let mut elapsed = Duration::ZERO;
        let tick = simulate_tick(&mut pending, limits, &mut elapsed, Duration::ZERO);
        // A zero time budget still dispatches one action per tick, so the queue
        // always makes progress.
        assert_eq!(tick, vec![SocketAction::Data(handle, vec![0])]);
        assert_eq!(pending.len(), 3);
    }
}
