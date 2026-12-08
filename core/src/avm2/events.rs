//! Core event structure

use crate::avm2::Avm2;
use crate::avm2::activation::Activation;
use crate::avm2::function::FunctionArgs;
use crate::avm2::globals::slots::flash_events_event_dispatcher as slots;
use crate::avm2::object::{EventObject, FunctionObject, FunctionObjectWeak, Object, TObject as _};
use crate::display_object::TDisplayObject;
use crate::string::AvmString;
use fnv::FnvHashMap;
use gc_arena::{Collect, Gc, Mutation};
use smallvec::SmallVec;
use std::collections::BTreeMap;

/// Which phase of event dispatch is currently occurring.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum EventPhase {
    /// The event has yet to be fired on the target and is descending the
    /// ancestors of the event target.
    Capturing = 1,

    /// The event is currently firing on the target.
    AtTarget = 2,

    /// The event has already fired on the target and is ascending the
    /// ancestors of the event target.
    Bubbling = 3,
}

/// How this event is allowed to propagate.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum PropagationMode {
    /// Propagate events normally.
    Allow,

    /// Stop capturing or bubbling events.
    Stop,

    /// Stop running event handlers altogether.
    StopImmediate,
}

/// Represents data fields of an event that can be fired on an object that
/// implements `IEventDispatcher`.
#[derive(Clone, Collect)]
#[collect(no_drop)]
pub struct Event<'gc> {
    /// Whether the event "bubbles" - fires on its parents after it
    /// fires on the child.
    bubbles: bool,

    /// Whether the event has a default response that an event handler
    /// can request to not occur.
    cancelable: bool,

    /// Whether the event's default response has been cancelled.
    cancelled: bool,

    /// Whether event propagation has stopped.
    #[collect(require_static)]
    propagation: PropagationMode,

    /// The object currently having its event handlers invoked.
    current_target: Option<Object<'gc>>,

    /// The current event phase.
    #[collect(require_static)]
    event_phase: EventPhase,

    /// The object this event was dispatched on.
    target: Option<Object<'gc>>,

    /// The name of the event being triggered.
    event_type: AvmString<'gc>,
}

impl<'gc> Event<'gc> {
    /// Construct a new event of a given type.
    pub fn new(event_type: AvmString<'gc>) -> Self {
        Event {
            bubbles: false,
            cancelable: false,
            cancelled: false,
            propagation: PropagationMode::Allow,
            current_target: None,
            event_phase: EventPhase::AtTarget,
            target: None,
            event_type,
        }
    }

    pub fn event_type(&self) -> AvmString<'gc> {
        self.event_type
    }

    pub fn set_event_type(&mut self, event_type: AvmString<'gc>) {
        self.event_type = event_type;
    }

    pub fn is_bubbling(&self) -> bool {
        self.bubbles
    }

    pub fn set_bubbles(&mut self, bubbling: bool) {
        self.bubbles = bubbling;
    }

    pub fn is_cancelable(&self) -> bool {
        self.cancelable
    }

    pub fn set_cancelable(&mut self, cancelable: bool) {
        self.cancelable = cancelable;
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled
    }

    pub fn cancel(&mut self) {
        if self.cancelable {
            self.cancelled = true;
        }
    }

    pub fn is_propagation_stopped(&self) -> bool {
        self.propagation != PropagationMode::Allow
    }

    pub fn stop_propagation(&mut self) {
        if self.propagation != PropagationMode::StopImmediate {
            self.propagation = PropagationMode::Stop;
        }
    }

    pub fn is_propagation_stopped_immediately(&self) -> bool {
        self.propagation == PropagationMode::StopImmediate
    }

    pub fn stop_immediate_propagation(&mut self) {
        self.propagation = PropagationMode::StopImmediate;
    }

    pub fn phase(&self) -> EventPhase {
        self.event_phase
    }

    pub fn set_phase(&mut self, phase: EventPhase) {
        self.event_phase = phase;
    }

    pub fn target(&self) -> Option<Object<'gc>> {
        self.target
    }

    pub fn set_target(&mut self, target: Object<'gc>) {
        self.target = Some(target)
    }

    pub fn current_target(&self) -> Option<Object<'gc>> {
        self.current_target
    }

    pub fn set_current_target(&mut self, current_target: Object<'gc>) {
        self.current_target = Some(current_target)
    }
}

/// A set of handlers organized by event type, priority, and order added.
#[derive(Clone, Collect)]
#[collect(no_drop)]
pub struct DispatchList<'gc>(FnvHashMap<AvmString<'gc>, BTreeMap<i32, Vec<EventHandler<'gc>>>>);

impl<'gc> DispatchList<'gc> {
    /// Construct a new dispatch list.
    pub fn new() -> Self {
        Self(Default::default())
    }

    /// Get all of the event handlers for a given event type, if such a type
    /// exists.
    fn get_event(&self, event: AvmString<'gc>) -> Option<&BTreeMap<i32, Vec<EventHandler<'gc>>>> {
        self.0.get(&event)
    }

    /// Get a single priority level of event handlers for a given event type,
    /// for mutation.
    fn get_event_priority_mut(
        &mut self,
        event: AvmString<'gc>,
        priority: i32,
    ) -> &mut Vec<EventHandler<'gc>> {
        self.0
            .entry(event)
            .or_default()
            .entry(priority)
            .or_default()
    }

    pub fn add_event_listener(
        &mut self,
        event: AvmString<'gc>,
        priority: i32,
        handler: FunctionObject<'gc>,
        use_capture: bool,
        use_weak_reference: bool,
        mc: &Mutation<'gc>,
    ) {
        if let Some(sheaf) = self.0.get_mut(&event) {
            let mut duplicate = false;
            for handlers in sheaf.values_mut() {
                handlers.retain(|existing| {
                    if let Some(function) = existing.upgrade(mc) {
                        duplicate |= existing.use_capture == use_capture
                            && std::ptr::eq(function.as_ptr(), handler.as_ptr());
                        true
                    } else {
                        false
                    }
                });
            }
            if duplicate {
                return;
            }
        }
        let handler = if use_weak_reference {
            Listener::Weak(FunctionObjectWeak(Gc::downgrade(handler.0)))
        } else {
            Listener::Strong(handler)
        };
        self.get_event_priority_mut(event, priority)
            .push(EventHandler { handler, use_capture });
    }

    pub fn remove_event_listener(
        &mut self,
        event: AvmString<'gc>,
        handler: FunctionObject<'gc>,
        use_capture: bool,
        mc: &Mutation<'gc>,
    ) {
        if let Some(sheaf) = self.0.get_mut(&event) {
            for handlers in sheaf.values_mut() {
                handlers.retain(|existing| {
                    existing.upgrade(mc).is_some_and(|function| {
                        existing.use_capture != use_capture
                            || !std::ptr::eq(function.as_ptr(), handler.as_ptr())
                    })
                });
            }
        }
    }

    pub fn has_event_listener(&self, event: AvmString<'gc>, mc: &Mutation<'gc>) -> bool {
        self.get_event(event).is_some_and(|sheaf| {
            sheaf.values().any(|handlers| handlers.iter().any(|handler| handler.upgrade(mc).is_some()))
        })
    }

    pub fn iter_event_handlers<'a>(
        &'a self,
        event: AvmString<'gc>,
        use_capture: bool,
        mc: &'a Mutation<'gc>,
    ) -> impl 'a + Iterator<Item = FunctionObject<'gc>> {
        self.get_event(event)
            .into_iter()
            .flat_map(|sheaf| sheaf.iter().rev())
            .flat_map(|(_priority, handlers)| handlers.iter())
            .filter(move |handler| handler.use_capture == use_capture)
            .filter_map(move |handler| handler.upgrade(mc))
    }
}

impl Default for DispatchList<'_> {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Copy, Collect)]
#[collect(no_drop)]
enum Listener<'gc> {
    Strong(FunctionObject<'gc>),
    Weak(FunctionObjectWeak<'gc>),
}

#[derive(Clone, Collect)]
#[collect(no_drop)]
struct EventHandler<'gc> {
    handler: Listener<'gc>,
    use_capture: bool,
}

impl<'gc> EventHandler<'gc> {
    fn upgrade(&self, mc: &Mutation<'gc>) -> Option<FunctionObject<'gc>> {
        match self.handler {
            Listener::Strong(handler) => Some(handler),
            Listener::Weak(handler) => handler.0.upgrade(mc).map(FunctionObject),
        }
    }
}

/// Retrieve the parent of a given `EventDispatcher`.
///
/// `EventDispatcher` does not provide a generic way for it's subclasses to
/// indicate ancestry. Instead, only specific event targets provide a hierarchy
/// to traverse. If no hierarchy is available, this returns `None`, as if the
/// target had no parent.
pub fn parent_of(target: Object<'_>) -> Option<Object<'_>> {
    if let Some(dobj) = target.as_display_object()
        && let Some(dparent) = dobj.parent()
        && let Some(parent) = dparent.object2()
    {
        return Some(parent.into());
    }

    None
}

/// Call all of the event handlers on a given target.
///
/// The `target` is the current target of the `event`. `event` must be a valid
/// `EventObject`, or this function will panic. You must have already set the
/// event's phase to match what targets you are dispatching to, or you will
/// call the wrong handlers.
fn dispatch_event_to_target<'gc>(
    activation: &mut Activation<'_, 'gc>,
    dispatcher: Object<'gc>,
    real_target: Object<'gc>,
    current_target: Object<'gc>,
    event: EventObject<'gc>,
    simulate_dispatch: bool,
) {
    let dispatch_list = dispatcher.get_slot(slots::DISPATCH_LIST).as_object();

    if dispatch_list.is_none() {
        // Objects with no dispatch list act as if they had an empty one
        return;
    }

    let dispatch_list = dispatch_list.unwrap();

    let mut evtmut = event.event_mut(activation.gc());
    let name = evtmut.event_type();
    let use_capture = evtmut.phase() == EventPhase::Capturing;

    let handlers: SmallVec<[FunctionObject<'gc>; 2]> = dispatch_list
        .as_dispatch()
        .expect("Internal dispatch list is missing during dispatch!")
        .iter_event_handlers(name, use_capture, activation.gc())
        .collect();

    if !handlers.is_empty() {
        evtmut.set_target(real_target);
        evtmut.set_current_target(current_target);
    }

    drop(evtmut);

    if simulate_dispatch {
        return;
    }

    for handler in handlers.iter() {
        if event.event().is_propagation_stopped_immediately() {
            break;
        }

        let global = activation.context.avm2.toplevel_global_object().unwrap();

        let args = &[event.into()];
        let result = handler.call(activation, global.into(), FunctionArgs::from_slice(args));
        if let Err(err) = result {
            let event_name = event.event().event_type();

            Avm2::uncaught_error(
                activation,
                None, // TODO we need to set this, but how?
                err,
                &format!("Error dispatching event \"{}\"", event_name),
            );
        }
    }
}

pub fn dispatch_event<'gc>(
    activation: &mut Activation<'_, 'gc>,
    this: Object<'gc>,
    event: EventObject<'gc>,
    simulate_dispatch: bool,
) -> bool {
    let target = this.get_slot(slots::TARGET).as_object().unwrap_or(this);

    let mut ancestor_list: SmallVec<[Object<'gc>; 16]> = SmallVec::new();
    // Edge case - during button construction, we fire bubbling events for objects
    // that are in the hierarchy (and have `DisplayObject.stage` return the actual stage),
    // but do not yet have their *parent* object constructed. As a result, we walk through
    // the parent DisplayObject hierarchy, only adding ancestors that have objects constructed.
    let mut parent = target.as_display_object().and_then(|dobj| dobj.parent());
    while let Some(parent_dobj) = parent {
        if let Some(parent_obj) = parent_dobj.object2() {
            ancestor_list.push(parent_obj.into());
        }
        parent = parent_dobj.parent();
    }

    event
        .event_mut(activation.gc())
        .set_phase(EventPhase::Capturing);

    for ancestor in ancestor_list.iter().rev() {
        if event.event().is_propagation_stopped() {
            break;
        }

        dispatch_event_to_target(
            activation,
            *ancestor,
            target,
            *ancestor,
            event,
            simulate_dispatch,
        );
    }

    event
        .event_mut(activation.gc())
        .set_phase(EventPhase::AtTarget);

    if !event.event().is_propagation_stopped() {
        dispatch_event_to_target(activation, this, target, target, event, simulate_dispatch);
    }

    event
        .event_mut(activation.context.gc_context)
        .set_phase(EventPhase::Bubbling);

    if event.event().is_bubbling() {
        for ancestor in ancestor_list.iter() {
            if event.event().is_propagation_stopped() {
                break;
            }

            dispatch_event_to_target(
                activation,
                *ancestor,
                target,
                *ancestor,
                event,
                simulate_dispatch,
            );
        }
    }

    // If the target is set, the event was handled
    event.event().target.is_some()
}

/// Like `dispatch_event`, but does not run the Capturing and Bubbling phases,
/// and dispatches the event regardless of whether propagation has been stopped.
/// This matches FP's event broadcasting logic.
pub fn broadcast_event<'gc>(
    activation: &mut Activation<'_, 'gc>,
    this: Object<'gc>,
    event: EventObject<'gc>,
) {
    let target = this.get_slot(slots::TARGET).as_object().unwrap_or(this);

    event
        .event_mut(activation.gc())
        .set_phase(EventPhase::AtTarget);

    dispatch_event_to_target(activation, this, target, target, event, false);
}

#[cfg(test)]
mod reentrant_weak_listener_tests {
    use super::*;
    use crate::avm2::globals::flash::events::event_dispatcher;
    use crate::avm2::method::{Method, MethodAssociation, NativeMethodImpl};
    use crate::avm2::object::ScriptObject;
    use crate::avm2::scope::ScopeChain;
    use crate::avm2::script::TranslationUnit;
    use crate::avm2::value::Value;
    use crate::avm2::Error;
    use crate::player::PlayerBuilder;
    use std::cell::RefCell;
    use swf::avm2::types::{AbcFile, ConstantPool, Index, Method as AbcMethod, MethodFlags};

    thread_local! { static CALLS: RefCell<Vec<char>> = const { RefCell::new(Vec::new()) }; }

    fn callback_a<'gc>(activation: &mut Activation<'_, 'gc>, receiver: Value<'gc>, _args: FunctionArgs<'_, 'gc>) -> Result<Value<'gc>, Error<'gc>> {
        let first = CALLS.with(|calls| { let mut calls = calls.borrow_mut(); calls.push('A'); calls.len() == 1 });
        if first {
            let state = receiver.as_object().unwrap();
            let target_name = AvmString::new_utf8(activation.gc(), "target");
            let b_name = AvmString::new_utf8(activation.gc(), "b");
            let c_name = AvmString::new_utf8(activation.gc(), "c");
            let target = state.get_dynamic_property(target_name).unwrap().as_object().unwrap();
            let b = state.get_dynamic_property(b_name).unwrap().as_object().unwrap().as_function_object().unwrap();
            let c = state.get_dynamic_property(c_name).unwrap().as_object().unwrap().as_function_object().unwrap();
            let event_type = AvmString::new_utf8(activation.gc(), "reentrant");
            let dispatch = target.get_slot(slots::DISPATCH_LIST).as_object().unwrap();
            {
                let mut list = dispatch.as_dispatch_mut(activation.gc()).unwrap();
                list.remove_event_listener(event_type, b, false, activation.gc());
                list.add_event_listener(event_type, 0, c, false, true, activation.gc());
            }
            let nested = EventObject::bare_default_event(activation.context, "reentrant");
            dispatch_event(activation, target, nested, false);
        }
        Ok(Value::Undefined)
    }

    fn callback_b<'gc>(_activation: &mut Activation<'_, 'gc>, _receiver: Value<'gc>, _args: FunctionArgs<'_, 'gc>) -> Result<Value<'gc>, Error<'gc>> {
        CALLS.with(|calls| calls.borrow_mut().push('B'));
        Ok(Value::Undefined)
    }

    fn callback_c<'gc>(_activation: &mut Activation<'_, 'gc>, _receiver: Value<'gc>, _args: FunctionArgs<'_, 'gc>) -> Result<Value<'gc>, Error<'gc>> {
        CALLS.with(|calls| calls.borrow_mut().push('C'));
        Ok(Value::Undefined)
    }

    static CALLBACKS: [Option<NativeMethodImpl>; 3] = [Some(callback_a), Some(callback_b), Some(callback_c)];

    macro_rules! phase_callback {
        ($name:ident, $marker:expr) => {
            fn $name<'gc>(
                _activation: &mut Activation<'_, 'gc>,
                _receiver: Value<'gc>,
                _args: FunctionArgs<'_, 'gc>,
            ) -> Result<Value<'gc>, Error<'gc>> {
                CALLS.with(|calls| calls.borrow_mut().push($marker));
                Ok(Value::Undefined)
            }
        };
    }
    phase_callback!(root_capture, 'A');
    phase_callback!(parent_capture, 'B');
    phase_callback!(target_handler, 'C');
    phase_callback!(parent_bubble, 'D');
    phase_callback!(root_bubble, 'E');
    static PHASE_CALLBACKS: [Option<NativeMethodImpl>; 5] = [
        Some(root_capture), Some(parent_capture), Some(target_handler),
        Some(parent_bubble), Some(root_bubble),
    ];

    #[test]
    fn callbacks_mutate_weak_listeners_and_reenter_dispatch() {
        CALLS.with(|calls| calls.borrow_mut().clear());
        let player = PlayerBuilder::new().build();
        player.lock().unwrap().mutate_with_update_context(|context| {
            let domain = context.avm2.playerglobals_domain();
            let mut activation = Activation::from_domain(context, domain);
            let abc = AbcFile {
                major_version: 46, minor_version: 16,
                constant_pool: ConstantPool { ints: vec![], uints: vec![], doubles: vec![], strings: vec![], namespaces: vec![], namespace_sets: vec![], multinames: vec![] },
                methods: (0..3).map(|_| AbcMethod { name: Index::new(0), params: vec![], return_type: Index::new(0), flags: MethodFlags::NATIVE, body: None }).collect(),
                metadata: vec![], instances: vec![], classes: vec![], scripts: vec![], method_bodies: vec![],
            };
            let movie = *activation.context.root_swf;
            let unit = TranslationUnit::from_abc(abc, domain, None, movie, activation.gc());
            let previous = std::mem::replace(&mut activation.context.avm2.native_method_table, &CALLBACKS);
            let methods: Vec<_> = (0..3).map(|index| {
                let method = Method::from_method_index(unit, Index::new(index), true, &mut activation).unwrap();
                method.associate(&mut activation, MethodAssociation::freestanding()).unwrap();
                method
            }).collect();
            activation.context.avm2.native_method_table = previous;
            let class = activation.avm2().classes().eventdispatcher;
            let target = class.construct(&mut activation, &[]).unwrap().as_object().unwrap();
            let state = ScriptObject::new_object(activation.context);
            let functions: Vec<_> = methods.into_iter().map(|method| FunctionObject::from_method(activation.context, method, ScopeChain::new(domain), Some(state.into()), None)).collect();
            for (name, value) in [("target", target.into()), ("a", functions[0].into()), ("b", functions[1].into()), ("c", functions[2].into())] {
                let key = AvmString::new_utf8(activation.gc(), name);
                state.set_dynamic_property(key, value, activation.gc());
            }
            let event_type = AvmString::new_utf8(activation.gc(), "reentrant");
            for (function, priority) in [(functions[0], 1), (functions[1], 0)] {
                let args = [event_type.into(), function.into(), false.into(), priority.into(), true.into()];
                event_dispatcher::add_event_listener(&mut activation, target.into(), FunctionArgs::from_slice(&args)).unwrap();
            }
            let event = EventObject::bare_default_event(activation.context, "reentrant");
            dispatch_event(&mut activation, target, event, false);
            CALLS.with(|calls| assert_eq!(&*calls.borrow(), &['A', 'A', 'C', 'B']));
        });
    }

    #[test]
    fn display_tree_captures_then_bubbles_in_order() {
        CALLS.with(|calls| calls.borrow_mut().clear());
        let player = PlayerBuilder::new().build();
        player.lock().unwrap().mutate_with_update_context(|context| {
            let domain = context.avm2.playerglobals_domain();
            let mut activation = Activation::from_domain(context, domain);
            let abc = AbcFile {
                major_version: 46, minor_version: 16,
                constant_pool: ConstantPool { ints: vec![], uints: vec![], doubles: vec![], strings: vec![], namespaces: vec![], namespace_sets: vec![], multinames: vec![] },
                methods: (0..5).map(|_| AbcMethod { name: Index::new(0), params: vec![], return_type: Index::new(0), flags: MethodFlags::NATIVE, body: None }).collect(),
                metadata: vec![], instances: vec![], classes: vec![], scripts: vec![], method_bodies: vec![],
            };
            let movie = *activation.context.root_swf;
            let unit = TranslationUnit::from_abc(abc, domain, None, movie, activation.gc());
            let previous = std::mem::replace(&mut activation.context.avm2.native_method_table, &PHASE_CALLBACKS);
            let methods: Vec<_> = (0..5).map(|index| {
                let method = Method::from_method_index(unit, Index::new(index), true, &mut activation).unwrap();
                method.associate(&mut activation, MethodAssociation::freestanding()).unwrap();
                method
            }).collect();
            activation.context.avm2.native_method_table = previous;
            let sprite = activation.avm2().classes().sprite;
            let root = sprite.construct(&mut activation, &[]).unwrap().as_object().unwrap();
            let parent = sprite.construct(&mut activation, &[]).unwrap().as_object().unwrap();
            let target = sprite.construct(&mut activation, &[]).unwrap().as_object().unwrap();
            parent.as_display_object().unwrap().set_parent(activation.context, root.as_display_object());
            target.as_display_object().unwrap().set_parent(activation.context, parent.as_display_object());
            let functions: Vec<_> = methods.into_iter().map(|method| {
                FunctionObject::from_method(activation.context, method, ScopeChain::new(domain), None, None)
            }).collect();
            let event_type = AvmString::new_utf8(activation.gc(), "phases");
            for (object, function, capture) in [
                (root, functions[0], true), (parent, functions[1], true),
                (target, functions[2], false), (parent, functions[3], false),
                (root, functions[4], false),
            ] {
                // Direct native calls must include the optional arguments that AVM2 normally supplies.
                let args = [event_type.into(), function.into(), capture.into(), 0.into(), false.into()];
                event_dispatcher::add_event_listener(&mut activation, object.into(), FunctionArgs::from_slice(&args)).unwrap();
            }
            let event = EventObject::bare_event(activation.context, "phases", true, false);
            dispatch_event(&mut activation, target, event, false);
            CALLS.with(|calls| assert_eq!(&*calls.borrow(), &['A', 'B', 'C', 'D', 'E']));
        });
    }
}
