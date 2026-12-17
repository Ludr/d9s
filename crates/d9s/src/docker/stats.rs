//! Live CPU/memory for the containers that are on screen.

use std::collections::HashMap;

use bollard::Docker;
use bollard::models::ContainerStatsResponse;
use bollard::query_parameters::StatsOptionsBuilder;
use futures::StreamExt;
use tokio::sync::mpsc::UnboundedSender;
use tokio_util::sync::CancellationToken;

use crate::store::{StatsSample, StoreUpdate};

/// `(cpu_delta / system_delta) * online_cpus * 100`, like `docker stats`; 0 when a delta is ≤ 0
/// (the first sample has no previous reading).
pub fn cpu_percent(cur: &ContainerStatsResponse) -> f64 {
    let total = |c: &Option<bollard::models::ContainerCpuStats>| {
        c.as_ref()
            .and_then(|c| c.cpu_usage.as_ref())
            .and_then(|u| u.total_usage)
    };
    let system = |c: &Option<bollard::models::ContainerCpuStats>| {
        c.as_ref().and_then(|c| c.system_cpu_usage)
    };
    let (Some(t), Some(pt), Some(s), Some(ps)) = (
        total(&cur.cpu_stats),
        total(&cur.precpu_stats),
        system(&cur.cpu_stats),
        system(&cur.precpu_stats),
    ) else {
        return 0.0;
    };
    let cpu_delta = t as f64 - pt as f64;
    let sys_delta = s as f64 - ps as f64;
    if cpu_delta <= 0.0 || sys_delta <= 0.0 {
        return 0.0;
    }
    let cpus = cur
        .cpu_stats
        .as_ref()
        .and_then(|c| c.online_cpus)
        .filter(|n| *n > 0)
        .or_else(|| {
            cur.cpu_stats
                .as_ref()
                .and_then(|c| c.cpu_usage.as_ref())
                .and_then(|u| u.percpu_usage.as_ref())
                .map(|v| v.len() as u32)
        })
        .unwrap_or(1);
    cpu_delta / sys_delta * cpus as f64 * 100.0
}

/// Memory as `docker stats` shows it: usage minus page cache
/// (`inactive_file` on cgroup v2, `cache` on v1).
pub fn mem_used(cur: &ContainerStatsResponse) -> u64 {
    let Some(m) = &cur.memory_stats else { return 0 };
    let usage = m.usage.unwrap_or(0);
    let cache = m
        .stats
        .as_ref()
        .and_then(|s| s.get("inactive_file").or_else(|| s.get("cache")).copied())
        .unwrap_or(0);
    usage.saturating_sub(cache)
}

/// One stats stream per visible running container, at most `MAX_STREAMS`.
pub struct StatsManager {
    parent: CancellationToken,
    streams: HashMap<String, CancellationToken>,
    /// The last requested set, to make repeated calls no-ops.
    last: Vec<String>,
    /// Streams that ended on their own are restarted no sooner than this.
    retry_after: HashMap<String, tokio::time::Instant>,
}

impl StatsManager {
    pub const MAX_STREAMS: usize = 30;
    const RETRY: std::time::Duration = std::time::Duration::from_secs(2);

    /// Streams are children of `parent` (the session), so a context switch stops them.
    pub fn new(parent: CancellationToken) -> Self {
        Self {
            parent,
            streams: HashMap::new(),
            last: Vec::new(),
            retry_after: HashMap::new(),
        }
    }

    /// Start streams for newly visible ids (up to `MAX_STREAMS`) and cancel the rest.
    pub fn set_visible(
        &mut self,
        docker: &Docker,
        running_visible: &[String],
        tx: &UnboundedSender<StoreUpdate>,
    ) {
        // A stream that ended on its own cancelled its token: forget it and retry later.
        let now = tokio::time::Instant::now();
        let before = self.streams.len();
        self.streams.retain(|id, tok| {
            let dead = tok.is_cancelled() && !self.parent.is_cancelled();
            if dead {
                self.retry_after.insert(id.clone(), now + Self::RETRY);
            }
            !dead
        });
        let retries = self.retry_after.len();
        self.retry_after.retain(|_, t| *t > now);
        let changed = self.streams.len() != before || self.retry_after.len() != retries;
        if self.last == running_visible && !changed {
            return;
        }
        self.last = running_visible.to_vec();
        let want: Vec<&String> = running_visible.iter().take(Self::MAX_STREAMS).collect();
        self.streams.retain(|id, tok| {
            let keep = want.contains(&id);
            if !keep {
                tok.cancel();
            }
            keep
        });
        for id in want {
            if self.streams.contains_key(id) || self.retry_after.contains_key(id) {
                continue;
            }
            let tok = self.parent.child_token();
            self.streams.insert(id.clone(), tok.clone());
            spawn_stream(docker.clone(), id.clone(), tx.clone(), tok);
        }
    }

    #[cfg(test)]
    pub fn active(&self) -> Vec<String> {
        let mut v: Vec<String> = self.streams.keys().cloned().collect();
        v.sort();
        v
    }

    #[cfg(test)]
    pub fn token(&self, id: &str) -> Option<CancellationToken> {
        self.streams.get(id).cloned()
    }
}

fn spawn_stream(
    docker: Docker,
    id: String,
    tx: UnboundedSender<StoreUpdate>,
    cancel: CancellationToken,
) {
    tokio::spawn(async move {
        let opts = StatsOptionsBuilder::new().stream(true).build();
        let mut stream = docker.stats(&id, Some(opts));
        // Ending on its own (not cancelled): the last sample is stale, and the manager may retry.
        let ended = |tx: &UnboundedSender<StoreUpdate>| {
            cancel.cancel();
            let _ = tx.send(StoreUpdate::StatsGone(id.clone()));
        };
        loop {
            let item = tokio::select! {
                _ = cancel.cancelled() => return,
                i = stream.next() => i,
            };
            match item {
                Some(Ok(s)) => {
                    let sample = StatsSample {
                        cpu_percent: cpu_percent(&s),
                        mem_bytes: mem_used(&s),
                        mem_limit: s.memory_stats.as_ref().and_then(|m| m.limit).unwrap_or(0),
                    };
                    if tx.send(StoreUpdate::Stats(id.clone(), sample)).is_err() {
                        return;
                    }
                }
                Some(Err(e)) => {
                    tracing::debug!("stats {id}: {e}");
                    return ended(&tx);
                }
                None => return ended(&tx),
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use bollard::models::ContainerStatsResponse;

    fn sample(json: &str) -> ContainerStatsResponse {
        serde_json::from_str(json).unwrap()
    }

    /// cpu delta 200, system delta 1600, 2 cpus → 200/1600*2*100 = 25%.
    const V2: &str = r#"{
        "cpu_stats": {"cpu_usage": {"total_usage": 1200}, "system_cpu_usage": 11600, "online_cpus": 2},
        "precpu_stats": {"cpu_usage": {"total_usage": 1000}, "system_cpu_usage": 10000, "online_cpus": 2},
        "memory_stats": {"usage": 100000000, "limit": 2000000000, "stats": {"inactive_file": 30000000, "anon": 1}}
    }"#;

    #[test]
    fn cpu_percent_formula() {
        assert!((cpu_percent(&sample(V2)) - 25.0).abs() < 0.01);
    }

    #[test]
    fn cpu_zero_on_first_sample() {
        let s = sample(
            r#"{
            "cpu_stats": {"cpu_usage": {"total_usage": 1200}, "system_cpu_usage": 11600, "online_cpus": 2},
            "precpu_stats": {"cpu_usage": {}}
        }"#,
        );
        assert_eq!(cpu_percent(&s), 0.0);
        assert_eq!(cpu_percent(&sample("{}")), 0.0);
    }

    #[test]
    fn mem_uses_inactive_file_cgroup_v2() {
        assert_eq!(mem_used(&sample(V2)), 70_000_000);
    }

    #[test]
    fn mem_uses_cache_cgroup_v1() {
        let s = sample(r#"{"memory_stats": {"usage": 50000000, "stats": {"cache": 20000000}}}"#);
        assert_eq!(mem_used(&s), 30_000_000);
        let s = sample(r#"{"memory_stats": {"usage": 5000}}"#);
        assert_eq!(mem_used(&s), 5000);
    }

    fn dead_docker() -> bollard::Docker {
        bollard::Docker::connect_with_http("http://127.0.0.1:1", 1, bollard::API_DEFAULT_VERSION)
            .unwrap()
    }

    fn ids(n: usize) -> Vec<String> {
        (0..n).map(|i| format!("c{i}")).collect()
    }

    #[tokio::test]
    async fn ended_stream_clears_its_sample_and_is_retried_later() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut m = StatsManager::new(tokio_util::sync::CancellationToken::new());
        m.set_visible(&dead_docker(), &ids(1), &tx);
        let gone = tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv()).await;
        assert!(
            matches!(gone, Ok(Some(StoreUpdate::StatsGone(ref id))) if id == "c0"),
            "{gone:?}"
        );
        // same visible set: the dead stream is dropped, but not restarted at once
        m.set_visible(&dead_docker(), &ids(1), &tx);
        assert!(m.active().is_empty());
        m.retry_after
            .insert("c0".into(), tokio::time::Instant::now());
        m.set_visible(&dead_docker(), &ids(1), &tx);
        assert_eq!(m.active(), ids(1), "retried after the backoff");
    }

    #[tokio::test]
    async fn set_visible_caps_at_30() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut m = StatsManager::new(tokio_util::sync::CancellationToken::new());
        m.set_visible(&dead_docker(), &ids(50), &tx);
        assert_eq!(m.active().len(), StatsManager::MAX_STREAMS);
        assert_eq!(StatsManager::MAX_STREAMS, 30);
        assert!(m.active().contains(&"c0".to_string()) && !m.active().contains(&"c30".to_string()));
    }

    #[tokio::test]
    async fn set_visible_cancels_scrolled_out() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut m = StatsManager::new(tokio_util::sync::CancellationToken::new());
        m.set_visible(&dead_docker(), &ids(10), &tx);
        let old = m.token("c0").unwrap();
        let kept = m.token("c5").unwrap();
        m.set_visible(&dead_docker(), &ids(10)[5..], &tx);
        assert!(old.is_cancelled());
        assert!(!kept.is_cancelled());
        assert_eq!(m.active().len(), 5);
        // unchanged set: no-op (same tokens)
        m.set_visible(&dead_docker(), &ids(10)[5..], &tx);
        assert!(!m.token("c5").unwrap().is_cancelled());
    }

    #[tokio::test]
    async fn parent_cancel_stops_all() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let parent = tokio_util::sync::CancellationToken::new();
        let mut m = StatsManager::new(parent.clone());
        m.set_visible(&dead_docker(), &ids(3), &tx);
        parent.cancel();
        assert!(m.token("c1").unwrap().is_cancelled());
    }
}
