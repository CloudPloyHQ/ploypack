//! Rust apps: a `Cargo.toml` with a binary. Built in the official Rust image, run on a slim
//! Debian.

use std::collections::BTreeMap;

use crate::golang::RUNTIME_IMAGE;
use crate::plan::{Plan, Runtime, RuntimeStage, Step, copy};
use crate::source::Source;
use crate::util::{apt, first_line, safe_name, safe_path, toml_value, tool_version};
use crate::{Error, Options};

const PORT: u16 = 8080;
/// The newest Rust minor there is an image for, on 2026-12-09.
const NEWEST_MINOR: u64 = 100;

pub fn plan(src: &dyn Source, opts: &Options) -> Result<Option<Plan>, Error> {
    let Some(manifest) = src.read("Cargo.toml") else {
        return Ok(None);
    };
    let mut notes = Vec::new();

    // Toolchain: rust-toolchain(.toml), then a version file; else the newest stable.
    let asked = src
        .read("rust-toolchain.toml")
        .and_then(|t| toml_value(&t, "toolchain", "channel"))
        .map(|v| (v, "rust-toolchain.toml"))
        .or_else(|| {
            src.read("rust-toolchain")
                .and_then(|t| first_line(&t))
                .map(|v| (v, "rust-toolchain"))
        })
        .or_else(|| tool_version(src, &["rust"]).map(|(v, _)| (v, "a version file")));
    let (image, version) = match asked {
        None => {
            notes.push("Rust stable (rust:1-slim).".into());
            ("rust:1-slim".to_owned(), "1".to_owned())
        }
        Some((v, from)) if v == "stable" || v == "latest" => {
            notes.push(format!("Rust stable from {from}."));
            ("rust:1-slim".to_owned(), "1".to_owned())
        }
        Some((v, from)) => {
            let parts: Vec<&str> = v.split('.').collect();
            let ok = (2..=3).contains(&parts.len())
                && parts[0] == "1"
                && parts
                    .iter()
                    .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
                && parts[1]
                    .parse::<u64>()
                    .is_ok_and(|m| (70..=NEWEST_MINOR).contains(&m));
            if !ok {
                return Err(Error::Unsupported(format!(
                    "Rust \"{v}\" from {from} is not supported: use stable or a release from 1.70 on."
                )));
            }
            notes.push(format!("Rust {v} from {from}."));
            (format!("rust:{v}-slim"), v)
        }
    };

    // The binary to build.
    let (package, bin) = binary(src, &manifest, &mut notes)?;
    let locked = if src.exists("Cargo.lock") {
        " --locked"
    } else {
        ""
    };
    let pkg_flag = package
        .as_ref()
        .map(|p| format!(" -p {p}"))
        .unwrap_or_default();
    let build_cmd = match &opts.build_command {
        Some(b) => {
            notes.push("Build command set by the caller.".into());
            b.trim().to_owned()
        }
        None => {
            // Without a cache key, target/ would end up in the image: drop it. With one it
            // is a cache mount and never part of the image.
            let drop_target = if opts.cache_key.is_none() {
                " && rm -rf target"
            } else {
                ""
            };
            format!(
                "cargo build --release{locked}{pkg_flag} --bin {bin} && mkdir -p /app/bin && cp target/release/{bin} /app/bin/{bin}{drop_target}"
            )
        }
    };

    // OpenSSL through openssl-sys needs headers to build and the library to run.
    let lock = src.read("Cargo.lock").unwrap_or_default();
    let openssl = lock.contains("name = \"openssl-sys\"");
    let mut setup = Vec::new();
    let mut runtime_pkgs = vec!["ca-certificates"];
    if openssl {
        setup.push(apt(&["pkg-config", "libssl-dev"]));
        runtime_pkgs.push("libssl3t64");
        notes.push("openssl-sys: libssl-dev to build, libssl3 to run.".into());
    }

    // Rocket listens on 127.0.0.1:8000 unless told otherwise.
    let rocket = lock.contains("name = \"rocket\"")
        || manifest.lines().any(|l| {
            l.trim_start().starts_with("rocket ") || l.trim_start().starts_with("rocket=")
        });
    let mut runtime_env = BTreeMap::new();
    let mut start = format!("/app/bin/{bin}");
    if rocket {
        runtime_env.insert("ROCKET_ADDRESS".to_owned(), "0.0.0.0".to_owned());
        start = format!("ROCKET_PORT=${{PORT:-{PORT}}} /app/bin/{bin}");
        notes.push("Rocket: listens on 0.0.0.0 and $PORT.".into());
    }
    if let Some(s) = crate::chosen_start(src, opts, &mut notes) {
        start = s;
    }
    notes.push(format!("Runs on {RUNTIME_IMAGE}."));

    Ok(Some(Plan {
        provider: "rust".into(),
        runtime: Runtime {
            name: "rust".into(),
            version,
        },
        base_image: image,
        package_manager: "cargo".into(),
        env: BTreeMap::from([("CARGO_TERM_COLOR".to_owned(), "never".to_owned())]),
        tools: Vec::new(),
        setup,
        install: Step::none(),
        build: Some(Step::new(build_cmd).cached(&[
            "/usr/local/cargo/registry",
            "/usr/local/cargo/git",
            "/app/target",
        ])),
        runtime_env,
        runtime_stage: Some(RuntimeStage {
            base_image: RUNTIME_IMAGE.into(),
            env: BTreeMap::new(),
            setup: vec![apt(&runtime_pkgs)],
            // The whole app, so files read at run time (templates, static, Rocket.toml) come along.
            copy: vec![copy("/app", "/app")],
        }),
        port: Some(PORT),
        start,
        ignore: vec![".git".into(), "target".into()],
        notes,
    }))
}

/// The package (for a workspace) and the binary to build.
fn binary(
    src: &dyn Source,
    manifest: &str,
    notes: &mut Vec<String>,
) -> Result<(Option<String>, String), Error> {
    if toml_value(manifest, "package", "name").is_some() {
        let bin = crate_binary(src, "", manifest)?;
        notes.push(format!("Builds the binary {bin}."));
        return Ok((None, bin));
    }
    // A workspace without a root package: the one member with a binary.
    let members = workspace_members(src, manifest);
    let mut found = Vec::new();
    for m in &members {
        if let Some(mf) = src.read(&format!("{m}/Cargo.toml")) {
            if let (Some(name), Ok(bin)) = (
                toml_value(&mf, "package", "name"),
                crate_binary(src, m, &mf),
            ) {
                if safe_name(&name) {
                    found.push((name, bin));
                }
            }
        }
    }
    match found.len() {
        1 => {
            let (p, b) = found.remove(0);
            notes.push(format!("Workspace: builds the binary {b} of {p}."));
            Ok((Some(p), b))
        }
        0 => Err(Error::Unsupported(
            "No binary crate was found in the Cargo workspace. Set a build command.".into(),
        )),
        _ => Err(Error::Unsupported(format!(
            "Several binary crates in the Cargo workspace ({}). Set a build command.",
            found
                .iter()
                .map(|(p, _)| p.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}

/// The binary of one crate: `default-run`, the only `[[bin]]`, or the package with
/// `src/main.rs`.
fn crate_binary(src: &dyn Source, dir: &str, manifest: &str) -> Result<String, Error> {
    let path = |p: &str| {
        if dir.is_empty() {
            p.to_owned()
        } else {
            format!("{dir}/{p}")
        }
    };
    let name = toml_value(manifest, "package", "name").unwrap_or_default();
    let mut bins: Vec<String> = Vec::new();
    let mut in_bin = false;
    for l in manifest.lines() {
        let l = l.split('#').next().unwrap_or("").trim();
        if l.starts_with('[') {
            in_bin = l == "[[bin]]";
        } else if in_bin {
            if let Some((k, v)) = l.split_once('=') {
                if k.trim() == "name" {
                    bins.push(v.trim().trim_matches(['"', '\'']).to_owned());
                }
            }
        }
    }
    let chosen = if let Some(d) = toml_value(manifest, "package", "default-run") {
        Some(d)
    } else if bins.len() == 1 {
        Some(bins.remove(0))
    } else if src.exists(&path("src/main.rs")) {
        Some(name.clone())
    } else {
        let extra: Vec<String> = src
            .list(&path("src/bin"))
            .into_iter()
            .filter_map(|f| f.strip_suffix(".rs").map(str::to_owned))
            .collect();
        (extra.len() == 1).then(|| extra[0].clone())
    };
    match chosen {
        Some(b) if safe_name(&b) && safe_path(&b) => Ok(b),
        Some(b) => Err(Error::Unsupported(format!(
            "The binary name \"{b}\" has characters ploypack does not accept."
        ))),
        None => Err(Error::Unsupported(
            "No binary was found (no src/main.rs, [[bin]] or default-run).".into(),
        )),
    }
}

/// Member folders of `[workspace] members`, with `dir/*` globs expanded.
fn workspace_members(src: &dyn Source, manifest: &str) -> Vec<String> {
    let mut in_ws = false;
    let mut text = String::new();
    let mut collecting = false;
    for l in manifest.lines() {
        let t = l.split('#').next().unwrap_or("").trim();
        if t.starts_with('[') && !collecting {
            in_ws = t == "[workspace]";
            continue;
        }
        if in_ws && (t.starts_with("members") || collecting) {
            collecting = true;
            text.push_str(t);
            if t.contains(']') {
                break;
            }
        }
    }
    let mut out = Vec::new();
    for m in text
        .split(['[', ']', ',', '='])
        .map(|s| s.trim().trim_matches(['"', '\'']))
    {
        if m.is_empty() || m == "members" {
            continue;
        }
        if let Some(base) = m.strip_suffix("/*") {
            if safe_path(base) {
                for d in src.list(base) {
                    if let Some(d) = d.strip_suffix('/') {
                        out.push(format!("{base}/{d}"));
                    }
                }
            }
        } else if safe_path(m) {
            out.push(m.to_owned());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::MemSource;

    fn p(s: &MemSource) -> Result<Option<Plan>, Error> {
        plan(s, &Options::default())
    }

    #[test]
    fn simple_crate() {
        let s = MemSource::new()
            .file("Cargo.toml", "[package]\nname = \"hello-web\"\n")
            .file("Cargo.lock", "[[package]]\nname = \"openssl-sys\"\n")
            .file("src/main.rs", "");
        let pl = p(&s).unwrap().unwrap();
        assert_eq!(pl.base_image, "rust:1-slim");
        assert_eq!(pl.start, "/app/bin/hello-web");
        let b = pl.build.unwrap();
        assert!(
            b.command
                .starts_with("cargo build --release --locked --bin hello-web")
        );
        assert!(b.caches.contains(&"/app/target".to_owned()));
        assert!(pl.setup[0].contains("libssl-dev"));
        assert!(pl.runtime_stage.unwrap().setup[0].contains("libssl3t64"));
    }

    #[test]
    fn toolchain_and_bins() {
        let s = MemSource::new()
            .file(
                "Cargo.toml",
                "[package]\nname = \"x\"\ndefault-run = \"bin1\"\n",
            )
            .file("rust-toolchain.toml", "[toolchain]\nchannel = \"1.85.0\"\n")
            .file("src/bin/bin1.rs", "");
        let pl = p(&s).unwrap().unwrap();
        assert_eq!(pl.base_image, "rust:1.85.0-slim");
        assert_eq!(pl.start, "/app/bin/bin1");
        let s = MemSource::new()
            .file("Cargo.toml", "[package]\nname = \"x\"\n")
            .file("rust-toolchain", "nightly\n")
            .file("src/main.rs", "");
        assert!(p(&s).is_err());
        let s = MemSource::new().file(
            "Cargo.toml",
            "[package]\nname = \"x\"\n[[bin]]\nname = \"a;rm\"\n",
        );
        assert!(p(&s).is_err());
    }

    #[test]
    fn workspace_with_one_binary() {
        let s = MemSource::new()
            .file(
                "Cargo.toml",
                "[workspace]\nmembers = [\n  \"library\",\n  \"crates/*\",\n]\n",
            )
            .file("library/Cargo.toml", "[package]\nname = \"library\"\n")
            .file("library/src/lib.rs", "")
            .file("crates/app/Cargo.toml", "[package]\nname = \"app\"\n")
            .file("crates/app/src/main.rs", "");
        let pl = p(&s).unwrap().unwrap();
        assert!(pl.build.unwrap().command.contains(" -p app --bin app"));
    }
}
