//! Finding, configuring and launching Resolume Arena on this Mac.
//!
//! The automation (the `.app` bundle, `open`, AppleScript) is macOS only: see
//! [`AUTOMATED_SETUP`]. Elsewhere the operator follows [`manual_setup_steps`].

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use anyhow::{bail, ensure, Context, Result};

/// Default install location.
pub const ARENA_APP: &str = "/Applications/Resolume Arena/Arena.app";

/// Whether Canticle can find, set up, launch and quit Arena on this computer itself.
/// Only on macOS; on Windows the operator sets Arena up by hand, and Arena has no Linux
/// build at all.
pub const AUTOMATED_SETUP: bool = cfg!(target_os = "macos");

/// Why setup isn't automated here, and what the operator does instead.
pub fn manual_setup_steps(rest_port: u16, osc_port: u16) -> String {
    manual_setup_steps_for(std::env::consts::OS, rest_port, osc_port)
}

fn manual_setup_steps_for(os: &str, rest_port: u16, osc_port: u16) -> String {
    if os == "linux" {
        return "Resolume Arena has no Linux build, so it can't run on this computer. Run \
             Arena on a Mac or Windows computer on the same network and choose Another \
             computer above."
            .into();
    }
    format!(
        "Canticle sets Arena up automatically only on a Mac. On this computer, set it up \
         by hand:\n\
         1. In Arena, open Preferences › Webserver and turn on the webserver and REST API, \
         listening on 127.0.0.1, port {rest_port}.\n\
         2. In Preferences › OSC, turn on OSC input, incoming port {osc_port}.\n\
         3. Keep Arena open while Canticle runs, then choose Test."
    )
}

fn ensure_automated(action: &str) -> Result<()> {
    ensure!(
        AUTOMATED_SETUP,
        "{action} is only automated on macOS; set Arena up by hand as Resolume settings \
         describe"
    );
    Ok(())
}

/// Where Arena keeps its Preferences XML (`~/Documents/Resolume Arena/Preferences`).
pub fn prefs_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .or_else(|| std::env::var_os("USERPROFILE"))?;
    let path = PathBuf::from(home).join("Documents/Resolume Arena/Preferences");
    path.is_dir().then_some(path)
}

pub fn arena_installed(app: &Path) -> bool {
    app.is_dir()
}

/// Whether an Arena process is running.
pub fn arena_running() -> bool {
    check_arena_running().unwrap_or(false)
}

fn check_arena_running() -> Result<bool> {
    ensure_automated("Checking for Arena")?;
    let output = successful_output(
        Command::new("/bin/ps").args(["-axo", "comm="]),
        "Check for an Arena process",
    )?;
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .any(is_arena_process))
}

fn is_arena_process(executable: &str) -> bool {
    let executable = executable.trim();
    executable == "Arena" || executable.ends_with("/Arena.app/Contents/MacOS/Arena")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Readiness {
    NotInstalled,
    /// Webserver or OSC input is switched off in Arena's Preferences.
    NeedsSetup,
    /// Preferences are right; Arena may or may not be running.
    Ready,
}

/// Read Arena's Preferences (`server.xml`, `osc.xml`) and report whether Canticle can
/// drive it with `rest_port`/`osc_port`.
pub fn readiness(app: &Path, prefs: &Path, rest_port: u16, osc_port: u16) -> Readiness {
    if !arena_installed(app) {
        return Readiness::NotInstalled;
    }
    match preference_updates(prefs, rest_port, osc_port) {
        Ok(updates)
            if updates
                .iter()
                .all(|update| update.original == update.updated) =>
        {
            Readiness::Ready
        }
        _ => Readiness::NeedsSetup,
    }
}

/// Switch on Arena's webserver (127.0.0.1 only, `rest_port`) and OSC input (`osc_port`),
/// keeping a `.proworship-backup` copy of each file the first time. Refuses while Arena is
/// running, because Arena overwrites its Preferences on quit.
pub fn enable_local_control(prefs: &Path, rest_port: u16, osc_port: u16) -> Result<()> {
    static SETUP_LOCK: Mutex<()> = Mutex::new(());
    let _guard = SETUP_LOCK
        .lock()
        .map_err(|_| anyhow::anyhow!("Arena setup lock failed"))?;
    ensure!(
        !check_arena_running()?,
        "Quit Resolume Arena before changing its Preferences"
    );
    let updates = preference_updates(prefs, rest_port, osc_port)?;
    ensure!(
        !check_arena_running()?,
        "Quit Resolume Arena before changing its Preferences"
    );
    write_updates(updates)
}

/// Launch Arena in the background and hide it once its webserver answers on `rest_port`.
///
/// Arena stalls part-way through startup if it is launched hidden (`open -j`): it waits to
/// be shown before it finishes initialising. So it is launched in the background without
/// taking focus (`open -g`), and hidden only after it is up. Hiding uses System Events; if
/// macOS refuses (Automation permission), Arena simply stays open behind Canticle.
/// Blocks for up to about two and a half minutes: call from a worker thread.
pub fn launch_hidden(app: &Path, rest_port: u16) -> Result<()> {
    ensure_automated("Launching Arena")?;
    ensure!(
        arena_installed(app),
        "Arena app not found at {}",
        app.display()
    );
    successful_output(
        Command::new("/usr/bin/open").args(["-g", "-a"]).arg(app),
        "Launch Arena in the background",
    )?;
    let address = std::net::SocketAddr::from(([127, 0, 0, 1], rest_port));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    while std::net::TcpStream::connect_timeout(&address, std::time::Duration::from_millis(500))
        .is_err()
    {
        ensure!(
            std::time::Instant::now() < deadline,
            "Arena started but its webserver isn't answering on port {rest_port}. If this computer is locked, unlock it: Arena finishes starting only on an unlocked screen."
        );
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    // Arena shows its window again when its startup composition finishes loading, a few
    // seconds after the webserver answers, so keep it hidden through that window.
    let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while std::time::Instant::now() < until {
        let _ = hide_arena();
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    Ok(())
}

/// Hide Arena's windows (like ⌘H) without quitting it.
pub fn hide_arena() -> Result<()> {
    ensure_automated("Hiding Arena")?;
    successful_output(
        Command::new("/usr/bin/osascript").args([
            "-e",
            r#"tell application "System Events" to tell (first application process whose bundle identifier is "com.resolume.arena") to if visible then set visible to false"#,
        ]),
        "Hide Arena",
    )?;
    Ok(())
}

/// Ask Arena to quit normally (AppleScript `quit`), so it saves its own state.
///
/// Arena answers with its own "Do you really want to quit?" dialog (Quit / Cancel /
/// Save & Quit), which makes AppleScript report "User canceled" (-128) straight away
/// while the dialog stays open. That is not a failure: the caller waits for the
/// operator to answer it, watching [`arena_running`].
pub fn quit_arena() -> Result<()> {
    ensure_automated("Quitting Arena")?;
    if check_arena_running()? {
        let output = Command::new("/usr/bin/osascript")
            .args(["-e", r#"tell application id "com.resolume.arena" to quit"#])
            .output()
            .context("Quit Arena")?;
        if !output.status.success() && !is_quit_prompt(&String::from_utf8_lossy(&output.stderr)) {
            anyhow::bail!(
                "Quit Arena failed ({}): {}",
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }
    }
    Ok(())
}

/// Whether osascript's error means Arena put up its own quit confirmation.
fn is_quit_prompt(stderr: &str) -> bool {
    stderr.contains("(-128)")
}

#[cfg(test)]
mod quit_prompt_tests {
    #[test]
    fn arena_quit_confirmation_is_not_a_failure() {
        assert!(super::is_quit_prompt(
            "44:48: execution error: Arena got an error: User canceled. (-128)"
        ));
        assert!(!super::is_quit_prompt(
            "execution error: Application isn’t running. (-600)"
        ));
    }
}

fn successful_output(command: &mut Command, action: &str) -> Result<Output> {
    let output = command.output().with_context(|| action.to_owned())?;
    ensure!(
        output.status.success(),
        "{action} failed ({}): {}",
        output.status,
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(output)
}

struct PreferenceUpdate {
    path: PathBuf,
    original: String,
    updated: String,
}

fn preference_updates(
    prefs: &Path,
    rest_port: u16,
    osc_port: u16,
) -> Result<[PreferenceUpdate; 2]> {
    ensure!(
        rest_port != 0 && osc_port != 0,
        "Arena ports must be nonzero"
    );

    let patch_file = |file, elements: &[&str], values: &[(&str, &str)]| {
        let path = prefs.join(file);
        let original =
            fs::read_to_string(&path).with_context(|| format!("Read {}", path.display()))?;
        let updated = patch_attributes(&original, elements, values)
            .with_context(|| format!("Read settings from {}", path.display()))?;
        Ok::<_, anyhow::Error>(PreferenceUpdate {
            path,
            original,
            updated,
        })
    };

    Ok([
        patch_file(
            "server.xml",
            &["ServerController"],
            &[
                ("enabled", "1"),
                ("address", "127.0.0.1"),
                ("port", &rest_port.to_string()),
            ],
        )?,
        patch_file(
            "osc.xml",
            &["OscController", "Input"],
            &[("Enabled", "1"), ("Port", &osc_port.to_string())],
        )?,
    ])
}

fn write_updates(updates: [PreferenceUpdate; 2]) -> Result<()> {
    let mut replacements = Vec::new();
    for update in &updates {
        if update.original != update.updated {
            let replacement = stage_update(update)
                .with_context(|| format!("Prepare update for {}", update.path.display()))?;
            replacements.push((&update.path, replacement));
        }
    }
    for (path, replacement) in replacements {
        fs::rename(&replacement.0, path).with_context(|| format!("Replace {}", path.display()))?;
    }
    Ok(())
}

fn stage_update(update: &PreferenceUpdate) -> Result<TempFile> {
    let permissions = fs::metadata(&update.path)?.permissions();
    let replacement = TempFile::write(&update.path, update.updated.as_bytes(), &permissions)?;
    let backup_path = with_suffix(&update.path, ".proworship-backup");
    if !backup_path.is_file() {
        let backup = TempFile::write(&update.path, update.original.as_bytes(), &permissions)?;
        match fs::hard_link(&backup.0, &backup_path) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::AlreadyExists && backup_path.is_file() => {}
            Err(error) => return Err(error).context("Create Arena Preferences backup"),
        }
    }
    Ok(replacement)
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = OsString::from(path.as_os_str());
    name.push(suffix);
    PathBuf::from(name)
}

// Both the replacement and the backup are written fully in the same directory
// before publishing either name.
struct TempFile(PathBuf);

impl TempFile {
    fn write(path: &Path, bytes: &[u8], permissions: &fs::Permissions) -> Result<Self> {
        static NEXT_FILE: AtomicU64 = AtomicU64::new(0);
        let (temp, mut file) = loop {
            let number = NEXT_FILE.fetch_add(1, Ordering::Relaxed);
            let temp = with_suffix(
                path,
                &format!(".canticle-{}-{number}.tmp", std::process::id()),
            );
            match File::options().write(true).create_new(true).open(&temp) {
                Ok(file) => break (Self(temp), file),
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error).context("Create temporary Arena Preferences file"),
            }
        };
        file.set_permissions(permissions.clone())?;
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(temp)
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

struct OpeningTag<'a> {
    name: &'a str,
    attributes: Vec<(&'a str, Range<usize>)>,
    end: usize,
    self_closing: bool,
}

// Find the original attribute value byte ranges so spacing, quoting, and unrelated XML
// survive an edit. Arena writes plain UTF-8 XML with quoted attribute values.
fn patch_attributes(xml: &str, elements: &[&str], values: &[(&str, &str)]) -> Result<String> {
    let mut parents = Vec::new();
    let mut offset = 0;
    let mut target = None;
    while let Some(next) = xml[offset..].find('<') {
        offset += next + 1;
        let rest = &xml[offset..];
        if let Some((start, end)) = [("!--", "-->"), ("?", "?>"), ("![CDATA[", "]]>")]
            .into_iter()
            .find(|(start, _)| rest.starts_with(start))
        {
            offset += start.len()
                + rest[start.len()..]
                    .find(end)
                    .context("Unclosed XML section")?
                + end.len();
        } else if let Some(closing) = rest.strip_prefix('/') {
            let end = closing.find('>').context("Unclosed XML tag")?;
            ensure!(
                parents.pop() == Some(closing[..end].trim()),
                "Mismatched XML closing tag"
            );
            offset += end + 2;
        } else {
            let tag = opening_tag(xml, offset)?;
            if elements.last() == Some(&tag.name) && parents == elements[..elements.len() - 1] {
                ensure!(target.is_none(), "Duplicate {} element", tag.name);
                target = Some((
                    tag.attributes,
                    tag.end - if tag.self_closing { 2 } else { 1 },
                ));
            }
            if !tag.self_closing {
                parents.push(tag.name);
            }
            offset = tag.end;
        }
    }
    ensure!(parents.is_empty(), "Unclosed XML element");
    let (attributes, insert_at) =
        target.with_context(|| format!("Missing XML element {}", elements.join("/")))?;
    let mut replacements = Vec::with_capacity(values.len());
    let mut missing = String::new();
    for (name, value) in values {
        let mut matches = attributes.iter().filter(|(attribute, _)| attribute == name);
        if let Some((_, range)) = matches.next() {
            ensure!(matches.next().is_none(), "Duplicate XML attribute {name}");
            replacements.push((range.clone(), *value));
        } else {
            use std::fmt::Write as _;
            write!(missing, r#" {name}="{value}""#)?;
        }
    }
    replacements.sort_unstable_by_key(|(range, _)| range.start);
    let mut updated = xml.to_owned();
    updated.insert_str(insert_at, &missing);
    for (range, value) in replacements.into_iter().rev() {
        updated.replace_range(range, value);
    }
    Ok(updated)
}

fn opening_tag(xml: &str, start: usize) -> Result<OpeningTag<'_>> {
    let rest = &xml[start..];
    let name_end = rest
        .find(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>')
        .context("Unclosed XML tag")?;
    let name = &rest[..name_end];
    ensure!(
        !name.is_empty() && !name.starts_with('!'),
        "Unsupported XML tag"
    );
    let mut offset = start + name_end;
    let mut attributes = Vec::new();
    loop {
        let rest = xml[offset..].trim_start_matches(|c: char| c.is_ascii_whitespace());
        offset = xml.len() - rest.len();
        let self_closing = rest.starts_with("/>");
        if self_closing || rest.starts_with('>') {
            return Ok(OpeningTag {
                name,
                attributes,
                end: offset + if self_closing { 2 } else { 1 },
                self_closing,
            });
        }

        let end = rest
            .find(|c: char| c.is_ascii_whitespace() || "=/>".contains(c))
            .context("Unclosed XML attribute")?;
        let attribute = &rest[..end];
        ensure!(!attribute.is_empty(), "Invalid XML attribute name");
        let rest = rest[end..]
            .trim_start_matches(|c: char| c.is_ascii_whitespace())
            .strip_prefix('=')
            .context("Missing XML attribute assignment")?
            .trim_start_matches(|c: char| c.is_ascii_whitespace());
        let Some(quote @ ('\'' | '"')) = rest.chars().next() else {
            bail!("XML attribute values must be quoted");
        };
        let end = rest[1..]
            .find(quote)
            .context("Unclosed XML attribute value")?;
        let start = xml.len() - rest.len() + 1;
        attributes.push((attribute, start..start + end));
        offset = start + end + 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SERVER_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<ServerController name="ServerController" enabled="0" port="8080" address="0.0.0.0" root="folder &gt; output">
  <versionInfo majorVersion="7" minorVersion="29"/>
</ServerController>
"#;
    const OSC_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<OscController>
  <versionInfo majorVersion="7" minorVersion="29"/>
  <!-- <Input Enabled="0" Port="7000"/> -->
  <Input Enabled = '0' Port="7000"/>
  <Output enabled="0" Port="7000" address="0.0.0.0"/>
</OscController>
"#;

    #[test]
    fn patches_only_arena_settings_and_keeps_original_backups() {
        let temp = TestDir::new();
        let prefs = &temp.0;
        let app = prefs.join("Arena.app");
        let server = prefs.join("server.xml");
        let osc = prefs.join("osc.xml");
        fs::write(&server, SERVER_XML).unwrap();
        fs::write(&osc, OSC_XML).unwrap();
        assert_eq!(readiness(&app, prefs, 8081, 7001), Readiness::NotInstalled);
        fs::create_dir(&app).unwrap();
        assert_eq!(readiness(&app, prefs, 8081, 7001), Readiness::NeedsSetup);

        write_updates(preference_updates(prefs, 8081, 7001).unwrap()).unwrap();
        assert_eq!(readiness(&app, prefs, 8081, 7001), Readiness::Ready);
        assert_eq!(readiness(&app, prefs, 8081, 7000), Readiness::NeedsSetup);
        assert_eq!(
            fs::read_to_string(&server).unwrap(),
            SERVER_XML.replace(
                r#"enabled="0" port="8080" address="0.0.0.0""#,
                r#"enabled="1" port="8081" address="127.0.0.1""#,
            ),
        );
        assert_eq!(
            fs::read_to_string(&osc).unwrap(),
            OSC_XML.replace(
                r#"Enabled = '0' Port="7000""#,
                r#"Enabled = '1' Port="7001""#
            ),
        );

        write_updates(preference_updates(prefs, 8082, 7002).unwrap()).unwrap();
        assert_eq!(readiness(&app, prefs, 8082, 7002), Readiness::Ready);
        assert_eq!(
            fs::read_to_string(with_suffix(&server, ".proworship-backup")).unwrap(),
            SERVER_XML,
        );
        assert_eq!(
            fs::read_to_string(with_suffix(&osc, ".proworship-backup")).unwrap(),
            OSC_XML,
        );
        assert_eq!(fs::read_dir(prefs).unwrap().count(), 5);
    }

    #[test]
    fn malformed_osc_input_does_not_stage_any_writes() {
        let temp = TestDir::new();
        let server = temp.0.join("server.xml");
        fs::write(&server, SERVER_XML).unwrap();
        fs::write(temp.0.join("osc.xml"), "<OscController><Input Enabled='0'").unwrap();
        assert!(preference_updates(&temp.0, 8080, 7000).is_err());
        assert_eq!(fs::read_to_string(server).unwrap(), SERVER_XML);
        assert_eq!(fs::read_dir(&temp.0).unwrap().count(), 2);
    }

    #[test]
    fn failed_backup_keeps_both_preference_files_intact() {
        let temp = TestDir::new();
        let server = temp.0.join("server.xml");
        let osc = temp.0.join("osc.xml");
        fs::write(&server, SERVER_XML).unwrap();
        fs::write(&osc, OSC_XML).unwrap();
        fs::create_dir(with_suffix(&osc, ".proworship-backup")).unwrap();
        let updates = preference_updates(&temp.0, 8080, 7000).unwrap();
        assert!(write_updates(updates).is_err());
        assert_eq!(fs::read_to_string(server).unwrap(), SERVER_XML);
        assert_eq!(fs::read_to_string(osc).unwrap(), OSC_XML);
    }

    #[test]
    fn adds_omitted_attributes_on_the_direct_child() {
        let xml =
            r#"<OscController><Other message="a > b"><Input/></Other><Input/></OscController>"#;
        let updated =
            patch_attributes(xml, &["OscController", "Input"], &[("Enabled", "1")]).unwrap();
        assert_eq!(
            updated,
            r#"<OscController><Other message="a > b"><Input/></Other><Input Enabled="1"/></OscController>"#
        );
    }

    #[test]
    fn manual_steps_explain_each_platform() {
        let linux = manual_setup_steps_for("linux", 8080, 7000);
        assert!(linux.contains("no Linux build"), "{linux}");
        assert!(linux.contains("Another computer"), "{linux}");
        let windows = manual_setup_steps_for("windows", 8081, 7001);
        assert!(windows.contains("port 8081"), "{windows}");
        assert!(windows.contains("incoming port 7001"), "{windows}");
        if !AUTOMATED_SETUP {
            assert!(launch_hidden(Path::new(ARENA_APP), 8080).is_err());
            assert!(quit_arena().is_err());
            assert!(!arena_running());
        }
    }

    #[test]
    fn recognizes_only_arena_executables() {
        assert!(is_arena_process(" Arena "));
        assert!(is_arena_process(
            "/Applications/Resolume Arena/Arena.app/Contents/MacOS/Arena"
        ));
        assert!(!is_arena_process(
            "/Applications/Resolume Arena/Arena.app/Contents/MacOS/Helper"
        ));
        assert!(!is_arena_process("/bin/zsh -c open -a Arena"));
        assert!(!is_arena_process("ArenaMonitor"));
    }

    struct TestDir(PathBuf);

    impl TestDir {
        fn new() -> Self {
            static NEXT_DIR: AtomicU64 = AtomicU64::new(0);
            loop {
                let number = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
                let dir = std::env::temp_dir().join(format!(
                    "canticle-arena-test-{}-{number}",
                    std::process::id()
                ));
                match fs::create_dir(&dir) {
                    Ok(()) => return Self(dir),
                    Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                    Err(error) => panic!("create test directory: {error}"),
                }
            }
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}
