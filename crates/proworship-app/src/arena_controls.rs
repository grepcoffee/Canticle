//! Resolume panel › Controls: Arena's dashboards and video effects as sliders, and saved
//! looks (snapshots of their values) recalled from the panel or when a song goes live.
//!
//! Everything comes from the composition the link already polls; nothing here polls Arena
//! on its own. Slider moves go through a latest-wins throttle; a look recall is a cue and
//! follows the connection's stale-cue rule.

use super::{theme, ProWorshipApp};
use crate::resolume::{online_composition, Preferences, ResolumeLink};
use eframe::egui;
use proworship_resolume::{
    controls::missing_note, Command, Composition, Effect, Look, Param, ParamThrottle, ParamValue,
    ParamWrite,
};
use std::{
    cell::RefCell,
    collections::HashMap,
    time::{Duration, Instant},
};

/// How long a value set here is shown instead of the polled one, so a slider doesn't
/// jump back while Arena's next poll (about a second away) catches up.
const OVERRIDE_FOR: Duration = Duration::from_millis(1800);

pub(super) struct ArenaControls {
    throttle: RefCell<ParamThrottle>,
    /// Parameter id → value set here, and when.
    overrides: RefCell<HashMap<i64, (ParamWrite, Instant)>>,
    /// Amber note about the last recall (values skipped, or Arena not connected).
    note: RefCell<Option<String>>,
    /// The Resolume panel shows Controls instead of the clip grid.
    pub(super) show_controls: bool,
    look_name: String,
    /// The capture demo opens at the top, whatever scroll egui remembered (taken once).
    scroll_to_top: bool,
}

impl Default for ArenaControls {
    fn default() -> Self {
        Self {
            throttle: RefCell::new(ParamThrottle::new(ParamThrottle::LOCAL)),
            overrides: RefCell::default(),
            note: RefCell::default(),
            show_controls: false,
            look_name: String::new(),
            scroll_to_top: false,
        }
    }
}

impl ArenaControls {
    /// The link (re)connected: nothing held belongs to the new connection.
    pub(super) fn reset(&mut self, remote: bool) {
        let throttle = self.throttle.get_mut();
        throttle.clear();
        throttle.set_interval(if remote {
            ParamThrottle::REMOTE
        } else {
            ParamThrottle::LOCAL
        });
        self.overrides.get_mut().clear();
        *self.note.get_mut() = None;
    }

    /// The value to draw for `param`: one just set here, else what Arena reported.
    fn shown(&self, param: &Param, demo: bool) -> ParamValue {
        let set_here = self
            .overrides
            .borrow()
            .get(&param.id)
            .filter(|(_, at)| demo || at.elapsed() < OVERRIDE_FOR)
            .map(|(value, _)| *value);
        match (param.value.clone(), set_here) {
            (ParamValue::Range { min, max, .. }, Some(ParamWrite::Number(value))) => {
                ParamValue::Range { value, min, max }
            }
            (ParamValue::Integer(_), Some(ParamWrite::Integer(value))) => {
                ParamValue::Integer(value)
            }
            (ParamValue::Toggle(_), Some(ParamWrite::Bool(on))) => ParamValue::Toggle(on),
            (value, _) => value,
        }
    }

    /// A slider or switch moved: send now, or hold the value for [`Self::tick`].
    pub(super) fn set_parameter(&self, link: &ResolumeLink, id: i64, value: ParamWrite) {
        self.overrides
            .borrow_mut()
            .insert(id, (value, Instant::now()));
        let now = self.throttle.borrow_mut().offer(id, value, Instant::now());
        if let Some(value) = now {
            link.send_if_online(Command::SetParameter(id, value));
        }
    }

    /// Every frame: send held slider values whose turn has come.
    pub(super) fn tick(&self, link: &ResolumeLink, ctx: &egui::Context) {
        let due = self.throttle.borrow_mut().flush(Instant::now());
        for (id, value) in due {
            link.send_if_online(Command::SetParameter(id, value));
        }
        if self.throttle.borrow().has_pending() {
            ctx.request_repaint_after(ParamThrottle::LOCAL);
        }
    }

    /// Recall `look` against what Arena has now. A cue: the connection drops it if it
    /// can't be sent promptly. Values with nowhere to go are skipped, with a note.
    pub(super) fn recall(&self, link: &ResolumeLink, look: &Look) {
        let status = link.status();
        let Some(composition) = online_composition(&status) else {
            *self.note.borrow_mut() = Some(format!(
                "‘{}’ not recalled: Arena isn't connected",
                look.name
            ));
            return;
        };
        let recall = look.resolve(composition);
        *self.note.borrow_mut() = missing_note(&look.name, &recall.missing);
        if recall.values.is_empty() {
            return;
        }
        // A slider value still held back would undo part of the look when it flushes.
        self.throttle
            .borrow_mut()
            .forget(recall.values.iter().map(|&(id, _)| id));
        let now = Instant::now();
        let mut overrides = self.overrides.borrow_mut();
        for &(id, value) in &recall.values {
            overrides.insert(id, (value, now));
        }
        drop(overrides);
        link.send(Command::RecallLook(recall.values));
    }

    pub(super) fn note(&self) -> Option<String> {
        self.note.borrow().clone()
    }
}

/// The fixture composition the controls demo shows (placeholder names only).
const DEMO_COMPOSITION: &str =
    include_str!("../../proworship-resolume/tests/fixtures/controls.json");

impl ResolumeLink {
    /// Capture aid (`--resolume-demo-controls`): the Controls view filled with the
    /// fixture composition and a few saved looks, one of them recalled with a value
    /// Arena no longer has, so the amber note shows.
    pub(super) fn use_demo_controls(&mut self) {
        let Ok(composition) = proworship_resolume::parse_composition_json(DEMO_COMPOSITION) else {
            return;
        };
        self.use_demo_composition(composition.clone());
        for (id, name) in [
            ("demo-warm", "Warm Worship"),
            ("demo-prayer", "Prayer"),
            ("demo-energy", "High Energy"),
        ] {
            self.prefs.looks.push(Look::capture(id, name, &composition));
        }
        // An older look that still mentions an effect since removed from Arena.
        let mut look = Look::capture("demo-old", "Christmas 2025", &composition);
        for value in &mut look.values {
            if let Some(effect) = value
                .address
                .effect
                .as_mut()
                .filter(|effect| effect.name == "Blur")
            {
                effect.id = 1;
                effect.name = "Glow".into();
            }
        }
        self.prefs.looks.push(look.clone());
        self.controls.scroll_to_top = true;
        self.controls.recall(self, &look);
    }

    /// The look attached to a show, recalled when its first slide goes live.
    pub(super) fn recall_song_look(&self, show_id: &str) {
        let Some(look) = self
            .prefs
            .song_looks
            .get(show_id)
            .and_then(|id| self.prefs.looks.iter().find(|look| look.id == *id))
        else {
            return;
        };
        self.controls.recall(self, look);
    }
}

/// Edits to saved looks, applied after drawing.
enum LookEdit {
    Save(String),
    Update(String),
    Delete(String),
    Attach(String, Option<String>),
}

impl ProWorshipApp {
    pub(super) fn arena_controls_tick(&self, ctx: &egui::Context) {
        self.resolume.controls.tick(&self.resolume, ctx);
    }

    /// The Controls view of the Resolume panel.
    pub(super) fn show_arena_controls(&mut self, ui: &mut egui::Ui, composition: &Composition) {
        let mut edits = Vec::new();
        self.arena_looks(ui, &mut edits);
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt("arena_controls")
            .auto_shrink([false, false]);
        if std::mem::take(&mut self.resolume.controls.scroll_to_top) {
            scroll = scroll.vertical_scroll_offset(0.0);
        }
        let link = &self.resolume;
        let demo = link.is_demo();
        scroll.show(ui, |ui| {
            if !composition.has_controls() {
                ui.weak("This composition has no dashboard links or video effects.");
                return;
            }
            section(ui, "Dashboard");
            let dashboards = std::iter::once(("Composition", &composition.dashboard)).chain(
                composition
                    .layers
                    .iter()
                    .rev()
                    .map(|layer| (layer.name.as_str(), &layer.dashboard)),
            );
            let mut any = false;
            for (scope, params) in dashboards.filter(|(_, params)| !params.is_empty()) {
                any = true;
                ui.label(egui::RichText::new(scope).strong());
                param_grid(ui, link, params, demo);
                ui.add_space(4.0);
            }
            if !any {
                ui.weak("No dashboard links.");
            }
            section(ui, "Effects");
            let effects = std::iter::once(("Composition", &composition.effects)).chain(
                composition
                    .layers
                    .iter()
                    .rev()
                    .map(|layer| (layer.name.as_str(), &layer.effects)),
            );
            let mut any = false;
            for (scope, effects) in effects.filter(|(_, effects)| !effects.is_empty()) {
                any = true;
                ui.label(egui::RichText::new(scope).strong());
                for effect in effects {
                    effect_card(ui, link, effect, demo);
                }
                ui.add_space(4.0);
            }
            if !any {
                ui.weak("No video effects.");
            }
        });
        self.apply_look_edits(ui.ctx(), composition, edits);
    }

    fn arena_looks(&mut self, ui: &mut egui::Ui, edits: &mut Vec<LookEdit>) {
        let link = &self.resolume;
        ui.horizontal_wrapped(|ui| {
            ui.label(egui::RichText::new("Looks").color(theme::TEXT_SECONDARY));
            if link.prefs.looks.is_empty() {
                ui.weak("None saved yet");
            }
            for look in &link.prefs.looks {
                let response = ui
                    .button(&look.name)
                    .on_hover_text("Recall this look in Arena (right-click for more)");
                if response.clicked() {
                    link.controls.recall(link, look);
                }
                response.context_menu(|ui| {
                    if ui.button("Update from Arena now").clicked() {
                        edits.push(LookEdit::Update(look.id.clone()));
                        ui.close();
                    }
                    if ui.button("Delete").clicked() {
                        edits.push(LookEdit::Delete(look.id.clone()));
                        ui.close();
                    }
                });
            }
        });
        let link = &mut self.resolume;
        ui.horizontal(|ui| {
            let field = ui.add(
                egui::TextEdit::singleline(&mut link.controls.look_name)
                    .hint_text("Look name")
                    .desired_width(160.0),
            );
            let name = link.controls.look_name.trim().to_owned();
            let enter = field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
            if ui
                .add_enabled(!name.is_empty(), egui::Button::new("Save Look"))
                .on_hover_text("Save the dashboard and effect values Arena has now")
                .clicked()
                || (enter && !name.is_empty())
            {
                edits.push(LookEdit::Save(name));
                link.controls.look_name.clear();
            }
        });
        if let Some(show) = self.selected.and_then(|index| self.listings.get(index)) {
            let looks = &self.resolume.prefs.looks;
            let current = self.resolume.prefs.song_looks.get(&show.id);
            let name = current
                .and_then(|id| looks.iter().find(|look| look.id == *id))
                .map_or("None", |look| look.name.as_str());
            ui.horizontal(|ui| {
                ui.label(format!("Look for ‘{}’", show.name));
                egui::ComboBox::from_id_salt("arena_song_look")
                    .selected_text(name)
                    .show_ui(ui, |ui| {
                        if ui.selectable_label(current.is_none(), "None").clicked()
                            && current.is_some()
                        {
                            edits.push(LookEdit::Attach(show.id.clone(), None));
                        }
                        for look in looks {
                            let chosen = current == Some(&look.id);
                            if ui.selectable_label(chosen, &look.name).clicked() && !chosen {
                                edits
                                    .push(LookEdit::Attach(show.id.clone(), Some(look.id.clone())));
                            }
                        }
                    });
            });
        }
        if let Some(note) = self.resolume.controls.note() {
            ui.label(
                egui::RichText::new(note)
                    .size(12.0)
                    .color(theme::SYS_ORANGE),
            );
        }
    }

    fn apply_look_edits(
        &mut self,
        ctx: &egui::Context,
        composition: &Composition,
        edits: Vec<LookEdit>,
    ) {
        if edits.is_empty() {
            return;
        }
        let mut prefs = self.resolume.prefs.clone();
        for edit in edits {
            apply_look_edit(&mut prefs, composition, edit);
        }
        let config_dir = self
            .paths
            .as_ref()
            .ok()
            .map(|paths| paths.config_dir.as_path());
        self.resolume.apply_preferences(prefs, config_dir, ctx);
    }
}

fn apply_look_edit(prefs: &mut Preferences, composition: &Composition, edit: LookEdit) {
    match edit {
        LookEdit::Save(name) => {
            // Saving under an existing name replaces that look (and keeps its songs).
            let id = prefs
                .looks
                .iter()
                .find(|look| look.name == name)
                .map_or_else(super::uid, |look| look.id.clone());
            let look = Look::capture(id.clone(), name, composition);
            match prefs.looks.iter_mut().find(|look| look.id == id) {
                Some(existing) => *existing = look,
                None => prefs.looks.push(look),
            }
        }
        LookEdit::Update(id) => {
            if let Some(look) = prefs.looks.iter_mut().find(|look| look.id == id) {
                *look = Look::capture(id, look.name.clone(), composition);
            }
        }
        LookEdit::Delete(id) => {
            prefs.looks.retain(|look| look.id != id);
            prefs.song_looks.retain(|_, look| *look != id);
        }
        LookEdit::Attach(show, Some(look)) => {
            prefs.song_looks.insert(show, look);
        }
        LookEdit::Attach(show, None) => {
            prefs.song_looks.remove(&show);
        }
    }
}

fn section(ui: &mut egui::Ui, title: &str) {
    ui.add_space(6.0);
    ui.label(
        egui::RichText::new(title)
            .size(12.0)
            .color(theme::TEXT_SECONDARY),
    );
    ui.separator();
}

/// Labelled sliders in as many columns as fit.
fn param_grid(ui: &mut egui::Ui, link: &ResolumeLink, params: &[Param], demo: bool) {
    const CELL: f32 = 310.0;
    let columns = ((ui.available_width() / CELL) as usize).max(1);
    let salt = params.first().map_or(0, |param| param.id);
    egui::Grid::new(("arena_params", salt))
        .num_columns(columns * 2)
        .spacing([10.0, 4.0])
        .show(ui, |ui| {
            for (index, param) in params.iter().enumerate() {
                ui.push_id(param.id, |ui| {
                    ui.add_sized([84.0, 18.0], egui::Label::new(&param.label).truncate())
                        .on_hover_text(&param.label);
                });
                ui.push_id(param.id, |ui| param_control(ui, link, param, demo));
                if (index + 1) % columns == 0 {
                    ui.end_row();
                }
            }
        });
}

fn effect_card(ui: &mut egui::Ui, link: &ResolumeLink, effect: &Effect, demo: bool) {
    ui.push_id(effect.id, |ui| {
        egui::Frame::new()
            .fill(theme::FIELD_BG)
            .corner_radius(4.0)
            .inner_margin(egui::Margin::symmetric(8, 6))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let bypassed = effect.bypass.as_ref().map(|bypass| {
                        let on =
                            matches!(link.controls.shown(bypass, demo), ParamValue::Toggle(true));
                        (bypass.id, on)
                    });
                    if let Some((id, bypassed)) = bypassed {
                        let mut on = !bypassed;
                        if ui
                            .checkbox(&mut on, "")
                            .on_hover_text(if on {
                                "On (click to bypass)"
                            } else {
                                "Bypassed"
                            })
                            .changed()
                        {
                            link.controls.set_parameter(link, id, ParamWrite::Bool(!on));
                        }
                    }
                    let name = egui::RichText::new(&effect.name).strong();
                    let dimmed = bypassed.is_some_and(|(_, bypassed)| bypassed);
                    ui.label(if dimmed {
                        name.color(theme::TEXT_SECONDARY)
                    } else {
                        name
                    });
                    if let Some(mix) = &effect.mix {
                        ui.add_space(8.0);
                        ui.label(egui::RichText::new(&mix.label).color(theme::TEXT_SECONDARY));
                        param_control(ui, link, mix, demo);
                    }
                });
                if !effect.params.is_empty() {
                    param_grid(ui, link, &effect.params, demo);
                }
            });
        ui.add_space(3.0);
    });
}

fn param_control(ui: &mut egui::Ui, link: &ResolumeLink, param: &Param, demo: bool) {
    match link.controls.shown(param, demo) {
        ParamValue::Range {
            mut value,
            min,
            max,
        } => {
            ui.spacing_mut().slider_width = 120.0;
            let decimals = if max - min > 10.0 { 0 } else { 2 };
            if ui
                .add(egui::Slider::new(&mut value, min..=max).max_decimals(decimals))
                .changed()
            {
                link.controls
                    .set_parameter(link, param.id, ParamWrite::Number(value));
            }
        }
        ParamValue::Integer(mut value) => {
            // A whole number with no limits in Arena: dragged or typed, never clamped.
            if ui
                .add(egui::DragValue::new(&mut value).speed(0.25))
                .changed()
            {
                link.controls
                    .set_parameter(link, param.id, ParamWrite::Integer(value));
            }
        }
        ParamValue::Toggle(mut on) => {
            if ui.checkbox(&mut on, "").changed() {
                link.controls
                    .set_parameter(link, param.id, ParamWrite::Bool(on));
            }
        }
        ParamValue::ReadOnly { value_type, text } => {
            let shown = if text.is_empty() {
                "—".to_owned()
            } else {
                text
            };
            ui.add(
                egui::Label::new(egui::RichText::new(shown).color(theme::TEXT_SECONDARY))
                    .truncate(),
            )
            .on_hover_text(format!(
                "{} ({}): read only in ProWorship",
                param.label,
                value_type.trim_start_matches("Param")
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn composition() -> Composition {
        proworship_resolume::parse_composition_json(include_str!(
            "../../proworship-resolume/tests/fixtures/controls.json"
        ))
        .unwrap()
    }

    #[test]
    fn saving_a_look_under_its_name_replaces_it_and_deleting_detaches_it() {
        let composition = composition();
        let mut prefs = Preferences::default();
        apply_look_edit(&mut prefs, &composition, LookEdit::Save("Warm".into()));
        let id = prefs.looks[0].id.clone();
        apply_look_edit(
            &mut prefs,
            &composition,
            LookEdit::Attach("show-1".into(), Some(id.clone())),
        );
        let mut changed = composition.clone();
        changed.layers[0].effects.clear();
        apply_look_edit(&mut prefs, &changed, LookEdit::Save("Warm".into()));
        assert_eq!(prefs.looks.len(), 1);
        assert_eq!(prefs.looks[0].id, id);
        assert!(prefs.looks[0].values.len() < Look::capture("x", "x", &composition).values.len());
        assert_eq!(prefs.song_looks.get("show-1"), Some(&id));
        apply_look_edit(&mut prefs, &composition, LookEdit::Delete(id));
        assert!(prefs.looks.is_empty());
        assert!(prefs.song_looks.is_empty());
    }

    #[test]
    fn a_song_look_recalls_when_its_show_goes_live_and_notes_what_is_missing() {
        let mut link = ResolumeLink::default();
        let composition = composition();
        let look = Look::capture("look-1", "Warm", &composition);
        link.prefs.looks.push(look);
        link.prefs
            .song_looks
            .insert("show-1".into(), "look-1".into());
        // Not connected: nothing is sent, and the panel says why.
        link.recall_song_look("show-1");
        assert!(link.sent_commands.borrow().is_empty());
        assert!(link.controls.note().unwrap().contains("isn't connected"));

        // Connected to an Arena where Blur was removed.
        let mut changed = composition;
        changed.layers[0].effects.remove(0);
        link.use_demo_composition(changed);
        link.recall_song_look("show-2");
        assert!(link.sent_commands.borrow().is_empty(), "no look for show-2");
        link.recall_song_look("show-1");
        let sent = link.sent_commands.borrow();
        let [Command::RecallLook(values)] = sent.as_slice() else {
            panic!("expected one recall, got {sent:?}");
        };
        assert_eq!(values.len(), 17 - 3);
        assert_eq!(
            link.controls.note().unwrap(),
            "‘Warm’: skipped Backgrounds › Blur › Bypass and 2 more (not in Arena now)"
        );
    }

    #[test]
    fn slider_moves_are_throttled_and_shown_until_arena_catches_up() {
        let mut link = ResolumeLink::default();
        let composition = composition();
        let param = composition.dashboard[0].clone();
        link.use_demo_composition(composition);
        for step in 0..20 {
            link.controls
                .set_parameter(&link, param.id, ParamWrite::Number(step as f32 / 100.0));
        }
        // One value went out at once; the rest wait, newest only.
        assert_eq!(link.sent_commands.borrow().len(), 1);
        assert_eq!(
            link.controls.shown(&param, false),
            ParamValue::Range {
                value: 0.19,
                min: 0.0,
                max: 1.0
            }
        );
        std::thread::sleep(ParamThrottle::LOCAL);
        link.controls.tick(&link, &egui::Context::default());
        let sent = link.sent_commands.borrow();
        assert_eq!(
            sent.as_slice(),
            [
                Command::SetParameter(param.id, ParamWrite::Number(0.0)),
                Command::SetParameter(param.id, ParamWrite::Number(0.19)),
            ]
        );
    }
}

#[cfg(test)]
mod recall_tests {
    use super::*;

    #[test]
    fn a_held_slider_value_does_not_undo_a_recalled_look() {
        let mut link = ResolumeLink::default();
        let composition = proworship_resolume::parse_composition_json(DEMO_COMPOSITION).unwrap();
        let param = composition.dashboard[0].clone();
        let look = Look::capture("look-1", "Warm", &composition);
        link.use_demo_composition(composition);
        // A drag: the first value goes out, the last is held for the next tick.
        link.controls
            .set_parameter(&link, param.id, ParamWrite::Number(0.6));
        link.controls
            .set_parameter(&link, param.id, ParamWrite::Number(0.9));
        assert_eq!(link.sent_commands.borrow().len(), 1);
        link.controls.recall(&link, &look);
        std::thread::sleep(ParamThrottle::LOCAL);
        link.controls.tick(&link, &egui::Context::default());
        let sent = link.sent_commands.borrow();
        assert_eq!(sent.len(), 2, "{sent:?}");
        let Command::RecallLook(values) = &sent[1] else {
            panic!("expected the recall last, got {sent:?}");
        };
        assert!(values.contains(&(param.id, ParamWrite::Number(0.25))));
        assert_eq!(
            link.controls.shown(&param, false),
            ParamValue::Range {
                value: 0.25,
                min: 0.0,
                max: 1.0
            }
        );
    }
}

#[cfg(test)]
mod demo_tests {
    #[test]
    fn the_controls_demo_shows_looks_and_a_missing_value_note() {
        let mut link = crate::resolume::ResolumeLink::default();
        link.use_demo_controls();
        assert_eq!(link.prefs.looks.len(), 4);
        assert!(link.controls.show_controls);
        let note = link.controls.note();
        assert!(
            note.as_deref()
                .is_some_and(|note| note.contains("Christmas 2025")),
            "{note:?}"
        );
    }
}
