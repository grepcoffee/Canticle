//! "New Sermon from Notes…": the AI splits the notes into slides, every visible word is
//! checked against the notes (exact wording), the operator reviews and fixes the list, and
//! Canticle creates a native, editable show in one of the sermon styles.

use canticle_model::verse_split::{part_reference, split_verse, VERSE_PART_BUDGET};
use std::path::Path;

use canticle_ai::sermon::{self, SermonLayout, SermonManifest, SermonSlide, Verification};
use canticle_model::{Bible, Show};
use eframe::egui;

use super::sermon_artwork::{self, Background};
use super::{sermon_styles, theme, CanticleApp};
use canticle_ai::artwork::ArtworkKind;
use std::collections::HashMap;

pub(super) const CATEGORY: &str = "sermon";
const DEFAULT_STYLE: &str = "vintage-harvest";

#[derive(Default)]
pub(super) struct SermonBuilder {
    pub open: bool,
    notes: String,
    style: String,
    fill_verses: bool,
    manifest: Option<SermonManifest>,
    /// Checked against the notes the slides were made from.
    source: String,
    verification: Verification,
    status: Option<String>,
    pub art: super::sermon_artwork::SermonArt,
    /// Open with a welcome slide typed here (not from the notes).
    welcome: bool,
    welcome_text: String,
    welcome_line: String,
}

impl SermonBuilder {
    pub(super) fn restore_manifest(&mut self, manifest: Option<SermonManifest>) {
        self.manifest = manifest;
        self.verify();
    }

    pub(super) fn current_manifest(&self) -> Option<SermonManifest> {
        self.manifest.clone()
    }

    /// Notes this builder is working from, so a revert cannot land on another sermon.
    pub(super) fn identity(&self) -> String {
        if self.source.trim().is_empty() {
            self.notes.trim().to_owned()
        } else {
            self.source.trim().to_owned()
        }
    }

    #[cfg(test)]
    pub(super) fn open_for_test(&mut self, notes: &str, manifest: Option<SermonManifest>) {
        self.open = true;
        self.notes = notes.into();
        self.source = notes.trim().into();
        self.manifest = manifest;
        self.verify();
    }

    fn verify(&mut self) {
        self.verification = match &self.manifest {
            Some(manifest) => sermon::verify_manifest(&self.source, manifest),
            None => Verification::default(),
        };
    }

    /// The sermon's title, once slides have been made.
    pub(super) fn title(&self) -> Option<String> {
        self.manifest
            .as_ref()
            .map(|m| m.title.trim().to_owned())
            .filter(|t| !t.is_empty())
    }

    /// The operator's welcome slide, when switched on and not empty.
    fn welcome_slide(&self) -> Option<SermonSlide> {
        let text = self.welcome_text.trim();
        if !self.welcome || text.is_empty() {
            return None;
        }
        let mut blocks = vec![text.to_owned()];
        blocks.extend(
            Some(self.welcome_line.trim())
                .filter(|l| !l.is_empty())
                .map(str::to_owned),
        );
        Some(SermonSlide {
            layout: SermonLayout::Welcome,
            blocks,
            notes: String::new(),
        })
    }

    pub(super) fn style(&self) -> &'static sermon_styles::SermonStyle {
        sermon_styles::style_by_id(&self.style)
            .or_else(|| sermon_styles::style_by_id(DEFAULT_STYLE))
            .expect("default style exists")
    }
}

/// Group label shown on the slide thumbnail.
fn group_label(slide: &SermonSlide) -> String {
    match slide.layout {
        SermonLayout::Scripture => slide
            .blocks
            .first()
            .cloned()
            .unwrap_or_else(|| "Scripture".into()),
        SermonLayout::MainPoint => "Point".into(),
        layout => layout.label().into(),
    }
}

/// Verse text for a lone scripture reference, split into chunks that fit the style.
fn scripture_chunks(
    bible: &Bible,
    index: &canticle_ai::scripture::ScriptureIndex,
    reference: &str,
    style: &sermon_styles::SermonStyle,
    split_long_verses: bool,
) -> Option<Vec<(String, String)>> {
    let found = index.search(reference, None)?;
    let chapter = bible.book_by_id(&found.book_id)?.chapter(found.chapter)?;
    let verses = chapter.verses_in(found.verse_start..=found.verse_end.max(found.verse_start));
    if verses.is_empty() {
        return None;
    }
    // Each chunk with the reference line to show over it.
    let mut chunks: Vec<(String, String)> = Vec::new();
    for verse in verses {
        let text = super::smart::strip_markup(&verse.text);
        let fits = |candidate: &str| {
            sermon_styles::readability_issues(
                style,
                SermonLayout::Scripture,
                &[reference.to_owned(), candidate.to_owned()],
            )
            .is_empty()
        };
        let long = split_verse(&text, VERSE_PART_BUDGET).len() > 1;
        if split_long_verses && (long || !fits(&text)) {
            let parts = fitting_parts(&text, fits);
            let total = parts.len();
            chunks.extend(
                parts
                    .into_iter()
                    .enumerate()
                    .map(|(i, part)| (part_reference(reference, i, total), part)),
            );
            continue;
        }
        match chunks.last_mut() {
            // A part of a split verse keeps its own slide, so its 1/2 stays true.
            Some((label, last)) if label == reference && fits(&format!("{last} {text}")) => {
                last.push(' ');
                last.push_str(&text);
            }
            _ => chunks.push((reference.to_owned(), text)),
        }
    }
    Some(chunks)
}

/// A long verse cut into parts. A style with very large type needs smaller parts than the
/// usual budget.
fn fitting_parts(text: &str, fits: impl Fn(&str) -> bool) -> Vec<String> {
    let usual = split_verse(text, VERSE_PART_BUDGET);
    std::iter::successors(Some(VERSE_PART_BUDGET), |b| Some(b * 3 / 4))
        .take_while(|budget| *budget >= 40)
        .map(|budget| split_verse(text, budget))
        .find(|parts| parts.iter().all(|part| fits(part)))
        .unwrap_or(usual)
}

/// Slides as they will be created: verse text filled in when asked and a Bible is loaded.
/// A small preview of a style's palette: each surface's background with a bar in its text
/// colour and a shorter one in its accent, like a thumbnail of a slide.
fn style_swatch(ui: &mut egui::Ui, style: &sermon_styles::SermonStyle) {
    let surfaces = sermon_styles::swatch(style);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(32.0, 18.0), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    let width = rect.width() / surfaces.len().max(1) as f32;
    for (i, (background, text, accent)) in surfaces.into_iter().enumerate() {
        let cell = egui::Rect::from_min_size(
            rect.min + egui::vec2(i as f32 * width, 0.0),
            egui::vec2(width, rect.height()),
        );
        painter.rect_filled(cell, 0.0, swatch_color(background));
        let inset = cell.width() * 0.2;
        let bar = |y: f32, fraction: f32| {
            egui::Rect::from_min_size(
                egui::pos2(cell.left() + inset, cell.top() + y),
                egui::vec2((cell.width() - 2.0 * inset) * fraction, 2.0),
            )
        };
        painter.rect_filled(bar(6.0, 1.0), 0.0, swatch_color(text));
        painter.rect_filled(bar(11.0, 0.6), 0.0, swatch_color(accent));
    }
    painter.rect_stroke(
        rect,
        2.0,
        egui::Stroke::new(1.0, theme::SEPARATOR),
        egui::StrokeKind::Inside,
    );
}

fn swatch_color(hex: &str) -> egui::Color32 {
    let v = u32::from_str_radix(hex.trim_start_matches('#').get(..6).unwrap_or("000000"), 16)
        .unwrap_or(0);
    egui::Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

fn final_slides(
    manifest: &SermonManifest,
    style: &sermon_styles::SermonStyle,
    bible: Option<(&Bible, &canticle_ai::scripture::ScriptureIndex)>,
    split_long_verses: bool,
) -> Vec<SermonSlide> {
    let mut out = Vec::new();
    for slide in &manifest.slides {
        if let (SermonLayout::Scripture, [reference], Some((bible, index))) =
            (slide.layout, slide.blocks.as_slice(), bible)
        {
            if let Some(chunks) =
                scripture_chunks(bible, index, reference, style, split_long_verses)
            {
                for (label, chunk) in chunks {
                    out.push(SermonSlide {
                        layout: slide.layout,
                        blocks: vec![label, chunk],
                        notes: slide.notes.clone(),
                    });
                }
                continue;
            }
        }
        out.push(slide.clone());
    }
    out
}

/// A new sermon show (not yet saved) from final slides, over `art` backgrounds when given.
pub(super) fn build_show(
    name: &str,
    style: &sermon_styles::SermonStyle,
    slides: &[SermonSlide],
    art: &HashMap<ArtworkKind, Background>,
) -> anyhow::Result<Show> {
    let id = super::uid();
    let layout_id = super::uid();
    let mut show: Show = serde_json::from_value(serde_json::json!({
        "name": name.trim(), "id": id, "category": CATEGORY,
        "settings": {"activeLayout": layout_id, "template": null},
        "timestamps": {"created": std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_millis() as i64},
        "slides": {},
        "layouts": {(layout_id.clone()): {"name": style.name, "notes": "", "slides": []}}
    }))?;
    // One media entry per background used.
    let mut media_ids: HashMap<ArtworkKind, String> = HashMap::new();
    let mut by_path: HashMap<&Path, String> = HashMap::new();
    for (kind, background) in art {
        if let Some(id) = by_path.get(background.path.as_path()) {
            media_ids.insert(*kind, id.clone());
            continue;
        }
        let id = super::uid();
        by_path.insert(background.path.as_path(), id.clone());
        let name = background
            .path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned());
        show.media.insert(id.clone(), serde_json::from_value(serde_json::json!({
            "name": name, "path": background.path.to_string_lossy(),
            "type": if canticle_compositor::background_paint::is_video_path(&background.path.to_string_lossy()) { "video" } else { "image" }
        }))?);
        media_ids.insert(*kind, id);
    }
    let layout = show.layouts.get_mut(&layout_id).expect("layout exists");
    for slide in slides {
        let slide_id = super::uid();
        let mut built = sermon_styles::sermon_slide(style, slide.layout, &slide.blocks);
        let kind = sermon_artwork::kind_for(slide.layout);
        let background = art.get(&kind).zip(media_ids.get(&kind));
        if let Some((background, _)) = background {
            // The solid surface becomes a veil over the artwork, just strong enough to read.
            let (surface, text) = sermon_styles::surface_colors(style, slide.layout);
            let veil = sermon_artwork::scrim(kind, background.mean, text, surface);
            if let Some(first) = built.items.first_mut() {
                first.style = first.style.replace(
                    &format!("background-color:{surface};"),
                    &format!("background-color:{veil};"),
                );
            }
        }
        built.group = Some(group_label(slide));
        built.global_group = Some(match slide.layout {
            SermonLayout::Scripture => "scripture".into(),
            _ => "sermon".into(),
        });
        built.notes = slide.notes.clone();
        let reference = match background {
            Some((_, media)) => serde_json::json!({"id": slide_id, "background": media}),
            None => serde_json::json!({"id": slide_id}),
        };
        layout.slides.push(serde_json::from_value(reference)?);
        show.slides.insert(slide_id, built);
    }
    Ok(show)
}

impl CanticleApp {
    pub(super) fn open_sermon_builder(&mut self) {
        self.sermon.open = true;
        if self.sermon.style.is_empty() {
            self.sermon.style = DEFAULT_STYLE.into();
        }
        if self.sermon.welcome_text.is_empty() {
            self.sermon.welcome_text = "WELCOME".into();
            self.sermon.welcome_line = "THANKS FOR JOINING US".into();
        }
    }

    /// Open the builder with notes from a file and, optionally, a saved AI slide list.
    pub(super) fn open_sermon_builder_from(&mut self, notes: &Path, slides: Option<&Path>) {
        self.open_sermon_builder();
        if let Err(e) = self.load_sermon_files(notes, slides) {
            self.sermon.status = Some(format!("{e:#}"));
        }
    }

    fn load_sermon_files(&mut self, notes: &Path, slides: Option<&Path>) -> anyhow::Result<()> {
        let text = canticle_import::text_lyrics::document_text(notes)?;
        self.sermon.notes = text.clone();
        if let Some(slides) = slides {
            self.sermon.manifest = Some(sermon::parse_manifest(&std::fs::read_to_string(slides)?)?);
            self.sermon.source = text.trim().to_owned();
            self.sermon.verify();
        }
        Ok(())
    }

    fn load_sermon_notes(&mut self) {
        match super::library_import::pick_import_paths(false) {
            Ok(paths) => {
                if let Some(path) = paths.first() {
                    match canticle_import::text_lyrics::document_text(Path::new(path)) {
                        Ok(text) => {
                            self.sermon.notes = text;
                            self.sermon.status = None;
                        }
                        Err(e) => self.sermon.status = Some(format!("{e:#}")),
                    }
                }
            }
            Err(e) => self.sermon.status = Some(format!("{e:#}")),
        }
    }

    pub(super) fn make_sermon_slides(&mut self) {
        let notes = self.sermon.notes.trim().to_owned();
        if notes.is_empty() {
            return;
        }
        match self.ai_chat.request_sermon(&notes) {
            Ok(()) => {
                self.sermon.source = notes;
                self.sermon.status = Some("Making slides…".into());
            }
            Err(e) => self.sermon.status = Some(e),
        }
    }

    fn poll_sermon_reply(&mut self) {
        let Some(reply) = self.ai_chat.take_sermon_reply() else {
            return;
        };
        match reply
            .map_err(anyhow::Error::msg)
            .and_then(|text| sermon::parse_manifest(&text))
        {
            Ok(manifest) => {
                let before = self
                    .sermon
                    .current_manifest()
                    .map(|manifest| {
                        format!(
                            "{} slides, {}",
                            manifest.slides.len(),
                            if manifest.title.trim().is_empty() {
                                "untitled"
                            } else {
                                manifest.title.trim()
                            }
                        )
                    })
                    .unwrap_or_else(|| "no proposed slides".into());
                let previous = self.sermon.current_manifest();
                let identity = self.sermon.identity();
                let after = format!(
                    "{} slides, {}",
                    manifest.slides.len(),
                    if manifest.title.trim().is_empty() {
                        "untitled"
                    } else {
                        manifest.title.trim()
                    }
                );
                let item = if manifest.title.trim().is_empty() {
                    "Sermon".into()
                } else {
                    manifest.title.trim().to_owned()
                };
                let written = manifest.clone();
                self.sermon.manifest = Some(manifest);
                self.sermon.verify();
                self.sermon.status = None;
                self.record_ai_change(super::ai_change_log::NewChange {
                    kind: "sermonSlides",
                    item,
                    what: "Proposed sermon slides".into(),
                    before,
                    after,
                    revert: Some(super::ai_change_log::Revert::SermonManifest {
                        manifest: previous,
                        identity,
                        after: Some(written),
                    }),
                });
            }
            Err(e) => self.sermon.status = Some(format!("{e:#}")),
        }
    }

    fn sermon_bible(
        &mut self,
    ) -> Option<(
        Bible,
        std::sync::Arc<canticle_ai::scripture::ScriptureIndex>,
    )> {
        let (id, bible) = self.bible.clone()?;
        let index = match &self.smart.index {
            Some((built, index)) if *built == id => index.clone(),
            _ => std::sync::Arc::new(canticle_ai::scripture::ScriptureIndex::build(&bible)),
        };
        Some((bible, index))
    }

    fn create_sermon_show(&mut self) -> anyhow::Result<()> {
        let manifest = self
            .sermon
            .manifest
            .clone()
            .ok_or_else(|| anyhow::anyhow!("Make slides first."))?;
        anyhow::ensure!(
            self.sermon.verification.ok(),
            "Fix the highlighted text first: it must match the notes word for word."
        );
        let style = self.sermon.style();
        let bible = if self.sermon.fill_verses {
            self.ready_to_send_scripture().map_err(anyhow::Error::msg)?;
            self.sermon_bible()
        } else {
            None
        };
        let mut slides = final_slides(
            &manifest,
            style,
            bible.as_ref().map(|(b, i)| (b, i.as_ref())),
            self.split_verses.on(),
        );
        slides.splice(0..0, self.sermon.welcome_slide());
        let name = if manifest.title.trim().is_empty() {
            "Sermon".to_owned()
        } else {
            manifest.title.trim().to_owned()
        };
        let show = build_show(&name, style, &slides, &self.sermon.art.chosen())?;
        let paths = self
            .paths
            .as_ref()
            .map_err(|e| anyhow::anyhow!(e.to_string()))?;
        let id = show.id.clone().unwrap_or_default();
        canticle_store::register_new_show(paths, &id, &show, Some(CATEGORY))?;
        self.refresh_listings()?;
        if let Some(index) = self.listing_index_for_show_id(&id) {
            self.select(index);
        }
        let fingerprint = super::ai_change_log::show_fingerprint(&show);
        self.record_ai_change(super::ai_change_log::NewChange {
            kind: "sermonShow",
            item: name.clone(),
            what: "Created a sermon show".into(),
            before: "no show".into(),
            after: name.clone(),
            revert: Some(super::ai_change_log::Revert::CreatedShow {
                id,
                name,
                fingerprint,
            }),
        });
        Ok(())
    }

    /// The builder window; call every frame.
    pub(super) fn sermon_window(&mut self, ctx: &egui::Context) {
        self.poll_sermon_reply();
        self.sermon_artwork_tick(ctx);
        if !self.sermon.open {
            return;
        }
        let mut open = true;
        let mut load = false;
        let mut make = false;
        let mut create = false;
        let pending = self.ai_chat.sermon_pending();
        let bible_name = self.bible.as_ref().map(|(_, b)| b.name.clone());
        egui::Window::new("New Sermon from Notes")
            .open(&mut open)
            .default_size([1040.0, 700.0])
            .collapsible(false)
            .show(ctx, |ui| {
                ui.columns(2, |cols| {
                    let ui = &mut cols[0];
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("Sermon notes").strong());
                        load = ui.small_button("Open Notes File…").on_hover_text(".txt, .md or .rtf (export Word or Pages as Rich Text)").clicked();
                    });
                    egui::ScrollArea::vertical().id_salt("sermon_notes").max_height(540.0).show(ui, |ui| {
                        ui.add(egui::TextEdit::multiline(&mut self.sermon.notes).desired_rows(26).desired_width(f32::INFINITY).hint_text("Paste the sermon notes. Every word on screen will come from here, exactly as written."));
                    });
                    ui.horizontal(|ui| {
                        make = ui.add_enabled(!pending && !self.sermon.notes.trim().is_empty(), egui::Button::new(if self.sermon.manifest.is_some() { "Make Slides Again" } else { "Make Slides" })).clicked();
                        if pending { ui.spinner(); }
                    });
                    ui.label(egui::RichText::new("The AI provider from Settings › Smart splits the notes into slides. Canticle then checks every word against the notes.").size(11.0).color(theme::TEXT_SECONDARY));

                    let ui = &mut cols[1];
                    self.sermon_artwork_ui(ui);
                    self.sermon_slides_ui(ui, bible_name.as_deref(), &mut create);
                });
                if let Some(status) = &self.sermon.status {
                    ui.separator();
                    ui.label(status);
                }
            });
        self.sermon.open = open;
        if load {
            self.load_sermon_notes();
        }
        if make {
            if self.sermon.manifest.is_some() {
                self.pending_ai_confirm =
                    Some(super::ai_change_log::PendingAiConfirm::SermonRemake);
            } else {
                self.make_sermon_slides();
            }
        }
        if create {
            match self.create_sermon_show() {
                Ok(()) => {
                    let mut art = std::mem::take(&mut self.sermon.art);
                    art.reset();
                    let previous = std::mem::take(&mut self.sermon);
                    self.sermon = SermonBuilder {
                        style: previous.style,
                        fill_verses: previous.fill_verses,
                        welcome: previous.welcome,
                        welcome_text: previous.welcome_text,
                        welcome_line: previous.welcome_line,
                        art,
                        ..Default::default()
                    };
                }
                Err(e) => self.sermon.status = Some(format!("{e:#}")),
            }
        }
    }

    fn sermon_slides_ui(&mut self, ui: &mut egui::Ui, bible_name: Option<&str>, create: &mut bool) {
        let b = &mut self.sermon;
        ui.horizontal(|ui| {
            ui.label("Style");
            let current = b.style();
            style_swatch(ui, current);
            egui::ComboBox::from_id_salt("sermon_style")
                .selected_text(current.name)
                .height(420.0)
                .show_ui(ui, |ui| {
                    for style in sermon_styles::styles() {
                        ui.horizontal(|ui| {
                            style_swatch(ui, style);
                            ui.selectable_value(&mut b.style, style.id.to_owned(), style.name);
                        });
                    }
                });
        });
        match bible_name {
            Some(name) => {
                ui.checkbox(
                    &mut b.fill_verses,
                    format!("Fill in verse text from {name} when the notes give only a reference"),
                );
            }
            None => {
                ui.label(
                    egui::RichText::new("Install a Bible to fill in verse text for references.")
                        .size(11.0)
                        .color(theme::TEXT_SECONDARY),
                );
            }
        }
        ui.horizontal(|ui| {
            ui.checkbox(&mut b.welcome, "Start with a welcome slide");
            if b.welcome {
                ui.add(
                    egui::TextEdit::singleline(&mut b.welcome_text)
                        .desired_width(150.0)
                        .hint_text("Greeting"),
                );
                ui.add(
                    egui::TextEdit::singleline(&mut b.welcome_line)
                        .desired_width(240.0)
                        .hint_text("Line beneath (optional)"),
                );
            }
        });
        if let Some(welcome) = b.welcome_slide() {
            for problem in
                sermon_styles::readability_issues(b.style(), welcome.layout, &welcome.blocks)
            {
                ui.label(
                    egui::RichText::new(problem)
                        .size(11.0)
                        .color(theme::SYS_YELLOW),
                );
            }
        }
        ui.separator();
        let Some(manifest) = b.manifest.as_mut() else {
            ui.label(
                egui::RichText::new("Slides appear here for review.").color(theme::TEXT_SECONDARY),
            );
            return;
        };
        let style = sermon_styles::style_by_id(&b.style).unwrap_or(&sermon_styles::styles()[0]);
        let mut changed = false;
        let mut remove = None;
        egui::ScrollArea::vertical()
            .id_salt("sermon_slides")
            .max_height(470.0)
            .show(ui, |ui| {
                for (index, slide) in manifest.slides.iter_mut().enumerate() {
                    ui.push_id(index, |ui| {
                        let ok = b.verification.slide_ok(index);
                        let readability =
                            sermon_styles::readability_issues(style, slide.layout, &slide.blocks);
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new(format!("{}", index + 1)).strong());
                            egui::ComboBox::from_id_salt("layout")
                                .selected_text(slide.layout.label())
                                .show_ui(ui, |ui| {
                                    for layout in SermonLayout::ALL {
                                        changed |= ui
                                            .selectable_value(
                                                &mut slide.layout,
                                                layout,
                                                layout.label(),
                                            )
                                            .changed();
                                    }
                                });
                            let (mark, color) = if !ok {
                                ("Text differs from notes", theme::SYS_RED)
                            } else if !readability.is_empty() {
                                ("Too long", theme::SYS_YELLOW)
                            } else {
                                ("Matches notes", theme::SYS_GREEN)
                            };
                            ui.colored_label(color, mark);
                            if ui.small_button("Remove").clicked() {
                                remove = Some(index);
                            }
                        });
                        for (bi, block) in slide.blocks.iter_mut().enumerate() {
                            let issue = b
                                .verification
                                .issues
                                .iter()
                                .find(|i| i.slide == index && i.block == Some(bi));
                            let edit = egui::TextEdit::multiline(block)
                                .desired_rows(1)
                                .desired_width(f32::INFINITY);
                            let edit = if issue.is_some() {
                                edit.text_color(theme::SYS_RED)
                            } else {
                                edit
                            };
                            changed |= ui.add(edit).changed();
                            if let Some(issue) = issue {
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(
                                        egui::RichText::new(&issue.message)
                                            .size(11.0)
                                            .color(theme::SYS_RED),
                                    );
                                    if let Some(closest) = &issue.closest {
                                        ui.label(
                                            egui::RichText::new(format!(
                                                "Notes: \u{201c}{closest}\u{201d}"
                                            ))
                                            .size(11.0),
                                        );
                                        if ui.small_button("Use notes text").clicked() {
                                            *block = closest.clone();
                                            changed = true;
                                        }
                                    }
                                });
                            }
                        }
                        for issue in b
                            .verification
                            .issues
                            .iter()
                            .filter(|i| i.slide == index && i.block.is_none())
                        {
                            ui.label(
                                egui::RichText::new(&issue.message)
                                    .size(11.0)
                                    .color(theme::SYS_RED),
                            );
                        }
                        for problem in &readability {
                            ui.label(
                                egui::RichText::new(problem)
                                    .size(11.0)
                                    .color(theme::SYS_YELLOW),
                            );
                        }
                        if !slide.notes.trim().is_empty() {
                            ui.label(
                                egui::RichText::new(format!(
                                    "Speaker notes: {}",
                                    slide.notes.trim()
                                ))
                                .size(11.0)
                                .color(theme::TEXT_SECONDARY),
                            );
                        }
                        ui.separator();
                    });
                }
            });
        if let Some(index) = remove {
            manifest.slides.remove(index);
            changed = true;
        }
        if changed {
            b.verify();
        }
        if !b.verification.unused_lines.is_empty() {
            egui::CollapsingHeader::new(format!(
                "{} notes lines are on no slide",
                b.verification.unused_lines.len()
            ))
            .id_salt("sermon_unused")
            .show(ui, |ui| {
                for line in &b.verification.unused_lines {
                    ui.label(
                        egui::RichText::new(line)
                            .size(11.0)
                            .color(theme::TEXT_SECONDARY),
                    );
                }
            });
        }
        let count = b.manifest.as_ref().map_or(0, |m| m.slides.len());
        let ok = b.verification.ok() && count > 0;
        let count = count + usize::from(b.welcome_slide().is_some());
        ui.horizontal(|ui| {
            *create = ui
                .add_enabled(
                    ok,
                    egui::Button::new(format!("Create Show ({count} slides)")),
                )
                .on_disabled_hover_text(
                    "Every highlighted block must match the notes word for word.",
                )
                .clicked();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest() -> SermonManifest {
        SermonManifest {
            title: "Abundant Grace".into(),
            slides: vec![
                SermonSlide {
                    layout: SermonLayout::Title,
                    blocks: vec!["Abundant Grace".into()],
                    notes: String::new(),
                },
                SermonSlide {
                    layout: SermonLayout::Scripture,
                    blocks: vec!["Psalm 100:4 KJV".into()],
                    notes: String::new(),
                },
                SermonSlide {
                    layout: SermonLayout::MainPoint,
                    blocks: vec!["Gratitude changes our perspective.".into()],
                    notes: "Illustration: the farmer".into(),
                },
                SermonSlide {
                    layout: SermonLayout::Blank,
                    blocks: vec![],
                    notes: String::new(),
                },
            ],
        }
    }

    fn bible() -> Bible {
        serde_json::from_value(serde_json::json!({
            "name": "Test KJV",
            "books": [{"number": 19, "name": "Psalms", "id": "PSA", "chapters": [{"number": 100, "verses": [
                {"number": 4, "text": "Enter into his gates with thanksgiving, and into his courts with praise: be thankful unto him, and bless his name."},
                {"number": 5, "text": "For the LORD is good; his mercy is everlasting; and his truth endureth to all generations."}
            ]}]}]
        }))
        .unwrap()
    }

    #[test]
    fn a_verse_too_long_for_one_slide_is_split_and_marked() {
        let style = sermon_styles::style_by_id("refined-minimalism").unwrap();
        let long = "and they shall walk in the light of the Lord, ".repeat(20);
        let mut bible = bible();
        bible.books[0].chapters[0].verses[0].text = long.trim().to_string();
        let index = canticle_ai::scripture::ScriptureIndex::build(&bible);
        let scripture = |split| {
            final_slides(&manifest(), style, Some((&bible, &index)), split)
                .into_iter()
                .filter(|s| s.layout == SermonLayout::Scripture)
                .collect::<Vec<_>>()
        };

        let whole = scripture(false);
        assert_eq!(whole.len(), 1);
        assert_eq!(whole[0].blocks, ["Psalm 100:4 KJV", long.trim()]);

        let parts = scripture(true);
        assert!(parts.len() > 1, "{parts:?}");
        for (index, part) in parts.iter().enumerate() {
            assert_eq!(
                part.blocks[0],
                format!("Psalm 100:4 KJV ({}/{})", index + 1, parts.len())
            );
            assert!(
                sermon_styles::readability_issues(style, part.layout, &part.blocks).is_empty(),
                "{part:?}"
            );
        }
        let words = parts
            .iter()
            .flat_map(|p| p.blocks[1].split_whitespace())
            .count();
        assert_eq!(words, long.split_whitespace().count());
    }

    #[test]
    fn builds_a_sermon_show_with_notes_groups_and_exact_text() {
        let style = sermon_styles::style_by_id("cinematic").unwrap();
        let show =
            build_show("Abundant Grace", style, &manifest().slides, &HashMap::new()).unwrap();
        assert!(show.media.is_empty());
        assert_eq!(show.category.as_deref(), Some(CATEGORY));
        let cursor = canticle_model::LayoutCursor::new(&show).unwrap();
        let slides = cursor.resolve_all(&show);
        assert_eq!(slides.len(), 4);
        assert_eq!(slides[1].slide.group.as_deref(), Some("Psalm 100:4 KJV"));
        assert_eq!(slides[2].slide.notes, "Illustration: the farmer");
        let text: Vec<String> = slides[2]
            .slide
            .items
            .iter()
            .flat_map(|i| i.lines.iter().flatten())
            .map(|l| l.text.iter().map(|r| r.value.as_str()).collect())
            .collect();
        assert_eq!(text, ["Gratitude changes our perspective."]);
        assert_eq!(
            super::super::auto_advance::advance_mode(&show, &cursor.layout_id),
            super::super::auto_advance::AdvanceMode::Smart
        );
    }

    #[test]
    fn artwork_becomes_slide_backgrounds_under_a_readability_veil() {
        let style = sermon_styles::style_by_id("vintage-harvest").unwrap();
        let mut art = HashMap::new();
        art.insert(
            ArtworkKind::Title,
            Background {
                path: "/tmp/Sermon Art/title.png".into(),
                mean: Some([20, 20, 20]),
            },
        );
        art.insert(
            ArtworkKind::Content,
            Background {
                path: "/tmp/Sermon Art/content.png".into(),
                mean: Some([240, 235, 220]),
            },
        );
        let show = build_show("Abundant Grace", style, &manifest().slides, &art).unwrap();
        assert_eq!(show.media.len(), 2);
        let layout = show.layouts.values().next().unwrap();
        let path_of = |i: usize| {
            layout.slides[i]
                .background
                .as_ref()
                .and_then(|id| show.media.get(id))
                .and_then(|m| m.path.clone())
        };
        assert_eq!(path_of(0).as_deref(), Some("/tmp/Sermon Art/title.png"));
        assert_eq!(
            path_of(1).as_deref(),
            Some("/tmp/Sermon Art/content.png"),
            "scripture uses the content art"
        );
        let first_item = |i: usize| show.slides[&layout.slides[i].id].items[0].style.clone();
        // Olive title text on dark art: a strong parchment veil. Parchment scripture text on light art: strong olive veil.
        assert!(
            first_item(0).contains("background-color:#E4D6BA"),
            "{}",
            first_item(0)
        );
        assert!(
            first_item(1).contains("background-color:#393D2A"),
            "{}",
            first_item(1)
        );
        assert!(
            !first_item(0).contains("background-color:#E4D6BA;"),
            "partly transparent, not solid"
        );
        let cursor = canticle_model::LayoutCursor::new(&show).unwrap();
        let text: Vec<String> = cursor.resolve_all(&show)[2]
            .slide
            .items
            .iter()
            .flat_map(|i| i.lines.iter().flatten())
            .map(|l| l.text.iter().map(|r| r.value.as_str()).collect())
            .collect();
        assert_eq!(
            text,
            ["Gratitude changes our perspective."],
            "the words are unchanged"
        );
    }

    #[test]
    fn a_motion_loop_is_one_video_behind_every_slide() {
        let style = sermon_styles::style_by_id("cinematic").unwrap();
        let video = Background {
            path: "/tmp/Loops/Moody Clouds.mp4".into(),
            mean: Some([30, 40, 70]),
        };
        let art: HashMap<_, _> = ArtworkKind::ALL
            .iter()
            .map(|k| (*k, video.clone()))
            .collect();
        let show = build_show("Abundant Grace", style, &manifest().slides, &art).unwrap();
        assert_eq!(show.media.len(), 1, "one media entry shared by every slide");
        let (id, media) = show.media.iter().next().unwrap();
        assert_eq!(media.media_type, Some(canticle_model::MediaType::Video));
        let layout = show.layouts.values().next().unwrap();
        assert!(layout
            .slides
            .iter()
            .all(|s| s.background.as_deref() == Some(id.as_str())));
    }

    #[test]
    fn the_welcome_slide_comes_first_and_only_when_switched_on() {
        let mut builder = SermonBuilder {
            welcome_text: " WELCOME ".into(),
            welcome_line: "".into(),
            ..Default::default()
        };
        assert_eq!(builder.welcome_slide(), None);
        builder.welcome = true;
        assert_eq!(builder.welcome_slide().unwrap().blocks, ["WELCOME"]);
        builder.welcome_line = "THANKS FOR JOINING US".into();
        let welcome = builder.welcome_slide().unwrap();
        assert_eq!(
            (welcome.layout, welcome.blocks.len()),
            (SermonLayout::Welcome, 2)
        );
        builder.welcome_text = "  ".into();
        assert_eq!(
            builder.welcome_slide(),
            None,
            "an empty greeting adds nothing"
        );
    }

    #[test]
    fn fills_lone_references_from_the_bible_only_when_asked() {
        let style = sermon_styles::style_by_id("refined-minimalism").unwrap();
        let bible = bible();
        let index = canticle_ai::scripture::ScriptureIndex::build(&bible);
        let without = final_slides(&manifest(), style, None, true);
        assert_eq!(without[1].blocks, ["Psalm 100:4 KJV"]);
        let with = final_slides(&manifest(), style, Some((&bible, &index)), true);
        assert_eq!(with[1].blocks[0], "Psalm 100:4 KJV");
        assert!(
            with[1].blocks[1].starts_with("Enter into his gates"),
            "{:?}",
            with[1].blocks
        );
        assert_eq!(with.len(), 4);
    }
}

#[cfg(test)]
mod demo {
    use super::*;

    /// Writes one demo sermon per style into `PROWORSHIP_SERMON_DEMO` (a scratch data folder).
    #[test]
    #[ignore = "writes demo shows for screenshots"]
    fn write_demo_sermons() {
        let dir = std::path::PathBuf::from(
            std::env::var("PROWORSHIP_SERMON_DEMO").expect("set PROWORSHIP_SERMON_DEMO"),
        );
        let paths = canticle_store::DataPaths {
            config_dir: dir.clone(),
            data_dir: dir,
        };
        let slides = vec![
            SermonSlide { layout: SermonLayout::Welcome, blocks: vec!["WELCOME".into(), "THANKS FOR JOINING US".into()], notes: String::new() },
            SermonSlide { layout: SermonLayout::Title, blocks: vec!["Abundant Grace".into(), "Psalm 100".into()], notes: String::new() },
            SermonSlide { layout: SermonLayout::Scripture, blocks: vec!["Psalm 100:4 KJV".into(), "Enter into his gates with thanksgiving, and into his courts with praise: be thankful unto him, and bless his name.".into()], notes: String::new() },
            SermonSlide { layout: SermonLayout::MainPoint, blocks: vec!["Gratitude changes our perspective.".into()], notes: "Illustration: the farmer and the drought".into() },
            SermonSlide { layout: SermonLayout::HeadingBullets, blocks: vec!["Living with Gratitude".into(), "Remember His goodness".into(), "Recognize His provision".into(), "Respond with thanksgiving".into()], notes: String::new() },
            SermonSlide { layout: SermonLayout::Quote, blocks: vec!["Amazing grace! how sweet the sound".into(), "John Newton".into()], notes: String::new() },
            SermonSlide { layout: SermonLayout::Closing, blocks: vec!["Go in peace.".into()], notes: String::new() },
        ];
        for style in [
            "vintage-harvest",
            "vintage-botanical",
            "cinematic",
            "modern-editorial",
        ] {
            let style = sermon_styles::style_by_id(style).unwrap();
            let show = build_show(
                &format!("00 Sermon {}", style.name),
                style,
                &slides,
                &HashMap::new(),
            )
            .unwrap();
            canticle_store::register_new_show(
                &paths,
                show.id.as_deref().unwrap(),
                &show,
                Some(CATEGORY),
            )
            .unwrap();
        }
        // The same sermon over stand-in artwork (a dark textured gradient), to check layering.
        let art_dir = paths.data_dir.join("Sermon Art");
        std::fs::create_dir_all(&art_dir).unwrap();
        let mut art = HashMap::new();
        for (kind, tint) in [
            (ArtworkKind::Title, [70u8, 60, 40]),
            (ArtworkKind::Content, [40, 45, 35]),
            (ArtworkKind::Section, [60, 35, 30]),
        ] {
            let image = image::RgbImage::from_fn(1344, 768, |x, y| {
                let wave = (((x as f32 / 40.0).sin() + (y as f32 / 33.0).cos()) * 18.0) as i16;
                let edge = ((x.min(1343 - x).min(y.min(767 - y)) as f32 / 4.0).min(60.0)) as i16;
                image::Rgb(tint.map(|c| (c as i16 + wave + 60 - edge).clamp(0, 255) as u8))
            });
            let path = art_dir.join(format!("demo-{kind:?}.png"));
            image.save(&path).unwrap();
            let bytes = std::fs::read(&path).unwrap();
            art.insert(
                kind,
                Background {
                    path,
                    mean: sermon_artwork::mean_color(&bytes),
                },
            );
        }
        for style in ["vintage-harvest", "cinematic"] {
            let style = sermon_styles::style_by_id(style).unwrap();
            let show = build_show(
                &format!("00 Sermon {} Art", style.name),
                style,
                &slides,
                &art,
            )
            .unwrap();
            canticle_store::register_new_show(
                &paths,
                show.id.as_deref().unwrap(),
                &show,
                Some(CATEGORY),
            )
            .unwrap();
        }
        // Over a motion loop, sampled the same way as in the window (needs ffmpeg).
        if let Some(video) = std::env::var_os("PROWORSHIP_SERMON_MOTION") {
            let mut motion = sermon_artwork::SermonArt::default();
            motion.motion = Some(
                sermon_artwork::sample_motion_now(video.into()).expect("sample the motion loop"),
            );
            for style in ["cinematic", "vintage-harvest"] {
                let style = sermon_styles::style_by_id(style).unwrap();
                let show = build_show(
                    &format!("00 Sermon {} Motion", style.name),
                    style,
                    &slides,
                    &motion.chosen(),
                )
                .unwrap();
                canticle_store::register_new_show(
                    &paths,
                    show.id.as_deref().unwrap(),
                    &show,
                    Some(CATEGORY),
                )
                .unwrap();
            }
        }
    }
}
