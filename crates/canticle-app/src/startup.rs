//! Portable library selection and reproducible native UI captures.
use std::path::PathBuf;

pub(super) struct Options {
    pub config_dir: Option<PathBuf>,
    pub remote_enabled: bool,
    /// `--sample`: throwaway library with a sample service; remote and launch network stay off.
    pub sample: bool,
    pub open_output: bool,
    /// Show the audience windows from a separate process (experimental).
    pub output_process: bool,
    pub edit: bool,
    pub plans: bool,
    pub plan_entry: Option<usize>,
    pub collapse_drawer: bool,
    pub presenter_mode: bool,
    pub stage: bool,
    pub capture_stage: bool,
    pub pco: bool,
    /// Right-panel tab to open (audio, stage, timers, messages, props, macros).
    pub panel_tab: Option<String>,
    pub settings_tab: Option<String>,
    /// Open the stage layout editor.
    pub stage_editor: bool,
    /// Open the theme editor on the selected show’s theme, or the first theme.
    pub theme_editor: bool,
    pub screens: bool,
    /// With --screens, the selected Look shows these languages, in order (for captures).
    pub look_languages: Vec<String>,
    pub smart_drawer: bool,
    pub visuals_drawer: bool,
    pub resolume_drawer: bool,
    pub visuals_demo: Option<PathBuf>,
    pub resolume_demo: bool,
    /// With the demo, show Arena as running on another computer (for captures).
    pub resolume_demo_remote: bool,
    /// `--resolume-demo-controls`: the demo with dashboards, effects and looks.
    pub resolume_demo_controls: bool,
    pub smart_say: Option<String>,
    pub smart_auto: bool,
    /// Open New Sermon from Notes with these notes (for captures).
    /// `--song-languages CODE=PATH,…`: open New Multi-language Song with these lyrics.
    pub song_languages: Vec<(String, PathBuf)>,
    pub sermon_notes: Option<PathBuf>,
    /// With `sermon_notes`: a saved AI slide list to review instead of asking the AI.
    pub sermon_slides: Option<PathBuf>,
    /// With `sermon_notes`: a motion loop to sample, as if chosen in the window.
    pub sermon_motion: Option<PathBuf>,
    /// Open the Auto-Advance window for the selected show.
    pub auto_advance: bool,
    pub capture_path: Option<PathBuf>,
    pub size: [f32; 2],
}

impl Options {
    pub fn parse() -> Result<Option<Self>, String> {
        let mut options = Self {
            config_dir: None,
            remote_enabled: true,
            sample: false,
            open_output: false,
            output_process: super::output_host::enabled_by_env(),
            edit: false,
            plans: false,
            plan_entry: None,
            collapse_drawer: false,
            presenter_mode: false,
            stage: false,
            capture_stage: false,
            pco: false,
            panel_tab: None,
            settings_tab: None,
            stage_editor: false,
            theme_editor: false,
            screens: false,
            look_languages: Vec::new(),
            smart_drawer: false,
            visuals_drawer: false,
            resolume_drawer: false,
            visuals_demo: None,
            resolume_demo: false,
            resolume_demo_remote: false,
            resolume_demo_controls: false,
            smart_say: None,
            smart_auto: false,
            song_languages: Vec::new(),
            sermon_notes: None,
            sermon_slides: None,
            sermon_motion: None,
            auto_advance: false,
            capture_path: None,
            size: [1440.0, 900.0],
        };
        let mut args = std::env::args_os().skip(1);
        while let Some(arg) = args.next() {
            match arg.to_str() {
                Some("--config-dir") => {
                    options.config_dir =
                        Some(args.next().ok_or("--config-dir needs a path")?.into())
                }
                Some("--no-remote") => options.remote_enabled = false,
                Some("--sample") => options.sample = true,
                Some("--output") => options.open_output = true,
                Some("--output-process") => options.output_process = true,
                Some("--edit") => options.edit = true,
                Some("--plans") => options.plans = true,
                Some("--collapse-drawer") => options.collapse_drawer = true,
                Some("--presenter-mode") => options.presenter_mode = true,
                Some("--stage") => options.stage = true,
                Some("--capture-stage") => options.capture_stage = true,
                Some("--pco") => options.pco = true,
                Some("--stage-editor") => options.stage_editor = true,
                Some("--theme-editor") => options.theme_editor = true,
                Some("--screens") => options.screens = true,
                Some("--look-languages") => {
                    let codes = args
                        .next()
                        .ok_or("--look-languages needs codes, e.g. es,en")?;
                    options.look_languages = codes
                        .to_string_lossy()
                        .split(',')
                        .map(str::trim)
                        .filter(|code| !code.is_empty())
                        .map(str::to_owned)
                        .collect();
                }
                Some("--drawer") => {
                    let tab = args.next().ok_or("--drawer needs a tab name")?;
                    match tab.to_str() {
                        Some("smart") => options.smart_drawer = true,
                        Some("visuals") => options.visuals_drawer = true,
                        Some("resolume") => options.resolume_drawer = true,
                        _ => return Err("Use --drawer smart, visuals or resolume".into()),
                    }
                }
                Some("--smart-say") => {
                    options.smart_say = Some(
                        args.next()
                            .ok_or("--smart-say needs text")?
                            .to_string_lossy()
                            .into_owned(),
                    )
                }
                Some("--visuals-demo") => {
                    options.visuals_demo = Some(
                        args.next()
                            .ok_or("--visuals-demo needs a directory")?
                            .into(),
                    )
                }
                Some("--resolume-demo") => options.resolume_demo = true,
                Some("--resolume-demo-remote") => {
                    options.resolume_demo = true;
                    options.resolume_demo_remote = true;
                }
                Some("--resolume-demo-controls") => {
                    options.resolume_demo = true;
                    options.resolume_demo_controls = true;
                }
                Some("--smart-auto") => options.smart_auto = true,
                Some("--settings") => {
                    options.settings_tab = Some(
                        args.next()
                            .ok_or("--settings needs a tab name")?
                            .to_string_lossy()
                            .into_owned(),
                    )
                }
                Some("--panel-tab") => {
                    options.panel_tab = Some(
                        args.next()
                            .ok_or("--panel-tab needs a tab name")?
                            .to_string_lossy()
                            .into_owned(),
                    )
                }
                Some("--plan-entry") => {
                    let n = args.next().ok_or("--plan-entry needs an index")?;
                    options.plans = true;
                    options.plan_entry = Some(
                        n.to_str()
                            .and_then(|n| n.parse().ok())
                            .ok_or("Invalid plan entry index")?,
                    );
                }
                Some("--song-languages") => {
                    let list = args
                        .next()
                        .ok_or("--song-languages needs CODE=PATH,…")?
                        .to_string_lossy()
                        .into_owned();
                    for pair in list.split(',') {
                        let (code, path) = pair
                            .split_once('=')
                            .ok_or("--song-languages needs CODE=PATH,…")?;
                        options.song_languages.push((code.to_owned(), path.into()));
                    }
                }
                Some("--sermon-notes") => {
                    options.sermon_notes =
                        Some(args.next().ok_or("--sermon-notes needs a file")?.into())
                }
                Some("--auto-advance") => options.auto_advance = true,
                Some("--sermon-motion") => {
                    options.sermon_motion =
                        Some(args.next().ok_or("--sermon-motion needs a video")?.into())
                }
                Some("--sermon-slides") => {
                    options.sermon_slides =
                        Some(args.next().ok_or("--sermon-slides needs a file")?.into())
                }
                Some("--capture-ui") => {
                    options.capture_path =
                        Some(args.next().ok_or("--capture-ui needs a PNG path")?.into())
                }
                Some("--window-size") => {
                    let size = args.next().ok_or("--window-size needs WIDTHxHEIGHT")?;
                    let size = size.to_str().ok_or("Invalid window size")?;
                    let (width, height) = size.split_once('x').ok_or("Use WIDTHxHEIGHT")?;
                    options.size = [
                        width.parse().map_err(|_| "Invalid width")?,
                        height.parse().map_err(|_| "Invalid height")?,
                    ];
                    if options.size.iter().any(|v| !v.is_finite())
                        || options.size[0] < 1000.0
                        || options.size[1] < 650.0
                    {
                        return Err("Minimum window size is 1000x650".into());
                    }
                }
                Some("--help" | "-h") => {
                    println!("Canticle\n  --config-dir PATH       Use a FreeShow-format configuration directory\n  --sample                Open a sample service in a throwaway library (never the real one)\n  --no-remote             Keep the phone/tablet remote server off, even if Settings turns it on\n  --output                Open an output with the initially selected show\n  --output-process        Show audience screens from a separate process (experimental)\n  --edit                  Open the initially selected show in the editor\n  --plans                 Open the Plans tab with the first plan selected\n  --plan-entry N          Also select entry N of that plan\n  --collapse-drawer       Start with the bottom drawer collapsed\n  --stage                 Open the stage display window\n  --capture-stage         Draw the stage display in the main window (for captures)\n  --pco                   Open the Planning Center panel\n  --stage-editor          Open the stage layout editor\n  --theme-editor          Open the theme editor\n  --screens               Open Configure Screens\n  --look-languages CODES  With --screens, the selected Look shows these languages (es,en)\n  --drawer smart         Open the Smart drawer\n  --smart-say TEXT        Open Smart and feed TEXT as the transcript\n  --smart-auto            With --smart-say, show matches above 75% confidence automatically\n  --panel-tab NAME        Open a right-panel tab (audio, stage, timers, messages, props, macros)\n  --song-languages CODE=PATH,…  Open New Multi-language Song with these lyrics (main first)
  --sermon-notes PATH     Open New Sermon from Notes with these notes\n  --sermon-slides PATH    With --sermon-notes, review this saved slide list (JSON)\n  --sermon-motion PATH    With --sermon-notes, use this video as the motion loop\n  --auto-advance          Open Auto-Advance for the selected show\n  --resolume-demo-controls  Show demo Arena dashboards, effects and looks (for captures)\n  --window-size WIDTHxHEIGHT\n  --capture-ui PATH.png   Save the native control window and exit");
                    return Ok(None);
                }
                _ => return Err(format!("Unknown option: {}", arg.to_string_lossy())),
            }
        }
        options.prepare_sample()?;
        Ok(Some(options))
    }

    /// `--sample` always uses a throwaway library, turns the remote off, and opens Plans.
    fn prepare_sample(&mut self) -> Result<(), String> {
        if !self.sample {
            return Ok(());
        }
        self.remote_enabled = false;
        self.plans = true;
        let dir = match &self.config_dir {
            Some(dir) => dir.clone(),
            None => make_sample_dir()?,
        };
        refuse_unsafe_sample_library(&dir)?;
        super::demo_content::seed_sample_service(&dir)
            .map_err(|error| format!("could not seed the sample service: {error}"))?;
        write_sample_marker(&dir)?;
        eprintln!(
            "Sample service library: {} (remote control and network features off)",
            dir.display()
        );
        self.config_dir = Some(dir);
        Ok(())
    }
}

fn make_sample_dir() -> Result<PathBuf, String> {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("canticle-sample-{}-{stamp}", std::process::id()));
    std::fs::create_dir_all(&dir)
        .map_err(|error| format!("could not create sample library: {error}"))?;
    Ok(dir)
}

/// Marks a folder that `--sample` created or already used, so a later launch can reopen it.
const SAMPLE_MARKER: &str = "canticle-sample.json";

fn refuse_unsafe_sample_library(dir: &std::path::Path) -> Result<(), String> {
    if let Ok(real) = canticle_store::paths::default_config_dir() {
        if same_or_inside(dir, &real) {
            return Err(format!(
                "--sample refuses the real library at {}",
                real.display()
            ));
        }
    }
    if dir.exists() {
        let paths = canticle_store::resolve(Some(dir)).map_err(|error| {
            format!(
                "--sample could not read the library at {}: {error}",
                dir.display()
            )
        })?;
        if let Ok(real) = canticle_store::paths::default_config_dir() {
            if same_or_inside(&paths.data_dir, &real) {
                return Err(format!(
                    "--sample refuses a data folder inside the real library at {}",
                    real.display()
                ));
            }
        }
        if !same_or_inside(&paths.data_dir, dir) {
            return Err(format!(
                "--sample refuses a data folder outside the sample library: {}",
                paths.data_dir.display()
            ));
        }
        if !folder_is_empty_or_sample(dir)? {
            return Err(format!(
                "--sample needs an empty folder or a previous sample library, not {}",
                dir.display()
            ));
        }
    }
    Ok(())
}

fn folder_is_empty_or_sample(dir: &std::path::Path) -> Result<bool, String> {
    if dir.join(SAMPLE_MARKER).is_file() {
        return Ok(true);
    }
    let mut entries = std::fs::read_dir(dir)
        .map_err(|error| format!("could not read sample library {}: {error}", dir.display()))?;
    Ok(entries.next().is_none())
}

fn write_sample_marker(dir: &std::path::Path) -> Result<(), String> {
    std::fs::write(dir.join(SAMPLE_MARKER), "{\"sample\":true}\n").map_err(|error| {
        format!(
            "could not mark the sample library {}: {error}",
            dir.display()
        )
    })
}

fn same_or_inside(path: &std::path::Path, root: &std::path::Path) -> bool {
    let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    path == root || path.starts_with(&root)
}

pub(super) struct Capture {
    path: PathBuf,
    frames_remaining: u32,
}

impl Capture {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            // PROWORSHIP_CAPTURE_FRAMES waits longer, for captures of live external data.
            frames_remaining: std::env::var("PROWORSHIP_CAPTURE_FRAMES")
                .ok()
                .and_then(|n| n.parse().ok())
                .unwrap_or(30),
        }
    }

    pub fn update(&mut self, ctx: &eframe::egui::Context) {
        if self.frames_remaining == 0 {
            return;
        }
        self.frames_remaining -= 1;
        ctx.request_repaint();
        if self.frames_remaining == 0 {
            let path = self.path.clone();
            let ctx = ctx.clone();
            let callback_ctx = ctx.clone();
            ctx.request_screenshot(move |capture| {
                let result = image::save_buffer_with_format(
                    &path,
                    capture.as_raw(),
                    capture.width() as u32,
                    capture.height() as u32,
                    image::ColorType::Rgba8,
                    image::ImageFormat::Png,
                );
                match result {
                    Ok(()) => eprintln!("UI capture saved: {}", path.display()),
                    Err(error) => eprintln!("UI capture failed: {error}"),
                }
                callback_ctx.send_viewport_cmd_to(
                    eframe::egui::ViewportId::ROOT,
                    eframe::egui::ViewportCommand::Close,
                );
            });
        }
    }
}

/// `PROWORSHIP_SMOKE_QUIT_AFTER_SECS=N`: close the window normally N seconds after launch.
/// CI's launch smoke test uses it to check that a packaged build starts, stays up, and
/// quits cleanly (exit code 0) without anyone at the keyboard.
pub(super) struct SmokeQuit {
    at: std::time::Instant,
    sent: bool,
}

impl SmokeQuit {
    pub fn from_env() -> Option<Self> {
        let secs: f64 = std::env::var("PROWORSHIP_SMOKE_QUIT_AFTER_SECS")
            .ok()?
            .trim()
            .parse()
            .ok()?;
        if !secs.is_finite() || secs < 0.0 {
            return None;
        }
        let secs = secs.clamp(0.0, 24.0 * 60.0 * 60.0);
        Some(Self {
            at: std::time::Instant::now() + std::time::Duration::from_secs_f64(secs),
            sent: false,
        })
    }

    #[cfg(test)]
    pub fn already_sent() -> Self {
        Self {
            at: std::time::Instant::now(),
            sent: true,
        }
    }

    /// The smoke test has asked the window to close.
    pub fn sent(&self) -> bool {
        self.sent
    }

    pub fn update(&mut self, ctx: &eframe::egui::Context) {
        if self.sent {
            return;
        }
        let now = std::time::Instant::now();
        if now >= self.at {
            self.sent = true;
            eprintln!("PROWORSHIP_SMOKE_QUIT_AFTER_SECS reached: closing");
            ctx.send_viewport_cmd_to(
                eframe::egui::ViewportId::ROOT,
                eframe::egui::ViewportCommand::Close,
            );
        } else {
            ctx.request_repaint_after(self.at - now);
        }
    }
}

/// Per-machine view preferences that survive restarts (`proworship-ui.json` next to the
/// FreeShow data; real FreeShow ignores the file).
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct UiPrefs {
    pub drawer_collapsed: bool,
    pub presenter_mode: bool,
    pub continuous_plan: bool,
    pub slide_grid_size: f32,
    /// Settings reopens on this page (`SettingsTab::index`).
    pub settings_page: u8,
    /// First-run checklist dismissed. Missing on older files means already done.
    #[serde(default = "default_first_run_done")]
    pub first_run_done: bool,
}

fn default_first_run_done() -> bool {
    true
}

fn library_already_present(config_dir: &std::path::Path) -> bool {
    ["shows.json", "projects.json", "settings.json"]
        .into_iter()
        .any(|name| config_dir.join(name).exists())
        || config_dir.join("Shows").is_dir()
}

impl Default for UiPrefs {
    fn default() -> Self {
        Self {
            drawer_collapsed: false,
            presenter_mode: false,
            continuous_plan: true,
            slide_grid_size: 200.0,
            settings_page: 0,
            first_run_done: false,
        }
    }
}

impl UiPrefs {
    const FILE: &'static str = "proworship-ui.json";

    pub fn load(config_dir: &std::path::Path) -> Self {
        let path = config_dir.join(Self::FILE);
        let file_present = path.exists() || path.with_extension("json.bak").exists();
        let (prefs, warning) = canticle_store::load_with_backup::<Self>(&path);
        if let Some(warning) = warning {
            eprintln!("{warning}");
        }
        let mut prefs = prefs
            .map(|mut p| {
                p.slide_grid_size = p.slide_grid_size.clamp(120.0, 320.0);
                p
            })
            .unwrap_or_default();
        // Older installs never wrote this file. A library already on disk is not a first run.
        if !file_present && library_already_present(config_dir) {
            prefs.first_run_done = true;
        }
        prefs
    }

    pub fn save(&self, config_dir: &std::path::Path) -> anyhow::Result<()> {
        canticle_store::save_prefs(&config_dir.join(Self::FILE), self)
    }
}

#[cfg(test)]
mod prefs_tests {
    #[test]
    fn smoke_quit_rejects_non_finite_and_negative_delays() {
        std::env::set_var("PROWORSHIP_SMOKE_QUIT_AFTER_SECS", "NaN");
        assert!(super::SmokeQuit::from_env().is_none());
        std::env::set_var("PROWORSHIP_SMOKE_QUIT_AFTER_SECS", "-1");
        assert!(super::SmokeQuit::from_env().is_none());
        std::env::remove_var("PROWORSHIP_SMOKE_QUIT_AFTER_SECS");
    }

    #[test]
    fn prefs_round_trip_and_tolerate_missing_or_bad_files() {
        let dir = std::env::temp_dir().join(format!("canticle-prefs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(super::UiPrefs::load(&dir), super::UiPrefs::default());
        let prefs = super::UiPrefs {
            drawer_collapsed: true,
            presenter_mode: true,
            continuous_plan: false,
            slide_grid_size: 260.0,
            settings_page: 3,
            first_run_done: false,
        };
        prefs.save(&dir).unwrap();
        assert_eq!(super::UiPrefs::load(&dir), prefs);
        std::fs::write(dir.join("proworship-ui.json"), "{\"slideGridSize\": 9999}").unwrap();
        let loaded = super::UiPrefs::load(&dir);
        assert_eq!(
            (loaded.slide_grid_size, loaded.continuous_plan),
            (320.0, true),
            "clamped, missing keys default"
        );
        assert!(!loaded.presenter_mode);
        std::fs::write(dir.join("proworship-ui.json"), "not json").unwrap();
        assert_eq!(super::UiPrefs::load(&dir), super::UiPrefs::default());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn sample_refuses_the_real_library() {
        let real = canticle_store::paths::default_config_dir().unwrap();
        let error = super::refuse_unsafe_sample_library(&real).unwrap_err();
        assert!(
            error.contains("--sample refuses the real library"),
            "{error}"
        );
        let nested = real.join("Shows");
        assert!(super::refuse_unsafe_sample_library(&nested).is_err());
        let throwaway =
            std::env::temp_dir().join(format!("canticle-sample-ok-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&throwaway);
        std::fs::create_dir_all(&throwaway).unwrap();
        super::refuse_unsafe_sample_library(&throwaway).unwrap();
        std::fs::remove_dir_all(&throwaway).ok();
    }

    #[test]
    fn sample_refuses_a_relocated_data_path_into_the_real_library() {
        let real = canticle_store::paths::default_config_dir().unwrap();
        let dir =
            std::env::temp_dir().join(format!("canticle-sample-relocate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("config.json"),
            format!("{{\"dataPath\":{}}}", serde_json::to_string(&real).unwrap()),
        )
        .unwrap();
        let error = super::refuse_unsafe_sample_library(&dir).unwrap_err();
        assert!(
            error.contains("real library") || error.contains("outside the sample library"),
            "{error}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn sample_refuses_a_non_empty_unmarked_folder() {
        let dir = std::env::temp_dir().join(format!("canticle-sample-busy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("shows.json"), "{}").unwrap();
        let error = super::refuse_unsafe_sample_library(&dir).unwrap_err();
        assert!(
            error.contains("empty folder or a previous sample library"),
            "{error}"
        );
        std::fs::write(dir.join(super::SAMPLE_MARKER), "{\"sample\":true}\n").unwrap();
        super::refuse_unsafe_sample_library(&dir).unwrap();
        std::fs::remove_dir_all(&dir).ok();
    }
}
