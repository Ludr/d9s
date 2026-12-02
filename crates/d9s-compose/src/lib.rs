//! Run the host's Docker Compose CLI from Rust.

mod detect;
mod error;
mod target;

pub use detect::{Compose, Flavor, Version};
pub use error::Error;
pub use target::Target;
