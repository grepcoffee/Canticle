//! Follow the lyrics currently presented to the audience.

use super::{slide_group_label, theme, FreeShowApp};
use eframe::egui;
use freeshow_ai::song_follow::{FollowSlide, SongFollower};
use freeshow_model::{ItemType, LayoutCursor, Show};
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
struct Preferences {
    enabled: bool,
}

#[derive(PartialEq)]
struct LiveSource {
    output: egui::ViewportId,
    show_id: String,
    layout: Option<String>,
    name: String,
    modified: Option<SystemTime>,
}

struct LiveSong {
    show: Show,
    cursor: LayoutCursor,
    follower: SongFollower,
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

    fn load_preferences(&mut self, config_dir: &Path) {
        if self.saved_enabled.is_some() {
            return;
        }
        let prefs = std::fs::read(config_dir.join(PREFS_FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Preferences>(&bytes).ok());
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
        if let Ok(bytes) = serde_json::to_vec(&prefs) {
            if std::fs::write(config_dir.join(PREFS_FILE), bytes).is_ok() {
                self.saved_enabled = Some(self.enabled);
            }
        }
    }

    fn clear_live_song(&mut self) {
        self.source = None;
        self.live = None;
    }
}

impl LiveSong {
    fn load(shows_dir: &Path, name: &str, source: &LiveSource, index: usize) -> Option<Self> {
        let (id, show) = freeshow_store::load_show(shows_dir, name).ok()?;
        if id != source.show_id || show.category.as_deref() == Some("scripture") {
            return None;
        }
        // Imported and uncategorized songs can use the same categories as
        // other presentations. Use the live arrangement's actual lyric text.
        let mut cursor = LayoutCursor::for_layout(&show, source.layout.as_deref())?;
        cursor.index = index;
        let slides: Vec<_> = (0..cursor.len(&show))
            .filter_map(|index| {
                let resolved = cursor.resolve_at(&show, index)?;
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
            .collect();
        if slides.is_empty() {
            return None;
        }
        Some(Self {
            show,
            cursor,
            follower: SongFollower::new(slides, index),
        })
    }

    fn anchor(&mut self, index: usize) {
        self.cursor.index = index;
        self.follower.set_current(index);
    }
}

impl FreeShowApp {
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
        let modified = std::fs::metadata(shows_dir.join(format!("{}.show", listing.name)))
            .and_then(|metadata| metadata.modified())
            .ok();
        if !self.song_follow.source.as_ref().is_some_and(|source| {
            source.output == output.id
                && source.show_id == show_id
                && source.layout == output.show_layout
                && source.name == listing.name
                && source.modified == modified
        }) {
            let source = LiveSource {
                output: output.id,
                show_id: show_id.to_owned(),
                layout: output.show_layout.clone(),
                name: listing.name.clone(),
                modified,
            };
            self.song_follow.live = LiveSong::load(&shows_dir, &source.name, &source, index);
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
            if !self.flush_editor() {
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
            if self.present_show_slide(&show_id, &live.show, &live.cursor, movement.index, false) {
                live.cursor.index = movement.index;
                if let Some(source) = self.song_follow.source.as_mut() {
                    source.layout = Some(live.cursor.layout_id.clone());
                }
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
        if delta == 0 || !self.flush_editor() {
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
    use freeshow_ai::scripture::{MatchKind, ScriptureMatch};

    #[test]
    fn automatic_follow_presents_the_live_arrangement_without_a_manual_hold() {
        let dir = std::env::temp_dir().join(format!("proworship-follow-{}", super::super::uid()));
        let paths = freeshow_store::DataPaths {
            config_dir: dir.clone(),
            data_dir: dir.clone(),
        };
        super::super::library_actions::initialize(&paths).unwrap();
        let (song_id, name) =
            super::super::library_actions::create_show(&paths, "Amazing Grace").unwrap();
        let (preview_id, _) =
            super::super::library_actions::create_show(&paths, "Preview").unwrap();
        let (_, mut show) = freeshow_store::load_show(&paths.shows_dir(), &name).unwrap();
        let default = LayoutCursor::new(&show).unwrap();
        let mut arrangement = default.layout(&show).unwrap().clone();
        let first = &arrangement.slides[0];
        let mut next = show.slides[&first.id].clone();
        show.slides.get_mut(&first.id).unwrap().items = vec![freeshow_model::Item::text(
            "Amazing grace, how sweet the sound",
        )];
        next.items = vec![freeshow_model::Item::text(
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
        freeshow_store::save_show(&paths.shows_dir(), &song_id, &name, &show).unwrap();

        let mut app = FreeShowApp::with_config(Some(&dir), false);
        app.select(app.listing_index_for_show_id(&preview_id).unwrap());
        let output = egui::ViewportId::from_hash_of("song-follow-test");
        let source = LiveSource {
            output,
            show_id: song_id.clone(),
            layout: Some("arrangement".into()),
            name: name.clone(),
            modified: None,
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
