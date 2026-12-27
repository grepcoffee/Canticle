//! Settings › Remote Control: issue, list and revoke phone sessions.
//!
//! Session tokens stay in the remote hub's memory. They are never written to
//! `proworship-remote.json` or any other file. The operator sees a link once, then
//! only the session name, role, scope and time left.

use super::settings_window::{footnote, group, heading};
use super::{theme, CanticleApp};
use canticle_remote_server::sessions::{
    IssueError, NewSession, SessionInfo, SessionRole, SessionScope, MAX_TTL, MIN_TTL,
};
use eframe::egui;
use std::time::Duration;

#[derive(Clone)]
struct SessionDraft {
    label: String,
    view_only: bool,
    hours: u64,
    this_item: bool,
    issued_link: Option<String>,
    error: Option<String>,
}

impl Default for SessionDraft {
    fn default() -> Self {
        Self {
            label: String::new(),
            view_only: false,
            hours: 4,
            this_item: false,
            issued_link: None,
            error: None,
        }
    }
}

impl CanticleApp {
    /// Live item a speaker session can be limited to: the presented plan entry, or
    /// the open show when no plan item is live.
    pub(super) fn remote_item_id(&self) -> Option<String> {
        if let Some((plan, entry)) = &self.plan_live_entry {
            return Some(format!("{plan}:{entry}"));
        }
        let listing = self.listings.get(self.selected?)?;
        Some(format!("show:{}", listing.name))
    }

    pub(super) fn remote_item_title(&self) -> Option<String> {
        let (now, _, _) = self.plan_stage_text();
        if now.is_some() {
            return now;
        }
        self.listings
            .get(self.selected?)
            .map(|listing| listing.name.clone())
    }

    /// Whether Previous/Next would leave the live item (or the open show).
    pub(super) fn remote_item_edges(&self) -> (bool, bool) {
        let Some(cursor) = &self.current_cursor else {
            return (true, true);
        };
        let Some(show) = self.load_selected_show() else {
            return (true, true);
        };
        if let Some((plan_id, entry)) = &self.plan_live_entry {
            if self.plan_entry_show(plan_id, *entry) == self.selected {
                let layout = self
                    .plan_entry(plan_id, *entry)
                    .and_then(|e| e.layout_in(&show).map(str::to_string));
                let positions = super::plan_view::slide_positions(&show, layout.as_deref());
                let at_start = positions.first().is_none_or(|&p| cursor.index <= p);
                let at_end = positions.last().is_none_or(|&p| cursor.index >= p);
                return (at_start, at_end);
            }
        }
        let last = cursor.len(&show).saturating_sub(1);
        (cursor.index == 0, cursor.index >= last)
    }

    /// Applies one phone command. A speaker-scoped command is dropped when it would
    /// leave the item, even if the live slide changed after the server checked.
    pub(super) fn apply_remote_command(&mut self, command: canticle_remote_server::RemoteCommand) {
        if let Some(scope) = command.item_scope.as_deref() {
            if self.remote_item_id().as_deref() != Some(scope) {
                return;
            }
            let (at_start, at_end) = self.remote_item_edges();
            match command.action {
                canticle_remote_server::RemoteAction::Next if at_end => return,
                canticle_remote_server::RemoteAction::Previous if at_start => return,
                _ => {}
            }
        }
        match command.action {
            canticle_remote_server::RemoteAction::Next => {
                self.apply_live_command(super::live_commands::LiveCommand::Next)
            }
            canticle_remote_server::RemoteAction::Previous => {
                self.apply_live_command(super::live_commands::LiveCommand::Previous)
            }
        }
    }

    pub(super) fn remote_sessions_settings(&mut self, ui: &mut egui::Ui) {
        heading(ui, "Sessions");
        footnote(
            ui,
            "Give a phone a view or control link that expires, without sharing the PIN. Links work only while Remote Control is on. This is still plain HTTP on the staff network: anyone who can read the Wi-Fi can read a session link, the same as the PIN.",
        );

        let draft_id = egui::Id::unique("remote-session-draft");
        let mut draft = ui
            .ctx()
            .data(|d| d.get_temp::<SessionDraft>(draft_id))
            .unwrap_or_default();

        let live_item = self.remote_item_id();
        let live_title = self.remote_item_title();
        let mut create = false;
        group(ui, |f| {
            f.row("Name", |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut draft.label)
                        .desired_width(180.0)
                        .hint_text("Speaker"),
                );
            });
            f.row("Role", |ui| {
                ui.selectable_value(&mut draft.view_only, true, "View");
                ui.selectable_value(&mut draft.view_only, false, "Control");
            });
            f.row("Expires", |ui| {
                ui.selectable_value(&mut draft.hours, 1, "1 hour");
                ui.selectable_value(&mut draft.hours, 4, "4 hours");
                ui.selectable_value(&mut draft.hours, 12, "12 hours");
            });
            f.row("Limit", |ui| {
                ui.add_enabled_ui(live_item.is_some(), |ui| {
                    ui.selectable_value(&mut draft.this_item, true, "This item");
                });
                ui.selectable_value(&mut draft.this_item, false, "Whole service");
            });
            f.row("", |ui| {
                create = ui.button("Create session").clicked();
            });
        });
        if draft.this_item {
            if let Some(title) = &live_title {
                footnote(
                    ui,
                    &format!("This item is {title}. Next and Previous stay inside it."),
                );
            } else {
                footnote(
                    ui,
                    "Present the speaker's item first, then limit the session to it.",
                );
            }
        }

        if create {
            draft.error = None;
            draft.issued_link = None;
            match self.issue_remote_session(&draft) {
                Ok(link) => {
                    draft.issued_link = Some(link);
                    draft.label.clear();
                }
                Err(error) => draft.error = Some(error),
            }
        }

        if let Some(link) = &draft.issued_link {
            heading(ui, "New session link");
            group(ui, |f| {
                f.row("Open on the phone", |ui| {
                    if ui.button("Copy").clicked() {
                        ui.ctx().copy_text(link.clone());
                    }
                    ui.label(
                        egui::RichText::new(link)
                            .monospace()
                            .color(theme::TEXT_PRIMARY),
                    );
                });
            });
            footnote(
                ui,
                "Copy this link now. Canticle never saves session secrets to a file.",
            );
        }
        if let Some(error) = &draft.error {
            ui.colored_label(theme::SYS_RED, error);
        }

        let sessions = self
            .remote_server
            .as_ref()
            .map(|server| server.hub.list_sessions())
            .unwrap_or_default();
        if sessions.is_empty() {
            footnote(ui, "No sessions are open.");
        } else {
            heading(ui, "Open sessions");
            let mut revoke = None;
            group(ui, |f| {
                for session in &sessions {
                    f.custom(|ui| {
                        ui.label(
                            egui::RichText::new(session_row(session)).color(theme::TEXT_PRIMARY),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("Revoke").clicked() {
                                revoke = Some(session.id.clone());
                            }
                        });
                    });
                }
            });
            if let Some(id) = revoke {
                if let Some(server) = &self.remote_server {
                    server.hub.revoke_session(&id);
                }
            }
            footnote(
                ui,
                "Revoke ends that phone at once, including a page that is already open.",
            );
        }

        ui.ctx().data_mut(|d| d.insert_temp(draft_id, draft));
    }

    fn issue_remote_session(&self, draft: &SessionDraft) -> Result<String, String> {
        let Some(server) = &self.remote_server else {
            return Err("Turn Remote Control on first.".into());
        };
        let ttl = Duration::from_secs(draft.hours.saturating_mul(60 * 60));
        let ttl = ttl.clamp(MIN_TTL, MAX_TTL);
        let scope = if draft.this_item {
            let Some(id) = self.remote_item_id() else {
                return Err(IssueError::NeedItem.to_string());
            };
            let title = self
                .remote_item_title()
                .unwrap_or_else(|| "This item".into());
            SessionScope::Item { id, title }
        } else {
            SessionScope::Service
        };
        let issued = server
            .hub
            .create_session(NewSession {
                label: draft.label.clone(),
                role: if draft.view_only {
                    SessionRole::View
                } else {
                    SessionRole::Control
                },
                ttl,
                scope,
            })
            .map_err(|e| e.to_string())?;
        let base = super::remote_urls()
            .into_iter()
            .next()
            .unwrap_or_else(|| "http://127.0.0.1:5510".into());
        let base = base.split_whitespace().next().unwrap_or(&base);
        Ok(format!("{base}/?session={}", issued.token))
    }
}

fn session_row(session: &SessionInfo) -> String {
    let role = match session.role {
        SessionRole::View => "View",
        SessionRole::Control => "Control",
    };
    let scope = match &session.scope {
        SessionScope::Service => "whole service".to_string(),
        SessionScope::Item { title, .. } => title.clone(),
    };
    let mins = session.expires_in_secs.div_ceil(60);
    format!("{} · {role} · {scope} · {mins} min left", session.label)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CanticleApp;

    #[test]
    fn session_tokens_are_not_written_to_remote_settings() {
        let dir =
            std::env::temp_dir().join(format!("canticle-remote-session-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(canticle_store::REMOTE_CONTROL_FILE),
            r#"{"enabled":true,"pin":"123456"}"#,
        )
        .unwrap();
        let mut app = CanticleApp::with_config(Some(&dir), true);
        app.set_remote_enabled(true);
        let server = app.remote_server.as_ref().expect("remote on");
        let issued = server
            .hub
            .create_session(NewSession {
                label: "Speaker".into(),
                role: SessionRole::Control,
                ttl: std::time::Duration::from_secs(4 * 60 * 60),
                scope: SessionScope::Service,
            })
            .unwrap();
        let saved = std::fs::read_to_string(dir.join(canticle_store::REMOTE_CONTROL_FILE)).unwrap();
        assert!(
            !saved.contains(&issued.token),
            "session token must not be saved: {saved}"
        );
        assert!(!saved.to_lowercase().contains("session"));
        drop(app);
        std::fs::remove_dir_all(&dir).ok();
    }
}
