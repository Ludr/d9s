//! Run the host's Docker Compose CLI from Rust.

mod detect;
mod error;
mod model;
mod query;
mod target;

pub use detect::{Compose, Flavor, Version};
pub use error::Error;
pub use model::{ComposeConfig, ProjectSummary, ServiceContainer};
pub use target::Target;
