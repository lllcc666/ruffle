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

/// Collects the next batch of actions to dispatch, honoring the tick budget.
///
/// Actions deferred by an earlier tick are dispatched first, so the batch order
/// matches the order in which the socket threads sent them. At least one action
/// is always taken when one is available, so a tiny budget can never starve the
/// queue.
fn take_socket_batch(
    pending: &mut VecDeque<SocketAction>,
    receiver: &Receiver<SocketAction>,
    limits: SocketDrainLimits,
    started: Instant,
) -> Vec<SocketAction> {
    let mut batch = Vec::new();
    let mut bytes = 0usize;

    loop {
        let over_budget = batch.len() >= limits.max_actions
            || bytes >= limits.max_bytes
            || (!batch.is_empty() && started.elapsed() >= limits.time);
        if over_budget {
            break;
        }

        let action = match pending.pop_front() {
            Some(action) => action,
            None => match receiver.try_recv() {
                Ok(action) => action,
                Err(_) => break,
            },
        };

        if let SocketAction::Data(_, data) = &action {
            bytes = bytes.saturating_add(data.len());
        }

        batch.push(action);
    }

    batch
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

        // Only take what fits in this tick; the rest stays queued (in order) for
        // the next one instead of stalling this frame.
        let batch = {
            let mut pending = context.sockets.pending.borrow_mut();
            take_socket_batch(
                &mut *pending,
                &context.sockets.receiver,
                limits,
                started,
            )
        };

        for action in batch {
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
        SocketAction, SocketDrainLimits, SocketHandle, sanitize_host, take_socket_batch,
    };
    use async_channel::unbounded;
    use slotmap::SlotMap;
    use std::collections::VecDeque;
    use std::time::{Duration, Instant};

    /// An opaque handle for the batches below; they only care about identity.
    fn test_handle() -> SocketHandle {
        let mut sockets: SlotMap<SocketHandle, ()> = SlotMap::with_key();
        sockets.insert(())
    }

    fn no_timeout() -> SocketDrainLimits {
        SocketDrainLimits::for_test(Duration::from_secs(60), 32, 1024 * 1024)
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

        let batch = take_socket_batch(&mut pending, &receiver, no_timeout(), Instant::now());

        // Deferred actions go first, and nothing is reordered or lost.
        assert_eq!(
            batch,
            vec![
                SocketAction::Data(handle, vec![1, 2]),
                SocketAction::Close(handle),
                SocketAction::Data(handle, vec![3]),
            ]
        );
        assert!(pending.is_empty());
        assert!(receiver.try_recv().is_err());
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
        let mut dispatched = Vec::new();
        loop {
            let batch = take_socket_batch(&mut pending, &receiver, limits, Instant::now());
            if batch.is_empty() {
                break;
            }
            assert!(
                batch.len() <= 3,
                "a tick dispatched {} actions, over its budget",
                batch.len()
            );
            dispatched.extend(batch);
        }

        assert_eq!(dispatched.len(), 8);
        for (index, action) in dispatched.iter().enumerate() {
            assert_eq!(*action, SocketAction::Data(handle, vec![index as u8]));
        }
    }

    #[test]
    fn byte_budget_stops_the_batch() {
        let handle = test_handle();
        let (sender, receiver) = unbounded();
        let limits = SocketDrainLimits::for_test(Duration::from_secs(60), 32, 4);

        for byte in 0..3u8 {
            sender
                .try_send(SocketAction::Data(handle, vec![byte; 3]))
                .unwrap();
        }

        let mut pending = VecDeque::new();
        let first = take_socket_batch(&mut pending, &receiver, limits, Instant::now());
        // Two 3-byte payloads fit in the 4-byte budget; the third does not.
        assert_eq!(first.len(), 2);

        let second = take_socket_batch(&mut pending, &receiver, limits, Instant::now());
        assert_eq!(second, vec![SocketAction::Data(handle, vec![2; 3])]);
        assert!(receiver.try_recv().is_err());
    }

    #[test]
    fn at_least_one_action_runs_with_an_exhausted_time_budget() {
        let handle = test_handle();
        let (sender, receiver) = unbounded();
        let limits = SocketDrainLimits::for_test(Duration::ZERO, 32, 1024 * 1024);
        for byte in 0..4u8 {
            sender
                .try_send(SocketAction::Data(handle, vec![byte]))
                .unwrap();
        }

        let mut pending = VecDeque::new();
        let batch = take_socket_batch(&mut pending, &receiver, limits, Instant::now());
        // A zero time budget still dispatches one action per tick, so the queue
        // always makes progress.
        assert_eq!(batch, vec![SocketAction::Data(handle, vec![0])]);
    }
}
