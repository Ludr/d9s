//! Keeps the store current: initial load, then Docker events, a periodic resync, and reconnects.

use std::time::Duration;

use futures::StreamExt;
use tokio::sync::mpsc::UnboundedSender;
use tokio_util::sync::CancellationToken;

use crate::docker::api::DockerApi;
use crate::store::{ConnState, DockerEvent, Kind, StoreUpdate};

#[derive(Clone, Copy, Debug)]
pub struct WatcherConfig {
    pub resync: Duration,
    pub retry: Duration,
}

impl Default for WatcherConfig {
    fn default() -> Self {
        Self {
            resync: Duration::from_secs(30),
            retry: Duration::from_secs(2),
        }
    }
}

type Tx = UnboundedSender<StoreUpdate>;

pub async fn run_watcher<A: DockerApi>(
    api: A,
    tx: Tx,
    cfg: WatcherConfig,
    cancel: CancellationToken,
) {
    loop {
        if cancel.is_cancelled() || tx.is_closed() {
            return;
        }
        let _ = tx.send(StoreUpdate::Conn(ConnState::Connecting));
        let error = tokio::select! {
            _ = cancel.cancelled() => return,
            e = session(&api, &tx, cfg) => e,
        };
        tracing::warn!("docker connection lost: {error}");
        let _ = tx.send(StoreUpdate::Conn(ConnState::Disconnected { error }));
        tokio::select! {
            _ = cancel.cancelled() => return,
            _ = tokio::time::sleep(cfg.retry) => {}
        }
    }
}

/// One connected session; returns the error that ended it.
async fn session<A: DockerApi>(api: &A, tx: &Tx, cfg: WatcherConfig) -> String {
    let mut events = api.events();
    if let Err(e) = load_all(api, tx).await {
        return e.to_string();
    }
    let _ = tx.send(StoreUpdate::Conn(ConnState::Connected));
    let mut tick = tokio::time::interval_at(tokio::time::Instant::now() + cfg.resync, cfg.resync);
    loop {
        tokio::select! {
            _ = tick.tick() => {
                if let Err(e) = load_all(api, tx).await {
                    return e.to_string();
                }
            }
            ev = events.next() => match ev {
                Some(Ok(ev)) => {
                    if let Err(e) = handle_event(api, tx, ev).await {
                        return e.to_string();
                    }
                }
                Some(Err(e)) => return e.to_string(),
                None => return "event stream ended".to_string(),
            },
        }
    }
}

async fn load_all<A: DockerApi>(api: &A, tx: &Tx) -> anyhow::Result<()> {
    let (c, i, v, n) = tokio::join!(
        api.list_containers(),
        api.list_images(),
        api.list_volumes(),
        api.list_networks()
    );
    let (c, i, v, n) = (c?, i?, v?, n?);
    let _ = tx.send(StoreUpdate::ReplaceContainers(c));
    let _ = tx.send(StoreUpdate::ReplaceImages(i));
    let _ = tx.send(StoreUpdate::ReplaceVolumes(v));
    let _ = tx.send(StoreUpdate::ReplaceNetworks(n));
    Ok(())
}

async fn handle_event<A: DockerApi>(api: &A, tx: &Tx, ev: DockerEvent) -> anyhow::Result<()> {
    match ev.kind {
        // exec_create/exec_start/exec_die don't change the container row (and the shell probe creates many).
        Kind::Container if ev.action.starts_with("exec_") => {}
        Kind::Container => {
            let u = match api.container(&ev.id).await? {
                Some(row) => StoreUpdate::UpsertContainer(row),
                None => StoreUpdate::RemoveContainer(ev.id),
            };
            let _ = tx.send(u);
        }
        Kind::Image => {
            let _ = tx.send(StoreUpdate::ReplaceImages(api.list_images().await?));
        }
        Kind::Volume => {
            let _ = tx.send(StoreUpdate::ReplaceVolumes(api.list_volumes().await?));
        }
        Kind::Network => {
            let _ = tx.send(StoreUpdate::ReplaceNetworks(api.list_networks().await?));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{ContainerRow, DockerEvent, ImageRow, Kind, NetworkRow, VolumeRow};
    use anyhow::Result;
    use futures::StreamExt;
    use futures::stream::BoxStream;
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};
    use tokio::sync::mpsc;

    type EvTx = mpsc::UnboundedSender<Result<DockerEvent>>;

    #[derive(Default)]
    struct State {
        containers: Vec<ContainerRow>,
        streams: VecDeque<mpsc::UnboundedReceiver<Result<DockerEvent>>>,
        list_calls: usize,
        volume_calls: usize,
    }

    #[derive(Clone, Default)]
    struct FakeApi(Arc<Mutex<State>>);

    impl FakeApi {
        fn new_stream(&self) -> EvTx {
            let (tx, rx) = mpsc::unbounded_channel();
            self.0.lock().unwrap().streams.push_back(rx);
            tx
        }
        fn set(&self, v: Vec<ContainerRow>) {
            self.0.lock().unwrap().containers = v;
        }
    }

    impl DockerApi for FakeApi {
        async fn list_containers(&self) -> Result<Vec<ContainerRow>> {
            let mut s = self.0.lock().unwrap();
            s.list_calls += 1;
            Ok(s.containers.clone())
        }
        async fn container(&self, id: &str) -> Result<Option<ContainerRow>> {
            Ok(self
                .0
                .lock()
                .unwrap()
                .containers
                .iter()
                .find(|c| c.id == id)
                .cloned())
        }
        async fn list_images(&self) -> Result<Vec<ImageRow>> {
            Ok(vec![])
        }
        async fn list_volumes(&self) -> Result<Vec<VolumeRow>> {
            self.0.lock().unwrap().volume_calls += 1;
            Ok(vec![])
        }
        async fn list_networks(&self) -> Result<Vec<NetworkRow>> {
            Ok(vec![])
        }
        fn events(&self) -> BoxStream<'static, Result<DockerEvent>> {
            match self.0.lock().unwrap().streams.pop_front() {
                Some(rx) => tokio_stream_from(rx),
                None => futures::stream::pending().boxed(),
            }
        }
    }

    fn tokio_stream_from(
        mut rx: mpsc::UnboundedReceiver<Result<DockerEvent>>,
    ) -> BoxStream<'static, Result<DockerEvent>> {
        futures::stream::poll_fn(move |cx| rx.poll_recv(cx)).boxed()
    }

    fn c(id: &str, state: &str) -> ContainerRow {
        ContainerRow {
            id: id.into(),
            name: id.into(),
            state: state.into(),
            ..Default::default()
        }
    }

    fn ev(kind: Kind, action: &str, id: &str) -> Result<DockerEvent> {
        Ok(DockerEvent {
            kind,
            action: action.into(),
            id: id.into(),
        })
    }

    struct Harness {
        api: FakeApi,
        rx: mpsc::UnboundedReceiver<StoreUpdate>,
        cancel: CancellationToken,
        handle: tokio::task::JoinHandle<()>,
    }

    fn start(api: FakeApi) -> Harness {
        let (tx, rx) = mpsc::unbounded_channel();
        let cancel = CancellationToken::new();
        let cfg = WatcherConfig {
            resync: Duration::from_secs(30),
            retry: Duration::from_secs(2),
        };
        let handle = tokio::spawn(run_watcher(api.clone(), tx, cfg, cancel.clone()));
        Harness {
            api,
            rx,
            cancel,
            handle,
        }
    }

    /// Receive updates until one matches `f`; returns everything seen.
    async fn until(
        rx: &mut mpsc::UnboundedReceiver<StoreUpdate>,
        f: impl Fn(&StoreUpdate) -> bool,
    ) -> Vec<StoreUpdate> {
        let mut seen = Vec::new();
        loop {
            let u = tokio::time::timeout(Duration::from_secs(120), rx.recv())
                .await
                .expect("timed out")
                .expect("closed");
            let hit = f(&u);
            seen.push(u);
            if hit {
                return seen;
            }
        }
    }

    fn connected(u: &StoreUpdate) -> bool {
        matches!(u, StoreUpdate::Conn(ConnState::Connected))
    }

    #[tokio::test(start_paused = true)]
    async fn initial_load_sends_replace_and_connected() {
        let api = FakeApi::default();
        api.set(vec![c("a", "running")]);
        let _ev = api.new_stream();
        let mut h = start(api);
        let seen = until(&mut h.rx, connected).await;
        assert!(matches!(seen[0], StoreUpdate::Conn(ConnState::Connecting)));
        assert!(
            seen.iter()
                .any(|u| matches!(u, StoreUpdate::ReplaceContainers(v) if v.len() == 1))
        );
        assert!(
            seen.iter()
                .any(|u| matches!(u, StoreUpdate::ReplaceImages(_)))
        );
        assert!(
            seen.iter()
                .any(|u| matches!(u, StoreUpdate::ReplaceVolumes(_)))
        );
        assert!(
            seen.iter()
                .any(|u| matches!(u, StoreUpdate::ReplaceNetworks(_)))
        );
    }

    #[tokio::test(start_paused = true)]
    async fn start_event_upserts_one_container() {
        let api = FakeApi::default();
        api.set(vec![c("a", "exited")]);
        let ev_tx = api.new_stream();
        let mut h = start(api);
        until(&mut h.rx, connected).await;
        h.api.set(vec![c("a", "running")]);
        ev_tx.send(ev(Kind::Container, "start", "a")).unwrap();
        let seen = until(&mut h.rx, |u| matches!(u, StoreUpdate::UpsertContainer(_))).await;
        assert!(
            matches!(seen.last(), Some(StoreUpdate::UpsertContainer(r)) if r.state == "running")
        );
    }

    #[tokio::test(start_paused = true)]
    async fn destroy_event_removes_when_fetch_returns_none() {
        let api = FakeApi::default();
        api.set(vec![c("a", "exited")]);
        let ev_tx = api.new_stream();
        let mut h = start(api);
        until(&mut h.rx, connected).await;
        h.api.set(vec![]);
        ev_tx.send(ev(Kind::Container, "destroy", "a")).unwrap();
        let seen = until(&mut h.rx, |u| matches!(u, StoreUpdate::RemoveContainer(_))).await;
        assert!(matches!(seen.last(), Some(StoreUpdate::RemoveContainer(id)) if id == "a"));
    }

    #[tokio::test(start_paused = true)]
    async fn exec_events_are_ignored() {
        let api = FakeApi::default();
        api.set(vec![c("a", "running")]);
        let ev_tx = api.new_stream();
        let mut h = start(api);
        until(&mut h.rx, connected).await;
        ev_tx
            .send(ev(Kind::Container, "exec_start: sh", "a"))
            .unwrap();
        ev_tx.send(ev(Kind::Volume, "create", "v1")).unwrap();
        let seen = until(&mut h.rx, |u| matches!(u, StoreUpdate::ReplaceVolumes(_))).await;
        assert!(
            !seen
                .iter()
                .any(|u| matches!(u, StoreUpdate::UpsertContainer(_)))
        );
    }

    #[tokio::test(start_paused = true)]
    async fn volume_event_relists_volumes() {
        let api = FakeApi::default();
        let ev_tx = api.new_stream();
        let mut h = start(api);
        until(&mut h.rx, connected).await;
        ev_tx.send(ev(Kind::Volume, "create", "v1")).unwrap();
        until(&mut h.rx, |u| matches!(u, StoreUpdate::ReplaceVolumes(_))).await;
        assert_eq!(h.api.0.lock().unwrap().volume_calls, 2);
    }

    #[tokio::test(start_paused = true)]
    async fn stream_end_reports_disconnected_then_reconnects_and_resyncs() {
        let api = FakeApi::default();
        let ev_tx = api.new_stream();
        let _ev2 = api.new_stream();
        let mut h = start(api);
        until(&mut h.rx, connected).await;
        drop(ev_tx);
        let seen = until(&mut h.rx, connected).await;
        assert!(
            matches!(seen[0], StoreUpdate::Conn(ConnState::Disconnected { .. })),
            "{:?}",
            seen[0]
        );
        assert!(
            seen.iter()
                .any(|u| matches!(u, StoreUpdate::Conn(ConnState::Connecting)))
        );
        assert!(
            seen.iter()
                .any(|u| matches!(u, StoreUpdate::ReplaceContainers(_)))
        );
        assert_eq!(h.api.0.lock().unwrap().list_calls, 2);
    }

    #[tokio::test(start_paused = true)]
    async fn resync_tick_reloads() {
        let api = FakeApi::default();
        let _ev = api.new_stream();
        let mut h = start(api);
        until(&mut h.rx, connected).await;
        tokio::time::advance(Duration::from_secs(31)).await;
        until(&mut h.rx, |u| {
            matches!(u, StoreUpdate::ReplaceContainers(_))
        })
        .await;
        assert_eq!(h.api.0.lock().unwrap().list_calls, 2);
    }

    #[tokio::test(start_paused = true)]
    async fn cancel_stops_loop() {
        let api = FakeApi::default();
        let _ev = api.new_stream();
        let mut h = start(api);
        until(&mut h.rx, connected).await;
        h.cancel.cancel();
        tokio::time::timeout(Duration::from_secs(5), h.handle)
            .await
            .unwrap()
            .unwrap();
    }
}
