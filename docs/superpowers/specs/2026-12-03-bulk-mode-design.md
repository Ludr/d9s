# Bulk mode for Compose projects — design

Date: 2026-12-03 · Status: for approval (reviewer questions answered)

## Why

The user had to take 40 Compose projects down and later bring the same 40 back up. Today
that is 40 × (select, `d`, confirm), twice. They expect 60 projects at times. The projects
share a name prefix (e.g. `global-dtt-dec-01b`), so the `/` filter already narrows the
list to exactly the right set; what is missing is acting on the whole set at once.

Success: `/global-dtt`, `ctrl+b`, `D`, confirm once → all matching projects go down, with
progress and failures visible in the normal compose list. Same for `u` afterwards.

## Goals

- A bulk mode in the compose view, toggled with `ctrl+b`, in which project actions apply
  to every project the current filter shows.
- Impossible to miss that bulk mode is on.
- One confirmation per bulk action that lists every affected project by full name.
- Progress and failures shown in the compose list itself, not in a separate screen.

## Non-goals

- No new "delete" for projects. Bulk forget is the existing forget (`ctrl+d`), applied to
  many.
- No k9s-style marking of single rows (`space`). The filter defines the set. (Marking may
  come later; nothing here should block it.)
- No bulk mode in other views (containers, images, volumes, networks).
- The filter stays fuzzy (subsequence over all columns, as today). Decided by the user;
  the confirmation list is the safety net against stray matches.

## Anti-goals

- A filter typo takes down projects the user didn't see. → Always confirm in bulk mode,
  `D` included, and show every name.
- An unbounded number of parallel runs (hundreds of projects started at once).
- 40 output screens, or a progress screen the user has to leave the list for.

## Behaviour

### Mode

- `ctrl+b` in the compose view toggles bulk mode. Elsewhere `ctrl+b` sets a status
  message: "bulk mode works in the compose view".
- While on: the frame border is orange (`chrome::ORANGE`) instead of blue, and the frame
  title gets a `BULK` label after the count and filter, e.g.
  `compose[40] </global-dtt> ── BULK`.
- Switching to another view (`←`/`→`, `:`) or to another Docker context turns bulk mode
  off. Opening a screen on top of the compose view (`enter` containers, `l` logs, `o`
  output) does not, and `esc` back returns to the list still in bulk mode (my call: `o` on
  a failed project must not end the mode). Bulk actions already running keep running
  either way.
- The help screen and footer hints show `ctrl+b bulk` in the compose view; while bulk mode
  is on, the action hints read as bulk (e.g. `D down all`).
- Keys that are about one row keep working on the selected row: `enter` (containers),
  `l` (logs), `o` (output, below), navigation, `/`.

### The set

- The set is the projects visible (filtered) when the key is pressed, frozen at that
  moment. Projects appearing later are not added.
- An empty filter means all projects; the confirmation then says "all N projects".
- An empty set: status message "no projects match", nothing opens.

### Actions in bulk mode

All project actions apply to the set: `u` up, `d` down (dialog with the volumes/images
checkboxes, applied to all), `D` down (same flags as single `D`: `--remove-orphans`, no
`-v`, no `--rmi`), `R` up `--force-recreate`, `r` restart, `x` start/stop, `p` pull,
`b` build, `ctrl+d` forget. The user asked for up, down, restart and forget; the rest come
for free and are included (my call).

- Every bulk action confirms, `D` included.
- Projects an action can't apply to are skipped and the dialog says so, e.g. "2 are
  skipped: compose file missing" for up/recreate/pull/build, "2 are skipped: not down" for
  forget. If none remain, no dialog, just a status message.
- `x` decides start vs stop per project, as single `x` does today.
- Forget needs no CLI run: it happens at confirmation, for all at once.
- Only one bulk action at a time. While one runs, another bulk action key sets a status
  message ("a bulk down is still running") and does nothing. Single-project actions
  outside bulk mode still work.

### Confirmation dialog

- Title `Bulk <verb> (<n> projects)`, centered like all dialogs; question line
  `<Verb> <n> projects matching /<filter>?` (or `all <n> projects`).
- Below it: every affected project's full name (never shortened, never a shared prefix
  cut off), in as many columns as fit; each column is as wide as the longest name plus a
  gap. The dialog is wider than normal dialogs in bulk mode (about 90% of the terminal).
- If the names don't fit, `j`/`k` (and ↑/↓ while focus is in the list) scroll, and the
  title shows `40 of 60 shown`. Exact focus handling between list, checkboxes and buttons
  is left to the builder, as long as Cancel is focused when the dialog opens and Enter on
  it cancels.
- Cancel and OK as in every dialog; Cancel focused.

### Running

- Two limits on how many projects run at the same time; the rest wait in a queue in list
  order. Both are `config.toml` settings and default to 64 (user's decision):
  - `bulk_limit_stop` for down, forget, restart and start/stop;
  - `bulk_limit_start` for up, recreate, pull and build.
  A value of 0 is rejected when the config loads (it would never run anything). Forget
  needs no runs, so its limit has nothing to do in practice; it is listed for consistency.
  Measured on the user's 96-core host with 40 throwaway projects: 40 parallel ups took
  1.4 s, 40 parallel downs of containers that ignore SIGTERM 10.7 s (vs 104.6 s with 4 at
  a time); the host showed no strain and nothing failed.
- One failing project doesn't stop the others.
- **Pinned to the engine** (user's decision): each project in the set runs against the
  engine (context or host) that was active when the user confirmed, even if the user
  switches context while the queue is still draining. The engine target is frozen with
  the set and travels with every queued item.
- **Cancel drains the queue** (user's decision): `ctrl+b` while a bulk action runs, or
  `esc` in the compose list, cancels it. Queued projects are not started and show
  `down ·` (their compose status, marked cancelled); the ones already running (at most 64) finish normally, so none is left
  half up or half down. Cancelled rows behave like `✗` rows. Exact key placement is the builder's, as long as cancelling never
  kills a running compose command.
- Quitting (`ctrl+c`, `:q`) while a bulk action runs asks first: "A bulk down is still
  running (40 running, 20 queued). Quit anyway?" (Cancel focused). Quitting kills the
  running commands, as today.
- Each project's compose command writes to its own output panel, as single actions do
  today, but bulk mode doesn't open those screens.
- `o` on a project opens its latest output panel (also outside bulk mode, also for single
  actions). With no output yet: status message "no output for <name> yet".

### Progress in the compose list

- The STATUS cell of a project in the running bulk action shows its bulk state instead of
  the normal status:
  `· queued`, `▶ <verb>…` (e.g. `▶ down…`), `running 1/1 ✗` (the compose status, marked failed; user's decision — `o` shows why),
  `down ·` (cancelled, same idea).
- When a project finishes successfully, its row shows its normal status again (down,
  running 3/3, …), so success needs no extra marker.
- `✗` and cancelled rows stay while bulk mode is on. Leaving bulk mode clears all bulk
  states and totals from the list (user's decision, after the first build); the status
  line summary and `o` still tell what happened. A bulk action still running when the mode
  is left keeps showing its progress and clears when it finishes.
- While a bulk action runs, the frame title shows totals after `BULK`:
  `BULK down ✓ 31 ✗ 1 ▶ 8` (plus `cancelled N` once cancelled). After it finishes, the totals stay until bulk mode is
  turned off.
- If bulk mode is off but a bulk action is still running, the per-row states and the
  totals still show (the border is blue again).

## What exists today (for the builder)

- Compose view keys: `crates/d9s/src/ui/views/compose.rs` (`on_key`). Single actions go
  through `App::run_compose(op, project)` (`ui/app.rs`), which opens an output panel and
  pushes `Screen::Output`; restart/start/stop are Docker API actions
  (`Action::ProjectRestart/Start/Stop`), not CLI runs.
- Filter: `App::visible_rows(&ViewKind::Compose)`; fuzzy match in `ui/table.rs`.
- Frame: `ui/chrome.rs` (`render_frame`, `frame_block`, `BLUE`, `ORANGE`).
- Dialogs: `ui/views/dialog.rs` (Cancel/OK, Cancel focused, centered title/question,
  `list_body`).
- Hints/help: `ui/keys.rs`, `ui/views/help.rs`.

## Approaches considered

- **A. Bulk mode on the filter (chosen).** `ctrl+b` toggles a visible mode; actions apply
  to the filtered set. Fewest keystrokes for the real case (shared prefix) and the mode
  makes the risk visible. Can't leave out one project in the middle except by refining
  the filter.
- B. k9s-style marking (`space`, mark all visible). Handles arbitrary sets and other
  views, but more keys for this case and marks are easy to lose track of.
- C. Both. Most flexible, but two features where one is needed now; marking can be added
  on top of A later.

## Left to the builder

- Internal structure (where bulk state lives, how the queue is driven).
- Exact status-message wording beyond what is quoted above.
- How the confirmation list scrolls and where focus goes inside it (within the rules above).
- Tests: per the project's TDD practice, including the fuzzy-match + confirmation path, the
  concurrency limit, skip counting, and that `D` asks in bulk mode.
