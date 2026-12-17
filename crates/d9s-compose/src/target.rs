use std::ffi::OsString;
use std::path::PathBuf;

/// Which Compose project to act on, and on which Docker engine.
///
/// The engine is selected through environment variables on the child process:
/// `DOCKER_CONTEXT` for a context or `DOCKER_HOST` for a host, never both.
#[derive(Clone, Debug, Default)]
pub struct Target {
    engine: Option<Engine>,
    project_name: Option<String>,
    files: Vec<PathBuf>,
    project_directory: Option<PathBuf>,
    profiles: Vec<String>,
    env_files: Vec<PathBuf>,
}

#[derive(Clone, Debug)]
enum Engine {
    Context(String),
    Host(String),
}

impl Target {
    /// An empty target: the CLI's own defaults apply.
    pub fn new() -> Self {
        Self::default()
    }

    /// Use this Docker context (clears any host set earlier).
    pub fn docker_context(mut self, name: impl Into<String>) -> Self {
        self.engine = Some(Engine::Context(name.into()));
        self
    }

    /// Use this Docker host URL (clears any context set earlier).
    pub fn docker_host(mut self, url: impl Into<String>) -> Self {
        self.engine = Some(Engine::Host(url.into()));
        self
    }

    /// Compose project name (`-p`).
    pub fn project_name(mut self, name: impl Into<String>) -> Self {
        self.project_name = Some(name.into());
        self
    }

    /// Add a compose file (`-f`); may be called repeatedly.
    pub fn file(mut self, path: impl Into<PathBuf>) -> Self {
        self.files.push(path.into());
        self
    }

    /// Project working directory (`--project-directory`).
    pub fn project_directory(mut self, path: impl Into<PathBuf>) -> Self {
        self.project_directory = Some(path.into());
        self
    }

    /// Enable a profile (`--profile`); may be called repeatedly.
    pub fn profile(mut self, profile: impl Into<String>) -> Self {
        self.profiles.push(profile.into());
        self
    }

    /// Add an env file (`--env-file`); may be called repeatedly.
    pub fn env_file(mut self, path: impl Into<PathBuf>) -> Self {
        self.env_files.push(path.into());
        self
    }

    /// Global Compose arguments, placed before the subcommand.
    pub fn global_args(&self) -> Vec<OsString> {
        let mut a: Vec<OsString> = Vec::new();
        if let Some(p) = &self.project_name {
            a.push("-p".into());
            a.push(p.into());
        }
        for f in &self.files {
            a.push("-f".into());
            a.push(f.into());
        }
        if let Some(d) = &self.project_directory {
            a.push("--project-directory".into());
            a.push(d.into());
        }
        for p in &self.profiles {
            a.push("--profile".into());
            a.push(p.into());
        }
        for e in &self.env_files {
            a.push("--env-file".into());
            a.push(e.into());
        }
        a
    }

    /// Environment variables selecting the Docker engine for the child process. Commands built
    /// from this target also remove the other variable (`DOCKER_HOST` or `DOCKER_CONTEXT`)
    /// inherited from the parent, since the docker CLI would let `DOCKER_HOST` win.
    pub fn env(&self) -> Vec<(&'static str, String)> {
        match &self.engine {
            Some(Engine::Context(c)) => vec![("DOCKER_CONTEXT", c.clone())],
            Some(Engine::Host(h)) => vec![("DOCKER_HOST", h.clone())],
            None => vec![],
        }
    }

    /// Point any `docker` command at this target's engine: set its variable from [`env`] and
    /// remove the other one, so an inherited `DOCKER_HOST` can't override `DOCKER_CONTEXT`.
    /// Leaves the command's environment alone when no engine is set.
    ///
    /// [`env`]: Target::env
    pub fn apply_env(&self, cmd: &mut tokio::process::Command) {
        for (k, v) in self.env() {
            let other = if k == "DOCKER_CONTEXT" {
                "DOCKER_HOST"
            } else {
                "DOCKER_CONTEXT"
            };
            cmd.env_remove(other).env(k, v);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<OsString> {
        v.iter().map(OsString::from).collect()
    }

    #[test]
    fn global_args_order() {
        let t = Target::new()
            .project_name("shop")
            .file("/p/a.yaml")
            .file("/p/b.yaml")
            .project_directory("/p")
            .profile("dev")
            .env_file(".env");
        assert_eq!(
            t.global_args(),
            s(&[
                "-p",
                "shop",
                "-f",
                "/p/a.yaml",
                "-f",
                "/p/b.yaml",
                "--project-directory",
                "/p",
                "--profile",
                "dev",
                "--env-file",
                ".env"
            ])
        );
    }

    #[test]
    fn context_xor_host() {
        let t = Target::new()
            .docker_context("colima")
            .docker_host("tcp://h:2375");
        assert_eq!(t.env(), vec![("DOCKER_HOST", "tcp://h:2375".to_string())]);
        let t = Target::new()
            .docker_host("tcp://h:2375")
            .docker_context("colima");
        assert_eq!(t.env(), vec![("DOCKER_CONTEXT", "colima".to_string())]);
        assert!(Target::new().env().is_empty());
    }

    #[test]
    fn path_with_spaces_is_one_arg() {
        let t = Target::new().file("/my proj/compose.yaml");
        assert_eq!(t.global_args(), s(&["-f", "/my proj/compose.yaml"]));
    }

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
    fn apply_env_sets_one_engine_variable_and_removes_the_other() {
        let mut c = tokio::process::Command::new("docker");
        Target::new().docker_context("colima").apply_env(&mut c);
        assert_eq!(
            envs(&c),
            [
                ("DOCKER_CONTEXT".into(), Some("colima".into())),
                ("DOCKER_HOST".into(), None)
            ]
        );
        let mut c = tokio::process::Command::new("docker");
        Target::new().docker_host("tcp://h:2376").apply_env(&mut c);
        assert_eq!(
            envs(&c),
            [
                ("DOCKER_CONTEXT".into(), None),
                ("DOCKER_HOST".into(), Some("tcp://h:2376".into()))
            ]
        );
        let mut c = tokio::process::Command::new("docker");
        Target::new().apply_env(&mut c);
        assert!(envs(&c).is_empty());
    }
}
