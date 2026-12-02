use std::ffi::OsString;

use serde::de::DeserializeOwned;

use crate::error::last_lines;
use crate::model::parse_ps;
use crate::{Compose, ComposeConfig, Error, ProjectSummary, ServiceContainer, Target};

impl Compose {
    /// List projects (`ls --all --format json`).
    pub async fn ls(&self, target: &Target) -> Result<Vec<ProjectSummary>, Error> {
        let (cmd, out) = self
            .query(target, "ls", &["--all", "--format", "json"])
            .await?;
        parse_json(&cmd, &out)
    }

    /// List the project's containers (`ps --all --format json`).
    pub async fn ps(&self, target: &Target) -> Result<Vec<ServiceContainer>, Error> {
        let (cmd, out) = self
            .query(target, "ps", &["--all", "--format", "json"])
            .await?;
        parse_ps(&out).map_err(|source| Error::Parse {
            command: cmd,
            source,
        })
    }

    /// Resolve the project's configuration (`config --format json`).
    pub async fn config(&self, target: &Target) -> Result<ComposeConfig, Error> {
        let (cmd, out) = self.query(target, "config", &["--format", "json"]).await?;
        parse_json(&cmd, &out)
    }

    async fn query(
        &self,
        target: &Target,
        sub: &str,
        args: &[&str],
    ) -> Result<(String, String), Error> {
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        let command = self.display(target, &[], sub, &args);
        let out = self
            .command(target, &[], sub, &args)
            .output()
            .await
            .map_err(|source| Error::Spawn {
                command: command.clone(),
                source,
            })?;
        if !out.status.success() {
            return Err(Error::Failed {
                command,
                code: out.status.code(),
                stderr_tail: last_lines(&String::from_utf8_lossy(&out.stderr), 20),
            });
        }
        Ok((command, String::from_utf8_lossy(&out.stdout).into_owned()))
    }
}

fn parse_json<T: DeserializeOwned>(command: &str, out: &str) -> Result<T, Error> {
    serde_json::from_str(out.trim()).map_err(|source| Error::Parse {
        command: command.to_string(),
        source,
    })
}
