//! Static sites, served by Caddy: a folder with an `index.html` (or a `Staticfile` naming
//! one), and single-page apps that a Node build writes to a folder.

use std::collections::BTreeMap;

use crate::plan::{Plan, Runtime, RuntimeStage, Step, copy};
use crate::source::Source;
use crate::util::safe_path;
use crate::{Error, Options};

pub const CADDY: &str = "caddy:2-alpine";
pub const PORT: u16 = 8080;
const CADDY_START: &str = "caddy run --config /etc/caddy/Caddyfile --adapter caddyfile";

/// Writes `/etc/caddy/Caddyfile`: serve `root` on `PORT`; a single-page app falls back to
/// `/index.html` for unknown paths.
pub fn caddyfile(root: &str, spa: bool) -> String {
    let try_files = if spa {
        "try_files {path} {path}/ /index.html"
    } else {
        "try_files {path} {path}/ {path}.html"
    };
    let lines = [
        "{",
        "  admin off",
        "}",
        ":{$PORT:8080} {",
        &format!("  root * {root}"),
        "  encode zstd gzip",
        &format!("  {try_files}"),
        "  file_server",
        "}",
    ];
    let quoted: Vec<String> = lines.iter().map(|l| format!("'{l}'")).collect();
    format!("printf '%s\\n' {} > /etc/caddy/Caddyfile", quoted.join(" "))
}

/// A plain folder of files.
pub fn plan(src: &dyn Source, opts: &Options) -> Result<Option<Plan>, Error> {
    let mut notes = Vec::new();
    let root = match src.read("Staticfile").and_then(|s| {
        s.lines().find_map(|l| {
            l.strip_prefix("root:").map(|v| {
                v.trim()
                    .trim_matches(['"', '\''])
                    .trim_end_matches('/')
                    .to_owned()
            })
        })
    }) {
        Some(r) if r.is_empty() || r == "." => {
            notes.push("Static site: the Staticfile serves the app root.".into());
            ".".to_owned()
        }
        Some(r) if safe_path(&r) => {
            notes.push(format!("Static site: the Staticfile root is {r}."));
            r
        }
        Some(r) => {
            return Err(Error::Unsupported(format!(
                "The Staticfile root \"{r}\" is not a plain folder inside the app."
            )));
        }
        None if src.exists("index.html") => {
            notes.push("Static site: index.html at the app root.".into());
            ".".to_owned()
        }
        None => return Ok(None),
    };
    let served = if root == "." {
        "/app".to_owned()
    } else {
        format!("/app/{root}")
    };
    notes.push("Caddy serves the files on PORT.".into());
    let mut start = CADDY_START.to_owned();
    if let Some(s) = crate::chosen_start(src, opts, &mut notes) {
        start = s;
    }
    Ok(Some(Plan {
        provider: "static".into(),
        runtime: Runtime {
            name: "caddy".into(),
            version: "2".into(),
        },
        base_image: CADDY.into(),
        package_manager: "none".into(),
        env: BTreeMap::new(),
        tools: Vec::new(),
        setup: vec![caddyfile(&served, false)],
        install: Step::none(),
        build: opts.build_command.as_ref().map(|b| Step::new(b.trim())),
        runtime_env: BTreeMap::new(),
        runtime_stage: None,
        port: Some(PORT),
        start,
        ignore: vec![".git".into()],
        notes,
    }))
}

/// Turns a Node build plan into a static site: the build runs in Node, and Caddy serves
/// `out_dir` from a small image.
pub fn from_node(mut plan: Plan, out_dir: &str) -> Plan {
    plan.provider = "static".into();
    plan.notes.push(format!(
        "Single-page or static build: Caddy serves {out_dir} on PORT, unknown paths fall back to /index.html."
    ));
    plan.runtime_stage = Some(RuntimeStage {
        base_image: CADDY.into(),
        env: BTreeMap::new(),
        setup: vec![caddyfile("/srv", true)],
        copy: vec![copy(&format!("/app/{out_dir}"), "/srv")],
    });
    plan.runtime_env.clear();
    plan.port = Some(PORT);
    plan.start = CADDY_START.into();
    plan
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::MemSource;

    #[test]
    fn index_html_and_staticfile() {
        let s = MemSource::new().file("index.html", "<h1>hi</h1>");
        let p = plan(&s, &Options::default()).unwrap().unwrap();
        assert_eq!(p.base_image, "caddy:2-alpine");
        assert!(p.setup[0].contains("'  root * /app'"));
        assert!(p.install.is_empty());
        let d = crate::dockerfile(&p, &Options::default());
        assert!(d.contains("COPY . .\n"));
        assert!(d.contains("EXPOSE 8080"));
        let s = MemSource::new()
            .file("Staticfile", "root: hello\n")
            .file("hello/index.html", "");
        let p = plan(&s, &Options::default()).unwrap().unwrap();
        assert!(p.setup[0].contains("root * /app/hello"));
        let s = MemSource::new().file("Staticfile", "root: ../etc\n");
        assert!(plan(&s, &Options::default()).is_err());
        assert_eq!(plan(&MemSource::new(), &Options::default()), Ok(None));
    }

    #[test]
    fn caddyfile_is_quoted() {
        let c = caddyfile("/srv", true);
        assert!(c.starts_with("printf '%s\\n' '{' '  admin off' '}' ':{$PORT:8080} {'"));
        assert!(c.contains("'  try_files {path} {path}/ /index.html'"));
        assert!(c.ends_with("> /etc/caddy/Caddyfile"));
    }
}
