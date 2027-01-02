//! Continuous plan view (ProPresenter's "Continuous Playlist", on by default there):
//! with a plan open, the center shows every item's slides top to bottom under header
//! and item title bars, while the left Plans panel stays the scrolling overview.
//!
//! Presenting crosses items naturally: clicking a slide in another item (or advancing
//! past an item's last slide) moves every output that was following the plan's live
//! item over to the new item's show, then goes to that slide with its normal transition.

use super::{
    category_color, library_actions, output_view, plan_panel, resolve_overlay_items, slide_grid,
    slide_group_label, slide_preview_text, theme, CanticleApp,
};
use canticle_model::{format_duration, plan_timing, LayoutCursor, ProjectShowRef, Show};
use eframe::egui;

const HEADER_BAND: egui::Color32 = egui::Color32::from_rgb(0x4a, 0x4a, 0x4f);

/// Valid positions of a show's layout (`None` = active layout), in order.
pub(super) fn slide_positions(show: &Show, layout: Option<&str>) -> Vec<usize> {
    LayoutCursor::for_layout(show, layout)
        .map(|c| {
            (0..c.len(show))
                .filter(|&i| c.resolve_at(show, i).is_some())
                .collect()
        })
        .unwrap_or_default()
}

impl CanticleApp {
    /// The plan shown continuously in the center, when that mode applies.
    pub(super) fn continuous_plan_id(&self) -> Option<String> {
        if !self.continuous_plan || self.edit_mode || self.library_tab != super::LibraryTab::Plans {
            return None;
        }
        let id = self.selected_plan.clone()?;
        self.projects
            .as_ref()?
            .projects
            .contains_key(&id)
            .then_some(id)
    }

    /// Loads a show by library index, reusing the parsed copy until the file's time or size changes.
    pub(super) fn plan_show(&mut self, show_index: usize) -> Option<Show> {
        let paths = self.paths.as_ref().ok()?;
        let name = self.listings.get(show_index)?.name.clone();
        let modified = std::fs::metadata(paths.shows_dir().join(format!("{name}.show")))
            .and_then(|m| Ok((m.modified()?, m.len())))
            .ok();
        if let Some((stamp, show)) = self.plan_show_cache.get(&name) {
            if *stamp == modified && modified.is_some() {
                return Some(show.clone());
            }
        }
        let (_, show) = canticle_store::load_show(&paths.shows_dir(), &name).ok()?;
        self.plan_show_cache.insert(name, (modified, show.clone()));
        Some(show)
    }

    pub(super) fn plan_entry(&self, plan_id: &str, entry: usize) -> Option<ProjectShowRef> {
        self.projects
            .as_ref()?
            .projects
            .get(plan_id)?
            .shows
            .get(entry)
            .cloned()
    }

    /// Fill the plan panel's arrangement list for the selected linked item.
    pub(super) fn refresh_plan_entry_layouts(&mut self) {
        let found = (|| {
            let plan_id = self.selected_plan.clone()?;
            let index = self.selected_plan_entry?;
            let entry = self.plan_entry(&plan_id, index)?;
            let show_index = self.plan_entry_show(&plan_id, index)?;
            let show = self.plan_show(show_index)?;
            let layouts = show
                .layouts
                .iter()
                .map(|(id, l)| {
                    (
                        id.clone(),
                        if l.name.trim().is_empty() {
                            "Untitled".into()
                        } else {
                            l.name.clone()
                        },
                    )
                })
                .collect();
            let current = entry.layout_in(&show).map(str::to_string);
            Some(plan_panel::EntryLayouts {
                entry: index,
                layouts,
                current,
            })
        })();
        self.plan_panel.layouts = found;
    }

    /// Before presenting or opening a plan item, make its arrangement the show's active
    /// layout (FreeShow's own behavior) and reload the show if that changed it.
    pub(super) fn apply_entry_layout(&mut self, plan_id: &str, entry: usize, show_index: usize) {
        if let Err(e) = self.try_apply_entry_layout(plan_id, entry, show_index) {
            self.library_message = Some(crate::notice::LibraryNotice::error(format!(
                "Could not switch arrangement: {e}"
            )))
        }
    }

    /// The same switch, telling the caller when it could not be saved.
    pub(super) fn try_apply_entry_layout(
        &mut self,
        plan_id: &str,
        entry: usize,
        show_index: usize,
    ) -> anyhow::Result<()> {
        let Some(e) = self.plan_entry(plan_id, entry) else {
            return Ok(());
        };
        let Some(show) = self.plan_show(show_index) else {
            return Ok(());
        };
        let Some(layout) = e.layout_in(&show).map(str::to_string) else {
            return Ok(());
        };
        let (Ok(paths), Some(name)) = (
            &self.paths,
            self.listings.get(show_index).map(|l| l.name.clone()),
        ) else {
            return Ok(());
        };
        if library_actions::activate_show_layout(paths, &name, &layout)?
            && self.selected == Some(show_index)
        {
            self.current_cursor = None;
            self.select(show_index);
        }
        Ok(())
    }

    /// Library index of a plan entry's linked show.
    pub(super) fn plan_entry_show(&self, plan_id: &str, entry: usize) -> Option<usize> {
        let e = self
            .projects
            .as_ref()?
            .projects
            .get(plan_id)?
            .shows
            .get(entry)?;
        if e.is_header() || e.is_placeholder() || e.is_hidden() {
            return None;
        }
        self.listing_index_for_show_id(&e.show_ref.id)
    }

    /// Present `position` of the show linked at plan `entry`, moving outputs that were
    /// following the plan's live item onto this show first.
    pub(super) fn present_plan_slide(&mut self, entry: usize, show_index: usize, position: usize) {
        if !self.flush_editor_or_set_aside(false) {
            return;
        }
        self.edit_mode = false;
        let Some(new_id) = self.listings.get(show_index).map(|l| l.id.clone()) else {
            return;
        };
        let previous = self.following_output_source().or_else(|| {
            self.selected
                .and_then(|i| self.listings.get(i))
                .map(|l| l.id.clone())
        });
        self.cue_pad.live_show = None;
        // Clicking a plan slide ends the detour, including the original song.
        self.cue_pad.plan_return = None;
        if previous.as_deref() != Some(new_id.as_str()) {
            if let Some(previous) = previous {
                for output in self
                    .outputs
                    .iter_mut()
                    .filter(|o| o.source.as_deref() == Some(previous.as_str()))
                {
                    output.source = Some(new_id.clone());
                    output.slide_index = None;
                    output.needs_restore = true;
                    output.native_lyrics_blocks.clear();
                    output.native_lyrics_index = None;
                    output.native_lyrics_previous = None;
                    output.native_lyrics_started = None;
                }
            }
        }
        if let Some(plan) = self.selected_plan.clone() {
            self.apply_entry_layout(&plan, entry, show_index);
        }
        self.plan_live_entry = self.selected_plan.clone().map(|plan| (plan, entry));
        self.plan_live_item_id = self
            .selected_plan
            .clone()
            .and_then(|plan| self.ensure_plan_entry_id(&plan, entry));
        self.plan_live_show = Some(new_id);
        if self.selected != Some(show_index) {
            self.edit_mode = false;
            self.select(show_index);
        }
        self.apply_live_command(super::live_commands::LiveCommand::Cue(position));
    }

    /// Where next/previous would land in the following (or preceding) plan item:
    /// `None` when the move stays inside the live item (not a plan boundary), and
    /// `Some(None)` at a boundary with no playable item beyond it. Otherwise the
    /// plan entry, its show's listing index and the layout position, skipping
    /// headers, placeholders, hidden items and disabled slides.
    pub(super) fn plan_boundary_target(
        &mut self,
        delta: i64,
    ) -> Option<Option<(usize, usize, usize)>> {
        if self.cue_detour_active() {
            return None;
        }
        let plan_id = self.continuous_plan_id()?;
        let index = self.current_cursor.as_ref()?.index;
        let entry = self.resolved_plan_live_index(&plan_id)?;
        if self.plan_entry_show(&plan_id, entry) != self.selected {
            return None;
        }
        let show = self.selected.and_then(|i| self.plan_show(i))?;
        let layout = self
            .plan_entry(&plan_id, entry)
            .and_then(|e| e.layout_in(&show).map(str::to_string));
        let positions = slide_positions(&show, layout.as_deref());
        let at_edge = if delta > 0 {
            positions.last().is_none_or(|&p| index >= p)
        } else {
            positions.first().is_none_or(|&p| index <= p)
        };
        if !at_edge {
            return None;
        }
        let count = self
            .projects
            .as_ref()
            .and_then(|p| p.projects.get(&plan_id))
            .map_or(0, |p| p.shows.len());
        let candidates = if delta > 0 {
            entry + 1..count
        } else {
            0..entry
        };
        let candidates = candidates.map(|index| if delta > 0 { index } else { entry - 1 - index });
        Some(
            self.playable_plan_slide(&plan_id, candidates, delta > 0)
                .map(|(candidate, show_index, _, cursor)| (candidate, show_index, cursor.index)),
        )
    }

    /// The NEXT marker is hidden while Smart's song follow is following (it picks the
    /// next slide itself) and while Auto-Advance timings are being recorded (Next
    /// records the next timed slide instead), rather than point at the wrong card.
    pub(super) fn next_marker_hidden(&self) -> bool {
        self.song_follow_following() || self.recording_timings()
    }

    /// Find the first presentable arrangement slide among the supplied plan entries.
    pub(super) fn playable_plan_slide(
        &mut self,
        plan_id: &str,
        candidates: impl Iterator<Item = usize>,
        forward: bool,
    ) -> Option<(usize, usize, Show, LayoutCursor)> {
        for candidate in candidates {
            let Some(show_index) = self.plan_entry_show(plan_id, candidate) else {
                continue;
            };
            let Some(show) = self.plan_show(show_index) else {
                continue;
            };
            let Some(entry) = self.plan_entry(plan_id, candidate) else {
                continue;
            };
            let Some(mut cursor) = LayoutCursor::for_layout(&show, entry.layout_in(&show)) else {
                continue;
            };
            let positions: Vec<_> = slide_positions(&show, Some(&cursor.layout_id))
                .into_iter()
                .filter(|&i| {
                    cursor
                        .resolve_at(&show, i)
                        .is_some_and(|slide| slide.slide_data.disabled != Some(true))
                })
                .collect();
            let target = if forward {
                positions.first()
            } else {
                positions.last()
            };
            if let Some(&position) = target {
                cursor.index = position;
                return Some((candidate, show_index, show, cursor));
            }
        }
        None
    }

    pub(super) fn present_first_plan_item(&mut self) {
        let Some(plan_id) = self.selected_plan.clone() else {
            return;
        };
        let count = self
            .projects
            .as_ref()
            .and_then(|p| p.projects.get(&plan_id))
            .map_or(0, |p| p.shows.len());
        let Some((entry, show_index, _, cursor)) =
            self.playable_plan_slide(&plan_id, 0..count, true)
        else {
            return;
        };
        self.library_tab = super::LibraryTab::Plans;
        self.plan_scroll_to = Some(entry);
        self.selected_plan_entry = Some(entry);
        self.present_plan_slide(entry, show_index, cursor.index);
        // Screen windows opened without an assigned show can now follow the service.
        let blank: Vec<_> = self
            .outputs
            .iter()
            .enumerate()
            .filter_map(|(i, output)| output.source.is_none().then_some(i))
            .collect();
        for i in blank {
            self.assign_output_source(i, Some(show_index));
        }
    }

    pub(super) fn show_plan_center(&mut self, ui: &mut egui::Ui, plan_id: &str) {
        let Some(plan) = self
            .projects
            .as_ref()
            .and_then(|p| p.projects.get(plan_id))
            .cloned()
        else {
            return;
        };
        let (per_header, total) = plan_timing(&plan.shows);
        let selected_show = self.selected_plan_entry.and_then(|entry| {
            let index = self.plan_entry_show(plan_id, entry)?;
            let show = self.plan_show(index)?;
            let cursor = LayoutCursor::for_layout(&show, plan.shows[entry].layout_in(&show))?;
            Some((index, show, cursor.layout_id))
        });
        ui.horizontal(|ui| {
            ui.heading(&plan.name);
            ui.weak(format!("{} service length", format_duration(total)));
            if let Some((index, show, layout_id)) = &selected_show {
                self.lines_per_slide_button(ui, show, &self.listings[*index].id, layout_id);
                self.chord_chart_button(ui, show, &self.listings[*index].id, layout_id);
                // CHORDS
            }
            self.chord_sheets_button(ui, plan_id); // CHORDS
        });
        ui.weak(if self.outputs.is_empty() {
            "Whole service · add an output window to present"
        } else {
            "Whole service · click any slide to present it; next/previous continues into the next item"
        });
        ui.add_space(8.0);

        const TOOLBAR_HEIGHT: f32 = 34.0;
        let height = (ui.available_height() - TOOLBAR_HEIGHT).max(0.0);
        let scroll_to = self.plan_scroll_to.take();
        let mut clicked: Option<(usize, usize, usize)> = None;
        let mut timing = None;
        let selected_id = self
            .selected
            .and_then(|i| self.listings.get(i))
            .map(|l| l.id.clone());
        let preview = self
            .preview_output_index()
            .and_then(|i| self.outputs.get(i))
            .map(|o| (o.source.clone(), o.slide_index));
        let mut slot_base = 0usize;
        let dropped = plan_panel::dropped_show_file(ui.ctx());
        let hovering_files = plan_panel::files_hovering(ui.ctx());
        let mut drop_into: Option<(usize, std::path::PathBuf)> = None;
        let mut select_entry: Option<usize> = None;
        // NEXT marks the card `advance_target` would present, including a following item.
        let next_target = self.next_present_target();
        let live_plan_entry = self.validated_live_plan_entry(plan_id);

        // Resolve every linked show up front (cached by file mtime) so drawing below
        // only borrows `self` immutably.
        let shows: Vec<Option<(usize, Show)>> = plan
            .shows
            .iter()
            .map(|e| {
                if e.is_header() || e.is_placeholder() || e.is_hidden() {
                    return None;
                }
                let index = self.listing_index_for_show_id(&e.show_ref.id)?;
                Some((index, self.plan_show(index)?))
            })
            .collect();

        ui.allocate_ui(egui::vec2(ui.available_width(), height), |ui| {
            egui::ScrollArea::vertical().id_salt(("plan_continuous", plan_id)).auto_shrink([false, false]).show(ui, |ui| {
                let width = ui.available_width();
                for (entry_index, entry) in plan.shows.iter().enumerate() {
                    let name = entry.show_ref.name.clone().unwrap_or_else(|| "Untitled".into());
                    if entry.is_header() {
                        ui.add_space(10.0);
                        // ProPresenter-style section band: full width, filled with the header color.
                        let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 34.0), egui::Sense::hover());
                        let color = entry.color.as_deref().and_then(|c| egui::Color32::from_hex(c).ok());
                        ui.painter().rect_filled(rect, 0.0, color.unwrap_or(HEADER_BAND));
                        ui.painter().text(rect.left_center() + egui::vec2(12.0, 0.0), egui::Align2::LEFT_CENTER, &name, egui::FontId::proportional(17.0), egui::Color32::WHITE);
                        let items = canticle_model::section_item_count(&plan.shows, entry_index);
                        let summary = match per_header.get(&entry_index).copied().filter(|t| *t > 0) {
                            Some(t) => format!("{}  ·  {}", plan_panel::item_count(items).to_uppercase(), format_duration(t)),
                            None => plan_panel::item_count(items).to_uppercase(),
                        };
                        ui.painter().text(rect.right_center() - egui::vec2(12.0, 0.0), egui::Align2::RIGHT_CENTER, summary, egui::FontId::proportional(12.0), egui::Color32::from_white_alpha(200));
                        if scroll_to == Some(entry_index) { response.scroll_to_me(Some(egui::Align::TOP)); }
                        continue;
                    }

                    if entry.is_hidden() {
                        ui.add_space(4.0);
                        ui.weak(format!("Hidden: {name}"));
                        continue;
                    }

                    // item title bar
                    ui.add_space(6.0);
                    let is_live_entry = live_plan_entry == Some(entry_index);
                    let is_selected_entry = self.selected_plan_entry == Some(entry_index);
                    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 24.0), egui::Sense::hover());
                    let show_data = shows[entry_index].as_ref();
                    let mut timing_clicked = false;
                    if show_data.is_some() {
                        let button = egui::Rect::from_min_max(egui::pos2(rect.right() - 183.0, rect.top() + 3.0), egui::pos2(rect.right() - 56.0, rect.bottom()));
                        let mut child = ui.new_child(egui::UiBuilder::new().id_salt(("plan_timing", entry_index)).max_rect(button));
                        timing_clicked = child.add(egui::Button::new("Auto-Advance…").small().wrap_mode(egui::TextWrapMode::Extend)).clicked();
                    }
                    let is_next_entry = next_target.as_ref().is_some_and(|target| target.plan_entry == Some(entry_index) && !is_live_entry);
                    if is_live_entry {
                        ui.painter().rect_filled(egui::Rect::from_min_size(rect.min, egui::vec2(3.0, rect.height())), 0.0, egui::Color32::from_rgb(0xE5, 0x39, 0x35));
                    } else if is_next_entry || is_selected_entry {
                        ui.painter().rect_filled(egui::Rect::from_min_size(rect.min, egui::vec2(3.0, rect.height())), 0.0, theme::ACCENT);
                    } else if let Some(c) = entry.color.as_deref().and_then(|c| egui::Color32::from_hex(c).ok()) {
                        ui.painter().rect_filled(egui::Rect::from_min_size(rect.min, egui::vec2(3.0, rect.height())), 0.0, c);
                    }
                    let mut job = egui::text::LayoutJob::default();
                    let color = if entry.is_placeholder() { theme::TEXT_SECONDARY } else { theme::TEXT_PRIMARY };
                    job.append(&name, 0.0, egui::TextFormat::simple(egui::FontId::proportional(14.5), color));
                    if let Some(notes) = entry.notes() {
                        job.append(&format!("   {notes}"), 0.0, egui::TextFormat::simple(egui::FontId::proportional(12.0), theme::TEXT_SECONDARY));
                    }
                    job.wrap = egui::text::TextWrapping { max_width: (width - if show_data.is_some() { 192.0 } else { 80.0 }).max(20.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
                    let galley = ui.painter().layout_job(job);
                    ui.painter().galley(rect.left_center() + egui::vec2(10.0, -galley.size().y / 2.0), galley, color);
                    if is_live_entry {
                        ui.painter().text(rect.right_center() - egui::vec2(if entry.duration_secs().is_some() { 52.0 } else { 8.0 }, 0.0), egui::Align2::RIGHT_CENTER, "LIVE", egui::FontId::proportional(10.0), egui::Color32::from_rgb(0xE5, 0x39, 0x35));
                    } else if is_next_entry {
                        ui.painter().text(rect.right_center() - egui::vec2(if entry.duration_secs().is_some() { 52.0 } else { 8.0 }, 0.0), egui::Align2::RIGHT_CENTER, "NEXT", egui::FontId::proportional(10.0), theme::ACCENT);
                    }
                    if let Some(d) = entry.duration_secs() {
                        ui.painter().text(rect.right_center() - egui::vec2(4.0, 0.0), egui::Align2::RIGHT_CENTER, format_duration(d), egui::FontId::monospace(12.0), theme::TEXT_SECONDARY);
                    }
                    if scroll_to == Some(entry_index) { response.scroll_to_me(Some(egui::Align::TOP)); }
                    ui.add_space(4.0);

                    let Some((show_index, show)) = show_data else {
                        let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 40.0), egui::Sense::click());
                        let drop_here = entry.is_placeholder() && hovering_files && response.contains_pointer();
                        ui.painter().rect_stroke(rect, 3.0, egui::Stroke::new(if drop_here { 2.0 } else { 1.0 }, if drop_here { theme::ACCENT } else { theme::PRIMARY_LIGHTER }), egui::StrokeKind::Inside);
                        if entry.is_placeholder() && response.contains_pointer() {
                            if let Some(path) = &dropped { drop_into = Some((entry_index, path.clone())); }
                        }
                        if entry.is_placeholder() && response.clicked() { select_entry = Some(entry_index); }
                        let text = if entry.is_placeholder() {
                            "Not linked yet: click to find a show or make a new one, or drop a show file or image folder here"
                        } else {
                            "This show is missing from the library"
                        };
                        ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, text, egui::FontId::proportional(12.0), if entry.is_placeholder() { theme::TEXT_SECONDARY } else { theme::SYS_RED });
                        continue;
                    };

                    let Some(cursor) = LayoutCursor::for_layout(show, entry.layout_in(show)) else { continue };
                    let positions: Vec<usize> = (0..cursor.len(show)).filter(|&i| cursor.resolve_at(show, i).is_some()).collect();
                    let resolved: Vec<_> = positions.iter().filter_map(|&i| cursor.resolve_at(show, i)).collect();
                    let show_id = &self.listings[*show_index].id;
                    let active = is_live_entry && selected_id.as_deref() == Some(show_id.as_str());
                    let current_index = active.then(|| self.current_cursor.as_ref().and_then(|c| positions.iter().position(|&p| p == c.index))).flatten().unwrap_or(usize::MAX);
                    if timing_clicked {
                        let position = positions.get(current_index).copied().or_else(|| positions.first().copied()).unwrap_or(0);
                        timing = Some((show_id.clone(), LayoutCursor { index: position, ..cursor.clone() }));
                    }
                    let live_index = active.then(|| preview.as_ref().filter(|(src, _)| src.as_deref() == Some(show_id.as_str())).and_then(|(_, slide)| *slide))
                        .flatten().and_then(|p| positions.iter().position(|&i| i == p));
                    let labels: Vec<_> = resolved.iter().map(|r| {
                        let group = slide_group_label(r.slide).map(str::to_owned);
                        let color = r.slide_data.color.as_ref().or(r.slide.color.as_ref())
                            .and_then(|c| egui::Color32::from_hex(c).ok())
                            .unwrap_or_else(|| group.as_deref().map(category_color).unwrap_or(theme::PRIMARY_LIGHTER));
                        slide_grid::SlideLabel { title: slide_preview_text(r.slide), group, group_color: color }
                    }).collect();
                    let reveal = active && ui.ctx().data_mut(|d| {
                        let key = egui::Id::unique(("plan_reveal", plan_id));
                        let last: Option<(usize, usize)> = d.get_temp(key);
                        d.insert_temp(key, (entry_index, current_index));
                        last != Some((entry_index, current_index))
                    });
                    let next_index = next_target.as_ref().and_then(|target| {
                        (target.plan_entry == Some(entry_index) && target.show_index == *show_index)
                            .then(|| positions.iter().position(|&p| p == target.position))
                            .flatten()
                    });
                    let base = slot_base;
                    let hit = ui.push_id(("plan_entry", entry_index), |ui| {
                        slide_grid::cards(ui, &labels, current_index, live_index, next_index, self.slide_grid_size, reveal, |ui, rect, i| {
                            let r = &resolved[i];
                            let (overlay_text_items, overlay_box_items) = self.overlays.as_ref()
                                .map(|overlays| resolve_overlay_items(overlays, r.overlays)).unwrap_or_default();
                            let background_path = r.background.and_then(|id| show.media.get(id)).and_then(|m| m.path.clone());
                            let snapshot = canticle_compositor::transition_paint::SlideSnapshot {
                                text: slide_preview_text(r.slide), items: r.slide.items.clone(), background_path, overlay_text_items, overlay_box_items,
                            };
                            output_view::paint_thumbnail(ui, rect, &snapshot, self.output_target_format, base + i);
                            if active {
                                super::auto_advance::paint_progress(ui, rect, self.timing_progress(show_id, &cursor.layout_id, positions[i]));
                            }
                        })
                    }).inner;
                    slot_base += labels.len();
                    if let Some(i) = hit { clicked = positions.get(i).map(|&p| (entry_index, *show_index, p)); }
                }
                ui.add_space(12.0);
            });
        });
        self.center_bottom_bar(ui);
        if let Some((index, show, _)) = selected_show {
            self.lines_per_slide_dialog(ui.ctx(), index, &show);
            self.chord_chart_dialog(ui.ctx(), index, &show); // CHORDS
        }

        if let Some(entry) = select_entry {
            self.selected_plan_entry = Some(entry);
        }
        if let Some((entry, path)) = drop_into {
            self.selected_plan_entry = Some(entry);
            let _ =
                self.apply_plan_action(plan_id, plan_panel::PlanAction::ImportInto(entry, path));
        }
        if let Some((id, cursor)) = timing {
            self.open_timing_editor(id, &cursor);
        }
        if let Some((entry, show_index, position)) = clicked {
            self.selected_plan_entry = Some(entry);
            self.present_plan_slide(entry, show_index, position);
        }
    }
}
