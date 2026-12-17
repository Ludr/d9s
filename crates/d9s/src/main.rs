mod cli;
mod config;
mod docker;
mod store;
mod ui;

#[cfg(test)]
mod perf_tests;

use std::path::PathBuf;
use std::time::Duration;

use anyhow::Context;
use clap::Parser;
use crossterm::event::{Event, EventStream, KeyEventKind};
use futures::StreamExt;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::docker::actions::{ActionCtx, spawn_action};
use crate::docker::api::BollardApi;
use crate::docker::endpoint::{Endpoint, ResolveInput, resolve};
use crate::docker::watcher::{WatcherConfig, run_watcher};
use crate::store::StoreUpdate;
use crate::ui::app::{App, AppMsg, Effect, Request, ViewKind};

fn main() -> anyhow::Result<()> {
    let args = cli::Args::parse();
    let _log_guard = init_logging(args.log_file.clone());
    let config = config::load(args.config.as_deref()).context("loading config")?;
    let rt = tokio::runtime::Runtime::new()?;
    ui::terminal::install_panic_hook();
    let mut term = ui::terminal::setup()?;
    let result = rt.block_on(run(&mut term, &args, config));
    let restored = ui::terminal::restore();
    // The error from the session matters more than one from restoring the terminal.
    result?;
    Ok(restored?)
}

fn init_logging(path: Option<PathBuf>) -> Option<tracing_appender::non_blocking::WorkerGuard> {
    let path = path.or_else(|| dirs::data_local_dir().map(|d| d.join("d9s").join("d9s.log")))?;
    let dir = path.parent()?.to_path_buf();
    std::fs::create_dir_all(&dir).ok()?;
    let file = tracing_appender::rolling::never(dir, path.file_name()?);
    let (writer, guard) = tracing_appender::non_blocking(file);
    tracing_subscriber::fmt()
        .with_writer(writer)
        .with_ansi(false)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("D9S_LOG")
                .unwrap_or_else(|_| "d9s=info".into()),
        )
        .init();
    Some(guard)
}

/// Everything tied to the current Docker engine; replaced on context switch.
pub struct Session {
    pub endpoint: Endpoint,
    pub docker: bollard::Docker,
    pub cancel: CancellationToken,
    pub logs_cancel: Option<CancellationToken>,
    pub events_cancel: Option<CancellationToken>,
    /// Updates from this session's watcher only, so nothing from an old engine
    /// arrives after a context switch.
    pub store_rx: mpsc::UnboundedReceiver<StoreUpdate>,
    pub store_tx: mpsc::UnboundedSender<StoreUpdate>,
    pub stats: docker::stats::StatsManager,
}

pub struct Channels {
    pub msg_tx: mpsc::UnboundedSender<AppMsg>,
}

/// The next store update of the current session (never resolves without one).
async fn next_update(session: &mut Option<Session>) -> Option<StoreUpdate> {
    match session {
        Some(s) => s.store_rx.recv().await,
        None => std::future::pending().await,
    }
}

/// Connect to an endpoint and start watching it.
fn start_session(
    endpoint: Endpoint,
    ch: &Channels,
    cfg: &config::Config,
) -> Result<Session, String> {
    let docker =
        docker::connect::connect(&endpoint).map_err(|e| format!("{}: {e}", endpoint.describe()))?;
    let cancel = CancellationToken::new();
    let (store_tx, store_rx) = mpsc::unbounded_channel();
    let wcfg = WatcherConfig {
        resync: Duration::from_secs(cfg.resync_seconds.max(1)),
        ..Default::default()
    };
    tokio::spawn(run_watcher(
        BollardApi(docker.clone()),
        store_tx.clone(),
        wcfg,
        cancel.child_token(),
    ));
    let (d, tx, host) = (docker.clone(), ch.msg_tx.clone(), endpoint.host.clone());
    tokio::spawn(async move {
        if let Ok(v) = d.version().await {
            let _ = tx.send(AppMsg::EngineVersion(host, v.version.unwrap_or_default()));
        }
    });
    tracing::info!("connected: {}", endpoint.describe());
    let stats = docker::stats::StatsManager::new(cancel.child_token());
    Ok(Session {
        endpoint,
        docker,
        cancel,
        logs_cancel: None,
        events_cancel: None,
        store_rx,
        store_tx,
        stats,
    })
}

fn spawn_shell_probe(
    docker: bollard::Docker,
    id: String,
    cfg: &config::Config,
    tx: mpsc::UnboundedSender<AppMsg>,
) {
    let cfg = cfg.clone();
    tokio::spawn(async move {
        let windows = docker
            .inspect_container(
                &id,
                None::<bollard::query_parameters::InspectContainerOptions>,
            )
            .await
            .ok()
            .and_then(|c| c.platform)
            .is_some_and(|p| p.eq_ignore_ascii_case("windows"));
        let cands = docker::shell::candidates(&cfg, windows);
        let shell =
            docker::shell::pick_shell(&docker::shell::BollardProber(docker.clone()), &id, &cands)
                .await
                .ok_or_else(|| docker::shell::no_shell_message(&cands));
        let _ = tx.send(AppMsg::ShellPicked { id, shell });
    });
}

fn handle_request(
    r: Request,
    session: Option<&mut Session>,
    compose: Option<&d9s_compose::Compose>,
    ch: &Channels,
) {
    if let Request::SaveRemembered(rem, path) = r {
        tokio::task::spawn_blocking(move || {
            if let Err(e) = rem.save(&path) {
                tracing::warn!("saving {}: {e}", path.display());
            }
        });
        return;
    }
    if let Request::BulkRun {
        output,
        endpoint,
        work,
    } = r
    {
        return run_bulk_item(output, endpoint, work, compose, ch);
    }
    let Some(s) = session else { return };
    match r {
        Request::SaveRemembered(..) | Request::ListContexts | Request::BulkRun { .. } => {
            unreachable!("handled by the caller")
        }
        Request::LoadDiskUsage => {
            let (ep, tx) = (s.endpoint.clone(), ch.msg_tx.clone());
            tokio::spawn(async move {
                let _ = tx.send(AppMsg::DiskUsage(docker::df::fetch(&ep).await));
            });
        }
        Request::Pull { output, image } => {
            docker::actions::spawn_pull(image, &s.endpoint, output, ch.msg_tx.clone())
        }
        Request::Compose {
            output,
            op,
            project,
        } => match compose {
            Some(c) => docker::actions::spawn_compose(
                c.clone(),
                op,
                docker::actions::compose_target(&project, &s.endpoint),
                output,
                ch.msg_tx.clone(),
            ),
            None => {
                let _ = ch.msg_tx.send(AppMsg::OutputDone(
                    output,
                    Err("docker compose is not available".into()),
                ));
            }
        },
        Request::StartLogs {
            generation,
            ids,
            tail,
        } => {
            let cancel = s.cancel.child_token();
            if let Some(old) = s.logs_cancel.replace(cancel.clone()) {
                old.cancel();
            }
            docker::logs::spawn_log_streams(
                &s.docker,
                generation,
                ids,
                tail,
                ch.msg_tx.clone(),
                cancel,
            );
        }
        Request::StartEvents { generation, id } => {
            let cancel = s.cancel.child_token();
            if let Some(old) = s.events_cancel.replace(cancel.clone()) {
                old.cancel();
            }
            docker::events::spawn_container_events(
                &s.docker,
                id,
                generation,
                ch.msg_tx.clone(),
                cancel,
            );
        }
        Request::StopEvents => {
            if let Some(old) = s.events_cancel.take() {
                old.cancel();
            }
        }
        Request::StopLogs => {
            if let Some(old) = s.logs_cancel.take() {
                old.cancel();
            }
        }
        Request::Inspect(key) => {
            let (d, tx) = (s.docker.clone(), ch.msg_tx.clone());
            tokio::spawn(async move {
                let res = docker::inspect::load(&d, &key).await;
                let _ = tx.send(AppMsg::Detail(key, res));
            });
        }
    }
}

/// One project of a bulk action, against the engine pinned at confirmation (not necessarily
/// the session's any more).
fn run_bulk_item(
    output: usize,
    endpoint: Endpoint,
    work: ui::bulk::Work,
    compose: Option<&d9s_compose::Compose>,
    ch: &Channels,
) {
    let tx = ch.msg_tx.clone();
    match work {
        ui::bulk::Work::Compose(op, project) => match compose {
            Some(c) => docker::actions::spawn_compose(
                c.clone(),
                op,
                docker::actions::compose_target(&project, &endpoint),
                output,
                tx,
            ),
            None => {
                let _ = tx.send(AppMsg::OutputDone(
                    output,
                    Err("docker compose is not available".into()),
                ));
            }
        },
        ui::bulk::Work::Api(a) => match docker::connect::connect(&endpoint) {
            Ok(d) => docker::actions::spawn_action_to_output(d, a, output, tx),
            Err(e) => {
                let _ = tx.send(AppMsg::OutputDone(
                    output,
                    Err(format!("{}: {e}", endpoint.describe())),
                ));
            }
        },
    }
}

/// Session-only context switch: connect to the new engine first, and only then drop the
/// old session, so a failed switch leaves everything as it was. Never writes the Docker config.
fn switch_context(
    name: &str,
    input: &ResolveInput,
    ch: &Channels,
    config: &config::Config,
    session: &mut Option<Session>,
    app: &mut App,
) {
    let ep = match ui::views::contexts::switch_endpoint(input, name) {
        Ok(ep) => ep,
        Err(e) => return app.set_status(e, true),
    };
    let (context, host, pinned) = (ep.context.clone(), ep.host.clone(), ep.clone());
    match start_session(ep, ch, config) {
        Ok(new) => {
            if let Some(old) = session.replace(new) {
                old.cancel.cancel();
            }
            app.on_switched(context, host);
            app.engine.endpoint = Some(pinned);
        }
        Err(e) => app.set_status(format!("cannot switch to {name}: {e}"), true),
    }
}

async fn run(
    term: &mut ui::terminal::Term,
    args: &cli::Args,
    config: config::Config,
) -> anyhow::Result<()> {
    let (msg_tx, mut msg_rx) = mpsc::unbounded_channel();
    let ch = Channels { msg_tx };
    let mut app = App::new(&config);
    let remembered_path = store::remembered::Remembered::default_path();
    app.remembered = store::remembered::Remembered::load(&remembered_path);
    app.remembered_path = Some(remembered_path);
    let mut compose: Option<d9s_compose::Compose> = None;
    let tx = ch.msg_tx.clone();
    tokio::spawn(async move {
        let r = d9s_compose::Compose::detect()
            .await
            .map_err(|e| e.to_string());
        if let Err(e) = &r {
            tracing::warn!("docker compose unavailable: {e}");
        }
        let _ = tx.send(AppMsg::ComposeDetected(r));
    });
    let input = ResolveInput::from_process(args);

    let mut session: Option<Session> = None;
    match resolve(&input) {
        Ok(ep) => {
            app.engine.context = ep.context.clone();
            app.engine.host = ep.host.clone();
            let pinned = ep.clone();
            match start_session(ep, &ch, &config) {
                Ok(s) => {
                    session = Some(s);
                    app.engine.endpoint = Some(pinned);
                }
                Err(e) => {
                    app.on_update(store::StoreUpdate::Conn(store::ConnState::Disconnected {
                        error: e.clone(),
                    }));
                    app.goto(ViewKind::Contexts);
                    app.set_status(format!("{e} — press enter on the context to retry"), true);
                }
            }
        }
        Err(e) => {
            app.goto(ViewKind::Contexts);
            app.set_status(e.to_string(), true);
        }
    }

    let started = std::time::Instant::now();
    // At most ~60 frames a second, however fast updates arrive.
    const FRAME: Duration = Duration::from_millis(16);
    let mut last_draw = tokio::time::Instant::now() - FRAME;
    let mut first_data_logged = false;
    let mut events = EventStream::new();
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    loop {
        for r in app.take_requests() {
            if r == Request::ListContexts {
                let list = docker::endpoint::list_contexts(&input).map_err(|e| e.to_string());
                app.on_msg(AppMsg::Contexts(list));
                continue;
            }
            handle_request(r, session.as_mut(), compose.as_ref(), &ch);
        }
        if app.dirty && last_draw.elapsed() >= FRAME {
            term.draw(|f| app.render(f))?;
            last_draw = tokio::time::Instant::now();
            app.dirty = false;
            if !first_data_logged && app.store.conn == store::ConnState::Connected {
                first_data_logged = true;
                tracing::info!("first frame with data after {:?}", started.elapsed());
            }
            if let Some(s) = session.as_mut() {
                s.stats
                    .set_visible(&s.docker, &app.visible_running, &s.store_tx);
            }
        }
        tokio::select! {
            ev = events.next() => match ev {
                Some(Ok(Event::Key(k))) if k.kind != KeyEventKind::Release => {
                    match app.handle_key(k) {
                        Effect::Quit => break,
                        Effect::None => {}
                        Effect::Dispatch(a) => match &session {
                            Some(s) => {
                                let ctx = ActionCtx { docker: s.docker.clone() };
                                spawn_action(&ctx, a, ch.msg_tx.clone());
                            }
                            None => app.set_status("not connected to a Docker engine", true),
                        },
                        Effect::OpenShell(id) => match &session {
                            Some(s) => {
                                app.set_status("looking for a shell…", false);
                                spawn_shell_probe(s.docker.clone(), id, &config, ch.msg_tx.clone());
                            }
                            None => app.set_status("not connected to a Docker engine", true),
                        },
                        Effect::SwitchContext(name) => {
                            switch_context(&name, &input, &ch, &config, &mut session, &mut app);
                        }
                    }
                }
                Some(Ok(Event::Resize(..))) => app.dirty = true,
                Some(Ok(_)) => {}
                Some(Err(e)) => return Err(e.into()),
                None => break,
            },
            Some(u) = next_update(&mut session) => {
                app.on_update(u);
                if let Some(s) = session.as_mut() {
                    while let Ok(u) = s.store_rx.try_recv() {
                        app.on_update(u);
                    }
                }
                app.after_updates();
            }
            _ = tokio::time::sleep_until(last_draw + FRAME), if app.dirty => {}
            Some(first) = msg_rx.recv() => for m in ui::app::recv_batch(&mut msg_rx, first, 4096) {
                if let (AppMsg::ShellPicked { id, shell: Ok(sh) }, Some(s)) = (&m, &session) {
                    drop(events);
                    ui::terminal::leave_for_shell()?;
                    let r = docker::shell::run_interactive(&s.docker, id, sh).await;
                    ui::terminal::back_from_shell(term)?;
                    events = EventStream::new();
                    app.status = None;
                    if let Err(e) = r {
                        app.set_status(format!("shell: {e}"), true);
                    }
                    app.dirty = true;
                } else {
                    if let AppMsg::ComposeDetected(Ok(c)) = &m {
                        compose = Some(c.clone());
                    }
                    app.on_msg(m);
                }
            },
            _ = tick.tick() => app.on_tick(),
        }
    }
    if let Some(s) = session {
        s.cancel.cancel();
    }
    Ok(())
}
