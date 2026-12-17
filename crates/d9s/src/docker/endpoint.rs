//! Resolve the Docker endpoint the way the `docker` CLI does. Read-only: never writes Docker config.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::cli::Args;

#[cfg(unix)]
pub const PLATFORM_DEFAULT: &str = "unix:///var/run/docker.sock";
#[cfg(windows)]
pub const PLATFORM_DEFAULT: &str = "npipe:////./pipe/docker_engine";

pub struct ResolveInput {
    pub flag_host: Option<String>,
    pub flag_context: Option<String>,
    pub env: HashMap<String, String>,
    pub home: PathBuf,
}

impl ResolveInput {
    pub fn from_process(args: &Args) -> Self {
        let keys = [
            "DOCKER_HOST",
            "DOCKER_CONTEXT",
            "DOCKER_CONFIG",
            "DOCKER_TLS",
            "DOCKER_TLS_VERIFY",
            "DOCKER_CERT_PATH",
        ];
        Self {
            flag_host: args.host.clone(),
            flag_context: args.context.clone(),
            env: keys
                .iter()
                .filter_map(|k| {
                    std::env::var(k)
                        .ok()
                        .filter(|v| !v.is_empty())
                        .map(|v| (k.to_string(), v))
                })
                .collect(),
            home: dirs::home_dir().unwrap_or_default(),
        }
    }

    fn var(&self, k: &str) -> Option<&str> {
        self.env
            .get(k)
            .map(String::as_str)
            .filter(|v| !v.is_empty())
    }

    fn docker_dir(&self) -> PathBuf {
        self.var("DOCKER_CONFIG")
            .map(PathBuf::from)
            .unwrap_or_else(|| self.home.join(".docker"))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Source {
    HostFlag,
    ContextFlag,
    DockerHostEnv,
    DockerContextEnv,
    ConfigFile(PathBuf),
    PlatformDefault,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TlsFiles {
    pub ca: PathBuf,
    pub cert: PathBuf,
    pub key: PathBuf,
}

impl TlsFiles {
    fn in_dir(d: &Path) -> Self {
        Self {
            ca: d.join("ca.pem"),
            cert: d.join("cert.pem"),
            key: d.join("key.pem"),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Endpoint {
    pub context: Option<String>,
    pub host: String,
    pub tls: Option<TlsFiles>,
    pub skip_tls_verify: bool,
    pub source: Source,
}

impl Endpoint {
    /// e.g. "context `colima` from ~/.docker/config.json → unix:///…/docker.sock"
    pub fn describe(&self) -> String {
        let from = match &self.source {
            Source::HostFlag => "--host".to_string(),
            Source::ContextFlag => "--context".to_string(),
            Source::DockerHostEnv => "DOCKER_HOST".to_string(),
            Source::DockerContextEnv => "DOCKER_CONTEXT".to_string(),
            Source::ConfigFile(p) => p.display().to_string(),
            Source::PlatformDefault => "platform default".to_string(),
        };
        match &self.context {
            Some(c) => format!("context `{c}` from {from} → {}", self.host),
            None => format!("{from} → {}", self.host),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ContextInfo {
    pub name: String,
    pub host: String,
    pub description: String,
    pub current: bool,
    pub unsupported_reason: Option<String>,
}

impl ContextInfo {
    pub fn supported(&self) -> bool {
        self.unsupported_reason.is_none()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ResolveError {
    #[error("docker context `{0}` not found")]
    UnknownContext(String),
    #[error("cannot read {path}: {msg}")]
    Read { path: PathBuf, msg: String },
}

pub fn context_hash(name: &str) -> String {
    hex::encode(Sha256::digest(name.as_bytes()))
}

#[derive(Deserialize)]
struct DockerConfig {
    #[serde(rename = "currentContext", default)]
    current_context: Option<String>,
}

#[derive(Deserialize)]
struct Meta {
    #[serde(rename = "Name")]
    name: String,
    #[serde(rename = "Metadata", default)]
    metadata: Option<MetaData>,
    #[serde(rename = "Endpoints", default)]
    endpoints: HashMap<String, MetaEndpoint>,
}

#[derive(Deserialize, Default)]
struct MetaData {
    #[serde(rename = "Description", default)]
    description: Option<String>,
}

#[derive(Deserialize)]
struct MetaEndpoint {
    #[serde(rename = "Host", default)]
    host: Option<String>,
    #[serde(rename = "SkipTLSVerify", default)]
    skip_tls_verify: bool,
}

fn read_current_context(input: &ResolveInput) -> Result<Option<String>, ResolveError> {
    let path = input.docker_dir().join("config.json");
    match std::fs::read_to_string(&path) {
        Ok(t) => {
            let c: DockerConfig = serde_json::from_str(&t).map_err(|e| ResolveError::Read {
                path,
                msg: e.to_string(),
            })?;
            Ok(c.current_context.filter(|c| !c.is_empty()))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(ResolveError::Read {
            path,
            msg: e.to_string(),
        }),
    }
}

fn read_meta(path: &Path) -> Option<Meta> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

/// Like the docker CLI: `DOCKER_TLS_VERIFY` means verified TLS, `DOCKER_TLS` alone means TLS
/// without verification. Either way the connection is TLS, never plaintext.
fn host_endpoint(input: &ResolveInput, host: &str, source: Source) -> Endpoint {
    let verify = input.var("DOCKER_TLS_VERIFY").is_some();
    let tls = (verify || input.var("DOCKER_TLS").is_some()).then(|| {
        let dir = input
            .var("DOCKER_CERT_PATH")
            .map(PathBuf::from)
            .unwrap_or_else(|| input.home.join(".docker"));
        TlsFiles::in_dir(&dir)
    });
    Endpoint {
        context: None,
        host: host.to_string(),
        skip_tls_verify: tls.is_some() && !verify,
        tls,
        source,
    }
}

fn default_endpoint(input: &ResolveInput, source: Source) -> Endpoint {
    match input.var("DOCKER_HOST") {
        Some(h) => Endpoint {
            context: Some("default".into()),
            ..host_endpoint(input, h, source)
        },
        None => Endpoint {
            context: Some("default".into()),
            host: PLATFORM_DEFAULT.into(),
            tls: None,
            skip_tls_verify: false,
            source,
        },
    }
}

fn context_endpoint(
    input: &ResolveInput,
    name: &str,
    source: Source,
) -> Result<Endpoint, ResolveError> {
    if name == "default" {
        return Ok(default_endpoint(input, source));
    }
    let dir = input.docker_dir();
    let h = context_hash(name);
    let meta = read_meta(&dir.join("contexts/meta").join(&h).join("meta.json"))
        .ok_or_else(|| ResolveError::UnknownContext(name.to_string()))?;
    let ep = meta
        .endpoints
        .get("docker")
        .ok_or_else(|| ResolveError::UnknownContext(name.to_string()))?;
    let tls_dir = dir.join("contexts/tls").join(&h).join("docker");
    let files = TlsFiles::in_dir(&tls_dir);
    // Like the docker CLI: any TLS material, or SkipTLSVerify, makes this a TLS context.
    let has_material = [&files.ca, &files.cert, &files.key]
        .iter()
        .any(|f| f.exists());
    Ok(Endpoint {
        context: Some(name.to_string()),
        host: ep.host.clone().unwrap_or_else(|| PLATFORM_DEFAULT.into()),
        tls: (has_material || ep.skip_tls_verify).then_some(files),
        skip_tls_verify: ep.skip_tls_verify,
        source,
    })
}

/// Resolve in docker CLI order: --host, --context, DOCKER_HOST, DOCKER_CONTEXT, currentContext, platform default.
pub fn resolve(input: &ResolveInput) -> Result<Endpoint, ResolveError> {
    if let Some(h) = &input.flag_host {
        return Ok(host_endpoint(input, h, Source::HostFlag));
    }
    if let Some(c) = &input.flag_context {
        return context_endpoint(input, c, Source::ContextFlag);
    }
    if let Some(h) = input.var("DOCKER_HOST") {
        return Ok(host_endpoint(input, h, Source::DockerHostEnv));
    }
    if let Some(c) = input.var("DOCKER_CONTEXT") {
        return context_endpoint(input, c, Source::DockerContextEnv);
    }
    if let Some(c) = read_current_context(input)? {
        let path = input.docker_dir().join("config.json");
        return context_endpoint(input, &c, Source::ConfigFile(path));
    }
    Ok(default_endpoint(input, Source::PlatformDefault))
}

/// Resolve a context chosen in the `:ctx` view (session only).
pub fn resolve_named(input: &ResolveInput, name: &str) -> Result<Endpoint, ResolveError> {
    context_endpoint(input, name, Source::ContextFlag)
}

/// Why d9s can't use `host` at all, whatever its TLS setup; `None` if the scheme is usable.
pub(crate) fn unsupported_reason(host: &str) -> Option<String> {
    host.starts_with("ssh://")
        .then(|| "ssh contexts are not supported in this version".to_string())
}

/// All contexts, sorted by name, always including `default`.
pub fn list_contexts(input: &ResolveInput) -> Result<Vec<ContextInfo>, ResolveError> {
    let current = if input.var("DOCKER_HOST").is_some() {
        "default".to_string()
    } else if let Some(c) = input.var("DOCKER_CONTEXT") {
        c.to_string()
    } else {
        read_current_context(input)?.unwrap_or_else(|| "default".into())
    };
    let d = default_endpoint(input, Source::PlatformDefault);
    let mut out = vec![ContextInfo {
        name: "default".into(),
        unsupported_reason: unsupported_reason(&d.host),
        host: d.host,
        description: "Current DOCKER_HOST based configuration".into(),
        current: current == "default",
    }];
    if let Ok(entries) = std::fs::read_dir(input.docker_dir().join("contexts/meta")) {
        for e in entries.flatten() {
            let Some(m) = read_meta(&e.path().join("meta.json")) else {
                continue;
            };
            let Some(host) = m.endpoints.get("docker").and_then(|ep| ep.host.clone()) else {
                continue;
            };
            out.push(ContextInfo {
                current: current == m.name,
                description: m.metadata.and_then(|md| md.description).unwrap_or_default(),
                unsupported_reason: unsupported_reason(&host),
                name: m.name,
                host,
            });
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::path::Path;

    fn write_ctx(docker: &Path, name: &str, host: &str, tls: bool) {
        let h = context_hash(name);
        let meta = docker.join("contexts/meta").join(&h);
        std::fs::create_dir_all(&meta).unwrap();
        std::fs::write(
            meta.join("meta.json"),
            format!(r#"{{"Name":"{name}","Metadata":{{"Description":"{name} desc"}},"Endpoints":{{"docker":{{"Host":"{host}","SkipTLSVerify":false}}}}}}"#),
        )
        .unwrap();
        if tls {
            let t = docker.join("contexts/tls").join(&h).join("docker");
            std::fs::create_dir_all(&t).unwrap();
            for f in ["ca.pem", "cert.pem", "key.pem"] {
                std::fs::write(t.join(f), "x").unwrap();
            }
        }
    }

    fn home(current: Option<&str>) -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        let docker = d.path().join(".docker");
        std::fs::create_dir_all(&docker).unwrap();
        if let Some(c) = current {
            std::fs::write(
                docker.join("config.json"),
                format!(r#"{{"credsStore":"desktop","currentContext":"{c}"}}"#),
            )
            .unwrap();
        }
        write_ctx(
            &docker,
            "colima",
            "unix:///Users/u/.colima/default/docker.sock",
            false,
        );
        write_ctx(&docker, "remote", "tcp://10.0.0.5:2376", true);
        write_ctx(&docker, "sshbox", "ssh://me@box", false);
        d
    }

    fn input(h: &tempfile::TempDir, env: &[(&str, &str)]) -> ResolveInput {
        ResolveInput {
            flag_host: None,
            flag_context: None,
            env: env
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect::<HashMap<_, _>>(),
            home: h.path().to_path_buf(),
        }
    }

    #[test]
    fn resolves_current_context_colima() {
        let h = home(Some("colima"));
        let e = resolve(&input(&h, &[])).unwrap();
        assert_eq!(e.host, "unix:///Users/u/.colima/default/docker.sock");
        assert_eq!(e.context.as_deref(), Some("colima"));
        assert!(matches!(e.source, Source::ConfigFile(_)));
    }

    #[test]
    fn docker_host_env_beats_config() {
        let h = home(Some("colima"));
        let e = resolve(&input(&h, &[("DOCKER_HOST", "tcp://1.2.3.4:2375")])).unwrap();
        assert_eq!(
            (e.host.as_str(), e.source.clone(), e.context.clone()),
            ("tcp://1.2.3.4:2375", Source::DockerHostEnv, None)
        );
    }

    #[test]
    fn docker_context_env_beats_config() {
        let h = home(Some("default"));
        let e = resolve(&input(&h, &[("DOCKER_CONTEXT", "colima")])).unwrap();
        assert_eq!(e.source, Source::DockerContextEnv);
        assert_eq!(e.context.as_deref(), Some("colima"));
    }

    #[test]
    fn context_flag_beats_env() {
        let h = home(None);
        let mut i = input(&h, &[("DOCKER_HOST", "tcp://1.2.3.4:2375")]);
        i.flag_context = Some("colima".into());
        let e = resolve(&i).unwrap();
        assert_eq!(e.source, Source::ContextFlag);
        assert!(e.host.contains("colima"));
    }

    #[test]
    fn host_flag_beats_everything() {
        let h = home(Some("colima"));
        let mut i = input(&h, &[("DOCKER_HOST", "tcp://1.2.3.4:2375")]);
        i.flag_host = Some("unix:///x.sock".into());
        i.flag_context = None;
        let e = resolve(&i).unwrap();
        assert_eq!(
            (e.host.as_str(), e.source),
            ("unix:///x.sock", Source::HostFlag)
        );
    }

    #[cfg(unix)]
    #[test]
    fn default_context_uses_platform_default() {
        let h = home(Some("default"));
        let e = resolve(&input(&h, &[])).unwrap();
        assert_eq!(e.host, "unix:///var/run/docker.sock");
        let h = home(None);
        assert_eq!(
            resolve(&input(&h, &[])).unwrap().source,
            Source::PlatformDefault
        );
    }

    #[test]
    fn docker_config_env_overrides_home() {
        let h = home(None);
        let alt = tempfile::tempdir().unwrap();
        std::fs::write(
            alt.path().join("config.json"),
            r#"{"currentContext":"colima"}"#,
        )
        .unwrap();
        write_ctx(alt.path(), "colima", "unix:///alt.sock", false);
        let e = resolve(&input(
            &h,
            &[("DOCKER_CONFIG", alt.path().to_str().unwrap())],
        ))
        .unwrap();
        assert_eq!(e.host, "unix:///alt.sock");
    }

    #[test]
    fn tls_files_detected() {
        let h = home(Some("remote"));
        let e = resolve(&input(&h, &[])).unwrap();
        let tls = e.tls.expect("tls");
        assert!(
            tls.ca.ends_with("ca.pem")
                && tls.cert.ends_with("cert.pem")
                && tls.key.ends_with("key.pem")
        );
    }

    #[test]
    fn docker_host_with_tls_verify_uses_cert_path() {
        let h = home(None);
        let e = resolve(&input(
            &h,
            &[
                ("DOCKER_HOST", "tcp://h:2376"),
                ("DOCKER_TLS_VERIFY", "1"),
                ("DOCKER_CERT_PATH", "/certs"),
            ],
        ))
        .unwrap();
        assert_eq!(e.tls.unwrap().ca, std::path::PathBuf::from("/certs/ca.pem"));
    }

    /// A `tcp://` context with the given TLS files and `SkipTLSVerify` flag, resolved by name.
    fn tls_ctx(files: &[&str], skip: bool) -> Endpoint {
        let h = home(None);
        let docker = h.path().join(".docker");
        let hash = context_hash("tlsctx");
        let meta = docker.join("contexts/meta").join(&hash);
        std::fs::create_dir_all(&meta).unwrap();
        std::fs::write(
            meta.join("meta.json"),
            format!(r#"{{"Name":"tlsctx","Endpoints":{{"docker":{{"Host":"tcp://10.0.0.9:2376","SkipTLSVerify":{skip}}}}}}}"#),
        )
        .unwrap();
        if !files.is_empty() {
            let t = docker.join("contexts/tls").join(&hash).join("docker");
            std::fs::create_dir_all(&t).unwrap();
            for f in files {
                std::fs::write(t.join(f), "x").unwrap();
            }
        }
        resolve_named(&input(&h, &[]), "tlsctx").unwrap()
    }

    /// Like the docker CLI, any TLS material makes the context a TLS context, not only ca.pem.
    #[test]
    fn context_with_client_cert_but_no_ca_is_tls() {
        let e = tls_ctx(&["cert.pem", "key.pem"], false);
        assert!(
            e.tls.is_some(),
            "TLS material must not resolve to plaintext"
        );
        assert!(!e.skip_tls_verify);
    }

    #[test]
    fn context_with_skip_tls_verify_and_no_files_is_tls() {
        let e = tls_ctx(&[], true);
        assert!(
            e.tls.is_some(),
            "SkipTLSVerify must not resolve to plaintext"
        );
        assert!(e.skip_tls_verify);
    }

    #[test]
    fn context_without_tls_material_is_plain() {
        let e = tls_ctx(&[], false);
        assert_eq!(e.tls, None);
    }

    /// `DOCKER_TLS` means TLS without verification in the docker CLI.
    #[test]
    fn docker_tls_env_enables_tls_without_verify() {
        let h = home(None);
        let e = resolve(&input(
            &h,
            &[
                ("DOCKER_HOST", "tcp://h:2376"),
                ("DOCKER_TLS", "1"),
                ("DOCKER_CERT_PATH", "/certs"),
            ],
        ))
        .unwrap();
        assert_eq!(e.tls.unwrap().ca, std::path::PathBuf::from("/certs/ca.pem"));
        assert!(e.skip_tls_verify);
    }

    #[test]
    fn docker_tls_verify_wins_over_docker_tls() {
        let h = home(None);
        let e = resolve(&input(
            &h,
            &[
                ("DOCKER_HOST", "tcp://h:2376"),
                ("DOCKER_TLS", "1"),
                ("DOCKER_TLS_VERIFY", "1"),
            ],
        ))
        .unwrap();
        assert!(e.tls.is_some());
        assert!(!e.skip_tls_verify);
    }

    #[test]
    fn ssh_context_marked_unsupported() {
        let h = home(Some("colima"));
        let all = list_contexts(&input(&h, &[])).unwrap();
        let s = all.iter().find(|c| c.name == "sshbox").unwrap();
        assert!(!s.supported());
        assert_eq!(
            s.unsupported_reason.as_deref(),
            Some("ssh contexts are not supported in this version")
        );
    }

    #[test]
    fn list_contexts_marks_current_and_includes_default() {
        let h = home(Some("colima"));
        let all = list_contexts(&input(&h, &[])).unwrap();
        let names: Vec<_> = all.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["colima", "default", "remote", "sshbox"]);
        assert!(all.iter().find(|c| c.name == "colima").unwrap().current);
        assert_eq!(all.iter().filter(|c| c.current).count(), 1);
    }

    #[test]
    fn unknown_context_errors() {
        let h = home(None);
        let e = resolve_named(&input(&h, &[]), "nope").unwrap_err();
        assert!(e.to_string().contains("nope"));
    }

    #[test]
    fn describe_mentions_source_and_host() {
        let h = home(Some("colima"));
        let d = resolve(&input(&h, &[])).unwrap().describe();
        assert!(
            d.contains("context `colima`")
                && d.contains("config.json")
                && d.contains("unix:///Users/u/.colima/default/docker.sock"),
            "{d}"
        );
    }
}
