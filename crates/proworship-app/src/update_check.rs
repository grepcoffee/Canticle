//! Quiet check against GitHub Releases for a newer ProWorship build.
//!
//! A newer release shows a banner with Download and Remind me later. Remind me later
//! hides that banner for about three days (remembered across launches) without hiding
//! the status in About or Settings.

use std::sync::mpsc;
use std::time::Duration;

const RELEASES_URL: &str =
    "https://api.github.com/repos/grepcoffee/ProWorship/releases?per_page=15";
const USER_AGENT: &str = concat!("ProWorship/", env!("CARGO_PKG_VERSION"));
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
struct SnoozeFile {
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
            proworship_store::load_with_backup::<SnoozeFile>(&config_dir.join(SNOOZE_FILE));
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
        let Ok(bytes) = serde_json::to_vec_pretty(&file) else {
            return;
        };
        if let Err(error) = proworship_store::save_with_backup(&dir.join(SNOOZE_FILE), &bytes) {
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
            _ => "https://github.com/grepcoffee/ProWorship/releases".into(),
        };
        let _ = std::process::Command::new("open").arg(url).spawn();
    }
}

fn check_now() -> UpdateStatus {
    let output = std::process::Command::new("curl")
        .args([
            "-fsSL",
            "--max-time",
            "12",
            "-H",
            &format!("User-Agent: {USER_AGENT}"),
            "-H",
            "Accept: application/vnd.github+json",
            RELEASES_URL,
        ])
        .output();
    let output = match output {
        Ok(output) if output.status.success() => output,
        Ok(output) => {
            let err = String::from_utf8_lossy(&output.stderr);
            return UpdateStatus::Failed(if err.trim().is_empty() {
                "Could not reach GitHub Releases.".into()
            } else {
                format!("Could not reach GitHub Releases ({})", err.trim())
            });
        }
        Err(error) => return UpdateStatus::Failed(format!("Could not run curl: {error}")),
    };
    let releases: Vec<serde_json::Value> = match serde_json::from_slice(&output.stdout) {
        Ok(v) => v,
        Err(error) => {
            return UpdateStatus::Failed(format!("GitHub Releases response was not JSON: {error}"))
        }
    };
    let Some(release) = releases
        .iter()
        .find(|r| r.get("draft").and_then(|d| d.as_bool()) != Some(true))
    else {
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
        .unwrap_or("https://github.com/grepcoffee/ProWorship/releases")
        .to_owned();
    let current = env!("CARGO_PKG_VERSION");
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
            "proworship-update-snooze-{}-{}",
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
}
