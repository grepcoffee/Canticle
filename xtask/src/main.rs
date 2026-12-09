//! Build/release tooling: `cargo run -p xtask -- <command>`.
//!
//! `bundle [--release]` builds the app and wraps it as `target/<profile>/ProWorship.app`,
//! so macOS shows "ProWorship" in the menu bar, Dock and ⌘-Tab (a bare binary shows its
//! file name) and asks for the microphone with our own explanation.
//!
//! `dmg [--release]` does the same, then makes `target/<profile>/ProWorship-<version>.dmg`:
//! a branded drag-to-Applications disk image (stage-light background, icon positions).
//!
//! `pkg [--release]` does the same, then makes `target/<profile>/ProWorship-<version>.pkg`:
//! a double-click installer that puts ProWorship.app in /Applications.
//!
//! Both copy the example songs in `songs/` (public-domain hymns) into the app
//! (`Contents/Resources/Songs`); the app adds any the Library doesn't have on launch.
//! They also download pinned static `ffmpeg`/`ffprobe` into `Contents/MacOS` (cached under
//! `target/ffmpeg-cache/`) so video backgrounds work without a separate Homebrew install.

use anyhow::{bail, Context};
use std::path::{Path, PathBuf};
use std::process::Command;

const APP_NAME: &str = "ProWorship";
const BUNDLE_ID: &str = "app.proworship.ProWorship";
const EXECUTABLE: &str = "proworship";

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let release = args.iter().any(|a| a == "--release");
    match args.first().map(String::as_str) {
        Some("bundle") => bundle(release).map(drop),
        Some("dmg") => dmg(release),
        Some("pkg") => pkg(release),
        _ => {
            println!("usage: cargo run -p xtask -- bundle|dmg|pkg [--release]");
            Ok(())
        }
    }
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().expect("xtask sits in the workspace").to_path_buf()
}

fn bundle(release: bool) -> anyhow::Result<PathBuf> {
    let root = workspace_root();
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let mut build = Command::new(cargo);
    build.current_dir(&root).args(["build", "-p", "proworship-app", "--bin", EXECUTABLE]);
    if release { build.arg("--release"); }
    if !build.status().context("running cargo build")?.success() { bail!("cargo build failed"); }

    let profile = if release { "release" } else { "debug" };
    let binary = root.join("target").join(profile).join(EXECUTABLE);
    let app = root.join("target").join(profile).join(format!("{APP_NAME}.app"));
    let macos = app.join("Contents/MacOS");
    std::fs::create_dir_all(&macos)?;
    std::fs::copy(&binary, macos.join(EXECUTABLE)).with_context(|| format!("copying {}", binary.display()))?;
    std::fs::write(app.join("Contents/Info.plist"), info_plist(env!("CARGO_PKG_VERSION")))?;
    bundle_songs(&app, &root.join("songs"))?;
    let resources = app.join("Contents/Resources");
    std::fs::create_dir_all(&resources)?;
    std::fs::copy(root.join("assets/icon/ProWorship.icns"), resources.join("ProWorship.icns")).context("copying the app icon")?;
    bundle_ffmpeg(&app, &root.join("target").join("ffmpeg-cache"))?;
    // Ad-hoc signature over the whole bundle, so Apple Silicon runs it and the Info.plist
    // (name, microphone text) is bound to the executable. Not notarized.
    if cfg!(target_os = "macos") {
        let signed = Command::new("codesign").args(["--force", "--deep", "--sign", "-"]).arg(&app).status().context("running codesign")?;
        if !signed.success() { bail!("codesign failed"); }
    }
    println!("{}", app.display());
    Ok(app)
}

/// Static `ffmpeg` / `ffprobe` from eugeneware/ffmpeg-static (pinned). ~87 MB total; GPL,
/// same family as ProWorship. Cached under `target/ffmpeg-cache/` so CI and local builds
/// only download once.
const FFMPEG_RELEASE: &str = "b6.1.1";
const FFMPEG_BASE: &str = "https://github.com/eugeneware/ffmpeg-static/releases/download/b6.1.1";

fn ffmpeg_host_tag() -> anyhow::Result<&'static str> {
    match std::env::consts::ARCH {
        "aarch64" => Ok("darwin-arm64"),
        "x86_64" => Ok("darwin-x64"),
        other => bail!("no bundled ffmpeg for arch {other}; install ffmpeg yourself or build on arm64/x64 macOS"),
    }
}

fn bundle_ffmpeg(app: &Path, cache: &Path) -> anyhow::Result<()> {
    let host = ffmpeg_host_tag()?;
    std::fs::create_dir_all(cache)?;
    let macos = app.join("Contents/MacOS");
    let resources = app.join("Contents/Resources");
    for tool in ["ffmpeg", "ffprobe"] {
        let gz_name = format!("{tool}-{host}.gz");
        let gz_path = cache.join(&gz_name);
        if !gz_path.is_file() {
            let url = format!("{FFMPEG_BASE}/{gz_name}");
            println!("downloading {url}");
            let status = Command::new("curl").args(["-fL", "--retry", "3", "-o"]).arg(&gz_path).arg(&url).status()
                .with_context(|| format!("downloading {url}"))?;
            if !status.success() {
                let _ = std::fs::remove_file(&gz_path);
                bail!("curl failed for {url}");
            }
        }
        let dest = macos.join(tool);
        let gunzip = Command::new("gunzip").args(["-c"]).arg(&gz_path).output()
            .with_context(|| format!("running gunzip on {}", gz_path.display()))?;
        if !gunzip.status.success() {
            bail!("gunzip failed for {}: {}", gz_path.display(), String::from_utf8_lossy(&gunzip.stderr));
        }
        std::fs::write(&dest, &gunzip.stdout).with_context(|| format!("writing {}", dest.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o755))?;
        }
        println!("bundled {tool} ({FFMPEG_RELEASE} {host})");
    }
    let license_name = format!("{host}.LICENSE");
    let license_cache = cache.join(&license_name);
    if !license_cache.is_file() {
        let url = format!("{FFMPEG_BASE}/{license_name}");
        let status = Command::new("curl").args(["-fL", "--retry", "3", "-o"]).arg(&license_cache).arg(&url).status()
            .with_context(|| format!("downloading {url}"))?;
        if !status.success() {
            let _ = std::fs::remove_file(&license_cache);
            bail!("curl failed for {url}");
        }
    }
    std::fs::copy(&license_cache, resources.join("FFmpeg.LICENSE")).context("copying FFmpeg license")?;
    Ok(())
}

/// Copy the example songs' `.show` files into the app, replacing whatever an earlier build
/// left in the same `target/` bundle.
fn bundle_songs(app: &Path, songs: &Path) -> anyhow::Result<()> {
    let dest = app.join("Contents/Resources/Songs");
    match std::fs::remove_dir_all(&dest) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e).with_context(|| format!("clearing {}", dest.display())),
    }
    std::fs::create_dir_all(&dest)?;
    let mut count = 0;
    for entry in std::fs::read_dir(songs).with_context(|| format!("reading {}", songs.display()))? {
        let path = entry?.path();
        if path.is_file() && path.extension().is_some_and(|e| e.eq_ignore_ascii_case("show")) {
            std::fs::copy(&path, dest.join(path.file_name().expect("a file has a name")))?;
            count += 1;
        }
    }
    if count == 0 { bail!("no .show files in {}", songs.display()); }
    println!("bundled {count} example songs");
    Ok(())
}

fn pkg(release: bool) -> anyhow::Result<()> {
    let app = bundle(release)?;
    let out_dir = app.parent().expect("bundle sits in target/<profile>").to_path_buf();
    let pkg = out_dir.join(format!("{APP_NAME}-{}.pkg", env!("CARGO_PKG_VERSION")));
    let status = Command::new("pkgbuild")
        .arg("--component").arg(&app)
        .args(["--install-location", "/Applications", "--identifier", BUNDLE_ID, "--version", env!("CARGO_PKG_VERSION")])
        .arg(&pkg)
        .status()
        .context("running pkgbuild")?;
    if !status.success() { bail!("pkgbuild failed"); }
    println!("{}", pkg.display());
    Ok(())
}

fn dmg(release: bool) -> anyhow::Result<()> {
    let app = bundle(release)?;
    let root = workspace_root();
    let out_dir = app.parent().expect("bundle sits in target/<profile>").to_path_buf();
    let staging = out_dir.join("dmg-staging");
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging)?;
    let copied = Command::new("ditto").arg(&app).arg(staging.join(format!("{APP_NAME}.app"))).status().context("running ditto")?;
    if !copied.success() { bail!("copying the app failed"); }
    #[cfg(unix)]
    std::os::unix::fs::symlink("/Applications", staging.join("Applications"))?;

    let background_src = root.join("assets/dmg/background.png");
    if !background_src.is_file() {
        bail!("missing DMG background at {}", background_src.display());
    }
    let bg_dir = staging.join(".background");
    std::fs::create_dir_all(&bg_dir)?;
    std::fs::copy(&background_src, bg_dir.join("background.png")).context("copying DMG background")?;
    let background_2x = root.join("assets/dmg/background@2x.png");
    if background_2x.is_file() {
        std::fs::copy(&background_2x, bg_dir.join("background@2x.png")).context("copying DMG @2x background")?;
    }

    let dmg = out_dir.join(format!("{APP_NAME}-{}.dmg", env!("CARGO_PKG_VERSION")));
    let rw = out_dir.join(format!("{APP_NAME}-rw.dmg"));
    let _ = std::fs::remove_file(&dmg);
    let _ = std::fs::remove_file(&rw);

    // Writable image first so Finder can set the background and icon layout, then compress.
    let mut made = false;
    for attempt in 1..=4 {
        let status = Command::new("hdiutil")
            .args(["create", "-volname", APP_NAME, "-fs", "HFS+", "-format", "UDRW", "-ov", "-srcfolder"])
            .arg(&staging)
            .arg(&rw)
            .status()
            .context("running hdiutil create")?;
        if status.success() {
            made = true;
            break;
        }
        eprintln!("hdiutil create failed (attempt {attempt} of 4)");
        std::thread::sleep(std::time::Duration::from_secs(5 * attempt));
    }
    let _ = std::fs::remove_dir_all(&staging);
    if !made {
        bail!("hdiutil create failed");
    }

    let mount = attach_dmg(&rw)?;
    let style_result = style_dmg_window(&mount);
    detach_dmg(&mount)?;
    style_result?;

    // Finder can keep the RW image busy for a few seconds after detach; wait it out.
    let _ = Command::new("sync").status();
    std::thread::sleep(std::time::Duration::from_secs(3));

    let mut converted = false;
    for attempt in 1..=8 {
        let status = Command::new("hdiutil")
            .args(["convert"])
            .arg(&rw)
            .args(["-format", "UDZO", "-imagekey", "zlib-level=9", "-ov", "-o"])
            .arg(&dmg)
            .status()
            .context("running hdiutil convert")?;
        if status.success() {
            converted = true;
            break;
        }
        eprintln!("hdiutil convert failed (attempt {attempt} of 8)");
        // Another detach/force in case something remounted or still holds the image.
        let _ = Command::new("hdiutil").args(["detach", "-quiet", "-force"]).arg(&mount).status();
        let _ = Command::new("sync").status();
        std::thread::sleep(std::time::Duration::from_secs(3 + 2 * attempt));
    }
    let _ = std::fs::remove_file(&rw);
    if !converted {
        bail!("hdiutil convert failed");
    }
    println!("{}", dmg.display());
    Ok(())
}

fn attach_dmg(rw: &Path) -> anyhow::Result<PathBuf> {
    let output = Command::new("hdiutil")
        .args(["attach", "-nobrowse", "-readwrite"])
        .arg(rw)
        .output()
        .context("running hdiutil attach")?;
    if !output.status.success() {
        bail!("hdiutil attach failed: {}", String::from_utf8_lossy(&output.stderr));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let mount = text
        .split_whitespace()
        .rev()
        .find(|p| p.starts_with("/Volumes/"))
        .map(PathBuf::from)
        .ok_or_else(|| anyhow::anyhow!("could not find mount point in hdiutil attach output:\n{text}"))?;
    Ok(mount)
}

/// Detach until the mount point is gone. Retries with `-force` so CI convert is not blocked
/// by Finder still holding the volume (“Resource temporarily unavailable”).
fn detach_dmg(mount: &Path) -> anyhow::Result<()> {
    for attempt in 1..=6 {
        let force = attempt > 2;
        let mut cmd = Command::new("hdiutil");
        cmd.args(["detach", "-quiet"]);
        if force {
            cmd.arg("-force");
        }
        let status = cmd.arg(mount).status().context("running hdiutil detach")?;
        if !mount.exists() {
            return Ok(());
        }
        if status.success() {
            // detach returned ok but the path can linger briefly.
            for _ in 0..10 {
                if !mount.exists() {
                    return Ok(());
                }
                std::thread::sleep(std::time::Duration::from_millis(400));
            }
        }
        eprintln!(
            "hdiutil detach{} still busy (attempt {attempt} of 6)",
            if force { " -force" } else { "" }
        );
        std::thread::sleep(std::time::Duration::from_secs(2 * attempt));
    }
    if mount.exists() {
        bail!("could not detach {}", mount.display());
    }
    Ok(())
}

/// Finder layout: stage-light background (768×512), 128px icons over the art's drop targets.
fn style_dmg_window(mount: &Path) -> anyhow::Result<()> {
    let script = format!(
        r#"
tell application "Finder"
  tell disk "{APP_NAME}"
    open
    set current view of container window to icon view
    set toolbar visible of container window to false
    set statusbar visible of container window to false
    set the bounds of container window to {{100, 100, 868, 612}}
    set opts to the icon view options of container window
    set arrangement of opts to not arranged
    set icon size of opts to 128
    set background picture of opts to file ".background:background.png"
    set position of item "{APP_NAME}.app" of container window to {{207, 226}}
    set position of item "Applications" of container window to {{478, 247}}
    update without registering applications
    delay 1
    close
    open
    delay 1
    close
  end tell
end tell
"#
    );
    let status = Command::new("osascript").arg("-e").arg(&script).status().context("running osascript for DMG layout")?;
    if !status.success() {
        // Still ship a usable DMG if Finder styling fails on a headless runner.
        eprintln!("warning: could not style the DMG window on {}; icons may use Finder defaults", mount.display());
    }
    // Give Finder a moment to flush .DS_Store before detach.
    std::thread::sleep(std::time::Duration::from_secs(3));
    let _ = Command::new("sync").status();
    Ok(())
}

/// `0.1.0-alpha.1` -> `0.1.0`: macOS wants plain numbers in the bundle versions.
fn bundle_version(version: &str) -> &str {
    version.split(['-', '+']).next().unwrap_or(version)
}

fn info_plist(version: &str) -> String {
    let short = bundle_version(version);
    format!(r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleName</key><string>{APP_NAME}</string>
	<key>CFBundleDisplayName</key><string>{APP_NAME}</string>
	<key>CFBundleIdentifier</key><string>{BUNDLE_ID}</string>
	<key>CFBundleExecutable</key><string>{EXECUTABLE}</string>
	<key>CFBundlePackageType</key><string>APPL</string>
	<key>CFBundleShortVersionString</key><string>{short}</string>
	<key>CFBundleVersion</key><string>{short}</string>
	<key>ProWorshipVersion</key><string>{version}</string>
	<key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
	<key>CFBundleIconFile</key><string>ProWorship</string>
	<key>LSApplicationCategoryType</key><string>public.app-category.productivity</string>
	<key>LSMinimumSystemVersion</key><string>12.0</string>
	<key>NSHighResolutionCapable</key><true/>
	<key>NSSupportsAutomaticGraphicsSwitching</key><true/>
	<key>NSMicrophoneUsageDescription</key><string>ProWorship listens to the service to find the scripture being read and follow the song being sung. Audio stays on this Mac.</string>
</dict>
</plist>
"#)
}

#[cfg(test)]
mod tests {
    #[test]
    fn plist_names_the_app_and_its_executable() {
        let plist = super::info_plist("1.2.3-alpha.1");
        assert!(plist.contains("<key>CFBundleName</key><string>ProWorship</string>"));
        assert!(plist.contains("<key>CFBundleExecutable</key><string>proworship</string>"));
        assert!(plist.contains("<key>CFBundleShortVersionString</key><string>1.2.3</string>"));
        assert!(plist.contains("<key>ProWorshipVersion</key><string>1.2.3-alpha.1</string>"));
        assert!(plist.contains("NSMicrophoneUsageDescription"));
        assert!(plist.contains("<key>CFBundleIconFile</key><string>ProWorship</string>"));
    }
}
