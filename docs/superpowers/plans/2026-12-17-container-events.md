# Container Events on the Detail Page Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Show a kubectl-style `Events:` section at the bottom of the container summary page.
It is prefilled from the Docker daemon's event buffer and updated live while the page is open.

**Architecture:**
- **Event model (pure, unit-tested):** turns raw container events into merged kubectl rows and
  text lines, in `ui/views/events.rs`.
- **Docker side:** one bollard events stream per open container page (`since=0`, filtered to the
  container), sending `AppMsg::ContainerEvent`, in `docker/events.rs`.
- **App wiring:** the same lifecycle as logs, with a generation counter and a cancel token in
  the session.

**Tech Stack:** Rust 2024, bollard 0.20.2 (`EventsOptionsBuilder`, `EventMessage`), ratatui, tokio.

**Spec:** `docs/superpowers/specs/2026-12-17-container-events-design.md`

## Global Constraints

- No event storage outside an open container summary page; at most 256 raw events while open.
- `exec_*` actions are never stored or shown.
- Layout: `Events:`, then `  Type  Reason  Age  From  Message`, then a `  ----  ------  ---  ----  -------`
  underline. Repeats show `<age> (x<N> over <age of first>)`. The empty case is `Events: <none>`.
  An error shows `Events: <error: …>`.
- Ages use `crate::ui::views::containers::humanize_age(secs: i64)` and `crate::ui::app::unix_now()`.
- The stream must stop when the last container detail screen leaves the stack, and on a context
  switch.
- Every commit passes `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`
  and `cargo test --workspace`.

## Review Focus

1. **The container is removed while its page is open.** The page already shows "container no
   longer exists". Events already received (`die`, `destroy`) stay shown, and the stream must
   not loop or error. Test in Task 3: `destroy_keeps_events`.
2. **Two detail screens for the same container on the stack** (summary → raw toggle, or
   `Screen::Detail{Container}` over a list). Toggling raw must not restart the stream, and
   popping one of two must keep it. Test in Task 3: `raw_toggle_keeps_stream`.
3. **Opening a different container's page** (for example from a network's container list) must
   cancel the old stream and ignore its late messages. Test in Task 3: `stale_generation_ignored`.
4. **A long session on a crash-looping container** fills the buffer. The oldest events are
   dropped, and the merged counts reflect only the kept 256. Test in Task 1:
   `buffer_caps_at_256_dropping_oldest`.
5. **Unknown actions or signals** (`resize`, `update`, `kill` with signal `HUP` or `30`) show as
   Normal rows with the raw value and never panic. Test in Task 1: `unknown_signal_shown_raw`.

---

## File Structure

- Create `crates/d9s/src/ui/views/events.rs`: `ContainerEvent`, `EventLog`, `EventRow`, `rows()`,
  `event_lines()`. Pure; no I/O.
- Create `crates/d9s/src/docker/events.rs`: `from_message()` and `spawn_container_events()`.
- Modify `crates/d9s/src/ui/views/mod.rs`: `pub mod events;`. `text_lines` appends the events lines
  to a loaded container summary that is not in raw mode.
- Modify `crates/d9s/src/docker/mod.rs`: `pub mod events;`.
- Modify `crates/d9s/src/ui/app.rs`:
  - `EventsState` and the `App.events` field.
  - The `Request::StartEvents` and `Request::StopEvents` variants.
  - The `AppMsg::ContainerEvent` variant.
  - Opening and closing in `push`, `pop` and `goto`.
- Modify `crates/d9s/src/main.rs`: `Session.events_cancel`; handle the two requests like
  `StartLogs`/`StopLogs`.

---

### Task 1: Event model and rendering

**Files:**
- Create: `crates/d9s/src/ui/views/events.rs` (tests in its `#[cfg(test)] mod tests`)
- Modify: `crates/d9s/src/ui/views/mod.rs` (`pub mod events;`)

**Interfaces:**
- Produces:
  ```rust
  #[derive(Debug, Clone, PartialEq)]
  pub struct ContainerEvent { pub time: i64, pub action: String, pub exit_code: Option<i32>,
      pub signal: Option<String>, pub image: Option<String>, pub old_name: Option<String> }
  #[derive(Debug, Default)]
  pub struct EventLog { events: VecDeque<ContainerEvent>, pub error: Option<String> }
  impl EventLog { pub const CAP: usize = 256;
      pub fn push(&mut self, e: ContainerEvent); pub fn events(&self) -> &VecDeque<ContainerEvent>; }
  #[derive(Debug, Clone, PartialEq)]
  pub struct EventRow { pub warning: bool, pub reason: String, pub from: &'static str,
      pub message: String, pub count: usize, pub first: i64, pub last: i64 }
  pub fn rows(events: &VecDeque<ContainerEvent>) -> Vec<EventRow>;
  pub fn event_lines(log: &EventLog, now: i64) -> Vec<Line<'static>>;
  ```

- [ ] **Step 1: Write the failing tests**

  Use a helper `ev(time, action)` with builder-style setters `.exit(n)`, `.signal("15")`, `.image(..)`, `.old(..)`.

  | Test | Input | Expected |
  |---|---|---|
  | `exec_events_are_not_stored` | push `exec_create: true`, `exec_start: true`, `exec_die` | `events().is_empty()` |
  | `buffer_caps_at_256_dropping_oldest` | push 300 `start` events, times 0..300 | `len() == 256`; front `.time == 44` |
  | `graceful_stop_is_normal` | `kill` sig 15, `stop`, `die` 143 | rows `[kill "signal 15 (SIGTERM)" Normal, stop "" Normal, die "exit code 143 (SIGTERM)" Normal]` |
  | `stop_timeout_kill_is_warning` | `kill` 15, `kill` 9, `stop`, `die` 137 | `kill` 9 row has `warning: true`, message `"signal 9 (SIGKILL): still running after SIGTERM"`; `die` row `exit code 137 (SIGKILL)` is Normal |
  | `docker_kill_is_normal` | `kill` 9, `die` 137 | both Normal; kill message `"signal 9 (SIGKILL)"` |
  | `oom_is_warning` | `oom`, `die` 137 | `oom` Warning; `die` Warning (no kill before it) |
  | `nonzero_exit_is_warning_zero_is_normal` | `die` 3, `die` 0 | first Warning `"exit code 3"`, second Normal `"exit code 0"` |
  | `health_status_split` | `health_status: healthy`, `health_status: unhealthy` | reason `health_status`, from `"healthcheck"`, messages `healthy` (Normal) and `unhealthy` (Warning) |
  | `create_and_rename_messages` | `create` image `alpine`, `rename` old `/a` | messages `"image alpine"`, `"from /a"` |
  | `repeats_merge_and_order_by_last` | `start`@10, `die` 1 @20, `start`@30, `die` 1 @40 | 2 rows, `start{count 2, first 10, last 30}` then `die{count 2, first 20, last 40}` |
  | `unknown_signal_shown_raw` | `kill` sig `"HUP"`, then `resize` | `"signal HUP"`, Normal; `resize` row Normal with empty message |
  | `lines_none` | empty log | `["Events: <none>"]` |
  | `lines_error` | log with `error: Some("boom")` | `["Events: <error: boom>"]` |
  | `lines_layout` | `start`@100 and twice `die` 1 at 100 and 160, `now = 220` | line 0 `"Events:"`; line 1 starts `"  Type"` and contains `Reason`, `Age`, `From`, `Message`; line 2 starts `"  ----"`; a row contains `Warning`, `die` and `"1m (x2 over 2m)"` |

- [ ] **Step 2: Run the tests to verify they fail**

  Run: `cargo test -p d9s --bin d9s events::tests`
  Expected: FAIL to compile (module missing).

- [ ] **Step 3: Implement `events.rs`**

  - **Type and message rules:** exactly as in the spec's Design section.
  - **`rows` walks events in order and keeps `last_kill: Option<String>`.**
    - A `kill` sets it.
    - A `die` compares its exit code with `128 + last_kill` (parsed as a number), then clears it.
    - A `kill` 9 is "after SIGTERM" when `last_kill == Some("15")`.
  - **Merge key:** `(warning, reason, from, message)`. Keep the first-seen index for stability,
    then sort by `last`, oldest first.
  - **Signal names:** 1 SIGHUP, 2 SIGINT, 3 SIGQUIT, 6 SIGABRT, 9 SIGKILL, 11 SIGSEGV, 15 SIGTERM;
    anything else is shown raw.
  - **Line layout:**
    - Each column is padded to the widest cell in that column, including the header.
    - Columns are joined with two spaces and indented by two spaces.
    - Warning rows are drawn in `Color::Yellow`.
    - Age is `humanize_age(now - last)`, plus ` (x{count} over {humanize_age(now - first)})`
      when `count > 1`.

- [ ] **Step 4: Run the tests to verify they pass**

  Run: `cargo test -p d9s --bin d9s events::tests`
  Expected: all pass.

- [ ] **Step 5: Commit**

  `git commit -m "feat(events): container event model and kubectl-style rendering"`

### Task 2: Docker event stream

**Files:**
- Create: `crates/d9s/src/docker/events.rs` (unit tests plus one `#[ignore]` engine test)
- Modify: `crates/d9s/src/docker/mod.rs`, `crates/d9s/src/ui/app.rs` (the `AppMsg` variant only)

**Interfaces:**
- Consumes: `ContainerEvent` (Task 1).
- Produces:
  - `AppMsg::ContainerEvent(u64, Result<ContainerEvent, String>)` (generation, event or stream error).
  - `pub fn from_message(m: EventMessage) -> Option<ContainerEvent>`: `None` unless
    `typ == CONTAINER`.
  - `pub fn spawn_container_events(docker: &Docker, id: String, generation: u64, tx: UnboundedSender<AppMsg>, cancel: CancellationToken)`.

- [ ] **Step 1: Write the failing tests**
  - `from_message_maps_fields`: a die `EventMessage` (`typ` CONTAINER, `action` `"die"`,
    `time` 7, attributes `exitCode="137"`, `image="alpine"`) maps to `time 7`, `exit_code Some(137)`,
    `image Some("alpine")`.
  - `from_message_maps_kill_and_rename`: attribute `signal` maps to `signal`, and `oldName` maps to
    `old_name`.
  - `from_message_skips_non_container`: a NETWORK message maps to `None`.
  - `#[ignore] stream_replays_buffer_then_live`, against the real engine:
    - Setup: run `alpine sleep 1000` with label `d9s-evtest=1`, then `docker stop -t 1`.
    - Run `spawn_container_events` with generation 1.
    - Within 5 s, receive a `create` and a `die`.
    - Run `docker start`, then receive a live `start`.
    - Cleanup: `docker rm -f`.

- [ ] **Step 2: Run the tests to verify they fail**

  Run: `cargo test -p d9s --bin d9s docker::events`
  Expected: FAIL to compile.

- [ ] **Step 3: Implement**
  - Options: `EventsOptionsBuilder::new().since("0").filters(&HashMap::from([("type", vec!["container"]), ("container", vec![id.as_str()])]))`.
  - The loop is `select!` on `cancel.cancelled()` and `stream.next()`, as in `docker/logs.rs`.
  - Send `Ok(event)` for each event that maps.
  - On `Err(e)`, send `Err(e.to_string())` and return. When the stream ends, return.
  - Also return if `tx.send` fails.

- [ ] **Step 4: Run the tests**

  Run: `cargo test -p d9s --bin d9s docker::events`
  Expected: the unit tests pass.

  Run: `cargo test -p d9s --bin d9s docker::events -- --ignored`
  Expected: passes against colima.

- [ ] **Step 5: Commit**

  `git commit -m "feat(events): stream a container's buffered and live events"`

### Task 3: App wiring and the detail page

**Files:**
- Modify: `crates/d9s/src/ui/app.rs` (state, requests, open/close, message handling, tests in
  its `mod tests`), `crates/d9s/src/ui/views/mod.rs` (`text_lines`), `crates/d9s/src/main.rs`
  (session cancel token, request handling).

**Interfaces:**
- Consumes: `EventLog`, `event_lines` (Task 1); `AppMsg::ContainerEvent`, `spawn_container_events` (Task 2).
- Produces:
  - `Request::StartEvents { generation: u64, id: String }` and `Request::StopEvents`.
  - `pub struct EventsState { pub id: String, pub generation: u64, pub log: EventLog }`, plus
    `App.events: Option<EventsState>` and `App.events_generation: u64`.
  - `App::on_container_event(&mut self, generation: u64, r: Result<ContainerEvent, String>)`.

- [ ] **Step 1: Write the failing tests** (in `ui/app.rs` tests)
  - `opening_container_detail_starts_events`: pushing `ContainerDetail{id:"c1"}` adds
    `Request::StartEvents{generation:1, id:"c1"}`, and `events.id == "c1"`.
  - `raw_toggle_keeps_stream`: open the page, take the requests, then press `y`. There is no new
    `StartEvents` and no `StopEvents`.
  - `pop_stops_events`: open the page, then pop back to the list. `events.is_none()` and
    `StopEvents` is requested.
  - `goto_stops_events`: same, via `goto(ViewKind::Images)`.
  - `stale_generation_ignored`: open c1, then open c2 (generation 2).
    `on_container_event(1, Ok(start))` leaves the c2 log empty.
  - `destroy_keeps_events`: open c1, send a `die` and a `destroy`, then mark the detail `Gone`.
    The text lines still contain `"destroy"`.
  - `summary_ends_with_events_none`: a loaded container summary with no events. The last
    non-empty line of `text_lines` is `"Events: <none>"`. With `raw: true` it contains no `Events:`.

- [ ] **Step 2: Run the tests to verify they fail**

  Run: `cargo test -p d9s --bin d9s ui::app::tests`
  Expected: FAIL to compile.

- [ ] **Step 3: Implement**
  - **`push`:**
    - Applies to a container detail key whose id differs from the open stream's (or when no
      stream is open).
    - If a stream is open, push `StopEvents`.
    - Increment the generation, set `events`, and push `StartEvents`.
  - **`close_events_if_unused`:** called from `pop` and `goto`, mirroring `close_logs_if_unused`.
    It keeps the stream while any stack screen has `detail_key == Container(events.id)`.
  - **`on_container_event`:** ignores other generations. `Ok` goes to `log.push`; `Err` sets
    `log.error`. Either way, set `dirty`.
  - **`text_lines`:** for a `DetailKey::Container(id)` key that is not raw, append
    `event_lines(&log, unix_now())` when `events.id == id`. Do this in the `Loaded` and `Gone`
    branches.
  - **`main.rs`:**
    - Add `events_cancel: Option<CancellationToken>` to the session, initialised to `None`.
    - `StartEvents`: child token of `s.cancel`, replacing and cancelling the old one, then call
      `spawn_container_events(&s.docker, …)`.
    - `StopEvents`: take the token and cancel it.
    - Route `AppMsg::ContainerEvent(g, r)` to `on_container_event`.

- [ ] **Step 4: Run the full checks**

  Run: `cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`
  Expected: all green.

- [ ] **Step 5: Manual check**

  Run `cargo run -p d9s`, open a container started with `--health-cmd` and stop it, and confirm:
  - the history appears under `Events:` after the summary;
  - new events arrive live;
  - `Esc` back to the list stops the stream;
  - with an empty buffer, the page shows `Events: <none>`.

- [ ] **Step 6: Commit**

  `git commit -m "feat(detail): show container events like k9s describe"`
