//! Frame events management
//!
//! This module aids in keeping track of which frame execution phase we are in.
//!
//! For AVM2 code, display objects execute a series of discrete phases, and
//! each object is notified about the current frame phase in rendering order.
//! When objects are created, they are 'caught up' to the current frame phase
//! to ensure correct order of operations.
//!
//! AVM1 code (presumably, either on an AVM1 stage or within an `AVM1Movie`)
//! runs in one phase, with timeline operations executing with all phases
//! inline in the order that clips were originally created.

use crate::avm2::{Avm2, EventObject};
use crate::context::UpdateContext;
use crate::display_object::{DisplayObject, MovieClip, TDisplayObject};
use crate::loader::LoadManager;
use crate::orphan_manager::OrphanManager;
use tracing::instrument;

/// Conservative generations for work reachable from the stage or orphan list.
/// A traversal only marks its starting generation clean if no callback dirtied
/// it, including callbacks that recursively enter another goto frame.
pub(crate) struct FrameWork {
    pub(crate) construct_dirty_gen: u64,
    construct_clean_gen: u64,
    pub(crate) scripts_dirty_gen: u64,
    scripts_clean_gen: u64,
    construct_depth: u32,
    scripts_depth: u32,
    #[cfg(test)]
    construct_runs: usize,
    #[cfg(test)]
    scripts_runs: usize,
}

impl Default for FrameWork {
    fn default() -> Self {
        Self {
            construct_dirty_gen: 1, construct_clean_gen: 0, scripts_dirty_gen: 1, scripts_clean_gen: 0,
            construct_depth: 0, scripts_depth: 0,
            #[cfg(test)]
            construct_runs: 0,
            #[cfg(test)]
            scripts_runs: 0,
        }
    }
}

impl FrameWork {
    pub(crate) fn mark_construct_dirty(&mut self) {
        self.construct_dirty_gen = self.construct_dirty_gen.wrapping_add(1);
        if self.construct_dirty_gen == self.construct_clean_gen {
            self.construct_clean_gen = self.construct_dirty_gen.wrapping_sub(1);
        }
    }

    pub(crate) fn mark_scripts_dirty(&mut self) {
        self.scripts_dirty_gen = self.scripts_dirty_gen.wrapping_add(1);
        if self.scripts_dirty_gen == self.scripts_clean_gen {
            self.scripts_clean_gen = self.scripts_dirty_gen.wrapping_sub(1);
        }
    }

    pub(crate) fn mark_all_dirty(&mut self) {
        self.mark_construct_dirty();
        self.mark_scripts_dirty();
    }
}

/// Which phase of the frame we're currently in.
///
/// AVM2 frames exist in one of four phases: `Enter`, `Construct`,
/// `FrameScripts`, or `Exit`. An additional `Idle` phase covers rendering and
/// event processing.
#[derive(Copy, Clone, PartialEq, Eq, Debug, Default)]
pub enum FramePhase {
    /// We're entering the next frame.
    ///
    /// When movie clips enter a new frame, they must do two things:
    ///
    ///  - Remove all children that should not exist on the next frame.
    ///  - Increment their current frame number.
    ///
    /// Once this phase ends, we fire `enterFrame` on the broadcast list.
    Enter,

    /// We're constructing children of existing display objects.
    ///
    /// All `PlaceObject` tags should execute at this time.
    ///
    /// Once we construct the frame, we fire `frameConstructed` on the
    /// broadcast list.
    Construct,

    /// We're running all queued frame scripts.
    ///
    /// Frame scripts are the AS3 equivalent of old-style `DoAction` tags. They
    /// are queued in the `Update` phase if the current timeline frame number
    /// differs from the prior frame's one.
    FrameScripts,

    /// We're finishing frame processing.
    ///
    /// When we exit a completed frame, we fire `exitFrame` on the broadcast
    /// list.
    Exit,

    /// We're not currently executing any frame code.
    ///
    /// At this point in time, event handlers are expected to run. No frame
    /// catch-up work should execute.
    #[default]
    Idle,
}

/// Run one frame according to AVM2 frame order.
/// NOTE: The `each_orphan_movie` calls are in really odd places,
/// but this is needed to match Flash Player's output. There may
/// still be lurking bugs, but the current code matches Flash's
/// output exactly for two complex test cases (see `avm2/orphan_movie*`)
#[instrument(level = "debug", skip_all)]
pub fn run_all_phases_avm2(context: &mut UpdateContext<'_>) {
    let stage = context.stage;

    if !stage.movie().is_action_script_3() {
        return;
    }

    context.frame_work.mark_all_dirty();
    *context.frame_phase = FramePhase::Enter;
    OrphanManager::each_orphan_obj(context, |orphan, context| {
        orphan.enter_frame(context);
    });
    stage.enter_frame(context);

    *context.frame_phase = FramePhase::Construct;
    OrphanManager::each_orphan_obj(context, |orphan, context| {
        orphan.construct_frame(context);
    });
    stage.construct_frame(context);
    broadcast_frame_constructed(context);

    *context.frame_phase = FramePhase::FrameScripts;
    OrphanManager::each_orphan_obj(context, |orphan, context| {
        orphan.run_frame_scripts(context);
    });
    stage.run_frame_scripts(context);
    run_frame_script_cleanup(context);

    *context.frame_phase = FramePhase::Exit;
    broadcast_frame_exited(context);

    // The correct time to run context3DCreated events seems to be here
    stage.check_requested_context3ds(context);

    // We cannot easily remove dead `GcWeak` instances from the orphan list
    // inside `each_orphan_movie`, since the callback may modify the orphan list.
    // Instead, we do one cleanup at the end of the frame.
    // This performs special handling of clips which became orphaned as
    // a result of a RemoveObject tag - see `cleanup_dead_orphans` for details.
    context.orphan_manager.cleanup_dead_orphans(context.gc());

    *context.frame_phase = FramePhase::Idle;
}

/// Like `run_all_phases_avm2`, but specialized for the "nested frame" triggered
/// by a goto. This is different enough to not be worth combining into a single
/// method with extra parameters.
///
/// During a goto, we run frame construction, framescripts, and frame exits for the *entire stage*.
/// This even extends to orphans - for example, calling `gotoAndStop` on an orphan will
/// cause frame construction to get run for the *current frame* of other objects on the timeline
/// (even if the goto was called from an enterFrame event handler).
pub fn run_inner_goto_frame<'gc>(
    context: &mut UpdateContext<'gc>,
    removed_frame_scripts: &[DisplayObject<'gc>],
    initial_clip: MovieClip<'gc>,
) {
    if initial_clip.swf_version() <= 9 && initial_clip.movie().is_action_script_3() {
        // We skip the next `enter_frame` call, so that we will still run the framescripts
        // queued for our target frame.
        initial_clip.base().set_skip_next_enter_frame(true);
        return;
    }

    let stage = context.stage;
    let old_phase = *context.frame_phase;

    // The nested frame runs queued scripts even if a script was replaced after
    // it already ran on this frame. Reset the per-clip guard before discarding
    // the separate cleanup queue, as in upstream frame lifecycle handling.
    let cleanup = std::mem::take(&mut context.frame_script_cleanup_queue);
    for clip in cleanup {
        clip.set_last_queued_script_frame(None);
        clip.mark_subtree_all_dirty(context);
    }

    // Note - we do *not* call `enter_frame` or dispatch an `enterFrame` event

    *context.frame_phase = FramePhase::Construct;
    let construct_gen = context.frame_work.construct_dirty_gen;
    if construct_gen != context.frame_work.construct_clean_gen {
        #[cfg(test)]
        { context.frame_work.construct_runs += 1; }
        context.frame_work.construct_depth += 1;
        OrphanManager::each_orphan_obj(context, |orphan, context| {
            orphan.construct_frame(context);
        });
        stage.construct_frame(context);
        context.frame_work.construct_depth -= 1;
        if context.frame_work.construct_depth == 0 && context.frame_work.construct_dirty_gen == construct_gen {
            context.frame_work.construct_clean_gen = construct_gen;
        }
    }
    broadcast_frame_constructed(context);

    *context.frame_phase = FramePhase::FrameScripts;
    let scripts_gen = context.frame_work.scripts_dirty_gen;
    if scripts_gen != context.frame_work.scripts_clean_gen {
        #[cfg(test)]
        { context.frame_work.scripts_runs += 1; }
        context.frame_work.scripts_depth += 1;
        stage.run_frame_scripts(context);
        OrphanManager::each_orphan_obj(context, |orphan, context| {
            orphan.run_frame_scripts(context);
        });
        context.frame_work.scripts_depth -= 1;
        if context.frame_work.scripts_depth == 0 && context.frame_work.scripts_dirty_gen == scripts_gen {
            context.frame_work.scripts_clean_gen = scripts_gen;
        }
    }

    for child in removed_frame_scripts {
        child.run_frame_scripts(context);
    }

    *context.frame_phase = FramePhase::Exit;
    broadcast_frame_exited(context);

    // We cannot easily remove dead `GcWeak` instances from the orphan list
    // inside `each_orphan_movie`, since the callback may modify the orphan list.
    // Instead, we do one cleanup at the end of the frame.
    // This performs special handling of clips which became orphaned as
    // a result of a RemoveObject tag - see `cleanup_dead_orphans` for details.
    context.orphan_manager.cleanup_dead_orphans(context.gc());

    *context.frame_phase = old_phase;
}

/// Broadcast a `enterFrame` event to all `DisplayObject`s.
pub fn broadcast_frame_entered<'gc>(context: &mut UpdateContext<'gc>) {
    let dobject_constr = context.avm2.classes().display_object;
    if Avm2::has_broadcast_listener(context, "enterFrame", dobject_constr) {
        let enter_frame_evt = EventObject::bare_default_event(context, "enterFrame");
        Avm2::broadcast_event(context, enter_frame_evt, dobject_constr);
    }
}

/// Broadcast a `frameConstructed` event to all `DisplayObject`s.
pub fn broadcast_frame_constructed<'gc>(context: &mut UpdateContext<'gc>) {
    let dobject_constr = context.avm2.classes().display_object;
    if Avm2::has_broadcast_listener(context, "frameConstructed", dobject_constr) {
        let frame_constructed_evt = EventObject::bare_default_event(context, "frameConstructed");
        Avm2::broadcast_event(context, frame_constructed_evt, dobject_constr);
    }
}

/// Broadcast a `exitFrame` event to all `DisplayObject`s.
pub fn broadcast_frame_exited<'gc>(context: &mut UpdateContext<'gc>) {
    let dobject_constr = context.avm2.classes().display_object;
    if Avm2::has_broadcast_listener(context, "exitFrame", dobject_constr) {
        let exit_frame_evt = EventObject::bare_default_event(context, "exitFrame");
        Avm2::broadcast_event(context, exit_frame_evt, dobject_constr);
    }

    LoadManager::run_exit_frame(context);
}

/// Empty the `context.frame_script_cleanup_queue` by running frame scripts for
/// each clip in the queue.
fn run_frame_script_cleanup<'gc>(context: &mut UpdateContext<'gc>) {
    while let Some(clip) = context.frame_script_cleanup_queue.pop_front() {
        clip.mark_subtree_scripts_dirty(context);
        clip.set_has_pending_script(true);
        clip.set_last_queued_script_frame(None);
        clip.run_local_frame_scripts(context);
    }
}

/// Run all previously-executed frame phases on a newly-constructed display
/// object.
///
/// This is a no-op on AVM1, which has it's own catch-up logic.
pub fn catchup_display_object_to_frame<'gc>(
    context: &mut UpdateContext<'gc>,
    dobj: DisplayObject<'gc>,
) {
    if !dobj.movie().is_action_script_3() {
        return;
    }

    match *context.frame_phase {
        FramePhase::Enter => {
            dobj.enter_frame(context);
        }
        FramePhase::Construct | FramePhase::FrameScripts | FramePhase::Exit | FramePhase::Idle => {
            dobj.enter_frame(context);
            dobj.construct_frame(context);
        }
    }
}
#[cfg(test)]
mod goto_work_tests {
    use super::*;
    use crate::display_object::{GotoInfo, StopOrPlay, TDisplayObjectContainer};
    use crate::vminterface::Instantiator;
    use crate::limits::ExecutionLimit;
    use crate::player::PlayerBuilder;
    use crate::tag_utils::{SwfMovie, SwfMovieData};
    use swf::{FileAttributes, Header, Matrix, PlaceObject, PlaceObjectAction, Sprite, Tag, Twips};

    fn movie(version: u8, frames: u16, tags: &[Tag<'_>]) -> SwfMovieData {
        let header = Header { num_frames: frames, ..Header::default_with_swf_version(version) };
        let mut bytes = Vec::new();
        swf::write_swf(&header, tags, &mut bytes).unwrap();
        SwfMovieData::from_data(&bytes, "file:///fixture.swf".into(), None, None).unwrap()
    }

    fn player() -> std::sync::Arc<std::sync::Mutex<crate::player::Player>> {
        let tags = [Tag::FileAttributes(FileAttributes::IS_ACTION_SCRIPT_3), Tag::ShowFrame];
        let player = PlayerBuilder::new().with_movie(movie(43, 1, &tags)).build();
        player.lock().unwrap().run_frame();
        player
    }

    #[test]
    fn repeated_no_op_goto_skips_clean_stage_work() {
        let player = player();
        player.lock().unwrap().mutate_with_update_context(|context| {
            let root = context.stage.root_clip().unwrap().as_movie_clip().unwrap();
            let goto = GotoInfo { frame: root.current_frame(), stop_or_play: StopOrPlay::Stop };
            let before = (context.frame_work.construct_runs, context.frame_work.scripts_runs);
            root.goto_frame(context, goto);
            let first = (context.frame_work.construct_runs, context.frame_work.scripts_runs);
            assert_eq!(first, (before.0 + 1, before.1 + 1));
            for _ in 1..250 { root.goto_frame(context, goto); }
            assert_eq!((context.frame_work.construct_runs, context.frame_work.scripts_runs), first);
        });
    }

    #[test]
    fn scene_mutation_invalidates_clean_goto_work() {
        let player = player();
        player.lock().unwrap().mutate_with_update_context(|context| {
            let root = context.stage.root_clip().unwrap().as_movie_clip().unwrap();
            let goto = GotoInfo { frame: root.current_frame(), stop_or_play: StopOrPlay::Stop };
            root.goto_frame(context, goto);
            let first = (context.frame_work.construct_runs, context.frame_work.scripts_runs);
            root.goto_frame(context, goto);
            assert_eq!((context.frame_work.construct_runs, context.frame_work.scripts_runs), first);
            context.frame_script_cleanup_queue.push_back(root);
            root.goto_frame(context, goto);
            let after_cleanup = (context.frame_work.construct_runs, context.frame_work.scripts_runs);
            assert!(after_cleanup.0 > first.0 && after_cleanup.1 > first.1);
            let child = MovieClip::new(root.movie(), context.gc());
            child.post_instantiation(context, None, Instantiator::Movie, false);
            child.set_parent(context, Some(root.into()));
            child.register_frame_script(child.current_frame(), None, context);
            root.goto_frame(context, goto);
            assert!(context.frame_work.construct_runs > after_cleanup.0);
            assert!(context.frame_work.scripts_runs > after_cleanup.1);
        });
    }

    #[test]
    fn swf9_cross_frame_constructs_offset_child_before_frame_handle() {
        let placement = PlaceObject {
            version: 2, action: PlaceObjectAction::Place(1), depth: 1,
            matrix: Some(Matrix { tx: Twips::from_pixels(275.1), ty: Twips::from_pixels(200.1), ..Matrix::IDENTITY }),
            color_transform: None, ratio: None, name: None, clip_depth: None, class_name: None,
            filters: None, background_color: None, blend_mode: None, clip_actions: None,
            has_image: false, is_bitmap_cached: None, is_visible: None, amf_data: None,
        };
        let tags = [
            Tag::FileAttributes(FileAttributes::IS_ACTION_SCRIPT_3),
            Tag::DefineSprite(Sprite { id: 1, num_frames: 1, tags: vec![Tag::ShowFrame] }),
            Tag::ShowFrame, Tag::PlaceObject(Box::new(placement)), Tag::ShowFrame,
        ];
        let suit_data = movie(9, 2, &tags);
        let player = player();
        player.lock().unwrap().mutate_with_update_context(|context| {
            let root = context.stage.root_clip().unwrap().as_movie_clip().unwrap();
            let suit_movie = SwfMovie::new(context.gc(), suit_data);
            let suit = MovieClip::new_import_assets(context, suit_movie, root);
            assert!(suit.preload(context, &mut ExecutionLimit::none()));
            suit.post_instantiation(context, None, Instantiator::Movie, false);
            suit.enter_frame(context);
            suit.construct_frame(context);
            suit.goto_frame(context, GotoInfo { frame: 2, stop_or_play: StopOrPlay::Stop });
            let child = suit.child_by_index(0).expect("target frame must place the child");
            assert!(child.object2().is_some(), "getChildAt must see a constructed AVM2 object");
            for _ in 0..250 {
                suit.goto_frame(context, GotoInfo { frame: 2, stop_or_play: StopOrPlay::Stop });
            }
            assert_eq!((child.x(), child.y()), (Twips::from_pixels(275.1), Twips::from_pixels(200.1)));
            // Equivalent to the frameHandle callback once getChildAt(0) succeeds.
            child.set_x(Twips::ZERO);
            child.set_y(Twips::ZERO);
            let mut placeholder = root;
            placeholder.insert_at_index(context, suit.into(), 0);
            let stage = context.stage;
            stage.enter_frame(context);
            let child = suit.child_by_index(0).unwrap();
            assert!(child.object2().is_some());
            assert_eq!((child.x(), child.y()), (Twips::ZERO, Twips::ZERO));
        });
    }
}
