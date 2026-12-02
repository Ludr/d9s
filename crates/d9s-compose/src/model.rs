use std::collections::BTreeMap;

use serde::Deserialize;

/// One project from `docker compose ls --all --format json`.
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct ProjectSummary {
    /// Project name.
    #[serde(rename = "Name")]
    pub name: String,
    /// Status summary, e.g. `running(2)`.
    #[serde(rename = "Status", default)]
    pub status: String,
    /// Comma-separated compose file paths.
    #[serde(rename = "ConfigFiles", default)]
    pub config_files: String,
}

/// One container from `docker compose ps --all --format json`.
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct ServiceContainer {
    /// Container id.
    #[serde(rename = "ID")]
    pub id: String,
    /// Container name.
    #[serde(rename = "Name", default)]
    pub name: String,
    /// Compose service name.
    #[serde(rename = "Service", default)]
    pub service: String,
    /// Container state, e.g. `running` or `exited`.
    #[serde(rename = "State", default)]
    pub state: String,
    /// Health status, empty if the service has no healthcheck.
    #[serde(rename = "Health", default)]
    pub health: String,
    /// Exit code of a stopped container.
    #[serde(rename = "ExitCode", default)]
    pub exit_code: i64,
    /// Compose project name.
    #[serde(rename = "Project", default)]
    pub project: String,
}

/// The resolved model from `docker compose config --format json` (a typed subset).
#[derive(Debug, Clone, Deserialize)]
pub struct ComposeConfig {
    /// Project name.
    #[serde(default)]
    pub name: Option<String>,
    /// Services, keyed by name, with their full resolved definition.
    #[serde(default)]
    pub services: BTreeMap<String, serde_json::Value>,
}

/// Parse `ps --format json` output: newline-delimited objects (newer Compose)
/// or a single JSON array (older v2).
pub(crate) fn parse_ps(stdout: &str) -> Result<Vec<ServiceContainer>, serde_json::Error> {
    let t = stdout.trim();
    if t.is_empty() {
        return Ok(Vec::new());
    }
    if t.starts_with('[') {
        return serde_json::from_str(t);
    }
    t.lines()
        .filter(|l| !l.trim().is_empty())
        .map(serde_json::from_str)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const NDJSON: &str = include_str!("../tests/fixtures/ps-ndjson.txt");
    const ARRAY: &str = include_str!("../tests/fixtures/ps-array.json");

    #[test]
    fn parse_ps_ndjson() {
        let v = parse_ps(NDJSON).unwrap();
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].service, "web");
        assert_eq!(v[1].health, "healthy");
    }

    #[test]
    fn parse_ps_array() {
        assert_eq!(parse_ps(ARRAY).unwrap(), parse_ps(NDJSON).unwrap());
    }

    #[test]
    fn parse_ps_empty() {
        assert!(parse_ps("").unwrap().is_empty());
        assert!(parse_ps("[]\n").unwrap().is_empty());
    }

    #[test]
    fn ls_parses() {
        let v: Vec<ProjectSummary> =
            serde_json::from_str(include_str!("../tests/fixtures/ls.json")).unwrap();
        assert_eq!(v[0].name, "shop");
        assert_eq!(
            v[1].config_files,
            "/p/blog/compose.yaml,/p/blog/compose.override.yaml"
        );
    }

    #[test]
    fn config_services() {
        let c: ComposeConfig =
            serde_json::from_str(include_str!("../tests/fixtures/config.json")).unwrap();
        assert_eq!(c.name.as_deref(), Some("shop"));
        assert_eq!(c.services.keys().collect::<Vec<_>>(), ["db", "web"]);
    }
}
