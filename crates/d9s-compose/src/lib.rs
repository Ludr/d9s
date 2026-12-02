//! Run the host's Docker Compose CLI from Rust.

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
