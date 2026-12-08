//! Build/release tooling: `cargo run -p xtask -- <command>`.
//!
//! `bundle [--release]` builds the app and wraps it as `target/<profile>/ProWorship.app`,
//! so macOS shows "ProWorship" in the menu bar, Dock and ⌘-Tab (a bare binary shows its
//! file name) and asks for the microphone with our own explanation.
//!
//! `dmg [--release]` does the same, then makes `target/<profile>/ProWorship-<version>.dmg`:
//! the usual drag-to-Applications disk image.
//!
//! `--songs DIR` (either command) is for a personal build: it copies DIR's `.show` files
//! into the app (`Contents/Resources/Songs`), and the app adds any it doesn't have to the
//! Library on launch. The disk image is then named `ProWorship-<version>-personal.dmg`.
//! Builds without it (CI, releases) always clear that folder, so they never carry songs.

use anyhow::{bail, Context};
use std::path::{Path, PathBuf};
use std::process::Command;

const APP_NAME: &str = "ProWorship";
const BUNDLE_ID: &str = "app.proworship.ProWorship";
const EXECUTABLE: &str = "proworship";

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let release = args.iter().any(|a| a == "--release");
    let songs = args.iter().position(|a| a == "--songs").map(|i| {
        args.get(i + 1).map(PathBuf::from).context("--songs needs a folder of .show files")
    }).transpose()?;
    match args.first().map(String::as_str) {
        Some("bundle") => bundle(release, songs.as_deref()).map(drop),
        Some("dmg") => dmg(release, songs.as_deref()),
        _ => {
            println!("usage: cargo run -p xtask -- bundle|dmg [--release] [--songs DIR]");
            Ok(())
        }
    }
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().expect("xtask sits in the workspace").to_path_buf()
}

fn bundle(release: bool, songs: Option<&Path>) -> anyhow::Result<PathBuf> {
    let root = workspace_root();
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let mut build = Command::new(cargo);
    build.current_dir(&root).args(["build", "-p", "freeshow-app", "--bin", EXECUTABLE]);
    if release { build.arg("--release"); }
    if !build.status().context("running cargo build")?.success() { bail!("cargo build failed"); }

    let profile = if release { "release" } else { "debug" };
    let binary = root.join("target").join(profile).join(EXECUTABLE);
    let app = root.join("target").join(profile).join(format!("{APP_NAME}.app"));
    let macos = app.join("Contents/MacOS");
    std::fs::create_dir_all(&macos)?;
    std::fs::copy(&binary, macos.join(EXECUTABLE)).with_context(|| format!("copying {}", binary.display()))?;
    std::fs::write(app.join("Contents/Info.plist"), info_plist(env!("CARGO_PKG_VERSION")))?;
    bundle_songs(&app, songs)?;
    // Ad-hoc signature over the whole bundle, so Apple Silicon runs it and the Info.plist
    // (name, microphone text) is bound to the executable. Not notarized.
    if cfg!(target_os = "macos") {
        let signed = Command::new("codesign").args(["--force", "--sign", "-"]).arg(&app).status().context("running codesign")?;
        if !signed.success() { bail!("codesign failed"); }
    }
    println!("{}", app.display());
    Ok(app)
}

/// Personal builds only: copy a folder's `.show` files into the app. Always clears what an
/// earlier personal build left in the same `target/` bundle first.
fn bundle_songs(app: &Path, songs: Option<&Path>) -> anyhow::Result<()> {
    let dest = app.join("Contents/Resources/Songs");
    match std::fs::remove_dir_all(&dest) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e).with_context(|| format!("clearing {}", dest.display())),
    }
    let Some(songs) = songs else { return Ok(()) };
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
    println!("bundled {count} songs from {}", songs.display());
    Ok(())
}

fn dmg(release: bool, songs: Option<&Path>) -> anyhow::Result<()> {
    let app = bundle(release, songs)?;
    let out_dir = app.parent().expect("bundle sits in target/<profile>").to_path_buf();
    let staging = out_dir.join("dmg-staging");
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging)?;
    let copied = Command::new("ditto").arg(&app).arg(staging.join(format!("{APP_NAME}.app"))).status().context("running ditto")?;
    if !copied.success() { bail!("copying the app failed"); }
    #[cfg(unix)]
    std::os::unix::fs::symlink("/Applications", staging.join("Applications"))?;
    let suffix = if songs.is_some() { "-personal" } else { "" };
    let dmg = out_dir.join(format!("{APP_NAME}-{}{suffix}.dmg", env!("CARGO_PKG_VERSION")));
    // hdiutil fails now and then on CI runners ("Resource busy"), so try a few times.
    let mut made = false;
    for attempt in 1..=4 {
        let status = Command::new("hdiutil")
            .args(["create", "-volname", APP_NAME, "-fs", "HFS+", "-format", "UDZO", "-ov", "-srcfolder"])
            .arg(&staging).arg(&dmg).status().context("running hdiutil")?;
        if status.success() { made = true; break; }
        eprintln!("hdiutil create failed (attempt {attempt} of 4)");
        std::thread::sleep(std::time::Duration::from_secs(5 * attempt));
    }
    let _ = std::fs::remove_dir_all(&staging);
    if !made { bail!("hdiutil create failed"); }
    println!("{}", dmg.display());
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
    }
}
