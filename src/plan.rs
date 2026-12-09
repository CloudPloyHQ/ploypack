//! The build plan: everything ploypack decided about an app, in a form a person can read and a
//! platform can store. The Dockerfile is rendered from this and nothing else.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    /// The provider that matched, such as `node`, `python` or `static`.
    pub provider: String,
    /// The language runtime and its version, such as `node` `22` or `python` `3.13`.
    pub runtime: Runtime,
    /// The base image of the build by its plain upstream name (`node:22-slim`). Callers that
    /// mirror images map it with [`crate::Options::images`].
    pub base_image: String,
    /// The package manager or build tool, such as `npm`, `pip`, `cargo` or `maven`.
    pub package_manager: String,
    /// Environment for the whole build (and the running app when there is no runtime stage).
    pub env: BTreeMap<String, String>,
    /// Files copied from other images before anything else (`COPY --from=<image>`), for tools
    /// such as Node.js inside a Ruby build.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<ImageCopy>,
    /// Commands that prepare tools before dependencies install (system packages, Corepack).
    pub setup: Vec<String>,
    /// Installs dependencies. An empty command means there is nothing to install.
    pub install: Step,
    /// Builds the app, when there is anything to build.
    pub build: Option<Step>,
    /// Environment set after dependencies install, for the build and the running app.
    pub runtime_env: BTreeMap<String, String>,
    /// A smaller image the app runs in, with only what it needs copied from the build. Without
    /// it the app runs in the build image.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_stage: Option<RuntimeStage>,
    /// The port the app listens on when `PORT` is not set. Rendered as `ENV PORT` and `EXPOSE`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    /// The command that starts the app.
    pub start: String,
    /// Paths kept out of the build context, added to the repository's own `.dockerignore`.
    pub ignore: Vec<String>,
    /// Why each choice was made, in plain words, for the build log.
    pub notes: Vec<String>,
}

impl Plan {
    /// Every image the Dockerfile pulls, by its plain upstream name.
    pub fn images(&self) -> Vec<&str> {
        let mut v = vec![self.base_image.as_str()];
        v.extend(self.tools.iter().map(|t| t.image.as_str()));
        v.extend(self.runtime_stage.iter().map(|r| r.base_image.as_str()));
        v
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Runtime {
    pub name: String,
    pub version: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step {
    /// Files copied in before the command runs. Empty means the whole app is copied first.
    /// A path ending in `/` is a folder.
    pub copy: Vec<String>,
    pub command: String,
    /// Folders kept between builds as BuildKit cache mounts. They never end up in the image.
    /// Folders under `/app/` belong to the app and are kept only with a cache key.
    pub caches: Vec<String>,
}

impl Step {
    pub fn new(command: impl Into<String>) -> Self {
        Step {
            copy: Vec::new(),
            command: command.into(),
            caches: Vec::new(),
        }
    }

    pub fn none() -> Self {
        Step::new("")
    }

    pub fn cached(mut self, caches: &[&str]) -> Self {
        self.caches = caches.iter().map(|c| (*c).to_owned()).collect();
        self
    }

    pub fn copying(mut self, files: Vec<String>) -> Self {
        self.copy = files;
        self
    }

    pub fn is_empty(&self) -> bool {
        self.command.trim().is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeStage {
    /// The image the app runs in, by its plain upstream name.
    pub base_image: String,
    /// Environment for the running app.
    pub env: BTreeMap<String, String>,
    /// Commands run in the runtime image (system packages, a web server config).
    pub setup: Vec<String>,
    /// What is copied from the build stage.
    pub copy: Vec<CopyFrom>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CopyFrom {
    pub from: String,
    pub to: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageCopy {
    pub image: String,
    pub from: String,
    pub to: String,
}

pub fn copy(from: &str, to: &str) -> CopyFrom {
    CopyFrom {
        from: from.into(),
        to: to.into(),
    }
}
