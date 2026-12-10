//! Build/release tooling: `cargo run -p xtask -- <command>`.
//!
//! `bundle [--release]` builds the app and wraps it as `target/<profile>/Canticle.app`,
//! so macOS shows "Canticle" in the menu bar, Dock and ⌘-Tab (a bare binary shows its
//! file name) and asks for the microphone with our own explanation.
//!
//! `dmg [--release]` does the same, then makes `target/<profile>/Canticle-<version>.dmg`:
//! a branded drag-to-Applications disk image (stage-light background, icon positions).
//!
//! `pkg [--release]` does the same, then makes `target/<profile>/Canticle-<version>.pkg`:
//! a double-click installer that puts Canticle.app in /Applications.
//!
//! Both copy the example songs in `songs/` (public-domain hymns) into the app
//! (`Contents/Resources/Songs`); the app adds any the Library doesn't have on launch.
//! They also download pinned static `ffmpeg`/`ffprobe` into `Contents/MacOS` (cached under
//! `target/ffmpeg-cache/`) so video backgrounds work without a separate Homebrew install.
//!
//! `syphon` builds the open-source Syphon framework (BSD) from a pinned upstream commit
//! into `target/syphon/Syphon.framework` with the Command Line Tools' clang (no Xcode
//! needed). `bundle` runs it too and puts the framework in `Contents/Frameworks`, so
//! Resolume Arena and other apps on the Mac can take Canticle's lyrics as a Syphon source.

use anyhow::{bail, Context};
use std::path::{Path, PathBuf};
use std::process::Command;

const APP_NAME: &str = "Canticle";
// Kept from before the rename to Canticle: macOS ties microphone permission, firewall
// rules, saved window state and installer upgrades to the bundle id, so changing it
// would re-prompt and orphan existing installs.
const BUNDLE_ID: &str = "app.proworship.ProWorship";
const EXECUTABLE: &str = "canticle";

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let release = args.iter().any(|a| a == "--release");
    match args.first().map(String::as_str) {
        Some("bundle") => bundle(release).map(drop),
        Some("dmg") => dmg(release),
        Some("pkg") => pkg(release),
        Some("syphon") => {
            build_syphon(&workspace_root()).map(|framework| println!("{}", framework.display()))
        }
        _ => {
            println!("usage: cargo run -p xtask -- bundle|dmg|pkg|syphon [--release]");
            Ok(())
        }
    }
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask sits in the workspace")
        .to_path_buf()
}

fn bundle(release: bool) -> anyhow::Result<PathBuf> {
    let root = workspace_root();
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let mut build = Command::new(cargo);
    build
        .current_dir(&root)
        .args(["build", "-p", "canticle-app", "--bin", EXECUTABLE]);
    if release {
        build.arg("--release");
    }
    if !build.status().context("running cargo build")?.success() {
        bail!("cargo build failed");
    }

    let profile = if release { "release" } else { "debug" };
    let binary = root.join("target").join(profile).join(EXECUTABLE);
    let app = root
        .join("target")
        .join(profile)
        .join(format!("{APP_NAME}.app"));
    let macos = app.join("Contents/MacOS");
    std::fs::create_dir_all(&macos)?;
    std::fs::copy(&binary, macos.join(EXECUTABLE))
        .with_context(|| format!("copying {}", binary.display()))?;
    std::fs::write(
        app.join("Contents/Info.plist"),
        info_plist(env!("CARGO_PKG_VERSION")),
    )?;
    bundle_songs(&app, &root.join("songs"))?;
    let resources = app.join("Contents/Resources");
    std::fs::create_dir_all(&resources)?;
    std::fs::copy(
        root.join("assets/icon/Canticle.icns"),
        resources.join("Canticle.icns"),
    )
    .context("copying the app icon")?;
    bundle_ffmpeg(&app, &root.join("target").join("ffmpeg-cache"))?;
    bundle_syphon(&app, &root)?;
    // Ad-hoc signature over the whole bundle, so Apple Silicon runs it and the Info.plist
    // (name, microphone text) is bound to the executable. Not notarized.
    if cfg!(target_os = "macos") {
        let signed = Command::new("codesign")
            .args(["--force", "--deep", "--sign", "-"])
            .arg(&app)
            .status()
            .context("running codesign")?;
        if !signed.success() {
            bail!("codesign failed");
        }
    }
    println!("{}", app.display());
    Ok(app)
}

/// Static `ffmpeg` / `ffprobe` from eugeneware/ffmpeg-static (pinned). ~87 MB total; GPL,
/// same family as Canticle. Cached under `target/ffmpeg-cache/` so CI and local builds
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
            let status = Command::new("curl")
                .args(["-fL", "--retry", "3", "-o"])
                .arg(&gz_path)
                .arg(&url)
                .status()
                .with_context(|| format!("downloading {url}"))?;
            if !status.success() {
                let _ = std::fs::remove_file(&gz_path);
                bail!("curl failed for {url}");
            }
        }
        let dest = macos.join(tool);
        let gunzip = Command::new("gunzip")
            .args(["-c"])
            .arg(&gz_path)
            .output()
            .with_context(|| format!("running gunzip on {}", gz_path.display()))?;
        if !gunzip.status.success() {
            bail!(
                "gunzip failed for {}: {}",
                gz_path.display(),
                String::from_utf8_lossy(&gunzip.stderr)
            );
        }
        std::fs::write(&dest, &gunzip.stdout)
            .with_context(|| format!("writing {}", dest.display()))?;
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
        let status = Command::new("curl")
            .args(["-fL", "--retry", "3", "-o"])
            .arg(&license_cache)
            .arg(&url)
            .status()
            .with_context(|| format!("downloading {url}"))?;
        if !status.success() {
            let _ = std::fs::remove_file(&license_cache);
            bail!("curl failed for {url}");
        }
    }
    std::fs::copy(&license_cache, resources.join("FFmpeg.LICENSE"))
        .context("copying FFmpeg license")?;
    Ok(())
}

/// Syphon (https://github.com/Syphon/Syphon-Framework), BSD license, pinned to a commit.
/// Built with plain clang because the upstream Xcode project needs a full Xcode install.
/// Canticle uses its OpenGL server, which needs no precompiled Metal shaders.
const SYPHON_REPO: &str = "https://github.com/Syphon/Syphon-Framework.git";
const SYPHON_COMMIT: &str = "f4761677a45b8034a3c2069ec0f3d2553da81fba";

fn build_syphon(root: &Path) -> anyhow::Result<PathBuf> {
    let out = root.join("target").join("syphon");
    let framework = out.join("Syphon.framework");
    let stamp = out.join("commit.txt");
    if framework.join("Versions/A/Syphon").is_file()
        && std::fs::read_to_string(&stamp).ok().as_deref() == Some(SYPHON_COMMIT)
    {
        return Ok(framework);
    }
    if !cfg!(target_os = "macos") {
        bail!("Syphon builds on macOS only");
    }
    let src = root.join("target").join("syphon-cache").join(SYPHON_COMMIT);
    if !src.join("SyphonOpenGLServer.m").is_file() {
        let _ = std::fs::remove_dir_all(&src);
        std::fs::create_dir_all(&src)?;
        println!("fetching Syphon {SYPHON_COMMIT}");
        let git = |args: &[&str]| -> anyhow::Result<()> {
            let status = Command::new("git")
                .current_dir(&src)
                .args(args)
                .status()
                .context("running git")?;
            if !status.success() {
                bail!("git {} failed", args.join(" "));
            }
            Ok(())
        };
        git(&["init", "-q"])?;
        git(&["fetch", "-q", "--depth", "1", SYPHON_REPO, SYPHON_COMMIT])?;
        git(&["checkout", "-q", "FETCH_HEAD"])?;
    }

    let _ = std::fs::remove_dir_all(&out);
    let objects = out.join("obj");
    // The sources include each other as <Syphon/...>, as inside a framework.
    let include = out.join("include");
    std::fs::create_dir_all(include.join("Syphon"))?;
    std::fs::create_dir_all(&objects)?;
    let mut sources = Vec::new();
    for entry in std::fs::read_dir(&src)? {
        let path = entry?.path();
        match path.extension().and_then(|e| e.to_str()) {
            Some("h") => {
                std::fs::copy(
                    &path,
                    include.join("Syphon").join(path.file_name().expect("file")),
                )?;
            }
            Some("m" | "c") => sources.push(path),
            _ => {}
        }
    }
    sources.sort();
    let arch = [
        "-arch",
        "arm64",
        "-arch",
        "x86_64",
        "-mmacosx-version-min=12.0",
    ];
    for source in &sources {
        let object = objects.join(format!(
            "{}.o",
            source.file_name().expect("file").to_string_lossy()
        ));
        let status = Command::new("clang")
            .args([
                "-c",
                "-O2",
                "-fobjc-arc",
                "-w",
                "-DSYPHON_CORE_SHARE",
                "-DGL_SILENCE_DEPRECATION",
            ])
            .args(arch)
            .arg("-include")
            .arg(src.join("Syphon_Prefix.pch"))
            .arg("-I")
            .arg(&src)
            .arg("-I")
            .arg(&include)
            .arg(source)
            .arg("-o")
            .arg(&object)
            .status()
            .context("running clang (install the Xcode Command Line Tools)")?;
        if !status.success() {
            bail!("compiling {} failed", source.display());
        }
    }
    let versions = framework.join("Versions/A");
    std::fs::create_dir_all(versions.join("Resources"))?;
    let status = Command::new("clang")
        .args(["-dynamiclib", "-fobjc-arc"])
        .args(arch)
        .args(["-install_name", "@rpath/Syphon.framework/Versions/A/Syphon"])
        .arg("-exported_symbols_list")
        .arg(src.join("Exported_Symbols.exp"))
        .args([
            "-framework",
            "Cocoa",
            "-framework",
            "OpenGL",
            "-framework",
            "IOSurface",
            "-framework",
            "Metal",
            "-framework",
            "QuartzCore",
        ])
        .args(
            std::fs::read_dir(&objects)?
                .map(|entry| entry.map(|e| e.path()))
                .collect::<Result<Vec<_>, _>>()?,
        )
        .arg("-o")
        .arg(versions.join("Syphon"))
        .status()
        .context("linking Syphon")?;
    if !status.success() {
        bail!("linking Syphon failed");
    }
    std::fs::write(versions.join("Resources/Info.plist"), syphon_plist())?;
    std::fs::copy(
        src.join("License.txt"),
        versions.join("Resources/License.txt"),
    )?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        symlink("A", framework.join("Versions/Current"))?;
        symlink("Versions/Current/Syphon", framework.join("Syphon"))?;
        symlink("Versions/Current/Resources", framework.join("Resources"))?;
    }
    let _ = std::fs::remove_dir_all(&objects);
    let _ = std::fs::remove_dir_all(&include);
    let signed = Command::new("codesign")
        .args(["--force", "--sign", "-"])
        .arg(&framework)
        .status()
        .context("running codesign")?;
    if !signed.success() {
        bail!("codesign of Syphon.framework failed");
    }
    std::fs::write(&stamp, SYPHON_COMMIT)?;
    println!("built Syphon.framework ({SYPHON_COMMIT})");
    Ok(framework)
}

fn bundle_syphon(app: &Path, root: &Path) -> anyhow::Result<()> {
    let framework = build_syphon(root)?;
    let frameworks = app.join("Contents/Frameworks");
    let dest = frameworks.join("Syphon.framework");
    let _ = std::fs::remove_dir_all(&dest);
    std::fs::create_dir_all(&frameworks)?;
    // ditto keeps the framework's symlinks.
    let copied = Command::new("ditto")
        .arg(&framework)
        .arg(&dest)
        .status()
        .context("running ditto")?;
    if !copied.success() {
        bail!("copying Syphon.framework failed");
    }
    std::fs::copy(
        framework.join("Versions/A/Resources/License.txt"),
        app.join("Contents/Resources/Syphon.LICENSE"),
    )
    .context("copying Syphon license")?;
    println!("bundled Syphon.framework");
    Ok(())
}

fn syphon_plist() -> String {
    r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleDevelopmentRegion</key><string>English</string>
	<key>CFBundleExecutable</key><string>Syphon</string>
	<key>CFBundleIdentifier</key><string>info.v002.Syphon</string>
	<key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
	<key>CFBundleName</key><string>Syphon</string>
	<key>CFBundlePackageType</key><string>FMWK</string>
	<key>CFBundleShortVersionString</key><string>5</string>
	<key>CFBundleVersion</key><string>5</string>
</dict>
</plist>
"#.to_owned()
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
        if path.is_file()
            && path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("show"))
        {
            std::fs::copy(
                &path,
                dest.join(path.file_name().expect("a file has a name")),
            )?;
            count += 1;
        }
    }
    if count == 0 {
        bail!("no .show files in {}", songs.display());
    }
    println!("bundled {count} example songs");
    Ok(())
}

fn pkg(release: bool) -> anyhow::Result<()> {
    let app = bundle(release)?;
    let out_dir = app
        .parent()
        .expect("bundle sits in target/<profile>")
        .to_path_buf();
    // `pkgbuild --component` marks the app relocatable, so Installer would update an
    // existing copy wherever it finds the bundle id, e.g. the pre-rename
    // /Applications/ProWorship.app. Build from a root with a component plist instead, so
    // the pkg always installs /Applications/Canticle.app.
    let root = out_dir.join("pkg-root");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root)?;
    let copied = Command::new("ditto")
        .arg(&app)
        .arg(root.join(format!("{APP_NAME}.app")))
        .status()
        .context("running ditto")?;
    if !copied.success() {
        bail!("copying the app into the pkg root failed");
    }
    let component_plist = out_dir.join("pkg-components.plist");
    std::fs::write(&component_plist, component_plist_xml())?;
    let pkg = out_dir.join(format!("{APP_NAME}-{}.pkg", env!("CARGO_PKG_VERSION")));
    let status = Command::new("pkgbuild")
        .arg("--root")
        .arg(&root)
        .arg("--component-plist")
        .arg(&component_plist)
        .args([
            "--install-location",
            "/Applications",
            "--identifier",
            BUNDLE_ID,
            "--version",
            env!("CARGO_PKG_VERSION"),
        ])
        .arg(&pkg)
        .status()
        .context("running pkgbuild")?;
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_file(&component_plist);
    if !status.success() {
        bail!("pkgbuild failed");
    }
    println!("{}", pkg.display());
    Ok(())
}

/// `pkgbuild --analyze` output for the app, with relocation turned off.
fn component_plist_xml() -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<array>
	<dict>
		<key>BundleHasStrictIdentifier</key>
		<true/>
		<key>BundleIsRelocatable</key>
		<false/>
		<key>BundleIsVersionChecked</key>
		<true/>
		<key>BundleOverwriteAction</key>
		<string>upgrade</string>
		<key>RootRelativeBundlePath</key>
		<string>{APP_NAME}.app</string>
	</dict>
</array>
</plist>
"#
    )
}

fn dmg(release: bool) -> anyhow::Result<()> {
    let app = bundle(release)?;
    let root = workspace_root();
    let out_dir = app
        .parent()
        .expect("bundle sits in target/<profile>")
        .to_path_buf();
    let staging = out_dir.join("dmg-staging");
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging)?;
    let copied = Command::new("ditto")
        .arg(&app)
        .arg(staging.join(format!("{APP_NAME}.app")))
        .status()
        .context("running ditto")?;
    if !copied.success() {
        bail!("copying the app failed");
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink("/Applications", staging.join("Applications"))?;

    let background_src = root.join("assets/dmg/background.png");
    if !background_src.is_file() {
        bail!("missing DMG background at {}", background_src.display());
    }
    let bg_dir = staging.join(".background");
    std::fs::create_dir_all(&bg_dir)?;
    std::fs::copy(&background_src, bg_dir.join("background.png"))
        .context("copying DMG background")?;
    let background_2x = root.join("assets/dmg/background@2x.png");
    if background_2x.is_file() {
        std::fs::copy(&background_2x, bg_dir.join("background@2x.png"))
            .context("copying DMG @2x background")?;
    }

    let dmg = out_dir.join(format!("{APP_NAME}-{}.dmg", env!("CARGO_PKG_VERSION")));
    let rw = out_dir.join(format!("{APP_NAME}-rw.dmg"));
    let _ = std::fs::remove_file(&dmg);
    let _ = std::fs::remove_file(&rw);

    // Writable image first so Finder can set the background and icon layout, then compress.
    let mut made = false;
    for attempt in 1..=4 {
        let status = Command::new("hdiutil")
            .args([
                "create",
                "-volname",
                APP_NAME,
                "-fs",
                "HFS+",
                "-format",
                "UDRW",
                "-ov",
                "-srcfolder",
            ])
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
        let _ = Command::new("hdiutil")
            .args(["detach", "-quiet", "-force"])
            .arg(&mount)
            .status();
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
        bail!(
            "hdiutil attach failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let mount = text
        .split_whitespace()
        .rev()
        .find(|p| p.starts_with("/Volumes/"))
        .map(PathBuf::from)
        .ok_or_else(|| {
            anyhow::anyhow!("could not find mount point in hdiutil attach output:\n{text}")
        })?;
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

/// Finder layout: stage-light background (768×512), 128px icons at the arrow ends.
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
    set position of item "{APP_NAME}.app" of container window to {{200, 230}}
    set position of item "Applications" of container window to {{568, 230}}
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
    let status = Command::new("osascript")
        .arg("-e")
        .arg(&script)
        .status()
        .context("running osascript for DMG layout")?;
    if !status.success() {
        // Still ship a usable DMG if Finder styling fails on a headless runner.
        eprintln!(
            "warning: could not style the DMG window on {}; icons may use Finder defaults",
            mount.display()
        );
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
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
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
	<key>CanticleVersion</key><string>{version}</string>
	<key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
	<key>CFBundleIconFile</key><string>Canticle</string>
	<key>LSApplicationCategoryType</key><string>public.app-category.productivity</string>
	<key>LSMinimumSystemVersion</key><string>12.0</string>
	<key>NSHighResolutionCapable</key><true/>
	<key>NSSupportsAutomaticGraphicsSwitching</key><true/>
	<key>NSMicrophoneUsageDescription</key><string>Canticle listens to the service to find the scripture being read and follow the song being sung. Audio stays on this Mac.</string>
</dict>
</plist>
"#
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn pkg_installs_canticle_app_without_relocating() {
        let plist = super::component_plist_xml();
        assert!(plist.contains("<key>BundleIsRelocatable</key>\n\t\t<false/>"));
        assert!(plist.contains("<string>Canticle.app</string>"));
    }

    #[test]
    fn plist_names_the_app_and_its_executable() {
        let plist = super::info_plist("1.2.3-alpha.1");
        assert!(plist.contains("<key>CFBundleName</key><string>Canticle</string>"));
        assert!(plist.contains("<key>CFBundleExecutable</key><string>canticle</string>"));
        assert!(plist.contains("<key>CFBundleShortVersionString</key><string>1.2.3</string>"));
        assert!(plist.contains("<key>CanticleVersion</key><string>1.2.3-alpha.1</string>"));
        assert!(plist.contains("NSMicrophoneUsageDescription"));
        assert!(plist.contains("<key>CFBundleIconFile</key><string>Canticle</string>"));
    }
}
