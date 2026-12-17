//! Loads detail screens: inspect + summary for containers, images, volumes and networks.

use std::collections::HashMap;

use bollard::Docker;
use bollard::errors::Error as BErr;
use bollard::query_parameters::{InspectContainerOptions, InspectNetworkOptions};

use super::api::BollardApi;

use crate::ui::app::{DetailKey, DetailResult};
use crate::ui::views::container_detail::{Summary, summarize};
use crate::ui::views::containers::{human_bytes, humanize_age};
use crate::ui::views::images::short_id;

fn not_found(e: &BErr) -> bool {
    matches!(
        e,
        BErr::DockerResponseServerError {
            status_code: 404,
            ..
        }
    )
}

fn pretty<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_string_pretty(v).unwrap_or_default()
}

pub async fn load(docker: &Docker, key: &DetailKey) -> DetailResult {
    let r = match key {
        DetailKey::Container(id) => docker
            .inspect_container(id, None::<InspectContainerOptions>)
            .await
            .map(|c| DetailResult::Loaded {
                summary: summarize(&c),
                raw: pretty(&c),
            }),
        DetailKey::Image(id) => image(docker, id).await,
        DetailKey::Volume(name) => volume(docker, name).await,
        DetailKey::Network(id) => network(docker, id).await,
    };
    match r {
        Ok(d) => d,
        Err(e) if not_found(&e) => DetailResult::Gone,
        Err(e) => DetailResult::Failed(e.to_string()),
    }
}

/// (name, state) of the containers matching one list filter; empty if the list fails.
async fn users(docker: &Docker, filter: &str, value: &str) -> Vec<(String, String)> {
    BollardApi(docker.clone())
        .containers(HashMap::from([(filter, vec![value])]))
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|c| (c.name, c.state))
        .collect()
}

async fn image(docker: &Docker, id: &str) -> Result<DetailResult, BErr> {
    let (i, hist, used_by) = tokio::join!(
        docker.inspect_image(id),
        docker.image_history(id),
        users(docker, "ancestor", id)
    );
    let (i, hist) = (i?, hist.unwrap_or_default());
    let mut s = Summary::default();
    let now = crate::ui::app::unix_now();
    s.section(
        "General",
        vec![
            ("id".into(), short_id(i.id.as_deref().unwrap_or_default())),
            (
                "tags".into(),
                i.repo_tags.clone().unwrap_or_default().join(", "),
            ),
            (
                "size".into(),
                human_bytes(i.size.unwrap_or_default().max(0) as u64),
            ),
            ("created".into(), i.created.clone().unwrap_or_default()),
            (
                "platform".into(),
                format!(
                    "{}/{}",
                    i.os.clone().unwrap_or_default(),
                    i.architecture.clone().unwrap_or_default()
                ),
            ),
        ],
    );
    s.section(
        "Layers",
        hist.iter()
            .map(|h| {
                let by = h
                    .created_by
                    .trim_start_matches("/bin/sh -c ")
                    .trim_start_matches("#(nop) ")
                    .to_string();
                (
                    format!(
                        "{:>9} {:>4}",
                        human_bytes(h.size.max(0) as u64),
                        humanize_age(now - h.created)
                    ),
                    by,
                )
            })
            .collect(),
    );
    s.section("Used by", used_by);
    Ok(DetailResult::Loaded {
        summary: s,
        raw: pretty(&i),
    })
}

async fn volume(docker: &Docker, name: &str) -> Result<DetailResult, BErr> {
    let (v, used_by) = tokio::join!(docker.inspect_volume(name), users(docker, "volume", name));
    let v = v?;
    let mut s = Summary::default();
    s.section(
        "General",
        vec![
            ("name".into(), v.name.clone()),
            ("driver".into(), v.driver.clone()),
            ("mountpoint".into(), v.mountpoint.clone()),
            ("created".into(), v.created_at.clone().unwrap_or_default()),
        ],
    );
    let mut labels: Vec<(String, String)> = v.labels.clone().into_iter().collect();
    labels.sort();
    s.section("Labels", labels);
    s.section("Used by", used_by);
    Ok(DetailResult::Loaded {
        summary: s,
        raw: pretty(&v),
    })
}

async fn network(docker: &Docker, id: &str) -> Result<DetailResult, BErr> {
    let n = docker
        .inspect_network(id, None::<InspectNetworkOptions>)
        .await?;
    let cfg = n
        .ipam
        .as_ref()
        .and_then(|i| i.config.as_ref())
        .and_then(|c| c.first());
    let mut s = Summary::default();
    s.section(
        "General",
        vec![
            ("name".into(), n.name.clone().unwrap_or_default()),
            ("driver".into(), n.driver.clone().unwrap_or_default()),
            ("scope".into(), n.scope.clone().unwrap_or_default()),
            (
                "subnet".into(),
                cfg.and_then(|c| c.subnet.clone()).unwrap_or_default(),
            ),
            (
                "gateway".into(),
                cfg.and_then(|c| c.gateway.clone()).unwrap_or_default(),
            ),
            (
                "internal".into(),
                n.internal.unwrap_or_default().to_string(),
            ),
        ],
    );
    let mut conns: Vec<(String, String)> = n
        .containers
        .iter()
        .flat_map(|m| m.values())
        .map(|c| {
            (
                c.name.clone().unwrap_or_default(),
                c.ipv4_address.clone().unwrap_or_default(),
            )
        })
        .collect();
    conns.sort();
    s.section("Connected containers", conns);
    Ok(DetailResult::Loaded {
        summary: s,
        raw: pretty(&n),
    })
}
