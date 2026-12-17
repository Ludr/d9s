# Container events on the detail page

## Intent

Answer "what happened to this container?" (stops, kills, OOM, crash loops, health changes)
without leaving d9s, the way k9s shows `Events:` at the bottom of a pod's describe view.

## Goals

- An `Events:` section at the bottom of the container summary page (not the raw `y` view).
- Prefilled from the events the Docker daemon still holds in memory, then updated live while
  the page is open.
- Laid out like kubectl/k9s: `Type  Reason  Age  From  Message`, a `----` underline, repeats
  merged as `Age (xN over T)`, `Events: <none>` when empty.

## Non-goals and anti-goals

- No event store in d9s (option 1, chosen): nothing is kept while the page is closed, and no
  history from before the daemon's buffer. A host-wide `:events` screen is out of scope.
- Must not leave a stream running after the page closes, nor grow without bound while open.

## Verified facts (Docker 29.5.2, API 1.54, colima)

- `GET /events?since=0` with no `until` replays the daemon's buffer, then keeps streaming live.
- The buffer holds 256 events for the whole host and is lost on daemon restart; exec events
  count toward it (100 `docker exec` calls flushed another container's history completely).
- A `container=<id>` filter returns only `container` events (no network connect/disconnect).
- Sequences:
  - stop, exits on SIGTERM: `kill` signal=15, `stop`, `die` exitCode=143.
  - stop, ignores SIGTERM: `kill` 15, `kill` 9, `stop`, `die` 137.
  - `docker kill`: `kill` 9, `die` 137.
  - OOM: `oom`, `die` 137.
  - Exit: `die` exitCode=N.
  - Restart policy: repeated `die`/`start`, no `restart` event (that is only `docker restart`).
  - Health: `health_status: healthy|unhealthy` only when the status changes.
  - Every check adds `exec_create: <cmd>`, `exec_start: <cmd>`, `exec_die`.
  - `rename` carries `oldName`.

## Approaches

1. **Daemon buffer only (chosen).** One events stream per open detail page, `since=0`, filtered
   to the container. No memory while closed. History is limited to what the daemon still has,
   which can be minutes on hosts with health checks.
2. A capped event log kept by d9s from startup (fed by the watcher). Rejected: uses memory for
   the whole session, which the user ruled out.
3. A separate events screen. Rejected: the user wants it on the detail page, like k9s.

## Design

- **Lifecycle:** opening a screen whose detail key is a container starts one stream (a new
  generation, cancelling any previous one). It is stopped when no such screen remains on the
  navigation stack (pop, `goto`). A context switch stops it by cancelling the session.
- **Memory:** while open, at most 256 raw events (the daemon's own size); the oldest is dropped.
- **Hidden:** `exec_*` actions.
- **Rows:** each event becomes `(type, reason, from, message)`. Rows with equal values are merged,
  keeping count and first/last time. They are ordered by last time, oldest first. Age is the
  time since the last occurrence, plus `(xN over <since first>)` when N > 1, in d9s's usual age
  format.
- **Reason:** Docker's action name; for `health_status: X` the reason is `health_status` and the
  message is `X`.
- **From:** `healthcheck` for `health_status`, `docker` otherwise.
- **Message:**
  - `die`: `exit code N`, plus ` (SIGNAME)` when N > 128 and N − 128 is a known signal.
  - `kill`: `signal N (SIGNAME)`; a 9 following another signal (SIGTERM or the image's
    STOPSIGNAL) adds `: still running after <that signal>`.
  - `create`: `image <image>`.
  - `rename`: `from <oldName>`.
  - Others: empty.
- **Type `Warning`:**
  - `oom`.
  - `health_status: unhealthy`.
  - A `kill` 9 that follows a `kill` with any other signal.
  - A `die` whose exit code is neither 0 nor 128 + the signal of the last `kill` before it.
  - Everything else is `Normal`.
- **Stream stopped** (error, or the daemon closed it): rows received so far stay, followed by
  `(event stream stopped: …; reopen the page to resume)`. The rest of the page is unaffected.
- **Empty:** `Events: <none>` (kubectl's wording).

## Left to the builder

Module layout, message names, styling of Warning rows (e.g. yellow), and test structure.
