//! Stage display (ProPresenter / FreeShow "Stage"): a confidence screen for the people on
//! stage. Shows the clock, the slide counter, the live slide text large, the next slide
//! text below it, and where the service is (Now / Next plan item).
//!
//! `StageSnapshot` is computed once per frame from app state (`CanticleApp::stage_snapshot`)
//! and painted by `paint`, so the window holds no state of its own.

use super::{slide_preview_text, CanticleApp};

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub(super) struct StageSnapshot {
    pub show: Option<String>,
    pub current: String,
    pub current_key: Option<String>,
    pub next_key: Option<String>,
    pub countdowns: Vec<super::countdowns::Countdown>,
    /// Next slide in the live show, or the first slide of the next plan item.
    pub next: Option<String>,
    /// "3 / 6".
    pub counter: Option<String>,
    pub plan_now: Option<String>,
    pub plan_next: Option<String>,
    /// First running timer from the right panel: ("Sermon", "00:12:30").
    pub timer: Option<(String, String)>,
    /// Set while `timer` is counting, so the output process can keep it going.
    pub timer_since_ms: Option<u64>,
    /// Current slide's notes.
    pub notes: String,
    /// Current slide's group ("Verse 1").
    pub group: Option<String>,
    /// Stage message while shown, and whether it is flashing right now.
    pub message: Option<String>,
    pub message_flash: bool,
    pub message_clock: Option<super::team_messages::MessageClock>,
    /// Stage chords view: the live section and the next one, chords transposed, and the
    /// key line ("Key: A (Capo 2, play G)").
    pub chords_current: Option<canticle_model::chord_sheet::SheetSection>,
    pub chords_next: Option<canticle_model::chord_sheet::SheetSection>,
    pub chords_key: Option<String>,
}

/// Local wall-clock time as "h:mm" (12-hour, like ProPresenter's stage clock).
pub(super) fn clock_text() -> String {
    let (hour, minute) = local_hour_minute();
    let h12 = match hour % 12 {
        0 => 12,
        h => h,
    };
    format!("{h12}:{minute:02}")
}

#[cfg(unix)]
fn local_hour_minute() -> (u32, u32) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0) as libc::time_t;
    // SAFETY: `localtime_r` writes only into the `tm` we own; both pointers are valid.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let ok = unsafe { !libc::localtime_r(&now, &mut tm).is_null() };
    if ok {
        (tm.tm_hour as u32, tm.tm_min as u32)
    } else {
        utc_hour_minute()
    }
}

#[cfg(not(unix))]
fn local_hour_minute() -> (u32, u32) {
    utc_hour_minute()
}

fn utc_hour_minute() -> (u32, u32) {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    (((secs / 3600) % 24) as u32, ((secs / 60) % 60) as u32)
}

/// The stage windows to show this frame, whichever process draws them.
pub(super) struct StageFrame {
    pub windows: Vec<StageWindowFrame>,
    pub snapshot: StageSnapshot,
}

pub(super) struct StageWindowFrame {
    pub id: eframe::egui::ViewportId,
    pub title: String,
    pub placement: super::screens::Placement,
    pub layout: super::stage_layouts::StageLayout,
}

impl CanticleApp {
    /// The stage windows that should be open, or `None` when Stage is off. Virtual
    /// stage screens have no window.
    pub(super) fn stage_frame(&mut self) -> Option<StageFrame> {
        if self.stage.screens.is_empty()
            || !self.allow_output(super::practice::OutputPath::StageWindow)
        {
            return None;
        }
        let displays = self.display_cache();
        self.stage.sync_screens(&displays);
        let snapshot = self.stage_snapshot();
        let mut windows = Vec::new();
        for (n, screen) in self.stage.screens.iter().enumerate() {
            let Some(layout) = self.stage.layout(&screen.layout) else {
                continue;
            };
            if screen.is_virtual() {
                self.output_placements.remove(&screen.id);
                continue; // no OS window — use Stage tab / layout editor to preview
            }
            windows.push(StageWindowFrame {
                id: screen.id,
                title: format!("Canticle Stage {} - {}", n + 1, layout.name),
                placement: super::screens::Placement::for_stage(
                    screen.display,
                    screen.fill_display,
                    screen.always_on_top,
                    screen.virtual_screen,
                    &displays,
                ),
                layout: layout.clone(),
            });
        }
        Some(StageFrame { windows, snapshot })
    }

    /// What the stage screen shows right now: the slide on the preview (first) output,
    /// falling back to the selected show's current slide when nothing is live.
    pub(super) fn stage_snapshot(&mut self) -> StageSnapshot {
        let (plan_now, plan_next, _) = self.plan_stage_text();
        let live = self
            .preview_output_index()
            .and_then(|i| self.outputs.get(i))
            .and_then(|o| Some((o.source.clone()?, o.slide_index?, o.show_layout.clone())));
        let live = live
            .and_then(|(id, pos, layout)| Some((self.listing_index_for_show_id(&id)?, pos, layout)))
            .or_else(|| {
                let cursor = self.current_cursor.as_ref()?;
                Some((self.selected?, cursor.index, Some(cursor.layout_id.clone())))
            });
        let (message, message_flash) = self.stage_message_state();
        let countdowns = self.rp.visible_countdowns(super::countdowns::Screen::Stage);
        let mut snap = StageSnapshot {
            plan_now,
            plan_next: plan_next.clone(),
            timer: self.rp.stage_timer(),
            timer_since_ms: self.rp.stage_timer_since_ms(),
            countdowns,
            message,
            message_flash,
            message_clock: self.stage_message_clock(),
            ..Default::default()
        };
        let Some((show_index, position, layout)) = live else {
            return snap;
        };
        let Some(show) = self.plan_show(show_index) else {
            return snap;
        };
        let Some(cursor) = canticle_model::LayoutCursor::for_layout(&show, layout.as_deref())
        else {
            return snap;
        };
        let key = |s: &canticle_model::Show| {
            s.meta
                .key
                .as_deref()
                .map(str::trim)
                .filter(|key| !key.is_empty())
                .map(str::to_owned)
        };
        snap.show = Some(show.name.clone())
            .filter(|n| !n.is_empty())
            .or_else(|| self.listings.get(show_index).map(|l| l.name.clone()));
        let positions: Vec<usize> = (0..cursor.len(&show))
            .filter(|&i| cursor.resolve_at(&show, i).is_some())
            .collect();
        if let Some(r) = cursor.resolve_at(&show, position) {
            snap.current = slide_preview_text(r.slide);
            snap.current_key = key(&show);
            snap.notes = r.slide.notes.trim().to_string();
            snap.group = super::slide_group_label(r.slide).map(str::to_owned);
        }
        if let Some(at) = positions.iter().position(|&p| p == position) {
            snap.counter = Some(format!("{} / {}", at + 1, positions.len()));
        }
        let mut next_song = None; // CHORDS
                                  // A resolved target with empty text (blank or chord-only) is still the slide
                                  // → will present. The next-item fallback runs only when there is no target.
        let mut next_resolved = false;
        // Same destination Next uses, so the stage "next" cannot disagree with live.
        if self.selected == Some(show_index) {
            if let Some(target) = self.upcoming_present_target() {
                if let Some(next_show) = self.plan_show(target.show_index) {
                    snap.next_key = key(&next_show);
                    next_song = Some((next_show.clone(), target.layout_id.clone())); // CHORDS
                    if let Some(next_cursor) = canticle_model::LayoutCursor::for_layout(
                        &next_show,
                        Some(&target.layout_id),
                    ) {
                        if let Some(resolved) = next_cursor.resolve_at(&next_show, target.position)
                        {
                            snap.next = Some(slide_preview_text(resolved.slide));
                            next_resolved = true;
                        }
                    }
                }
            }
        } else if let Some(at) = positions.iter().position(|&p| p == position) {
            if let Some(next) = positions
                .get(at + 1)
                .and_then(|&p| cursor.resolve_at(&show, p))
            {
                snap.next = Some(slide_preview_text(next.slide));
                snap.next_key = key(&show);
                next_resolved = true;
            }
        }
        // → has no target when Continuous is off, another tab is open, or the editor
        // is up. The stage still names the next playable plan item.
        if !next_resolved {
            let plan = self
                .plan_live_entry
                .as_ref()
                .map(|(plan_id, _)| plan_id.clone())
                .or_else(|| self.selected_plan.clone())
                .filter(|_| {
                    self.plan_live_show.as_deref() == Some(self.listings[show_index].id.as_str())
                })
                .and_then(|plan_id| {
                    self.validated_live_plan_entry(&plan_id)
                        .map(|entry| (plan_id, entry))
                });
            if let Some((plan_id, entry)) = plan {
                let end = self
                    .projects
                    .as_ref()
                    .and_then(|p| p.projects.get(&plan_id))
                    .map_or(0, |p| p.shows.len());
                if let Some((_, _, next_show, next_cursor)) =
                    self.playable_plan_slide(&plan_id, entry + 1..end, true)
                {
                    snap.next_key = key(&next_show);
                    next_song = Some((next_show.clone(), next_cursor.layout_id.clone())); // CHORDS
                    snap.next = next_cursor
                        .current(&next_show)
                        .map(|r| slide_preview_text(r.slide))
                        .filter(|text| !text.is_empty());
                }
            }
        }
        if !next_resolved && snap.next.is_none() {
            snap.next = plan_next.map(|item| format!("▶ {item}"));
        }
        (snap.chords_current, snap.chords_next, snap.chords_key) = Self::stage_chord_sections(
            &show,
            Some(&cursor.layout_id),
            position,
            next_song.as_ref().map(|(s, l)| (s, Some(l.as_str()))),
        ); // CHORDS
        snap
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn clock_is_twelve_hour() {
        let text = super::clock_text();
        let (h, m) = text.split_once(':').unwrap();
        let h: u32 = h.parse().unwrap();
        assert!((1..=12).contains(&h) && m.len() == 2, "{text}");
    }
}
