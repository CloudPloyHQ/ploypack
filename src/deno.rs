//! Deno apps: a `deno.json` or `deno.jsonc`.

use std::collections::BTreeMap;

use crate::plan::{Plan, Runtime, Step};
use crate::source::Source;
use crate::util::{first_line, safe_path, tool_version};
use crate::{Error, Options};

/// The Deno image publishes exact versions only; bump this with Deno releases.
const DEFAULT: &str = "2.9.9";
const PORT: u16 = 8000;

pub fn plan(src: &dyn Source, opts: &Options) -> Result<Option<Plan>, Error> {
    let Some(file) = ["deno.json", "deno.jsonc"]
        .into_iter()
        .find(|f| src.exists(f))
    else {
        return Ok(None);
    };
    let mut notes = Vec::new();
    let config = src.read(file).unwrap_or_default();

    let asked = src
        .read(".deno-version")
        .and_then(|s| first_line(&s))
        .map(|v| (v, ".deno-version".to_owned()))
        .or_else(|| tool_version(src, &["deno"]));
    let version = match asked {
        None => {
            notes.push(format!("Deno {DEFAULT}, the default."));
            DEFAULT.to_owned()
        }
        Some((v, from)) => {
            let v = v.trim_start_matches('v').to_owned();
            let parts: Vec<&str> = v.split('.').collect();
            let exact = parts.len() == 3
                && parts
                    .iter()
                    .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()));
            if exact && parts[0] == "2" {
                notes.push(format!("Deno {v} from {from}."));
                v
            } else if parts.first() == Some(&"2") || parts.first() == Some(&"1") {
                notes.push(format!(
                    "Deno \"{v}\" from {from}: Deno {DEFAULT} builds it."
                ));
                DEFAULT.to_owned()
            } else {
                return Err(Error::Unsupported(format!(
                    "Deno \"{v}\" from {from} is not supported. Supported: 2.x."
                )));
            }
        }
    };

    let has_task = |t: &str| {
        let compact: String = config.chars().filter(|c| !c.is_whitespace()).collect();
        compact.contains(&format!("\"{t}\":")) && compact.contains("\"tasks\":")
    };
    let start = if let Some(s) = crate::chosen_start(src, opts, &mut notes) {
        s
    } else if has_task("start") {
        notes.push("Start runs the start task.".into());
        "deno task start".into()
    } else if let Some(f) = [
        "main.ts",
        "main.js",
        "server.ts",
        "index.ts",
        "mod.ts",
        "src/main.ts",
    ]
    .iter()
    .find(|f| src.exists(f) && safe_path(f))
    {
        notes.push(format!("Starts {f} with all permissions."));
        format!("deno run -A {f}")
    } else {
        return Err(crate::no_start("Deno"));
    };

    let build = if let Some(b) = &opts.build_command {
        Some(Step::new(b.trim()))
    } else if has_task("build") {
        notes.push("Build runs the build task.".into());
        Some(Step::new("deno task build"))
    } else {
        None
    };
    let frozen = if src.exists("deno.lock") {
        " --frozen"
    } else {
        ""
    };

    Ok(Some(Plan {
        provider: "deno".into(),
        runtime: Runtime {
            name: "deno".into(),
            version: version.clone(),
        },
        base_image: format!("denoland/deno:{version}"),
        package_manager: "deno".into(),
        env: BTreeMap::from([("DENO_NO_UPDATE_CHECK".to_owned(), "1".to_owned())]),
        tools: Vec::new(),
        setup: Vec::new(),
        install: Step::new(format!("deno install{frozen}")),
        build,
        runtime_env: BTreeMap::new(),
        runtime_stage: None,
        port: Some(PORT),
        start,
        ignore: vec![".git".into(), "node_modules".into()],
        notes,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::MemSource;

    #[test]
    fn deno_app() {
        let s = MemSource::new()
            .file(
                "deno.json",
                "{ \"tasks\": { \"start\": \"deno run -A main.ts\" } }",
            )
            .file("main.ts", "");
        let pl = plan(&s, &Options::default()).unwrap().unwrap();
        assert_eq!(pl.base_image, "denoland/deno:2.9.9");
        assert_eq!(pl.start, "deno task start");
        let s = MemSource::new()
            .file("deno.jsonc", "{}")
            .file(".deno-version", "2.1.4\n")
            .file("main.ts", "");
        let pl = plan(&s, &Options::default()).unwrap().unwrap();
        assert_eq!(pl.base_image, "denoland/deno:2.1.4");
        assert_eq!(pl.start, "deno run -A main.ts");
        let s = MemSource::new()
            .file("deno.json", "{}")
            .file(".deno-version", "2.1.4; rm\n")
            .file("main.ts", "");
        assert_eq!(
            plan(&s, &Options::default())
                .unwrap()
                .unwrap()
                .runtime
                .version,
            DEFAULT
        );
    }
}
