//! Elixir apps: a `mix.exs`. Built as a Mix release; Phoenix apps get their assets deployed
//! and the server switched on.

use std::collections::BTreeMap;

use crate::plan::{Plan, Runtime, Step};
use crate::source::Source;
use crate::util::{apt, first_line, safe_name, tool_version};
use crate::version::{Line, pick};
use crate::{Error, Options};

const LINES: [Line; 5] = [(1, 19), (1, 18), (1, 17), (1, 16), (1, 15)];
const DEFAULT: Line = (1, 18);
const NIFS: [&str; 5] = [
    "bcrypt_elixir",
    "argon2_elixir",
    "exqlite",
    "comeonin",
    "rustler",
];

pub fn plan(src: &dyn Source, opts: &Options) -> Result<Option<Plan>, Error> {
    let Some(mix) = src.read("mix.exs") else {
        return Ok(None);
    };
    let lock = src.read("mix.lock").unwrap_or_default();
    let mut notes = Vec::new();

    let asked = src
        .read(".elixir-version")
        .and_then(|s| first_line(&s))
        .map(|v| (v, ".elixir-version".to_owned()))
        .or_else(|| tool_version(src, &["elixir"]))
        .or_else(|| {
            mix.lines().find_map(|l| {
                let l = l.trim();
                let v = l
                    .strip_prefix("elixir:")?
                    .trim()
                    .trim_end_matches(',')
                    .trim_matches('"');
                Some((v.to_owned(), "mix.exs".to_owned()))
            })
        });
    let line = match &asked {
        None => DEFAULT,
        Some((req, from)) => {
            // `1.17.3-otp-27`: the Elixir part.
            let req_v = req.split("-otp").next().unwrap_or(req);
            match pick(req_v, &LINES, DEFAULT, &[]) {
                Ok(l) => {
                    notes.push(format!("Elixir {}.{} from {from} (\"{req}\").", l.0, l.1));
                    l
                }
                Err(r) => {
                    return Err(Error::Unsupported(format!(
                        "Elixir \"{r}\" from {from} is not supported. Supported: 1.15 to 1.19."
                    )));
                }
            }
        }
    };
    if asked.is_none() {
        notes.push(format!("Elixir {}.{}, the default.", DEFAULT.0, DEFAULT.1));
    }
    let v = format!("{}.{}", line.0, line.1);

    let app = mix
        .lines()
        .find_map(|l| {
            l.trim().strip_prefix("app:").map(|a| {
                a.trim()
                    .trim_start_matches(':')
                    .trim_end_matches(',')
                    .to_owned()
            })
        })
        .filter(|a| {
            safe_name(a)
                && a.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        })
        .ok_or_else(|| Error::Unsupported("mix.exs has no app name ploypack can read.".into()))?;
    let phoenix = mix.contains(":phoenix,") || mix.contains(":phoenix ");

    // The slim image has no CA bundle, which Hex needs over HTTPS.
    let mut pkgs: Vec<&str> = vec!["ca-certificates"];
    if lock.contains(":git,") {
        pkgs.push("git");
    }
    if NIFS.iter().any(|n| lock.contains(&format!("\"{n}\""))) {
        pkgs.push("build-essential");
        notes.push("A dependency compiles native code: build-essential is installed.".into());
    }
    let mut setup = vec![apt(&pkgs)];
    setup.push("mix local.hex --force && mix local.rebar --force".into());

    let mut copy = vec!["mix.exs".to_owned()];
    if !lock.is_empty() {
        copy.push("mix.lock".into());
    }
    if src.exists("config") {
        copy.push("config/".into());
    }
    let install = Step::new("mix deps.get --only prod && mix deps.compile")
        .copying(copy)
        .cached(&["/root/.hex", "/root/.cache/rebar3"]);

    let assets = phoenix && mix.contains("assets.deploy");
    let build_cmd = match &opts.build_command {
        Some(b) => b.trim().to_owned(),
        None if assets => {
            notes.push("Phoenix: compile, assets.deploy, then a Mix release.".into());
            "mix compile && mix assets.deploy && mix release".into()
        }
        None => {
            notes.push("Builds a Mix release.".into());
            "mix release".into()
        }
    };
    let mut start = format!("/app/_build/prod/rel/{app}/bin/{app} start");
    if let Some(s) = crate::chosen_start(src, opts, &mut notes) {
        start = s;
    }
    let mut runtime_env = BTreeMap::new();
    if phoenix {
        runtime_env.insert("PHX_SERVER".into(), "true".into());
        notes
            .push("Phoenix needs SECRET_KEY_BASE (and DATABASE_URL with Ecto) at run time.".into());
    }

    Ok(Some(Plan {
        provider: "elixir".into(),
        runtime: Runtime {
            name: "elixir".into(),
            version: v.clone(),
        },
        base_image: format!("elixir:{v}-slim"),
        package_manager: "mix".into(),
        env: BTreeMap::from([
            ("MIX_ENV".to_owned(), "prod".to_owned()),
            ("LANG".to_owned(), "C.UTF-8".to_owned()),
        ]),
        tools: Vec::new(),
        setup,
        install,
        build: Some(Step::new(build_cmd)),
        runtime_env,
        runtime_stage: None,
        port: Some(4000),
        start,
        ignore: vec![
            ".git".into(),
            "_build".into(),
            "deps".into(),
            ".elixir_ls".into(),
        ],
        notes,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::MemSource;

    #[test]
    fn phoenix_release() {
        let s = MemSource::new()
            .file(
                "mix.exs",
                "def project do\n  [\n    app: :hello,\n    elixir: \"~> 1.15\",\n  ]\nend\ndefp deps, do: [{:phoenix, \"~> 1.7\"}]\ndefp aliases, do: [\"assets.deploy\": []]\n",
            )
            .file("mix.lock", "%{\"bcrypt_elixir\": {}}")
            .file(".elixir-version", "1.19\n")
            .dir("config");
        let pl = plan(&s, &Options::default()).unwrap().unwrap();
        assert_eq!(pl.base_image, "elixir:1.19-slim");
        assert_eq!(pl.install.copy, ["mix.exs", "mix.lock", "config/"]);
        assert_eq!(
            pl.build.unwrap().command,
            "mix compile && mix assets.deploy && mix release"
        );
        assert_eq!(pl.start, "/app/_build/prod/rel/hello/bin/hello start");
        assert_eq!(pl.runtime_env["PHX_SERVER"], "true");
        assert!(pl.setup[0].contains("build-essential"));
    }

    #[test]
    fn bad_app_name() {
        let s = MemSource::new().file("mix.exs", "app: :\"x; rm\",\n");
        assert!(plan(&s, &Options::default()).is_err());
    }
}
