#![deny(missing_docs)]
//! Run the host's Docker Compose CLI from Rust.
//!
//! `d9s-compose` drives the `docker compose` plugin (or a standalone
//! `docker-compose` v2 binary) that is installed on the machine, so behaviour
//! always matches real Compose. It does not reimplement Compose.
//!
//! - Query commands (`ls`, `ps`, `config`) return typed results parsed from
//!   `--format json`.
//! - Long-running commands (`up`, `down`, `pull`, `build`, `start`, `stop`,
//!   `restart`) stream their output line by line and can be cancelled.
//! - A [`Target`] selects the project (`-p`, `-f`, `--project-directory`, …)
//!   and the Docker engine (`DOCKER_CONTEXT` or `DOCKER_HOST`).
//!
//! ```no_run
//! use d9s_compose::{Compose, Target, UpOptions};
//!
//! # async fn demo() -> Result<(), d9s_compose::Error> {
//! let compose = Compose::detect().await?;
//! let target = Target::new()
//!     .docker_context("colima")
//!     .project_name("shop")
//!     .file("/p/shop/compose.yaml");
//!
//! for c in compose.ps(&target).await? {
//!     println!("{} {} {}", c.service, c.name, c.state);
//! }
//!
//! let mut run = compose.up(&target, &UpOptions { detach: true, ..Default::default() })?;
//! while let Some(line) = run.next_line().await {
//!     println!("{}", line.text);
//! }
//! run.wait().await?;
//! # Ok(())
//! # }
//! ```

mod detect;
mod error;
mod model;
mod query;
mod run;
mod target;

pub use detect::{Compose, Flavor, Version};
pub use error::Error;
pub use model::{ComposeConfig, ProjectSummary, ServiceContainer};
pub use run::{
    BuildOptions, DownOptions, OutputLine, PullOptions, Rmi, RunningCommand, Stream, UpOptions,
};
pub use target::Target;
