# d9s

A fast, k9s-style terminal UI for Docker: containers, Compose projects, images, volumes,
networks and contexts, driven entirely from the keyboard.

<!-- screenshot: docs/screenshot.png -->

- **Works out of the box.** Finds your engine the way the `docker` CLI does, including
  contexts (Colima, Docker Desktop, OrbStack, remote TCP/TLS).
- **Live.** Lists update from the Docker event stream, not by polling; CPU and memory stream
  for the rows on screen.
- **Compose-aware.** Projects are derived from container labels and remembered when they are
  down, so `u` brings them back. Compose commands run through your own `docker compose`.

## Install

**macOS, Windows, or anywhere with Rust:**

```sh
cargo install d9s
```

**Linux (x86_64 and aarch64, static binaries):**

```sh
curl -fsSL https://raw.githubusercontent.com/Ludr/d9s/main/install.sh | sh
```

The script verifies the SHA-256 checksum and installs to `/usr/local/bin`, so both root and
`sudo d9s` find it. It downloads as you and uses `sudo` only for the final copy, which may ask
for your password; piping it into `sudo sh` or running it as root works too. If `sudo` would
not find d9s (older RHEL/CentOS leave `/usr/local/bin` out of sudo's path), it tells you to
run `sudo /usr/local/bin/d9s` instead.

You can set `D9S_VERSION=v0.1.7` to pin a version, `D9S_INSTALL_DIR=$HOME/.local/bin` for an
install just for you without sudo, and `D9S_NO_SUDO=1` to never run sudo. On other systems it
prints the `cargo install` command instead.

## Uninstall

Remove the binary the way you installed it:

```sh
cargo uninstall d9s               # installed with cargo install
sudo rm /usr/local/bin/d9s        # installed with install.sh (or $D9S_INSTALL_DIR/d9s)
```

d9s never changes your Docker configuration, so nothing else needs undoing. To also remove its
own files:

```sh
rm -rf ~/.config/d9s              # config.toml ($XDG_CONFIG_HOME/d9s if set)
rm -rf ~/.local/state/d9s         # remembered Compose projects ($XDG_STATE_HOME/d9s if set)
rm -rf ~/Library/Application\ Support/d9s   # logs on macOS
rm -rf ~/.local/share/d9s         # logs on Linux ($XDG_DATA_HOME/d9s if set)
```

On Windows, delete `%USERPROFILE%\.config\d9s`, `%USERPROFILE%\.local\state\d9s` and
`%LOCALAPPDATA%\d9s` (logs).

## Connecting

d9s picks the engine in this order, the same as the `docker` CLI:

1. `--host <url>`
2. `--context <name>`
3. `DOCKER_HOST`
4. `DOCKER_CONTEXT`
5. `currentContext` in `$DOCKER_CONFIG/config.json` (default `~/.docker/config.json`)
6. the platform default (`unix:///var/run/docker.sock`, or the named pipe on Windows)

`unix://`, `tcp://` (with the context's TLS certificates) and `npipe://` are supported.
`ssh://` contexts are listed but not supported yet.

If the engine can't be reached, d9s opens the contexts view with the error. Switching
context in `:ctx` lasts for the session only and never writes to your Docker config.

## Views and keys

Type `:` and a view name (tab completes). `?` shows the keys for the current view.

| View | Command | Keys |
|---|---|---|
| Containers | `:containers`, `:c` | `enter` config (summary, `y` raw JSON) · `l` logs · `s` shell · `r` restart · `x` start/stop · `p` pause/unpause · `ctrl+d` delete |
| Compose | `:compose`, `:project` | `enter` its containers · `l` logs of all services · `u` up · `R` up with `--force-recreate` · `d` down (asks; opt-in volumes/images) · `D` down without asking · `p` pull · `b` build · `r` restart · `x` start/stop · `ctrl+d` forget a down project · `o` its last output · `ctrl+b` bulk mode |
| Images | `:images`, `:i` | `enter` details · `P` re-pull · `ctrl+d` delete |
| Volumes | `:volumes`, `:v` | `enter` details · `ctrl+d` delete |
| Networks | `:networks`, `:n` | `enter` details · `ctrl+d` delete |
| Contexts | `:ctx` | `enter` switch (this session only) |
| Prune | `:prune` | preview of what would be freed; tagged images and volumes are opt-in |

Everywhere: `←`/`→` switch to the previous/next view (containers, compose, images, volumes,
networks, contexts), `/` filter (fuzzy) or search in text views, `n`/`N` next/previous match,
`j`/`k`/`↑`/`↓`/`g`/`G`/PgUp/PgDn to move, `esc` or `q` back, `ctrl+c` quit. The `:` and `/`
prompts open in a box above the view, as in k9s.

In logs: `f` follow, `t` timestamps, `w` wrap. Compose commands stream into an output view.
`esc` leaves it while the command keeps running, and the status bar reports when it finishes.

## Configuration

`~/.config/d9s/config.toml` (or `$XDG_CONFIG_HOME/d9s/config.toml`, or `--config <file>`).
Every key is optional:

```toml
# Shells to try for `s`, in order (Windows containers use pwsh, powershell, cmd)
shell = ["bash", "zsh", "ash", "sh", "/busybox/sh"]
# View shown at startup: containers, compose, images, volumes, networks or ctx
default_view = "containers"
# Lines of history loaded when logs open
log_tail = 1000
# Full re-list interval in seconds, on top of the event stream
resync_seconds = 30
# Bulk mode: how many projects run at once
bulk_limit_stop = 64    # down, forget, restart, start/stop
bulk_limit_start = 64   # up, recreate, pull, build
```

Remembered Compose projects are kept in `~/.local/state/d9s/projects.json`. Logs go to
`--log-file`, or to the platform data directory (`d9s/d9s.log`). Set `D9S_LOG=debug` for more
detail.

## Compose

Compose actions run the host's `docker compose` (v2 or newer; the standalone
`docker-compose` v2 binary works too). They run against the same engine d9s is connected to.
Without Compose, d9s still lists projects from labels; only the actions are unavailable.

### Bulk mode

`ctrl+b` in the compose view switches bulk mode on (orange border, `BULK` in the title):
`u`, `d`/`D`, `R`, `r`, `x`, `p`, `b` and `ctrl+d` then act on every project the `/` filter
shows, e.g. `/shop-` → `ctrl+b` → `D` takes all `shop-…` projects down. Every bulk action asks
first and lists the projects by name; projects an action can't apply to are skipped and
counted.

Projects run in parallel, up to `bulk_limit_stop` (down, forget, restart, start/stop) and
`bulk_limit_start` (up, recreate, pull, build) at a time, 64 by default (see
[Configuration](#configuration)). They run against the engine you confirmed on, even if you
switch context meanwhile. The list shows each project's progress and failures (`✗`) until you
leave bulk mode, a summary goes to the status line, and `o` opens a project's output.
`ctrl+b` while a bulk action runs cancels the projects not started yet; the running ones
finish. `esc` clears the filter, a second `esc` (or `ctrl+b`) leaves bulk mode. `ctrl+c` asks
before quitting during a bulk action.

The Compose integration lives in its own crate,
[`d9s-compose`](https://crates.io/crates/d9s-compose), which you can use from other
programs too.

## License

Licensed under either of [Apache License, Version 2.0](https://github.com/Ludr/d9s/blob/main/LICENSE-APACHE)
or [MIT license](https://github.com/Ludr/d9s/blob/main/LICENSE-MIT), at your option.

## Releasing

1. **First release, by hand.** Set the version in the workspace `Cargo.toml`, tag `vX.Y.Z`
   and push the tag. The Release workflow builds the Linux archives and creates the GitHub
   release. Then publish from a clean checkout:
   ```sh
   cargo login
   cargo publish -p d9s-compose
   cargo publish -p d9s
   ```
2. **Trusted Publishing.** On crates.io, add a trusted publisher for both crates: repository
   `Ludr/d9s`, workflow `release.yml`, environment `crates-io`.
3. **Turn on automatic publishing.** Set the repository variable `PUBLISH_ENABLED=true`. From
   then on, pushing a `v*` tag also publishes `d9s-compose`, waits for the index, and
   publishes `d9s`.
