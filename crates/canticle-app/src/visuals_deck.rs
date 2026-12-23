//! The Visuals drawer. Deck edits and playback controls are returned as actions.

use super::{
    resolume::{online_composition, ResolumeLink},
    theme,
    visuals::{
        effects_room, strobe_flashes_per_second, EffectTarget, VisualsAction, VisualsLive,
        MAX_EFFECTS, SAFE_FLASHES_PER_SECOND,
    },
    visuals_tempo::{bar_position, phase_step, scaled_bpm, stepped_bpm},
};
use canticle_compositor::background_paint::{is_video_path, video_poster, Poster};
use canticle_model::{
    ArenaRef, BlendMode, EffectKind, Lfo, LfoShape, Tempo, VisualClip, VisualEffect, VisualLayer,
    VisualsDeck,
};
use canticle_resolume::Status;
use eframe::egui;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

const LAYER_WIDTH: f32 = 156.0;
const HEADER_HEIGHT: f32 = 24.0;
const GAP: f32 = 6.0;
const ADD_COLUMN_WIDTH: f32 = 30.0;

impl super::CanticleApp {
    pub(super) fn show_visuals_tab(&mut self, ui: &mut egui::Ui) {
        let open_show = self
            .selected
            .and_then(|i| self.listings.get(i))
            .map(|listing| (listing.id.as_str(), listing.name.as_str()));
        let status = self.resolume.status();
        let context = DeckContext {
            open_show,
            arena: Some((&self.resolume, &status)),
        };
        if let Some(action) = deck_ui(ui, &self.visuals_deck, &self.visuals_live, context) {
            self.apply_visuals_action(action);
        }
    }
}

#[derive(Clone)]
enum RenameTarget {
    Layer(String),
    Column(String),
    Clip(String),
}

impl RenameTarget {
    fn kind(&self) -> &'static str {
        match self {
            Self::Layer(_) => "layer",
            Self::Column(_) => "column",
            Self::Clip(_) => "clip",
        }
    }

    fn action(self, name: String) -> VisualsAction {
        match self {
            Self::Layer(id) => VisualsAction::RenameLayer(id, name),
            Self::Column(id) => VisualsAction::RenameColumn(id, name),
            Self::Clip(id) => VisualsAction::RenameClip(id, name),
        }
    }
}

#[derive(Clone)]
struct Rename {
    target: RenameTarget,
    name: String,
    focus: bool,
}

#[derive(Clone)]
struct ColumnClick {
    id: String,
    trigger_at: f64,
    last_drawn_frame: u64,
}

#[derive(Clone)]
struct Cell {
    layer_id: String,
    column_id: String,
}

impl Cell {
    fn add(self, paths: Vec<PathBuf>) -> Option<VisualsAction> {
        (!paths.is_empty()).then_some(VisualsAction::AddClips {
            layer_id: self.layer_id,
            column_id: self.column_id,
            paths,
        })
    }
}

struct ClipDrag(String);

#[derive(Clone)]
enum Picker {
    Open,
    Finished(Cell, Result<Vec<PathBuf>, String>),
    Error(String),
}

#[derive(Default)]
struct DeckContext<'a> {
    open_show: Option<(&'a str, &'a str)>,
    arena: Option<(&'a ResolumeLink, &'a Status)>,
}

fn deck_ui(
    ui: &mut egui::Ui,
    deck: &VisualsDeck,
    live: &VisualsLive,
    context: DeckContext<'_>,
) -> Option<VisualsAction> {
    let id = ui.make_persistent_id("visuals_deck");
    let rename_id = id.with("rename");
    let click_id = id.with("column_click");
    let picker_id = id.with("picker");
    let fx_id = id.with("fx");
    let ctx = ui.ctx().clone();
    let mut rename = ctx.data_mut(|data| data.get_temp::<Rename>(rename_id));
    let frame = ctx.cumulative_frame_nr();
    let mut column_click = ctx
        .data_mut(|data| data.get_temp::<ColumnClick>(click_id))
        .filter(|click| frame.saturating_sub(click.last_drawn_frame) <= 1);
    let picker = ctx.data_mut(|data| data.get_temp::<Picker>(picker_id));
    let mut fx = ctx.data_mut(|data| data.get_temp::<EffectTarget>(fx_id));
    if !ctx.is_loader_installed(ThumbnailLoader::ID) {
        ctx.add_image_loader(Arc::new(ThumbnailLoader::default()));
    }
    let picker_error = match &picker {
        Some(Picker::Error(error)) => Some(error.as_str()),
        _ => None,
    };
    let (mut action, pick_cell) = draw_deck(
        ui,
        deck,
        live,
        context,
        &mut rename,
        &mut column_click,
        picker_error,
        &mut fx,
    );
    if let Some(edit) = fx_window(&ctx, fx_id.with("window"), deck, &mut fx) {
        action = action.or(Some(edit));
    }
    ctx.data_mut(|data| match &fx {
        Some(target) => {
            data.insert_temp(fx_id, target.clone());
        }
        None => data.remove::<EffectTarget>(fx_id),
    });

    if let Some(cell) =
        pick_cell.filter(|_| !matches!(picker, Some(Picker::Open | Picker::Finished(..))))
    {
        open_file_picker(&ctx, picker_id, cell);
    }

    if rename.is_some()
        || matches!(
            action,
            Some(
                VisualsAction::ClearAll
                    | VisualsAction::ClearLayer(_)
                    | VisualsAction::TriggerClip(_)
            )
        )
    {
        column_click = None;
    }

    if let Some(pending) = &mut column_click {
        pending.last_drawn_frame = frame;
        let remaining = pending.trigger_at - ctx.input(|i| i.time);
        if remaining <= 0.0 && action.is_none() {
            if deck.columns.iter().any(|column| column.id == pending.id) {
                action = Some(VisualsAction::TriggerColumn(pending.id.clone()));
            }
            column_click = None;
        } else {
            ctx.request_repaint_after_secs(remaining.max(0.0) as f32);
        }
    }

    if let Some(edit) = &mut rename {
        let response = egui::Modal::new(rename_id.with("dialog")).show(&ctx, |ui| {
            ui.heading(format!("Rename {}", edit.target.kind()));
            let field = ui.add(egui::TextEdit::singleline(&mut edit.name).desired_width(230.0));
            if edit.focus {
                field.request_focus();
                edit.focus = false;
            }
            let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            ui.horizontal(|ui| {
                let valid = !edit.name.trim().is_empty();
                let save = ui.add_enabled(valid, egui::Button::new("Rename")).clicked();
                let cancel = ui.button("Cancel").clicked();
                (save || (valid && enter), cancel)
            })
            .inner
        });
        let (save, cancel) = response.inner;
        if save {
            action = Some(edit.target.clone().action(edit.name.trim().to_owned()));
            rename = None;
        } else if cancel || response.should_close() {
            rename = None;
        }
    }

    ctx.data_mut(|data| {
        if let Some(rename) = rename {
            data.insert_temp(rename_id, rename);
        } else {
            data.remove::<Rename>(rename_id);
        }
        if let Some(click) = column_click {
            data.insert_temp(click_id, click);
        } else {
            data.remove::<ColumnClick>(click_id);
        }
    });
    if let Some(Picker::Finished(cell, result)) = picker {
        if action.is_none() {
            ctx.data_mut(|data| {
                data.remove::<Picker>(picker_id);
                match result {
                    Ok(paths) => {
                        if deck.layer(&cell.layer_id).is_some()
                            && deck
                                .columns
                                .iter()
                                .any(|column| column.id == cell.column_id)
                        {
                            action = cell.add(paths);
                        }
                    }
                    Err(error) => {
                        data.insert_temp(picker_id, Picker::Error(error));
                    }
                }
            });
        }
        ctx.request_repaint();
    }
    action
}

#[allow(clippy::too_many_arguments)]
fn draw_deck(
    ui: &mut egui::Ui,
    deck: &VisualsDeck,
    live: &VisualsLive,
    context: DeckContext<'_>,
    rename: &mut Option<Rename>,
    column_click: &mut Option<ColumnClick>,
    picker_error: Option<&str>,
    fx: &mut Option<EffectTarget>,
) -> (Option<VisualsAction>, Option<Cell>) {
    let composition = context
        .arena
        .and_then(|(_, status)| online_composition(status));
    let width = ui.available_width();
    let column_width = ((width - LAYER_WIDTH - ADD_COLUMN_WIDTH - 5.0 * GAP)
        / deck.columns.len().clamp(3, 4) as f32)
        .clamp(116.0, 136.0);
    let cell_size = egui::vec2(column_width, column_width * 9.0 / 16.0);
    let mut pick_cell = None;
    let mut action = None;

    egui::ScrollArea::both()
        .id_salt("visuals_grid")
        .min_scrolled_height(0.0)
        .min_scrolled_width(0.0)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let origin = ui.cursor().min;
            let viewport = ui.clip_rect();
            let pinned_left = origin.x.max(viewport.left());

            let toolbar_rect = egui::Rect::from_min_max(
                egui::pos2(pinned_left, origin.y),
                egui::pos2(viewport.right(), viewport.bottom()),
            );
            let mut toolbar_ui = ui.new_child(egui::UiBuilder::new().max_rect(toolbar_rect));
            toolbar(
                &mut toolbar_ui,
                deck,
                live.is_active() || column_click.is_some(),
                context.open_show,
                &mut action,
            );
            tempo_bar(
                &mut toolbar_ui,
                deck,
                live,
                composition.is_some(),
                &mut action,
            );
            if deck.clips.is_empty() {
                toolbar_ui
                    .weak("Drop motion loops or images onto a cell. Click a column to start it.");
            }
            if let Some(error) = picker_error {
                toolbar_ui.weak(error);
            }
            let header_top = toolbar_ui.min_rect().bottom() + GAP;
            let left_header = egui::Rect::from_min_size(
                egui::pos2(pinned_left, header_top),
                egui::vec2(LAYER_WIDTH, HEADER_HEIGHT),
            );
            let mut layer_ui = ui.new_child(egui::UiBuilder::new().id_salt("layers"));
            if layer_ui.is_rect_visible(left_header)
                && layer_ui
                    .put(left_header, egui::Button::new("+ Layer"))
                    .clicked()
            {
                action = Some(VisualsAction::AddLayer);
            }

            let grid = CellGrid {
                origin: egui::pos2(
                    origin.x + LAYER_WIDTH + GAP,
                    header_top + HEADER_HEIGHT + GAP,
                ),
                size: cell_size,
                rows: deck.layers.len(),
                columns: deck.columns.len(),
            };
            // The layer controls scroll with their rows. Clip the cells at the fixed
            // left column so they never paint or accept drops behind those controls.
            let grid_clip = egui::Rect::from_min_max(
                egui::pos2(left_header.right() + GAP, viewport.top()),
                viewport.max,
            );
            let mut grid_ui = ui.new_child(egui::UiBuilder::new().id_salt("cells"));
            grid_ui.set_clip_rect(grid_clip);
            let os_files = super::plan_panel::files_hovering(grid_ui.ctx())
                || grid_ui.input(|i| !i.raw.dropped_files.is_empty());
            let file_target = os_files
                .then(|| file_drag_pointer(&grid_ui))
                .flatten()
                .filter(|&pos| grid_ui.ctx().layer_id_at(pos) == Some(grid_ui.layer_id()))
                .and_then(|pos| grid.cell_at(pos, grid_clip));
            for (column_index, column) in deck.columns.iter().enumerate() {
                let rect = grid.header_rect(column_index, header_top);
                if !grid_ui.is_rect_visible(rect) {
                    continue;
                }
                let response = grid_ui
                    .push_id(&column.id, |ui| {
                        ui.put(rect, egui::Button::new(column.name.as_str()).truncate())
                    })
                    .inner
                    .on_hover_text(format!(
                        "{}\nClick to start column · Double-click to rename · Right-click for more",
                        column.name
                    ));
                response.context_menu(|ui| {
                    if ui.button("Remove Column").clicked() {
                        action = Some(VisualsAction::RemoveColumn(column.id.clone()));
                        ui.close();
                    }
                });
                if response.double_clicked()
                    && column_click
                        .as_ref()
                        .is_some_and(|click| click.id == column.id)
                {
                    *column_click = None;
                    *rename = Some(Rename {
                        target: RenameTarget::Column(column.id.clone()),
                        name: column.name.clone(),
                        focus: true,
                    });
                } else if response.clicked_by(egui::PointerButton::Primary) {
                    // Wait out a possible second click before putting the column on air.
                    let now = grid_ui.input(|i| i.time);
                    let delay =
                        grid_ui.options(|options| options.input_options.max_double_click_delay);
                    let previous = column_click.replace(ColumnClick {
                        id: column.id.clone(),
                        trigger_at: now + delay,
                        last_drawn_frame: ui.ctx().cumulative_frame_nr(),
                    });
                    if let Some(previous) = previous {
                        action = Some(VisualsAction::TriggerColumn(previous.id));
                    }
                } else if response.clicked() {
                    action = Some(VisualsAction::TriggerColumn(column.id.clone()));
                }
            }
            let add_rect = egui::Rect::from_min_size(
                grid.header_rect(deck.columns.len(), header_top).min,
                egui::vec2(ADD_COLUMN_WIDTH, HEADER_HEIGHT),
            );
            if grid_ui.is_rect_visible(add_rect)
                && grid_ui
                    .put(add_rect, egui::Button::new("+"))
                    .on_hover_text("Add column")
                    .clicked()
            {
                action = Some(VisualsAction::AddColumn);
            }

            for (row, layer) in display_layers(deck).enumerate() {
                let layer_rect = egui::Rect::from_min_size(
                    egui::pos2(pinned_left, grid.rect(row, 0).top()),
                    egui::vec2(LAYER_WIDTH, cell_size.y),
                );
                if !ui.is_rect_visible(layer_rect) {
                    continue;
                }
                let playing = live.playing(&layer.id);
                layer_header(
                    &mut layer_ui,
                    layer_rect,
                    layer,
                    playing.is_some(),
                    &mut action,
                    rename,
                    fx,
                );
                for (column_index, column) in deck.columns.iter().enumerate() {
                    let rect = grid.rect(row, column_index);
                    if !grid_ui.is_rect_visible(rect) {
                        continue;
                    }
                    let cell = Cell {
                        layer_id: layer.id.clone(),
                        column_id: column.id.clone(),
                    };
                    let clip = deck.clip_at(&layer.id, &column.id);
                    let file_hover = file_target == Some((row, column_index));
                    if file_hover {
                        let paths = grid_ui.input(|i| {
                            i.raw
                                .dropped_files
                                .iter()
                                .map(|file| file.path())
                                .filter(|path| supports_media(path))
                                .map(Path::to_path_buf)
                                .collect()
                        });
                        if let Some(import) = cell.clone().add(paths) {
                            action = Some(import);
                        }
                    }
                    let state = CellState {
                        clip,
                        playing: clip.is_some_and(|clip| match &clip.arena {
                            None => playing == Some(clip.id.as_str()),
                            Some(reference) => composition.is_some_and(|composition| {
                                composition
                                    .layers
                                    .iter()
                                    .flat_map(|layer| &layer.clips)
                                    .any(|clip| clip.id == reference.id && clip.connected)
                            }),
                        }),
                        file_hover,
                    };
                    match clip_cell(&mut grid_ui, rect, &cell, state, context.arena) {
                        Some(CellIntent::Action(intent)) => action = Some(intent),
                        Some(CellIntent::Rename(clip)) => *rename = Some(clip),
                        Some(CellIntent::Pick) => pick_cell = Some(cell),
                        Some(CellIntent::Effects(clip_id)) => {
                            *fx = Some(EffectTarget::Clip(clip_id))
                        }
                        None => {}
                    }
                }
            }

            let content_bottom = if grid.rows == 0 {
                add_rect.bottom()
            } else {
                grid.rect(grid.rows - 1, 0).bottom()
            };
            ui.allocate_space(egui::pos2(add_rect.right(), content_bottom) - origin);
        });
    (action, pick_cell)
}

fn toolbar(
    ui: &mut egui::Ui,
    deck: &VisualsDeck,
    can_stop: bool,
    open_show: Option<(&str, &str)>,
    action: &mut Option<VisualsAction>,
) {
    ui.horizontal_wrapped(|ui| {
        if ui
            .add_enabled(can_stop, egui::Button::new("Stop All Visuals"))
            .clicked()
        {
            *action = Some(VisualsAction::ClearAll);
        }
        let mut hide = deck.override_slide_backgrounds;
        if ui
            .checkbox(&mut hide, "Hide slide backgrounds while visuals play")
            .changed()
        {
            *action = Some(VisualsAction::SetOverrideSlideBackgrounds(hide));
        }
        if let Some((show_id, show_name)) = open_show {
            let current = deck
                .song_columns
                .get(show_id)
                .and_then(|id| deck.columns.iter().find(|column| &column.id == id));
            let mut selected = current.map(|column| column.id.as_str());
            // Keep the label and dropdown together when the toolbar wraps.
            ui.horizontal(|ui| {
                let caption = format!("Song visual for ‘{show_name}’");
                ui.add_sized([166.0, 18.0], egui::Label::new(&caption).truncate())
                    .on_hover_text(caption);
                egui::ComboBox::from_id_salt("song_column")
                    .selected_text(current.map_or("None", |column| &column.name))
                    .width(98.0)
                    .truncate()
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut selected, None, "None");
                        for column in &deck.columns {
                            ui.selectable_value(
                                &mut selected,
                                Some(column.id.as_str()),
                                &column.name,
                            );
                        }
                    });
            });
            if selected != current.map(|column| column.id.as_str()) {
                *action = Some(VisualsAction::SetSongColumn {
                    show_id: show_id.to_owned(),
                    column_id: selected.map(str::to_owned),
                });
            }
        }
    });
}

/// BPM, tap, nudge and resync, with a light for each beat of the bar.
fn tempo_bar(
    ui: &mut egui::Ui,
    deck: &VisualsDeck,
    live: &VisualsLive,
    arena_online: bool,
    action: &mut Option<VisualsAction>,
) {
    ui.horizontal_wrapped(|ui| {
        ui.label(egui::RichText::new("Tempo").color(theme::TEXT_SECONDARY));
        let mut bpm = deck.tempo.bpm;
        let response = ui
            .add(
                egui::DragValue::new(&mut bpm)
                    .range(canticle_model::Tempo::MIN_BPM..=canticle_model::Tempo::MAX_BPM)
                    .speed(0.1)
                    .fixed_decimals(1)
                    .suffix(" BPM"),
            )
            .on_hover_text("Deck tempo for beat fades, pulses, strobes and auto-advance");
        if let Some(bpm_action) = bpm_action(
            bpm,
            response.changed(),
            response.dragged() || response.has_focus(),
            response.drag_stopped() || response.lost_focus(),
        ) {
            *action = Some(bpm_action);
        }
        let fine = ui.input(|i| i.modifiers.shift);
        let step = if fine { 0.1 } else { 1.0 };
        for (label, delta, hint) in [
            ("−", -step, "Slow down by 1 BPM (Shift: 0.1)"),
            ("+", step, "Speed up by 1 BPM (Shift: 0.1)"),
        ] {
            if ui.button(label).on_hover_text(hint).clicked() {
                *action = Some(VisualsAction::SetBpm(stepped_bpm(deck.tempo.bpm, delta)));
            }
        }
        for (label, factor, hint) in [
            ("½×", 0.5, "Half time: halve the tempo"),
            ("2×", 2.0, "Double time: double the tempo"),
        ] {
            if ui
                .add_enabled(
                    scaled_bpm(deck.tempo.bpm, factor).is_some(),
                    egui::Button::new(label),
                )
                .on_hover_text(hint)
                .clicked()
            {
                *action = Some(VisualsAction::ScaleBpm(factor));
            }
        }
        if ui
            .add(egui::Button::new("Tap").min_size(egui::vec2(44.0, 0.0)))
            .on_hover_text("Tap on the beat to set the tempo")
            .clicked()
        {
            *action = Some(VisualsAction::TapTempo);
        }
        let now = Instant::now();
        let beats = deck.tempo.beats_per_bar();
        let (current, phase) = bar_position(live.clock.beat_at(now), beats);
        // Beat phase: a bar that fills across each beat, brighter on the downbeat.
        let (filled, until_step) = phase_step(phase);
        let (rect, _) = ui.allocate_exact_size(egui::vec2(28.0, 18.0), egui::Sense::hover());
        let indicator_visible = ui.is_rect_visible(rect);
        let track = egui::Rect::from_center_size(rect.center(), egui::vec2(28.0, 6.0));
        ui.painter().rect_filled(track, 3.0, theme::FILL_STRONG);
        let mut fill = track;
        fill.set_width(track.width() * filled);
        let fill_color = if current == 0 {
            theme::TEXT_PRIMARY
        } else {
            theme::ACCENT
        };
        ui.painter().rect_filled(fill, 3.0, fill_color);
        if ui
            .button("‹")
            .on_hover_text("Nudge the beat later")
            .clicked()
        {
            *action = Some(VisualsAction::NudgeTempo(false));
        }
        if ui
            .button("›")
            .on_hover_text("Nudge the beat earlier")
            .clicked()
        {
            *action = Some(VisualsAction::NudgeTempo(true));
        }
        if ui
            .button("Resync")
            .on_hover_text("Start a new bar now")
            .clicked()
        {
            *action = Some(VisualsAction::ResyncTempo);
        }
        let (rect, _) = ui.allocate_exact_size(
            egui::vec2(beats as f32 * 12.0 + 4.0, 18.0),
            egui::Sense::hover(),
        );
        for beat in 0..beats {
            let center = egui::pos2(rect.left() + 8.0 + beat as f32 * 12.0, rect.center().y);
            let lit = beat == current && phase < 0.25;
            let fill = match (lit, beat == 0) {
                (true, true) => theme::TEXT_PRIMARY,
                (true, false) => theme::ACCENT,
                (false, _) => theme::FILL_STRONG,
            };
            ui.painter()
                .circle_filled(center, if beat == 0 { 4.0 } else { 3.0 }, fill);
        }
        // Repaint when the phase bar steps (which covers the beat lights too), and only
        // while it is on screen.
        if indicator_visible {
            let seconds_per_beat = f64::from(deck.tempo.seconds_per_beat());
            let until = f64::from(until_step) * seconds_per_beat;
            ui.ctx()
                .request_repaint_after(Duration::from_secs_f64(until.max(0.005)));
        }
        let mut per_bar = beats;
        if ui
            .add(
                egui::DragValue::new(&mut per_bar)
                    .range(1..=16)
                    .suffix("/bar"),
            )
            .on_hover_text("Beats per bar")
            .changed()
        {
            *action = Some(VisualsAction::SetBeatsPerBar(per_bar));
        }
        if arena_online {
            ui.label(egui::RichText::new("Arena follows").color(theme::TEXT_TERTIARY))
                .on_hover_text("Tempo, taps, nudges and resyncs are sent to Resolume Arena");
        }
    });
}

/// While the BPM field is being dragged or typed in, follow it live without saving or
/// telling Arena on every frame; commit once the drag ends or the field loses focus.
fn bpm_action(bpm: f32, changed: bool, editing: bool, finished: bool) -> Option<VisualsAction> {
    if finished {
        Some(VisualsAction::SetBpm(bpm))
    } else if changed && editing {
        Some(VisualsAction::DragBpm(bpm))
    } else if changed {
        Some(VisualsAction::SetBpm(bpm))
    } else {
        None
    }
}

/// The floating effects window for a layer or a clip.
fn fx_window(
    ctx: &egui::Context,
    id: egui::Id,
    deck: &VisualsDeck,
    target: &mut Option<EffectTarget>,
) -> Option<VisualsAction> {
    let (title, layer, clip) = match target.as_ref()? {
        EffectTarget::Layer(id) => match deck.layer(id) {
            Some(layer) => (format!("{} · Layer FX", layer.name), Some(layer), None),
            None => {
                *target = None;
                return None;
            }
        },
        EffectTarget::Clip(id) => match deck.clip(id) {
            Some(clip) => (format!("{} · Clip FX", clip.name), None, Some(clip)),
            None => {
                *target = None;
                return None;
            }
        },
    };
    let effect_target = target.clone()?;
    let room = effects_room(deck, &effect_target);
    let effects: &[VisualEffect] = match (layer, clip) {
        (Some(layer), _) => &layer.effects,
        (_, Some(clip)) => &clip.effects,
        _ => &[],
    };
    let name_id = id.with("preset_name");
    let mut preset_name = ctx
        .data_mut(|data| data.get_temp::<String>(name_id))
        .unwrap_or_default();
    let mut open = true;
    let mut action = None;
    egui::Window::new(title)
        .id(id)
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .default_width(300.0)
        .pivot(egui::Align2::CENTER_CENTER)
        .default_pos(ctx.content_rect().center())
        .show(ctx, |ui| {
            ui.spacing_mut().slider_width = 150.0;
            egui::ScrollArea::vertical()
                .max_height(ctx.content_rect().height() * 0.7)
                .show(ui, |ui| {
                    if let Some(layer) = layer {
                        layer_tempo_settings(ui, layer, &mut action);
                        ui.separator();
                    }
                    if clip.is_some() {
                        ui.label(
                            egui::RichText::new("Applied before the layer's effects.")
                                .color(theme::TEXT_SECONDARY),
                        );
                    }
                    if let Some(edited) = effects_editor(ui, effects, room, deck.tempo) {
                        action = Some(match &effect_target {
                            EffectTarget::Layer(id) => {
                                VisualsAction::SetLayerEffects(id.clone(), edited)
                            }
                            EffectTarget::Clip(id) => {
                                VisualsAction::SetClipEffects(id.clone(), edited)
                            }
                        });
                    }
                    ui.separator();
                    if let Some(edit) =
                        presets_editor(ui, deck, &effect_target, effects, room, &mut preset_name)
                    {
                        action = Some(edit);
                    }
                });
        });
    ctx.data_mut(|data| data.insert_temp(name_id, preset_name));
    if !open {
        *target = None;
    }
    action
}

/// Save the stack being edited as a named preset, or apply, or delete, a saved one.
fn presets_editor(
    ui: &mut egui::Ui,
    deck: &VisualsDeck,
    target: &EffectTarget,
    effects: &[VisualEffect],
    room: usize,
    name: &mut String,
) -> Option<VisualsAction> {
    section(ui, "Presets");
    let mut action = None;
    if deck.effect_presets.is_empty() {
        ui.label(
            egui::RichText::new("Save this stack to reuse it on any layer or clip.")
                .color(theme::TEXT_TERTIARY),
        );
    }
    for preset in &deck.effect_presets {
        ui.push_id(&preset.id, |ui| {
            ui.horizontal(|ui| {
                let count = preset.effects.len();
                let fits = count <= room;
                let apply = ui
                    .add_enabled(fits, egui::Button::new("Apply").small())
                    .on_hover_text("Replace these effects with the preset's")
                    .on_disabled_hover_text(format!(
                        "{count} effects won't fit: a clip and its layer can have \
                         {MAX_EFFECTS} between them"
                    ));
                if apply.clicked() {
                    action = Some(VisualsAction::ApplyEffectPreset {
                        preset_id: preset.id.clone(),
                        target: target.clone(),
                    });
                }
                ui.label(&preset.name);
                ui.label(
                    egui::RichText::new(match count {
                        1 => "1 effect".to_owned(),
                        n => format!("{n} effects"),
                    })
                    .color(theme::TEXT_TERTIARY),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .small_button("×")
                        .on_hover_text("Delete preset")
                        .clicked()
                    {
                        action = Some(VisualsAction::DeleteEffectPreset(preset.id.clone()));
                    }
                });
            });
        });
    }
    ui.horizontal(|ui| {
        let field = ui.add(
            egui::TextEdit::singleline(name)
                .hint_text("Preset name")
                .desired_width(150.0),
        );
        let trimmed = name.trim();
        let replaces = deck.effect_preset_named(trimmed).is_some();
        let can_save = !trimmed.is_empty() && !effects.is_empty();
        let label = if replaces { "Replace" } else { "Save" };
        let save = ui
            .add_enabled(can_save, egui::Button::new(label))
            .on_hover_text("Save these effects, with their settings, as a preset")
            .on_disabled_hover_text("Add an effect and type a name to save a preset");
        let entered = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        if can_save && (save.clicked() || entered) {
            action = Some(VisualsAction::SaveEffectPreset {
                name: trimmed.to_owned(),
                effects: effects.to_vec(),
            });
            name.clear();
        }
    });
    action
}

fn section(ui: &mut egui::Ui, title: &str) {
    ui.label(
        egui::RichText::new(title)
            .strong()
            .color(theme::TEXT_SECONDARY),
    );
}

fn layer_tempo_settings(
    ui: &mut egui::Ui,
    layer: &VisualLayer,
    action: &mut Option<VisualsAction>,
) {
    section(ui, "Crossfade");
    ui.horizontal(|ui| {
        let mut in_beats = layer.fade_beats.is_some();
        let seconds = ui.selectable_value(&mut in_beats, false, "Seconds");
        let beats = ui.selectable_value(&mut in_beats, true, "Beats");
        if seconds.changed() || beats.changed() {
            let value = in_beats.then_some(2.0);
            *action = Some(VisualsAction::SetFadeBeats(layer.id.clone(), value));
        }
        if let Some(mut value) = layer.fade_beats {
            if ui
                .add(
                    egui::DragValue::new(&mut value)
                        .range(0.0..=64.0)
                        .speed(0.05)
                        .suffix(" beats"),
                )
                .changed()
            {
                *action = Some(VisualsAction::SetFadeBeats(layer.id.clone(), Some(value)));
            }
        } else {
            let mut value = f64::from(layer.fade_ms.min(10_000)) / 1000.0;
            if ui
                .add(
                    egui::DragValue::new(&mut value)
                        .range(0.0..=10.0)
                        .speed(0.02)
                        .suffix(" s"),
                )
                .changed()
            {
                *action = Some(VisualsAction::SetFade(
                    layer.id.clone(),
                    (value * 1000.0).round() as u32,
                ));
            }
        }
    });
    section(ui, "Opacity pulse");
    let mut lfo = layer.opacity_lfo;
    if lfo_editor(ui, &mut lfo, "Pulse opacity with the tempo") {
        *action = Some(VisualsAction::SetOpacityLfo(layer.id.clone(), lfo));
    }
    section(ui, "Auto-advance");
    ui.horizontal(|ui| {
        let mut bars = layer.advance_bars;
        ui.label("Next clip every");
        if ui
            .add(
                egui::DragValue::new(&mut bars)
                    .range(0..=64)
                    .custom_formatter(|bars, _| {
                        if bars == 0.0 {
                            "Off".into()
                        } else {
                            format!("{bars} bars")
                        }
                    }),
            )
            .on_hover_text("Move to this layer's next clip on the bar (0 = off)")
            .changed()
        {
            *action = Some(VisualsAction::SetAdvanceBars(layer.id.clone(), bars));
        }
    });
}

/// Returns true when `lfo` changed.
fn lfo_editor(ui: &mut egui::Ui, lfo: &mut Option<Lfo>, label: &str) -> bool {
    let mut changed = false;
    let mut on = lfo.is_some();
    if ui.checkbox(&mut on, label).changed() {
        *lfo = on.then(Lfo::default);
        changed = true;
    }
    if let Some(value) = lfo {
        ui.horizontal(|ui| {
            ui.add_space(18.0);
            egui::ComboBox::from_id_salt("lfo_shape")
                .width(70.0)
                .selected_text(value.shape.label())
                .show_ui(ui, |ui| {
                    for shape in LfoShape::ALL {
                        changed |= ui
                            .selectable_value(&mut value.shape, shape, shape.label())
                            .changed();
                    }
                });
            changed |= ui
                .add(
                    egui::DragValue::new(&mut value.beats)
                        .range(Lfo::MIN_BEATS..=Lfo::MAX_BEATS)
                        .speed(0.05)
                        .suffix(" beats"),
                )
                .on_hover_text("Length of one cycle")
                .changed();
            let mut depth = value.depth * 100.0;
            if ui
                .add(
                    egui::DragValue::new(&mut depth)
                        .range(0.0..=100.0)
                        .suffix("% depth"),
                )
                .changed()
            {
                value.depth = depth / 100.0;
                changed = true;
            }
        });
    }
    changed
}

/// Edits an effect stack of at most `room` effects; returns the new stack when anything
/// changed.
fn effects_editor(
    ui: &mut egui::Ui,
    effects: &[VisualEffect],
    room: usize,
    tempo: Tempo,
) -> Option<Vec<VisualEffect>> {
    section(ui, "Effects");
    let mut edited = effects.to_vec();
    let mut changed = false;
    let mut remove = None;
    let mut swap = None;
    let count = edited.len();
    if count == 0 {
        ui.label(egui::RichText::new("No effects yet.").color(theme::TEXT_TERTIARY));
    }
    for (index, effect) in edited.iter_mut().enumerate() {
        ui.push_id(index, |ui| {
            egui::Frame::new()
                .fill(theme::PRIMARY_DARKEST)
                .corner_radius(6.0)
                .inner_margin(egui::Margin::symmetric(8, 6))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        changed |= ui.checkbox(&mut effect.enabled, "").changed();
                        ui.strong(effect.kind.label());
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("×").on_hover_text("Remove").clicked() {
                                remove = Some(index);
                            }
                            if ui
                                .add_enabled(index + 1 < count, egui::Button::new("↓").small())
                                .on_hover_text("Apply later")
                                .clicked()
                            {
                                swap = Some(index);
                            }
                            if ui
                                .add_enabled(index > 0, egui::Button::new("↑").small())
                                .on_hover_text("Apply earlier")
                                .clicked()
                            {
                                swap = Some(index - 1);
                            }
                        });
                    });
                    ui.add_enabled_ui(effect.enabled, |ui| {
                        let mut amount = effect.amount * 100.0;
                        if ui
                            .add(
                                egui::Slider::new(&mut amount, 0.0..=100.0)
                                    .integer()
                                    .suffix("%")
                                    .text("Amount"),
                            )
                            .changed()
                        {
                            effect.amount = amount / 100.0;
                            changed = true;
                        }
                        changed |= effect_parameters(ui, &mut effect.kind);
                        if let EffectKind::Strobe { beats, .. } = effect.kind {
                            let rate = strobe_flashes_per_second(tempo, beats);
                            if rate > SAFE_FLASHES_PER_SECOND {
                                ui.label(
                                    egui::RichText::new(format!(
                                        "⚠ {rate:.1} flashes a second. Flashing faster than \
                                         3 a second can trigger seizures in people with \
                                         photosensitive epilepsy."
                                    ))
                                    .color(theme::SYS_ORANGE),
                                );
                            }
                        }
                        changed |= lfo_editor(ui, &mut effect.lfo, "Pulse amount with the tempo");
                    });
                });
        });
        ui.add_space(4.0);
    }
    if let Some(index) = remove {
        edited.remove(index);
        changed = true;
    }
    if let Some(index) = swap {
        edited.swap(index, index + 1);
        changed = true;
    }
    let full = edited.len() >= room;
    ui.add_enabled_ui(!full, |ui| {
        ui.menu_button("+ Add Effect", |ui| {
            for kind in EffectKind::all() {
                if ui.button(kind.label()).clicked() {
                    edited.push(VisualEffect::new(kind));
                    changed = true;
                    ui.close();
                }
            }
        });
    });
    if full {
        ui.label(
            egui::RichText::new(format!(
                "A clip and its layer can have {MAX_EFFECTS} effects between them."
            ))
            .color(theme::TEXT_SECONDARY),
        );
    }
    changed.then_some(edited)
}

fn effect_parameters(ui: &mut egui::Ui, kind: &mut EffectKind) -> bool {
    let mut changed = false;
    let mut percent =
        |ui: &mut egui::Ui, value: &mut f32, range: std::ops::RangeInclusive<f32>, label: &str| {
            let mut shown = *value * 100.0;
            if ui
                .add(
                    egui::Slider::new(&mut shown, range)
                        .integer()
                        .suffix("%")
                        .text(label),
                )
                .changed()
            {
                *value = shown / 100.0;
                changed = true;
            }
        };
    match kind {
        EffectKind::Adjust {
            brightness,
            contrast,
            saturation,
        } => {
            percent(ui, brightness, -100.0..=100.0, "Brightness");
            percent(ui, contrast, 0.0..=200.0, "Contrast");
            percent(ui, saturation, 0.0..=200.0, "Saturation");
        }
        EffectKind::Hue { degrees } => {
            changed |= ui
                .add(
                    egui::Slider::new(degrees, -180.0..=180.0)
                        .integer()
                        .suffix("°")
                        .text("Shift"),
                )
                .changed();
        }
        EffectKind::Tint { color } => {
            ui.horizontal(|ui| {
                changed |= ui.color_edit_button_srgb(color).changed();
                ui.label("Colour");
            });
        }
        EffectKind::Blur { radius } => {
            changed |= ui
                .add(
                    egui::Slider::new(radius, 0.0..=5.0)
                        .fixed_decimals(1)
                        .suffix("%")
                        .text("Radius"),
                )
                .changed();
        }
        EffectKind::Strobe { beats, color } => {
            ui.horizontal(|ui| {
                ui.label("Flash every");
                changed |= ui
                    .add(
                        egui::DragValue::new(beats)
                            .range(EffectKind::MIN_STROBE_BEATS..=EffectKind::MAX_STROBE_BEATS)
                            .speed(0.05)
                            .suffix(" beats"),
                    )
                    .changed();
                changed |= ui.color_edit_button_srgb(color).changed();
            });
        }
        EffectKind::Unknown => {
            ui.weak("Made by a newer version of Canticle. It is kept, but not shown here.");
        }
    }
    changed
}

fn display_layers(deck: &VisualsDeck) -> impl Iterator<Item = &VisualLayer> {
    deck.layers.iter().rev()
}

#[derive(Clone, Copy)]
struct CellGrid {
    origin: egui::Pos2,
    size: egui::Vec2,
    rows: usize,
    columns: usize,
}

impl CellGrid {
    fn rect(self, row: usize, column: usize) -> egui::Rect {
        egui::Rect::from_min_size(
            self.origin
                + egui::vec2(
                    column as f32 * (self.size.x + GAP),
                    row as f32 * (self.size.y + GAP),
                ),
            self.size,
        )
    }

    fn header_rect(self, column: usize, top: f32) -> egui::Rect {
        egui::Rect::from_min_size(
            egui::pos2(self.rect(0, column).left(), top),
            egui::vec2(self.size.x, HEADER_HEIGHT),
        )
    }

    fn cell_at(self, pointer: egui::Pos2, visible: egui::Rect) -> Option<(usize, usize)> {
        if !visible.contains(pointer) || pointer.x < self.origin.x || pointer.y < self.origin.y {
            return None;
        }
        let offset = pointer - self.origin;
        let column = (offset.x / (self.size.x + GAP)) as usize;
        let row = (offset.y / (self.size.y + GAP)) as usize;
        let rect = self.rect(row, column);
        (row < self.rows
            && column < self.columns
            && pointer.x < rect.right()
            && pointer.y < rect.bottom())
        .then_some((row, column))
    }
}

fn layer_header(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    layer: &VisualLayer,
    playing: bool,
    action: &mut Option<VisualsAction>,
    rename: &mut Option<Rename>,
    fx: &mut Option<EffectTarget>,
) {
    ui.painter().rect_filled(rect, 4.0, theme::PRIMARY_DARKEST);
    let mut ui = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(("layer", &layer.id))
            .max_rect(rect.shrink2(egui::vec2(6.0, 3.0))),
    );
    ui.spacing_mut().interact_size.y = 18.0;
    ui.spacing_mut().item_spacing = egui::vec2(5.0, 2.0);
    ui.spacing_mut().slider_width = LAYER_WIDTH - 62.0;
    ui.horizontal(|ui| {
        let name = egui::Label::new(egui::RichText::new(&layer.name).strong())
            .truncate()
            .sense(egui::Sense::click());
        let name_response = ui
            .add_sized([LAYER_WIDTH - 66.0, 18.0], name)
            .on_hover_text(format!(
                "{}\nDouble-click to rename · Right-click for more",
                layer.name
            ));
        name_response.context_menu(|ui| {
            if ui.button("Remove Layer").clicked() {
                *action = Some(VisualsAction::RemoveLayer(layer.id.clone()));
                ui.close();
            }
        });
        if name_response.double_clicked() {
            *rename = Some(Rename {
                target: RenameTarget::Layer(layer.id.clone()),
                name: layer.name.clone(),
                focus: true,
            });
        }
        let active = layer.effects.iter().any(|effect| effect.enabled)
            || layer.opacity_lfo.is_some()
            || layer.advance_bars > 0;
        let editing = *fx == Some(EffectTarget::Layer(layer.id.clone()));
        let label = egui::RichText::new("FX").size(11.0).color(if active {
            theme::TEXT_PRIMARY
        } else {
            theme::TEXT_SECONDARY
        });
        if ui
            .add(
                egui::Button::new(label)
                    .selected(editing)
                    .min_size(egui::vec2(24.0, 18.0)),
            )
            .on_hover_text("Effects, tempo pulse and auto-advance")
            .clicked()
        {
            *fx = (!editing).then(|| EffectTarget::Layer(layer.id.clone()));
        }
        if ui
            .add_enabled(
                playing,
                egui::Button::new("×").min_size(egui::vec2(18.0, 18.0)),
            )
            .on_hover_text("Clear layer")
            .clicked()
        {
            *action = Some(VisualsAction::ClearLayer(layer.id.clone()));
        }
    });
    let mut opacity = layer.opacity.clamp(0.0, 1.0) * 100.0;
    if ui
        .add(
            egui::Slider::new(&mut opacity, 0.0..=100.0)
                .integer()
                .suffix("%"),
        )
        .on_hover_text("Layer opacity")
        .changed()
    {
        *action = Some(VisualsAction::SetOpacity(layer.id.clone(), opacity / 100.0));
    }
    ui.horizontal(|ui| {
        let mut blend = layer.blend;
        egui::ComboBox::from_id_salt("blend")
            .width(78.0)
            .selected_text(blend.label())
            .show_ui(ui, |ui| {
                for mode in BlendMode::ALL {
                    ui.selectable_value(&mut blend, mode, mode.label());
                }
            })
            .response
            .on_hover_text("Blend mode");
        if blend != layer.blend {
            *action = Some(VisualsAction::SetBlend(layer.id.clone(), blend));
        }
        if let Some(beats) = layer.fade_beats {
            let mut beats = beats;
            if ui
                .add_sized(
                    [58.0, 18.0],
                    egui::DragValue::new(&mut beats)
                        .range(0.0..=64.0)
                        .speed(0.05)
                        .max_decimals(2)
                        .suffix(" bt"),
                )
                .on_hover_text("Crossfade length in beats (set seconds in FX)")
                .changed()
            {
                *action = Some(VisualsAction::SetFadeBeats(layer.id.clone(), Some(beats)));
            }
            return;
        }
        let mut fade = f64::from(layer.fade_ms.min(10_000)) / 1000.0;
        if ui
            .add_sized(
                [58.0, 18.0],
                egui::DragValue::new(&mut fade)
                    .range(0.0..=10.0)
                    .speed(0.02)
                    .max_decimals(3)
                    .suffix(" s"),
            )
            .on_hover_text("Crossfade time (set beats in FX)")
            .changed()
        {
            *action = Some(VisualsAction::SetFade(
                layer.id.clone(),
                (fade * 1000.0).round() as u32,
            ));
        }
    });
}

struct CellState<'a> {
    clip: Option<&'a VisualClip>,
    playing: bool,
    file_hover: bool,
}

enum CellIntent {
    Action(VisualsAction),
    Rename(Rename),
    Pick,
    Effects(String),
}

fn clip_cell(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    cell: &Cell,
    state: CellState<'_>,
    arena: Option<(&ResolumeLink, &Status)>,
) -> Option<CellIntent> {
    let CellState {
        clip,
        playing,
        file_hover,
    } = state;
    let sense = if clip.is_some() {
        egui::Sense::click_and_drag()
    } else {
        egui::Sense::click()
    };
    let response = ui.interact(
        rect,
        ui.make_persistent_id((&cell.layer_id, &cell.column_id)),
        sense,
    );
    let invalid_drop = |drag: &ClipDrag| clip.is_some_and(|clip| clip.id == drag.0);
    if let Some(clip) = clip.filter(|_| response.drag_started()) {
        response.dnd_set_drag_payload(ClipDrag(clip.id.clone()));
    }
    let drop_hover = file_hover
        || response
            .dnd_hover_payload::<ClipDrag>()
            .is_some_and(|drag| !invalid_drop(&drag));
    let fill = if drop_hover {
        theme::SELECTION
    } else if response.hovered() {
        theme::PRIMARY_LIGHTER
    } else {
        theme::FIELD_BG
    };
    ui.painter().rect_filled(rect, 4.0, fill);

    if let Some(clip) = clip {
        let name_band = egui::Rect::from_min_max(
            egui::pos2(rect.left() + 1.0, rect.bottom() - 18.0),
            rect.right_bottom() - egui::vec2(1.0, 1.0),
        );
        if let Some(reference) = &clip.arena {
            let image_rect =
                egui::Rect::from_min_max(rect.min, egui::pos2(rect.right(), name_band.top()));
            if let Some((link, status)) = arena {
                link.paint_thumbnail(ui, image_rect.shrink(2.0), status, reference.id);
            }
            let badge = egui::Rect::from_min_size(
                egui::pos2(rect.right() - 43.0, rect.top() + 5.0),
                egui::vec2(38.0, 16.0),
            );
            ui.painter().rect_filled(badge, 3.0, theme::PRIMARY_DARKEST);
            ui.painter().text(
                badge.center(),
                egui::Align2::CENTER_CENTER,
                "Arena",
                egui::FontId::proportional(10.0),
                theme::TEXT_PRIMARY,
            );
        } else {
            paint_thumbnail(ui, rect.shrink(1.0), clip);
        }
        if clip.effects.iter().any(|effect| effect.enabled) {
            let badge = egui::Rect::from_min_size(
                egui::pos2(rect.right() - 27.0, name_band.top() - 19.0),
                egui::vec2(22.0, 15.0),
            );
            ui.painter().rect_filled(badge, 3.0, theme::PRIMARY_DARKEST);
            ui.painter().text(
                badge.center(),
                egui::Align2::CENTER_CENTER,
                "FX",
                egui::FontId::proportional(9.5),
                theme::TEXT_PRIMARY,
            );
        }
        ui.painter()
            .rect_filled(name_band, 2.0, theme::PRIMARY_DARKEST);
        let mut label = egui::text::LayoutJob::simple_singleline(
            clip.name.clone(),
            egui::FontId::proportional(11.0),
            theme::TEXT_PRIMARY,
        );
        label.wrap = egui::text::TextWrapping::truncate_at_width(name_band.width() - 12.0);
        let galley = ui.painter().layout_job(label);
        ui.painter().galley(
            name_band.left_center() + egui::vec2(6.0, -galley.size().y * 0.5),
            galley,
            theme::TEXT_PRIMARY,
        );
        if playing {
            let marker =
                egui::Rect::from_min_size(rect.min + egui::vec2(5.0, 5.0), egui::vec2(18.0, 16.0));
            ui.painter()
                .rect_filled(marker, 3.0, theme::PRIMARY_DARKEST);
            egui::Image::new(egui::include_image!("../assets/icons/fs_play.svg"))
                .tint(theme::SYS_GREEN)
                .paint_at(ui, marker.shrink(2.0));
        }
    } else {
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            "+",
            egui::FontId::proportional(18.0),
            theme::TEXT_SECONDARY.gamma_multiply(0.65),
        );
    }

    let stroke = if playing {
        egui::Stroke::new(2.0, theme::SYS_GREEN)
    } else if drop_hover || response.has_focus() {
        egui::Stroke::new(2.0, theme::ACCENT)
    } else if response.hovered() {
        egui::Stroke::new(1.0, theme::TEXT_SECONDARY)
    } else {
        egui::Stroke::new(1.0, theme::PRIMARY_LIGHTER)
    };
    ui.painter()
        .rect_stroke(rect, 4.0, stroke, egui::StrokeKind::Inside);
    if playing && drop_hover {
        ui.painter().rect_stroke(
            rect.shrink(3.0),
            2.0,
            egui::Stroke::new(1.0, theme::ACCENT),
            egui::StrokeKind::Inside,
        );
    }

    let dropped = drop_hover
        .then(|| response.dnd_release_payload::<ClipDrag>())
        .flatten();
    if let Some(drag) = dropped.filter(|drag| !invalid_drop(drag)) {
        return Some(CellIntent::Action(VisualsAction::MoveClip {
            clip_id: drag.0.clone(),
            layer_id: cell.layer_id.clone(),
            column_id: cell.column_id.clone(),
        }));
    }
    let mut intent = None;
    let composition = arena.and_then(|(_, status)| online_composition(status));
    response.context_menu(|ui| {
        if let Some(clip) = clip {
            if ui.button("Rename").clicked() {
                intent = Some(CellIntent::Rename(Rename {
                    target: RenameTarget::Clip(clip.id.clone()),
                    name: clip.name.clone(),
                    focus: true,
                }));
                ui.close();
            }
            if clip.arena.is_none() && ui.button("Clip Effects…").clicked() {
                intent = Some(CellIntent::Effects(clip.id.clone()));
                ui.close();
            }
            if ui.button("Remove").clicked() {
                intent = Some(CellIntent::Action(VisualsAction::RemoveClip(
                    clip.id.clone(),
                )));
                ui.close();
            }
        } else if ui.button("Add Images or Videos…").clicked() {
            intent = Some(CellIntent::Pick);
            ui.close();
        }
        if let Some(composition) = composition {
            ui.menu_button("Use Arena Clip…", |ui| {
                for layer in composition.layers.iter().rev() {
                    if !layer.clips.iter().any(|clip| clip.has_media) {
                        continue;
                    }
                    ui.push_id(layer.id, |ui| {
                        ui.menu_button(&layer.name, |ui| {
                            egui::ScrollArea::vertical()
                                .max_height(240.0)
                                .show(ui, |ui| {
                                    for clip in layer.clips.iter().filter(|clip| clip.has_media) {
                                        if ui.button(&clip.name).clicked() {
                                            intent = Some(CellIntent::Action(
                                                VisualsAction::SetArenaClip {
                                                    layer_id: cell.layer_id.clone(),
                                                    column_id: cell.column_id.clone(),
                                                    clip: ArenaRef {
                                                        id: clip.id,
                                                        name: clip.name.clone(),
                                                    },
                                                },
                                            ));
                                            ui.close_kind(egui::UiKind::Menu);
                                        }
                                    }
                                });
                        });
                    });
                }
            });
        }
    });
    if let Some(clip) = clip {
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), &clip.name)
        });
        if response.on_hover_text(&clip.name).clicked() {
            return Some(CellIntent::Action(VisualsAction::TriggerClip(
                clip.id.clone(),
            )));
        }
    } else {
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), "Add media to cell")
        });
        if response.on_hover_text("Add images or videos").clicked() {
            return Some(CellIntent::Pick);
        }
    }
    intent
}

fn file_drag_pointer(ui: &egui::Ui) -> Option<egui::Pos2> {
    #[cfg(target_os = "macos")]
    if let Some(pointer) = macos_file_drag_pointer(ui) {
        // Winit reports file hover and drop on macOS, but does not send mouse
        // movement during a Finder drag. Refresh the target until the drag ends.
        ui.ctx().request_repaint_after(Duration::from_millis(33));
        return Some(pointer);
    }
    ui.input(|i| i.pointer.hover_pos())
}

#[cfg(target_os = "macos")]
fn macos_file_drag_pointer(ui: &egui::Ui) -> Option<egui::Pos2> {
    use std::ffi::c_void;

    #[repr(C)]
    struct CGPoint {
        x: f64,
        y: f64,
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGEventCreate(source: *const c_void) -> *const c_void;
        fn CGEventGetLocation(event: *const c_void) -> CGPoint;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFRelease(object: *const c_void);
    }

    let (window, native_scale) = ui.input(|i| {
        let viewport = i.viewport();
        Some((viewport.inner_rect?, viewport.native_pixels_per_point?))
    })?;
    // A null source uses the current system state. Release the event after reading it.
    let pointer = unsafe {
        let event = CGEventCreate(std::ptr::null());
        if event.is_null() {
            return None;
        }
        let location = CGEventGetLocation(event);
        CFRelease(event);
        location
    };
    // Core Graphics and winit use top-left desktop coordinates on macOS. Account
    // for egui zoom, since the viewport rect is already measured in egui points.
    let scale = native_scale / ui.pixels_per_point();
    Some(egui::pos2(
        pointer.x as f32 * scale - window.left(),
        pointer.y as f32 * scale - window.top(),
    ))
}

fn supports_media(path: &Path) -> bool {
    is_video_path(&path.to_string_lossy()) || is_raster_path(path)
}

fn is_raster_path(path: &Path) -> bool {
    path.extension()
        .and_then(image::ImageFormat::from_extension)
        .is_some_and(|format| format.reading_enabled())
}

fn open_file_picker(ctx: &egui::Context, id: egui::Id, cell: Cell) {
    ctx.data_mut(|data| data.insert_temp(id, Picker::Open));
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let result = pick_visual_paths().map_err(|error| error.to_string());
        ctx.data_mut(|data| data.insert_temp(id, Picker::Finished(cell, result)));
        ctx.request_repaint();
    });
}

#[cfg(target_os = "macos")]
fn pick_visual_paths() -> anyhow::Result<Vec<PathBuf>> {
    let _dialog = super::watchdog::file_dialog_guard();
    // Use the same native dialog and JSON path transport as library import.
    let script = r#"
        function run() {
            const app = Application.currentApplication();
            app.includeStandardAdditions = true;
            try {
                const paths = app.chooseFile({
                    withPrompt: "Add Visuals",
                    ofType: ["public.image", "public.movie", "mp4", "mov", "webm", "mkv", "avi", "m4v"],
                    multipleSelectionsAllowed: true
                });
                return JSON.stringify(paths.map(path => path.toString()));
            } catch (error) {
                if (error.errorNumber === -128) return "[]";
                throw error;
            }
        }
    "#;
    let output = std::process::Command::new("/usr/bin/osascript")
        .args(["-l", "JavaScript", "-e", script])
        .output()?;
    anyhow::ensure!(
        output.status.success(),
        "Could not open the file picker. {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    let paths: Vec<PathBuf> = serde_json::from_slice(&output.stdout)?;
    let accepted: Vec<_> = paths
        .iter()
        .filter(|path| supports_media(path))
        .cloned()
        .collect();
    anyhow::ensure!(
        paths.is_empty() || !accepted.is_empty(),
        "Choose a supported image or video."
    );
    Ok(accepted)
}

#[cfg(not(target_os = "macos"))]
fn pick_visual_paths() -> anyhow::Result<Vec<PathBuf>> {
    Ok(super::library_import::pick_import_paths(false)?
        .into_iter()
        .filter(|path| supports_media(path))
        .collect())
}

fn paint_thumbnail(ui: &egui::Ui, rect: egui::Rect, clip: &VisualClip) {
    let video = is_video_path(&clip.path);
    let path = if video {
        match video_poster(&clip.path) {
            Poster::Ready(path) => Some(path),
            Poster::Pending => {
                ui.ctx().request_repaint_after(Duration::from_millis(250));
                None
            }
            Poster::Unavailable => None,
        }
    } else {
        Some(PathBuf::from(&clip.path))
    };
    if let Some(path) = path {
        let image = egui::Image::new(format!("file://{}", path.display()));
        match image.load_for_size(ui.ctx(), rect.size()) {
            Ok(egui::load::TexturePoll::Ready { texture }) => {
                let scale = (rect.width() / texture.size.x).min(rect.height() / texture.size.y);
                let fit = egui::Rect::from_center_size(rect.center(), texture.size * scale);
                egui::Image::new(texture).paint_at(ui, fit);
                return;
            }
            Ok(egui::load::TexturePoll::Pending { .. }) => return,
            Err(_) => {}
        }
    }

    let icon = if video {
        egui::include_image!("../assets/icons/fs_visuals_film.svg")
    } else {
        egui::include_image!("../assets/icons/fs_media.svg")
    };
    egui::Image::new(icon).tint(theme::TEXT_SECONDARY).paint_at(
        ui,
        egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(20.0)),
    );
}

// egui_extras is built with its SVG loader. Use the app's existing raster decoders for
// local media, retaining only a small, aspect-preserving thumbnail.
type ImageResult = egui::load::ImageLoadResult;

#[derive(Default)]
struct ThumbnailLoader {
    thumbnails: Mutex<HashMap<String, Arc<OnceLock<ImageResult>>>>,
}

impl ThumbnailLoader {
    const ID: &str = concat!(module_path!(), "::ThumbnailLoader");
}

impl egui::load::ImageLoader for ThumbnailLoader {
    fn id(&self) -> &str {
        Self::ID
    }

    fn load(&self, ctx: &egui::Context, uri: &str, _: egui::load::SizeHint) -> ImageResult {
        use egui::load::{ImagePoll, LoadError};
        let Some(path) = uri
            .strip_prefix("file://")
            .map(Path::new)
            .filter(|path| is_raster_path(path))
        else {
            return Err(LoadError::NotSupported);
        };
        let mut thumbnails = self
            .thumbnails
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let result = thumbnails.entry(uri.to_owned()).or_insert_with(|| {
            let result = Arc::new(OnceLock::new());
            let worker_result = Arc::clone(&result);
            let path = PathBuf::from(path);
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                worker_result.get_or_init(|| {
                    let image = image::open(path)
                        .map_err(|error| LoadError::Loading(error.to_string()))?
                        .thumbnail(320, 180)
                        .into_rgba8();
                    let size = [image.width() as usize, image.height() as usize];
                    let image = egui::ColorImage::from_rgba_unmultiplied(size, image.as_raw());
                    Ok(ImagePoll::Ready {
                        image: Arc::new(image),
                    })
                });
                ctx.request_repaint();
            });
            result
        });
        result
            .get()
            .cloned()
            .unwrap_or(Ok(ImagePoll::Pending { size: None }))
    }

    fn forget(&self, uri: &str) {
        self.thumbnails
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(uri);
    }

    fn forget_all(&self) {
        self.thumbnails
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
    }

    fn byte_size(&self) -> usize {
        self.thumbnails
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .values()
            .filter_map(|result| result.get())
            .map(|result| match result {
                Ok(egui::load::ImagePoll::Ready { image }) => std::mem::size_of_val(image.pixels()),
                Ok(egui::load::ImagePoll::Pending { .. }) => 0,
                Err(error) => error.byte_size(),
            })
            .sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bpm_field_commits_only_when_editing_ends() {
        assert_eq!(bpm_action(100.0, false, false, false), None);
        assert_eq!(bpm_action(100.0, false, true, false), None);
        assert_eq!(
            bpm_action(101.0, true, true, false),
            Some(VisualsAction::DragBpm(101.0))
        );
        assert_eq!(
            bpm_action(102.0, true, true, true),
            Some(VisualsAction::SetBpm(102.0))
        );
        assert_eq!(
            bpm_action(102.0, false, false, true),
            Some(VisualsAction::SetBpm(102.0))
        );
        assert_eq!(
            bpm_action(103.0, true, false, false),
            Some(VisualsAction::SetBpm(103.0))
        );
    }

    #[test]
    fn clip_and_layer_effects_share_the_compositor_limit() {
        let mut deck = VisualsDeck::default();
        let layer = EffectTarget::Layer("layer-1".into());
        assert_eq!(effects_room(&deck, &layer), MAX_EFFECTS);
        let hue = VisualEffect::new(EffectKind::Hue { degrees: 10.0 });
        deck.layers[0].effects = vec![hue.clone(); 3];
        deck.clips.push(VisualClip {
            id: "c".into(),
            layer_id: "layer-1".into(),
            column_id: "column-1".into(),
            path: "/a.png".into(),
            name: "A".into(),
            arena: None,
            effects: vec![hue; MAX_EFFECTS + 2],
        });
        let clip = EffectTarget::Clip("c".into());
        assert_eq!(effects_room(&deck, &clip), MAX_EFFECTS - 3);
        assert_eq!(effects_room(&deck, &layer), 0);
        assert_eq!(
            effects_room(&deck, &EffectTarget::Clip("gone".into())),
            MAX_EFFECTS
        );
    }

    #[test]
    fn layers_display_top_first_without_changing_the_compositor_order() {
        let mut deck = VisualsDeck::default();
        deck.layers.push(VisualLayer {
            id: "top".into(),
            name: "Top".into(),
            ..deck.layers[0].clone()
        });
        let ids: Vec<_> = display_layers(&deck)
            .map(|layer| layer.id.as_str())
            .collect();
        assert_eq!(ids, ["top", "layer-2", "layer-1"]);
        assert_eq!(deck.layers[0].id, "layer-1");
        deck.layers.clear();
        assert_eq!(display_layers(&deck).count(), 0);
    }

    #[test]
    fn pointer_targets_visible_cells_without_including_gaps_or_headers() {
        let grid = CellGrid {
            origin: egui::pos2(10.0, 20.0),
            size: egui::vec2(120.0, 67.5),
            rows: 2,
            columns: 2,
        };
        let clip = egui::Rect::from_min_max(egui::pos2(50.0, 10.0), egui::pos2(255.0, 150.0));
        assert_eq!(grid.cell_at(egui::pos2(70.0, 25.0), clip), Some((0, 0)));
        assert_eq!(grid.cell_at(egui::pos2(137.0, 100.0), clip), Some((1, 1)));
        assert_eq!(grid.cell_at(egui::pos2(30.0, 25.0), clip), None);
        assert_eq!(grid.cell_at(egui::pos2(70.0, 19.0), clip), None);
        assert_eq!(grid.cell_at(egui::pos2(130.0, 35.0), clip), None);
        assert_eq!(grid.cell_at(egui::pos2(70.0, 90.0), clip), None);
        assert_eq!(grid.cell_at(egui::pos2(137.0, 155.0), clip), None);
        assert_eq!(
            CellGrid { columns: 0, ..grid }.cell_at(egui::pos2(70.0, 25.0), clip),
            None
        );
    }

    fn frame(
        ctx: &egui::Context,
        deck: &VisualsDeck,
        input: egui::RawInput,
    ) -> (Vec<egui::epaint::ClippedShape>, Option<VisualsAction>) {
        let mut action = None;
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(700.0, 240.0),
                )),
                ..input
            },
            |ui| action = deck_ui(ui, deck, &VisualsLive::default(), DeckContext::default()),
        );
        let shapes = std::mem::take(&mut output.shapes);
        output.drop_without_applying_deltas();
        (shapes, action)
    }

    fn text_center(shapes: &[egui::epaint::ClippedShape], label: &str) -> egui::Pos2 {
        fn find(shape: &egui::Shape, label: &str) -> Option<egui::Pos2> {
            match shape {
                egui::Shape::Text(text) if text.galley.job.text == label => {
                    Some(text.pos + text.galley.size() * 0.5)
                }
                egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| find(shape, label)),
                _ => None,
            }
        }
        shapes
            .iter()
            .find_map(|shape| find(&shape.shape, label))
            .unwrap_or_else(|| panic!("Could not find {label} in the drawer"))
    }

    fn mouse_button(pos: egui::Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            pressed,
            button: egui::PointerButton::Primary,
            modifiers: egui::Modifiers::NONE,
        }
    }

    #[test]
    fn a_column_click_triggers_but_a_rename_double_click_does_not() {
        let deck = VisualsDeck::default();
        let ctx = egui::Context::default();
        let (output, _) = frame(&ctx, &deck, egui::RawInput::default());
        let header = text_center(&output, "Column 1");
        let step = |time, events| {
            frame(
                &ctx,
                &deck,
                egui::RawInput {
                    time: Some(time),
                    events,
                    ..Default::default()
                },
            )
        };
        let down = || {
            vec![
                egui::Event::PointerMoved(header),
                mouse_button(header, true),
            ]
        };
        let up = || vec![mouse_button(header, false)];

        step(1.0, down());
        assert_eq!(step(1.02, up()).1, None);
        assert_eq!(
            step(1.35, vec![]).1,
            Some(VisualsAction::TriggerColumn("column-1".into()))
        );

        step(2.0, down());
        assert_eq!(step(2.02, up()).1, None);
        step(2.1, down());
        assert_eq!(step(2.12, up()).1, None);
        let (output, action) = step(2.5, vec![]);
        text_center(&output, "Rename column");
        assert_eq!(action, None);
    }

    #[test]
    fn dragging_a_clip_and_dropping_files_use_the_destination_cell() {
        let ctx = egui::Context::default();
        let mut deck = VisualsDeck::default();
        for (id, layer_id, column_id, label) in [
            ("source", "layer-1", "column-1", "Source clip"),
            ("target", "layer-2", "column-2", "Target clip"),
        ] {
            deck.clips.push(VisualClip {
                id: id.into(),
                layer_id: layer_id.into(),
                column_id: column_id.into(),
                path: format!("/missing/{id}.png"),
                name: label.into(),
                arena: None,
                effects: Vec::new(),
            });
        }
        let (output, _) = frame(&ctx, &deck, egui::RawInput::default());
        let source = text_center(&output, "Source clip");
        let target = text_center(&output, "Target clip");
        let events = |events| {
            frame(
                &ctx,
                &deck,
                egui::RawInput {
                    events,
                    ..Default::default()
                },
            )
            .1
        };
        events(vec![
            egui::Event::PointerMoved(source),
            mouse_button(source, true),
        ]);
        events(vec![egui::Event::PointerMoved(target)]);
        assert_eq!(
            events(vec![mouse_button(target, false)]),
            Some(VisualsAction::MoveClip {
                clip_id: "source".into(),
                layer_id: "layer-2".into(),
                column_id: "column-2".into(),
            })
        );

        #[derive(Debug)]
        struct TestFile(PathBuf);

        impl egui::DroppedFile for TestFile {
            fn path(&self) -> &Path {
                &self.0
            }
            fn bytes(&self) -> Result<Vec<u8>, String> {
                unreachable!()
            }
        }

        let paths = ["/loop.MOV", "/still.png", "/audio.mp3"].map(PathBuf::from);
        let dropped_files = paths
            .iter()
            .map(|path| Arc::new(TestFile(path.clone())) as egui::DroppedFileHandle)
            .collect();
        let (_, action) = frame(
            &ctx,
            &deck,
            egui::RawInput {
                dropped_files,
                ..Default::default()
            },
        );
        assert_eq!(
            action,
            Some(VisualsAction::AddClips {
                layer_id: "layer-2".into(),
                column_id: "column-2".into(),
                paths: paths[..2].to_vec(),
            })
        );
    }
}
