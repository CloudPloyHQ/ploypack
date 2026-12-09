//! ploypack detects how to build an app from its source and writes a plain, readable
//! Dockerfile for it. No custom BuildKit frontend and no tool downloads at build time: the
//! Dockerfile uses official language images, so it builds with plain `docker build` and can be
//! copied into the repository and edited by hand.
//!
//! ```no_run
//! let src = ploypack::DirSource::new("path/to/app");
//! let plan = ploypack::plan(&src, &ploypack::Options::default()).unwrap();
//! println!("{}", ploypack::dockerfile(&plan, &ploypack::Options::default()));
//! ```

mod dockerfile;
mod node;
mod plan;
mod source;
mod version;

use std::collections::BTreeMap;

pub use dockerfile::{dockerfile, dockerignore};
pub use plan::{Plan, Runtime, Step};
pub use source::{DirSource, MemSource, Source};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// What the caller can decide instead of the detector.
#[derive(Debug, Clone, Default)]
pub struct Options {
    /// Replaces the detected build command.
    pub build_command: Option<String>,
    /// Replaces the detected start command.
    pub start_command: Option<String>,
    /// Replaces the detected Node.js version (a major such as `24`, or a range).
    pub node_version: Option<String>,
    /// Maps an upstream image name to the one to use, such as
    /// `node:22-slim` to `ghcr.io/example/node:22-slim@sha256:...`.
    pub images: BTreeMap<String, String>,
    /// Names the app's own build caches (such as `.next/cache`), so apps that build on the
    /// same machine never share them. Without it those caches are left out; package manager
    /// caches are always kept, as they are safe to share. Letters, digits, `-` and `_` only.
    pub cache_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// No provider recognises the app. A platform can fall back to another builder.
    NotDetected,
    /// A provider recognised the app but cannot build it; the message says why.
    Unsupported(String),
    /// An option is not acceptable (for example a command with a line break).
    InvalidOption(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::NotDetected => write!(f, "no supported language was found in this app"),
            Error::Unsupported(m) | Error::InvalidOption(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for Error {}

/// Detects the app and returns its build plan.
pub fn plan(src: &dyn Source, opts: &Options) -> Result<Plan, Error> {
    for (name, cmd) in [
        ("build command", &opts.build_command),
        ("start command", &opts.start_command),
    ] {
        if let Some(c) = cmd {
            if c.trim().is_empty() || c.contains(['\n', '\r', '\0']) {
                return Err(Error::InvalidOption(format!(
                    "The {name} must be one non-empty line."
                )));
            }
        }
    }
    if let Some(k) = &opts.cache_key {
        if k.is_empty()
            || k.len() > 64
            || !k
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err(Error::InvalidOption(
                "The cache key may use only letters, digits, - and _ (at most 64).".into(),
            ));
        }
    }
    if let Some(plan) = node::plan(src, opts)? {
        return Ok(plan);
    }
    Err(Error::NotDetected)
}
