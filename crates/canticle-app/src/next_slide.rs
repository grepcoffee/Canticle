//! Where Next (→) will land, shared by advancing, the operator preview, the slide
//! grid and the service order. One function decides the target so those surfaces
//! cannot disagree with what actually goes live.

use super::{output_view, slide_preview_text, CanticleApp};
use canticle_compositor::transition_paint::SlideSnapshot;
use canticle_model::LayoutCursor;

/// The slide `move_slide` would present for a non-zero delta.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AdvanceTarget {
    /// Continue into another plan item.
    Plan {
        entry: usize,
        show_index: usize,
        position: usize,
    },
    /// Another layout position in the selected show. May be out of range; `goto_slide`
    /// then leaves the live slide unchanged.
    Slide { position: usize },
}

/// A resolved next slide the operator can preview and mark.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct NextPresent {
    pub show_index: usize,
    pub plan_entry: Option<usize>,
    pub position: usize,
    /// Arrangement that Next will present. For a plan target this is the target
    /// entry's layout, even when the same song is already open on another one.
    pub layout_id: String,
}

/// What the operator next-slide preview should show.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum NextPreview {
    /// Song follow or timing record owns Next, so a predicted slide would be wrong.
    Hidden(&'static str),
    Slide {
        snapshot: SlideSnapshot,
        caption: String,
    },
    End,
    None,
}

/// Thumbnail resource slot reserved for the operator next preview. Grid cards use
/// small sequential slots, so this never aliases them or a live output decoder.
pub(super) const NEXT_PREVIEW_SLOT: usize = usize::MAX - 7;

impl CanticleApp {
    /// Same destination `move_slide` uses, without recording timings (the caller
    /// handles that) and without mutating presentation state.
    pub(super) fn advance_target(&mut self, delta: i64) -> Option<AdvanceTarget> {
        if delta == 0 {
            return None;
        }
        if let Some(boundary) = self.plan_boundary_target(delta) {
            return boundary.map(|(entry, show_index, position)| AdvanceTarget::Plan {
                entry,
                show_index,
                position,
            });
        }
        let cursor = self.current_cursor.as_ref()?;
        let position = if delta > 0 {
            cursor.index.saturating_add(1)
        } else {
            cursor.index.saturating_sub(1)
        };
        Some(AdvanceTarget::Slide { position })
    }

    /// The slide Next will present, ignoring whether the operator marker is hidden.
    /// Stage uses this so musicians still see the upcoming slide while Smart follows.
    pub(super) fn upcoming_present_target(&mut self) -> Option<NextPresent> {
        let target = self.advance_target(1)?;
        self.resolve_advance_target(target)
    }

    /// The slide Next will present, or `None` when Next would not change the output
    /// or when the NEXT marker is hidden.
    pub(super) fn next_present_target(&mut self) -> Option<NextPresent> {
        // A live split verse takes Next, so no show slide or plan item is coming.
        if self.next_marker_hidden() || self.verse_step(1).is_some() {
            return None;
        }
        self.upcoming_present_target()
    }

    /// Plan entry that should carry the service-order NEXT mark: the item Next will
    /// enter, when that is a different item from the one now live.
    pub(super) fn next_plan_entry(&mut self) -> Option<usize> {
        let target = self.next_present_target()?;
        let entry = target.plan_entry?;
        let live = self
            .selected_plan
            .as_deref()
            .and_then(|plan_id| self.validated_live_plan_entry(plan_id));
        (live != Some(entry)).then_some(entry)
    }

    /// Live plan row: the stored entry only when it still points at `plan_live_show`,
    /// otherwise the first matching show. Reorder, insert, delete, or presenting
    /// something else can leave `plan_live_entry` stale.
    pub(super) fn validated_live_plan_entry(&self, plan_id: &str) -> Option<usize> {
        let live_show = self.plan_live_show.as_deref()?;
        let plan = self.projects.as_ref()?.projects.get(plan_id)?;
        if let Some(item_id) = self.plan_live_item_id.as_deref() {
            if self
                .plan_live_entry
                .as_ref()
                .is_some_and(|(id, _)| id == plan_id)
            {
                match plan
                    .shows
                    .iter()
                    .position(|item| item.plan_entry_id() == Some(item_id))
                {
                    Some(entry) if plan.shows[entry].show_ref.id == live_show => {
                        return Some(entry);
                    }
                    Some(_) => {}
                    None => return None,
                }
            }
        }
        if let Some((id, entry)) = &self.plan_live_entry {
            if id == plan_id
                && plan
                    .shows
                    .get(*entry)
                    .is_some_and(|item| item.show_ref.id == live_show)
            {
                return Some(*entry);
            }
        }
        plan.shows.iter().position(|item| {
            !item.is_header() && !item.is_placeholder() && item.show_ref.id == live_show
        })
    }

    /// Current index of the live plan row, preferring the stable entry id.
    /// The requested plan must be the live plan: template copies can share row ids.
    pub(super) fn resolved_plan_live_index(&self, plan_id: &str) -> Option<usize> {
        if self
            .plan_live_entry
            .as_ref()
            .is_none_or(|(id, _)| id != plan_id)
        {
            return None;
        }
        let plan = self.projects.as_ref()?.projects.get(plan_id)?;
        if let Some(item_id) = self.plan_live_item_id.as_deref() {
            return plan
                .shows
                .iter()
                .position(|item| item.plan_entry_id() == Some(item_id));
        }
        self.plan_live_entry
            .as_ref()
            .filter(|(id, _)| id == plan_id)
            .map(|(_, entry)| *entry)
            .filter(|entry| *entry < plan.shows.len())
    }

    /// After a plan edit, point `plan_live_entry` at the same row id.
    pub(super) fn sync_plan_live_index(&mut self) {
        let Some((plan_id, _)) = self.plan_live_entry.clone() else {
            return;
        };
        match self.resolved_plan_live_index(&plan_id) {
            Some(entry) => self.plan_live_entry = Some((plan_id, entry)),
            None if self.plan_live_item_id.is_some() => {
                self.plan_live_entry = None;
            }
            None => {}
        }
    }

    /// True when a live output is showing a different show from the one → would move.
    fn browsing_away_from_live_output(&self) -> bool {
        let Some(live_id) = self
            .preview_output_index()
            .and_then(|i| self.outputs.get(i))
            .and_then(|output| output.live_show_id())
        else {
            return false;
        };
        self.selected
            .and_then(|i| self.listings.get(i))
            .is_none_or(|listing| listing.id != live_id)
    }

    /// Grid card index of the next slide inside `layout_positions` of `show_id`.
    pub(super) fn grid_next_index(
        &mut self,
        show_id: &str,
        layout_positions: &[usize],
        plan_entry: Option<usize>,
    ) -> Option<usize> {
        let target = self.next_present_target()?;
        if self.listings.get(target.show_index)?.id != show_id {
            return None;
        }
        if let Some(entry) = plan_entry {
            if target.plan_entry != Some(entry) {
                return None;
            }
        }
        layout_positions.iter().position(|&p| p == target.position)
    }

    /// Snapshot and caption for the operator next-slide preview. Videos stay on the
    /// thumbnail path (`paint_thumbnail`), which uses a cached poster and never starts
    /// a second decoder.
    pub(super) fn next_preview(&mut self) -> NextPreview {
        // First, as in `next_slide_or_part`: a live split verse takes Next.
        if let Some(verse) = self.verse_next() {
            return verse.map_or(NextPreview::End, |snapshot| NextPreview::Slide {
                caption: snapshot.text.clone(),
                snapshot,
            });
        }
        if self.song_follow_following() {
            return NextPreview::Hidden("Next follows Smart");
        }
        if self.recording_timings() {
            return NextPreview::Hidden("Recording timings");
        }
        if self.browsing_away_from_live_output() {
            return NextPreview::Hidden("→ won't change the screen");
        }
        let Some(target) = self.advance_target(1) else {
            return NextPreview::None;
        };
        let Some(present) = self.resolve_advance_target(target) else {
            return NextPreview::End;
        };
        let Some(show) = self.plan_show(present.show_index) else {
            return NextPreview::None;
        };
        let Some(cursor) = LayoutCursor::for_layout(&show, Some(&present.layout_id)) else {
            return NextPreview::None;
        };
        let Some(resolved) = cursor.resolve_at(&show, present.position) else {
            return NextPreview::End;
        };
        let snapshot = self.slide_thumbnail_snapshot(&show, &resolved);
        let caption = {
            let text = slide_preview_text(resolved.slide);
            if text.trim().is_empty() {
                self.listings
                    .get(present.show_index)
                    .map(|l| l.name.clone())
                    .unwrap_or_else(|| "Next slide".into())
            } else {
                text
            }
        };
        NextPreview::Slide { snapshot, caption }
    }

    fn resolve_advance_target(&mut self, target: AdvanceTarget) -> Option<NextPresent> {
        match target {
            AdvanceTarget::Plan {
                entry,
                show_index,
                position,
            } => {
                let show = self.plan_show(show_index)?;
                let layout_id = self.plan_target_layout(entry, &show)?;
                let cursor = LayoutCursor::for_layout(&show, Some(&layout_id))?;
                cursor.resolve_at(&show, position)?;
                Some(NextPresent {
                    show_index,
                    plan_entry: Some(entry),
                    position,
                    layout_id,
                })
            }
            AdvanceTarget::Slide { position } => {
                let show_index = self.selected?;
                let show = self.plan_show(show_index)?;
                let cursor = self.current_cursor.as_ref()?;
                cursor.resolve_at(&show, position)?;
                if cursor.index == position {
                    return None;
                }
                let plan_entry = self.selected_plan.as_deref().and_then(|plan_id| {
                    self.validated_live_plan_entry(plan_id)
                        .filter(|&entry| self.plan_entry_show(plan_id, entry) == Some(show_index))
                });
                Some(NextPresent {
                    show_index,
                    plan_entry,
                    position,
                    layout_id: cursor.layout_id.clone(),
                })
            }
        }
    }

    /// Layout for a plan-boundary target: always the destination entry's arrangement.
    fn plan_target_layout(&self, entry: usize, show: &canticle_model::Show) -> Option<String> {
        let plan_id = self.selected_plan.as_deref()?;
        Some(
            self.plan_entry(plan_id, entry)?
                .layout_in(show)
                .map(str::to_string)
                .unwrap_or_else(|| show.settings.active_layout.clone()),
        )
    }
}

/// Paint a still of `snapshot` into `rect`. Uses the thumbnail compositor path so a
/// video background never opens another decoder.
pub(super) fn paint_next_thumbnail(
    ui: &mut eframe::egui::Ui,
    rect: eframe::egui::Rect,
    snapshot: &SlideSnapshot,
    format: Option<eframe::wgpu::TextureFormat>,
) {
    output_view::paint_thumbnail(ui, rect, snapshot, format, NEXT_PREVIEW_SLOT);
}
