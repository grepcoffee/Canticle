//! Themes: ProPresenter's Themes and FreeShow's Templates are the same idea - a styled
//! slide whose text boxes set the look (font, size, color, position, alignment) of a
//! presentation's slides. Canticle stores them in FreeShow's `templates.json`, so a
//! library moved between the two apps keeps its themes.
//!
//! - Applying a theme follows FreeShow's merge (`mergeWithTemplate`): the n-th text box
//!   of every slide takes the n-th theme text box's box and text style, keeping its words.
//!   The theme id is remembered in the show's `settings.template`, like FreeShow.
//! - From ProPresenter: the toolbar Theme picker with previews and Recents, "New Theme
//!   from Slide", and a Theme Editor.
//! - A few starter themes ship with the app when the library has none.

use super::{theme, CanticleApp};
use canticle_model::languages::{fit_boxes, set_rect};
use canticle_model::lyric_style::{LYRIC_RUN_STYLE, LYRIC_THEME_ID};
use canticle_model::{Item, ItemType, Line, Template, SCRIPTURE_REFERENCE_KEY};
use eframe::egui;

mod presets;
pub(super) use presets::LOWER_THIRD_LYRICS_ID;

const LYRICS_EFFECT_KEY: &str = "canticleLyricsEffect";

/// Native lyric motion stored in a theme's flattened extra metadata. Keeping this
/// outside the FreeShow-compatible fields lets other apps continue to read the text
/// styling while Canticle uses the optional effect.
pub(super) fn lyrics_effect(theme: &Template) -> &str {
    theme
        .extra
        .get(LYRICS_EFFECT_KEY)
        .and_then(|value| value.as_str())
        .filter(|effect| matches!(*effect, "column" | "space" | "tunnel"))
        .unwrap_or("none")
}

fn with_lyrics_effect(mut theme: Template, effect: &str) -> Template {
    theme.extra.insert(
        LYRICS_EFFECT_KEY.into(),
        serde_json::Value::String(effect.into()),
    );
    theme
}

/// Theme editor state: which theme, and the canvas being edited.
pub(super) struct ThemeEditor {
    pub id: String,
    pub name: String,
    pub canvas: super::EditboxCanvas,
    pub dirty: bool,
}

pub(super) fn text_item(
    left: u32,
    top: u32,
    width: u32,
    height: u32,
    align: &str,
    run_style: &str,
    sample: &str,
) -> Item {
    let mut item: Item = serde_json::from_value(serde_json::json!({ "type": "text", "style": "" }))
        .expect("valid item");
    item.style = format!("left:{left}px;top:{top}px;width:{width}px;height:{height}px;");
    item.lines = Some(
        sample
            .lines()
            .map(|line| {
                serde_json::from_value::<Line>(serde_json::json!({
                    "align": format!("text-align:{align};"),
                    "text": [{ "value": line, "style": run_style }],
                }))
                .expect("valid line")
            })
            .collect(),
    );
    item
}

fn template(name: &str, color: &str, items: Vec<Item>) -> Template {
    Template {
        name: name.into(),
        color: Some(color.into()),
        category: Some("Canticle".into()),
        items,
        extra: Default::default(),
    }
}

/// Themes a new library starts with (ProPresenter ships a similar basic set).
pub(super) fn starter_themes() -> Vec<(String, Template)> {
    let mut themes = vec![
        (
            LYRIC_THEME_ID.into(),
            template(
                "Lyrics",
                "#ffffff",
                vec![text_item(
                    100,
                    140,
                    1720,
                    800,
                    "center",
                    LYRIC_RUN_STYLE,
                    SAMPLE,
                )],
            ),
        ),
        (
            "pw-lower-third".into(),
            template(
                "Lyrics Lower Third",
                "#6fa3ff",
                vec![text_item(
                    120,
                    770,
                    1680,
                    240,
                    "center",
                    "font-size:64px;color:#FFFFFF;",
                    "Amazing grace, how sweet the sound\nThat saved a wretch like me",
                )],
            ),
        ),
        (
            "pw-yellow".into(),
            template(
                "Lyrics Yellow",
                "#f1c40f",
                vec![text_item(
                    100,
                    140,
                    1720,
                    800,
                    "center",
                    "font-size:90px;color:#FFD84D;",
                    "Amazing grace, how sweet the sound\nThat saved a wretch like me",
                )],
            ),
        ),
        (
            "pw-scripture".into(),
            template(
                "Scripture",
                "#5ac08a",
                vec![
                    text_item(
                        150,
                        130,
                        1620,
                        720,
                        "left",
                        "font-size:70px;color:#FFFFFF;",
                        "For God so loved the world, that he gave his only Son",
                    ),
                    text_item(
                        150,
                        880,
                        1620,
                        110,
                        "right",
                        "font-size:52px;color:#F1C40F;",
                        "John 3:16",
                    ),
                ],
            ),
        ),
        (
            "pw-title".into(),
            template(
                "Title",
                "#e05a7a",
                vec![text_item(
                    140,
                    380,
                    1640,
                    320,
                    "center",
                    "font-size:130px;color:#FFFFFF;font-weight:bold;",
                    "Welcome",
                )],
            ),
        ),
    ];
    themes.extend(font_presets());
    themes.extend(presets::livestream_presets());
    let lyric_items = themes[0].1.items.clone();
    themes.push((
        "pw-lyrics-column".into(),
        with_lyrics_effect(
            template("Lyrics Column", "#ffffff", lyric_items.clone()),
            "column",
        ),
    ));
    themes.push((
        "pw-lyrics-space".into(),
        with_lyrics_effect(
            template("Lyrics Space", "#ffffff", lyric_items.clone()),
            "space",
        ),
    ));
    themes.push((
        "pw-lyrics-tunnel".into(),
        with_lyrics_effect(template("Lyrics Tunnel", "#ffffff", lyric_items), "tunnel"),
    ));
    themes
}

const SAMPLE: &str = "Amazing grace, how sweet the sound\nThat saved a wretch like me";

/// One lyric theme per recommended lyric font besides the default (Renewed Vision's
/// "Top 5 fonts for worship lyrics"). Coolvetica and Dharma Gothic aren't bundled
/// (their licenses don't allow it), so their presets only appear once installed.
pub(super) fn font_presets() -> Vec<(String, Template)> {
    use canticle_compositor::lyric_fonts::{installed, RECOMMENDED};
    // (font, theme id, size px, line-height): Tahoma is wide, Dharma Gothic tall and narrow.
    let sizes = [
        ("Helvetica", "pw-lyrics-helvetica", 92, "1.2"),
        ("Tahoma", "pw-lyrics-tahoma", 86, "1.2"),
        ("Coolvetica", "pw-lyrics-coolvetica", 96, "1.15"),
        ("Dharma Gothic", "pw-lyrics-dharma", 132, "1.05"),
    ];
    sizes.iter().filter_map(|(name, id, size, line_height)| {
        let font = RECOMMENDED.iter().find(|f| f.name == *name)?;
        if !installed(font) { return None; }
        let style = format!("font-family:{};font-size:{size}px;font-weight:bold;color:#FFFFFF;line-height:{line_height};text-shadow:3px 4px #000000;", font.css_family);
        Some((id.to_string(), template(&format!("Lyrics \u{2013} {name}"), "#ffffff", vec![text_item(100, 140, 1720, 800, "center", &style, SAMPLE)])))
    }).collect()
}

fn is_text(item: &Item) -> bool {
    matches!(item.item_type, None | Some(ItemType::Text))
}

/// Theme an output actually applies: the Look's alternate theme, else the show's
/// template. Slide-level `settings.template` is not consulted, matching rendering.
pub(super) fn theme_id_for_output<'a>(
    look: &'a super::screens::Look,
    show: &'a canticle_model::Show,
) -> Option<&'a str> {
    look.theme.as_deref().or(show.settings.template.as_deref())
}

/// FreeShow's merge: each slide text box takes the matching theme text box's position and
/// styles. Text and non-text items are kept; extra slide text boxes keep their own style.
/// The exception: a one-box theme over several arranged peer boxes (e.g. two languages
/// from an import) styles them all and shares its area between them ([`fit_boxes`]), so
/// the first box doesn't cover the rest.
pub(super) fn merge_with_theme(slide_items: &[Item], theme_items: &[Item]) -> Vec<Item> {
    let theme_text: Vec<&Item> = theme_items.iter().filter(|i| is_text(i)).collect();
    if theme_text.is_empty() {
        return slide_items.to_vec();
    }
    let slide_items: Vec<&Item> = slide_items
        .iter()
        .filter(|item| !item.extra.contains_key(presets::GENERATED_REFERENCE))
        .collect();
    let text_boxes: Vec<&Item> = slide_items.iter().copied().filter(|i| is_text(i)).collect();
    let fitted = match theme_text[..] {
        [area] => fit_boxes(&text_boxes, &area.style),
        _ => None,
    };
    let mut n = 0;
    let mut items: Vec<_> = slide_items
        .into_iter()
        .map(|item| {
            if !is_text(item) {
                return item.clone();
            }
            let Some(t) = theme_text.get(if fitted.is_some() { 0 } else { n }) else {
                return item.clone();
            };
            let mut out = item.clone();
            out.style = t.style.clone();
            if let Some(rect) = fitted.as_ref().map(|rects| rects[n]) {
                set_rect(&mut out, rect);
            }
            n += 1;
            out.align = t.align.clone();
            out.text_fit = t.text_fit.clone();
            out.auto_font_size = None;
            let t_lines = t.lines.as_deref().unwrap_or(&[]);
            if let Some(lines) = &mut out.lines {
                for (li, line) in lines.iter_mut().enumerate() {
                    let Some(tl) = t_lines.get(li).or_else(|| t_lines.last()) else {
                        continue;
                    };
                    line.align = tl.align.clone();
                    let run_style = tl.text.first().map(|r| r.style.clone());
                    if let Some(style) = run_style {
                        for run in &mut line.text {
                            if run.custom_type.as_deref() != Some("disableTemplate") {
                                run.style = style.clone();
                            }
                        }
                    }
                }
            }
            out
        })
        .collect();
    if n == 1 {
        let reference = items
            .iter()
            .find_map(|item| item.extra.get(SCRIPTURE_REFERENCE_KEY)?.as_str());
        let reference_style = theme_text.get(1).filter(|item| {
            item.extra
                .get(SCRIPTURE_REFERENCE_KEY)
                .and_then(|value| value.as_bool())
                == Some(true)
        });
        if let (Some(reference), Some(style)) = (reference, reference_style) {
            let mut item = (*style).clone();
            if let Some(run) = item
                .lines
                .iter_mut()
                .flatten()
                .flat_map(|line| &mut line.text)
                .next()
            {
                run.value = reference.to_owned();
                item.extra.remove(SCRIPTURE_REFERENCE_KEY);
                item.extra
                    .insert(presets::GENERATED_REFERENCE.into(), true.into());
                items.push(item);
            }
        }
    }
    items
}

/// Preview the actual compositor against a neutral matte so dark backplates
/// remain visible in the picker and editor.
pub(super) fn paint_theme_preview(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    items: &[Item],
    format: Option<eframe::wgpu::TextureFormat>,
    slot: usize,
) {
    let snapshot = canticle_compositor::transition_paint::SlideSnapshot {
        items: items.to_vec(),
        ..Default::default()
    };
    let has_fill =
        items.iter().any(|item| {
            canticle_styles::declaration(&item.style, "background-color").is_some()
                || item.lines.iter().flatten().any(|line| {
                    canticle_styles::declaration(&line.align, "background-color").is_some()
                })
        });
    let matte = if has_fill {
        egui::Color32::from_gray(65)
    } else {
        egui::Color32::BLACK
    };
    super::output_view::paint_thumbnail_on(ui, rect, &snapshot, format, slot, matte);
}

impl CanticleApp {
    /// All themes, sorted by name; the starter set when the library has none.
    pub(super) fn theme_list(&self) -> Vec<(String, Template)> {
        let mut list: Vec<(String, Template)> = match &self.templates {
            Some(t) if !t.is_empty() => {
                let mut list: Vec<(String, Template)> =
                    t.iter().map(|(id, t)| (id.clone(), t.clone())).collect();
                // Offer the current presets in existing libraries too, keeping saved edits.
                for (id, preset) in std::iter::once(starter_themes().remove(0))
                    .chain(font_presets())
                    .chain(presets::livestream_presets())
                    .chain(
                        starter_themes()
                            .into_iter()
                            .filter(|(id, _)| id.starts_with("pw-lyrics-")),
                    )
                {
                    if !t.contains_key(&id) {
                        list.push((id, preset));
                    }
                }
                list
            }
            _ => starter_themes(),
        };
        list.sort_by_key(|a| a.1.name.to_lowercase());
        list
    }

    pub(super) fn save_theme(&mut self, id: &str, theme: Template) -> anyhow::Result<()> {
        let paths = self
            .paths
            .as_ref()
            .map_err(|e| anyhow::anyhow!(e.to_string()))?;
        let mut all: canticle_model::Templates = self.theme_list().into_iter().collect();
        all.insert(id.to_string(), theme);
        canticle_store::save_templates(paths, &all)?;
        self.templates = Some(all);
        Ok(())
    }

    fn delete_theme(&mut self, id: &str) -> anyhow::Result<()> {
        let paths = self
            .paths
            .as_ref()
            .map_err(|e| anyhow::anyhow!(e.to_string()))?;
        let mut all: canticle_model::Templates = self.theme_list().into_iter().collect();
        all.remove(id);
        canticle_store::save_templates(paths, &all)?;
        self.templates = Some(all);
        Ok(())
    }

    /// The theme the selected show uses, if any.
    pub(super) fn current_show_theme(&self) -> Option<String> {
        let paths = self.paths.as_ref().ok()?;
        let listing = self.listings.get(self.selected?)?;
        let (_, show) = canticle_store::load_show(&paths.shows_dir(), &listing.name).ok()?;
        show.settings.template
    }

    /// Apply a theme to every slide of the selected show and remember it on the show.
    pub(super) fn apply_theme_to_selected(&mut self, theme_id: &str) {
        if !self.flush_editor() {
            return;
        }
        let result = (|| -> anyhow::Result<()> {
            let selected_theme = self
                .theme_list()
                .into_iter()
                .find(|(id, _)| id == theme_id)
                .ok_or_else(|| anyhow::anyhow!("Theme not found"))?;
            let theme_effect = lyrics_effect(&selected_theme.1).to_owned();
            let theme_items = selected_theme.1.items;
            let paths = self
                .paths
                .as_ref()
                .map_err(|e| anyhow::anyhow!(e.to_string()))?;
            let index = self
                .selected
                .ok_or_else(|| anyhow::anyhow!("Select a presentation first"))?;
            let name = self
                .listings
                .get(index)
                .ok_or_else(|| anyhow::anyhow!("Presentation not found"))?
                .name
                .clone();
            let (id, mut show) = canticle_store::load_show(&paths.shows_dir(), &name)?;
            let scripture = show.category.as_deref() == Some("scripture");
            for slide in show.slides.values_mut() {
                if scripture {
                    if let (Some(reference), Some(item)) = (
                        slide.group.as_ref(),
                        slide.items.iter_mut().find(|item| is_text(item)),
                    ) {
                        item.extra
                            .insert(SCRIPTURE_REFERENCE_KEY.into(), reference.clone().into());
                    }
                }
                slide.items = merge_with_theme(&slide.items, &theme_items);
            }
            show.settings.template = Some(theme_id.to_string());
            show.timestamps.modified = Some(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)?
                    .as_millis() as i64,
            );
            canticle_store::save_show(&paths.shows_dir(), &id, &name, &show)?;
            let mut refresh_native = Vec::new();
            for (output_index, output) in self
                .outputs
                .iter_mut()
                .enumerate()
                .filter(|(_, output)| output.source.as_deref() == Some(id.as_str()))
            {
                output.source_theme_id = Some(theme_id.to_string());
                output.native_lyrics_theme = Some(theme_items.clone());
                output.native_lyrics_effect = theme_effect.clone();
                let Some(cursor) =
                    canticle_model::LayoutCursor::for_layout(&show, output.show_layout.as_deref())
                else {
                    continue;
                };
                if let Some(resolved) = output
                    .slide_index
                    .and_then(|position| cursor.resolve_at(&show, position))
                {
                    output.text = super::slide_preview_text(resolved.slide);
                    output.slide_items.clone_from(&resolved.slide.items);
                    output.transition = None;
                }
                refresh_native.push(output_index);
            }
            for output_index in refresh_native {
                self.rebuild_native_lyrics_blocks(output_index);
            }
            self.editbox = self
                .current_cursor
                .as_ref()
                .and_then(|cursor| cursor.current(&show))
                .map(|resolved| super::EditboxCanvas::from_items(&resolved.slide.items));
            self.sync_remote_state();
            Ok(())
        })();
        match result {
            Ok(()) => {
                self.recent_themes.retain(|t| t != theme_id);
                self.recent_themes.insert(0, theme_id.to_string());
                self.recent_themes.truncate(4);
                self.editor_error = None;
            }
            Err(e) => self.editor_error = Some(format!("Could not apply theme: {e}")),
        }
    }

    /// ProPresenter's "New Theme from Selection": the current slide's look becomes a theme.
    pub(super) fn new_theme_from_slide(&mut self) {
        let items = self.output_items_current();
        let id = super::uid();
        let name = format!("Theme {}", self.theme_list().len() + 1);
        let items = if items.is_empty() {
            starter_themes()[0].1.items.clone()
        } else {
            items
        };
        match self.save_theme(&id, template(&name, "#9b7ae0", items)) {
            Ok(()) => self.open_theme_editor(&id),
            Err(e) => self.editor_error = Some(format!("Could not create theme: {e}")),
        }
    }

    pub(super) fn output_items_current(&self) -> Vec<Item> {
        let (Ok(paths), Some(index)) = (self.paths.as_ref(), self.selected) else {
            return Vec::new();
        };
        let Some(listing) = self.listings.get(index) else {
            return Vec::new();
        };
        let Ok((_, show)) = canticle_store::load_show(&paths.shows_dir(), &listing.name) else {
            return Vec::new();
        };
        self.current_cursor
            .as_ref()
            .and_then(|c| c.current(&show))
            .map(|r| r.slide.items.clone())
            .unwrap_or_default()
    }

    pub(super) fn open_initial_theme_editor(&mut self) {
        let themes = self.theme_list();
        let current = self.current_show_theme();
        if let Some((id, _)) = themes
            .iter()
            .find(|(id, _)| Some(id) == current.as_ref())
            .or(themes.first())
        {
            self.open_theme_editor(id);
        }
    }

    pub(super) fn open_theme_editor(&mut self, id: &str) {
        let Some((_, t)) = self.theme_list().into_iter().find(|(tid, _)| tid == id) else {
            return;
        };
        self.theme_editor = Some(ThemeEditor {
            id: id.to_string(),
            name: t.name.clone(),
            canvas: super::EditboxCanvas::from_items(&t.items),
            dirty: false,
        });
        self.stage.editor = None;
    }

    pub(super) fn save_theme_editor(&mut self) -> bool {
        let Some(editor) = &self.theme_editor else {
            return true;
        };
        let id = editor.id.clone();
        let base = self
            .theme_list()
            .into_iter()
            .find(|(tid, _)| *tid == id)
            .map(|(_, t)| t);
        let mut t = base.unwrap_or_else(|| template(&editor.name, "#9b7ae0", Vec::new()));
        t.name = editor.name.clone();
        t.items = editor.canvas.items().to_vec();
        match self.save_theme(&id, t) {
            Ok(()) => {
                if let Some(e) = &mut self.theme_editor {
                    e.dirty = false;
                }
                true
            }
            Err(e) => {
                self.editor_error = Some(format!("Could not save theme: {e}"));
                false
            }
        }
    }

    /// The Theme Editor: the slide editor canvas, pointed at a theme.
    pub(super) fn show_theme_editor(&mut self, ui: &mut egui::Ui) {
        let mut done = false;
        let mut save = false;
        let mut apply = false;
        let mut switch_to = None;
        let themes = self.theme_list();
        let has_show = self.selected.is_some();
        let Some(editor) = &mut self.theme_editor else {
            return;
        };
        ui.horizontal(|ui| {
            ui.heading("Theme Editor");
            ui.add_space(8.0);
            egui::ComboBox::from_id_salt("theme_editor_pick")
                .selected_text(&editor.name)
                .width(180.0)
                .show_ui(ui, |ui| {
                    for (id, t) in &themes {
                        if ui.selectable_label(*id == editor.id, &t.name).clicked() {
                            switch_to = Some(id.clone());
                        }
                    }
                });
            ui.label("Name");
            if ui
                .add(egui::TextEdit::singleline(&mut editor.name).desired_width(160.0))
                .changed()
            {
                editor.dirty = true;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Done").clicked() {
                    done = true;
                }
                if ui
                    .add_enabled(editor.dirty, egui::Button::new("Save"))
                    .clicked()
                {
                    save = true;
                }
                if ui
                    .add_enabled(has_show, egui::Button::new("Apply to Presentation"))
                    .on_hover_text("Save, then apply this theme to the selected presentation")
                    .clicked()
                {
                    apply = true;
                }
            });
        });
        ui.weak("Text boxes here set the font, size, color, alignment and position for slides that use this theme. The words are only a sample.");
        if let Some(error) = &self.editor_error {
            ui.colored_label(theme::SYS_RED, error);
        }
        let Some(editor) = &mut self.theme_editor else {
            return;
        };
        let available = ui.available_rect_before_wrap();
        let painted = match (
            super::EditboxCanvas::canvas_rect(available),
            self.output_target_format,
        ) {
            (Some(canvas), Some(_)) => {
                paint_theme_preview(
                    ui,
                    canvas,
                    editor.canvas.items(),
                    self.output_target_format,
                    usize::MAX - 1,
                );
                true
            }
            _ => false,
        };
        editor.canvas.set_compositor_content(painted);
        if editor.canvas.show(ui, available) {
            editor.dirty = true;
        }

        if let Some(id) = switch_to {
            if self.save_theme_editor() {
                self.open_theme_editor(&id);
            }
        }
        if save {
            self.save_theme_editor();
        }
        if apply && self.save_theme_editor() {
            let id = self
                .theme_editor
                .as_ref()
                .map(|e| e.id.clone())
                .unwrap_or_default();
            self.apply_theme_to_selected(&id);
        }
        if done && self.save_theme_editor() {
            self.theme_editor = None;
        }
    }

    /// The toolbar Theme popover (ProPresenter): Recents, all themes as previews, and actions.
    pub(super) fn theme_popover(&mut self, ui: &mut egui::Ui) {
        ui.set_width(340.0);
        let themes = self.theme_list();
        let current = self.current_show_theme();
        let has_show = self.selected.is_some();
        let mut apply = None;
        let mut edit = None;
        let mut delete = None;
        let mut card = |ui: &mut egui::Ui, id: &str, t: &Template, slot: usize| {
            let (rect, resp) =
                ui.allocate_exact_size(egui::vec2(160.0, 90.0 + 18.0), egui::Sense::click());
            let thumb = egui::Rect::from_min_size(rect.min, egui::vec2(160.0, 90.0));
            paint_theme_preview(ui, thumb, &t.items, self.output_target_format, 9000 + slot);
            let on = current.as_deref() == Some(id);
            let stroke = if on {
                egui::Stroke::new(2.0, theme::ACCENT)
            } else if resp.hovered() {
                egui::Stroke::new(1.5, egui::Color32::from_gray(0xa0))
            } else {
                egui::Stroke::new(1.0, theme::PRIMARY_LIGHTER)
            };
            ui.painter()
                .rect_stroke(thumb, 3.0, stroke, egui::StrokeKind::Outside);
            ui.painter().text(
                egui::pos2(rect.center().x, thumb.bottom() + 9.0),
                egui::Align2::CENTER_CENTER,
                &t.name,
                egui::FontId::proportional(12.0),
                theme::TEXT_PRIMARY,
            );
            if resp.clicked() {
                apply = Some(id.to_string());
            }
            egui::Popup::context_menu(&resp)
                .style(super::mac_menu_style)
                .show(|ui| {
                    if ui.button("Edit Theme…").clicked() {
                        edit = Some(id.to_string());
                        ui.close();
                    }
                    if ui.button("Delete Theme").clicked() {
                        delete = Some(id.to_string());
                        ui.close();
                    }
                });
            resp.on_hover_text(if has_show {
                "Apply to the selected presentation"
            } else {
                "Select a presentation to apply a theme"
            });
        };
        let recents: Vec<(String, Template)> = self
            .recent_themes
            .iter()
            .filter_map(|r| themes.iter().find(|(id, _)| id == r).cloned())
            .collect();
        if !recents.is_empty() {
            ui.label(
                egui::RichText::new("RECENTS")
                    .size(11.0)
                    .strong()
                    .color(theme::TEXT_SECONDARY),
            );
            ui.horizontal_wrapped(|ui| {
                for (n, (id, t)) in recents.iter().enumerate() {
                    card(ui, id, t, 100 + n);
                }
            });
            ui.separator();
        }
        ui.label(
            egui::RichText::new("THEMES")
                .size(11.0)
                .strong()
                .color(theme::TEXT_SECONDARY),
        );
        egui::ScrollArea::vertical()
            .max_height(380.0)
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for (n, (id, t)) in themes.iter().enumerate() {
                        card(ui, id, t, n);
                    }
                });
            });
        ui.separator();
        ui.horizontal(|ui| {
            if ui
                .add_enabled(has_show, egui::Button::new("New Theme from Slide"))
                .clicked()
            {
                self.new_theme_from_slide();
                ui.close();
            }
            if ui.button("Edit Themes…").clicked() {
                let id = current
                    .clone()
                    .or_else(|| themes.first().map(|(id, _)| id.clone()));
                if let Some(id) = id {
                    self.open_theme_editor(&id);
                }
                ui.close();
            }
        });
        if let Some(id) = apply {
            if has_show {
                self.apply_theme_to_selected(&id);
            }
        }
        if let Some(id) = edit {
            self.open_theme_editor(&id);
        }
        if let Some(id) = delete {
            if let Err(e) = self.delete_theme(&id) {
                self.editor_error = Some(format!("Could not delete theme: {e}"));
            }
            self.recent_themes.retain(|t| *t != id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_lyrics_effects_are_optional_theme_metadata() {
        let themes = starter_themes();
        assert_eq!(lyrics_effect(&themes[0].1), "none");
        for (id, expected) in [
            ("pw-lyrics-column", "column"),
            ("pw-lyrics-space", "space"),
            ("pw-lyrics-tunnel", "tunnel"),
        ] {
            let theme = themes.iter().find(|(theme_id, _)| theme_id == id).unwrap();
            assert_eq!(lyrics_effect(&theme.1), expected);
            let json = serde_json::to_string(&theme.1).unwrap();
            let restored: Template = serde_json::from_str(&json).unwrap();
            assert_eq!(lyrics_effect(&restored), expected);
        }
    }

    #[test]
    fn scripture_presets_use_the_passage_reference_and_remove_generated_text_on_theme_change() {
        let mut verse = text_item(
            10,
            10,
            900,
            500,
            "left",
            "font-size:40px;",
            "The LORD is my shepherd; I shall not want.",
        );
        verse
            .extra
            .insert(SCRIPTURE_REFERENCE_KEY.into(), "Psalm 23:1".into());
        let themes = starter_themes();
        for id in ["pw-lower-third-scripture", "pw-black-box-scripture"] {
            let preset = &themes.iter().find(|(key, _)| key == id).unwrap().1;
            let styled = merge_with_theme(&[verse.clone()], &preset.items);
            assert_eq!(styled.len(), 2);
            assert_eq!(
                styled[1].lines.as_ref().unwrap()[0].text[0].value,
                "Psalm 23:1"
            );
            assert_eq!(merge_with_theme(&styled, &preset.items), styled);
            let simple = &themes.iter().find(|(key, _)| key == "pw-simple").unwrap().1;
            let plain = merge_with_theme(&styled, &simple.items);
            assert_eq!(plain.len(), 1);
            assert!(!plain[0].style.contains("background-color"));
        }
    }

    #[test]
    fn applying_a_theme_restyles_text_and_keeps_the_words() {
        let slide = vec![text_item(
            10,
            10,
            100,
            100,
            "left",
            "font-size:20px;color:#000000;",
            "Hello\nWorld",
        )];
        let themes = starter_themes();
        let scripture = &themes
            .iter()
            .find(|(id, _)| id == "pw-scripture")
            .unwrap()
            .1;
        let merged = merge_with_theme(&slide, &scripture.items);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].style, scripture.items[0].style);
        let lines = merged[0].lines.as_ref().unwrap();
        assert_eq!(
            lines
                .iter()
                .map(|l| l.text[0].value.as_str())
                .collect::<Vec<_>>(),
            ["Hello", "World"]
        );
        assert!(lines
            .iter()
            .all(|l| l.text[0].style == "font-size:70px;color:#FFFFFF;"));
        // more slide boxes than theme boxes: extras keep their style
        let two = vec![slide[0].clone(), slide[0].clone()];
        let lyrics = &themes[0].1;
        let merged = merge_with_theme(&two, &lyrics.items);
        assert_eq!(merged[0].style, lyrics.items[0].style);
        assert_eq!(merged[1].style, slide[0].style);
        // starter themes survive FreeShow's templates.json shape
        let map: canticle_model::Templates = themes.into_iter().collect();
        let json = serde_json::to_string(&map).unwrap();
        let back: canticle_model::Templates = serde_json::from_str(&json).unwrap();
        assert_eq!(back.len(), map.len());
    }

    /// Text of each output box, top to bottom, with its rectangle.
    fn output_rows(items: &[Item]) -> Vec<(String, [f32; 4])> {
        let mut rows: Vec<_> = items
            .iter()
            .map(|item| {
                let text = item.lines.iter().flatten().flat_map(|line| &line.text);
                let rect = ["left", "top", "width", "height"].map(|key| {
                    canticle_styles::declaration(&item.style, key)
                        .and_then(|value| value.trim_end_matches("px").parse().ok())
                        .unwrap()
                });
                (text.map(|run| run.value.as_str()).collect(), rect)
            })
            .collect();
        rows.sort_by(|a: &(String, [f32; 4]), b| a.1[1].total_cmp(&b.1[1]));
        rows
    }

    /// An imported two-box slide whose first element is the lower box.
    fn romanised_over_malayalam() -> Vec<Item> {
        let style = "font-size:124px;color:#FFFFFF;";
        vec![
            text_item(100, 540, 1720, 380, "center", style, "ദൈവം സ്നേഹമാകുന്നു"),
            text_item(100, 140, 1720, 380, "center", style, "Daivam snehamakunnu"),
        ]
    }

    #[test]
    fn a_one_box_theme_keeps_two_slide_boxes_arranged_inside_its_area() {
        let themes = starter_themes();
        let lower_third = text_item(100, 780, 1720, 260, "left", "font-size:48px;", "Sample");
        for theme in [themes[0].1.items.clone(), vec![lower_third]] {
            let merged = merge_with_theme(&romanised_over_malayalam(), &theme);
            assert_eq!(merge_with_theme(&merged, &theme), merged);
            let shown = canticle_model::languages::compose_for_output(&merged, &[]);
            let rows = output_rows(&shown);
            assert_eq!(rows[0].0, "Daivam snehamakunnu");
            assert_eq!(rows[1].0, "ദൈവം സ്നേഹമാകുന്നു");
            let area = output_rows(&theme)[0].1;
            assert!(rows[0].1[1] >= area[1]);
            assert!(rows[0].1[1] + rows[0].1[3] <= rows[1].1[1]);
            assert!(rows[1].1[1] + rows[1].1[3] <= area[1] + area[3] + 0.01);
            let run_style = &theme[0].lines.as_ref().unwrap()[0].text[0].style;
            for item in &shown {
                assert_eq!(&item.lines.as_ref().unwrap()[0].text[0].style, run_style);
            }
        }
    }

    #[test]
    fn a_one_box_theme_leaves_configured_song_languages_to_the_output() {
        use canticle_model::languages::{set_item_language, LanguageRole};
        let mut slide = romanised_over_malayalam();
        set_item_language(&mut slide[0], "ml", LanguageRole::Primary);
        set_item_language(&mut slide[1], "ml-Latn", LanguageRole::Transliteration);
        let theme = &starter_themes()[0].1.items;
        let merged = merge_with_theme(&slide, theme);
        assert_eq!(merged[0].style, theme[0].style);
        assert_eq!(merged[1].style, slide[1].style);
    }

    #[test]
    fn a_one_box_theme_does_not_share_its_area_with_a_footer_or_caption() {
        let style = "font-size:124px;color:#FFFFFF;";
        let lyric = text_item(100, 140, 1720, 700, "center", style, "Amazing grace");
        // Imported boxes all look alike, so size alone must tell a footer apart.
        let footer = text_item(100, 980, 1720, 60, "center", style, "CCLI 1234567");
        let small = "font-size:28px;color:#AAAAAA;";
        let caption = text_item(100, 860, 1720, 200, "center", small, "John Newton");
        let other_style = text_item(100, 860, 1720, 700, "center", small, "John Newton");
        let theme = &starter_themes()[0].1.items;
        for extra in [footer, caption, other_style] {
            let merged = merge_with_theme(&[lyric.clone(), extra.clone()], theme);
            assert_eq!(merged[0].style, theme[0].style);
            assert_eq!(merged[1], extra);
        }
    }

    /// Every starter theme under "English letters": no box clips in the renderer's text
    /// area, unless the slide is shown exactly as with the setting off.
    #[test]
    fn english_letters_never_clip_a_starter_theme() {
        use canticle_model::english_letters::{compose_for_look, text_fits, EnglishLetters};
        const ML: [&str; 4] = ["കർത്താവേ സ്തോത്രം", "യേശുവേ നന്ദി", "നീ എൻ്റെ ഇടയൻ", "എന്നും കൂടെയുണ്ട്"];
        const TA: [&str; 4] = [
            "கர்த்தாவே ஸ்தோத்திரம்",
            "இயேசுவே நன்றி",
            "நீர் என் மேய்ப்பர்",
            "என்றும் கூட இருப்பீர்",
        ];
        let modes = [EnglishLetters::Under, EnglishLetters::Instead];
        let mut without = Vec::new();
        let mut failures = Vec::new();
        for (id, theme) in starter_themes() {
            for (language, text, reference) in
                [("ml", ML, "സങ്കീർത്തനങ്ങൾ 23:1"), ("ta", TA, "சங்கீதம் 23:1")]
            {
                for count in [1, 2, 4] {
                    for reference in [None, Some("Psalm 23:1"), Some(reference)] {
                        let sample = text[..count].join("\n");
                        let mut slide =
                            text_item(100, 140, 1720, 800, "center", "font-size:90px;", &sample);
                        if let Some(reference) = reference {
                            slide
                                .extra
                                .insert(SCRIPTURE_REFERENCE_KEY.into(), reference.into());
                        }
                        let items = merge_with_theme(&[slide], &theme.items);
                        let off =
                            compose_for_look(&items, &[], EnglishLetters::Off, Default::default());
                        for mode in modes {
                            let output = compose_for_look(&items, &[], mode, Default::default());
                            let case =
                                format!("{id} {language} {count} lines {reference:?} {mode:?}");
                            if output == off {
                                without.push(case.clone());
                                // Typical short slides must show the letters.
                                if count <= 2 {
                                    failures.push(format!("no letters: {case}"));
                                }
                            } else if !output.iter().all(text_fits) {
                                failures.push(format!("clips: {case}"));
                            }
                        }
                    }
                }
            }
        }
        println!("without letters:\n{}", without.join("\n"));
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }
}
