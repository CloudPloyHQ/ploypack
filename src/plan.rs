//! The build plan: everything ploypack decided about an app, in a form a person can read and a
//! platform can store. The Dockerfile is rendered from this and nothing else.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    /// The provider that matched, such as `node`.
    pub provider: String,
    /// The language runtime and its major version, such as `node` `22` or `bun` `1`.
    pub runtime: Runtime,
    /// The base image by its plain upstream name (`node:22-slim`). Callers that mirror images
    /// map it with [`crate::Options::images`].
    pub base_image: String,
    /// The package manager, such as `npm`, `pnpm`, `yarn` or `bun`.
    pub package_manager: String,
    /// Environment for the whole build and the running app.
    pub env: BTreeMap<String, String>,
    /// Commands that prepare tools before dependencies install (for example Corepack).
    pub setup: Vec<String>,
    /// Installs dependencies.
    pub install: Step,
    /// Builds the app, when there is anything to build.
    pub build: Option<Step>,
    /// Environment set after dependencies install, for the build and the running app.
    pub runtime_env: BTreeMap<String, String>,
    /// The command that starts the app.
    pub start: String,
    /// Paths kept out of the build context, added to the repository's own `.dockerignore`.
    pub ignore: Vec<String>,
    /// Why each choice was made, in plain words, for the build log.
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Runtime {
    pub name: String,
    pub version: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step {
    /// Files copied in before the command runs. Empty means the whole app is copied first.
    pub copy: Vec<String>,
    pub command: String,
    /// Folders kept between builds as BuildKit cache mounts. They never end up in the image.
    pub caches: Vec<String>,
}
