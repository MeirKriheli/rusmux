//! Handles mapping the project's configuration from `.yml' files to
//! [ProjectConfig] with [serde].
//!
//! Uses 2 custom visitors:
//!
//! * `WindowVisitor` - Handles cases where a window can be a string (single
//!   pane command), or a vector of several panes.
//! * `OptionalVecOrStringVisitor` - Handles cases where the value is optional
//!   and can contain a string or a vector of strings.
//!
//! A project must include the name, optional events (like `start`, `stop`),
//! and optional windows, each with optional panes.

pub mod error;
pub mod project;
mod stringorvec;
pub mod window;

pub use project::ProjectConfig;
pub use window::Window;

use serde::de::DeserializeOwned;
use serde_saphyr::{MergeKeyPolicy, Options};

/// Parse YAML using options that preserve rusmux's historical behavior:
/// YAML 1.2 boolean semantics (so `yes`/`no`/`on`/`off` remain strings),
/// duplicate keys rejected, and merge keys treated as ordinary mapping keys.
pub(crate) fn parse_yaml<T: DeserializeOwned>(yaml: &str) -> Result<T, serde_saphyr::Error> {
    let mut options = Options::default();
    options.strict_booleans = true;
    options.merge_keys = MergeKeyPolicy::AsOrdinary;
    options.reject_tagged_field_names = false;

    serde_saphyr::from_str_with_options(yaml, options)
}
