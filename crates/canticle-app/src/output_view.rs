//! Shared compositor presentation for native output windows and the operator preview.
//!
//! Each surface owns separate GPU resources. Video decoders and particle simulations
//! therefore run independently; this is a content preview, not a frame-synchronized
//! capture of the output. Sharing a composited texture is a future improvement.

use canticle_compositor::{
    background_paint::{is_video_path, BackgroundOutputCallback},
    effects_paint::{EffectKind, EffectsOutputCallback},
    output_paint::SlideOutputCallback,
    overlay_paint::OverlayOutputCallback,
    scene_paint::SceneOutputCallback,
    transition_paint::{SlideSnapshot, TransitionOutputCallback},
    visuals_paint::{VisualLayerFrame, VisualsOutputCallback},
};
use eframe::{egui, egui_wgpu};

pub(super) fn preview_resource_key(output: Option<egui::ViewportId>) -> u64 {
    match output {
        Some(id) => egui::Id::unique(("output_preview", id)).value(),
        None => egui::Id::unique("output_preview_blank").value(),
    }
}

pub(super) fn paint(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    output: &super::OutputWindow,
    format: Option<eframe::wgpu::TextureFormat>,
    resource_key: u64,
) {
    paint_layers(ui, rect, output, format, resource_key, &[], false);
}

/// An audience output or the operator preview: `paint` plus Draw's marks, which the
/// stage display and slide thumbnails never show.
pub(super) fn paint_live(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    output: &super::OutputWindow,
    format: Option<eframe::wgpu::TextureFormat>,
    resource_key: u64,
    visuals: &[VisualLayerFrame],
    override_slide_backgrounds: bool,
) {
    paint_layers(
        ui,
        rect,
        output,
        format,
        resource_key,
        visuals,
        override_slide_backgrounds,
    );
    if rect.is_positive() && ui.is_rect_visible(rect) {
        super::draw::paint_output(ui, rect, output);
    }
}

fn paint_layers(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    output: &super::OutputWindow,
    format: Option<eframe::wgpu::TextureFormat>,
    resource_key: u64,
    visuals: &[VisualLayerFrame],
    override_slide_backgrounds: bool,
) {
    if !rect.is_positive() || !ui.is_rect_visible(rect) {
        return;
    }
    let visuals = if output.look.background { visuals } else { &[] };
    paint_slide(
        ui,
        rect,
        output,
        format,
        resource_key,
        visuals,
        override_slide_backgrounds && !visuals.is_empty(),
    );
    let message = output
        .message_text_items
        .first()
        .map(|item| item.text.as_str())
        .filter(|text| output.look.messages && !text.trim().is_empty());
    super::countdowns::paint(
        ui,
        rect,
        &output.countdowns,
        message.map(|_| super::messages::BAND_Y),
    );
    if let Some(message) = message {
        super::messages::paint(ui, rect, message);
    }
}

/// Native lyric columns ease for 0.52 s after a line change.
pub(super) fn native_lyrics_animating(output: &super::OutputWindow) -> bool {
    native_lyrics_active(output)
        && output
            .native_lyrics_started
            .is_some_and(|started| started.elapsed().as_secs_f32() < 0.52)
}

fn native_lyrics_active(output: &super::OutputWindow) -> bool {
    output.look.slide
        && output.slide_is_song
        && output
            .native_lyrics_index
            .is_some_and(|index| {
                output.native_lyrics_blocks.get(index).is_some_and(|text| {
                    !text.trim().is_empty()
                        || output.native_lyrics_suppressed.get(index).copied().unwrap_or(false)
                })
            })
        // Native lyrics are a single animated column. A theme with multiple text
        // boxes (for example lyrics plus a reference) must stay on the compositor
        // path so each box keeps its own position, alignment, and styling.
        && output.native_lyrics_theme.as_ref().is_none_or(|items| {
            items
                .iter()
                .filter(|item| {
                    matches!(item.item_type, None | Some(canticle_model::ItemType::Text))
                })
                .count()
                <= 1
        })
        && output
            .slide_items
            .iter()
            .filter(|item| {
                matches!(item.item_type, None | Some(canticle_model::ItemType::Text))
            })
            .count()
            <= 1
        && (output.look.native_lyrics || output.native_lyrics_effect != "none")
}

#[derive(PartialEq, serde::Serialize, serde::Deserialize, Clone)]
pub(super) struct NativeLyricsTextSnapshot {
    pub text: String,
    pub theme: Option<Vec<canticle_model::Item>>,
}

pub(super) fn native_lyrics_text_snapshot(
    output: &super::OutputWindow,
) -> Option<NativeLyricsTextSnapshot> {
    if !native_lyrics_active(output) {
        return None;
    }
    let index = output.native_lyrics_index?;
    let text = output.native_lyrics_blocks.get(index)?.trim();
    (!text.is_empty()).then(|| NativeLyricsTextSnapshot {
        text: text.to_owned(),
        theme: output.native_lyrics_theme.clone(),
    })
}

/// Paint the opt-in native lyric column after the GPU background/effects and before
/// persistent overlays. This intentionally uses egui's native painter: it is captured
/// by the same audience window/NDI path, while avoiding a browser or a second process.
fn paint_native_lyrics(ui: &mut egui::Ui, rect: egui::Rect, output: &super::OutputWindow) {
    paint_native_lyrics_with_opacity(ui, rect, output, 1.0);
}

pub(super) fn paint_native_lyrics_text(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    snapshot: &NativeLyricsTextSnapshot,
    opacity: f32,
) {
    let (style, align, shadow) = native_lyrics_style_from(snapshot.theme.as_deref());
    let reference_size = canticle_styles::declaration(&style, "font-size")
        .and_then(|value| value.strip_suffix("px"))
        .and_then(|value| value.trim().parse::<f32>().ok())
        .filter(|size| *size > 0.0)
        .unwrap_or(100.0);
    let size = (reference_size * rect.height() / 1080.0).clamp(24.0, 180.0);
    let base_color = canticle_styles::parse_hex_color(&style)
        .map(|[r, g, b]| egui::Color32::from_rgb(r, g, b))
        .unwrap_or(egui::Color32::WHITE);
    let color = egui::Color32::from_rgba_unmultiplied(
        base_color.r(),
        base_color.g(),
        base_color.b(),
        (f32::from(base_color.a()) * opacity).clamp(0.0, 255.0) as u8,
    );
    let mut job = egui::text::LayoutJob {
        halign: match align.as_str() {
            "left" | "start" => egui::Align::Min,
            "right" | "end" => egui::Align::Max,
            _ => egui::Align::Center,
        },
        ..Default::default()
    };
    job.wrap.max_width = (rect.width() * 0.82).max(1.0);
    job.wrap.break_anywhere = true;
    job.append(
        &snapshot.text,
        0.0,
        egui::TextFormat::simple(
            canticle_app::slide_fonts::font_id(ui.ctx(), &style, size),
            color,
        ),
    );
    let galley = ui.painter().layout_job(job);
    let x = match align.as_str() {
        "left" | "start" => rect.left() + rect.width() * 0.09,
        "right" | "end" => rect.right() - rect.width() * 0.09 - galley.size().x,
        _ => rect.center().x - galley.size().x / 2.0,
    };
    let pos = egui::pos2(x, rect.center().y - galley.size().y / 2.0);
    if let Some((offset_x, offset_y, shadow_color)) = shadow {
        let shadow_color = shadow_color.gamma_multiply(opacity);
        ui.painter().galley(
            pos + egui::vec2(offset_x, offset_y),
            ui.painter().layout_job({
                let mut shadow_job = egui::text::LayoutJob {
                    halign: match align.as_str() {
                        "left" | "start" => egui::Align::Min,
                        "right" | "end" => egui::Align::Max,
                        _ => egui::Align::Center,
                    },
                    ..Default::default()
                };
                shadow_job.wrap.max_width = (rect.width() * 0.82).max(1.0);
                shadow_job.wrap.break_anywhere = true;
                shadow_job.append(
                    &snapshot.text,
                    0.0,
                    egui::TextFormat::simple(
                        canticle_app::slide_fonts::font_id(ui.ctx(), &style, size),
                        shadow_color,
                    ),
                );
                shadow_job
            }),
            shadow_color,
        );
    }
    ui.painter().galley(pos, galley, color);
}

fn paint_native_lyrics_with_opacity(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    output: &super::OutputWindow,
    opacity_multiplier: f32,
) {
    let Some(current) = output.native_lyrics_index else {
        return;
    };
    if output
        .native_lyrics_blocks
        .get(current)
        .is_none_or(|text| text.trim().is_empty())
    {
        return;
    }
    let visible: Vec<(usize, &str)> = output
        .native_lyrics_blocks
        .iter()
        .enumerate()
        .filter_map(|(index, text)| (!text.trim().is_empty()).then_some((index, text.as_str())))
        .collect();
    let active = visible
        .iter()
        .rposition(|(index, _)| *index <= current)
        .unwrap_or(0);
    if visible.is_empty() {
        return;
    }
    let previous = output
        .native_lyrics_previous
        .and_then(|index| {
            visible
                .iter()
                .rposition(|(visible_index, _)| *visible_index <= index)
        })
        .unwrap_or(active);
    let (t, animating) = output
        .native_lyrics_started
        .map(|started| {
            let t = (started.elapsed().as_secs_f32() / 0.52).clamp(0.0, 1.0);
            (t * t * (3.0 - 2.0 * t), t < 1.0)
        })
        .unwrap_or((1.0, false));
    if animating {
        ui.ctx().request_repaint();
    }
    let center = rect.center().y;
    let (style, align, shadow) = native_lyrics_style(output);
    let reference_size = canticle_styles::declaration(&style, "font-size")
        .and_then(|value| value.strip_suffix("px"))
        .and_then(|value| value.trim().parse::<f32>().ok())
        .filter(|size| *size > 0.0)
        .unwrap_or(100.0);
    let mut font_size = (reference_size * rect.height() / 1080.0).clamp(24.0, 180.0);
    let base_color = canticle_styles::parse_hex_color(&style)
        .map(|[r, g, b]| egui::Color32::from_rgb(r, g, b))
        .unwrap_or(egui::Color32::WHITE);
    let font_id = |size: f32| canticle_app::slide_fonts::font_id(ui.ctx(), &style, size);
    let painter = ui.painter().with_clip_rect(rect);
    let layout = |text: &str, size: f32, color: egui::Color32| {
        let mut job = egui::text::LayoutJob {
            halign: match align.as_str() {
                "left" | "start" => egui::Align::Min,
                "right" | "end" => egui::Align::Max,
                _ => egui::Align::Center,
            },
            ..Default::default()
        };
        job.wrap.max_width = (rect.width() * 0.82).max(1.0);
        job.wrap.break_anywhere = true;
        job.append(text, 0.0, egui::TextFormat::simple(font_id(size), color));
        painter.layout_job(job)
    };
    if let Some(active_text) = output
        .native_lyrics_blocks
        .get(current)
        .filter(|text| !text.trim().is_empty())
    {
        let active_height = layout(active_text, font_size, base_color).size().y;
        let max_height = rect.height() * 0.34;
        if active_height > max_height {
            font_size = (font_size * max_height / active_height).max(18.0);
        }
    }
    let line_gap = visible
        .iter()
        .enumerate()
        .filter(|(position, _)| (*position as isize - active as isize).unsigned_abs() <= 2)
        .map(|(_, (_, text))| layout(text, font_size, base_color).size().y + 12.0)
        .fold(font_size * 1.25, f32::max);
    let focus = previous as f32 + (active as f32 - previous as f32) * t;
    for (position, (_, text)) in visible.iter().enumerate() {
        let distance = position as f32 - focus;
        if distance.abs() > 2.1 {
            continue;
        }
        let opacity = if distance.abs() < 0.05 {
            1.0
        } else {
            (0.42 / (distance.abs() + 0.35)).clamp(0.12, 0.48)
        };
        let effect = output.native_lyrics_effect.as_str();
        let depth = distance.abs();
        let scale = match effect {
            "space" => (1.0 - depth * 0.14).clamp(0.52, 1.0),
            "tunnel" => (1.0 / (1.0 + depth * 0.42)).clamp(0.36, 1.0),
            _ => 1.0,
        };
        let color = egui::Color32::from_rgba_unmultiplied(
            base_color.r(),
            base_color.g(),
            base_color.b(),
            (opacity * opacity_multiplier * f32::from(base_color.a())) as u8,
        );
        let galley = layout(text, font_size * scale, color);
        let desired_offset = (position as f32 * 1.9).sin() * rect.width() * 0.16;
        let max_offset = ((rect.width() - galley.size().x) / 2.0 - rect.width() * 0.09).max(0.0);
        let x = match effect {
            "space" => rect.center().x + desired_offset.clamp(-max_offset, max_offset),
            _ => rect.center().x,
        };
        let x = match align.as_str() {
            "left" | "start" => rect.left() + rect.width() * 0.09,
            "right" | "end" => rect.right() - rect.width() * 0.09 - galley.size().x,
            _ => x - galley.size().x / 2.0,
        };
        let pos = egui::pos2(x, center + distance * line_gap - galley.size().y / 2.0);
        if let Some((offset_x, offset_y, shadow_color)) = shadow {
            let shadow_color = shadow_color.gamma_multiply(opacity * opacity_multiplier);
            let shadow_galley = layout(text, font_size * scale, shadow_color);
            painter.galley(
                pos + egui::vec2(offset_x, offset_y),
                shadow_galley,
                shadow_color,
            );
        }
        painter.galley(pos, galley, color);
    }
}

fn native_lyrics_style(
    output: &super::OutputWindow,
) -> (String, String, Option<(f32, f32, egui::Color32)>) {
    native_lyrics_style_from(output.native_lyrics_theme.as_deref())
}

fn native_lyrics_style_from(
    theme: Option<&[canticle_model::Item]>,
) -> (String, String, Option<(f32, f32, egui::Color32)>) {
    let Some(item) = theme.and_then(|items| {
        items
            .iter()
            .find(|item| matches!(item.item_type, None | Some(canticle_model::ItemType::Text)))
    }) else {
        return (String::new(), "center".into(), None);
    };
    let line = item.lines.as_ref().and_then(|lines| lines.first());
    let style = line
        .and_then(|line| line.text.first())
        .map(|run| format!("{}{}", item.style, run.style))
        .unwrap_or_default();
    let align = line
        .and_then(|line| canticle_styles::declaration(&line.align, "text-align"))
        .unwrap_or("center")
        .to_owned();
    let shadow = canticle_styles::declaration(&style, "text-shadow").and_then(|value| {
        let mut parts = value.split_whitespace();
        let x = parts.next()?.trim_end_matches("px").parse().ok()?;
        let y = parts.next()?.trim_end_matches("px").parse().ok()?;
        let color = parts
            .next()
            .and_then(|color| canticle_styles::parse_hex_color(&format!("color:{color}")))?;
        (parts.next().is_none()).then_some((
            x,
            y,
            egui::Color32::from_rgb(color[0], color[1], color[2]),
        ))
    });
    (style, align, shadow)
}

fn paint_slide(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    output: &super::OutputWindow,
    format: Option<eframe::wgpu::TextureFormat>,
    resource_key: u64,
    visuals: &[VisualLayerFrame],
    suppress_background: bool,
) {
    let bg = output
        .look
        .bg_color
        .map_or(output.bg, |[r, g, b]| egui::Color32::from_rgb(r, g, b));
    ui.painter().rect_filled(rect, 0.0, bg);
    let Some(format) = format else {
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            "GPU rendering unavailable",
            egui::FontId::proportional(13.0),
            egui::Color32::WHITE,
        );
        return;
    };
    let mut layers = Layers::of(output);
    let native_lyrics = native_lyrics_active(output);
    if suppress_background {
        layers.background_path = None;
    }
    let pixels_per_point = ui.ctx().pixels_per_point();
    let size_px = [
        (rect.width() * pixels_per_point).round().max(1.0) as u32,
        (rect.height() * pixels_per_point).round().max(1.0) as u32,
    ];
    // Keep decoders alive during slide transitions. An empty submission releases
    // playback resources when the deck stops or the Look hides the background.
    ui.painter().add(egui_wgpu::Callback::new_paint_callback(
        rect,
        VisualsOutputCallback {
            resource_key,
            layers: visuals.to_vec(),
            format,
            size_px,
        },
    ));
    if super::visuals::frames_need_repaint(visuals) {
        ui.ctx().request_repaint();
    }
    if let Some(transition) = &output.transition {
        let elapsed = transition.started.elapsed();
        if elapsed < transition.duration {
            let raw_t = (elapsed.as_secs_f32() / transition.duration.as_secs_f32().max(1e-6))
                .clamp(0.0, 1.0);
            let mut outgoing = transition.outgoing.clone();
            if suppress_background || !output.look.background {
                outgoing.background_path = None;
            }
            if native_lyrics {
                // The native column is drawn after the transition snapshot, so keep
                // the snapshot's slide overlays out of the way and paint them below.
                outgoing.overlay_text_items.clear();
                outgoing.overlay_box_items.clear();
            }
            ui.painter().add(egui_wgpu::Callback::new_paint_callback(
                rect,
                TransitionOutputCallback {
                    resource_key,
                    kind: transition.kind,
                    t: canticle_compositor::easing::ease(&transition.easing, raw_t),
                    raw_t,
                    outgoing,
                    incoming: SlideSnapshot {
                        text: if native_lyrics {
                            String::new()
                        } else {
                            layers.text.clone()
                        },
                        items: if native_lyrics {
                            layers
                                .items
                                .iter()
                                .filter(|item| {
                                    !matches!(
                                        item.item_type,
                                        None | Some(canticle_model::ItemType::Text)
                                    )
                                })
                                .cloned()
                                .collect()
                        } else {
                            layers.items.clone()
                        },
                        background_path: layers.background_path.clone(),
                        overlay_text_items: if native_lyrics {
                            Vec::new()
                        } else {
                            layers.text_items.clone()
                        },
                        overlay_box_items: if native_lyrics {
                            Vec::new()
                        } else {
                            layers.box_items.clone()
                        },
                    },
                    effect: layers.effect,
                    format,
                    size_px,
                },
            ));
            ui.ctx().request_repaint();
            if let Some(outgoing_lyrics) = transition.outgoing_native_lyrics.as_ref() {
                if native_lyrics {
                    paint_native_lyrics_text(ui, rect, outgoing_lyrics, 1.0 - raw_t);
                } else {
                    // The outgoing native column is not part of the compositor snapshot;
                    // retain it while the incoming ordinary slide crossfades in.
                    paint_native_lyrics_text(ui, rect, outgoing_lyrics, 1.0 - raw_t);
                }
            }
            if native_lyrics {
                paint_native_lyrics_with_opacity(ui, rect, output, raw_t);
                ui.painter().add(egui_wgpu::Callback::new_paint_callback(
                    rect,
                    OverlayOutputCallback {
                        resource_key,
                        text_items: layers.text_items.clone(),
                        box_items: layers.box_items.clone(),
                        format,
                        size_px,
                    },
                ));
            }
            return;
        }
    }
    // Submit empty layers too: their prepare methods release old decoders and
    // simulations when the operator clears an output layer.
    ui.painter().add(egui_wgpu::Callback::new_paint_callback(
        rect,
        BackgroundOutputCallback {
            resource_key,
            path: layers.background_path.clone(),
            format,
            size_px,
        },
    ));
    if layers.background_path.as_deref().is_some_and(is_video_path) {
        ui.ctx().request_repaint();
    }
    ui.painter().add(egui_wgpu::Callback::new_paint_callback(
        rect,
        EffectsOutputCallback {
            resource_key,
            kind: layers.effect,
            format,
            size_px,
        },
    ));
    if layers.effect != EffectKind::None {
        ui.ctx().request_repaint();
    }
    if !native_lyrics && !layers.items.is_empty() {
        ui.painter().add(egui_wgpu::Callback::new_paint_callback(
            rect,
            SceneOutputCallback {
                resource_key,
                items: layers.items,
                format,
                size_px,
            },
        ));
    } else if native_lyrics {
        // Native lyrics replace only the text layer. Preserve images, timers,
        // shapes and other non-text slide items from the themed slide.
        let support_items: Vec<_> = layers
            .items
            .iter()
            .filter(|item| !matches!(item.item_type, None | Some(canticle_model::ItemType::Text)))
            .cloned()
            .collect();
        if !support_items.is_empty() {
            ui.painter().add(egui_wgpu::Callback::new_paint_callback(
                rect,
                SceneOutputCallback {
                    resource_key,
                    items: support_items,
                    format,
                    size_px,
                },
            ));
        }
    } else if !native_lyrics && !layers.text.is_empty() {
        ui.painter().add(egui_wgpu::Callback::new_paint_callback(
            rect,
            SlideOutputCallback {
                resource_key,
                text: layers.text,
                text_color: [255, 255, 255],
                format,
                size_px,
            },
        ));
    }
    if native_lyrics {
        paint_native_lyrics(ui, rect, output);
    }
    let (text_items, box_items) = (layers.text_items, layers.box_items);
    if !text_items.is_empty() || !box_items.is_empty() {
        ui.painter().add(egui_wgpu::Callback::new_paint_callback(
            rect,
            OverlayOutputCallback {
                resource_key,
                text_items,
                box_items,
                format,
                size_px,
            },
        ));
    }
}

/// What an output actually shows once its Look is applied: hidden layers dropped,
/// the alternate theme merged into the slide's text boxes, and the line limit applied.
struct Layers {
    text: String,
    items: Vec<canticle_model::Item>,
    background_path: Option<String>,
    effect: EffectKind,
    text_items: Vec<canticle_compositor::overlay_paint::OverlayTextItem>,
    box_items: Vec<canticle_compositor::overlay_paint::OverlayBoxItem>,
    /// The song credits shown with the slide (also part of `text_items`).
    credits: Vec<canticle_compositor::overlay_paint::OverlayTextItem>,
}

impl Layers {
    fn of(output: &super::OutputWindow) -> Self {
        let look = &output.look;
        let (text, items) = if look.slide {
            let items = match &output.look_theme {
                Some(theme) => super::themes::merge_with_theme(&output.slide_items, theme),
                _ => output.slide_items.clone(),
            };
            let mut items = canticle_model::english_letters::compose_for_look(
                &items,
                &look.languages,
                look.english_letters,
            );
            if output.slide_is_song {
                // CHORDS: inline [G] chords in song lyrics are for the band only.
                canticle_model::chords::strip_items_inline_chords(&mut items);
            }
            super::screens::limit_lines(&mut items, look.max_lines);
            let text = super::screens::limit_text_lines(&output.text, look.max_lines);
            (text, items)
        } else {
            (String::new(), Vec::new())
        };
        let mut text_items = Vec::new();
        let mut box_items = Vec::new();
        if look.slide_props {
            text_items.extend(output.overlay_text_items.iter().cloned());
            box_items.extend(output.overlay_box_items.iter().cloned());
        }
        if look.props {
            text_items.extend(output.global_text_items.iter().cloned());
            box_items.extend(output.global_box_items.iter().cloned());
        }
        // Song credits belong to the slide: hidden with it and when it is cleared.
        let credits = if look.slide && (!output.text.is_empty() || !output.slide_items.is_empty()) {
            output.copyright_text_items.clone()
        } else {
            Vec::new()
        };
        text_items.extend(credits.iter().cloned());
        Layers {
            text,
            items,
            background_path: look
                .background
                .then(|| output.background_path.clone())
                .flatten(),
            effect: if look.background {
                output.effect
            } else {
                EffectKind::None
            },
            text_items,
            box_items,
            credits,
        }
    }
}

/// What the lyrics feeds take from an output (Look applied): the text layer with the
/// song credits (Syphon) and the words alone as plain text (Text Block).
#[derive(Default)]
pub(super) struct FeedContent {
    pub(super) layer: canticle_compositor::layer_capture::TextLayer,
    pub(super) plain_text: String,
}

/// The inputs `FeedContent` is derived from, compared each frame by reference so the
/// Look (theme merge, languages, line limit) is only reapplied when the slide changes.
struct FeedInputs {
    output: egui::ViewportId,
    text: String,
    slide_items: Vec<canticle_model::Item>,
    slide_is_song: bool,
    look: super::screens::Look,
    look_theme: Option<Vec<canticle_model::Item>>,
    credits: Vec<canticle_compositor::overlay_paint::OverlayTextItem>,
}

impl FeedInputs {
    fn of(output: &super::OutputWindow) -> Self {
        FeedInputs {
            output: output.id,
            text: output.text.clone(),
            slide_items: output.slide_items.clone(),
            slide_is_song: output.slide_is_song,
            look: output.look.clone(),
            look_theme: output.look_theme.clone(),
            credits: output.copyright_text_items.clone(),
        }
    }

    fn matches(&self, output: &super::OutputWindow) -> bool {
        self.output == output.id
            && self.text == output.text
            && self.slide_items == output.slide_items
            && self.slide_is_song == output.slide_is_song
            && self.look == output.look
            && self.look_theme == output.look_theme
            && self.credits == output.copyright_text_items
    }
}

/// `FeedContent` for the output the lyrics feeds follow, recomputed only when its
/// slide, Look or credits change.
#[derive(Default)]
pub(super) struct FeedContentCache {
    inputs: Option<FeedInputs>,
    content: FeedContent,
    /// How many times the content was derived; tests check the cache holds.
    #[cfg(test)]
    pub(super) computed: usize,
}

impl FeedContentCache {
    pub(super) fn get(&mut self, output: Option<&super::OutputWindow>) -> &FeedContent {
        let Some(output) = output else {
            if self.inputs.take().is_some() {
                self.content = FeedContent::default();
            }
            return &self.content;
        };
        if !self
            .inputs
            .as_ref()
            .is_some_and(|inputs| inputs.matches(output))
        {
            self.content = feed_content(output);
            self.inputs = Some(FeedInputs::of(output));
            #[cfg(test)]
            {
                self.computed += 1;
            }
        }
        &self.content
    }
}

fn feed_content(output: &super::OutputWindow) -> FeedContent {
    let layers = Layers::of(output);
    let plain_text = plain_text(&layers);
    FeedContent {
        layer: canticle_compositor::layer_capture::TextLayer {
            text: layers.text,
            items: layers.items,
            credits: layers.credits,
        },
        plain_text,
    }
}

/// The slide's words as plain text, one line per line: what an Arena Text Block shows.
/// Lyrics only; the song credits stay out of it.
fn plain_text(layers: &Layers) -> String {
    if layers.items.is_empty() {
        return layers.text.trim().to_owned();
    }
    layers
        .items
        .iter()
        .filter_map(|item| item.lines.as_ref())
        .flat_map(|lines| lines.iter())
        .map(|line| {
            line.text
                .iter()
                .map(|run| run.value.as_str())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_owned()
}

/// The slide's text boxes as this output shows them (Look applied), for Draw's word boxes.
pub(super) fn live_items(output: &super::OutputWindow) -> Vec<canticle_model::Item> {
    Layers::of(output).items
}

pub(super) fn snapshot(output: &super::OutputWindow) -> SlideSnapshot {
    let layers = Layers::of(output);
    let native = native_lyrics_active(output);
    let items = if native {
        layers
            .items
            .iter()
            .filter(|item| !matches!(item.item_type, None | Some(canticle_model::ItemType::Text)))
            .cloned()
            .collect()
    } else {
        layers.items
    };
    SlideSnapshot {
        // Transitions need the outgoing slide even when the steady-state Look
        // replaces its text with the native lyric column.
        text: if native { String::new() } else { layers.text },
        items,
        background_path: layers.background_path,
        overlay_text_items: layers.text_items,
        overlay_box_items: layers.box_items,
    }
}

/// Static slide cards use the same text/background/overlay composition as outputs.
/// Videos are labelled instead of spawning one decoder per thumbnail. Slot-based
/// resource keys bound reuse across show changes and never alias output resources.
pub(super) fn paint_thumbnail(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    snapshot: &SlideSnapshot,
    format: Option<eframe::wgpu::TextureFormat>,
    slot: usize,
) {
    paint_thumbnail_on(ui, rect, snapshot, format, slot, egui::Color32::BLACK);
}

pub(super) fn paint_thumbnail_on(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    snapshot: &SlideSnapshot,
    format: Option<eframe::wgpu::TextureFormat>,
    slot: usize,
    bg: egui::Color32,
) {
    let video = snapshot
        .background_path
        .as_deref()
        .is_some_and(is_video_path);
    // Videos show a cached still frame (made once in the background), not a live decoder.
    let background_path = match snapshot.background_path.as_deref() {
        Some(path) if video => {
            use canticle_compositor::background_paint::{video_poster, Poster};
            match video_poster(path) {
                Poster::Ready(poster) => Some(poster.to_string_lossy().into_owned()),
                Poster::Pending => {
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_millis(250));
                    None
                }
                Poster::Unavailable => None,
            }
        }
        other => other.map(str::to_owned),
    };
    let output = super::OutputWindow {
        bg,
        text: snapshot.text.clone(),
        slide_items: snapshot.items.clone(),
        background_path,
        overlay_text_items: snapshot.overlay_text_items.clone(),
        overlay_box_items: snapshot.overlay_box_items.clone(),
        ..super::OutputWindow::blank(egui::ViewportId::ROOT)
    };
    paint(
        ui,
        rect,
        &output,
        format,
        egui::Id::unique(("slide_thumbnail", slot)).value(),
    );
    if video {
        ui.painter().text(
            rect.right_bottom() - egui::vec2(8.0, 8.0),
            egui::Align2::RIGHT_BOTTOM,
            "VIDEO",
            egui::FontId::proportional(10.0),
            egui::Color32::WHITE,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::native_lyrics_active;
    use crate::screens::Look;
    use eframe::egui;

    #[test]
    fn empty_native_lyrics_blocks_fall_back_to_compositor_text() {
        let mut output = crate::OutputWindow::blank(egui::ViewportId::ROOT);
        output.look = Look {
            native_lyrics: true,
            ..Look::default()
        };
        output.slide_is_song = true;
        output.native_lyrics_blocks = vec![String::new()];
        output.native_lyrics_index = Some(0);

        assert!(!native_lyrics_active(&output));
    }

    #[test]
    fn intentional_blank_native_blocks_remain_suppressed() {
        let mut output = crate::OutputWindow::blank(egui::ViewportId::ROOT);
        output.look = Look {
            native_lyrics: true,
            ..Look::default()
        };
        output.slide_is_song = true;
        output.native_lyrics_blocks = vec![String::new()];
        output.native_lyrics_suppressed = vec![true];
        output.native_lyrics_index = Some(0);

        assert!(native_lyrics_active(&output));
    }
}
