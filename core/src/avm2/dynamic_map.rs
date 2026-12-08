use crate::avm2::object::{Object, WeakObject};
use crate::string::AvmString;
use fnv::FnvBuildHasher;
use gc_arena::Collect;
use hashbrown::HashTable;
use hashbrown::hash_table::Entry;
use std::cell::Cell;
use std::hash::{BuildHasher, Hash, Hasher};

#[derive(Debug, Collect, Copy, Clone)]
#[collect(no_drop)]
pub struct DynamicProperty<V> {
    pub value: V,
    pub enumerable: bool,
}

#[derive(Eq, PartialEq, Hash, Copy, Clone, Collect)]
#[collect(no_drop)]
pub enum DynamicKey<'gc> {
    String(AvmString<'gc>),
    // When the name parses as a non-negative integer, we use that integer as the key
    // See `ScriptObject::get_property_local` and `ScriptObject::set_property_local`.
    // This is observable when iterating over the object keys, as the key
    // can be `number`
    Uint(u32),
    Object(Object<'gc>),
    WeakObject(WeakObjectKey<'gc>),
}

/// Weak object identity is stable for the lifetime of the traced handle,
/// including after the object's contents have been collected.
#[derive(Debug, Copy, Clone, Collect)]
#[collect(no_drop)]
pub struct WeakObjectKey<'gc>(pub WeakObject<'gc>);

impl PartialEq for WeakObjectKey<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.0.as_ptr() == other.0.as_ptr()
    }
}

impl Eq for WeakObjectKey<'_> {}

impl Hash for WeakObjectKey<'_> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.as_ptr().hash(state);
    }
}

/// Number of live entries kept in the compact representation before the map
/// promotes itself to a hash table.
const SMALL_ENTRY_LIMIT: usize = 4;

/// One slot of the compact representation.
///
/// `None` is a tombstone: removing an entry never moves any other entry, so the
/// slot indices stay meaningful for an in-progress enumeration exactly like the
/// bucket indices of the `HashTable` representation do.
type SmallSlot<K, V> = Option<(K, DynamicProperty<V>)>;

/// Backing storage for a [`DynamicMap`].
#[derive(Debug, Clone, Collect)]
#[collect(no_drop)]
enum DynamicMapEntries<K, V> {
    /// Up to [`SMALL_ENTRY_LIMIT`] live entries in insertion order. This is what
    /// avoids paying for a hash table on the very common object that only ever
    /// holds one or two dynamic properties.
    Small(Vec<SmallSlot<K, V>>),
    /// Promotion target once the map outgrows [`SMALL_ENTRY_LIMIT`].
    Table(HashTable<(K, DynamicProperty<V>)>),
}

/// The heap side of a [`DynamicMap`], kept behind a single boxed pointer so an
/// empty map costs its owner nothing beyond the `None` discriminant.
#[derive(Debug, Clone, Collect)]
#[collect(no_drop)]
struct DynamicMapStorage<K, V> {
    entries: DynamicMapEntries<K, V>,
    // The last index that was given back to flash
    #[collect(require_static)]
    public_index: Cell<usize>,
    // The actual bucket index that represents where an item is in the table
    #[collect(require_static)]
    real_index: Cell<usize>,
}

/// Iterator over a [`DynamicMap`]'s entries, hiding the representation.
enum DynamicMapIter<'a, K, V> {
    Empty,
    Small(std::iter::Flatten<std::slice::Iter<'a, SmallSlot<K, V>>>),
    Table(hashbrown::hash_table::Iter<'a, (K, DynamicProperty<V>)>),
}

impl<'a, K, V> Iterator for DynamicMapIter<'a, K, V> {
    type Item = (&'a K, &'a DynamicProperty<V>);

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            DynamicMapIter::Empty => None,
            DynamicMapIter::Small(iter) => iter.next().map(|(key, property)| (key, property)),
            DynamicMapIter::Table(iter) => iter.next().map(|(key, property)| (key, property)),
        }
    }
}

#[inline]
fn hash_key<K: Hash>(key: &K) -> u64 {
    FnvBuildHasher::default().hash_one(key)
}

/// Append a pair to the compact representation, reusing a tombstone if any.
fn push_small<K, V>(entries: &mut Vec<SmallSlot<K, V>>, key: K, value: V) {
    let property = DynamicProperty {
        value,
        enumerable: true,
    };
    for slot in entries.iter_mut() {
        if slot.is_none() {
            *slot = Some((key, property));
            return;
        }
    }
    if entries.len() == entries.capacity() && entries.len() < SMALL_ENTRY_LIMIT {
        // Grow exactly one slot at a time. `Vec::push` would reserve four slots
        // (192 B) on the very first insert, which lands a one-property object in
        // the 256 B bucket and wastes more memory than the hash table it replaced.
        entries.reserve_exact(1);
    }
    entries.push(Some((key, property)));
}

/// Move a compact map into a hash table, dropping tombstones.
fn promote<K: Eq + Hash, V>(entries: &mut DynamicMapEntries<K, V>) {
    let DynamicMapEntries::Small(small) =
        std::mem::replace(entries, DynamicMapEntries::Small(Vec::new()))
    else {
        return;
    };
    let hasher = FnvBuildHasher::default();
    let mut table: HashTable<(K, DynamicProperty<V>)> = HashTable::new();
    for (key, property) in small.into_iter().flatten() {
        let hash = hasher.hash_one(&key);
        match table.entry(hash, |(stored, _)| *stored == key, |(stored, _)| {
            hasher.hash_one(stored)
        }) {
            Entry::Occupied(mut occupied) => occupied.get_mut().1 = property,
            Entry::Vacant(vacant) => {
                vacant.insert((key, property));
            }
        }
    }
    *entries = DynamicMapEntries::Table(table);
}

/// A HashMap designed for dynamic properties on an object.
///
/// An empty map allocates nothing at all. The first property allocates one
/// boxed [`DynamicMapStorage`] holding a compact linear slot list, and the map
/// promotes itself to a `HashTable` only once it holds more than
/// [`SMALL_ENTRY_LIMIT`] entries.
///
/// Both representations expose stable slot indices, which are needed for
/// correct iteration when entries are added or removed mid-iteration: the
/// compact one never moves slots on removal (tombstones), and `HashTable`
/// never moves buckets without a resize.
#[derive(Debug, Clone, Collect)]
#[collect(no_drop)]
pub struct DynamicMap<K, V> {
    storage: Option<Box<DynamicMapStorage<K, V>>>,
}

impl<K: Eq + Hash, V> Default for DynamicMap<K, V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K: Eq + Hash, V> DynamicMap<K, V> {
    pub fn new() -> Self {
        Self { storage: None }
    }

    #[inline]
    fn storage(&self) -> Option<&DynamicMapStorage<K, V>> {
        self.storage.as_deref()
    }

    fn storage_mut_or_init(&mut self) -> &mut DynamicMapStorage<K, V> {
        self.storage.get_or_insert_with(|| {
            Box::new(DynamicMapStorage {
                entries: DynamicMapEntries::Small(Vec::with_capacity(1)),
                public_index: Cell::new(0),
                real_index: Cell::new(0),
            })
        })
    }

    pub fn get(&self, key: &K) -> Option<&DynamicProperty<V>> {
        let storage = self.storage()?;
        match &storage.entries {
            DynamicMapEntries::Small(entries) => {
                for slot in entries.iter().flatten() {
                    if slot.0 == *key {
                        return Some(&slot.1);
                    }
                }
                None
            }
            DynamicMapEntries::Table(table) => table
                .find(hash_key(key), |(stored, _)| *stored == *key)
                .map(|(_, property)| property),
        }
    }

    pub fn get_mut(&mut self, key: &K) -> Option<&mut DynamicProperty<V>> {
        let storage = self.storage.as_deref_mut()?;
        match &mut storage.entries {
            DynamicMapEntries::Small(entries) => {
                for slot in entries.iter_mut().flatten() {
                    if slot.0 == *key {
                        return Some(&mut slot.1);
                    }
                }
                None
            }
            DynamicMapEntries::Table(table) => table
                .find_mut(hash_key(key), |(stored, _)| *stored == *key)
                .map(|(_, property)| property),
        }
    }

    pub fn contains_key(&self, key: &K) -> bool {
        self.get(key).is_some()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&K, &DynamicProperty<V>)> {
        match self.storage() {
            None => DynamicMapIter::Empty,
            Some(storage) => match &storage.entries {
                DynamicMapEntries::Small(entries) => {
                    DynamicMapIter::Small(entries.iter().flatten())
                }
                DynamicMapEntries::Table(table) => DynamicMapIter::Table(table.iter()),
            },
        }
    }

    pub fn keys(&self) -> impl Iterator<Item = &K> {
        self.iter().map(|(key, _)| key)
    }

    pub fn len(&self) -> usize {
        let Some(storage) = self.storage() else {
            return 0;
        };
        match &storage.entries {
            DynamicMapEntries::Small(entries) => entries.iter().flatten().count(),
            DynamicMapEntries::Table(table) => table.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub(crate) fn is_full(&self) -> bool {
        let Some(storage) = self.storage() else {
            return false;
        };
        match &storage.entries {
            // The compact representation grows on demand up to the promotion
            // limit, so it never needs pruning.
            DynamicMapEntries::Small(_) => false,
            DynamicMapEntries::Table(table) => table.len() == table.capacity(),
        }
    }

    pub(crate) fn reset_enumeration(&self) {
        if let Some(storage) = self.storage() {
            storage.public_index.set(0);
            storage.real_index.set(0);
        }
    }

    /// Gets the bucket index from the current public index.
    /// Returns `None` if the index is out of bounds.
    fn public_to_real_index(&self, index: usize) -> Option<usize> {
        let storage = self.storage()?;
        let mut count = 0;

        for i in 0..storage.slot_count() {
            if let Some((_, property)) = storage.slot(i)
                && property.enumerable
            {
                count += 1;

                if count >= index {
                    return Some(i);
                }
            }
        }

        None
    }

    /// Release values without moving slots or invalidating an active enumeration.
    pub fn clear_values_where(&mut self, mut predicate: impl FnMut(&K) -> bool, empty: V)
    where
        V: Clone,
    {
        let Some(storage) = self.storage.as_deref_mut() else {
            return;
        };
        match &mut storage.entries {
            DynamicMapEntries::Small(entries) => {
                for (key, property) in entries.iter_mut().flatten() {
                    if predicate(key) {
                        property.value = empty.clone();
                    }
                }
            }
            DynamicMapEntries::Table(table) => {
                for (key, property) in table.iter_mut() {
                    if predicate(key) {
                        property.value = empty.clone();
                    }
                }
            }
        }
    }

    /// Insert a weak-dictionary pair, pruning only if a new entry needs space.
    pub fn insert_with_pruning(&mut self, key: K, new_value: V, mut retain: impl FnMut(&K) -> bool) {
        if let Some(storage) = self.storage.as_deref_mut() {
            let full = match &storage.entries {
                DynamicMapEntries::Small(_) => false,
                DynamicMapEntries::Table(table) => table.len() == table.capacity(),
            };
            if full {
                if let DynamicMapEntries::Table(table) = &mut storage.entries {
                    // HashTable::entry reserves before looking up an existing entry.
                    // Updating in place preserves the bucket cursor and enumerability.
                    if let Some((_, property)) =
                        table.find_mut(hash_key(&key), |(stored, _)| *stored == key)
                    {
                        property.value = new_value;
                        return;
                    }
                    table.retain(|(stored, _)| retain(stored));
                }
                // A vacant insertion at capacity may rehash, even without growing.
                storage.public_index.set(0);
                storage.real_index.set(0);
            }
        }
        self.insert(key, new_value);
    }

    pub fn insert(&mut self, key: K, new_value: V) {
        let storage = self.storage_mut_or_init();

        if let DynamicMapEntries::Small(entries) = &mut storage.entries {
            for slot in entries.iter_mut().flatten() {
                if slot.0 == key {
                    // NOTE: When inserting a new value into an already-occupied entry,
                    // the value of the `enumerable` field isn't reset to `true`
                    slot.1.value = new_value;
                    return;
                }
            }
            if entries.iter().flatten().count() < SMALL_ENTRY_LIMIT {
                push_small(entries, key, new_value);
                return;
            }
        }

        if matches!(&storage.entries, DynamicMapEntries::Small(_)) {
            promote(&mut storage.entries);
            // Promotion reindexes every entry, so any in-progress enumeration
            // must resync from the public index it was given.
            storage.public_index.set(0);
            storage.real_index.set(0);
        }

        if let DynamicMapEntries::Table(table) = &mut storage.entries {
            let hasher = FnvBuildHasher::default();
            let hash = hasher.hash_one(&key);
            match table.entry(hash, |(stored, _)| *stored == key, |(stored, _)| {
                hasher.hash_one(stored)
            }) {
                Entry::Occupied(mut occupied) => {
                    occupied.get_mut().1.value = new_value;
                }
                Entry::Vacant(vacant) => {
                    vacant.insert((
                        key,
                        DynamicProperty {
                            value: new_value,
                            enumerable: true,
                        },
                    ));
                }
            }
        }
    }

    pub fn remove(&mut self, key: &K) -> Option<DynamicProperty<V>> {
        let removed = {
            let Some(storage) = self.storage.as_deref_mut() else {
                return None;
            };
            match &mut storage.entries {
                DynamicMapEntries::Small(entries) => {
                    let mut found = None;
                    for (index, slot) in entries.iter().enumerate() {
                        if let Some((stored, _)) = slot
                            && stored == key
                        {
                            found = Some(index);
                            break;
                        }
                    }
                    entries[found?].take().map(|(_, property)| property)
                }
                DynamicMapEntries::Table(table) => {
                    match table.find_entry(hash_key(key), |(stored, _)| stored == key) {
                        Ok(occupied) => Some(occupied.remove().0.1),
                        Err(_) => None,
                    }
                }
            }
        };

        if removed.is_some() {
            let empty = self
                .storage
                .as_deref()
                .is_none_or(|storage| match &storage.entries {
                    DynamicMapEntries::Small(entries) => entries.iter().all(Option::is_none),
                    DynamicMapEntries::Table(table) => table.is_empty(),
                });
            if empty {
                // Drop the whole box so an object that clears its dynamic
                // properties goes back to costing nothing.
                self.storage = None;
            }
        }

        removed
    }

    // NOTE: Per the docs on `HashTable::find_bucket_index`, bucket indices are
    // "only meaningful as long as the table is not resized and no entries are
    // added or removed". Both representations use tombstones and never move an
    // entry on removal, so indices of other entries are preserved in practice,
    // but this is not a guaranteed API contract and should not be relied on
    // long-term.
    // https://docs.rs/hashbrown/0.16.1/hashbrown/struct.HashTable.html#method.find_bucket_index
    pub fn next(&self, index: usize) -> Option<usize> {
        let storage = self.storage()?;
        // Start iteration from the beginning
        if index == 0 {
            if let Some(real) = self.public_to_real_index(1) {
                storage.real_index.set(real);
                storage.public_index.set(1);
                return Some(1);
            } else {
                storage.public_index.set(0);
                storage.real_index.set(0);
                return None;
            }
        }
        // If the public index is zero than this is the first time this is being enumerated,
        // if index != self.public_index, then we are enumerating twice OR we mutated while enumerating.
        //
        // Regardless of the reason, we just need to sync the supplied index to the real index.
        if storage.public_index.get() == 0 || index != storage.public_index.get() {
            if let Some(real) = self.public_to_real_index(index) {
                // Pick up where we left off in the iteration
                // See https://github.com/adobe/avmplus/blob/858d034a3bd3a54d9b70909386435cf4aec81d21/core/avmplusHashtable.cpp#L395
                storage.real_index.set(real);
                storage.public_index.set(index);
            } else {
                storage.public_index.set(0);
                storage.real_index.set(0);
                return None;
            }
        }

        let real = storage.real_index.get() + 1;
        let num_slots = storage.slot_count();

        if !self.is_empty() && real < num_slots {
            for i in real..num_slots {
                if let Some((_, property)) = storage.slot(i)
                    && property.enumerable
                {
                    storage.real_index.set(i);
                    storage.public_index.set(storage.public_index.get() + 1);
                    return Some(storage.public_index.get());
                }
            }
        }

        None
    }

    pub fn pair_at(&self, index: usize) -> Option<&(K, DynamicProperty<V>)> {
        let storage = self.storage()?;
        let real_index = if storage.public_index.get() == 0 || storage.public_index.get() != index {
            self.public_to_real_index(index)?
        } else {
            storage.real_index.get()
        };

        storage.slot(real_index)
    }

    pub fn key_at(&self, index: usize) -> Option<&K> {
        self.pair_at(index).map(|(key, _)| key)
    }

    pub fn value_at(&self, index: usize) -> Option<&V> {
        self.pair_at(index).map(|(_, property)| &property.value)
    }

    pub fn set_enumerable(&mut self, key: &K, enumerable: bool) {
        let Some(storage) = self.storage.as_deref_mut() else {
            return;
        };
        match &mut storage.entries {
            DynamicMapEntries::Small(entries) => {
                for slot in entries.iter_mut().flatten() {
                    if slot.0 == *key {
                        slot.1.enumerable = enumerable;
                        return;
                    }
                }
            }
            DynamicMapEntries::Table(table) => {
                if let Some((_, property)) =
                    table.find_mut(hash_key(key), |(stored, _)| *stored == *key)
                {
                    property.enumerable = enumerable;
                }
            }
        }
    }
}

impl<K: Eq + Hash, V> DynamicMapStorage<K, V> {
    #[inline]
    fn slot_count(&self) -> usize {
        match &self.entries {
            DynamicMapEntries::Small(entries) => entries.len(),
            DynamicMapEntries::Table(table) => table.num_buckets(),
        }
    }

    #[inline]
    fn slot(&self, index: usize) -> Option<&(K, DynamicProperty<V>)> {
        match &self.entries {
            DynamicMapEntries::Small(entries) => entries.get(index).and_then(Option::as_ref),
            DynamicMapEntries::Table(table) => table.get_bucket(index),
        }
    }
}

#[cfg(test)]
mod tests {

    use super::DynamicMap;

    #[test]
    fn clearing_dead_values_preserves_enumeration_and_drops_values() {
        let heavy = std::rc::Rc::new(());
        let weak = std::rc::Rc::downgrade(&heavy);
        let mut map = DynamicMap::new();
        map.insert(1, Some(heavy));
        map.insert(2, Some(std::rc::Rc::new(())));
        let first = map.next(0).unwrap();
        let first_key = *map.key_at(first).unwrap();
        let next_before = map.next(first).unwrap();
        let second_key = *map.key_at(next_before).unwrap();
        let first = map.next(0).unwrap();
        map.clear_values_where(|key| *key == 1, None);
        assert!(weak.upgrade().is_none());
        assert_eq!(*map.key_at(first).unwrap(), first_key);
        let next = map.next(first).unwrap();
        assert_eq!(*map.key_at(next).unwrap(), second_key);
        assert!(map.get(&1).unwrap().value.is_none());
        assert!(map.get(&2).unwrap().value.is_some());
    }

    #[test]
    fn test_dynamic_map() {
        let mut map: DynamicMap<&'static str, i32> = DynamicMap::new();
        map.insert("a", 0);
        map.insert("b", 0);
        map.insert("c", 0);
        map.insert("d", 0);
        let mut current = 0;
        while let Some(next) = map.next(current) {
            if current == 2 {
                map.insert("e", 0);
                map.insert("f", 0);
            }
            println!("{}", map.key_at(current).unwrap());
            current = next;
        }
        println!("next");
        current = 0;
        while let Some(next) = map.next(current) {
            println!("{}", map.key_at(current).unwrap());
            current = next;
        }
    }

    #[test]
    fn empty_map_allocates_nothing_and_one_entry_stays_compact() {
        let mut map: DynamicMap<&'static str, i32> = DynamicMap::new();
        assert!(map.storage.is_none());
        assert!(map.is_empty());

        map.insert("a", 1);
        let storage = map.storage.as_ref().expect("populated map has storage");
        assert!(matches!(&storage.entries, super::DynamicMapEntries::Small(_)));
        assert_eq!(map.len(), 1);

        map.insert("b", 2);
        let storage = map.storage.as_ref().expect("populated map has storage");
        assert!(matches!(&storage.entries, super::DynamicMapEntries::Small(_)));
        assert_eq!(map.get(&"b").map(|property| property.value), Some(2));
        assert!(map.get(&"b").expect("entry").enumerable);
    }

    #[test]
    fn fifth_entry_promotes_to_a_table() {
        let mut map: DynamicMap<&'static str, i32> = DynamicMap::new();
        for (index, key) in ["a", "b", "c", "d"].iter().enumerate() {
            map.insert(*key, index as i32);
        }
        let storage = map.storage.as_ref().expect("populated map has storage");
        assert!(matches!(&storage.entries, super::DynamicMapEntries::Small(_)));
        assert_eq!(map.len(), 4);

        map.insert("e", 4);
        let storage = map.storage.as_ref().expect("populated map has storage");
        assert!(matches!(&storage.entries, super::DynamicMapEntries::Table(_)));
        assert_eq!(map.len(), 5);
        for (index, key) in ["a", "b", "c", "d", "e"].iter().enumerate() {
            assert_eq!(
                map.get(key).map(|property| property.value),
                Some(index as i32)
            );
        }
        // Updating an existing pair after promotion keeps a single entry.
        map.insert("c", 30);
        assert_eq!(map.len(), 5);
        assert_eq!(map.get(&"c").map(|property| property.value), Some(30));
        assert!(map.get(&"c").expect("entry").enumerable);
    }

    #[test]
    fn removal_keeps_enumeration_indices_stable() {
        let mut map: DynamicMap<u32, i32> = DynamicMap::new();
        map.insert(1, 10);
        map.insert(2, 20);
        map.insert(3, 30);

        let first = map.next(0).expect("first entry");
        let first_key = *map.key_at(first).expect("first key");
        let second = map.next(first).expect("second entry");

        // The removed slot becomes a tombstone, so the cursor after it still
        // resolves to the third pair instead of shifting onto it.
        assert!(map.remove(&2).is_some());
        assert_eq!(map.len(), 2);
        let after = map.next(second).expect("third entry");
        assert_eq!(map.key_at(after).copied(), Some(3));
        assert_eq!(map.key_at(first).copied(), Some(first_key));

        // Removing the remaining pairs drops the storage entirely.
        assert!(map.remove(&1).is_some());
        assert!(map.remove(&3).is_some());
        assert!(map.is_empty());
        assert!(map.storage.is_none());

        // The map is still usable after dropping its storage.
        map.insert(4, 40);
        assert_eq!(map.len(), 1);
        assert_eq!(map.get(&4).map(|property| property.value), Some(40));
    }

    #[test]
    fn compact_capacity_grows_one_slot_at_a_time() {
        fn capacity(map: &DynamicMap<&'static str, i32>) -> usize {
            let storage = map.storage.as_ref().expect("populated map has storage");
            let super::DynamicMapEntries::Small(entries) = &storage.entries else {
                panic!("expected the compact representation");
            };
            entries.capacity()
        }

        let mut map: DynamicMap<&'static str, i32> = DynamicMap::new();
        map.insert("a", 1);
        assert_eq!(capacity(&map), 1);
        map.insert("b", 2);
        assert_eq!(capacity(&map), 2);

        // A tombstone is reused instead of growing the slot list.
        assert!(map.remove(&"a").is_some());
        map.insert("c", 3);
        assert_eq!(capacity(&map), 2);

        map.insert("d", 4);
        assert_eq!(capacity(&map), 3);
        map.insert("e", 5);
        assert_eq!(capacity(&map), 4);

        // The fifth live entry promotes the map, so the compact list never
        // grows beyond its own limit.
        map.insert("f", 6);
        let storage = map.storage.as_ref().expect("populated map has storage");
        assert!(matches!(&storage.entries, super::DynamicMapEntries::Table(_)));
        assert_eq!(map.len(), 5);
    }

    #[test]
    fn enumerability_survives_promotion_and_removal() {
        let mut map: DynamicMap<u32, i32> = DynamicMap::new();
        for key in 0..5 {
            map.insert(key, key as i32);
        }
        map.set_enumerable(&3, false);
        assert!(!map.get(&3).expect("entry").enumerable);

        let mut current = 0;
        let mut seen = Vec::new();
        while let Some(next) = map.next(current) {
            seen.push(*map.key_at(next).expect("enumerant"));
            current = next;
        }
        assert_eq!(seen.len(), 4);
        assert!(!seen.contains(&3));

        map.remove(&1);
        assert_eq!(map.len(), 4);
    }
}
