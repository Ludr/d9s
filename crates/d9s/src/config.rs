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
    /// Bulk mode: projects run at once for down, forget, restart and start/stop.
    pub bulk_limit_stop: usize,
    /// Bulk mode: projects run at once for up, recreate, pull and build.
    pub bulk_limit_start: usize,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            shell: LINUX_SHELLS.iter().map(|s| s.to_string()).collect(),
            default_view: "containers".into(),
            log_tail: 1000,
            resync_seconds: 30,
            bulk_limit_stop: 64,
            bulk_limit_start: 64,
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
    #[error("invalid config {path}: {message}")]
    Invalid { path: PathBuf, message: String },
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
        Ok(text) => {
            let c: Config = toml::from_str(&text).map_err(|source| ConfigError::Parse {
                path: path.clone(),
                source,
            })?;
            for (name, v) in [
                ("bulk_limit_stop", c.bulk_limit_stop),
                ("bulk_limit_start", c.bulk_limit_start),
            ] {
                if v == 0 {
                    return Err(ConfigError::Invalid {
                        path,
                        message: format!("{name} must be at least 1"),
                    });
                }
            }
            Ok(c)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
        Err(source) => Err(ConfigError::Read { path, source }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bulk_limits_default_to_64_and_can_be_set() {
        assert_eq!(
            (
                Config::default().bulk_limit_stop,
                Config::default().bulk_limit_start
            ),
            (64, 64)
        );
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("c.toml");
        std::fs::write(&p, "bulk_limit_stop = 10\nbulk_limit_start = 3\n").unwrap();
        let c = load(Some(&p)).unwrap();
        assert_eq!((c.bulk_limit_stop, c.bulk_limit_start), (10, 3));
    }

    #[test]
    fn bulk_limit_zero_is_rejected() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("c.toml");
        std::fs::write(&p, "bulk_limit_start = 0\n").unwrap();
        let e = load(Some(&p)).unwrap_err().to_string();
        assert!(
            e.contains("bulk_limit_start") && e.contains("at least 1"),
            "{e}"
        );
    }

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
