//! Function object impl

use crate::avm2::Error;
use crate::avm2::activation::Activation;
use crate::avm2::error::make_error_1064;
use crate::avm2::function::{BoundMethod, FunctionArgs};
use crate::avm2::method::Method;
use crate::avm2::object::script_object::{ScriptObject, ScriptObjectData};
use crate::avm2::object::{ClassObject, Object, TObject};
use crate::avm2::scope::ScopeChain;
use crate::avm2::value::Value;
use crate::context::UpdateContext;
use crate::string::AvmString;
use core::fmt;
use gc_arena::barrier::unlock;
use gc_arena::{Collect, Gc, GcWeak, Mutation, lock::Lock};
use ruffle_common::utils::HasPrefixField;
use ruffle_macros::istr;

/// An Object which can be called to execute its function code.
#[derive(Collect, Clone, Copy)]
#[collect(no_drop)]
pub struct FunctionObject<'gc>(pub Gc<'gc, FunctionObjectData<'gc>>);

#[derive(Collect, Clone, Copy, Debug)]
#[collect(no_drop)]
pub struct FunctionObjectWeak<'gc>(pub GcWeak<'gc, FunctionObjectData<'gc>>);

impl fmt::Debug for FunctionObject<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FunctionObject")
            .field("ptr", &Gc::as_ptr(self.0))
            .field("name", &self.0.exec.debug_full_name())
            .finish()
    }
}

#[derive(Collect, Clone, HasPrefixField)]
#[collect(no_drop)]
#[repr(C, align(8))]
pub struct FunctionObjectData<'gc> {
    /// Base script object
    base: ScriptObjectData<'gc>,

    /// Executable code
    exec: BoundMethod<'gc>,

    /// Attached prototype (note: not the same thing as base object's proto)
    prototype: Lock<Option<Object<'gc>>>,
}

impl<'gc> FunctionObject<'gc> {
    /// Construct a function from an ABC method and the current closure scope.
    ///
    /// This associated constructor will also create and initialize an empty
    /// `Object` prototype for the function. The given `receiver`, if supplied,
    /// will override any user-specified `this` parameter.
    ///
    /// It is the caller's responsibility to ensure that the `receiver` passed
    /// to this method is not Value::Null or Value::Undefined.
    pub fn from_method(
        context: &mut UpdateContext<'gc>,
        method: Method<'gc>,
        scope: ScopeChain<'gc>,
        receiver: Option<Value<'gc>>,
        bound_superclass_object: Option<ClassObject<'gc>>,
    ) -> FunctionObject<'gc> {
        let fn_class = context.avm2.classes().function;
        let exec = BoundMethod::from_method(method, scope, receiver, bound_superclass_object);

        let es3_proto = ScriptObject::new_object(context);

        let function_object = FunctionObject(Gc::new(
            context.gc(),
            FunctionObjectData {
                base: ScriptObjectData::new(fn_class),
                exec,
                prototype: Lock::new(Some(es3_proto)),
            },
        ));

        let constructor_prop = istr!(context, "constructor");

        // Set the constructor property on the prototype to point back to this function
        es3_proto.set_dynamic_property(constructor_prop, function_object.into(), context.gc());
        es3_proto.set_local_property_is_enumerable(context.gc(), constructor_prop, false);

        function_object
    }

    pub fn call(
        self,
        activation: &mut Activation<'_, 'gc>,
        receiver: Value<'gc>,
        arguments: FunctionArgs<'_, 'gc>,
    ) -> Result<Value<'gc>, Error<'gc>> {
        let exec = &self.0.exec;

        exec.exec(receiver, arguments, activation, Some(self))
    }

    pub fn construct(
        self,
        activation: &mut Activation<'_, 'gc>,
        arguments: FunctionArgs<'_, 'gc>,
    ) -> Result<Object<'gc>, Error<'gc>> {
        let method = self.0.exec.as_method();
        if method.bound_class().is_some() {
            // If the Method is class-bound, attempting to construct it throws
            // an error
            return Err(make_error_1064(activation, method));
        }

        let object_class = activation.avm2().classes().object;

        let prototype = if let Some(proto) = self.prototype() {
            proto
        } else {
            let proto = object_class.prototype();
            self.set_prototype(Some(proto), activation.gc());
            proto
        };

        let instance = ScriptObject::custom_object(
            activation.gc(),
            object_class.inner_class_definition(),
            Some(prototype),
            object_class.instance_vtable(),
        );

        let result = self.call(activation, instance.into(), arguments)?;

        // If the constructor returns an object, use that instead of the created instance
        // TODO: avmplus returns null here if the constructor returns null
        if let Value::Object(obj) = result {
            Ok(obj)
        } else {
            Ok(instance)
        }
    }

    pub fn prototype(self) -> Option<Object<'gc>> {
        self.0.prototype.get()
    }

    pub fn set_prototype(&self, proto: Option<Object<'gc>>, mc: &Mutation<'gc>) {
        unlock!(Gc::write(mc, self.0), FunctionObjectData, prototype).set(proto);
    }

    pub fn executable(&self) -> &BoundMethod<'gc> {
        &self.0.exec
    }
}

impl<'gc> TObject<'gc> for FunctionObject<'gc> {
    fn gc_base(&self) -> Gc<'gc, ScriptObjectData<'gc>> {
        HasPrefixField::as_prefix_gc(self.0)
    }

    fn to_string(&self, mc: &Mutation<'gc>) -> AvmString<'gc> {
        let method = self.0.exec.as_method();
        let method_index = method.abc_method_index();

        AvmString::new_utf8(mc, format!("[object Function-{method_index}]"))
    }
}

#[cfg(test)]
mod weak_binding_tests {
    use super::*;
    use crate::avm2::class::Class;
    use crate::avm2::events::DispatchList;
    use crate::avm2::method::test_method;
    use crate::avm2::object::script_object::ScriptObject;
    use crate::avm2::vtable::VTable;
    use crate::avm2::{Namespace, QName};
    use gc_arena::{Arena, Rootable};

    fn class<'gc>(mc: &Mutation<'gc>) -> Class<'gc> {
        Class::custom_new(QName::new(Namespace::any(), AvmString::new_utf8(mc, "Test")), None, None, Box::new([]), mc)
    }

    fn function<'gc>(mc: &Mutation<'gc>, method: Method<'gc>, receiver: Value<'gc>) -> FunctionObject<'gc> {
        let base = ScriptObjectData::custom_new(class(mc), None, VTable::empty(mc));
        FunctionObject(Gc::new(mc, FunctionObjectData {
            base, exec: BoundMethod::from_method(method, ScopeChain::new(method.translation_unit().domain()), Some(receiver), None),
            prototype: Lock::new(None),
        }))
    }

    #[derive(Collect)]
    #[collect(no_drop)]
    struct Root<'gc> {
        method: Option<Method<'gc>>,
        receiver: Option<Object<'gc>>,
        functions: Vec<FunctionObject<'gc>>,
        weak: Option<FunctionObjectWeak<'gc>>,
        event: Option<AvmString<'gc>>,
        listeners: DispatchList<'gc>,
    }

    fn empty_root<'gc>() -> Root<'gc> {
        Root { method: None, receiver: None, functions: Vec::new(), weak: None, event: None, listeners: DispatchList::new() }
    }

    #[test]
    fn weak_listener_tracks_bound_receiver_and_snapshot() {
        let mut arena = Arena::<Rootable![Root<'_>]>::new(|_| empty_root());
        arena.mutate_root(|mc, root| {
            let method = test_method(mc);
            let receiver = ScriptObject::custom_object(mc, class(mc), None, VTable::empty(mc));
            let callback = function(mc, method, receiver.into());
            receiver.install_bound_method(mc, 0, callback);
            let event = AvmString::new_utf8(mc, "tick");
            root.listeners.add_event_listener(event, 1, callback, false, true, mc);
            root.listeners.add_event_listener(event, 10, callback, false, false, mc);
            root.listeners.add_event_listener(event, 5, callback, true, false, mc);
            assert_eq!(root.listeners.iter_event_handlers(event, false, mc).count(), 1);
            assert_eq!(root.listeners.iter_event_handlers(event, true, mc).count(), 1);
            root.listeners.remove_event_listener(event, callback, true, mc);
            let snapshot: Vec<_> = root.listeners.iter_event_handlers(event, false, mc).collect();
            root.listeners.remove_event_listener(event, callback, false, mc);
            assert!(!root.listeners.has_event_listener(event, mc));
            assert_eq!(snapshot.len(), 1);
            root.listeners.add_event_listener(event, 1, callback, false, true, mc);
            root.weak = Some(FunctionObjectWeak(Gc::downgrade(callback.0)));
            root.receiver = Some(receiver);
            root.event = Some(event);
        });
        arena.finish_cycle();
        arena.mutate(|mc, root| {
            assert!(root.weak.unwrap().0.upgrade(mc).is_some());
            assert!(root.listeners.has_event_listener(root.event.unwrap(), mc));
        });
        arena.mutate_root(|_, root| root.receiver = None);
        arena.finish_cycle();
        arena.mutate(|mc, root| {
            assert!(root.weak.unwrap().0.upgrade(mc).is_none());
            assert!(!root.listeners.has_event_listener(root.event.unwrap(), mc));
        });
    }

    #[test]
    fn primitive_cache_distinguishes_values_and_does_not_root_functions() {
        let mut arena = Arena::<Rootable![Root<'_>]>::new(|_| empty_root());
        arena.mutate_root(|mc, root| {
            let method = test_method(mc);
            let first = AvmString::new_utf8(mc, "same");
            let second = AvmString::new_utf8(mc, "same");
            let short = AvmString::substring(mc, first, 0, 2);
            let long = AvmString::substring(mc, first, 0, 3);
            let receivers = [Value::Integer(0), Value::Bool(false), Value::Number(0.0), Value::Number(-0.0),
                Value::Number(f64::from_bits(0x7ff8000000000001)),
                Value::Number(f64::from_bits(0x7ff8000000000002)), Value::String(first),
                Value::String(second), Value::String(short), Value::String(long)];
            for receiver in receivers {
                let callback = function(mc, method, receiver);
                method.cache_primitive_bound_method(receiver, callback, mc);
                assert!(Gc::ptr_eq(method.primitive_bound_method(receiver, mc).unwrap().0, callback.0));
                root.functions.push(callback);
            }
            for (i, receiver) in receivers.into_iter().enumerate() {
                assert!(Gc::ptr_eq(method.primitive_bound_method(receiver, mc).unwrap().0, root.functions[i].0));
            }
            root.weak = Some(FunctionObjectWeak(Gc::downgrade(root.functions[0].0)));
            root.method = Some(method);
        });
        arena.finish_cycle();
        arena.mutate(|mc, root| assert!(root.weak.unwrap().0.upgrade(mc).is_some()));
        arena.mutate_root(|_, root| root.functions.clear());
        arena.finish_cycle();
        arena.mutate(|mc, root| {
            let method = root.method.unwrap();
            assert!(root.weak.unwrap().0.upgrade(mc).is_none());
            assert!(method.primitive_bound_method(Value::Integer(0), mc).is_none());
            let replacement = function(mc, method, Value::Integer(0));
            method.cache_primitive_bound_method(Value::Integer(0), replacement, mc);
            assert!(Gc::ptr_eq(method.primitive_bound_method(Value::Integer(0), mc).unwrap().0, replacement.0));
        });
    }
}
