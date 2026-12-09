use crate::avm1::{PropertyMap as Avm1PropertyMap, PropertyMap};
use crate::avm2::Domain as Avm2Domain;
use crate::avm2::object::WeakObject;
use crate::backend::audio::{AudioBackend, SoundHandle};
use crate::character::Character;

use crate::display_object::{Bitmap, Graphic, MorphShape, Text};
use crate::font::{Font, FontDescriptor, FontLike, FontQuery, FontType};
use crate::prelude::*;
use crate::string::AvmString;
use crate::tag_utils::{SwfMovie, SwfMovieWeak, SwfSlice};
use gc_arena::{lock::RefLock, unsize, Collect, Gc, GcWeak, Mutation};
use ruffle_render::backend::RenderBackend;
use ruffle_render::bitmap::BitmapHandle;
use ruffle_wstr::{WStr, WString};

use crate::backend::ui::{FontDefinition, UiBackend};
use crate::font::DefaultFont;
use fnv::{FnvHashMap, FnvHashSet};
use std::cell::{Cell, Ref, RefCell, RefMut};
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;

pub type MovieLibraryGc<'gc> = Gc<'gc, RefLock<MovieLibrary<'gc>>>;
type OwnedSounds = Rc<RefCell<Vec<SoundHandle>>>;


/// Symbol library for a single given SWF.
#[derive(Collect)]
#[collect(no_drop)]
pub struct MovieLibrary<'gc> {
    swf: SwfMovie<'gc>,
    characters: HashMap<CharacterId, Character<'gc>>,
    #[collect(require_static)]
    cold_resources: Vec<CharacterId>,
    /// IDs of bitmaps with a live GPU handle, in load order. Kept behind
    /// `RefCell` because `MovieLibrarySource` only holds `&MovieLibrary`
    /// when it registers the handle that first loads a bitmap.
    #[collect(require_static)]
    loaded_bitmaps: RefCell<VecDeque<CharacterId>>,
    #[collect(require_static)]
    resource_frame: Rc<Cell<u64>>,
    export_characters: Avm1PropertyMap<'gc, CharacterId>,
    imported_assets: HashMap<AvmString<'gc>, CharacterId>,
    #[collect(require_static)]
    jpeg_tables: Option<SwfSlice>,
    fonts: FontMap<'gc>,
    avm2_domain: Option<Avm2Domain<'gc>>,
    /// Imported characters remain owned by their source library.
    imported_movies: Vec<SwfMovie<'gc>>,
    #[collect(require_static)]
    owned_sounds: OwnedSounds,
}

impl<'gc> MovieLibrary<'gc> {
    fn new(swf: SwfMovie<'gc>, owned_sounds: OwnedSounds, resource_frame: Rc<Cell<u64>>) -> Self {
        Self {
            swf,
            characters: HashMap::new(),
            cold_resources: Vec::new(),
            loaded_bitmaps: RefCell::new(VecDeque::new()),
            resource_frame,
            imported_assets: HashMap::new(),
            export_characters: Avm1PropertyMap::new(),
            jpeg_tables: None,
            fonts: Default::default(),
            avm2_domain: None,
            imported_movies: Vec::new(),
            owned_sounds,
        }
    }

    /// Registers a character; returns `true` if successful, or `false` if a character with
    /// the given ID already exists.
    pub fn register_character(&mut self, id: CharacterId, character: Character<'gc>) -> bool {
        self.register_character_inner(id, character, None)
    }

    pub fn register_imported_character(
        &mut self,
        id: CharacterId,
        character: Character<'gc>,
        source: SwfMovie<'gc>,
    ) -> bool {
        self.register_character_inner(id, character, Some(source))
    }

    fn register_character_inner(
        &mut self,
        id: CharacterId,
        character: Character<'gc>,
        source: Option<SwfMovie<'gc>>,
    ) -> bool {
        use std::collections::hash_map::Entry;
        match self.characters.entry(id) {
            Entry::Vacant(e) => {
                if let Character::Font(font) = character {
                    self.fonts.register(font);
                }
                if let Some(source) = source {
                    self.imported_movies.push(source);
                } else if let Character::Sound(sound) = character {
                    self.owned_sounds.borrow_mut().push(sound);
                }
                if matches!(character, Character::Graphic(_)) {
                    self.cold_resources.push(id);
                }
                e.insert(character);
                true
            }
            Entry::Occupied(_) => {
                tracing::error!("Character ID collision: Tried to register ID {} twice", id);
                false
            }
        }
    }

    /// Record that bitmap `id` transitioned from unloaded to loaded, so the
    /// cold-eviction bitmap pass can find it without scanning every bitmap.
    /// Callers must apply the `was_loaded` guard: a bitmap already in the
    /// queue is never recorded twice.
    pub(crate) fn note_bitmap_loaded(&self, id: CharacterId) {
        self.loaded_bitmaps.borrow_mut().push_back(id);
    }

    #[cfg(test)]
    fn enqueue_loaded_bitmap_for_test(&self, id: CharacterId) {
        self.note_bitmap_loaded(id);
    }

    #[cfg(test)]
    fn loaded_bitmap_ids_for_test(&self) -> Vec<CharacterId> {
        self.loaded_bitmaps.borrow().iter().copied().collect()
    }

    /// Registers an export name for a given character ID.
    /// This character will then be instantiable from AVM1.
    pub fn register_export(&mut self, id: CharacterId, export_name: AvmString<'gc>) {
        let character_exists = self.contains_character(id);
        debug_assert!(character_exists);
        if !character_exists {
            tracing::error!(
                "Tried to register export '{export_name}' for a non-existent character {id}"
            );
            return;
        }

        self.export_characters.insert(export_name, id, false);
    }

    pub fn register_font_name(&mut self, character_id: u16, font_name: &str) {
        let Some(Character::Font(font)) = self.character_by_id(character_id) else {
            return;
        };

        let descriptor = FontDescriptor::from_parts(
            font_name,
            font.descriptor().bold(),
            font.descriptor().italic(),
        );
        self.fonts.register_with_descriptor(font, &descriptor);
    }

    pub fn characters(&self) -> &HashMap<CharacterId, Character<'gc>> {
        &self.characters
    }

    pub fn export_characters(&self) -> &PropertyMap<'gc, CharacterId> {
        &self.export_characters
    }

    pub fn contains_character(&self, id: CharacterId) -> bool {
        self.characters.contains_key(&id)
    }

    pub fn character_by_id(&self, id: CharacterId) -> Option<Character<'gc>> {
        self.characters.get(&id).copied()
    }

    pub fn character_by_export_name(&self, name: &WStr) -> Option<(CharacterId, Character<'gc>)> {
        if let Some(id) = self.export_characters.get(name, false)
            && let Some(character) = self.characters.get(id)
        {
            return Some((*id, *character));
        }
        None
    }

    pub fn character_id_by_import_name(&self, name: &WStr) -> Option<CharacterId> {
        self.imported_assets.get(name).copied()
    }

    pub fn register_import(&mut self, name: AvmString<'gc>, id: CharacterId) {
        self.imported_assets.insert(name, id);
    }

    /// Instantiates the library item with the given character ID into a display object.
    /// The object must then be post-instantiated before being used.
    pub fn instantiate_by_id(
        &self,
        id: CharacterId,
        mc: &Mutation<'gc>,
    ) -> Option<DisplayObject<'gc>> {
        if let Some(&character) = self.characters.get(&id) {
            self.instantiate_display_object(id, character, mc)
        } else {
            tracing::error!("Tried to instantiate a non-registered character ID {id}");
            None
        }
    }

    /// Instantiates the library item with the given export name into a display object.
    /// The object must then be post-instantiated before being used.
    pub fn instantiate_by_export_name(
        &self,
        export_name: &WStr,
        mc: &Mutation<'gc>,
    ) -> Option<DisplayObject<'gc>> {
        if let Some((id, character)) = self.character_by_export_name(export_name) {
            self.instantiate_display_object(id, character, mc)
        } else {
            tracing::error!("Tried to instantiate a non-registered character {export_name}");
            None
        }
    }

    /// Instantiates the given character into a display object.
    /// The object must then be post-instantiated before being used.
    fn instantiate_display_object(
        &self,
        id: CharacterId,
        character: Character<'gc>,
        mc: &Mutation<'gc>,
    ) -> Option<DisplayObject<'gc>> {
        match character {
            Character::Bitmap(bitmap) => {
                let avm2_class = bitmap.avm2_class();
                let bitmap = bitmap.compressed().decode().unwrap();
                let bitmap = Bitmap::new(mc, id, bitmap, self.swf);
                bitmap.set_avm2_bitmapdata_class(mc, avm2_class);
                Some(bitmap.instantiate(mc).into())
            }
            Character::EditText(edit_text) => Some(edit_text.instantiate(mc).into()),
            Character::Graphic(graphic) => Some(graphic.instantiate(mc).into()),
            Character::MorphShape(morph_shape) => Some(morph_shape.instantiate(mc).into()),
            Character::MovieClip(movie_clip) => Some(movie_clip.instantiate(mc).into()),
            Character::Avm1Button(button) => Some(button.instantiate(mc).into()),
            Character::Avm2Button(button) => Some(button.instantiate(mc).into()),
            Character::Text(text) => Some(text.instantiate(mc).into()),
            Character::Video(video) => Some(video.instantiate(mc).into()),
            _ => {
                // Cannot instantiate non-display object
                None
            }
        }
    }

    pub fn get_font(&self, id: CharacterId) -> Option<Font<'gc>> {
        if let Some(&Character::Font(font)) = self.characters.get(&id) {
            Some(font)
        } else {
            None
        }
    }

    pub fn embedded_fonts(&self) -> Vec<Font<'gc>> {
        self.fonts.all()
    }

    /// Returns the `Graphic` with the given character ID.
    /// Returns `None` if the ID does not exist or is not a `Graphic`.
    pub fn get_graphic(&self, id: CharacterId) -> Option<Graphic<'gc>> {
        if let Some(&Character::Graphic(graphic)) = self.characters.get(&id) {
            Some(graphic)
        } else {
            None
        }
    }

    /// Returns the `MorphShape` with the given character ID.
    /// Returns `None` if the ID does not exist or is not a `MorphShape`.
    pub fn get_morph_shape(&self, id: CharacterId) -> Option<MorphShape<'gc>> {
        if let Some(&Character::MorphShape(morph_shape)) = self.characters.get(&id) {
            Some(morph_shape)
        } else {
            None
        }
    }

    pub fn get_sound(&self, id: CharacterId) -> Option<SoundHandle> {
        if let Some(Character::Sound(sound)) = self.characters.get(&id) {
            Some(*sound)
        } else {
            None
        }
    }

    /// Returns the `Text` with the given character ID.
    /// Returns `None` if the ID does not exist or is not a `Text`.
    pub fn get_text(&self, id: CharacterId) -> Option<Text<'gc>> {
        if let Some(&Character::Text(text)) = self.characters.get(&id) {
            Some(text)
        } else {
            None
        }
    }

    pub fn set_jpeg_tables(&mut self, data: SwfSlice) {
        if self.jpeg_tables.is_some() {
            // SWF spec says there should only be one JPEGTables tag.
            // TODO: What is the behavior when there are multiples?
            tracing::warn!("SWF contains multiple JPEGTables tags");
            return;
        }
        // Some SWFs have a JPEGTables tag with 0 length; ignore these.
        // (Does this happen when there is only a single DefineBits tag?)
        self.jpeg_tables = if data.as_ref().is_empty() { None } else { Some(data) };
    }

    pub fn jpeg_tables(&self) -> Option<SwfSlice> {
        self.jpeg_tables.clone()
    }

    pub fn set_avm2_domain(&mut self, avm2_domain: Avm2Domain<'gc>) {
        self.avm2_domain = Some(avm2_domain);
    }

    /// Get the AVM2 domain this movie runs under.
    ///
    /// Note that the presence of an AVM2 domain does *not* indicate that this
    /// movie provides AVM2 code. For example, a movie may have been loaded by
    /// AVM2 code into a particular domain, even though it turned out to be
    /// an AVM1 movie, and thus this domain is unused.
    pub fn avm2_domain(&self) -> Avm2Domain<'gc> {
        self.avm2_domain.unwrap()
    }

    pub fn try_avm2_domain(&self) -> Option<Avm2Domain<'gc>> {
        self.avm2_domain
    }
}

pub struct MovieLibrarySource<'a, 'gc> {
    pub library: &'a MovieLibrary<'gc>,
}

impl ruffle_render::bitmap::BitmapSource for MovieLibrarySource<'_, '_> {
    fn bitmap_size(&self, id: u16) -> Option<ruffle_render::bitmap::BitmapSize> {
        if let Some(Character::Bitmap(bitmap)) = self.library.characters.get(&id) {
            Some(bitmap.compressed().size())
        } else {
            None
        }
    }

    fn bitmap_handle(&self, id: u16, backend: &mut dyn RenderBackend) -> Option<BitmapHandle> {
        let Some(Character::Bitmap(bitmap)) = self.library.characters.get(&id) else {
            return None;
        };

        let was_loaded = bitmap.is_loaded();
        match bitmap.bitmap_handle_at(backend, self.library.resource_frame.get()) {
            Ok(handle) => {
                if !was_loaded && bitmap.is_loaded() {
                    self.library.note_bitmap_loaded(id);
                }
                Some(handle)
            }
            Err(e) => {
                tracing::error!("Failed to register bitmap character {id}: {e}");
                None
            }
        }
    }
}

#[derive(Collect)]
#[collect(no_drop)]
struct MovieLibraryEntry<'gc> {
    movie: SwfMovieWeak<'gc>,
    library: GcWeak<'gc, RefLock<MovieLibrary<'gc>>>,
    #[collect(require_static)]
    owned_sounds: OwnedSounds,
}

#[derive(Collect)]
#[collect(no_drop)]
struct ExternalSoundEntry<'gc> {
    owner: WeakObject<'gc>,
    #[collect(require_static)]
    handle: SoundHandle,
}

/// The index never keeps a movie or its library alive.
#[derive(Collect, Default)]
#[collect(no_drop)]
struct MovieLibraries<'gc>(VecDeque<MovieLibraryEntry<'gc>>);

impl<'gc> MovieLibraries<'gc> {
    fn get(&self, movie: SwfMovie<'gc>, mc: &Mutation<'gc>) -> Option<MovieLibraryGc<'gc>> {
        self.0.iter().find_map(|entry| {
            if entry.movie.as_ptr() == movie.as_ptr() {
                entry.library.upgrade(mc)
            } else {
                None
            }
        })
    }

    fn get_or_insert(&mut self, movie: SwfMovie<'gc>, mc: &Mutation<'gc>, resource_frame: Rc<Cell<u64>>) -> MovieLibraryGc<'gc> {
        if let Some(library) = self.get(movie, mc) {
            return library;
        }
        let owned_sounds = Rc::new(RefCell::new(Vec::new()));
        let library = Gc::new(mc, RefLock::new(MovieLibrary::new(movie, owned_sounds.clone(), resource_frame)));
        movie.set_library_anchor(mc, unsize!(library => dyn gc_arena::collect::DynCollect<'gc>));
        self.0.push_back(MovieLibraryEntry {
            movie: movie.downgrade(),
            library: Gc::downgrade(library),
            owned_sounds,
        });
        library
    }
}

/// Cumulative outcomes of bitmap eviction scans.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EvictionRejectStats {
    pub cooldown: u64,
    /// Always zero. The permanent shape-fill latch was removed; the field is
    /// retained so the existing `evict_rej_shape` log key stays stable.
    pub shape_fill: u64,
    pub shared_handle: u64,
    pub unloaded: u64,
    pub scans: u64,
}

impl EvictionRejectStats {
    fn record(&mut self, outcome: crate::character::BitmapEvictionOutcome) {
        use crate::character::BitmapEvictionOutcome;
        self.scans = self.scans.saturating_add(1);
        let counter = match outcome {
            BitmapEvictionOutcome::Evicted => None,
            BitmapEvictionOutcome::Cooldown => Some(&mut self.cooldown),
            BitmapEvictionOutcome::SharedHandle => Some(&mut self.shared_handle),
            BitmapEvictionOutcome::Unloaded => Some(&mut self.unloaded),
        };
        if let Some(counter) = counter {
            *counter = counter.saturating_add(1);
        }
    }
}

#[cfg(test)]
mod eviction_reject_stats_tests {
    use super::EvictionRejectStats;
    use crate::character::BitmapEvictionOutcome;

    #[test]
    fn every_scan_records_one_outcome() {
        let mut stats = EvictionRejectStats::default();
        for outcome in [BitmapEvictionOutcome::Evicted, BitmapEvictionOutcome::Cooldown,
            BitmapEvictionOutcome::SharedHandle, BitmapEvictionOutcome::Unloaded] {
            stats.record(outcome);
        }
        assert_eq!(stats, EvictionRejectStats { scans: 4, cooldown: 1, shape_fill: 0, shared_handle: 1, unloaded: 1 });
    }
}

/// Frames the bitmap pass sleeps after completing a full ring over every
/// movie loaded-bitmap queue. Shared/cooldown bitmaps are requeued, so
/// without this sleep the pass re-examines the same un-evictable bitmaps
/// every step (thousands of empty scans per second under pressure).
const BITMAP_EVICT_PASS_COOLDOWN_FRAMES: u64 = 60;

/// Symbol library for multiple movies.
#[derive(Collect)]
#[collect(no_drop)]
pub struct Library<'gc> {
    /// All the movie libraries.
    movie_libraries: MovieLibraries<'gc>,
    #[collect(require_static)]
    resource_frame: Rc<Cell<u64>>,
    cold_scan_movie: usize,
    cold_scan_item: usize,
    /// Next movie whose loaded-bitmap queue the bitmap pass will examine.
    /// Independent of the graphic cursor so neither channel starves the other.
    bitmap_scan_movie: usize,
    /// First frame at which the bitmap pass may run again. Set to the
    /// current frame plus BITMAP_EVICT_PASS_COOLDOWN_FRAMES whenever a pass
    /// wraps past the last movie, so a full ring is followed by a sleep.
    /// The graphic channel is unaffected and keeps advancing every step.
    next_bitmap_evict_frame: u64,
    #[collect(require_static)]
    eviction_reject_stats: EvictionRejectStats,

    /// Sounds registered independently of a movie, owned by AVM2 objects.
    external_sounds: VecDeque<ExternalSoundEntry<'gc>>,
    #[collect(require_static)]
    pending_sound_unloads: VecDeque<SoundHandle>,

    /// The player root is retained even before its display objects are created.
    root_library: Option<MovieLibraryGc<'gc>>,

    /// Libraries backing fonts explicitly registered globally.
    global_font_movies: Vec<SwfMovie<'gc>>,

    /// A cache of seen device fonts.
    // TODO: Descriptors shouldn't be stored in fonts. Fonts should be a list that we iterate and ask "do you match". A font can have zero or many names.
    device_fonts: FontMap<'gc>,

    /// "Global" embedded fonts, registered through AVM2 `Font.registerFont`.
    /// These should be checked before any Movie-specific library's own fonts.
    global_fonts: FontMap<'gc>,

    /// A set of which fonts we've asked from the backend already, to help with negative caching.
    /// If we've asked for a specific font, record it here and don't ask again.
    font_lookup_cache: FnvHashSet<FontQuery>,

    /// Cached font sort queries.
    font_sort_cache: FnvHashMap<FontQuery, Vec<Font<'gc>>>,

    /// The implementation names of each default font.
    default_font_names: FnvHashMap<DefaultFont, Vec<String>>,

    /// The cached list of implementations per default font.
    default_font_cache: FnvHashMap<(DefaultFont, bool, bool), Vec<Font<'gc>>>,

}

impl<'gc> Library<'gc> {
    pub fn empty() -> Self {
        Self {
            movie_libraries: MovieLibraries::default(),
            resource_frame: Rc::new(Cell::new(0)),
            cold_scan_movie: 0,
            cold_scan_item: 0,
            bitmap_scan_movie: 0,
            next_bitmap_evict_frame: 0,
            eviction_reject_stats: EvictionRejectStats::default(),
            external_sounds: VecDeque::new(),
            pending_sound_unloads: VecDeque::new(),
            root_library: None,
            global_font_movies: Vec::new(),
            device_fonts: Default::default(),
            global_fonts: Default::default(),
            font_lookup_cache: Default::default(),
            font_sort_cache: Default::default(),
            default_font_names: Default::default(),
            default_font_cache: Default::default(),
        }
    }

    pub fn library_for_movie(
        &self,
        movie: SwfMovie<'gc>,
        mc: &Mutation<'gc>,
    ) -> Option<Ref<'gc, MovieLibrary<'gc>>> {
        Some(self.movie_libraries.get(movie, mc)?.borrow())
    }

    pub fn library_for_movie_mut(
        &mut self,
        movie: SwfMovie<'gc>,
        mc: &Mutation<'gc>,
    ) -> RefMut<'gc, MovieLibrary<'gc>> {
        self.movie_libraries.get_or_insert(movie, mc, Rc::clone(&self.resource_frame)).borrow_mut(mc)
    }

    pub fn set_root_movie(&mut self, movie: SwfMovie<'gc>, mc: &Mutation<'gc>) {
        self.root_library = Some(self.movie_libraries.get_or_insert(movie, mc, Rc::clone(&self.resource_frame)));
    }

    pub fn known_movies(&self, mc: &Mutation<'gc>) -> Vec<SwfMovie<'gc>> {
        self.movie_libraries.0.iter().filter_map(|entry| entry.movie.upgrade(mc)).collect()
    }

    /// Update before every render so cache hits record the current frame.
    pub fn set_resource_frame(&self, current_frame: u64) {
        self.resource_frame.set(current_frame);
    }

    pub fn resource_frame(&self) -> u64 {
        self.resource_frame.get()
    }

    fn advance_cold_movie(&mut self) {
        self.cold_scan_item = 0;
        self.cold_scan_movie += 1;
        if self.cold_scan_movie >= self.movie_libraries.0.len() {
            self.cold_scan_movie = 0;
        }
    }

    fn loaded_bitmap_len(&self, movie_index: usize, mc: &Mutation<'gc>) -> usize {
        let Some(library) = self.movie_libraries.0.get(movie_index)
            .and_then(|entry| entry.library.upgrade(mc)) else {
            return 0;
        };
        library.borrow().loaded_bitmaps.borrow().len()
    }

    fn take_loaded_bitmap(
        &self,
        movie_index: usize,
        mc: &Mutation<'gc>,
    ) -> Option<(CharacterId, Option<Character<'gc>>)> {
        let library = self.movie_libraries.0.get(movie_index)?
            .library.upgrade(mc)?;
        let library = library.borrow();
        let id = library.loaded_bitmaps.borrow_mut().pop_front()?;
        let character = library.characters.get(&id).copied();
        Some((id, character))
    }

    fn push_loaded_bitmap(&self, movie_index: usize, mc: &Mutation<'gc>, id: CharacterId) {
        if let Some(library) = self.movie_libraries.0.get(movie_index)
            .and_then(|entry| entry.library.upgrade(mc))
        {
            library.borrow().loaded_bitmaps.borrow_mut().push_back(id);
        }
    }

    /// Return cumulative bitmap scan and rejection counts.
    pub fn eviction_reject_stats(&self) -> EvictionRejectStats {
        self.eviction_reject_stats
    }

    /// Inspect at most `max_items` graphics and, while the bitmap pass is
    /// awake, at most `max_items.min(16)` loaded bitmaps. The channels are
    /// decoupled: the graphic pass advances every step (dropping cold shape
    /// meshes first, which releases any `BitmapHandle` they retain), and it
    /// never has to compete with the bitmap pass for quota.
    ///
    /// Graphics are scanned through the `cold_resources` cursor. Bitmaps are
    /// scanned through `loaded_bitmaps`, which only contains bitmaps that
    /// were actually decoded and uploaded: never-decoded bitmaps are not
    /// queued, so the bitmap pass never burns its quota (or the reject
    /// statistics) on `Unloaded` entries. Within one step each movie's
    /// queue is examined at most once (bounded by its length when first
    /// visited), so requeued hot/shared bitmaps cannot spin.
    ///
    /// After the bitmap pass wraps past the last movie it sleeps until
    /// `next_bitmap_evict_frame` (60 frames), so shared/cooldown bitmaps
    /// that cannot be evicted yet are not re-examined every step. The
    /// graphic pass keeps advancing during that sleep, and the bitmap pass
    /// resumes as soon as any retained shape meshes have been dropped.
    ///
    /// `prioritize_bitmaps` is retained for call-site compatibility; both
    /// channels now advance independently every step regardless of it.
    pub fn evict_cold_resources_step(
        &mut self,
        mc: &Mutation<'gc>,
        current_frame: u64,
        cold_frames: u64,
        max_items: usize,
        _prioritize_bitmaps: bool,
    ) -> (usize, usize) {
        self.set_resource_frame(current_frame);
        let min_frame = current_frame.saturating_sub(cold_frames);
        let mut meshes = 0;
        let mut bitmaps = 0;

        // Graphic channel: cursor scan over `cold_resources`, which only
        // holds graphics. This runs every step with its own `max_items`
        // quota, before the bitmap pass, so a cold shape mesh that retains
        // a bitmap handle is dropped first and the bitmap can evict in the
        // same step.
        {
            let mut inspected = 0usize;
            let max_raw_steps = max_items.saturating_mul(8);
            for _ in 0..max_raw_steps {
                if inspected >= max_items { break; }
                if self.movie_libraries.0.is_empty() { break; }
                if self.cold_scan_movie >= self.movie_libraries.0.len() {
                    self.cold_scan_movie = 0;
                    self.cold_scan_item = 0;
                }
                let candidate = self.movie_libraries.0[self.cold_scan_movie].library.upgrade(mc)
                    .map(|library| {
                        let library = library.borrow();
                        let count = library.cold_resources.len();
                        let character = library.cold_resources.get(self.cold_scan_item)
                            .and_then(|id| library.characters.get(id)).copied();
                        (count, character)
                    });
                let Some((count, character)) = candidate else {
                    self.advance_cold_movie();
                    continue;
                };
                match character {
                    Some(Character::Graphic(graphic)) => {
                        meshes += graphic.evict_cold_shapes(min_frame);
                        inspected += 1;
                    }
                    _ => {
                        inspected += 1;
                    }
                }
                self.cold_scan_item += 1;
                if self.cold_scan_item >= count { self.advance_cold_movie(); }
            }
        }

        // Bitmap channel: consume each movie's loaded-bitmap queue under
        // its own smaller budget, throttled by a sleep after each full
        // ring. Skipping it while asleep never blocks the graphic pass.
        if current_frame >= self.next_bitmap_evict_frame {
            use crate::character::BitmapEvictionOutcome;
            let bitmap_max_items = max_items.min(16);
            let movie_count = self.movie_libraries.0.len();
            if movie_count > 0 && bitmap_max_items > 0 {
                if self.bitmap_scan_movie >= movie_count {
                    self.bitmap_scan_movie = 0;
                }
                let mut inspected = 0usize;
                let mut visited = 0usize;
                while inspected < bitmap_max_items && visited < movie_count {
                    let movie_index = self.bitmap_scan_movie;
                    // Bound this movie's examinations to the queue length seen
                    // on entry: entries requeued to the back (cooldown/shared)
                    // must not be re-examined again in the same step.
                    let initial_len = self.loaded_bitmap_len(movie_index, mc);
                    let mut examined = 0usize;
                    while examined < initial_len && inspected < bitmap_max_items {
                        let Some((id, character)) = self.take_loaded_bitmap(movie_index, mc) else {
                            break;
                        };
                        examined += 1;
                        let Some(Character::Bitmap(bitmap)) = character else {
                            // Stale queue entry (character gone or not a bitmap):
                            // drop it without spending quota.
                            continue;
                        };
                        let outcome = bitmap.try_evict_if_cold_with_reason(min_frame);
                        self.eviction_reject_stats.record(outcome);
                        match outcome {
                            BitmapEvictionOutcome::Evicted => {
                                bitmaps += 1;
                                inspected += 1;
                            }
                            BitmapEvictionOutcome::Cooldown
                            | BitmapEvictionOutcome::SharedHandle => {
                                self.push_loaded_bitmap(movie_index, mc, id);
                                inspected += 1;
                            }
                            BitmapEvictionOutcome::Unloaded => {}
                        }
                    }
                    visited += 1;
                    self.bitmap_scan_movie += 1;
                    if self.bitmap_scan_movie >= movie_count {
                        self.bitmap_scan_movie = 0;
                        self.next_bitmap_evict_frame = current_frame
                            .saturating_add(BITMAP_EVICT_PASS_COOLDOWN_FRAMES);
                        break;
                    }
                }
            }
        }
        (meshes, bitmaps)
    }

    /// Track a sound registered outside a movie library without retaining its owner.
    pub fn register_external_sound(&mut self, owner: WeakObject<'gc>, handle: SoundHandle) {
        self.external_sounds.push_back(ExternalSoundEntry { owner, handle });
    }

    /// Process a bounded number of owners and sound unloads.
    /// A mutation context is required to upgrade GC weak references safely.
    pub fn sweep_dead_libraries_step(
        &mut self,
        mc: &Mutation<'gc>,
        audio: &mut dyn AudioBackend,
        max_libraries: usize,
        max_external_sounds: usize,
        max_sound_unloads: usize,
    ) -> (usize, usize) {
        let mut movies = 0;
        for _ in 0..max_libraries.min(self.movie_libraries.0.len()) {
            let entry = self.movie_libraries.0.pop_front().expect("length checked");
            if entry.library.upgrade(mc).is_some() {
                self.movie_libraries.0.push_back(entry);
            } else {
                movies += 1;
                self.pending_sound_unloads.extend(entry.owned_sounds.borrow_mut().drain(..));
            }
        }
        for _ in 0..max_external_sounds.min(self.external_sounds.len()) {
            let entry = self.external_sounds.pop_front().expect("length checked");
            if entry.owner.upgrade(mc).is_some() {
                self.external_sounds.push_back(entry);
            } else {
                self.pending_sound_unloads.push_back(entry.handle);
            }
        }
        let mut sounds = 0;
        for _ in 0..max_sound_unloads {
            let Some(handle) = self.pending_sound_unloads.pop_front() else { break };
            audio.unload_sound(handle);
            sounds += 1;
        }
        (movies, sounds)
    }

    /// Compatibility wrapper that processes all currently tracked owners.
    pub fn sweep_dead_libraries(
        &mut self,
        mc: &Mutation<'gc>,
        audio: &mut dyn AudioBackend,
    ) -> (usize, usize) {
        self.sweep_dead_libraries_step(mc, audio, usize::MAX, usize::MAX, usize::MAX)
    }

    /// Total uncompressed SWF bytes for indexed movies that remain reachable.
    pub fn estimated_swf_bytes(&self, mc: &Mutation<'gc>) -> u64 {
        let mut seen = FnvHashSet::default();
        self.movie_libraries.0.iter().filter_map(|entry| entry.movie.upgrade(mc))
            .filter(|movie| seen.insert(movie.as_ptr()))
            .map(|movie| movie.data().len() as u64)
            .sum()
    }

    /// Estimated CPU bytes retained by decoded vector shape definitions.
    ///
    /// `swf::Shape` records are kept for retessellation, so they are counted by
    /// `Vec` capacity rather than by the compressed SWF size.
    pub fn estimated_shape_cpu_bytes(&self, mc: &Mutation<'gc>) -> u64 {
        let mut total = 0u64;
        for entry in &self.movie_libraries.0 {
            let Some(library) = entry.library.upgrade(mc) else {
                continue;
            };
            let library = library.borrow();
            for character in library.characters.values() {
                if let Character::Graphic(graphic) = character {
                    total = total.saturating_add(graphic.shape_cpu_bytes() as u64);
                }
            }
        }
        total
    }

    /// Returns the default Font implementations behind the built in names (ie `_sans`)
    pub fn default_font(
        &mut self,
        name: DefaultFont,
        is_bold: bool,
        is_italic: bool,
        ui: &dyn UiBackend,
        renderer: &mut dyn RenderBackend,
        gc_context: &Mutation<'gc>,
    ) -> Vec<Font<'gc>> {
        // Can't use entry api here as we want to use self for `load_device_font`.
        // Cache the value as this will be looked up a lot, and font lookup by name can be expensive if lots of fonts exist.
        if let Some(cache) = self.default_font_cache.get(&(name, is_bold, is_italic)) {
            return cache.clone();
        }

        let mut result = vec![];
        // First try to find any exactly matching fonts.
        for name in self.default_font_names.entry(name).or_default().clone() {
            let query = FontQuery::new(FontType::Device, name, is_bold, is_italic);
            if let Some(font) = self.get_or_load_exact_device_font(&query, ui, renderer, gc_context)
            {
                result.push(font);
                break; // TODO: Return multiple fonts when it's needed.
            }
        }

        // Nothing found, try a compatible font.
        if result.is_empty() {
            for name in self.default_font_names.entry(name).or_default().clone() {
                let query = FontQuery::new(FontType::Device, name, is_bold, is_italic);
                if let Some(font) = self.device_fonts.find(&query) {
                    result.push(font);
                    break; // TODO: Return multiple fonts when it's needed.
                }
            }
        }

        self.default_font_cache
            .insert((name, is_bold, is_italic), result.clone());
        result
    }

    /// Returns the device font exactly matching the requested options.
    fn get_or_load_exact_device_font(
        &mut self,
        query: &FontQuery,
        ui: &dyn UiBackend,
        renderer: &mut dyn RenderBackend,
        gc_context: &Mutation<'gc>,
    ) -> Option<Font<'gc>> {
        // If we have the exact matching font already, use that
        // TODO: We should instead ask each font if it matches a given name. Partial matches are allowed, and fonts may have any amount of names.
        if let Some(font) = self.device_fonts.get(query) {
            return Some(font);
        }

        // We don't have this font already. Did we ask for it before?
        let new_request = self.font_lookup_cache.insert(query.clone());
        if new_request {
            // First time asking for this font, see if our backend can provide anything relevant
            ui.load_device_font(query, &mut |definition| {
                self.register_device_font(gc_context, renderer, definition)
            });

            // Check again. A backend may or may not have provided some new fonts,
            // and they may or may not be relevant to the one we're asking for.
            if let Some(font) = self.device_fonts.get(query) {
                return Some(font);
            }

            let name = &query.name;
            let is_bold = query.is_bold;
            let is_italic = query.is_italic;
            warn!("Unknown device font \"{name}\" (bold: {is_bold}, italic: {is_italic})");
        }

        None
    }

    /// Returns the device font compatible with the requested options.
    pub fn get_or_load_device_font(
        &mut self,
        name: &str,
        is_bold: bool,
        is_italic: bool,
        ui: &dyn UiBackend,
        renderer: &mut dyn RenderBackend,
        gc_context: &Mutation<'gc>,
    ) -> Option<Font<'gc>> {
        let query = FontQuery::new(FontType::Device, name.to_owned(), is_bold, is_italic);

        // Try to find an exactly matching font.
        if let Some(font) = self.get_or_load_exact_device_font(&query, ui, renderer, gc_context) {
            return Some(font);
        }

        // Fallback: Try to find an existing font to re-use instead of giving up.
        self.device_fonts.find(&query)
    }

    fn sort_device_fonts(
        &mut self,
        query: &FontQuery,
        ui: &dyn UiBackend,
        renderer: &mut dyn RenderBackend,
        gc_context: &Mutation<'gc>,
    ) -> Vec<Font<'gc>> {
        // First, ask the backend to sort the fonts for us.
        let fonts = ui.sort_device_fonts(query, &mut |definition| {
            self.register_device_font(gc_context, renderer, definition)
        });

        let fonts: Vec<Font<'gc>> = fonts
            .iter()
            .filter_map(|font_query| self.device_fonts.get(font_query))
            .collect();

        if !fonts.is_empty() {
            return fonts;
        }

        // When the backend failed (or doesn't support sorting fonts), fall back
        // to loading one font only without sorting.
        let font = self.get_or_load_device_font(
            &query.name,
            query.is_bold,
            query.is_italic,
            ui,
            renderer,
            gc_context,
        );
        font.map(|font| vec![font]).unwrap_or_default()
    }

    pub fn get_or_sort_device_fonts(
        &mut self,
        name: &str,
        is_bold: bool,
        is_italic: bool,
        ui: &dyn UiBackend,
        renderer: &mut dyn RenderBackend,
        gc_context: &Mutation<'gc>,
    ) -> Vec<Font<'gc>> {
        // TODO We should be able to return a &Vec here, but (1) the borrow
        //   checker is too strict and doesn't allow if branching, and
        //   (2) there's no way to insert a value and get a reference to
        //   it at the same time.
        let query = FontQuery::new(FontType::Device, name.to_owned(), is_bold, is_italic);
        if let Some(fonts) = self.font_sort_cache.get(&query) {
            return fonts.clone();
        }

        let fonts = self.sort_device_fonts(&query, ui, renderer, gc_context);
        self.font_sort_cache.insert(query, fonts.clone());
        fonts
    }

    pub fn set_default_font(&mut self, font: DefaultFont, names: Vec<String>) {
        self.default_font_names.insert(font, names);
        self.default_font_cache.clear();
    }

    pub fn register_device_font(
        &mut self,
        gc_context: &Mutation<'gc>,
        renderer: &mut dyn RenderBackend,
        definition: FontDefinition<'_>,
    ) {
        match definition {
            FontDefinition::SwfTag(tag, encoding) => {
                let font =
                    Font::from_swf_tag(gc_context, renderer, tag, encoding, FontType::Device);
                let name = font.descriptor().name().to_owned();
                let is_bold = font.descriptor().bold();
                let is_italic = font.descriptor().italic();
                tracing::debug!(
                    "Loaded new device font \"{name}\" (bold: {is_bold}, italic: {is_italic}) from swf tag"
                );
                self.device_fonts.register(font);
            }
            FontDefinition::FontFile {
                name,
                is_bold,
                is_italic,
                data,
                index,
            } => {
                let descriptor = FontDescriptor::from_parts(&name, is_bold, is_italic);
                if let Ok(font) =
                    Font::from_font_file(gc_context, descriptor, data, index, FontType::Device)
                {
                    let name = font.descriptor().name().to_owned();
                    tracing::debug!(
                        "Loaded new device font \"{name}\" (bold: {is_bold}, italic: {is_italic}) from file"
                    );
                    self.device_fonts.register(font);
                } else {
                    warn!("Failed to load device font from file");
                }
            }
            FontDefinition::ExternalRenderer {
                name,
                is_bold,
                is_italic,
                font_renderer,
            } => {
                let descriptor = FontDescriptor::from_parts(&name, is_bold, is_italic);
                let font = Font::from_renderer(gc_context, descriptor, font_renderer);
                tracing::debug!(
                    "Loaded new externally rendered font \"{name}\" (bold: {is_bold}, italic: {is_italic})"
                );
                self.device_fonts.register(font);
            }
        }
        self.default_font_cache.clear();
    }

    /// Find a font by its name and parameters.
    pub fn get_embedded_font_by_name(
        &self,
        name: &str,
        font_type: FontType,
        is_bold: bool,
        is_italic: bool,
        movie: Option<SwfMovie<'gc>>,
        mc: &Mutation<'gc>,
    ) -> Option<Font<'gc>> {
        let query = FontQuery::new(font_type, name.to_owned(), is_bold, is_italic);
        if let Some(font) = self.global_fonts.find(&query) {
            return Some(font);
        }
        if let Some(movie) = movie
            && let Some(library) = self.library_for_movie(movie, mc)
        {
            if let Some((_, font)) = library.character_by_export_name(&WString::from_utf8(name)) {
                // Exporting a font seems to override font lookup completely.
                return if let Character::Font(font) = font {
                    Some(font)
                } else {
                    None
                };
            }
            if let Some(font) = library.fonts.find(&query) {
                return Some(font);
            }
        }
        None
    }

    pub fn global_fonts(&self) -> Vec<Font<'gc>> {
        self.global_fonts.all()
    }

    pub fn register_global_font(&mut self, font: Font<'gc>, movie: SwfMovie<'gc>) {
        let query = FontQuery::from_descriptor(font.font_type(), font.descriptor());
        if self.global_fonts.get(&query).is_none() {
            self.global_font_movies.push(movie);
        }
        self.global_fonts.register(font);
    }

    /// Evicts cached font resources that haven't been used, across all device
    /// fonts. Meant to be called once per rendered frame.
    pub fn sweep_font_caches(&self) {
        for font in self.device_fonts.iter_all() {
            font.sweep_caches();
        }
    }
}

#[derive(Collect, Default)]
#[collect(no_drop)]
struct FontMap<'gc>(FnvHashMap<FontQuery, Font<'gc>>);

impl<'gc> FontMap<'gc> {
    pub fn register(&mut self, font: Font<'gc>) {
        self.register_with_descriptor(font, font.descriptor());
    }

    pub fn register_with_descriptor(&mut self, font: Font<'gc>, descriptor: &FontDescriptor) {
        self.0
            .entry(FontQuery::from_descriptor(font.font_type(), descriptor))
            .or_insert(font);
    }

    pub fn get(&self, font_query: &FontQuery) -> Option<Font<'gc>> {
        self.0.get(font_query).copied()
    }

    pub fn find(&self, font_query: &FontQuery) -> Option<Font<'gc>> {
        // The order here is specific, and tested in `tests/swfs/fonts/embed_matching/fallback_preferences`

        // Exact match
        if let Some(font) = self.get(font_query) {
            return Some(font);
        }

        let is_italic = font_query.is_italic;
        let is_bold = font_query.is_bold;

        let mut fallback_query = font_query.clone();
        if is_italic ^ is_bold {
            // If one is set (but not both), then try upgrading to bold italic...
            fallback_query.is_bold = true;
            fallback_query.is_italic = true;
            if let Some(font) = self.get(&fallback_query) {
                return Some(font);
            }

            // and then downgrading to regular
            fallback_query.is_bold = false;
            fallback_query.is_italic = false;
            if let Some(font) = self.get(&fallback_query) {
                return Some(font);
            }

            // and then finally whichever one we don't have set
            fallback_query.is_bold = !is_bold;
            fallback_query.is_italic = !is_italic;
            if let Some(font) = self.get(&fallback_query) {
                return Some(font);
            }
        } else {
            // We don't have an exact match and we were either looking for regular or bold-italic

            if is_italic && is_bold {
                // Do we have regular? (unless we already looked for it)
                fallback_query.is_bold = false;
                fallback_query.is_italic = false;
                if let Some(font) = self.get(&fallback_query) {
                    return Some(font);
                }
            }

            // Do we have bold?
            fallback_query.is_bold = true;
            fallback_query.is_italic = false;
            if let Some(font) = self.get(&fallback_query) {
                return Some(font);
            }

            // Do we have italic?
            fallback_query.is_bold = false;
            fallback_query.is_italic = true;
            if let Some(font) = self.get(&fallback_query) {
                return Some(font);
            }

            if !is_bold && !is_italic {
                // Do we have bold italic? (unless we already looked for it)
                fallback_query.is_bold = true;
                fallback_query.is_italic = true;
                if let Some(font) = self.get(&fallback_query) {
                    return Some(font);
                }
            }
        }

        None
    }

    pub fn all(&self) -> Vec<Font<'gc>> {
        self.0.values().copied().collect()
    }

    pub fn iter_all(&self) -> impl Iterator<Item = Font<'gc>> {
        self.0.values().copied()
    }
}

#[cfg(test)]
mod movie_library_lifetime_tests {
    use super::*;
    use crate::avm2::{Class, Namespace, QName};
    use crate::backend::audio::NullAudioBackend;
    use crate::display_object::MovieClip;
    use crate::tag_utils::SwfMovieData;
    use gc_arena::{Arena, Rootable};

    #[derive(Collect)]
    #[collect(no_drop)]
    struct Root<'gc> {
        library: Library<'gc>,
        clip: Option<MovieClip<'gc>>,
        class: Option<Class<'gc>>,
        movie: Option<SwfMovie<'gc>>,
        object: Option<crate::avm2::Object<'gc>>,
    }

    fn arena() -> Arena<Rootable![Root<'_>]> {
        Arena::new(|_| Root { library: Library::empty(), clip: None, class: None, movie: None, object: None })
    }

    fn sound(audio: &mut NullAudioBackend) -> SoundHandle {
        audio.register_sound(&swf::Sound {
            id: 1,
            format: swf::SoundFormat {
                compression: swf::AudioCompression::Uncompressed,
                sample_rate: 44100,
                is_16_bit: true,
                is_stereo: false,
            },
            num_samples: 1,
            data: &[0, 0],
        }).unwrap()
    }

    #[test]
    fn bounded_sweep_defers_unloads_and_rotates_libraries() {
        let mut arena = arena();
        let mut audio = NullAudioBackend::new();
        let handles = [sound(&mut audio), sound(&mut audio), sound(&mut audio)];
        arena.mutate_root(|mc, root| {
            let live = SwfMovie::new(mc, SwfMovieData::empty(10, None));
            root.library.library_for_movie_mut(live, mc);
            root.movie = Some(live);
            let dead = SwfMovie::new(mc, SwfMovieData::empty(10, None));
            let mut library = root.library.library_for_movie_mut(dead, mc);
            for (i, handle) in handles.into_iter().enumerate() {
                assert!(library.register_character(i as u16, Character::Sound(handle)));
            }
        });
        arena.finish_cycle();
        assert_eq!(arena.mutate_root(|mc, r| r.library.sweep_dead_libraries_step(mc, &mut audio, 1, 0, 1)), (0, 0));
        assert_eq!(arena.mutate_root(|mc, r| r.library.sweep_dead_libraries_step(mc, &mut audio, 1, 0, 1)), (1, 1));
        assert_eq!(audio.registered_sound_count(), Some(2));
        assert_eq!(arena.mutate_root(|mc, r| r.library.sweep_dead_libraries_step(mc, &mut audio, 0, 0, 1)), (0, 1));
        assert_eq!(arena.mutate_root(|mc, r| r.library.sweep_dead_libraries_step(mc, &mut audio, 0, 0, 1)), (0, 1));
        assert_eq!(audio.registered_sound_count(), Some(0));
    }

    #[test]
    fn external_sound_follows_weak_owner_and_unload_budget() {
        use crate::avm2::object::ScriptObject;
        let mut arena = arena();
        let mut audio = NullAudioBackend::new();
        let handle = sound(&mut audio);
        arena.mutate_root(|mc, root| {
            let name = QName::new(Namespace::any(), AvmString::new_utf8(mc, "owner"));
            let class = Class::custom_new(name, None, None, Box::new([]), mc);
            class.init_empty_vtable(mc);
            let owner = ScriptObject::custom_object(mc, class, None, class.vtable());
            root.library.register_external_sound(owner.downgrade(), handle);
            root.object = Some(owner);
        });
        arena.finish_cycle();
        assert_eq!(arena.mutate_root(|mc, r| r.library.sweep_dead_libraries_step(mc, &mut audio, 0, 1, 1)), (0, 0));
        arena.mutate_root(|_, r| r.object = None);
        arena.finish_cycle();
        assert_eq!(arena.mutate_root(|mc, r| r.library.sweep_dead_libraries_step(mc, &mut audio, 0, 1, 0)), (0, 0));
        assert_eq!(audio.registered_sound_count(), Some(1));
        assert_eq!(arena.mutate_root(|mc, r| r.library.sweep_dead_libraries_step(mc, &mut audio, 0, 0, 1)), (0, 1));
        assert_eq!(audio.registered_sound_count(), Some(0));
    }

    #[test]
    fn ten_loads_release_movie_libraries_and_sounds() {
        let mut arena = arena();
        let mut audio = NullAudioBackend::new();
        let mut swept = (0, 0);
        for _ in 0..10 {
            let handle = sound(&mut audio);
            arena.mutate_root(|mc, root| {
                let movie = SwfMovie::new(mc, SwfMovieData::empty(10, None));
                assert!(root.library.library_for_movie_mut(movie, mc)
                    .register_character(1, Character::Sound(handle)));
                assert_eq!(root.library.known_movies(mc).len(), 1);
            });
            arena.finish_cycle();
            let result = arena.mutate_root(|mc, root| root.library.sweep_dead_libraries(mc, &mut audio));
            swept.0 += result.0;
            swept.1 += result.1;
            assert_eq!(arena.mutate(|mc, root| root.library.known_movies(mc).len()), 0);
            assert_eq!(audio.registered_sound_count(), Some(0));
        }
        assert_eq!(swept, (10, 10));
    }

    #[test]
    fn live_display_object_and_class_keep_movie_library_and_sound() {
        let mut arena = arena();
        let mut audio = NullAudioBackend::new();
        let handle = sound(&mut audio);
        arena.mutate_root(|mc, root| {
            let movie = SwfMovie::new(mc, SwfMovieData::empty(10, None));
            root.library.library_for_movie_mut(movie, mc).register_character(1, Character::Sound(handle));
            root.clip = Some(MovieClip::new(movie, mc));
            let name = QName::new(Namespace::any(), AvmString::new_utf8(mc, "asset"));
            let class = Class::custom_new(name, None, None, Box::new([]), mc);
            class.set_class_symbol(mc, movie, 1);
            root.class = Some(class);
        });
        arena.finish_cycle();
        assert_eq!(arena.mutate_root(|mc, root| root.library.sweep_dead_libraries(mc, &mut audio)), (0, 0));
        assert!(audio.get_sound_duration(handle).is_some());
        arena.mutate_root(|_, root| root.clip = None);
        arena.finish_cycle();
        assert_eq!(arena.mutate_root(|mc, root| root.library.sweep_dead_libraries(mc, &mut audio)), (0, 0));
        arena.mutate_root(|_, root| root.class = None);
        arena.finish_cycle();
        assert_eq!(arena.mutate_root(|mc, root| root.library.sweep_dead_libraries(mc, &mut audio)), (1, 1));
        assert!(audio.get_sound_duration(handle).is_none());
    }

    #[test]
    fn imported_sound_remains_owned_by_its_source_library() {
        let mut arena = arena();
        let mut audio = NullAudioBackend::new();
        let handle = sound(&mut audio);
        arena.mutate_root(|mc, root| {
            let source = SwfMovie::new(mc, SwfMovieData::empty(10, None));
            let importer = SwfMovie::new(mc, SwfMovieData::empty(10, None));
            root.library.library_for_movie_mut(source, mc).register_character(1, Character::Sound(handle));
            root.library.library_for_movie_mut(importer, mc)
                .register_imported_character(2, Character::Sound(handle), source);
            root.movie = Some(importer);
        });
        arena.finish_cycle();
        assert_eq!(arena.mutate_root(|mc, root| root.library.sweep_dead_libraries(mc, &mut audio)), (0, 0));
        assert!(audio.get_sound_duration(handle).is_some());
        arena.mutate_root(|_, root| root.movie = None);
        arena.finish_cycle();
        assert_eq!(arena.mutate_root(|mc, root| root.library.sweep_dead_libraries(mc, &mut audio)), (2, 1));
        assert!(audio.get_sound_duration(handle).is_none());
    }

    #[test]
    fn undecoded_bitmaps_do_not_consume_the_eviction_quota() {
        use crate::character::{BitmapCharacter, CompressedBitmap};
        use crate::tag_utils::SwfSlice;
        use gc_arena::Mutation;
        use ruffle_render::bitmap::{BitmapHandle, BitmapHandleImpl};
        use std::sync::Arc;

        #[derive(Debug)]
        struct TestHandle;
        impl BitmapHandleImpl for TestHandle {}

        fn bitmap<'gc>(movie: SwfMovie<'gc>) -> BitmapCharacter<'gc> {
            BitmapCharacter::new(CompressedBitmap::Jpeg {
                data: SwfSlice::empty(movie), alpha: None, jpeg_tables: None, width: 1, height: 1,
            })
        }

        fn loaded_bitmap<'gc>(
            mc: &Mutation<'gc>,
            movie: SwfMovie<'gc>,
            frame: u64,
        ) -> Gc<'gc, BitmapCharacter<'gc>> {
            let bitmap = Gc::new(mc, bitmap(movie));
            bitmap.set_loaded_handle_for_test(BitmapHandle(Arc::new(TestHandle)), frame);
            bitmap
        }

        // Kept alive across steps so bitmap 11 has a shared handle (a live
        // shape-mesh clone) until it is explicitly dropped below.
        let shared_keep = BitmapHandle(Arc::new(TestHandle));

        let mut arena = arena();
        arena.mutate_root(|mc, root| {
            let movie = SwfMovie::new(mc, SwfMovieData::empty(10, None));
            let mut library = root.library.library_for_movie_mut(movie, mc);
            // A long run of never-decoded bitmaps: they are registered but
            // never enter `loaded_bitmaps`, so the bitmap pass cannot see
            // (or be charged for) them at all.
            for id in 1..=8u16 {
                assert!(library.register_character(id, Character::Bitmap(Gc::new(mc, bitmap(movie)))));
            }
            assert!(library.cold_resources.is_empty());

            // Queue: [9 cold, 10 hot, 11 shared].
            assert!(library.register_character(9, Character::Bitmap(loaded_bitmap(mc, movie, 0))));
            library.enqueue_loaded_bitmap_for_test(9);
            assert!(library.register_character(10, Character::Bitmap(loaded_bitmap(mc, movie, 1_000))));
            library.enqueue_loaded_bitmap_for_test(10);
            let shared = Gc::new(mc, bitmap(movie));
            shared.set_loaded_handle_for_test(shared_keep.clone(), 0);
            assert!(library.register_character(11, Character::Bitmap(shared)));
            library.enqueue_loaded_bitmap_for_test(11);
            assert_eq!(library.loaded_bitmap_ids_for_test(), vec![9, 10, 11]);
            root.movie = Some(movie);
        });

        // One bitmap-channel step with a generous quota must examine each
        // queued bitmap exactly once: the cold one is evicted, the hot and
        // shared ones stay queued in order, and nothing spins. The eight
        // undecoded bitmaps are not in the scan set, so `unloaded` stays 0.
        let (meshes, evicted) = arena
            .mutate_root(|mc, root| root.library.evict_cold_resources_step(mc, 1_000, 100, 100, true));
        assert_eq!((meshes, evicted), (0, 1));
        let stats = arena.mutate(|_, root| root.library.eviction_reject_stats());
        assert_eq!(
            stats,
            EvictionRejectStats { scans: 3, cooldown: 1, shape_fill: 0, shared_handle: 1, unloaded: 0 }
        );
        let queued = arena.mutate(|mc, root| {
            let movie = root.movie.expect("movie retained");
            let library = root.library.library_for_movie(movie, mc).expect("library alive");
            library.loaded_bitmap_ids_for_test()
        });
        assert_eq!(queued, vec![10, 11]);

        // Once the shared clone is gone, a later bitmap step evicts 11 while
        // the hot bitmap 10 keeps its place at the front of the queue. The
        // first step completed a full ring over the single movie, so the
        // bitmap pass sleeps until frame 1060: the step at 1030 is a no-op
        // for bitmaps, and only the step past the cooldown scans again.
        drop(shared_keep);
        arena.mutate_root(|mc, root| root.library.evict_cold_resources_step(mc, 1_030, 100, 100, true));
        let (_, evicted) = arena
            .mutate_root(|mc, root| root.library.evict_cold_resources_step(mc, 1_100, 100, 100, true));
        assert_eq!(evicted, 1);
        let stats = arena.mutate(|_, root| root.library.eviction_reject_stats());
        assert_eq!(stats.scans, 5);
        assert_eq!(stats.unloaded, 0);
        let queued = arena.mutate(|mc, root| {
            let movie = root.movie.expect("movie retained");
            let library = root.library.library_for_movie(movie, mc).expect("library alive");
            library.loaded_bitmap_ids_for_test()
        });
        assert_eq!(queued, vec![10]);
    }

    #[test]
    fn bitmap_pass_sleeps_after_a_full_ring_while_graphics_continue() {
        use crate::character::{BitmapCharacter, CompressedBitmap};
        use crate::tag_utils::SwfSlice;
        use gc_arena::Mutation;
        use ruffle_render::bitmap::{BitmapHandle, BitmapHandleImpl};
        use std::sync::Arc;

        #[derive(Debug)]
        struct TestHandle;
        impl BitmapHandleImpl for TestHandle {}

        fn bitmap<'gc>(movie: SwfMovie<'gc>) -> BitmapCharacter<'gc> {
            BitmapCharacter::new(CompressedBitmap::Jpeg {
                data: SwfSlice::empty(movie), alpha: None, jpeg_tables: None, width: 1, height: 1,
            })
        }

        fn loaded_bitmap<'gc>(
            mc: &Mutation<'gc>,
            movie: SwfMovie<'gc>,
            frame: u64,
        ) -> Gc<'gc, BitmapCharacter<'gc>> {
            let bitmap = Gc::new(mc, bitmap(movie));
            bitmap.set_loaded_handle_for_test(BitmapHandle(Arc::new(TestHandle)), frame);
            bitmap
        }

        // Kept alive across the first pass so bitmap 11 stays shared.
        let shared_keep = BitmapHandle(Arc::new(TestHandle));

        let mut arena = arena();
        arena.mutate_root(|mc, root| {
            let movie = SwfMovie::new(mc, SwfMovieData::empty(10, None));
            let mut library = root.library.library_for_movie_mut(movie, mc);
            // Queue: [9 cold, 11 shared].
            assert!(library.register_character(9, Character::Bitmap(loaded_bitmap(mc, movie, 0))));
            library.enqueue_loaded_bitmap_for_test(9);
            let shared = Gc::new(mc, bitmap(movie));
            shared.set_loaded_handle_for_test(shared_keep.clone(), 0);
            assert!(library.register_character(11, Character::Bitmap(shared)));
            library.enqueue_loaded_bitmap_for_test(11);
            // Dummy entries in the graphic cursor exercise the graphic
            // channel without needing a tessellated shape: the channel
            // still advances its cursor item by item while bitmaps sleep.
            assert!(library.register_character(20, Character::Bitmap(Gc::new(mc, bitmap(movie)))));
            assert!(library.register_character(21, Character::Bitmap(Gc::new(mc, bitmap(movie)))));
            library.cold_resources.push(20);
            library.cold_resources.push(21);
            root.movie = Some(movie);
        });

        // First pass evicts the cold bitmap, requeues the shared one, and
        // completes the only movie ring, so the pass sleeps until 1060.
        let (meshes, evicted) = arena
            .mutate_root(|mc, root| root.library.evict_cold_resources_step(mc, 1_000, 100, 16, true));
        assert_eq!((meshes, evicted), (0, 1));
        let stats = arena.mutate(|_, root| root.library.eviction_reject_stats());
        assert_eq!(stats.scans, 2);
        assert_eq!(stats.shared_handle, 1);
        assert_eq!(arena.mutate(|_, root| root.library.next_bitmap_evict_frame), 1_060);

        // Inside the sleep the bitmap pass does not rescan (scans and the
        // queue are unchanged), but the graphic cursor still advances.
        arena.mutate_root(|_, root| {
            root.library.cold_scan_movie = 0;
            root.library.cold_scan_item = 0;
        });
        let (meshes, evicted) = arena
            .mutate_root(|mc, root| root.library.evict_cold_resources_step(mc, 1_030, 100, 1, true));
        assert_eq!((meshes, evicted), (0, 0));
        let stats = arena.mutate(|_, root| root.library.eviction_reject_stats());
        assert_eq!(stats.scans, 2);
        assert_eq!(arena.mutate(|_, root| root.library.cold_scan_item), 1);
        let queued = arena.mutate(|mc, root| {
            let movie = root.movie.expect("movie retained");
            let library = root.library.library_for_movie(movie, mc).expect("library alive");
            library.loaded_bitmap_ids_for_test()
        });
        assert_eq!(queued, vec![11]);

        // Past the cooldown the pass resumes and evicts 11 as soon as the
        // shared clone is gone, then sleeps for another 60 frames.
        drop(shared_keep);
        let (_, evicted) = arena
            .mutate_root(|mc, root| root.library.evict_cold_resources_step(mc, 1_060, 100, 16, true));
        assert_eq!(evicted, 1);
        let stats = arena.mutate(|_, root| root.library.eviction_reject_stats());
        assert_eq!(stats.scans, 3);
        assert_eq!(arena.mutate(|_, root| root.library.next_bitmap_evict_frame), 1_120);
        let queued = arena.mutate(|mc, root| {
            let movie = root.movie.expect("movie retained");
            let library = root.library.library_for_movie(movie, mc).expect("library alive");
            library.loaded_bitmap_ids_for_test()
        });
        assert!(queued.is_empty());
    }
}
