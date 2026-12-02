use std::path::PathBuf;

use clap::Parser;

/// A fast, k9s-style terminal UI for Docker.
#[derive(Debug, Parser)]
#[command(name = "d9s", version, about)]
pub struct Args {
    /// Docker context to use for this session (does not change your Docker config)
    #[arg(long, conflicts_with = "host")]
    pub context: Option<String>,
    /// Docker host URL, e.g. unix:///var/run/docker.sock or tcp://1.2.3.4:2375
    #[arg(long)]
    pub host: Option<String>,
    /// Path to the d9s config file (default: ~/.config/d9s/config.toml)
    #[arg(long)]
    pub config: Option<PathBuf>,
    /// Write logs to this file
    #[arg(long)]
    pub log_file: Option<PathBuf>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[test]
    fn parses_context() {
        let a = Args::try_parse_from(["d9s", "--context", "colima"]).unwrap();
        assert_eq!(a.context.as_deref(), Some("colima"));
    }

    #[test]
    fn context_and_host_conflict() {
        assert!(Args::try_parse_from(["d9s", "--context", "a", "--host", "unix:///x"]).is_err());
    }

    #[test]
    fn no_args_ok() {
        let a = Args::try_parse_from(["d9s"]).unwrap();
        assert!(
            a.context.is_none() && a.host.is_none() && a.config.is_none() && a.log_file.is_none()
        );
    }
}
