//! Task #10 demo: text visibly shrinking/growing to fill its box as content changes,
//! using the real `proworship_model::autosize` binary search (ported from the real app's
//! `autosize.ts`) with egui's own font layout as the `measure` closure - proving the
//! ported search converges correctly against a real text-shaping backend, not just the
//! synthetic linear model used in `proworship-model`'s unit tests.

use eframe::egui;
use egui::{Color32, FontId, Pos2, Rect, Stroke, Vec2};
use proworship_model::{autosize, AutosizeType, MAX_FONT_SIZE};

struct App {
    text: String,
    fit: AutosizeType,
    fit_label: &'static str,
    box_size: Vec2,
}

impl Default for App {
    fn default() -> Self {
        Self {
            text: "Hallelujah, praise the One who set me free".to_string(),
            fit: AutosizeType::ShrinkToFit,
            fit_label: "shrinkToFit",
            box_size: Vec2::new(500.0, 160.0),
        }
    }
}

/// Measures `text` set at `font_size` using egui's real font metrics - the same
/// measurement backend the control-window editor itself uses, so this demo exercises the
/// identical code path a real Editbox text item would.
fn measure(ui: &egui::Ui, text: &str, font_size: f64) -> (f64, f64) {
    let galley = ui.fonts_mut(|f| {
        f.layout_no_wrap(
            text.to_string(),
            FontId::proportional(font_size as f32),
            Color32::WHITE,
        )
    });
    (galley.rect.width() as f64, galley.rect.height() as f64)
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        ui.heading("Task #10: text auto-fit (shrink/grow-to-fit)");
        ui.horizontal(|ui| {
            ui.label("Text fit:");
            if ui
                .selectable_label(self.fit_label == "shrinkToFit", "shrinkToFit")
                .clicked()
            {
                self.fit = AutosizeType::ShrinkToFit;
                self.fit_label = "shrinkToFit";
            }
            if ui
                .selectable_label(self.fit_label == "growToFit", "growToFit")
                .clicked()
            {
                self.fit = AutosizeType::GrowToFit;
                self.fit_label = "growToFit";
            }
        });
        ui.horizontal(|ui| {
            ui.label("Box width:");
            ui.add(egui::Slider::new(&mut self.box_size.x, 100.0..=1200.0));
            ui.label("Box height:");
            ui.add(egui::Slider::new(&mut self.box_size.y, 40.0..=600.0));
        });
        ui.text_edit_singleline(&mut self.text);
        ui.separator();

        let item_font_size = Some(64.0); // the style's own authored font-size, used as growToFit's ceiling
        let opts = proworship_model::auto_size_options(self.fit, item_font_size, true);

        let text = self.text.clone();
        let fit = self.fit;
        let box_w = self.box_size.x as f64;
        let box_h = self.box_size.y as f64;
        let fitted = autosize(
            fit,
            Some(opts.default_font_size),
            opts.max_font_size.or(Some(MAX_FONT_SIZE)),
            None,
            box_w,
            box_h,
            |size| measure(ui, &text, size),
        );

        ui.label(format!("Fitted font size: {fitted:.1}px"));

        let rect = Rect::from_min_size(ui.cursor().min, self.box_size);
        let painter = ui.painter().clone();
        painter.rect_filled(rect, 2.0, Color32::from_black_alpha(200));
        painter.rect_stroke(
            rect,
            2.0,
            Stroke::new(1.0, Color32::from_gray(90)),
            egui::StrokeKind::Outside,
        );

        let galley = ui.fonts_mut(|f| {
            f.layout_no_wrap(
                self.text.clone(),
                FontId::proportional(fitted as f32),
                Color32::WHITE,
            )
        });
        painter.galley(
            Pos2::new(rect.left() + 4.0, rect.top() + 4.0),
            galley,
            Color32::WHITE,
        );

        ui.allocate_rect(rect, egui::Sense::hover());
    }
}

fn main() -> eframe::Result<()> {
    eframe::run_native(
        "FreeShow autosize demo (task #10)",
        eframe::NativeOptions::default(),
        Box::new(|_cc| Ok(Box::new(App::default()))),
    )
}
