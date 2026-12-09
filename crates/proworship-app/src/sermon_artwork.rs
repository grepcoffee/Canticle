//! Background artwork for sermon shows: each style has an art direction, a generator
//! (Draw Things on this Mac, or a paid cloud model) paints three text-free backgrounds
//! (title, scripture & points, sections), and ProWorship lays the verified, editable text
//! over them with a readability layer sized to the artwork's actual brightness.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc;

use eframe::egui;
use proworship_ai::artwork::{self, Artwork, ArtworkKind, ArtworkRequest, Backend};
use proworship_ai::sermon::SermonLayout;

use super::{sermon_styles, theme, ProWorshipApp};

const PREFS_FILE: &str = "proworship-artwork.json";
/// Folder (inside the media folder) the generated images are saved to.
const ART_FOLDER: &str = "Sermon Art";

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub(super) struct ArtworkSettings {
    pub backend: Backend,
    pub local_url: String,
}

impl Default for ArtworkSettings {
    fn default() -> Self {
        Self { backend: Backend::Local, local_url: artwork::LOCAL_URL.into() }
    }
}

/// What each style's artwork looks like. Original descriptions of a genre, never a copy
/// of anyone's series art; the prompt adds the sermon theme and "no text".
pub(super) fn art_direction(style_id: &str) -> &'static str {
    match style_id {
        "vintage-harvest" => "Antique botanical engraving of wheat sheaves, olive branches, wildflowers and leaves in muted olive, rust and ochre on warm aged parchment paper, fine paper grain and subtle print imperfections, heritage harvest feel",
        "vintage-botanical" => "Lush vintage botanical illustration on a deep dark background: wildflowers, daisies, ferns, mushrooms and trailing vines in muted cream, sage and terracotta, hand-engraved naturalist style with rich texture",
        "modern-editorial" => "Bold modern editorial photograph: clean architecture against a pale sky, generous crisp negative space, cool restrained colour, magazine composition",
        "cinematic" => "Epic cinematic landscape painting: golden light breaking through clouds over layered mountains and valleys at sunrise, atmospheric haze, dramatic rays of light, subtle film grain",
        "retro-print" => "Retro screen-printed poster texture: bold horizontal stripes in faded red, mustard and blue on cream paper, halftone dots, worn ink and analog grain",
        "classical-art" => "Classical oil painting: a contemplative figure in a dim candlelit study, deep chiaroscuro, rich browns and gold, aged varnish texture",
        "contemporary-abstract" => "Contemporary abstract artwork: flowing organic shapes like ink in water and drifting smoke, warm coral and peach meeting deep blue, soft gradients, painterly texture",
        "industrial-brutalism" => "Industrial brutalist texture: crumpled photocopied paper, concrete grey, harsh black ink smears and grit, high-contrast monochrome",
        "refined-minimalism" => "Refined minimalist artwork: a delicate arch of fine gold lines with small stars on warm off-white paper, touches of metallic gold leaf at the edges, elegant and airy",
        "mixed-media" => "Mixed-media collage: torn vintage paper, old engravings, paint swatches, stamps and botanical cut-outs layered on cream, playful handmade texture",
        "handcrafted-illustration" => "Hand-drawn ink illustration: intricate black linework of celestial symbols, sun, moon, stars and ancient architecture on off-white paper, woodcut feel",
        "experimental" => "Experimental generative art: glitch distortions, neon green light trails and digital noise on near-black, bold digital texture",
        "seasonal" => "Seasonal artwork: evergreen boughs, pine cones and soft candlelight in deep forest green and warm gold, gentle bokeh, warm festive atmosphere",
        _ => "Elegant, quiet abstract texture with soft light and gentle colour",
    }
}

/// Which background a slide uses.
pub(super) fn kind_for(layout: SermonLayout) -> ArtworkKind {
    match layout {
        SermonLayout::Title | SermonLayout::Welcome => ArtworkKind::Title,
        SermonLayout::Section | SermonLayout::Closing => ArtworkKind::Section,
        _ => ArtworkKind::Content,
    }
}

/// A generated background, saved in the media folder.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Background {
    pub path: PathBuf,
    /// Average colour of the artwork, when it could be decoded.
    pub mean: Option<[u8; 3]>,
}

/// Contrast to aim for against the artwork's average colour. Above the 4.5:1 minimum,
/// because a busy image is lighter and darker than its average in places.
const TARGET_CONTRAST: f64 = 7.0;

/// The surface colour, partly transparent, laid over the artwork so `text` stays readable:
/// as light a veil as the artwork allows. Content slides always get some veil.
pub(super) fn scrim(kind: ArtworkKind, mean: Option<[u8; 3]>, text: &str, surface: &str) -> String {
    let floor = match kind {
        ArtworkKind::Title => 0.0,
        ArtworkKind::Section => 0.15,
        ArtworkKind::Content => 0.35,
    };
    let surface_rgb = hex_rgb(surface);
    let alpha = match mean {
        None => 0.85,
        Some(mean) => (0..=19)
            .map(|step| step as f64 * 0.05)
            .filter(|a| *a >= floor)
            .find(|a| {
                let blended: [u8; 3] = std::array::from_fn(|i| (mean[i] as f64 * (1.0 - a) + surface_rgb[i] as f64 * a).round() as u8);
                sermon_styles::contrast(text, &format!("#{:02X}{:02X}{:02X}", blended[0], blended[1], blended[2])) >= TARGET_CONTRAST
            })
            .unwrap_or(0.95),
    };
    format!("{}{:02X}", &surface[..7.min(surface.len())], (alpha * 255.0).round() as u8)
}

fn hex_rgb(hex: &str) -> [u8; 3] {
    let v = u32::from_str_radix(hex.trim_start_matches('#').get(..6).unwrap_or("000000"), 16).unwrap_or(0);
    [(v >> 16) as u8, (v >> 8) as u8, v as u8]
}

/// Average colour of an image (PNG), from a small thumbnail.
pub(super) fn mean_color(bytes: &[u8]) -> Option<[u8; 3]> {
    let image = image::load_from_memory(bytes).ok()?.to_rgb8();
    let small = image::imageops::thumbnail(&image, 32, 18);
    let n = (small.width() * small.height()).max(1) as u64;
    let mut sum = [0u64; 3];
    for pixel in small.pixels() {
        for i in 0..3 {
            sum[i] += pixel[i] as u64;
        }
    }
    Some(sum.map(|s| (s / n) as u8))
}

type JobResult = (ArtworkKind, Result<Artwork, String>);

/// Size of the frames sampled from a motion loop (also its thumbnail).
const MOTION_THUMB: [u32; 2] = [256, 144];
/// Seconds of a motion loop sampled for its average colour.
const MOTION_SECONDS: u32 = 8;

/// What sampling a motion loop found: its average colour and a first-frame thumbnail.
struct MotionSample {
    background: Background,
    thumb: Vec<u8>,
}

/// Average colour of raw RGB frames.
fn mean_rgb(frames: &[Vec<u8>]) -> Option<[u8; 3]> {
    let mut sum = [0u64; 3];
    let mut n = 0u64;
    for pixel in frames.iter().flat_map(|f| f.as_chunks::<3>().0) {
        for i in 0..3 {
            sum[i] += pixel[i] as u64;
        }
        n += 1;
    }
    (n > 0).then(|| sum.map(|s| (s / n) as u8))
}

/// Sample a motion loop on this thread (for demos and tests).
#[cfg(test)]
pub(super) fn sample_motion_now(path: PathBuf) -> Result<Background, String> {
    sample_motion(path).map(|sample| sample.background)
}

/// Check a chosen video and sample it (runs off the UI thread).
fn sample_motion(path: PathBuf) -> Result<MotionSample, String> {
    use proworship_compositor::background_paint::{is_video_path, sample_video_frames, video_tool};
    let text = path.to_string_lossy().into_owned();
    if !is_video_path(&text) {
        return Err("Choose a video file (MP4, MOV, M4V, WebM).".into());
    }
    if video_tool("ffmpeg").is_none() || video_tool("ffprobe").is_none() {
        return Err("Motion loops need ffmpeg, which this build doesn't include. Use a ProWorship release build, or install ffmpeg (brew install ffmpeg) and try again.".into());
    }
    let [w, h] = MOTION_THUMB;
    let frames = sample_video_frames(&text, w, h, MOTION_SECONDS).ok_or("ProWorship couldn't read that video.")?;
    let thumb = frames.first().cloned().unwrap_or_default();
    Ok(MotionSample { background: Background { path, mean: mean_rgb(&frames) }, thumb })
}

#[derive(Default)]
pub(super) struct SermonArt {
    pub settings: ArtworkSettings,
    saved: Option<ArtworkSettings>,
    pub use_art: bool,
    theme: String,
    pub backgrounds: HashMap<ArtworkKind, Background>,
    thumbs: HashMap<ArtworkKind, egui::TextureHandle>,
    job: Option<mpsc::Receiver<JobResult>>,
    waiting: Vec<ArtworkKind>,
    status: Option<String>,
    check: Option<mpsc::Receiver<Result<Option<String>, String>>>,
    check_status: Option<String>,
    /// A looping video behind every slide, in place of artwork.
    pub motion: Option<Background>,
    motion_thumb: Option<egui::TextureHandle>,
    motion_job: Option<mpsc::Receiver<Result<MotionSample, String>>>,
    motion_status: Option<String>,
    /// Open the Motion loop section once, when a loop has just been chosen.
    motion_reveal: bool,
}

impl SermonArt {
    fn load_settings(&mut self, config_dir: &Path) {
        if self.saved.is_some() {
            return;
        }
        let (settings, warning) = proworship_store::load_with_backup(&config_dir.join(PREFS_FILE));
        if let Some(settings) = settings {
            self.settings = settings;
        }
        if warning.is_some() {
            self.status = warning;
        }
        self.saved = Some(self.settings.clone());
    }

    fn save_settings(&mut self, config_dir: &Path) {
        if self.saved.as_ref() == Some(&self.settings) {
            return;
        }
        if let Ok(bytes) = serde_json::to_vec_pretty(&self.settings) {
            if proworship_store::save_with_backup(&config_dir.join(PREFS_FILE), &bytes).is_ok() {
                self.saved = Some(self.settings.clone());
            }
        }
    }

    /// Backgrounds to put on the show (none unless artwork is switched on).
    pub(super) fn chosen(&self) -> HashMap<ArtworkKind, Background> {
        if let Some(motion) = &self.motion {
            return ArtworkKind::ALL.iter().map(|kind| (*kind, motion.clone())).collect();
        }
        if self.use_art { self.backgrounds.clone() } else { HashMap::new() }
    }

    /// Sample `path` as the motion loop, in the background.
    pub(super) fn choose_motion(&mut self, path: PathBuf) {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(sample_motion(path));
        });
        self.motion_job = Some(rx);
        self.motion_status = None;
    }

    fn poll_motion(&mut self, ctx: &egui::Context) {
        let Some(job) = &self.motion_job else { return };
        let Ok(result) = job.try_recv() else {
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
            return;
        };
        self.motion_job = None;
        match result {
            Ok(sample) => {
                let [w, h] = MOTION_THUMB;
                self.motion_thumb = (sample.thumb.len() == (w * h * 3) as usize).then(|| {
                    let pixels = egui::ColorImage::from_rgb([w as usize, h as usize], &sample.thumb);
                    ctx.load_texture("sermon-motion", pixels, egui::TextureOptions::LINEAR)
                });
                self.motion = Some(sample.background);
                self.motion_reveal = true;
            }
            Err(e) => self.motion_status = Some(e),
        }
    }

    /// Start over for the next sermon, keeping the generator settings.
    pub(super) fn reset(&mut self) {
        // The motion loop is the church's choice for the season, so it carries over.
        *self = Self {
            settings: self.settings.clone(),
            saved: self.saved.clone(),
            use_art: self.use_art,
            motion: self.motion.take(),
            motion_thumb: self.motion_thumb.take(),
            ..Default::default()
        };
    }
}

fn slug(text: &str) -> String {
    let slug: String = text.chars().map(|c| if c.is_alphanumeric() { c } else { ' ' }).collect();
    let slug = slug.split_whitespace().collect::<Vec<_>>().join(" ");
    if slug.is_empty() { "Sermon".into() } else { slug.chars().take(60).collect() }
}

/// Save a generated image into the media folder; returns its path.
fn save_artwork(media_dir: &Path, title: &str, kind: ArtworkKind, art: &Artwork) -> std::io::Result<PathBuf> {
    let dir = media_dir.join(ART_FOLDER);
    std::fs::create_dir_all(&dir)?;
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let kind = match kind {
        ArtworkKind::Title => "title",
        ArtworkKind::Content => "content",
        ArtworkKind::Section => "section",
    };
    let path = dir.join(format!("{} - {kind} {stamp}.{}", slug(title), art.extension));
    std::fs::write(&path, &art.bytes)?;
    Ok(path)
}

fn thumbnail(ctx: &egui::Context, kind: ArtworkKind, bytes: &[u8]) -> Option<egui::TextureHandle> {
    let image = image::load_from_memory(bytes).ok()?.to_rgba8();
    let small = image::imageops::thumbnail(&image, 256, 144);
    let pixels = egui::ColorImage::from_rgba_unmultiplied([small.width() as usize, small.height() as usize], small.as_raw());
    Some(ctx.load_texture(format!("sermon-art-{kind:?}"), pixels, egui::TextureOptions::LINEAR))
}

impl ProWorshipApp {
    fn sermon_title(&self) -> String {
        self.sermon.title().unwrap_or_else(|| "Sermon".into())
    }

    fn start_artwork(&mut self, kinds: Vec<ArtworkKind>) {
        let direction = art_direction(self.sermon.style().id);
        let title = self.sermon.title().unwrap_or_default();
        let art = &mut self.sermon.art;
        if art.job.is_some() || kinds.is_empty() {
            return;
        }
        let backend = art.settings.backend;
        let key = match backend.key_provider() {
            Some(provider) => match self.ai_chat.api_key(provider) {
                Ok(key) if !key.trim().is_empty() => key,
                Ok(_) => {
                    art.status = Some("Save an API key for this provider in Settings › Smart first.".into());
                    return;
                }
                Err(e) => {
                    art.status = Some(e);
                    return;
                }
            },
            None => String::new(),
        };
        let theme = if art.theme.trim().is_empty() { title } else { art.theme.trim().to_owned() };
        let local_url = art.settings.local_url.clone();
        let (tx, rx) = mpsc::channel();
        let requests: Vec<_> = kinds.iter().map(|&kind| (kind, ArtworkRequest::new(direction, &theme, kind))).collect();
        std::thread::spawn(move || {
            for (kind, request) in requests {
                let result = artwork::generate(backend, &key, &local_url, &request).map_err(|e| format!("{e:#}"));
                let failed = result.is_err();
                if tx.send((kind, result)).is_err() || failed {
                    break;
                }
            }
        });
        art.waiting = kinds;
        art.job = Some(rx);
        art.status = Some(match backend {
            Backend::Local => "Painting on this Mac… each image can take a minute or two.".into(),
            _ => "Generating…".into(),
        });
    }

    fn poll_artwork(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.sermon.art.check {
            if let Ok(result) = rx.try_recv() {
                self.sermon.art.check_status = Some(match result {
                    Ok(Some(model)) => format!("Connected. Model: {model}"),
                    Ok(None) => "Connected.".into(),
                    Err(e) => e,
                });
                self.sermon.art.check = None;
            }
        }
        let Some(rx) = &self.sermon.art.job else { return };
        let mut results = Vec::new();
        let mut finished = false;
        loop {
            match rx.try_recv() {
                Ok(result) => results.push(result),
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    finished = true;
                    break;
                }
            }
        }
        if !results.is_empty() || finished {
            ctx.request_repaint();
        }
        let media_dir = self.paths.as_ref().map(|p| p.data_dir.clone()).ok();
        let title = self.sermon_title();
        for (kind, result) in results {
            let art = &mut self.sermon.art;
            art.waiting.retain(|k| *k != kind);
            match (result, &media_dir) {
                (Ok(image), Some(dir)) => match save_artwork(dir, &title, kind, &image) {
                    Ok(path) => {
                        if let Some(texture) = thumbnail(ctx, kind, &image.bytes) {
                            art.thumbs.insert(kind, texture);
                        }
                        art.backgrounds.insert(kind, Background { path, mean: mean_color(&image.bytes) });
                        art.use_art = true;
                    }
                    Err(e) => art.status = Some(format!("Could not save the image: {e}")),
                },
                (Ok(_), None) => art.status = Some("No media folder to save the image in.".into()),
                (Err(e), _) => {
                    art.status = Some(e);
                    art.waiting.clear();
                }
            }
        }
        let art = &mut self.sermon.art;
        if finished || art.waiting.is_empty() {
            art.job = None;
            art.waiting.clear();
            if art.status.as_deref().is_some_and(|s| s.ends_with('…') || s.starts_with("Painting")) {
                art.status = None;
            }
        } else if self.sermon.art.job.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
    }

    pub(super) fn sermon_artwork_tick(&mut self, ctx: &egui::Context) {
        if let Ok(paths) = &self.paths {
            let config = paths.config_dir.clone();
            self.sermon.art.load_settings(&config);
            if self.capture.is_none() {
                self.sermon.art.save_settings(&config);
            }
        }
        self.poll_artwork(ctx);
        self.sermon.art.poll_motion(ctx);
    }

    pub(super) fn sermon_artwork_ui(&mut self, ui: &mut egui::Ui) {
        let mut generate: Option<Vec<ArtworkKind>> = None;
        let title_hint = self.sermon.title().unwrap_or_else(|| "the sermon title".into());
        let style_name = self.sermon.style().name;
        let mut pick_motion = false;
        let art = &mut self.sermon.art;
        let busy = art.job.is_some();
        let reveal = std::mem::take(&mut art.motion_reveal).then_some(true);
        egui::CollapsingHeader::new("Motion loop").id_salt("sermon_motion").default_open(art.motion.is_some()).open(reveal).show(ui, |ui| {
            ui.horizontal(|ui| {
                if let Some(texture) = &art.motion_thumb {
                    ui.add(egui::Image::new(texture).fit_to_exact_size(egui::vec2(96.0, 54.0)));
                }
                match &art.motion {
                    Some(motion) => {
                        let name = motion.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                        ui.label(name);
                        if ui.small_button("Change…").clicked() { pick_motion = true; }
                        if ui.small_button("Remove").clicked() {
                            art.motion = None;
                            art.motion_thumb = None;
                        }
                    }
                    None => {
                        pick_motion = ui.add_enabled(art.motion_job.is_none(), egui::Button::new("Choose Video…")).clicked();
                    }
                }
                if art.motion_job.is_some() { ui.spinner(); }
            });
            ui.label(egui::RichText::new("A looping video plays behind every slide, in place of artwork, with a veil sized to its colours. Use loops your church is licensed to show, such as free worship motion backgrounds.").size(11.0).color(theme::TEXT_SECONDARY));
            if let Some(status) = &art.motion_status {
                ui.label(egui::RichText::new(status).size(11.0).color(theme::SYS_YELLOW));
            }
        });
        egui::CollapsingHeader::new("Background artwork").id_salt("sermon_art").default_open(art.use_art).show(ui, |ui| {
            ui.checkbox(&mut art.use_art, format!("Use {style_name} artwork behind the text"));
            ui.horizontal(|ui| {
                ui.label("Painted by");
                egui::ComboBox::from_id_salt("art_backend").selected_text(art.settings.backend.label()).show_ui(ui, |ui| {
                    for backend in Backend::ALL {
                        ui.selectable_value(&mut art.settings.backend, backend, backend.label());
                    }
                });
            });
            match art.settings.backend {
                Backend::Local => {
                    ui.horizontal(|ui| {
                        ui.label("Address");
                        ui.add(egui::TextEdit::singleline(&mut art.settings.local_url).desired_width(220.0));
                        if ui.add_enabled(art.check.is_none(), egui::Button::new("Check")).clicked() {
                            let (tx, rx) = mpsc::channel();
                            let url = art.settings.local_url.clone();
                            std::thread::spawn(move || {
                                let _ = tx.send(artwork::check_local(&url).map_err(|e| format!("{e:#}")));
                            });
                            art.check = Some(rx);
                            art.check_status = None;
                        }
                        if art.check.is_some() { ui.spinner(); }
                    });
                    if let Some(status) = &art.check_status {
                        ui.label(egui::RichText::new(status).size(11.0));
                    }
                    ui.label(egui::RichText::new("Free and private: install Draw Things from the Mac App Store, download FLUX.2 [klein] 4B (or another model), and turn on Settings › API Server (HTTP, port 7860).").size(11.0).color(theme::TEXT_SECONDARY));
                }
                backend => {
                    ui.label(egui::RichText::new(format!("Uses your {} key from Settings › Smart. Each image is billed to that account; a sermon uses three.", if backend == Backend::OpenAI { "OpenAI" } else { "Google" })).size(11.0).color(theme::TEXT_SECONDARY));
                }
            }
            ui.add(egui::TextEdit::singleline(&mut art.theme).desired_width(f32::INFINITY).hint_text(format!("Theme for the artwork (default: {title_hint})")));
            ui.horizontal(|ui| {
                for kind in ArtworkKind::ALL {
                    ui.vertical(|ui| {
                        ui.set_width(150.0);
                        let size = egui::vec2(144.0, 81.0);
                        match art.thumbs.get(&kind) {
                            Some(texture) => { ui.add(egui::Image::new(texture).fit_to_exact_size(size)); }
                            None => {
                                let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                                ui.painter().rect_filled(rect, 4.0, theme::FIELD_BG);
                                if art.waiting.contains(&kind) {
                                    ui.put(rect, egui::Spinner::new());
                                }
                            }
                        }
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new(kind.label()).size(11.0));
                            if art.backgrounds.contains_key(&kind) && ui.add_enabled(!busy, egui::Button::new("Redo").small()).on_hover_text("Paint this one again").clicked() {
                                generate = Some(vec![kind]);
                            }
                        });
                    });
                }
            });
            ui.horizontal(|ui| {
                let label = if art.backgrounds.is_empty() { "Generate Artwork (3 images)" } else { "Generate All Again" };
                if ui.add_enabled(!busy, egui::Button::new(label)).clicked() {
                    generate = Some(ArtworkKind::ALL.to_vec());
                }
                if busy { ui.spinner(); }
            });
            ui.label(egui::RichText::new("Artwork never contains your words: the text stays editable, checked against your notes, with a veil added where the art is too busy to read.").size(11.0).color(theme::TEXT_SECONDARY));
            if let Some(status) = &art.status {
                ui.label(egui::RichText::new(status).size(11.0).color(theme::SYS_YELLOW));
            }
        });
        if let Some(kinds) = generate {
            self.sermon.art.status = None;
            self.start_artwork(kinds);
        }
        if pick_motion {
            match super::library_import::pick_import_paths(false) {
                Ok(paths) => {
                    if let Some(path) = paths.into_iter().next() {
                        self.sermon.art.choose_motion(path);
                    }
                }
                Err(e) => self.sermon.art.motion_status = Some(format!("{e:#}")),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_style_has_its_own_art_direction() {
        let mut seen = std::collections::HashSet::new();
        for style in sermon_styles::styles() {
            let direction = art_direction(style.id);
            assert!(!direction.starts_with("Elegant, quiet abstract"), "{} has no art direction", style.id);
            assert!(seen.insert(direction), "{} repeats another style", style.id);
            let words: Vec<String> = direction.to_lowercase().split(|c: char| !c.is_alphabetic()).map(str::to_owned).collect();
            assert!(!["text", "words", "letters", "lettering", "title"].iter().any(|w| words.iter().any(|x| x == w)), "{} asks for text", style.id);
        }
    }

    #[test]
    fn motion_colour_is_the_average_of_every_sampled_frame() {
        assert_eq!(mean_rgb(&[vec![0, 0, 0, 100, 100, 100], vec![200, 50, 0, 100, 150, 200]]), Some([100, 75, 75]));
        assert_eq!(mean_rgb(&[]), None);
    }

    #[test]
    fn motion_needs_a_video_file() {
        assert!(sample_motion("/tmp/not a video.png".into()).err().unwrap().contains("video file"));
    }

    #[test]
    fn slides_map_to_three_backgrounds() {
        assert_eq!(kind_for(SermonLayout::Title), ArtworkKind::Title);
        assert_eq!(kind_for(SermonLayout::Closing), ArtworkKind::Section);
        assert_eq!(kind_for(SermonLayout::Scripture), ArtworkKind::Content);
        assert_eq!(kind_for(SermonLayout::Blank), ArtworkKind::Content);
    }

    #[test]
    fn the_veil_is_as_light_as_the_artwork_allows_and_keeps_text_readable() {
        // Light text over light art needs a heavy dark veil.
        let heavy = scrim(ArtworkKind::Title, Some([230, 220, 200]), "#E4D6BA", "#393D2A");
        // Light text over dark art needs none on a title.
        let none = scrim(ArtworkKind::Title, Some([20, 20, 20]), "#E4D6BA", "#393D2A");
        assert_eq!(none, "#393D2A00");
        assert!(heavy.starts_with("#393D2A") && u8::from_str_radix(&heavy[7..], 16).unwrap() > 200, "{heavy}");
        // Content slides always get at least a light veil; unknown art gets a strong one.
        assert!(u8::from_str_radix(&scrim(ArtworkKind::Content, Some([20, 20, 20]), "#E4D6BA", "#393D2A")[7..], 16).unwrap() >= 89);
        assert_eq!(&scrim(ArtworkKind::Section, None, "#E4D6BA", "#393D2A")[7..], "D9");
        for mean in [[0, 0, 0], [128, 128, 128], [255, 255, 255], [200, 60, 40]] {
            let veil = scrim(ArtworkKind::Content, Some(mean), "#303B29", "#E8DBC0");
            let a = u8::from_str_radix(&veil[7..], 16).unwrap() as f64 / 255.0;
            let bg = hex_rgb("#E8DBC0");
            let blended: [u8; 3] = std::array::from_fn(|i| (mean[i] as f64 * (1.0 - a) + bg[i] as f64 * a).round() as u8);
            let hex = format!("#{:02X}{:02X}{:02X}", blended[0], blended[1], blended[2]);
            assert!(sermon_styles::contrast("#303B29", &hex) >= 4.5, "{mean:?} -> {veil}");
        }
    }

    #[test]
    fn images_are_saved_in_the_media_folder_and_averaged() {
        let dir = std::env::temp_dir().join(format!("pw-art-{}", std::process::id()));
        let mut png = Vec::new();
        let image = image::RgbImage::from_pixel(64, 36, image::Rgb([200, 100, 50]));
        image::DynamicImage::ImageRgb8(image).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        assert_eq!(mean_color(&png), Some([200, 100, 50]));
        let path = save_artwork(&dir, "Abundant Grace: Part 1", ArtworkKind::Title, &Artwork { bytes: png, extension: "png" }).unwrap();
        assert!(path.starts_with(dir.join(ART_FOLDER)));
        assert!(path.file_name().unwrap().to_string_lossy().starts_with("Abundant Grace Part 1 - title "));
        let _ = std::fs::remove_dir_all(dir);
    }
}
