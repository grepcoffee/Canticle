//! Follow the lyrics currently presented to the audience.

use super::{slide_group_label, theme, CanticleApp};
use canticle_ai::sermon_follow::{SermonCue, SermonFollower};
use canticle_ai::song_follow::{FollowMove, FollowSlide, SongFollower};
use canticle_model::{ItemType, LayoutCursor, Show};
use eframe::egui;
use std::path::Path;
use std::time::{Instant, SystemTime};

const PREFS_FILE: &str = "proworship-song-follow.json";

/// What the live Smart panel shows about following.
#[derive(Debug, Clone, PartialEq)]
pub struct FollowStatus {
    pub song: String,
    /// Group of the live slide, e.g. "Chorus".
    pub section: String,
    /// Last line heard, if any.
    pub line: Option<String>,
    /// 0..=100
    pub confidence: u8,
    /// The operator took over; following is waiting.
    pub paused: bool,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub(super) struct Preferences {
    enabled: bool,
}

#[derive(PartialEq)]
struct LiveSource {
    output: egui::ViewportId,
    show_id: String,
    layout: Option<String>,
    name: String,
    modified: Option<SystemTime>,
    /// Live plan entry while Continuous is on: Smart may follow into the next item.
    plan: Option<(String, usize)>,
}

/// Follower index of the next plan item's first slide (past any real slide index).
const NEXT_ITEM: usize = 1 << 30;

/// The next plan item, entered when Smart hears its first lyric slide.
struct NextItem {
    /// Last lyric slide of the live song: only from here can Smart move on.
    after: usize,
    entry: usize,
    show_index: usize,
    position: usize,
}

/// Songs follow the band line by line; sermons follow the preacher forward only.
enum Follower {
    Song(SongFollower),
    Sermon(SermonFollower),
}

impl Follower {
    fn set_current(&mut self, index: usize) {
        match self {
            Self::Song(f) => f.set_current(index),
            Self::Sermon(f) => f.set_current(index),
        }
    }

    fn hear_interim(&mut self, words: &str, now_ms: u64) -> Option<FollowMove> {
        match self {
            Self::Song(f) => f.hear_interim(words, now_ms),
            Self::Sermon(f) => f.hear_interim(words, now_ms),
        }
    }

    #[cfg(test)]
    fn hear(&mut self, words: &str, now_ms: u64) -> Option<FollowMove> {
        match self {
            Self::Song(f) => f.hear(words, now_ms),
            Self::Sermon(f) => f.hear_interim(words, now_ms),
        }
    }

    fn commit(&mut self) {
        match self {
            Self::Song(f) => f.commit(),
            Self::Sermon(f) => f.commit(),
        }
    }

    fn current_line_match(&self) -> Option<(&str, f32)> {
        match self {
            Self::Song(f) => f.current_line_match(),
            Self::Sermon(f) => f.current_line_match(),
        }
    }
}

/// Sermon shows (made by "New Sermon from Notes…") follow the preacher, not lyrics.
fn is_sermon(show: &Show) -> bool {
    show.category.as_deref() == Some(super::sermon_builder::CATEGORY)
}

struct LiveSong {
    show: Show,
    cursor: LayoutCursor,
    follower: Follower,
    next: Option<NextItem>,
}

pub struct SongFollowState {
    pub enabled: bool,
    pub paused: bool,
    saved_enabled: Option<bool>,
    source: Option<LiveSource>,
    live: Option<LiveSong>,
    clock: Instant,
}

impl Default for SongFollowState {
    fn default() -> Self {
        Self {
            enabled: true,
            paused: false,
            saved_enabled: None,
            source: None,
            live: None,
            clock: Instant::now(),
        }
    }
}

impl SongFollowState {
    /// `None` when no live show is being followed.
    pub fn status(&self) -> Option<FollowStatus> {
        let live = self.live.as_ref().filter(|_| self.enabled)?;
        let section = live
            .cursor
            .current(&live.show)
            .and_then(|resolved| slide_group_label(resolved.slide))
            .unwrap_or_default()
            .to_owned();
        let (line, confidence) = live
            .follower
            .current_line_match()
            .map_or((None, 0), |(line, confidence)| {
                (Some(line.to_owned()), (confidence * 100.0).round() as u8)
            });
        Some(FollowStatus {
            song: live.show.name.clone(),
            section,
            line,
            confidence,
            paused: self.paused,
        })
    }

    pub(super) fn reload_preferences(&mut self, config_dir: &Path) {
        self.saved_enabled = None;
        self.load_preferences(config_dir);
    }

    fn load_preferences(&mut self, config_dir: &Path) {
        if self.saved_enabled.is_some() {
            return;
        }
        let (prefs, warning) =
            canticle_store::load_with_backup::<Preferences>(&config_dir.join(PREFS_FILE));
        if let Some(warning) = warning {
            eprintln!("{warning}");
        }
        if let Some(prefs) = prefs {
            self.enabled = prefs.enabled;
        }
        self.saved_enabled = Some(self.enabled);
    }

    fn save_if_changed(&mut self, config_dir: &Path) {
        if self.saved_enabled == Some(self.enabled) {
            return;
        }
        let prefs = Preferences {
            enabled: self.enabled,
        };
        if canticle_store::save_prefs(&config_dir.join(PREFS_FILE), &prefs).is_ok() {
            self.saved_enabled = Some(self.enabled);
        }
    }

    fn clear_live_song(&mut self) {
        self.source = None;
        self.live = None;
    }
}

/// The lyric lines of each slide in play order.
fn follow_slides(show: &Show, cursor: &LayoutCursor) -> Vec<FollowSlide> {
    (0..cursor.len(show))
        .filter_map(|index| {
            let resolved = cursor.resolve_at(show, index)?;
            let lines: Vec<_> = resolved
                .slide
                .items
                .iter()
                .filter(|item| matches!(item.item_type, None | Some(ItemType::Text)))
                .filter_map(|item| item.lines.as_ref())
                .flatten()
                .map(|line| {
                    line.text
                        .iter()
                        .map(|run| run.value.as_str())
                        .collect::<String>()
                })
                .flat_map(|line| {
                    line.lines()
                        .map(str::trim)
                        .filter(|line| !line.is_empty())
                        .map(str::to_owned)
                        .collect::<Vec<_>>()
                })
                .collect();
            if lines.is_empty() {
                return None;
            }
            Some(FollowSlide {
                index,
                group: slide_group_label(resolved.slide)
                    .unwrap_or_default()
                    .to_owned(),
                lines,
            })
        })
        .collect()
}

/// The sermon's slides with their speaker notes, for the sermon follower.
fn sermon_cues(show: &Show, cursor: &LayoutCursor, slides: Vec<FollowSlide>) -> Vec<SermonCue> {
    slides
        .into_iter()
        .map(|slide| SermonCue {
            notes: cursor
                .resolve_at(show, slide.index)
                .map(|r| r.slide.notes.clone())
                .unwrap_or_default(),
            index: slide.index,
            lines: slide.lines,
        })
        .collect()
}

/// A song Smart may follow: not scripture, and not set to timed advance.
fn followable(show: &Show, layout: &str) -> bool {
    show.category.as_deref() != Some("scripture")
        && super::auto_advance::advance_mode(show, layout)
            == super::auto_advance::AdvanceMode::Smart
}

impl LiveSong {
    fn load(shows_dir: &Path, name: &str, source: &LiveSource, index: usize) -> Option<Self> {
        let (id, show) = canticle_store::load_show(shows_dir, name).ok()?;
        if id != source.show_id {
            return None;
        }
        // Imported and uncategorized songs can use the same categories as
        // other presentations. Use the live arrangement's actual lyric text.
        let mut cursor = LayoutCursor::for_layout(&show, source.layout.as_deref())?;
        if !followable(&show, &cursor.layout_id) {
            return None;
        }
        cursor.index = index;
        let slides = follow_slides(&show, &cursor);
        if slides.is_empty() {
            return None;
        }
        let follower = if is_sermon(&show) {
            Follower::Sermon(SermonFollower::new(
                sermon_cues(&show, &cursor, slides),
                index,
            ))
        } else {
            Follower::Song(SongFollower::new(slides, index))
        };
        Some(Self {
            show,
            cursor,
            follower,
            next: None,
        })
    }

    /// Also listen for the next plan item's first lyric slide.
    fn with_next(
        mut self,
        entry: usize,
        show_index: usize,
        show: &Show,
        cursor: &LayoutCursor,
    ) -> Self {
        // A sermon ends when the preacher says so: never cross into the next item by ear.
        if is_sermon(&self.show) || !followable(show, &cursor.layout_id) {
            return self;
        }
        let Some(first) = follow_slides(show, cursor)
            .into_iter()
            .find(|slide| slide.index >= cursor.index)
        else {
            return self;
        };
        let mut slides = follow_slides(&self.show, &self.cursor);
        let Some(after) = slides.last().map(|slide| slide.index) else {
            return self;
        };
        let position = first.index;
        slides.push(FollowSlide {
            index: NEXT_ITEM,
            ..first
        });
        self.follower = Follower::Song(SongFollower::new(slides, self.cursor.index));
        self.next = Some(NextItem {
            after,
            entry,
            show_index,
            position,
        });
        self
    }

    /// The follower heard the next item: move on only from the song's last lyric slide.
    fn next_item_for(&self, index: usize) -> Option<&NextItem> {
        self.next
            .as_ref()
            .filter(|next| index == NEXT_ITEM && self.cursor.index >= next.after)
    }

    fn anchor(&mut self, index: usize) {
        self.cursor.index = index;
        self.follower.set_current(index);
    }
}

impl CanticleApp {
    /// Smart is listening and following songs, so Smart-mode songs ignore their timers.
    pub(super) fn smart_follows_songs(&self) -> bool {
        self.song_follow.enabled
            && !self.song_follow.paused
            && self.smart.engine.settings.enabled
            && self.smart.stt.listener.is_some()
            && !self.edit_mode
    }

    /// Song follow is listening and has a live song it is following, so it, not the
    /// slide order, picks the next slide.
    pub(super) fn song_follow_following(&self) -> bool {
        self.smart_follows_songs() && self.song_follow.live.is_some()
    }

    /// Synchronize with the audience slide before handling each speech event.
    fn song_follow_sync(&mut self) {
        if let Ok(paths) = &self.paths {
            self.song_follow.load_preferences(&paths.config_dir);
        }
        if !self.song_follow.enabled
            || !self.smart.engine.settings.enabled
            || self.smart.stt.listener.is_none()
            || self.edit_mode
        {
            self.song_follow.clear_live_song();
            return;
        }
        fn live_position(output: &super::OutputWindow) -> Option<(&str, usize)> {
            if !output.look.slide {
                return None;
            }
            Some((output.source.as_deref()?, output.slide_index?))
        }
        let output = self
            .preview_output_index()
            .and_then(|i| self.outputs.get(i))
            .filter(|output| live_position(output).is_some())
            .or_else(|| {
                self.outputs
                    .iter()
                    .find(|output| live_position(output).is_some())
            });
        let Some((output, (show_id, index))) = output.and_then(|o| Some((o, live_position(o)?)))
        else {
            self.song_follow.clear_live_song();
            return;
        };
        let (Ok(paths), Some(listing)) = (
            &self.paths,
            self.listing_index_for_show_id(show_id)
                .and_then(|i| self.listings.get(i)),
        ) else {
            self.song_follow.clear_live_song();
            return;
        };
        let shows_dir = paths.shows_dir();
        let plan = if self.cue_detour_active() {
            None
        } else {
            self.continuous_plan_id().and_then(|plan| {
                self.plan_live_entry.clone().filter(|(live, _)| {
                    *live == plan && self.plan_live_show.as_deref() == Some(show_id)
                })
            })
        };
        let modified = std::fs::metadata(shows_dir.join(format!("{}.show", listing.name)))
            .and_then(|metadata| metadata.modified())
            .ok();
        if !self.song_follow.source.as_ref().is_some_and(|source| {
            source.output == output.id
                && source.show_id == show_id
                && source.layout == output.show_layout
                && source.name == listing.name
                && source.modified == modified
                && source.plan == plan
        }) {
            let source = LiveSource {
                output: output.id,
                show_id: show_id.to_owned(),
                layout: output.show_layout.clone(),
                name: listing.name.clone(),
                modified,
                plan: plan.clone(),
            };
            let mut live = LiveSong::load(&shows_dir, &source.name, &source, index);
            if let (Some(song), Some((plan, entry))) = (live.take(), plan) {
                let end = self
                    .projects
                    .as_ref()
                    .and_then(|p| p.projects.get(&plan))
                    .map_or(0, |p| p.shows.len());
                live = Some(
                    match self.playable_plan_slide(&plan, entry + 1..end, true) {
                        Some((next, show_index, show, cursor)) => {
                            song.with_next(next, show_index, &show, &cursor)
                        }
                        None => song,
                    },
                );
            }
            self.song_follow.live = live;
            self.song_follow.source = Some(source);
        }
        if let Some(live) = self.song_follow.live.as_mut() {
            if live.cursor.index != index {
                live.anchor(index);
            }
        }
    }

    /// Called every frame from `ui()`.
    pub(super) fn song_follow_tick(&mut self) {
        self.song_follow_sync();
        if self.capture.is_none() {
            if let Ok(paths) = &self.paths {
                self.song_follow.save_if_changed(&paths.config_dir);
            }
        }
    }

    /// Feed a revised hypothesis from speech-to-text or the final text of a chunk.
    pub(super) fn song_follow_hear(&mut self, words: &str) {
        self.song_follow_sync();
        if self.song_follow.paused || self.song_follow.live.is_none() {
            return;
        }
        if self.editor_dirty {
            if !self.flush_editor_or_set_aside(false) {
                return;
            }
            self.song_follow_sync();
        }
        let Some(source) = self.song_follow.source.as_ref() else {
            return;
        };
        let show_id = source.show_id.clone();
        let Some(mut live) = self.song_follow.live.take() else {
            return;
        };
        let now = self.song_follow.clock.elapsed().as_millis() as u64;
        if let Some(movement) = live.follower.hear_interim(words, now) {
            if movement.index == NEXT_ITEM {
                if let Some(next) = live.next_item_for(movement.index) {
                    let (entry, show_index, position) =
                        (next.entry, next.show_index, next.position);
                    self.plan_scroll_to = Some(entry);
                    let previous = live.cursor.index;
                    self.present_plan_slide(entry, show_index, position);
                    self.record_ai_change(super::ai_change_log::NewChange {
                        kind: "liveFollow",
                        item: "next plan item".into(),
                        what: "Followed into the next plan item".into(),
                        before: format!("slide {}", previous + 1),
                        after: format!("slide {}", position + 1),
                        revert: None,
                    });
                    // The next item is live now; follow it from the next sync.
                    self.song_follow.clear_live_song();
                    return;
                }
                // Too early in the song: stay where the band is.
                live.anchor(live.cursor.index);
                self.song_follow.live = Some(live);
                return;
            }
            let previous = live.cursor.index;
            if self.present_show_slide(&show_id, &live.show, &live.cursor, movement.index, false) {
                live.cursor.index = movement.index;
                if let Some(source) = self.song_follow.source.as_mut() {
                    source.layout = Some(live.cursor.layout_id.clone());
                }
                let song = self
                    .song_follow
                    .source
                    .as_ref()
                    .map(|source| source.name.clone())
                    .unwrap_or_else(|| "live song".into());
                self.song_follow.live = Some(live);
                self.record_ai_change(super::ai_change_log::NewChange {
                    kind: "liveFollow",
                    item: song,
                    what: "Followed the live song".into(),
                    before: format!("slide {}", previous + 1),
                    after: format!("slide {}", movement.index + 1),
                    revert: None,
                });
                return;
            } else {
                live.anchor(live.cursor.index);
            }
        }
        self.song_follow.live = Some(live);
    }

    /// The just-fed chunk was finalized and is available as context for the next one.
    pub(super) fn song_follow_commit(&mut self) {
        if let Some(live) = self.song_follow.live.as_mut() {
            live.follower.commit();
        }
    }

    /// Take over or resume from the currently presented slide.
    pub(super) fn song_follow_toggle_pause(&mut self) {
        self.song_follow_sync();
        if let Some(live) = self.song_follow.live.as_mut() {
            self.song_follow.paused = !self.song_follow.paused;
            live.anchor(live.cursor.index);
        }
    }

    pub(super) fn song_follow_page_keys(&mut self, ui: &mut egui::Ui) {
        if self.stage_in_main
            || self.edit_mode
            || self.show_settings
            || self.show_remote
            || self.show_pco
            || ui.ctx().text_edit_focused()
            || !ui.input(|input| {
                input.key_pressed(egui::Key::PageUp) || input.key_pressed(egui::Key::PageDown)
            })
        {
            return;
        }
        self.song_follow_sync();
        if self.song_follow.live.is_none() {
            return;
        }
        let delta = ui.input_mut(|input| {
            if input.consume_key(egui::Modifiers::NONE, egui::Key::PageDown) {
                1
            } else if input.consume_key(egui::Modifiers::NONE, egui::Key::PageUp) {
                -1
            } else {
                0
            }
        });
        if delta == 0 || !self.flush_editor_or_set_aside(false) {
            return;
        }
        self.song_follow_sync();
        let Some(source) = self.song_follow.source.as_ref() else {
            return;
        };
        let show_id = source.show_id.clone();
        let Some(mut live) = self.song_follow.live.take() else {
            return;
        };
        self.song_follow.paused = true;
        let current = live.cursor.index;
        let target = if delta > 0 {
            (current + 1..live.cursor.len(&live.show))
                .find(|&i| live.cursor.resolve_at(&live.show, i).is_some())
        } else {
            (0..current)
                .rev()
                .find(|&i| live.cursor.resolve_at(&live.show, i).is_some())
        };
        if let Some(target) =
            target.filter(|&i| self.present_show_slide(&show_id, &live.show, &live.cursor, i, true))
        {
            live.anchor(target);
        } else {
            live.anchor(current);
        }
        self.song_follow.live = Some(live);
    }

    pub(super) fn song_follow_settings_ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_centered(|ui| {
            ui.label(
                egui::RichText::new("Follow songs")
                    .size(13.0)
                    .color(theme::TEXT_PRIMARY),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                super::settings_window::switch(ui, &mut self.song_follow.enabled);
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use canticle_ai::scripture::{MatchKind, ScriptureMatch};

    fn song(paths: &canticle_store::DataPaths, name: &str, lyrics: &str) -> (String, String) {
        super::super::library_actions::create_show_with_lyrics(
            paths,
            name,
            lyrics,
            canticle_model::resplit::LyricSplit::WholeSection,
        )
        .unwrap()
    }

    #[test]
    fn smart_follows_into_the_next_item_only_from_the_end_of_the_song() {
        let dir =
            std::env::temp_dir().join(format!("canticle-follow-next-{}", super::super::uid()));
        std::fs::create_dir_all(&dir).unwrap();
        let paths = canticle_store::DataPaths {
            config_dir: dir.join("Config"),
            data_dir: dir.clone(),
        };
        super::super::library_actions::initialize(&paths).unwrap();
        let (first_id, first_name) = song(&paths, "Amazing Grace",
            "Amazing grace how sweet the sound\nThat saved a wretch like me\n\nThrough many dangers toils and snares\nI have already come");
        let (_, next_name) = song(
            &paths,
            "Holy Holy Holy",
            "Holy holy holy Lord God Almighty\nEarly in the morning our song shall rise to thee",
        );
        let shows = paths.shows_dir();
        let (_, next_show) = canticle_store::load_show(&shows, &next_name).unwrap();
        let next_cursor = LayoutCursor::new(&next_show).unwrap();
        let (_, first_show) = canticle_store::load_show(&shows, &first_name).unwrap();
        let layout = LayoutCursor::new(&first_show).unwrap().layout_id;
        let source = LiveSource {
            output: egui::ViewportId::from_hash_of("follow-next"),
            show_id: first_id,
            layout: Some(layout),
            name: first_name.clone(),
            modified: None,
            plan: None,
        };

        // On the first slide, the next song's opening line is too far away.
        let mut live = LiveSong::load(&shows, &first_name, &source, 0)
            .unwrap()
            .with_next(3, 7, &next_show, &next_cursor);
        let early = live.follower.hear("Holy holy holy Lord God Almighty", 1000);
        assert!(early.is_none_or(|m| live.next_item_for(m.index).is_none()));

        // At the end of the last slide it moves into the next item.
        let mut live = LiveSong::load(&shows, &first_name, &source, 1)
            .unwrap()
            .with_next(3, 7, &next_show, &next_cursor);
        live.follower.hear(
            "Through many dangers toils and snares I have already come",
            1000,
        );
        live.follower.commit();
        let movement = live
            .follower
            .hear("Holy holy holy Lord God Almighty", 4000)
            .unwrap();
        let next = live.next_item_for(movement.index).unwrap();
        assert_eq!((next.entry, next.show_index, next.position), (3, 7, 0));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn timed_songs_are_not_followed_and_untimed_songs_default_to_smart() {
        use super::super::auto_advance::{advance_mode, AdvanceMode};
        let dir =
            std::env::temp_dir().join(format!("canticle-follow-mode-{}", super::super::uid()));
        std::fs::create_dir_all(&dir).unwrap();
        let paths = canticle_store::DataPaths {
            config_dir: dir.join("Config"),
            data_dir: dir.clone(),
        };
        super::super::library_actions::initialize(&paths).unwrap();
        let (_, name) = song(
            &paths,
            "Doxology",
            "Praise God from whom all blessings flow\nPraise Him all creatures here below",
        );
        let (id, mut show) = canticle_store::load_show(&paths.shows_dir(), &name).unwrap();
        let layout = LayoutCursor::new(&show).unwrap().layout_id;
        assert_eq!(advance_mode(&show, &layout), AdvanceMode::Smart);
        assert!(followable(&show, &layout));

        show.layouts.get_mut(&layout).unwrap().slides[0].next_timer = Some(4.0);
        assert_eq!(
            advance_mode(&show, &layout),
            AdvanceMode::Timed,
            "timers imply timed"
        );
        show.extra.insert(
            "proworshipAdvanceModes".into(),
            serde_json::json!({ layout.clone(): "smart" }),
        );
        assert_eq!(
            advance_mode(&show, &layout),
            AdvanceMode::Smart,
            "an explicit choice wins"
        );
        show.extra.insert(
            "proworshipAdvanceModes".into(),
            serde_json::json!({ layout.clone(): "timed" }),
        );
        canticle_store::save_show(&paths.shows_dir(), &id, &name, &show).unwrap();
        let source = LiveSource {
            output: egui::ViewportId::from_hash_of("mode"),
            show_id: id,
            layout: Some(layout),
            name: name.clone(),
            modified: None,
            plan: None,
        };
        assert!(LiveSong::load(&paths.shows_dir(), &name, &source, 0).is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn automatic_follow_presents_the_live_arrangement_without_a_manual_hold() {
        let dir = std::env::temp_dir().join(format!("canticle-follow-{}", super::super::uid()));
        let paths = canticle_store::DataPaths {
            config_dir: dir.clone(),
            data_dir: dir.clone(),
        };
        super::super::library_actions::initialize(&paths).unwrap();
        let (song_id, name) =
            super::super::library_actions::create_show(&paths, "Amazing Grace").unwrap();
        let (preview_id, _) =
            super::super::library_actions::create_show(&paths, "Preview").unwrap();
        let (_, mut show) = canticle_store::load_show(&paths.shows_dir(), &name).unwrap();
        let default = LayoutCursor::new(&show).unwrap();
        let mut arrangement = default.layout(&show).unwrap().clone();
        let first = &arrangement.slides[0];
        let mut next = show.slides[&first.id].clone();
        show.slides.get_mut(&first.id).unwrap().items = vec![canticle_model::Item::text(
            "Amazing grace, how sweet the sound",
        )];
        next.items = vec![canticle_model::Item::text(
            "Through many dangers, toils, and snares",
        )];
        show.slides.insert("next".into(), next);
        let mut blank_ref = first.clone();
        blank_ref.id = "blank".into();
        let mut blank = show.slides[&first.id].clone();
        blank.items.clear();
        show.slides.insert("blank".into(), blank);
        let mut next_ref = first.clone();
        next_ref.id = "next".into();
        arrangement.slides.extend([blank_ref, next_ref]);
        show.layouts.insert("arrangement".into(), arrangement);
        canticle_store::save_show(&paths.shows_dir(), &song_id, &name, &show).unwrap();

        let mut app = CanticleApp::with_config(Some(&dir), false);
        app.select(app.listing_index_for_show_id(&preview_id).unwrap());
        let output = egui::ViewportId::from_hash_of("song-follow-test");
        let source = LiveSource {
            output,
            show_id: song_id.clone(),
            layout: Some("arrangement".into()),
            name: name.clone(),
            modified: None,
            plan: None,
        };
        let mut live = LiveSong::load(&paths.shows_dir(), &name, &source, 0).unwrap();
        app.outputs.push(super::super::OutputWindow {
            source: Some(song_id.clone()),
            slide_index: Some(0),
            show_layout: source.layout,
            ..super::super::OutputWindow::blank(output)
        });
        let now = Instant::now();
        let scripture = |reference: &str| ScriptureMatch {
            book_id: "JHN".into(),
            chapter: 3,
            verse_start: 16,
            verse_end: 16,
            reference: reference.into(),
            confidence: 99,
            kind: MatchKind::Reference,
        };
        app.smart.engine.settings.scripture = super::super::smart::Confidence::High;
        assert!(app
            .smart
            .engine
            .scripture_match(scripture("John 3:16"), now));
        app.smart.engine.note_confirmed_live();

        let movement = live
            .follower
            .hear("Through many dangers, toils, and snares", 1000)
            .unwrap();
        assert_eq!(movement.index, 2);
        assert!(app.present_show_slide(&song_id, &live.show, &live.cursor, movement.index, false));
        assert_eq!(app.outputs[0].slide_index, Some(2));
        assert_eq!(
            app.outputs[0].text,
            "Through many dangers, toils, and snares"
        );
        assert!(app.outputs[0].transition.is_some());
        assert_eq!(app.listings[app.selected.unwrap()].id, preview_id);
        assert_eq!(app.current_cursor.as_ref().unwrap().index, 0);
        assert!(app
            .smart
            .engine
            .should_auto_present(&scripture("John 3:17"), Instant::now()));
        assert!(app.present_show_slide(&song_id, &live.show, &live.cursor, 0, true));
        assert!(!app
            .smart
            .engine
            .should_auto_present(&scripture("John 3:17"), Instant::now()));

        std::fs::remove_dir_all(&dir).unwrap();
    }
}
