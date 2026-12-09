//! Go apps: a `go.mod` (or a `go.work` workspace). Built statically, run on a slim Debian.

use std::collections::BTreeMap;

use crate::plan::{Plan, Runtime, RuntimeStage, Step, copy};
use crate::source::Source;
use crate::util::{apt, safe_path, tool_version};
use crate::version::Line;
use crate::{Error, Options};

const LINES: [Line; 6] = [(1, 27), (1, 26), (1, 25), (1, 24), (1, 23), (1, 22)];
const NEWEST: Line = (1, 27);
pub const RUNTIME_IMAGE: &str = "debian:trixie-slim";
const PORT: u16 = 8080;

pub fn plan(src: &dyn Source, opts: &Options) -> Result<Option<Plan>, Error> {
    let work = src.read("go.work");
    let module = src.read("go.mod");
    let Some(manifest) = module.clone().or_else(|| work.clone()) else {
        return Ok(None);
    };
    let mut notes = Vec::new();

    // A caller that builds only from its own images (`strict_images`) can use only the lines
    // `images` maps; the go and toolchain lines are minimums, so a newer usable line builds them.
    let usable: Vec<Line> = LINES
        .iter()
        .copied()
        .filter(|l| {
            !opts.strict_images || opts.images.contains_key(&format!("golang:{}.{}", l.0, l.1))
        })
        .collect();
    let newest = usable.first().copied().unwrap_or(NEWEST);

    // The toolchain line wins over the go line; an older go line builds with the newest Go.
    let asked = tool_version(src, &["go", "golang"])
        .or_else(|| {
            directive(&manifest, "toolchain").map(|v| {
                (
                    v.trim_start_matches("go").to_owned(),
                    "the toolchain line".into(),
                )
            })
        })
        .or_else(|| directive(&manifest, "go").map(|v| (v, "the go line".into())));
    let line = match &asked {
        None => {
            notes.push(format!(
                "Go {}.{}, the newest (no version named).",
                newest.0, newest.1
            ));
            newest
        }
        Some((req, from)) => {
            let minor = req
                .trim_start_matches(['v', 'V'])
                .strip_prefix("1.")
                .and_then(|r| r.split('.').next())
                .and_then(|m| m.parse::<u64>().ok());
            match minor {
                Some(m) if LINES.contains(&(1, m)) => {
                    // The oldest usable line at or above the one asked for (usable is newest
                    // first); none means the plan names the line asked for, which a strict
                    // caller then refuses.
                    let chosen = usable.iter().rev().copied().find(|l| l.1 >= m);
                    match chosen {
                        Some(l) if l.1 > m => {
                            notes.push(format!(
                                "Go 1.{m} from {from} (\"{req}\") is not available here; Go {}.{} builds it (Go builds older modules with a newer toolchain).",
                                l.0, l.1
                            ));
                            l
                        }
                        _ => {
                            notes.push(format!("Go 1.{m} from {from} (\"{req}\")."));
                            (1, m)
                        }
                    }
                }
                // Go builds older modules with a newer toolchain.
                Some(m) if m < LINES[LINES.len() - 1].1 => {
                    notes.push(format!(
                        "Go \"{req}\" from {from} is older than any supported image; Go {}.{} builds it.",
                        newest.0, newest.1
                    ));
                    newest
                }
                _ => {
                    return Err(Error::Unsupported(format!(
                        "Go \"{req}\" from {from} is not supported. Supported: 1.22 to 1.27."
                    )));
                }
            }
        }
    };
    let v = format!("{}.{}", line.0, line.1);

    // Which package to build.
    let target = if let Some(b) = &opts.build_command {
        notes.push("Build command set by the caller.".into());
        Target::Custom(b.trim().to_owned())
    } else if module.is_some() && has_main(src, "") {
        Target::Pkg(".".into())
    } else if module.is_none() {
        // A workspace: the one module folder with a main package.
        let used: Vec<String> = manifest
            .lines()
            .map(|l| {
                l.trim()
                    .trim_start_matches("use")
                    .trim()
                    .trim_matches(['(', ')'])
                    .trim()
            })
            .filter(|l| l.starts_with("./"))
            .map(|l| l.trim_start_matches("./").trim_end_matches('/').to_owned())
            .filter(|d| safe_path(d))
            .collect();
        let mains: Vec<&String> = used.iter().filter(|d| has_main(src, d)).collect();
        match mains.as_slice() {
            [] => {
                return Err(Error::Unsupported(
                    "No go.work module has a main package. Set a build command that writes /app/bin/server.".into(),
                ));
            }
            [one] => {
                notes.push(format!("Workspace: builds the main package in {one}."));
                Target::Pkg(format!("./{one}"))
            }
            [first, ..] => {
                notes.push(format!(
                    "Workspace: several modules have a main package; builds the first in go.work, {first}. Set a build command for another."
                ));
                Target::Pkg(format!("./{first}"))
            }
        }
    } else {
        let cmds: Vec<String> = src
            .list("cmd")
            .into_iter()
            .filter_map(|d| d.strip_suffix('/').map(str::to_owned))
            .filter(|d| safe_path(d) && has_main(src, &format!("cmd/{d}")))
            .collect();
        let refs: Vec<&String> = cmds.iter().collect();
        match refs.as_slice() {
            [one] => {
                notes.push(format!("Builds cmd/{one}."));
                Target::Pkg(format!("./cmd/{one}"))
            }
            [] => {
                return Err(Error::Unsupported(
                    "No main package was found at the module root or in cmd/. Set a build command."
                        .into(),
                ));
            }
            many => {
                // Prefer a conventional server command.
                match many
                    .iter()
                    .find(|c| ["server", "web", "api", "app"].contains(&c.as_str()))
                {
                    Some(c) => {
                        notes.push(format!("Several commands in cmd/: builds cmd/{c}."));
                        Target::Pkg(format!("./cmd/{c}"))
                    }
                    None => return Err(several("commands in cmd/", many)),
                }
            }
        }
    };
    let (build_cmd, from) = match target {
        Target::Pkg(pkg) => (
            format!("CGO_ENABLED=0 go build -trimpath -ldflags='-s -w' -o /app/bin/server {pkg}"),
            "/app/bin/server",
        ),
        Target::Custom(c) => (c, "/app/bin/server"),
    };

    let mut install_files = vec!["go.mod".to_owned()];
    if src.exists("go.sum") {
        install_files.push("go.sum".into());
    }
    let install = if module.is_some() && !src.exists("vendor") {
        Step::new("go mod download")
            .copying(install_files)
            .cached(&["/go/pkg/mod"])
    } else {
        Step::none()
    };

    let mut start = "/app/server".to_owned();
    if let Some(s) = crate::chosen_start(src, opts, &mut notes) {
        start = s;
    }
    notes.push(format!(
        "Runs on {RUNTIME_IMAGE} with the app's files next to the binary."
    ));

    Ok(Some(Plan {
        provider: "go".into(),
        runtime: Runtime {
            name: "go".into(),
            version: v.clone(),
        },
        base_image: format!("golang:{v}"),
        package_manager: "go".into(),
        env: BTreeMap::from([("GOTOOLCHAIN".to_owned(), "local".to_owned())]),
        tools: Vec::new(),
        setup: Vec::new(),
        install,
        build: Some(Step::new(build_cmd).cached(&["/go/pkg/mod", "/root/.cache/go-build"])),
        runtime_env: BTreeMap::new(),
        runtime_stage: Some(RuntimeStage {
            base_image: RUNTIME_IMAGE.into(),
            env: BTreeMap::new(),
            setup: vec![apt(&["ca-certificates", "tzdata"])],
            copy: vec![copy("/app", "/app"), copy(from, "/app/server")],
        }),
        port: Some(PORT),
        start,
        ignore: vec![".git".into()],
        notes,
    }))
}

enum Target {
    Pkg(String),
    Custom(String),
}

fn several(what: &str, names: &[&String]) -> Error {
    let list: Vec<&str> = names.iter().map(|s| s.as_str()).collect();
    Error::Unsupported(format!(
        "Several {what} ({}). Set a build command that writes /app/bin/server.",
        if list.is_empty() {
            "none with a main package".into()
        } else {
            list.join(", ")
        }
    ))
}

/// The value of a `go.mod` directive such as `go 1.23` or `toolchain go1.23.4`.
fn directive(gomod: &str, name: &str) -> Option<String> {
    gomod.lines().find_map(|l| {
        let mut w = l.split("//").next()?.split_whitespace();
        (w.next()? == name)
            .then(|| w.next().map(str::to_owned))
            .flatten()
    })
}

/// Whether folder `dir` holds a Go file of `package main`.
fn has_main(src: &dyn Source, dir: &str) -> bool {
    src.list(dir).iter().any(|f| {
        f.ends_with(".go")
            && !f.ends_with("_test.go")
            && src
                .read(&if dir.is_empty() {
                    f.clone()
                } else {
                    format!("{dir}/{f}")
                })
                .is_some_and(|c| is_main_file(&c))
    })
}

/// Whether a Go file declares `package main` and takes part in a normal build: the package
/// clause is read past comments (a comment may mention `package main`), and a file with a
/// `//go:build ignore` constraint is left out, as `go build` does.
fn is_main_file(c: &str) -> bool {
    let mut rest = c;
    loop {
        rest = rest.trim_start();
        if let Some(r) = rest.strip_prefix("//") {
            let (line, after) = r.split_once('\n').unwrap_or((r, ""));
            let l = line.trim();
            if let Some(expr) = l.strip_prefix("go:build") {
                if expr
                    .split(|c: char| !c.is_alphanumeric() && c != '_')
                    .any(|t| t == "ignore")
                {
                    return false;
                }
            }
            rest = after;
        } else if let Some(r) = rest.strip_prefix("/*") {
            rest = r.split_once("*/").map_or("", |(_, a)| a);
        } else {
            let mut w = rest.split_whitespace();
            return w.next() == Some("package")
                && w.next().map(|n| n.trim_end_matches(';')) == Some("main");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::MemSource;

    #[test]
    fn package_clause_ignores_comments_and_ignored_files() {
        assert!(is_main_file("// x\npackage main\n"));
        assert!(!is_main_file("/*\npackage main\n*/\npackage greeting\n"));
        assert!(!is_main_file("//go:build ignore\n\npackage main\n"));
        assert!(is_main_file("//go:build linux\n\npackage main\n"));
    }

    fn p(s: &MemSource) -> Result<Option<Plan>, Error> {
        plan(s, &Options::default())
    }

    #[test]
    fn root_main_package() {
        let s = MemSource::new()
            .file("go.mod", "module x\n\ngo 1.24.1\n")
            .file("go.sum", "")
            .file("main.go", "package main\n");
        let pl = p(&s).unwrap().unwrap();
        assert_eq!(pl.base_image, "golang:1.24");
        assert_eq!(pl.install.copy, ["go.mod", "go.sum"]);
        assert!(pl.build.unwrap().command.ends_with(" ."));
        let d = crate::dockerfile(&p(&s).unwrap().unwrap(), &Options::default());
        assert!(d.contains("FROM golang:1.24 AS build"));
        assert!(d.contains("COPY --from=build /app/bin/server /app/server"));
    }

    #[test]
    fn cmd_folders_and_toolchain() {
        let s = MemSource::new()
            .file("go.mod", "module x\ngo 1.21\ntoolchain go1.25.3\n")
            .file("cmd/server/main.go", "package main\n")
            .file("cmd/worker/main.go", "package main\n")
            .file("cmd/common/x.go", "package common\n");
        let pl = p(&s).unwrap().unwrap();
        assert_eq!(pl.runtime.version, "1.25");
        assert!(pl.build.unwrap().command.ends_with("./cmd/server"));
        let s = MemSource::new()
            .file("go.mod", "module x\ngo 1.18\n")
            .file("cmd/a/main.go", "package main\n")
            .file("cmd/b/main.go", "package main\n");
        assert!(matches!(p(&s), Err(Error::Unsupported(_))));
    }

    #[test]
    fn old_go_line_uses_newest() {
        let s = MemSource::new()
            .file("go.mod", "module x\ngo 1.16\n")
            .file("main.go", "package main\n");
        assert_eq!(p(&s).unwrap().unwrap().runtime.version, "1.27");
        let s = MemSource::new()
            .file("go.mod", "module x\ngo 1.40\n")
            .file("main.go", "package main\n");
        assert!(p(&s).is_err());
    }

    #[test]
    fn strict_images_use_a_mapped_line() {
        let opts = Options {
            strict_images: true,
            images: ["golang:1.25", "golang:1.26", "debian:trixie-slim"]
                .iter()
                .map(|i| (i.to_string(), format!("mirror/{i}")))
                .collect(),
            ..Options::default()
        };
        let v = |gomod: &str| {
            let s = MemSource::new()
                .file("go.mod", gomod)
                .file("main.go", "package main\n");
            crate::plan(&s, &opts).map(|p| p.runtime.version)
        };
        assert_eq!(v("module x\ngo 1.23\n"), Ok("1.25".into()));
        assert_eq!(v("module x\ngo 1.26.1\n"), Ok("1.26".into()));
        assert_eq!(v("module x\n"), Ok("1.26".into()));
        assert_eq!(v("module x\ngo 1.16\n"), Ok("1.26".into()));
        assert_eq!(
            v("module x\ngo 1.21\ntoolchain go1.25.3\n"),
            Ok("1.25".into())
        );
        assert!(matches!(
            v("module x\ngo 1.27\n"),
            Err(Error::Unsupported(_))
        ));
        // Without strict images every line stays usable.
        let s = MemSource::new()
            .file("go.mod", "module x\ngo 1.23\n")
            .file("main.go", "package main\n");
        assert_eq!(p(&s).unwrap().unwrap().runtime.version, "1.23");
    }

    #[test]
    fn workspace() {
        let s = MemSource::new()
            .file("go.work", "go 1.23\n\nuse (\n\t./api\n\t./shared\n)\n")
            .file("api/go.mod", "")
            .file("api/main.go", "package main\n")
            .file("shared/s.go", "package shared\n");
        let pl = p(&s).unwrap().unwrap();
        assert!(pl.build.unwrap().command.ends_with("./api"));
        assert!(pl.install.is_empty());
    }
}
