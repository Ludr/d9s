use std::ffi::{OsStr, OsString};
use std::fmt;
use std::process::Stdio;

use crate::{Error, Target};

/// How Compose is installed on the host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flavor {
    /// The `docker compose` CLI plugin.
    Plugin,
    /// A standalone `docker-compose` v2 binary.
    Standalone,
}

/// A Compose version (`major.minor.patch`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
    /// Major version.
    pub major: u32,
    /// Minor version.
    pub minor: u32,
    /// Patch version.
    pub patch: u32,
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// A detected Docker Compose installation, used to run Compose commands.
#[derive(Clone, Debug)]
pub struct Compose {
    program: OsString,
    prefix: Vec<OsString>,
    flavor: Flavor,
    version: Version,
}

impl Compose {
    /// Detect Compose on `PATH`: the `docker compose` plugin first, then `docker-compose`.
    pub async fn detect() -> Result<Self, Error> {
        Self::detect_with("docker", "docker-compose").await
    }

    /// Detect Compose using explicit program paths for `docker` and `docker-compose`.
    pub async fn detect_with(
        docker: impl AsRef<OsStr>,
        standalone: impl AsRef<OsStr>,
    ) -> Result<Self, Error> {
        if let Some(out) =
            run_ok(docker.as_ref(), &["compose", "version", "--format", "json"]).await
        {
            #[derive(serde::Deserialize)]
            struct V {
                version: String,
            }
            if let Some(version) = serde_json::from_str::<V>(out.trim())
                .ok()
                .and_then(|v| parse_version(&v.version))
            {
                return Self::checked(
                    docker.as_ref().into(),
                    vec!["compose".into()],
                    Flavor::Plugin,
                    version,
                );
            }
        }
        if let Some(out) = run_ok(standalone.as_ref(), &["version", "--short"]).await
            && let Some(version) = parse_version(out.trim())
        {
            return Self::checked(
                standalone.as_ref().into(),
                vec![],
                Flavor::Standalone,
                version,
            );
        }
        Err(Error::NotFound)
    }

    fn checked(
        program: OsString,
        prefix: Vec<OsString>,
        flavor: Flavor,
        version: Version,
    ) -> Result<Self, Error> {
        if version.major < 2 {
            return Err(Error::Unsupported {
                version: version.to_string(),
            });
        }
        Ok(Self {
            program,
            prefix,
            flavor,
            version,
        })
    }

    /// How Compose is installed.
    pub fn flavor(&self) -> Flavor {
        self.flavor
    }

    /// The detected Compose version.
    pub fn version(&self) -> Version {
        self.version
    }

    /// Whether the global `--progress` flag is available (Compose 2.20+).
    pub(crate) fn supports_progress_flag(&self) -> bool {
        self.version
            >= Version {
                major: 2,
                minor: 20,
                patch: 0,
            }
    }

    /// Build `<program> [compose] <global args> <sub> <args>` with the target's env applied.
    pub(crate) fn command(
        &self,
        target: &Target,
        pre: &[OsString],
        sub: &str,
        args: &[OsString],
    ) -> tokio::process::Command {
        let mut cmd = tokio::process::Command::new(&self.program);
        cmd.args(&self.prefix)
            .args(pre)
            .args(target.global_args())
            .arg(sub)
            .args(args);
        // The docker CLI lets an inherited DOCKER_HOST win over DOCKER_CONTEXT, so the engine
        // variable we set must be the only one the child sees.
        for (k, v) in target.env() {
            let other = if k == "DOCKER_CONTEXT" {
                "DOCKER_HOST"
            } else {
                "DOCKER_CONTEXT"
            };
            cmd.env_remove(other).env(k, v);
        }
        cmd.stdin(Stdio::null());
        cmd
    }

    /// Render a command line for messages.
    pub(crate) fn display(
        &self,
        target: &Target,
        pre: &[OsString],
        sub: &str,
        args: &[OsString],
    ) -> String {
        std::iter::once(&self.program)
            .chain(&self.prefix)
            .chain(pre)
            .chain(target.global_args().iter())
            .map(|s| s.to_string_lossy().into_owned())
            .chain(std::iter::once(sub.to_string()))
            .chain(args.iter().map(|s| s.to_string_lossy().into_owned()))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

async fn run_ok(program: &OsStr, args: &[&str]) -> Option<String> {
    let out = tokio::process::Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .await
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Parse "v2.29.1", "2.29.1-desktop.1" or "1.29.2, build 5becea4c".
pub(crate) fn parse_version(s: &str) -> Option<Version> {
    let s = s.trim().trim_start_matches('v');
    let core: String = s
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    let mut it = core.split('.').map(|p| p.parse::<u32>());
    let major = it.next()?.ok()?;
    let minor = it.next()?.ok()?;
    let patch = it.next().and_then(Result::ok).unwrap_or(0);
    Some(Version {
        major,
        minor,
        patch,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn envs(c: &tokio::process::Command) -> Vec<(String, Option<String>)> {
        let mut v: Vec<_> = c
            .as_std()
            .get_envs()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.map(|v| v.to_string_lossy().into_owned()),
                )
            })
            .collect();
        v.sort();
        v
    }

    #[test]
    fn engine_env_removes_the_other_variable() {
        let c = Compose {
            program: "docker".into(),
            prefix: vec!["compose".into()],
            flavor: Flavor::Plugin,
            version: Version {
                major: 2,
                minor: 30,
                patch: 0,
            },
        };
        let ctx = c.command(&Target::new().docker_context("colima"), &[], "ls", &[]);
        assert_eq!(
            envs(&ctx),
            [
                ("DOCKER_CONTEXT".into(), Some("colima".into())),
                ("DOCKER_HOST".into(), None)
            ]
        );
        let host = c.command(&Target::new().docker_host("unix:///s.sock"), &[], "ls", &[]);
        assert_eq!(
            envs(&host),
            [
                ("DOCKER_CONTEXT".into(), None),
                ("DOCKER_HOST".into(), Some("unix:///s.sock".into()))
            ]
        );
        let none = c.command(&Target::new(), &[], "ls", &[]);
        assert_eq!(envs(&none), []);
    }

    fn v(major: u32, minor: u32, patch: u32) -> Option<Version> {
        Some(Version {
            major,
            minor,
            patch,
        })
    }

    #[test]
    fn parses_versions() {
        assert_eq!(parse_version("v2.29.1"), v(2, 29, 1));
        assert_eq!(parse_version("2.29.1-desktop.1"), v(2, 29, 1));
        assert_eq!(parse_version("1.29.2, build 5becea4c"), v(1, 29, 2));
        assert_eq!(parse_version("garbage"), None);
    }
}
