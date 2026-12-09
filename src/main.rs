//! The `ploypack` command.
//!
//! Exit codes: 0 done, 1 no supported language found (a platform can fall back to another
//! builder), 2 found but cannot be built (the message says why), 64 wrong usage.

use std::path::PathBuf;
use std::process::ExitCode;

use ploypack::{DirSource, Error, Options};

const USAGE: &str = "\
ploypack: detect how to build an app and write a plain Dockerfile for it.

Usage:
  ploypack plan [DIR] [OPTIONS]          print the build plan as JSON
  ploypack dockerfile [DIR] [OPTIONS]    print the Dockerfile
  ploypack generate [DIR] [OPTIONS]      write DIR/.ploypack/Dockerfile and Dockerfile.dockerignore

Then build with: docker build -f DIR/.ploypack/Dockerfile DIR

Options:
  --build-cmd CMD        replace the detected build command
  --start-cmd CMD        replace the detected start command
  --node-version VER     replace the detected Node.js version (22, 24, >=22, ...)
  --image FROM=TO        use image TO wherever the plan names FROM (repeatable)
  --images FILE          read FROM=TO pairs from a JSON object of image names,
                         - for stdin
  --strict-images        refuse (exit 2) a plan that needs an image not mapped
  --cache-key KEY        keep the app's own build caches under this key
  --out DIR              folder for generate (default: DIR/.ploypack)
  -h, --help             show this help
  -V, --version          show the version
";

fn main() -> ExitCode {
    match run(std::env::args().skip(1).collect()) {
        Ok(()) => ExitCode::SUCCESS,
        Err((code, msg)) => {
            eprintln!("ploypack: {msg}");
            ExitCode::from(code)
        }
    }
}

fn run(args: Vec<String>) -> Result<(), (u8, String)> {
    let usage = |m: &str| (64, format!("{m}\n\n{USAGE}"));
    let mut it = args.into_iter();
    let cmd = match it.next().as_deref() {
        Some("-h" | "--help") | None => {
            print!("{USAGE}");
            return Ok(());
        }
        Some("-V" | "--version") => {
            println!("ploypack {}", ploypack::VERSION);
            return Ok(());
        }
        Some(c @ ("plan" | "dockerfile" | "generate")) => c.to_owned(),
        Some(c) => return Err(usage(&format!("unknown command {c:?}"))),
    };
    let mut dir: Option<PathBuf> = None;
    let mut out: Option<PathBuf> = None;
    let mut opts = Options::default();
    while let Some(a) = it.next() {
        let mut value = |name: &str| {
            it.next()
                .ok_or_else(|| usage(&format!("{name} needs a value")))
        };
        match a.as_str() {
            "--build-cmd" => opts.build_command = Some(value(&a)?),
            "--start-cmd" => opts.start_command = Some(value(&a)?),
            "--node-version" => opts.node_version = Some(value(&a)?),
            "--cache-key" => opts.cache_key = Some(value(&a)?),
            "--out" => out = Some(value(&a)?.into()),
            "--image" => {
                let v = value(&a)?;
                let (from, to) = v
                    .split_once('=')
                    .filter(|(f, t)| !f.is_empty() && !t.is_empty())
                    .ok_or_else(|| usage("--image takes FROM=TO"))?;
                opts.images.insert(from.into(), to.into());
            }
            "--images" => {
                let f = value(&a)?;
                let text = if f == "-" {
                    std::io::read_to_string(std::io::stdin())
                } else {
                    std::fs::read_to_string(&f)
                }
                .map_err(|e| (74, format!("{f}: {e}")))?;
                let map: std::collections::BTreeMap<String, String> = serde_json::from_str(&text)
                    .map_err(|e| {
                    usage(&format!("--images {f}: not a JSON object of strings: {e}"))
                })?;
                opts.images.extend(map);
            }
            "--strict-images" => opts.strict_images = true,
            "-h" | "--help" => {
                print!("{USAGE}");
                return Ok(());
            }
            s if s.starts_with('-') => return Err(usage(&format!("unknown option {s:?}"))),
            s if dir.is_none() => dir = Some(s.into()),
            s => return Err(usage(&format!("unexpected argument {s:?}"))),
        }
    }
    let dir = dir.unwrap_or_else(|| ".".into());
    if !dir.is_dir() {
        return Err((64, format!("{} is not a folder", dir.display())));
    }
    let src = DirSource::new(&dir);
    let plan = ploypack::plan(&src, &opts).map_err(|e| match e {
        Error::NotDetected => (1, e.to_string()),
        Error::Unsupported(_) => (2, e.to_string()),
        Error::InvalidOption(_) => (64, e.to_string()),
    })?;
    match cmd.as_str() {
        "plan" => println!(
            "{}",
            serde_json::to_string_pretty(&plan).expect("plan serializes")
        ),
        "dockerfile" => print!("{}", ploypack::dockerfile(&plan, &opts)),
        _ => {
            let out = out.unwrap_or_else(|| dir.join(".ploypack"));
            // Keep the output folder out of the image when it sits inside the app.
            let rel = out
                .strip_prefix(&dir)
                .ok()
                .and_then(|p| p.to_str())
                .filter(|p| !p.is_empty())
                .map(str::to_owned);
            let extra: Vec<&str> = rel.as_deref().into_iter().collect();
            let io = |e: std::io::Error| (74, format!("{}: {e}", out.display()));
            std::fs::create_dir_all(&out).map_err(io)?;
            std::fs::write(out.join("Dockerfile"), ploypack::dockerfile(&plan, &opts))
                .map_err(io)?;
            std::fs::write(
                out.join("Dockerfile.dockerignore"),
                ploypack::dockerignore(&src, &plan, &extra),
            )
            .map_err(io)?;
            for n in &plan.notes {
                eprintln!("ploypack: {n}");
            }
            println!("{}", out.join("Dockerfile").display());
        }
    }
    Ok(())
}
