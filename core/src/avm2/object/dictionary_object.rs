//! Object representation for `flash.utils.Dictionary`

use crate::avm2::Error;
use crate::avm2::activation::Activation;
use crate::avm2::dynamic_map::{DynamicKey, DynamicMap, WeakObjectKey};
use crate::avm2::object::script_object::ScriptObjectData;
use crate::avm2::object::{ClassObject, Object, TObject};
use crate::avm2::value::Value;
use crate::string::AvmString;
use core::{cell::Cell, fmt};
use gc_arena::barrier::unlock;
use gc_arena::lock::RefLock;
use gc_arena::{Collect, Gc, GcWeak, Mutation};
use std::collections::{HashSet, VecDeque};
use ruffle_common::utils::HasPrefixField;

/// A class instance allocator that allocates Dictionary objects.
pub fn dictionary_allocator<'gc>(
    class: ClassObject<'gc>,
    activation: &mut Activation<'_, 'gc>,
) -> Result<Object<'gc>, Error<'gc>> {
    let base = ScriptObjectData::new(class);

    Ok(DictionaryObject(Gc::new(
        activation.gc(),
        DictionaryObjectData {
            base,
            weak_keys: Cell::new(false),
            weak_writes: Cell::new(0),
            weak_pending: RefLock::new(WeakKeyQueue::default()),
        },
    ))
    .into())
}

/// An object that allows associations between objects and values.
///
/// This is implemented by way of "object space", parallel to the property
/// space that ordinary properties live in. This space has no namespaces, and
/// keys are objects instead of strings.
#[derive(Clone, Collect, Copy)]
#[collect(no_drop)]
pub struct DictionaryObject<'gc>(pub Gc<'gc, DictionaryObjectData<'gc>>);

#[derive(Clone, Collect, Copy, Debug)]
#[collect(no_drop)]
pub struct DictionaryObjectWeak<'gc>(pub GcWeak<'gc, DictionaryObjectData<'gc>>);

impl fmt::Debug for DictionaryObject<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DictionaryObject")
            .field("ptr", &Gc::as_ptr(self.0))
            .finish()
    }
}

#[derive(Clone, Collect, HasPrefixField)]
#[collect(no_drop)]
#[repr(C, align(8))]
pub struct DictionaryObjectData<'gc> {
    /// Base script object
    base: ScriptObjectData<'gc>,
    #[collect(require_static)]
    weak_keys: Cell<bool>,
    #[collect(require_static)]
    weak_writes: Cell<u8>,
    weak_pending: RefLock<WeakKeyQueue<'gc>>,
}

#[derive(Clone, Collect, Default)]
#[collect(no_drop)]
struct WeakKeyQueue<'gc> {
    order: VecDeque<WeakObjectKey<'gc>>,
    keys: HashSet<WeakObjectKey<'gc>>,
}

impl<'gc> DictionaryObject<'gc> {
    pub fn init_weak_keys(self, mc: &Mutation<'gc>) {
        self.0.weak_keys.set(true);
        self.0.weak_writes.set(0);
        *unlock!(Gc::write(mc, self.0), DictionaryObjectData, weak_pending).borrow_mut() = WeakKeyQueue::default();
        // Flash installs a fresh weak table, including for a subclass that
        // wrote properties before calling its Dictionary constructor.
        *self.base().values_mut(mc) = DynamicMap::new();
    }

    pub fn has_weak_keys(self) -> bool {
        self.0.weak_keys.get()
    }

    pub(crate) fn sweep_dead_weak_keys_step(self, mc: &Mutation<'gc>, max_entries: usize) -> usize {
        let mut pending = unlock!(Gc::write(mc, self.0), DictionaryObjectData, weak_pending).borrow_mut();
        let base = self.base();
        let mut values = base.values_mut(mc);
        let count = max_entries.min(pending.order.len());
        for _ in 0..count {
            let key = pending.order.pop_front().expect("bounded by queue length");
            let dynamic_key = DynamicKey::WeakObject(key);
            if values.contains_key(&dynamic_key) {
                if key.0.upgrade(mc).is_some() {
                    pending.order.push_back(key);
                    continue;
                }
                // Remove the dead entry outright instead of leaving an
                // Undefined tombstone value occupying the bucket. HashTable
                // removal tombstones the slot without moving other entries,
                // so real-index enumeration cursors stay valid.
                values.remove(&dynamic_key);
            }
            pending.keys.remove(&key);
        }
        count
    }

    fn object_key(self, name: Object<'gc>) -> DynamicKey<'gc> {
        if self.0.weak_keys.get() {
            DynamicKey::WeakObject(WeakObjectKey(name.downgrade()))
        } else {
            DynamicKey::Object(name)
        }
    }

    /// Retrieve a value in the dictionary's object space.
    pub fn get_property_by_object(self, name: Object<'gc>) -> Value<'gc> {
        self.base()
            .values()
            .get(&self.object_key(name))
            .map(|v| v.value)
            .unwrap_or(Value::Undefined)
    }

    /// Set a value in the dictionary's object space.
    pub fn set_property_by_object(self, name: Object<'gc>, value: Value<'gc>, mc: &Mutation<'gc>) {
        let base = self.base();
        let mut values = base.values_mut(mc);
        let key = self.object_key(name);
        if let DynamicKey::WeakObject(weak) = key {
            let mut pending = unlock!(Gc::write(mc, self.0), DictionaryObjectData, weak_pending).borrow_mut();
            if pending.keys.insert(weak) {
                pending.order.push_back(weak);
            }
            if let Some(property) = values.get_mut(&key) {
                property.value = value;
            } else {
                values.insert(key, value);
            }
            let writes = self.0.weak_writes.get() + 1;
            self.0.weak_writes.set(if writes == 64 { 0 } else { writes });
            drop(pending);
            drop(values);
            if writes == 64 {
                self.sweep_dead_weak_keys_step(mc, 32);
            }
        } else {
            values.insert(key, value);
        }
    }

    /// Delete a value from the dictionary's object space.
    pub fn delete_property_by_object(self, name: Object<'gc>, mc: &Mutation<'gc>) {
        self.base().values_mut(mc).remove(&self.object_key(name));
    }

    pub fn has_property_by_object(self, name: Object<'gc>) -> bool {
        self.base().values().contains_key(&self.object_key(name))
    }
}

impl<'gc> TObject<'gc> for DictionaryObject<'gc> {
    fn gc_base(&self) -> Gc<'gc, ScriptObjectData<'gc>> {
        HasPrefixField::as_prefix_gc(self.0)
    }

    // Calling `setPropertyIsEnumerable` on a `Dictionary` has no effect -
    // stringified properties are always enumerable.
    fn set_local_property_is_enumerable(
        &self,
        _mc: &Mutation<'gc>,
        _name: AvmString<'gc>,
        _is_enumerable: bool,
    ) {
    }

    fn get_next_enumerant(
        self,
        last_index: u32,
        activation: &mut Activation<'_, 'gc>,
    ) -> Result<u32, Error<'gc>> {
        let base = self.base();
        if !self.0.weak_keys.get() {
            return Ok(base.get_next_enumerant(last_index));
        }

        let mut index = last_index as usize;
        loop {
            let key = {
                let values = base.values();
                let Some(next) = values.next(index) else {
                    return Ok(0);
                };
                index = next;
                values.key_at(index).copied()
            };
            if let Some(key @ DynamicKey::WeakObject(weak)) = key
                && weak.0.upgrade(activation.gc()).is_none()
            {
                // Continue from the rejected slot; removing in place preserves
                // the current bucket cursor without rebuilding the table.
                base.values_mut(activation.gc()).remove(&key);
            } else {
                return Ok(index as u32);
            }
        }
    }

    fn get_enumerant_name(
        self,
        index: u32,
        activation: &mut Activation<'_, 'gc>,
    ) -> Result<Value<'gc>, Error<'gc>> {
        let base = self.base();
        if self.0.weak_keys.get()
            && let Some(DynamicKey::WeakObject(key)) = base.values().key_at(index as usize)
        {
            return Ok(key.0.upgrade(activation.gc()).map_or(Value::Undefined, Value::Object));
        }
        Ok(base.get_enumerant_name(index).unwrap_or(Value::Null))
    }

    fn get_enumerant_value(
        self,
        index: u32,
        activation: &mut Activation<'_, 'gc>,
    ) -> Result<Value<'gc>, Error<'gc>> {
        let base = self.base();
        let values = base.values();
        Ok(match values.pair_at(index as usize) {
            Some((DynamicKey::WeakObject(key), _)) if key.0.upgrade(activation.gc()).is_none() => {
                Value::Undefined
            }
            Some((_, property)) => property.value,
            None => Value::Undefined,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::avm2::class::Class;
    use crate::avm2::object::{WeakObject, script_object::ScriptObject};
    use crate::avm2::vtable::VTable;
    use crate::avm2::{Namespace, QName};
    use gc_arena::{Arena, Rootable};

    #[derive(Collect)]
    #[collect(no_drop)]
    struct Root<'gc> {
        dictionary: Option<DictionaryObject<'gc>>,
        live_keys: Vec<Object<'gc>>,
        keys: Vec<WeakObject<'gc>>,
        values: Vec<WeakObject<'gc>>,
    }

    #[test]
    fn weak_keys_are_swept_in_bounded_rotating_steps() {
        let mut arena = Arena::<Rootable![Root<'_>]>::new(|_| Root {
            dictionary: None, live_keys: Vec::new(), keys: Vec::new(), values: Vec::new(),
        });
        arena.mutate_root(|mc, root| {
            let name = QName::new(Namespace::any(), AvmString::new_utf8(mc, "Test"));
            let class = Class::custom_new(name, None, None, Box::new([]), mc);
            let vtable = VTable::empty(mc);
            let dictionary = DictionaryObject(Gc::new(mc, DictionaryObjectData {
                base: ScriptObjectData::custom_new(class, None, vtable),
                weak_keys: Cell::new(false), weak_writes: Cell::new(0),
                weak_pending: RefLock::new(WeakKeyQueue::default()),
            }));
            dictionary.init_weak_keys(mc);
            for i in 0..130 {
                let key = ScriptObject::custom_object(mc, class, None, vtable);
                let value = ScriptObject::custom_object(mc, class, None, vtable);
                dictionary.set_property_by_object(key, value.into(), mc);
                if i < 4 { root.live_keys.push(key); }
                root.keys.push(key.downgrade());
                root.values.push(value.downgrade());
            }
            let key = root.live_keys[0];
            dictionary.delete_property_by_object(key, mc);
            dictionary.set_property_by_object(key, Value::Integer(7), mc);
            assert_eq!(dictionary.0.weak_pending.borrow().order.len(), 130);
            root.dictionary = Some(dictionary);
        });
        arena.finish_cycle();
        arena.mutate(|mc, root| {
            let dictionary = root.dictionary.unwrap();
            assert_eq!(dictionary.sweep_dead_weak_keys_step(mc, 10), 10);
            let base = dictionary.base();
            let values = base.values();
            let removed = root.keys.iter().filter(|key| {
                values.get(&DynamicKey::WeakObject(WeakObjectKey(**key))).is_none()
            }).count();
            assert_eq!(removed, 6);
        });
        arena.finish_cycle();
        arena.mutate(|mc, root| {
            assert_eq!(root.values.iter().skip(4).filter(|value| value.upgrade(mc).is_none()).count(), 6);
            let dictionary = root.dictionary.unwrap();
            for _ in 0..13 { dictionary.sweep_dead_weak_keys_step(mc, 10); }
            assert_eq!(dictionary.0.weak_pending.borrow().order.len(), 4);
            let key = root.live_keys[1];
            dictionary.delete_property_by_object(key, mc);
            for _ in 0..4 { dictionary.sweep_dead_weak_keys_step(mc, 1); }
            dictionary.set_property_by_object(key, Value::Integer(9), mc);
            assert_eq!(dictionary.0.weak_pending.borrow().order.len(), 4);
            assert!(matches!(dictionary.get_property_by_object(key), Value::Integer(9)));
        });
        arena.finish_cycle();
        arena.mutate(|mc, root| {
            assert!(root.values.iter().skip(4).all(|value| value.upgrade(mc).is_none()));
            assert_eq!(root.live_keys.len(), 4);
        });
        arena.mutate_root(|mc, root| {
            let dictionary = root.dictionary.unwrap();
            // Sweeps removed every dead entry outright; only the four live
            // keys remain in the map.
            assert_eq!(dictionary.base().values().len(), 4);
            let name = QName::new(Namespace::any(), AvmString::new_utf8(mc, "Test"));
            let class = Class::custom_new(name, None, None, Box::new([]), mc);
            let vtable = VTable::empty(mc);
            for _ in 0..4 {
                let key = ScriptObject::custom_object(mc, class, None, vtable);
                dictionary.set_property_by_object(key, Value::Integer(3), mc);
                root.live_keys.push(key);
            }
            assert_eq!(dictionary.base().values().len(), 8);
            assert_eq!(dictionary.0.weak_pending.borrow().order.len(), 8);
        });
    }

    #[test]
    fn sweep_removes_dead_entries_without_breaking_enumeration() {
        #[derive(Collect)]
        #[collect(no_drop)]
        struct EnumRoot<'gc> {
            dictionary: Option<DictionaryObject<'gc>>,
            live_keys: Vec<Object<'gc>>,
            dead_keys: Vec<WeakObject<'gc>>,
        }

        let mut arena = Arena::<Rootable![EnumRoot<'_>]>::new(|_| EnumRoot {
            dictionary: None,
            live_keys: Vec::new(),
            dead_keys: Vec::new(),
        });
        arena.mutate_root(|mc, root| {
            let name = QName::new(Namespace::any(), AvmString::new_utf8(mc, "Test"));
            let class = Class::custom_new(name, None, None, Box::new([]), mc);
            let vtable = VTable::empty(mc);
            let dictionary = DictionaryObject(Gc::new(mc, DictionaryObjectData {
                base: ScriptObjectData::custom_new(class, None, vtable),
                weak_keys: Cell::new(false), weak_writes: Cell::new(0),
                weak_pending: RefLock::new(WeakKeyQueue::default()),
            }));
            dictionary.init_weak_keys(mc);
            for i in 0..8 {
                let key = ScriptObject::custom_object(mc, class, None, vtable);
                dictionary.set_property_by_object(key, Value::Integer(i), mc);
                if matches!(i, 0 | 2 | 5) {
                    root.live_keys.push(key);
                } else {
                    root.dead_keys.push(key.downgrade());
                }
            }
            assert_eq!(dictionary.base().values().len(), 8);
            root.dictionary = Some(dictionary);
        });
        arena.finish_cycle();
        arena.mutate(|mc, root| {
            let dictionary = root.dictionary.unwrap();
            let mut seen = std::collections::HashSet::new();
            let first = {
                let base = dictionary.base();
                let values = base.values();
                let first = values.next(0).expect("at least one enumerant");
                if let Some(DynamicKey::WeakObject(key)) = values.key_at(first).copied()
                    && key.0.upgrade(mc).is_some()
                {
                    seen.insert(key);
                }
                first
            };
            assert_eq!(dictionary.sweep_dead_weak_keys_step(mc, 100), 8);
            let base = dictionary.base();
            let values = base.values();
            assert_eq!(values.len(), 3);
            for dead in &root.dead_keys {
                assert!(dead.upgrade(mc).is_none());
                assert!(
                    values
                        .get(&DynamicKey::WeakObject(WeakObjectKey(*dead)))
                        .is_none()
                );
            }
            // Continuing the pre-sweep enumeration yields each remaining
            // live key exactly once.
            let mut index = first;
            while let Some(next_index) = values.next(index) {
                index = next_index;
                if let Some(DynamicKey::WeakObject(key)) = values.key_at(index).copied()
                    && key.0.upgrade(mc).is_some()
                {
                    assert!(seen.insert(key), "live key enumerated twice");
                }
            }
            assert_eq!(seen.len(), root.live_keys.len());
        });
    }
}
