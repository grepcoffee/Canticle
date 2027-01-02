# iPad Control Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A `/control` page on the remote server that runs a service from an iPad.

**Architecture:** A new server module holds the plan snapshot and a request/reply queue, following `planner.rs`. The app builds the snapshot and applies commands on the egui thread. The page is one embedded HTML file that polls.

**Tech Stack:** Rust, axum 0.8, tokio channels, egui app, plain HTML/CSS/JS (no libraries).

**Spec:** `docs/superpowers/specs/2027-01-02-ipad-control-design.md`

## Global Constraints

- No new dependencies. Plain HTTP on the local network. PIN header is `x-proworship-pin`.
- The phone remote `/`, `/planner` and `/draw` keep their behaviour.
- CI: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo test --workspace --locked` (Linux and Windows run tests too).
- Never run the app in tests or by hand without `--sample` or a temporary `--config-dir`.
- All plan and lyric strings are put in the page with `textContent`, never `innerHTML`.

## Review Focus

- A song changed on the computer after the iPad drew it: the tap is refused (Task 2).
- The same song twice in a plan: each row presents and is marked live separately (Task 2).
- A plan row with no stored entry id (imported plans): still listed and tappable (Task 2).
- iPad wakes from sleep: buttons stay disabled until a fresh state arrives (Task 3).
- The computer is browsing a different plan from the live one: a tap presents in the live plan (Task 2).

---

### Task 1: Server protocol

**Files:** Create `crates/canticle-remote-server/src/control.rs`; modify `src/lib.rs` (`pub mod control`, `Hub` fields, `router`).

**Interfaces (Produces):**
```rust
pub struct ControlSlide { pub position: usize, pub section: Option<String>, pub color: String /* #rrggbb */, pub text: String, pub fingerprint: String }
pub struct ControlItem  { pub entry_id: String, pub title: String, pub kind: String /* song|header|unavailable */, pub slides: Vec<ControlSlide> }
pub struct ControlLive  { pub entry_id: String, pub position: usize }
pub struct ControlState { pub plan_id: Option<String>, pub plan_name: Option<String>, pub items: Vec<ControlItem>, pub live: Option<ControlLive> }
#[serde(tag = "op", rename_all = "snake_case")]
pub enum ControlCommand { GoLive { plan_id: String, entry_id: String, position: usize, fingerprint: String }, Clear }
pub enum ControlReply { Ok, Stale, Denied(String) }
pub struct ControlRequest { pub command: ControlCommand, pub reply: oneshot::Sender<ControlReply> }
pub fn queued_control() -> (mpsc::Sender<ControlRequest>, mpsc::Receiver<ControlRequest>) // capacity 8
pub fn fingerprint(section: Option<&str>, text: &str) -> String  // stable within a run
impl Hub { pub fn push_control_state(&self, s: ControlState); pub fn attach_control_queue(&self, tx); pub fn control_watched(&self) -> bool /* state fetched in last 10 s */ }
```
All structs derive `Debug, Clone, PartialEq, Serialize, Deserialize` (state also `Default`).

**Routes:** public `GET /control` (page; placeholder until Task 3). Protected: `GET /control/state?since=<rev>` → 204 if unchanged, else `{"revision":u64,"state":ControlState}`; `POST /control/command` → 200 Ok, 409 Stale, 403 Denied, 503 no queue, 504 timeout (use the planner's `APPLY_TIMEOUT`). The revision rises only when `push_control_state` receives a different state. Access: `Access::Pin`, or a session with `can_control()` and `item_scope().is_none()`; otherwise 403.

- [ ] Write failing tests in `control.rs` (follow the router test setup in `planner.rs`):
  `state_needs_pin` (401); `view_and_scoped_sessions_are_refused` (403); `control_session_and_pin_get_state` (200); `unchanged_state_is_204`; `revision_rises_only_on_change`; `command_returns_409_on_stale` and `200_on_ok` (answer the queue from a spawned task); `command_without_queue_is_503`.
- [ ] Run `cargo test -p canticle-remote-server control` — expect failure.
- [ ] Implement; rerun — expect pass.
- [ ] Commit: `Remote: iPad control protocol`.

### Task 2: App side

**Files:** Create `crates/canticle-app/src/control.rs`; modify `src/main.rs` (module, receiver field beside `planner_edit_rx`, attach in `start_remote_server`, drop in `stop_remote_server`, poll and sync next to `poll_planner_edits`).

**Interfaces:**
- Consumes: Task 1; `present_plan_slide(entry, show_index, position)`, `plan_entry_show`, `clear_everything`, `slide_group_label`, `category_color`, `slide_preview_text` (use the full slide text if this one truncates), `LayoutCursor::for_layout`.
- Produces: `CanticleApp::control_state_for_current(&mut self) -> ControlState`, `apply_control_command(&mut self, ControlCommand) -> ControlReply`, `poll_control_commands(&mut self) -> bool`, `sync_control_state(&mut self)`.

**Decisions:**
- Plan is `plan_live_entry`'s plan, else `selected_plan`.
- `entry_id` is `plan_entry_id()`, else `row-{index}`. Hidden rows are left out.
- `GoLive`: resolve the entry and position from current data, compare fingerprint (`Stale` if anything is missing or differs), set `selected_plan` and `selected_plan_entry`, then `present_plan_slide`. Reply `Denied("Finish the edit on the computer first.")` if the editor would block it.
- Blocked when `restore_running()` or `!allow_output(OutputPath::PhoneRemote)`: drain with `Denied`.
- Sync only while `hub.control_watched()`, at most every 500 ms. Cache loaded shows by file modified time so unchanged songs are not re-read. Push straight after applying a command.

- [ ] Write failing tests (reuse `app_with_plan` from `planner.rs`, make it `pub(super)`): `snapshot_lists_entries_and_slides`; `go_live_presents_and_marks_live`; `edited_slide_is_stale_and_output_unchanged`; `same_song_twice_marks_only_tapped_row`; `row_without_id_is_tappable`; `other_plan_selected_still_presents_live_plan`; `clear_removes_live_marker`; `practice_denies`.
- [ ] Run `cargo test -p canticle-app control::` — expect failure.
- [ ] Implement; rerun — expect pass.
- [ ] Commit: `App: drive the plan from the iPad control page`.

### Task 3: The page

**Files:** Create `crates/canticle-remote-server/src/control.html` (`include_str!`); modify `control.rs`.

**Decisions:**
- PIN gate and `localStorage` key: the same as the phone remote at `/`; session links handled the same way.
- Landscape: plan list left (280px), card grid right. Portrait under 700px: list becomes a top strip. Bottom bar: Previous, Next, Clear (Previous/Next use `POST /action`). Targets at least 44px. Colours from the phone remote's CSS variables.
- Poll `/control/state` every 1 s and immediately after a command. On `visibilitychange`, a failed poll or a 401: disable all buttons until a good reply. Never retry a command.
- Selected item follows the live item until the user picks another; a "Back to live" button returns.
- 409 shows "That slide changed. Refreshed." 403 shows the server's text. No plan: "Open a plan on the computer."
- Include `apple-mobile-web-app-capable` and title meta tags.

- [ ] Write failing test `page_is_public_and_self_contained`: contains `pin-gate`, `apple-mobile-web-app-capable`, `/control/state`, `visibilitychange`; contains neither `innerHTML` nor `http://`.
- [ ] Run, fail, build the page, run, pass.
- [ ] Check in a browser at 1180×820 and 820×1180 against `--sample` with a temporary `--config-dir`.
- [ ] Commit: `Remote: iPad control page`.

### Task 4: Telling people it exists

**Files:** `crates/canticle-app/src/settings_window.rs` (Remote Control page: show the `/control` address, say it can drive any slide and read the plan's lyrics); `docs/guide/live.html` (section "Run the service from an iPad": address, PIN, Add to Home Screen, what it cannot do). Do not change guide navigation.

- [ ] Add the text, keeping the existing search test green.
- [ ] Run all three CI commands — expect success.
- [ ] Commit: `Docs: iPad control`.
