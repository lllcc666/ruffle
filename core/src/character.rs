use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::sync::Arc;

use crate::backend::audio::SoundHandle;
use crate::binary_data::BinaryData;
use crate::display_object::{
    Avm1Button, Avm2Button, BitmapClass, EditText, Graphic, MorphShape, MovieClip, Text, Video,
};
use crate::font::Font;
use crate::tag_utils::SwfSlice;
use gc_arena::barrier::unlock;
use gc_arena::lock::Lock;
use gc_arena::{Collect, Gc, Mutation};
use ruffle_render::backend::RenderBackend;
use ruffle_render::bitmap::{Bitmap as RenderBitmap, BitmapHandle, BitmapSize};
use ruffle_render::error::Error as RenderError;
use swf::DefineBitsLossless;

#[derive(Copy, Clone, Collect, Debug)]
#[collect(no_drop)]
pub enum Character<'gc> {
    EditText(EditText<'gc>),
    Graphic(Graphic<'gc>),
    MovieClip(MovieClip<'gc>),
    Bitmap(Gc<'gc, BitmapCharacter<'gc>>),
    Avm1Button(Avm1Button<'gc>),
    Avm2Button(Avm2Button<'gc>),
    Font(Font<'gc>),
    MorphShape(MorphShape<'gc>),
    Text(Text<'gc>),
    Sound(#[collect(require_static)] SoundHandle),
    Video(Video<'gc>),
    BinaryData(Gc<'gc, BinaryData>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BitmapEvictionOutcome {
    Evicted,
    Cooldown,
    SharedHandle,
    Unloaded,
}

#[derive(Collect, Debug)]
#[collect(no_drop)]
pub struct BitmapCharacter<'gc> {
    #[collect(require_static)]
    compressed: CompressedBitmap,
    /// A lazily constructed GPU handle, used when performing fills with this bitmap
    #[collect(require_static)]
    handle: RefCell<Option<BitmapHandle>>,
    #[collect(require_static)]
    last_used_frame: Cell<u64>,
    /// The bitmap class set by `SymbolClass` - this is used when we instantaite
    /// a `Bitmap` displayobject.
    avm2_class: Lock<BitmapClass<'gc>>,
}

impl<'gc> BitmapCharacter<'gc> {
    pub fn new(compressed: CompressedBitmap) -> Self {
        Self {
            compressed,
            handle: RefCell::new(None),
            last_used_frame: Cell::new(0),
            avm2_class: Lock::new(BitmapClass::NoSubclass),
        }
    }

    pub fn compressed(&self) -> &CompressedBitmap {
        &self.compressed
    }

    pub fn avm2_class(&self) -> BitmapClass<'gc> {
        self.avm2_class.get()
    }

    pub fn set_avm2_class(this: Gc<'gc, Self>, bitmap_class: BitmapClass<'gc>, mc: &Mutation<'gc>) {
        unlock!(Gc::write(mc, this), Self, avm2_class).set(bitmap_class);
    }

    pub fn is_loaded(&self) -> bool {
        self.handle.borrow().is_some()
    }

    pub fn bitmap_handle(
        &self,
        backend: &mut dyn RenderBackend,
    ) -> Result<BitmapHandle, RenderError> {
        self.bitmap_handle_at(backend, self.last_used_frame.get())
    }

    pub(crate) fn bitmap_handle_at(
        &self,
        backend: &mut dyn RenderBackend,
        frame: u64,
    ) -> Result<BitmapHandle, RenderError> {
        self.last_used_frame.set(frame);
        if let Some(handle) = self.handle.borrow().as_ref() {
            return Ok(handle.clone());
        }
        let decoded = self.compressed.decode()?;
        let handle = backend.register_bitmap(decoded)?;
        *self.handle.borrow_mut() = Some(handle.clone());
        Ok(handle)
    }

    /// Release only a cold handle proven to have no other known owners.
    pub fn try_evict_if_cold(&self, min_frame: u64) -> bool {
        self.try_evict_if_cold_with_reason(min_frame) == BitmapEvictionOutcome::Evicted
    }

    pub(crate) fn try_evict_if_cold_with_reason(&self, min_frame: u64) -> BitmapEvictionOutcome {
        // Count exactly one reason per scan: unloaded, cooldown, then shared.
        // A live shape mesh keeps its own `BitmapHandle` clone, so the strong
        // count below is the authoritative "someone else still draws with this
        // texture" signal - no permanent per-bitmap latch is needed.
        let mut slot = self.handle.borrow_mut();
        let Some(handle) = slot.as_ref() else {
            return BitmapEvictionOutcome::Unloaded;
        };
        if self.last_used_frame.get() >= min_frame {
            return BitmapEvictionOutcome::Cooldown;
        }
        if Arc::strong_count(&handle.0) != 1 {
            return BitmapEvictionOutcome::SharedHandle;
        }
        *slot = None;
        BitmapEvictionOutcome::Evicted
    }

    /// Test hook: pretend a decoded handle was uploaded at `frame`.
    #[cfg(test)]
    pub(crate) fn set_loaded_handle_for_test(&self, handle: BitmapHandle, frame: u64) {
        *self.handle.borrow_mut() = Some(handle);
        self.last_used_frame.set(frame);
    }
}

/// Holds a bitmap from an SWF tag, plus the decoded width/height.
/// We avoid decompressing the image until it's actually needed - some pathological SWFS
/// like 'House' have thousands of highly-compressed (mostly empty) bitmaps, which can
/// take over 10GB of ram if we decompress them all during preloading.
#[derive(Clone, Debug)]
pub enum CompressedBitmap {
    Jpeg {
        data: SwfSlice,
        alpha: Option<SwfSlice>,
        jpeg_tables: Option<SwfSlice>,
        width: u32,
        height: u32,
    },
    Lossless {
        id: u16,
        format: swf::BitmapFormat,
        width: u16,
        height: u16,
        version: u8,
        data: SwfSlice,
    },
}

#[cfg(test)]
mod eviction_tests {
    use super::*;
    use crate::tag_utils::SwfMovieData;
    use gc_arena::{Arena, Rootable};
    use ruffle_render::bitmap::BitmapHandleImpl;
    #[derive(Debug)]
    struct TestHandle;
    impl BitmapHandleImpl for TestHandle {}

    #[test]
    fn bitmap_eviction_requires_cold_and_unique_handle() {
        let arena = Arena::<Rootable![()]>::new(|_| ());
        arena.mutate(|mc, _| {
            let movie = crate::tag_utils::SwfMovie::new(mc, SwfMovieData::empty(10, None));
            let bitmap = BitmapCharacter::new(CompressedBitmap::Jpeg {
                data: SwfSlice::empty(movie), alpha: None, jpeg_tables: None, width: 1, height: 1,
            });
            // Lazily registered handle: nothing has been uploaded yet.
            assert!(!bitmap.is_loaded());
            assert_eq!(bitmap.try_evict_if_cold_with_reason(0), BitmapEvictionOutcome::Unloaded);

            let handle = BitmapHandle(Arc::new(TestHandle));
            *bitmap.handle.borrow_mut() = Some(handle.clone());
            bitmap.last_used_frame.set(5);
            assert!(bitmap.is_loaded());

            // Still inside the cold window.
            assert_eq!(bitmap.try_evict_if_cold_with_reason(5), BitmapEvictionOutcome::Cooldown);

            // A cloned handle (a live shape mesh) blocks eviction: this is the
            // exact condition that previously latched forever.
            assert_eq!(bitmap.try_evict_if_cold_with_reason(6), BitmapEvictionOutcome::SharedHandle);

            // Once the shape mesh is evicted its clone goes away and the cold
            // bitmap becomes evictable on the next scan.
            drop(handle);
            assert!(bitmap.try_evict_if_cold(6));
            assert_eq!(bitmap.try_evict_if_cold_with_reason(6), BitmapEvictionOutcome::Unloaded);
        });
    }
}

impl CompressedBitmap {
    pub fn size(&self) -> BitmapSize {
        match self {
            CompressedBitmap::Jpeg { width, height, .. } => BitmapSize {
                width: *width,
                height: *height,
            },
            CompressedBitmap::Lossless { width, height, .. } => BitmapSize {
                width: (*width).into(),
                height: (*height).into(),
            },
        }
    }
    pub fn decode(&self) -> Result<RenderBitmap<'static>, RenderError> {
        match self {
            CompressedBitmap::Jpeg {
                data,
                alpha,
                jpeg_tables,
                width: _,
                height: _,
            } => {
                let tables = jpeg_tables
                    .as_ref()
                    .map(|tables| ruffle_render::utils::remove_invalid_jpeg_data(tables.as_ref()));
                let data = ruffle_render::utils::glue_tables_to_jpeg(data.as_ref(), tables.as_deref());
                ruffle_render::utils::decode_define_bits_jpeg(
                    &data,
                    alpha.as_ref().map(|alpha| alpha.as_ref()),
                )
            }
            CompressedBitmap::Lossless { id, format, width, height, version, data } => {
                let tag = DefineBitsLossless {
                    id: *id,
                    format: *format,
                    width: *width,
                    height: *height,
                    version: *version,
                    data: Cow::Borrowed(data.as_ref()),
                };
                ruffle_render::utils::decode_define_bits_lossless(&tag)
            }
        }
    }
}
