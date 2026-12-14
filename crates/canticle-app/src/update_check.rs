//! Quiet check against GitHub Releases for a newer Canticle build.
//!
//! A newer release shows a banner with Download and Remind me later. Remind me later
//! hides that banner for about three days (remembered across launches) without hiding
//! the status in About or Settings.

use std::sync::mpsc;
use std::time::Duration;

const RELEASES_URL: &str = "https://api.github.com/repos/grepcoffee/Canticle/releases?per_page=15";
const USER_AGENT: &str = concat!("Canticle/", env!("CARGO_PKG_VERSION"));
const SNOOZE_FILE: &str = "proworship-update.json";
/// How long Remind me later hides the update banner.
const SNOOZE: Duration = Duration::from_secs(3 * 24 * 60 * 60);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum UpdateStatus {
    Checking,
    UpToDate,
    Available { version: String, url: String },
    Failed(String),
}

#[derive(serde::Serialize, serde::Deserialize)]
pub(super) struct SnoozeFile {
    version: String,
    until: i64,
}

#[derive(Default)]
pub(super) struct UpdateCheck {
    pub status: Option<UpdateStatus>,
    rx: Option<mpsc::Receiver<UpdateStatus>>,
    launched: bool,
    config_dir: Option<std::path::PathBuf>,
    snooze_loaded: bool,
    snooze_version: String,
    /// Unix seconds. The banner stays hidden while `now < snooze_until` for `snooze_version`.
    snooze_until: i64,
}

impl UpdateCheck {
    /// Read a saved Remind me later, once. Later clicks update the same file.
    pub fn load_snooze(&mut self, config_dir: &std::path::Path) {
        if self.snooze_loaded {
            return;
        }
        self.snooze_loaded = true;
        self.config_dir = Some(config_dir.to_path_buf());
        let (file, warning) =
            canticle_store::load_with_backup::<SnoozeFile>(&config_dir.join(SNOOZE_FILE));
        if let Some(warning) = warning {
            eprintln!("{warning}");
        }
        if let Some(file) = file {
            self.snooze_version = file.version;
            self.snooze_until = file.until;
        }
    }

    /// Version to show on the launch banner, if a newer build is waiting and the user
    /// has not asked to be reminded later.
    pub fn banner_version(&self) -> Option<&str> {
        match &self.status {
            Some(UpdateStatus::Available { version, .. }) if !self.snoozed_for(version) => {
                Some(version.as_str())
            }
            _ => None,
        }
    }

    /// About and Settings keep showing an available update while the banner is hidden.
    pub fn reminder_hidden(&self) -> bool {
        match &self.status {
            Some(UpdateStatus::Available { version, .. }) => self.snoozed_for(version),
            _ => false,
        }
    }

    /// Hide the banner for this version for about three days.
    pub fn remind_later(&mut self) {
        let Some(UpdateStatus::Available { version, .. }) = &self.status else {
            return;
        };
        let version = version.clone();
        self.snooze_version = version;
        self.snooze_until =
            unix_now().saturating_add(i64::try_from(SNOOZE.as_secs()).unwrap_or(i64::MAX));
        self.persist_snooze();
    }

    fn snoozed_for(&self, version: &str) -> bool {
        self.snooze_version == version && unix_now() < self.snooze_until
    }

    fn persist_snooze(&self) {
        let Some(dir) = &self.config_dir else { return };
        let file = SnoozeFile {
            version: self.snooze_version.clone(),
            until: self.snooze_until,
        };
        if let Err(error) = canticle_store::save_prefs(&dir.join(SNOOZE_FILE), &file) {
            eprintln!("could not save the update reminder: {error}");
        }
    }

    /// Start a background check once at launch (skipped in UI capture runs).
    pub fn start_at_launch(&mut self, ctx: &egui::Context, skip: bool) {
        if self.launched || skip {
            return;
        }
        self.launched = true;
        self.start(ctx);
    }

    pub fn start(&mut self, ctx: &egui::Context) {
        if self.rx.is_some() || matches!(self.status, Some(UpdateStatus::Checking)) {
            return;
        }
        self.status = Some(UpdateStatus::Checking);
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        let ctx = ctx.clone();
        let _ = std::thread::Builder::new()
            .name("update-check".into())
            .spawn(move || {
                let _ = tx.send(check_now());
                ctx.request_repaint();
            });
    }

    pub fn tick(&mut self) {
        let Some(rx) = &self.rx else { return };
        if let Ok(status) = rx.try_recv() {
            self.status = Some(status);
            self.rx = None;
        }
    }

    pub fn open_download_page(&self) {
        let url = match &self.status {
            Some(UpdateStatus::Available { url, .. }) => url.clone(),
            _ => "https://github.com/grepcoffee/Canticle/releases".into(),
        };
        let _ = super::open_command().arg(url).spawn();
    }
}

fn check_now() -> UpdateStatus {
    match fetch_releases() {
        Ok(body) => status_from_releases(&body, env!("CARGO_PKG_VERSION"), platform_asset_suffix()),
        Err(message) => UpdateStatus::Failed(message),
    }
}

/// Fetch the release list with reqwest (rustls), so the check works on Linux desktops and
/// Windows machines that have no `curl` command. Runs on the `update-check` thread.
fn fetch_releases() -> Result<Vec<u8>, String> {
    let client = reqwest::blocking::Client::builder()
        .user_agent(USER_AGENT)
        .timeout(Duration::from_secs(12))
        .build()
        .map_err(|error| format!("Could not start the update check: {error}"))?;
    let response = client
        .get(RELEASES_URL)
        .header("Accept", "application/vnd.github+json")
        .send()
        .map_err(|error| format!("Could not reach GitHub Releases ({error})"))?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("Could not reach GitHub Releases (HTTP {status})"));
    }
    response
        .bytes()
        .map(|bytes| bytes.to_vec())
        .map_err(|error| format!("Could not read GitHub Releases ({error})"))
}

/// The release file name part for the build that is running, as the release workflow
/// names it (`Canticle-<version>-macos-arm64.dmg`, `...-linux-x86_64.AppImage`,
/// `...-windows-x86_64.zip`). `None` on a platform no release is built for.
fn platform_asset_suffix() -> Option<&'static str> {
    if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        Some("macos-arm64")
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some("linux-x86_64")
    } else if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        Some("windows-x86_64")
    } else {
        None
    }
}

fn has_asset_for(release: &serde_json::Value, suffix: &str) -> bool {
    let marker = format!("-{suffix}.");
    release
        .get("assets")
        .and_then(|a| a.as_array())
        .is_some_and(|assets| {
            assets.iter().any(|asset| {
                asset
                    .get("name")
                    .and_then(|n| n.as_str())
                    .is_some_and(|name| name.contains(&marker))
            })
        })
}

/// Pick the newest published release that ships a download for this OS and architecture,
/// and offer it only if it is newer than `current`. A release with no file for this
/// platform (or a platform with no builds at all) never shows an update.
fn status_from_releases(body: &[u8], current: &str, platform: Option<&str>) -> UpdateStatus {
    let releases: Vec<serde_json::Value> = match serde_json::from_slice(body) {
        Ok(v) => v,
        Err(error) => {
            return UpdateStatus::Failed(format!("GitHub Releases response was not JSON: {error}"))
        }
    };
    let Some(platform) = platform else {
        return UpdateStatus::UpToDate;
    };
    let Some(release) = releases.iter().find(|r| {
        r.get("draft").and_then(|d| d.as_bool()) != Some(true) && has_asset_for(r, platform)
    }) else {
        return UpdateStatus::UpToDate;
    };
    let tag = release
        .get("tag_name")
        .and_then(|t| t.as_str())
        .unwrap_or("")
        .trim_start_matches('v');
    let url = release
        .get("html_url")
        .and_then(|u| u.as_str())
        .unwrap_or("https://github.com/grepcoffee/Canticle/releases")
        .to_owned();
    if version_is_newer(tag, current) {
        UpdateStatus::Available {
            version: tag.to_owned(),
            url,
        }
    } else {
        UpdateStatus::UpToDate
    }
}

/// Compare FreeShow-style / Cargo versions: `0.1.0-alpha.7` and plain `0.1.0`.
fn version_is_newer(remote: &str, local: &str) -> bool {
    match (version_tuple(remote), version_tuple(local)) {
        (Some(r), Some(l)) => r > l,
        _ => remote != local && !remote.is_empty(),
    }
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

fn version_tuple(version: &str) -> Option<(u32, u32, u32, u32, u32)> {
    let version = version.trim().trim_start_matches('v');
    let (core, pre) = match version.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (version, None),
    };
    let mut parts = core.split('.');
    let major: u32 = parts.next()?.parse().ok()?;
    let minor: u32 = parts.next()?.parse().ok()?;
    let patch: u32 = parts.next()?.parse().ok()?;
    // Final releases sort above any pre-release of the same core version.
    let (channel, pre_num) = match pre {
        None => (2u32, 0u32),
        Some(pre) => {
            if let Some(n) = pre.strip_prefix("alpha.") {
                (0, n.parse().unwrap_or(0))
            } else if let Some(n) = pre.strip_prefix("beta.") {
                (1, n.parse().unwrap_or(0))
            } else {
                (0, 0)
            }
        }
    };
    Some((major, minor, patch, channel, pre_num))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alpha_seven_is_newer_than_alpha_six() {
        assert!(version_is_newer("0.1.0-alpha.7", "0.1.0-alpha.6"));
        assert!(!version_is_newer("0.1.0-alpha.6", "0.1.0-alpha.7"));
        assert!(!version_is_newer("0.1.0-alpha.6", "0.1.0-alpha.6"));
        assert!(version_is_newer("0.1.0", "0.1.0-alpha.9"));
        assert!(!version_is_newer("0.1.0-alpha.9", "0.1.0"));
    }

    fn available(version: &str) -> UpdateStatus {
        UpdateStatus::Available {
            version: version.into(),
            url: format!("https://example.test/{version}"),
        }
    }

    #[test]
    fn remind_later_hides_that_version_for_about_three_days_and_persists() {
        let dir = std::env::temp_dir().join(format!(
            "canticle-update-snooze-{}-{}",
            std::process::id(),
            unix_now()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let mut check = UpdateCheck::default();
        check.load_snooze(&dir);
        check.status = Some(available("1.2.0"));
        assert_eq!(check.banner_version(), Some("1.2.0"));
        assert!(!check.reminder_hidden());
        let before = unix_now();
        check.remind_later();
        let after = unix_now();
        assert!(check.banner_version().is_none());
        assert!(check.reminder_hidden());
        let snooze_secs = i64::try_from(SNOOZE.as_secs()).unwrap();
        assert!(check.snooze_until >= before + snooze_secs);
        assert!(check.snooze_until <= after + snooze_secs);

        let mut again = UpdateCheck::default();
        again.load_snooze(&dir);
        again.status = Some(available("1.2.0"));
        assert!(
            again.banner_version().is_none(),
            "the reminder survives a restart"
        );
        assert!(again.reminder_hidden());
        again.status = Some(available("1.3.0"));
        assert_eq!(
            again.banner_version(),
            Some("1.3.0"),
            "a newer release is not covered by the old reminder"
        );
        assert!(!again.reminder_hidden());

        let stale = SnoozeFile {
            version: "1.3.0".into(),
            until: unix_now() - 5,
        };
        std::fs::write(dir.join(SNOOZE_FILE), serde_json::to_vec(&stale).unwrap()).unwrap();
        let mut expired = UpdateCheck::default();
        expired.load_snooze(&dir);
        expired.status = Some(available("1.3.0"));
        assert_eq!(
            expired.banner_version(),
            Some("1.3.0"),
            "an elapsed reminder shows the banner again"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn release(tag: &str, draft: bool, assets: &[&str]) -> serde_json::Value {
        serde_json::json!({
            "tag_name": tag,
            "draft": draft,
            "html_url": format!("https://example.test/releases/{tag}"),
            "assets": assets.iter().map(|n| serde_json::json!({ "name": n })).collect::<Vec<_>>(),
        })
    }

    fn body(releases: &[serde_json::Value]) -> Vec<u8> {
        serde_json::to_vec(releases).unwrap()
    }

    #[test]
    fn offers_a_newer_release_only_when_it_ships_this_platform() {
        let releases = body(&[
            release("v0.3.0", false, &["Canticle-0.3.0-macos-arm64.dmg"]),
            release(
                "v0.2.0",
                false,
                &[
                    "Canticle-0.2.0-macos-arm64.dmg",
                    "Canticle-0.2.0-linux-x86_64.AppImage",
                    "Canticle-0.2.0-windows-x86_64.zip",
                    "SHA256SUMS.txt",
                ],
            ),
        ]);
        assert_eq!(
            status_from_releases(&releases, "0.1.0", Some("macos-arm64")),
            UpdateStatus::Available {
                version: "0.3.0".into(),
                url: "https://example.test/releases/v0.3.0".into(),
            }
        );
        // The Mac-only 0.3.0 is skipped; Linux and Windows are offered 0.2.0.
        for platform in ["linux-x86_64", "windows-x86_64"] {
            assert_eq!(
                status_from_releases(&releases, "0.1.0", Some(platform)),
                UpdateStatus::Available {
                    version: "0.2.0".into(),
                    url: "https://example.test/releases/v0.2.0".into(),
                },
                "{platform}"
            );
            assert_eq!(
                status_from_releases(&releases, "0.2.0", Some(platform)),
                UpdateStatus::UpToDate,
                "{platform}"
            );
        }
    }

    #[test]
    fn drafts_unknown_platforms_and_checksum_files_never_offer_an_update() {
        let releases = body(&[
            release("v9.0.0", true, &["Canticle-9.0.0-linux-x86_64.tar.gz"]),
            release("v8.0.0", false, &["SHA256SUMS.txt"]),
            release("v0.1.0", false, &["Canticle-0.1.0-linux-x86_64.tar.gz"]),
        ]);
        assert_eq!(
            status_from_releases(&releases, "0.1.0", Some("linux-x86_64")),
            UpdateStatus::UpToDate
        );
        assert_eq!(
            status_from_releases(&releases, "0.0.1", None),
            UpdateStatus::UpToDate,
            "no build for this OS/arch means no update banner"
        );
        // "linux-x86_64" must not match an "linux-x86_64_v2" or similar name by accident.
        let lookalike = body(&[release(
            "v2.0.0",
            false,
            &["Canticle-2.0.0-linux-x86_64v2.zip"],
        )]);
        assert_eq!(
            status_from_releases(&lookalike, "0.1.0", Some("linux-x86_64")),
            UpdateStatus::UpToDate
        );
    }

    #[test]
    fn a_bad_response_is_reported_not_offered() {
        assert!(matches!(
            status_from_releases(b"<html>rate limited</html>", "0.1.0", Some("linux-x86_64")),
            UpdateStatus::Failed(_)
        ));
    }

    #[test]
    fn this_build_has_a_platform_name_on_release_targets() {
        if cfg!(any(
            all(target_os = "macos", target_arch = "aarch64"),
            all(target_os = "linux", target_arch = "x86_64"),
            all(target_os = "windows", target_arch = "x86_64")
        )) {
            assert!(platform_asset_suffix().is_some());
        }
    }
}
