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

mod deno;
mod dockerfile;
mod dotnet;
mod elixir;
mod golang;
mod java;
mod node;
mod plan;
mod python;
mod ruby;
mod rust;
mod source;
mod staticsite;
mod util;
mod version;

use std::collections::BTreeMap;

pub use dockerfile::{dockerfile, dockerignore};
pub use plan::{CopyFrom, ImageCopy, Plan, Runtime, RuntimeStage, Step};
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
    /// Refuses a plan (as [`Error::Unsupported`]) that needs an image `images` does not map,
    /// so a platform that builds only from its own mirror never pulls anything else.
    pub strict_images: bool,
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
    type Provider = fn(&dyn Source, &Options) -> Result<Option<Plan>, Error>;
    let providers: [Provider; 10] = [
        deno::plan,
        node::plan,
        python::plan,
        golang::plan,
        rust::plan,
        ruby::plan,
        java::plan,
        dotnet::plan,
        elixir::plan,
        staticsite::plan,
    ];
    for p in providers {
        if let Some(plan) = p(src, opts)? {
            if opts.strict_images {
                if let Some(i) = plan
                    .images()
                    .into_iter()
                    .find(|i| !opts.images.contains_key(*i))
                {
                    return Err(Error::Unsupported(format!(
                        "The image {i} is not in the list of images this platform allows."
                    )));
                }
            }
            return Ok(plan);
        }
    }
    Err(Error::NotDetected)
}

/// The start command the caller or the app's Procfile sets, which wins over detection.
pub(crate) fn chosen_start(
    src: &dyn Source,
    opts: &Options,
    notes: &mut Vec<String>,
) -> Option<String> {
    if let Some(c) = &opts.start_command {
        notes.push("Start command set by the caller.".into());
        return Some(c.trim().to_owned());
    }
    let web = util::procfile_web(src)?;
    notes.push("Start runs the web line of the Procfile.".into());
    Some(web)
}

/// The error for an app whose start command cannot be found.
pub(crate) fn no_start(what: &str) -> Error {
    Error::Unsupported(format!(
        "No start command was found for this {what} app. Add a web line to a Procfile, or set a start command."
    ))
}
