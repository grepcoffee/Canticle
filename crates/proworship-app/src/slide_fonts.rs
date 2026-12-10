use std::sync::Arc;

use egui::epaint::text::{FontInsert, FontProvider};
use egui::{FontData, FontFamily, FontId};
use proworship_compositor::lyric_fonts;
use proworship_styles::{declaration, first_font_family};

const REGULAR_PREFIX: &str = "slide-font:";
const BOLD_PREFIX: &str = "slide-font-bold:";

struct SlideFontProvider;

impl FontProvider for SlideFontProvider {
    fn fonts_for_family(&self, family: &FontFamily) -> Vec<FontInsert> {
        let FontFamily::Name(name) = family else {
            return Vec::new();
        };
        let (families, bold) = if let Some(families) = name.strip_prefix(BOLD_PREFIX) {
            (families, true)
        } else if let Some(families) = name.strip_prefix(REGULAR_PREFIX) {
            (families, false)
        } else {
            return Vec::new();
        };
        lyric_fonts::font_data(families, bold)
            .map(|(bytes, index)| {
                FontInsert::new(
                    name,
                    FontData::from_blob(Arc::new(bytes), index),
                    Vec::new(),
                )
            })
            .into_iter()
            .collect()
    }
}

pub fn install(ctx: &egui::Context) {
    ctx.add_font_provider(Arc::new(SlideFontProvider));
    ctx.data_mut(|data| data.insert_temp(egui::Id::unique(REGULAR_PREFIX), true));
}

pub(crate) fn font_id(ctx: &egui::Context, style: &str, size: f32) -> FontId {
    let Some(families) = declaration(style, "font-family") else {
        return FontId::proportional(size);
    };
    let family = first_font_family(families);
    if family == "monospace" {
        return FontId::monospace(size);
    }
    let registered = ctx.data(|data| {
        data.get_temp(egui::Id::unique(REGULAR_PREFIX))
            .unwrap_or(false)
    });
    if !registered
        || (lyric_fonts::recommendation(families).is_none()
            && !lyric_fonts::system_families()
                .iter()
                .any(|name| name == family))
    {
        return FontId::proportional(size);
    }
    let bold = declaration(style, "font-weight").is_some_and(|weight| {
        matches!(weight, "bold" | "bolder") || weight.parse::<u16>().is_ok_and(|n| n >= 600)
    });
    let prefix = if bold { BOLD_PREFIX } else { REGULAR_PREFIX };
    FontId::new(size, FontFamily::Name(format!("{prefix}{families}").into()))
}

pub(crate) fn picker(ui: &mut egui::Ui, current: &str) -> Option<&'static str> {
    let mut choice = None;
    let name = lyric_fonts::recommendation(current)
        .map(|font| font.name)
        .unwrap_or_else(|| match first_font_family(current) {
            "" | "sans-serif" => "Default",
            "monospace" => "Monospace",
            family => family,
        });
    egui::ComboBox::from_id_salt("slide_font")
        .selected_text(name)
        .width(140.0)
        .show_ui(ui, |ui| {
            ui.weak("Recommended for lyrics");
            for font in &lyric_fonts::RECOMMENDED {
                let available = lyric_fonts::installed(font);
                let response = ui.add_enabled(
                    available,
                    egui::Button::selectable(name == font.name, font.name),
                );
                let response = if available {
                    response
                } else {
                    response.on_disabled_hover_text("Not installed — download from the font’s site")
                };
                if response.clicked() {
                    choice = Some(font.css_family);
                }
            }
            ui.separator();
            for (label, family) in [("Default", "sans-serif"), ("Monospace", "monospace")] {
                if ui.selectable_label(name == label, label).clicked() {
                    choice = Some(family);
                }
            }
            for family in lyric_fonts::system_families() {
                if ui.selectable_label(name == family, family).clicked() {
                    choice = Some(family.as_str());
                }
            }
        });
    choice
}
