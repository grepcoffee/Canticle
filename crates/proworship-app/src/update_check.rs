//! Quiet check against GitHub Releases for a newer ProWorship build.

use std::sync::mpsc;

const RELEASES_URL: &str = "https://api.github.com/repos/grepcoffee/ProWorship/releases?per_page=15";
const USER_AGENT: &str = concat!("ProWorship/", env!("CARGO_PKG_VERSION"));

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum UpdateStatus {
    Checking,
    UpToDate,
    Available { version: String, url: String },
    Failed(String),
}

#[derive(Default)]
pub(super) struct UpdateCheck {
    pub status: Option<UpdateStatus>,
    rx: Option<mpsc::Receiver<UpdateStatus>>,
    launched: bool,
}

impl UpdateCheck {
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
        let _ = std::thread::Builder::new().name("update-check".into()).spawn(move || {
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
        Err(error) => return UpdateStatus::Failed(format!("GitHub Releases response was not JSON: {error}")),
    };
    let Some(release) = releases.iter().find(|r| r.get("draft").and_then(|d| d.as_bool()) != Some(true)) else {
        return UpdateStatus::UpToDate;
    };
    let tag = release.get("tag_name").and_then(|t| t.as_str()).unwrap_or("").trim_start_matches('v');
    let url = release
        .get("html_url")
        .and_then(|u| u.as_str())
        .unwrap_or("https://github.com/grepcoffee/ProWorship/releases")
        .to_owned();
    let current = env!("CARGO_PKG_VERSION");
    if version_is_newer(tag, current) {
        UpdateStatus::Available { version: tag.to_owned(), url }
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
}
