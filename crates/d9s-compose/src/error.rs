/// Errors returned by this crate.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Neither `docker compose` nor `docker-compose` could be run.
    #[error("docker compose not found on PATH")]
    NotFound,
    /// A Compose version this crate does not support (Compose v1).
    #[error("docker compose {version} is not supported (need Compose v2 or newer)")]
    Unsupported {
        /// The version string reported by the CLI.
        version: String,
    },
    /// The command could not be started.
    #[error("failed to run `{command}`: {source}")]
    Spawn {
        /// The command line that was attempted.
        command: String,
        /// The underlying I/O error.
        source: std::io::Error,
    },
    /// The command exited unsuccessfully.
    #[error("`{command}` failed ({}):\n{}", fmt_code(*.code), last_lines(.stderr_tail, 20))]
    Failed {
        /// The command line that was run.
        command: String,
        /// The exit code, if the process exited normally.
        code: Option<i32>,
        /// The last lines written to stderr.
        stderr_tail: String,
    },
    /// The command's JSON output could not be parsed.
    #[error("could not parse output of `{command}`: {source}")]
    Parse {
        /// The command line that was run.
        command: String,
        /// The JSON error.
        source: serde_json::Error,
    },
}

fn fmt_code(code: Option<i32>) -> String {
    match code {
        Some(c) => format!("exit code {c}"),
        None => "killed by signal".to_string(),
    }
}

pub(crate) fn last_lines(s: &str, n: usize) -> String {
    let lines: Vec<&str> = s.lines().collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_display_has_tail() {
        let stderr: Vec<String> = (1..=30).map(|i| format!("line{i}")).collect();
        let e = Error::Failed {
            command: "docker compose up".into(),
            code: Some(1),
            stderr_tail: stderr.join("\n"),
        };
        let msg = e.to_string();
        assert!(msg.contains("docker compose up"));
        assert!(msg.contains("exit code 1"));
        assert!(msg.contains("line30") && msg.contains("line11"));
        assert!(!msg.contains("line10\n") && !msg.contains("line1\n"));
    }
}
