//! Actions dispatched from the UI and run in background tasks.

use bollard::Docker;
use bollard::query_parameters::{
    RemoveContainerOptionsBuilder, RestartContainerOptions, StopContainerOptions,
};
use tokio::sync::mpsc::UnboundedSender;

use crate::docker::endpoint::Endpoint;
use crate::ui::app::AppMsg;

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Restart(String),
    StartStop(String),
    PauseToggle(String),
    RemoveContainer { id: String, force: bool },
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
    pub endpoint: Endpoint,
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
    })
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
            endpoint,
        };
        let msg = run(&ctx, &Action::Restart(id.clone())).await;
        let _ = std::process::Command::new("docker")
            .args(["rm", "-f", name])
            .output();
        assert_eq!(msg.unwrap(), format!("restarted {name}"));
    }
}
