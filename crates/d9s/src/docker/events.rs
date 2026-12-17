//! Streams one container's events: what the daemon still holds in memory, then live ones.

use std::collections::HashMap;

use bollard::Docker;
use bollard::models::{EventMessage, EventMessageTypeEnum};
use bollard::query_parameters::EventsOptionsBuilder;
use futures::StreamExt;
use tokio::sync::mpsc::UnboundedSender;
use tokio_util::sync::CancellationToken;

use crate::ui::app::AppMsg;
use crate::ui::views::events::ContainerEvent;

/// The fields the events section uses; `None` for anything but a container event.
pub fn from_message(m: EventMessage) -> Option<ContainerEvent> {
    if m.typ? != EventMessageTypeEnum::CONTAINER {
        return None;
    }
    let mut attrs = m.actor.and_then(|a| a.attributes).unwrap_or_default();
    Some(ContainerEvent {
        time: m.time.unwrap_or_default(),
        action: m.action.unwrap_or_default(),
        exit_code: attrs.get("exitCode").and_then(|c| c.parse().ok()),
        signal: attrs.remove("signal"),
        image: attrs.remove("image"),
        old_name: attrs.remove("oldName"),
    })
}

/// What to send for one stream item: an event, an error (also when the stream ends, so the
/// page can say it is no longer live), or nothing for a non-container event.
fn stream_item(
    item: Option<Result<EventMessage, bollard::errors::Error>>,
) -> Option<Result<ContainerEvent, String>> {
    match item {
        Some(Ok(m)) => from_message(m).map(Ok),
        Some(Err(e)) => Some(Err(e.to_string())),
        None => Some(Err("event stream ended".into())),
    }
}

/// Send `AppMsg::ContainerEvent(generation, _)` for each event of container `id` until `cancel`.
///
/// `since=0` without `until` makes the daemon replay its in-memory buffer (its last 256 events
/// for the whole host), then keep streaming.
pub fn spawn_container_events(
    docker: &Docker,
    id: String,
    generation: u64,
    tx: UnboundedSender<AppMsg>,
    cancel: CancellationToken,
) {
    let docker = docker.clone();
    tokio::spawn(async move {
        let filters = HashMap::from([
            ("type", vec!["container"]),
            ("container", vec![id.as_str()]),
        ]);
        let opts = EventsOptionsBuilder::new()
            .since("0")
            .filters(&filters)
            .build();
        let mut stream = docker.events(Some(opts));
        loop {
            let item = tokio::select! {
                _ = cancel.cancelled() => return,
                i = stream.next() => i,
            };
            let Some(msg) = stream_item(item) else {
                continue;
            };
            let failed = msg.is_err();
            if tx.send(AppMsg::ContainerEvent(generation, msg)).is_err() || failed {
                return;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use bollard::models::{EventActor, EventMessageTypeEnum};

    use super::*;

    fn msg(typ: EventMessageTypeEnum, action: &str, attrs: &[(&str, &str)]) -> EventMessage {
        EventMessage {
            typ: Some(typ),
            action: Some(action.into()),
            actor: Some(EventActor {
                id: Some("c1".into()),
                attributes: Some(
                    attrs
                        .iter()
                        .map(|(k, v)| (k.to_string(), v.to_string()))
                        .collect::<HashMap<_, _>>(),
                ),
            }),
            time: Some(7),
            ..Default::default()
        }
    }

    #[test]
    fn from_message_maps_fields() {
        let e = from_message(msg(
            EventMessageTypeEnum::CONTAINER,
            "die",
            &[("exitCode", "137"), ("image", "alpine")],
        ))
        .unwrap();
        assert_eq!(e.time, 7);
        assert_eq!(e.action, "die");
        assert_eq!(e.exit_code, Some(137));
        assert_eq!(e.image.as_deref(), Some("alpine"));
    }

    #[test]
    fn from_message_maps_kill_and_rename() {
        let k = from_message(msg(
            EventMessageTypeEnum::CONTAINER,
            "kill",
            &[("signal", "15")],
        ))
        .unwrap();
        assert_eq!(k.signal.as_deref(), Some("15"));
        let r = from_message(msg(
            EventMessageTypeEnum::CONTAINER,
            "rename",
            &[("oldName", "/a")],
        ))
        .unwrap();
        assert_eq!(r.old_name.as_deref(), Some("/a"));
    }

    #[test]
    fn stream_end_is_reported() {
        assert_eq!(
            stream_item(None),
            Some(Err("event stream ended".to_string()))
        );
    }

    #[test]
    fn from_message_skips_non_container() {
        assert_eq!(
            from_message(msg(EventMessageTypeEnum::NETWORK, "connect", &[])),
            None
        );
    }

    fn docker_cli(args: &[&str]) -> String {
        let out = std::process::Command::new("docker")
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "docker {args:?}: {out:?}");
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    async fn next_action(
        rx: &mut tokio::sync::mpsc::UnboundedReceiver<AppMsg>,
        want: &str,
    ) -> bool {
        let wait = async {
            while let Some(m) = rx.recv().await {
                if let AppMsg::ContainerEvent(1, Ok(e)) = m
                    && e.action == want
                {
                    return true;
                }
            }
            false
        };
        tokio::time::timeout(std::time::Duration::from_secs(5), wait)
            .await
            .unwrap_or(false)
    }

    #[tokio::test]
    #[ignore = "needs a running Docker engine"]
    async fn stream_replays_buffer_then_live() {
        use crate::docker::endpoint::{ResolveInput, resolve};
        let name = "d9s-events-test";
        let _ = std::process::Command::new("docker")
            .args(["rm", "-f", name])
            .output();
        let id = docker_cli(&[
            "run",
            "-d",
            "--label",
            "d9s-evtest=1",
            "--name",
            name,
            "alpine",
            "sleep",
            "1000",
        ]);
        docker_cli(&["stop", "-t", "1", name]);

        let args = <crate::cli::Args as clap::Parser>::parse_from(["d9s"]);
        let ep = resolve(&ResolveInput::from_process(&args)).unwrap();
        let docker = crate::docker::connect::connect(&ep).unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let cancel = CancellationToken::new();
        spawn_container_events(&docker, id, 1, tx, cancel.clone());

        let replayed = next_action(&mut rx, "create").await && next_action(&mut rx, "die").await;
        docker_cli(&["start", name]);
        let live = next_action(&mut rx, "start").await;
        cancel.cancel();
        docker_cli(&["rm", "-f", name]);
        assert!(replayed, "buffered create/die not replayed");
        assert!(live, "live start not received");
    }
}
