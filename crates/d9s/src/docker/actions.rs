//! Actions dispatched from the UI and run in background tasks.

use bollard::Docker;
use bollard::query_parameters::{
    RemoveContainerOptionsBuilder, RestartContainerOptions, StopContainerOptions,
};
use tokio::sync::mpsc::UnboundedSender;

use d9s_compose::{BuildOptions, Compose, DownOptions, PullOptions, Target, UpOptions};

use crate::docker::endpoint::Endpoint;
use crate::store::compose::Project;
use crate::ui::app::AppMsg;

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Restart(String),
    StartStop(String),
    PauseToggle(String),
    RemoveContainer {
        id: String,
        force: bool,
    },
    /// API actions over all containers of a Compose project.
    ProjectRestart {
        name: String,
        ids: Vec<String>,
    },
    ProjectStart {
        name: String,
        ids: Vec<String>,
    },
    ProjectStop {
        name: String,
        ids: Vec<String>,
    },
    /// `reference` is a `repo:tag` (untags) or an image id.
    RemoveImage {
        reference: String,
        force: bool,
    },
    RemoveVolume {
        name: String,
        force: bool,
    },
    RemoveNetwork {
        id: String,
        name: String,
    },
    Prune(PruneOptions),
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PruneOptions {
    /// Also unused tagged images (`-a`), not only dangling ones.
    pub all_images: bool,
    /// Prune unused volumes, including named ones.
    pub volumes: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PruneStep {
    Containers,
    Networks,
    Images {
        dangling_only: bool,
    },
    BuildCache,
    /// `all=true`: named volumes too.
    Volumes,
}

/// What `:prune` runs, in order (containers first so their images/volumes become unused).
pub fn prune_plan(o: &PruneOptions) -> Vec<PruneStep> {
    let mut v = vec![
        PruneStep::Containers,
        PruneStep::Networks,
        PruneStep::Images {
            dangling_only: !o.all_images,
        },
        PruneStep::BuildCache,
    ];
    if o.volumes {
        v.push(PruneStep::Volumes);
    }
    v
}

async fn prune_step(d: &Docker, step: &PruneStep) -> Result<u64, bollard::errors::Error> {
    use bollard::query_parameters::*;
    use std::collections::HashMap;
    let freed = |b: Option<i64>| b.unwrap_or(0).max(0) as u64;
    Ok(match step {
        PruneStep::Containers => freed(
            d.prune_containers(None::<PruneContainersOptions>)
                .await?
                .space_reclaimed,
        ),
        PruneStep::Networks => {
            d.prune_networks(None::<PruneNetworksOptions>).await?;
            0
        }
        PruneStep::Images { dangling_only } => {
            let v = if *dangling_only { "true" } else { "false" };
            let f = HashMap::from([("dangling", vec![v])]);
            freed(
                d.prune_images(Some(PruneImagesOptionsBuilder::new().filters(&f).build()))
                    .await?
                    .space_reclaimed,
            )
        }
        PruneStep::BuildCache => freed(
            d.prune_build(None::<PruneBuildOptions>)
                .await?
                .space_reclaimed,
        ),
        PruneStep::Volumes => {
            let f = HashMap::from([("all", vec!["true"])]);
            freed(
                d.prune_volumes(Some(PruneVolumesOptionsBuilder::new().filters(&f).build()))
                    .await?
                    .space_reclaimed,
            )
        }
    })
}

/// Compose CLI commands run from the Compose view.
#[derive(Debug, Clone, PartialEq)]
pub enum ComposeOp {
    Up,
    /// `up -d --force-recreate`
    Recreate,
    Down(DownOptions),
    Pull,
    Build,
}

impl ComposeOp {
    pub fn verb(&self) -> &'static str {
        match self {
            ComposeOp::Up | ComposeOp::Recreate => "up",
            ComposeOp::Down(_) => "down",
            ComposeOp::Pull => "pull",
            ComposeOp::Build => "build",
        }
    }
}

/// The project's `-p/-f/--project-directory` plus the engine: the context name when the
/// endpoint came from one, else its host.
pub fn compose_target(p: &Project, ep: &Endpoint) -> Target {
    let t = p.target();
    match &ep.context {
        Some(c) => t.docker_context(c),
        None => t.docker_host(&ep.host),
    }
}

/// `docker pull <image>` against the endpoint: `DOCKER_CONTEXT` if it came from a context,
/// else `DOCKER_HOST`; the other variable is removed so the user's shell env can't override.
pub fn pull_command(image: &str, ep: &Endpoint) -> tokio::process::Command {
    let mut c = tokio::process::Command::new("docker");
    c.args(["pull", image]);
    match &ep.context {
        Some(ctx) => {
            c.env("DOCKER_CONTEXT", ctx).env_remove("DOCKER_HOST");
        }
        None => {
            c.env("DOCKER_HOST", &ep.host).env_remove("DOCKER_CONTEXT");
        }
    }
    c.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    c
}

/// Run `docker pull`, streaming stdout and stderr lines into `outputs[output]`.
pub fn spawn_pull(image: String, ep: &Endpoint, output: usize, tx: UnboundedSender<AppMsg>) {
    use tokio::io::{AsyncBufReadExt, BufReader};
    let mut cmd = pull_command(&image, ep);
    tokio::spawn(async move {
        let _ = tx.send(AppMsg::Output(output, format!("$ docker pull {image}")));
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                let msg = if e.kind() == std::io::ErrorKind::NotFound {
                    "docker CLI not found on PATH".to_string()
                } else {
                    format!("docker pull: {e}")
                };
                let _ = tx.send(AppMsg::Status {
                    text: msg.clone(),
                    error: true,
                });
                let _ = tx.send(AppMsg::OutputDone(output, Err(msg)));
                return;
            }
        };
        let mut out = BufReader::new(child.stdout.take().expect("piped")).lines();
        let mut err = BufReader::new(child.stderr.take().expect("piped")).lines();
        let (mut out_open, mut err_open) = (true, true);
        while out_open || err_open {
            tokio::select! {
                l = out.next_line(), if out_open => match l {
                    Ok(Some(l)) => { let _ = tx.send(AppMsg::Output(output, l)); }
                    _ => out_open = false,
                },
                l = err.next_line(), if err_open => match l {
                    Ok(Some(l)) => { let _ = tx.send(AppMsg::Output(output, l)); }
                    _ => err_open = false,
                },
            }
        }
        let r = match child.wait().await {
            Ok(s) if s.success() => Ok(()),
            Ok(s) => Err(s
                .code()
                .map(|c| format!("exit code {c}"))
                .unwrap_or_else(|| "killed".into())),
            Err(e) => Err(e.to_string()),
        };
        let _ = tx.send(AppMsg::OutputDone(output, r));
    });
}

/// Run a Compose command, streaming its lines as `AppMsg::Output(output, _)`.
pub async fn run_compose(
    compose: &Compose,
    op: &ComposeOp,
    target: &Target,
    output: usize,
    tx: &UnboundedSender<AppMsg>,
) -> Result<(), String> {
    let rc = match op {
        ComposeOp::Up => compose.up(
            target,
            &UpOptions {
                detach: true,
                ..Default::default()
            },
        ),
        ComposeOp::Recreate => compose.up(
            target,
            &UpOptions {
                detach: true,
                force_recreate: true,
                ..Default::default()
            },
        ),
        ComposeOp::Down(o) => compose.down(target, o),
        ComposeOp::Pull => compose.pull(target, &PullOptions::default()),
        ComposeOp::Build => compose.build(target, &BuildOptions::default()),
    };
    let mut rc = rc.map_err(|e| e.to_string())?;
    let _ = tx.send(AppMsg::Output(output, format!("$ {}", rc.command_line())));
    while let Some(l) = rc.next_line().await {
        let _ = tx.send(AppMsg::Output(output, l.text));
    }
    rc.wait().await.map(|_| ()).map_err(|e| match e {
        d9s_compose::Error::Failed { code, .. } => match code {
            Some(c) => format!("exit code {c}"),
            None => "killed".to_string(),
        },
        other => other.to_string(),
    })
}

pub fn spawn_compose(
    compose: Compose,
    op: ComposeOp,
    target: Target,
    output: usize,
    tx: UnboundedSender<AppMsg>,
) {
    tokio::spawn(async move {
        let r = run_compose(&compose, &op, &target, output, &tx).await;
        let _ = tx.send(AppMsg::OutputDone(output, r));
    });
}

/// Run `a` against `docker`, reporting into output panel `output`: one line, then done.
pub fn spawn_action_to_output(
    docker: Docker,
    a: Action,
    output: usize,
    tx: UnboundedSender<AppMsg>,
) {
    tokio::spawn(async move {
        let ctx = ActionCtx { docker };
        let r = match run(&ctx, &a).await {
            Ok(msg) => {
                let _ = tx.send(AppMsg::Output(output, msg));
                Ok(())
            }
            Err(e) => {
                let _ = tx.send(AppMsg::Output(output, format!("{}: {e}", describe(&a))));
                Err(e.to_string())
            }
        };
        let _ = tx.send(AppMsg::OutputDone(output, r));
    });
}

#[derive(Debug, Clone, PartialEq)]
pub enum ActionResult {
    Done(String),
    Failed(String),
}

/// What actions need to run.
#[derive(Clone)]
pub struct ActionCtx {
    pub docker: Docker,
}

pub fn spawn_action(ctx: &ActionCtx, a: Action, tx: UnboundedSender<AppMsg>) {
    let ctx = ctx.clone();
    tokio::spawn(async move {
        let r = match run(&ctx, &a).await {
            Ok(msg) => ActionResult::Done(msg),
            Err(e) => ActionResult::Failed(format!("{}: {e}", describe(&a))),
        };
        let _ = tx.send(AppMsg::Action(r));
    });
}

fn describe(a: &Action) -> String {
    match a {
        Action::Restart(id) => format!("restart {}", short(id)),
        Action::StartStop(id) => format!("start/stop {}", short(id)),
        Action::PauseToggle(id) => format!("pause/unpause {}", short(id)),
        Action::RemoveContainer { id, .. } => format!("delete {}", short(id)),
        Action::ProjectRestart { name, .. } => format!("restart {name}"),
        Action::RemoveImage { reference, .. } => format!("delete image {reference}"),
        Action::RemoveVolume { name, .. } => format!("delete volume {name}"),
        Action::RemoveNetwork { name, .. } => format!("delete network {name}"),
        Action::Prune(_) => "prune".to_string(),
        Action::ProjectStart { name, .. } => format!("start {name}"),
        Action::ProjectStop { name, .. } => format!("stop {name}"),
    }
}

fn short(id: &str) -> &str {
    &id[..id.len().min(12)]
}

async fn container_state(d: &Docker, id: &str) -> anyhow::Result<(String, String)> {
    let c = d
        .inspect_container(
            id,
            None::<bollard::query_parameters::InspectContainerOptions>,
        )
        .await?;
    let name = c
        .name
        .unwrap_or_default()
        .trim_start_matches('/')
        .to_string();
    let state = c
        .state
        .and_then(|s| s.status)
        .map(|s| s.to_string())
        .unwrap_or_default();
    Ok((name, state))
}

async fn run(ctx: &ActionCtx, a: &Action) -> anyhow::Result<String> {
    let d = &ctx.docker;
    Ok(match a {
        Action::Restart(id) => {
            d.restart_container(id, None::<RestartContainerOptions>)
                .await?;
            format!("restarted {}", container_state(d, id).await?.0)
        }
        Action::StartStop(id) => {
            let (name, state) = container_state(d, id).await?;
            if state == "running" || state == "restarting" || state == "paused" {
                d.stop_container(id, None::<StopContainerOptions>).await?;
                format!("stopped {name}")
            } else {
                d.start_container(id, None::<bollard::query_parameters::StartContainerOptions>)
                    .await?;
                format!("started {name}")
            }
        }
        Action::PauseToggle(id) => {
            let (name, state) = container_state(d, id).await?;
            if state == "paused" {
                d.unpause_container(id).await?;
                format!("unpaused {name}")
            } else {
                d.pause_container(id).await?;
                format!("paused {name}")
            }
        }
        Action::RemoveContainer { id, force } => {
            let name = container_state(d, id)
                .await
                .map(|s| s.0)
                .unwrap_or_else(|_| short(id).to_string());
            let opts = RemoveContainerOptionsBuilder::new().force(*force).build();
            d.remove_container(id, Some(opts)).await?;
            format!("deleted {name}")
        }
        Action::RemoveImage { reference, force } => {
            let opts = bollard::query_parameters::RemoveImageOptionsBuilder::new()
                .force(*force)
                .build();
            d.remove_image(reference, Some(opts), None).await?;
            format!("deleted image {reference}")
        }
        Action::RemoveVolume { name, force } => {
            let opts = bollard::query_parameters::RemoveVolumeOptionsBuilder::new()
                .force(*force)
                .build();
            d.remove_volume(name, Some(opts)).await?;
            format!("deleted volume {name}")
        }
        Action::Prune(o) => {
            let mut total = 0;
            for step in prune_plan(o) {
                total += prune_step(d, &step)
                    .await
                    .map_err(|e| anyhow::anyhow!("{step:?}: {e}"))?;
            }
            format!(
                "pruned — freed {}",
                crate::ui::views::images::human_size(total as i64)
            )
        }
        Action::RemoveNetwork { id, name } => {
            d.remove_network(id).await?;
            format!("deleted network {name}")
        }
        Action::ProjectRestart { name, ids } => {
            each(ids, |id| async move {
                d.restart_container(&id, None::<RestartContainerOptions>)
                    .await
            })
            .await?;
            format!("restarted {name}")
        }
        Action::ProjectStart { name, ids } => {
            each(ids, |id| async move {
                d.start_container(
                    &id,
                    None::<bollard::query_parameters::StartContainerOptions>,
                )
                .await
            })
            .await?;
            format!("started {name}")
        }
        Action::ProjectStop { name, ids } => {
            each(ids, |id| async move {
                d.stop_container(&id, None::<StopContainerOptions>).await
            })
            .await?;
            format!("stopped {name}")
        }
    })
}

/// Run `f` for every id concurrently; report how many failed and the first error.
async fn each<F, Fut>(ids: &[String], f: F) -> anyhow::Result<()>
where
    F: Fn(String) -> Fut,
    Fut: std::future::Future<Output = Result<(), bollard::errors::Error>>,
{
    let results = futures::future::join_all(ids.iter().cloned().map(f)).await;
    let errors: Vec<_> = results.into_iter().filter_map(Result::err).collect();
    match errors.first() {
        None => Ok(()),
        Some(e) => anyhow::bail!("{} of {} failed: {e}", errors.len(), ids.len()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "needs a running Docker engine"]
    async fn restart_action_against_engine() {
        use crate::docker::endpoint::{ResolveInput, resolve};
        let name = "d9s-it-restart";
        let _ = std::process::Command::new("docker")
            .args(["rm", "-f", name])
            .output();
        let out = std::process::Command::new("docker")
            .args(["run", "-d", "--name", name, "alpine", "sleep", "300"])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let id = String::from_utf8(out.stdout).unwrap().trim().to_string();
        let args = <crate::cli::Args as clap::Parser>::parse_from(["d9s"]);
        let endpoint = resolve(&ResolveInput::from_process(&args)).unwrap();
        let ctx = ActionCtx {
            docker: crate::docker::connect::connect(&endpoint).unwrap(),
        };
        let msg = run(&ctx, &Action::Restart(id.clone())).await;
        let _ = std::process::Command::new("docker")
            .args(["rm", "-f", name])
            .output();
        assert_eq!(msg.unwrap(), format!("restarted {name}"));
    }
}

#[cfg(test)]
mod compose_tests {
    use super::*;
    use crate::docker::endpoint::{Endpoint, Source};
    use crate::store::compose::{Project, ProjectKey, ProjectStatus};
    use std::collections::BTreeSet;
    use std::path::PathBuf;

    fn project(name: &str) -> Project {
        Project {
            key: ProjectKey {
                endpoint: "x".into(),
                name: name.into(),
            },
            working_dir: PathBuf::from("/w"),
            config_files: vec![PathBuf::from("/w/compose.yaml")],
            services: BTreeSet::new(),
            container_ids: vec![],
            status: ProjectStatus::Down,
        }
    }

    fn ep(context: Option<&str>, host: &str) -> Endpoint {
        Endpoint {
            context: context.map(String::from),
            host: host.into(),
            tls: None,
            skip_tls_verify: false,
            source: Source::PlatformDefault,
        }
    }

    #[test]
    fn compose_target_uses_context_when_present_else_host() {
        let t = compose_target(&project("shop"), &ep(Some("colima"), "unix:///c.sock"));
        assert_eq!(t.env(), vec![("DOCKER_CONTEXT", "colima".to_string())]);
        let t = compose_target(&project("shop"), &ep(None, "tcp://1.2.3.4:2375"));
        assert_eq!(
            t.env(),
            vec![("DOCKER_HOST", "tcp://1.2.3.4:2375".to_string())]
        );
        let args: Vec<String> = t
            .global_args()
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            args,
            [
                "-p",
                "shop",
                "-f",
                "/w/compose.yaml",
                "--project-directory",
                "/w"
            ]
        );
    }

    #[tokio::test]
    #[ignore = "needs a running Docker engine with docker compose"]
    async fn up_down_real_project() {
        use crate::config::Config;
        use crate::docker::api::{BollardApi, DockerApi};
        use crate::docker::endpoint::{ResolveInput, resolve};
        use crate::store::StoreUpdate;
        use crate::ui::app::App;

        let dir = tempfile::tempdir().unwrap();
        let name = "d9s-it-compose";
        std::fs::write(
            dir.path().join("compose.yaml"),
            "services:\n  app:\n    image: alpine\n    command: sleep 300\n",
        )
        .unwrap();
        let out = std::process::Command::new("docker")
            .args(["compose", "-p", name, "up", "-d"])
            .current_dir(dir.path())
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );

        let args = <crate::cli::Args as clap::Parser>::parse_from(["d9s"]);
        let endpoint = resolve(&ResolveInput::from_process(&args)).unwrap();
        let api = BollardApi(crate::docker::connect::connect(&endpoint).unwrap());
        let mut app = App::new(&Config::default());
        app.engine.host = endpoint.host.clone();
        app.on_update(StoreUpdate::ReplaceContainers(
            api.list_containers().await.unwrap(),
        ));
        app.after_updates();
        let project = app
            .projects()
            .into_iter()
            .find(|p| p.key.name == name)
            .expect("project derived");
        assert!(matches!(
            project.status,
            ProjectStatus::Running {
                running: 1,
                total: 1
            }
        ));

        let compose = d9s_compose::Compose::detect().await.unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let down = ComposeOp::Down(d9s_compose::DownOptions {
            remove_orphans: true,
            ..Default::default()
        });
        let r = run_compose(
            &compose,
            &down,
            &compose_target(&project, &endpoint),
            0,
            &tx,
        )
        .await;
        let mut lines = vec![];
        while let Ok(m) = rx.try_recv() {
            lines.push(format!("{m:?}"));
        }
        assert_eq!(r, Ok(()), "{lines:#?}");

        app.on_update(StoreUpdate::ReplaceContainers(
            api.list_containers().await.unwrap(),
        ));
        app.after_updates();
        let p = app
            .projects()
            .into_iter()
            .find(|p| p.key.name == name)
            .expect("remembered");
        assert_eq!(p.status, ProjectStatus::Down);
    }
}
