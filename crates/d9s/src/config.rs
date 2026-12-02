use std::path::{Path, PathBuf};

use serde::Deserialize;

pub const LINUX_SHELLS: [&str; 5] = ["bash", "zsh", "ash", "sh", "/busybox/sh"];

/// d9s settings from `~/.config/d9s/config.toml`.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Shells to try for `s`, in order.
    pub shell: Vec<String>,
    /// View shown at startup.
    pub default_view: String,
    /// Log lines loaded when opening logs.
    pub log_tail: usize,
    /// Full resync interval.
    pub resync_seconds: u64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            shell: LINUX_SHELLS.iter().map(|s| s.to_string()).collect(),
            default_view: "containers".into(),
            log_tail: 1000,
            resync_seconds: 30,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("cannot read {path}: {source}")]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("invalid config {path}: {source}")]
    Parse {
        path: PathBuf,
        source: toml::de::Error,
    },
}

/// `$XDG_CONFIG_HOME/d9s/config.toml`, defaulting to `~/.config/d9s/config.toml` (also on macOS).
pub fn default_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|h| h.join(".config")))?;
    Some(base.join("d9s").join("config.toml"))
}

/// Load the config; a missing file yields the defaults.
pub fn load(path: Option<&Path>) -> Result<Config, ConfigError> {
    let Some(path) = path.map(Path::to_path_buf).or_else(default_path) else {
        return Ok(Config::default());
    };
    match std::fs::read_to_string(&path) {
        Ok(text) => toml::from_str(&text).map_err(|source| ConfigError::Parse { path, source }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
        Err(source) => Err(ConfigError::Read { path, source }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_missing_file_is_default() {
        let d = tempfile::tempdir().unwrap();
        let c = load(Some(&d.path().join("nope.toml"))).unwrap();
        assert_eq!(c, Config::default());
        assert_eq!(c.shell, ["bash", "zsh", "ash", "sh", "/busybox/sh"]);
        assert_eq!(
            (c.default_view.as_str(), c.log_tail, c.resync_seconds),
            ("containers", 1000, 30)
        );
    }

    #[test]
    fn config_partial_toml_fills_defaults() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("c.toml");
        std::fs::write(&p, "log_tail = 50\n").unwrap();
        let c = load(Some(&p)).unwrap();
        assert_eq!(c.log_tail, 50);
        assert_eq!(c.shell, Config::default().shell);
    }

    #[test]
    fn config_invalid_toml_errors() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("c.toml");
        std::fs::write(&p, "log_tail = \"x\"\n").unwrap();
        assert!(load(Some(&p)).is_err());
    }
}
