// Build-out in progress: some items are wired up by later tasks. Removed at the end of v1.
#![allow(dead_code)]

mod cli;
mod config;
mod docker;
mod store;
mod ui;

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
    ui::terminal::restore()?;
    result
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
}

pub struct Channels {
    pub store_tx: mpsc::UnboundedSender<StoreUpdate>,
    pub msg_tx: mpsc::UnboundedSender<AppMsg>,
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
    let wcfg = WatcherConfig {
        resync: Duration::from_secs(cfg.resync_seconds.max(1)),
        ..Default::default()
    };
    tokio::spawn(run_watcher(
        BollardApi(docker.clone()),
        ch.store_tx.clone(),
        wcfg,
        cancel.child_token(),
    ));
    let (d, tx) = (docker.clone(), ch.msg_tx.clone());
    tokio::spawn(async move {
        if let Ok(v) = d.version().await {
            let _ = tx.send(AppMsg::EngineVersion(v.version.unwrap_or_default()));
        }
    });
    tracing::info!("connected: {}", endpoint.describe());
    Ok(Session {
        endpoint,
        docker,
        cancel,
        logs_cancel: None,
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
    let Some(s) = session else { return };
    match r {
        Request::SaveRemembered(..) => unreachable!("handled above"),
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

async fn run(
    term: &mut ui::terminal::Term,
    args: &cli::Args,
    config: config::Config,
) -> anyhow::Result<()> {
    let (store_tx, mut store_rx) = mpsc::unbounded_channel();
    let (msg_tx, mut msg_rx) = mpsc::unbounded_channel();
    let ch = Channels { store_tx, msg_tx };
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
            match start_session(ep, &ch, &config) {
                Ok(s) => session = Some(s),
                Err(e) => {
                    app.goto(ViewKind::Contexts);
                    app.set_status(e, true);
                }
            }
        }
        Err(e) => {
            app.goto(ViewKind::Contexts);
            app.set_status(e.to_string(), true);
        }
    }

    let mut events = EventStream::new();
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    loop {
        for r in app.take_requests() {
            handle_request(r, session.as_mut(), compose.as_ref(), &ch);
        }
        if app.dirty {
            term.draw(|f| app.render(f))?;
            app.dirty = false;
        }
        tokio::select! {
            ev = events.next() => match ev {
                Some(Ok(Event::Key(k))) if k.kind != KeyEventKind::Release => {
                    match app.handle_key(k) {
                        Effect::Quit => break,
                        Effect::None => {}
                        Effect::Dispatch(a) => match &session {
                            Some(s) => {
                                let ctx = ActionCtx { docker: s.docker.clone(), endpoint: s.endpoint.clone() };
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
                        other => tracing::debug!("effect not wired yet: {other:?}"),
                    }
                }
                Some(Ok(Event::Resize(..))) => app.dirty = true,
                Some(Ok(_)) => {}
                Some(Err(e)) => return Err(e.into()),
                None => break,
            },
            Some(u) = store_rx.recv() => {
                app.on_update(u);
                while let Ok(u) = store_rx.try_recv() {
                    app.on_update(u);
                }
            }
            Some(m) = msg_rx.recv() => {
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
            }
            _ = tick.tick() => app.on_tick(),
        }
    }
    if let Some(s) = session {
        s.cancel.cancel();
    }
    Ok(())
}
