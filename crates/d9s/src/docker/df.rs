//! `GET /system/df`, read directly: bollard 0.20's `SystemDataUsageResponse` only knows the
//! `*DiskUsage` keys, while Docker 29 sends the long-standing `Images`/`Volumes`/`BuildCache`
//! lists (plus `*Usage` totals), so bollard's `df()` comes back empty.

use std::time::Duration;

use serde::Deserialize;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::docker::endpoint::Endpoint;

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct DiskUsage {
    pub images: Vec<DfImage>,
    pub volumes: Vec<DfVolume>,
    pub build_cache: Vec<DfBuildCache>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct DfImage {
    pub id: String,
    pub size: i64,
    /// -1 when the engine didn't compute it.
    pub shared_size: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct DfVolume {
    pub name: String,
    pub usage_data: Option<DfVolumeUsage>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct DfVolumeUsage {
    /// -1 when unknown.
    pub size: i64,
    pub ref_count: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct DfBuildCache {
    pub size: i64,
    pub in_use: bool,
    pub shared: bool,
}

/// Fetch disk usage over a plain unix socket or tcp connection. `None` for TLS, npipe, ssh or
/// any failure: the prune preview then shows counts without sizes.
pub async fn fetch(ep: &Endpoint) -> Option<DiskUsage> {
    let fut = async {
        if let Some(path) = ep.host.strip_prefix("unix://") {
            #[cfg(unix)]
            {
                let s = tokio::net::UnixStream::connect(path).await.ok()?;
                return get_df(s).await;
            }
            #[cfg(not(unix))]
            {
                let _ = path;
                return None;
            }
        }
        let addr = ep
            .host
            .strip_prefix("tcp://")
            .or_else(|| ep.host.strip_prefix("http://"))?;
        if ep.tls.is_some() {
            return None;
        }
        let s = tokio::net::TcpStream::connect(addr).await.ok()?;
        get_df(s).await
    };
    // df walks every volume; it can be slow on big machines.
    tokio::time::timeout(Duration::from_secs(60), fut)
        .await
        .ok()
        .flatten()
}

async fn get_df<S: AsyncRead + AsyncWrite + Unpin>(mut s: S) -> Option<DiskUsage> {
    // HTTP/1.0: the body is not chunked and ends when the connection closes.
    s.write_all(b"GET /system/df HTTP/1.0\r\nHost: docker\r\n\r\n")
        .await
        .ok()?;
    let mut buf = Vec::new();
    s.read_to_end(&mut buf).await.ok()?;
    parse_response(&buf)
}

pub fn parse_response(raw: &[u8]) -> Option<DiskUsage> {
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = std::str::from_utf8(&raw[..split]).ok()?;
    if !head
        .split_whitespace()
        .nth(1)
        .is_some_and(|code| code == "200")
    {
        tracing::warn!("system/df: {}", head.lines().next().unwrap_or(""));
        return None;
    }
    serde_json::from_slice(&raw[split + 4..])
        .map_err(|e| tracing::warn!("system/df: {e}"))
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_http_response() {
        let raw = b"HTTP/1.0 200 OK\r\nContent-Type: application/json\r\n\r\n{\"Images\":[{\"Id\":\"x\",\"Size\":5,\"SharedSize\":-1}]}";
        assert_eq!(parse_response(raw).unwrap().images[0].size, 5);
        assert!(parse_response(b"HTTP/1.0 500 Internal\r\n\r\n{}").is_none());
    }

    #[tokio::test]
    #[ignore = "needs a running Docker engine"]
    async fn fetches_df_from_real_engine() {
        use crate::docker::endpoint::{ResolveInput, resolve};
        let args = <crate::cli::Args as clap::Parser>::parse_from(["d9s"]);
        let ep = resolve(&ResolveInput::from_process(&args)).unwrap();
        let d = fetch(&ep).await.expect("df");
        assert!(!d.images.is_empty());
    }
}
