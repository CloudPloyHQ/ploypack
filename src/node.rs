//! Node.js and Bun apps: anything with a `package.json` at its root.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::plan::{Plan, Runtime, Step};
use crate::source::Source;
use crate::version::{self, NODE_DEFAULT, NODE_EOL};
use crate::{Error, Options};

/// Corepack is not bundled with Node from 25 on, so it is installed from npm: 0.34 needs
/// ^20.10 || ^22.11 || >=24, and 0.33 still runs on Node 18.
fn corepack(node_major: u64) -> &'static str {
    if node_major < 20 {
        "corepack@0.33"
    } else {
        "corepack@0.34"
    }
}

const LOCKFILES: [(&str, Pm); 6] = [
    ("bun.lock", Pm::Bun),
    ("bun.lockb", Pm::Bun),
    ("pnpm-lock.yaml", Pm::Pnpm),
    ("yarn.lock", Pm::Yarn),
    ("package-lock.json", Pm::Npm),
    ("npm-shrinkwrap.json", Pm::Npm),
];

/// Files that affect dependency installation, copied in before it so the install layer stays
/// cached while only source files change.
const INSTALL_FILES: [&str; 11] = [
    "package.json",
    "package-lock.json",
    "npm-shrinkwrap.json",
    "pnpm-lock.yaml",
    "yarn.lock",
    "bun.lock",
    "bun.lockb",
    ".npmrc",
    ".yarnrc",
    ".yarnrc.yml",
    "bunfig.toml",
];

/// Entry files tried, in order, when there is no start script and no `main`.
const ENTRY_FILES: [&str; 8] = [
    "server.js",
    "index.js",
    "app.js",
    "main.js",
    "server.mjs",
    "index.mjs",
    "src/server.js",
    "src/index.js",
];
const BUN_ENTRY_FILES: [&str; 4] = ["index.ts", "server.ts", "src/index.ts", "src/server.ts"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pm {
    Npm,
    Pnpm,
    Yarn,
    Bun,
}

impl Pm {
    fn name(self) -> &'static str {
        match self {
            Pm::Npm => "npm",
            Pm::Pnpm => "pnpm",
            Pm::Yarn => "yarn",
            Pm::Bun => "bun",
        }
    }

    fn parse(s: &str) -> Option<Pm> {
        Some(match s {
            "npm" => Pm::Npm,
            "pnpm" => Pm::Pnpm,
            "yarn" => Pm::Yarn,
            "bun" => Pm::Bun,
            _ => return None,
        })
    }

    fn run(self, script: &str) -> String {
        format!("{} run {script}", self.name())
    }

    /// Runs a binary from the app's own dependencies.
    fn exec(self, bin: &str) -> String {
        match self {
            Pm::Npm => format!("npx --no-install {bin}"),
            Pm::Pnpm => format!("pnpm exec {bin}"),
            Pm::Yarn => format!("yarn {bin}"),
            Pm::Bun => format!("bun x {bin}"),
        }
    }
}

struct Manager {
    pm: Pm,
    /// The version the app asks for, when it names one.
    pinned: Option<String>,
    /// Corepack reads the `packageManager` field by itself; other sources need a
    /// `corepack prepare`.
    from_field: bool,
    /// Yarn 2 or later.
    berry: bool,
    lock: Option<&'static str>,
    why: String,
}

/// Files that mark an app as another language's, with Node only for its assets.
const OTHER_LANGUAGES: [&str; 10] = [
    "composer.json",
    "Gemfile",
    "manage.py",
    "requirements.txt",
    "pyproject.toml",
    "go.mod",
    "mix.exs",
    "Cargo.toml",
    "pom.xml",
    "build.gradle",
];

pub fn plan(src: &dyn Source, opts: &Options) -> Result<Option<Plan>, Error> {
    if !src.exists("package.json") {
        return Ok(None);
    }
    let raw = src.read("package.json").ok_or_else(|| {
        Error::Unsupported("package.json could not be read (too large, or not a file).".into())
    })?;
    let pkg: Value = serde_json::from_str(&raw)
        .map_err(|e| Error::Unsupported(format!("package.json is not valid JSON: {e}.")))?;
    if !pkg.is_object() {
        return Err(Error::Unsupported(
            "package.json is not a JSON object.".into(),
        ));
    }

    // Front-end tooling inside another language's app (Laravel, Rails, Django with Vite):
    // without a real Node server, the app belongs to that language's provider.
    let node_server = pkg["scripts"]["start"]
        .as_str()
        .is_some_and(|s| !s.trim().is_empty() && !is_dev_server(s));
    if !node_server && OTHER_LANGUAGES.iter().any(|f| src.exists(f)) {
        return Ok(None);
    }

    let mut notes = Vec::new();
    let m = manager(src, &pkg)?;
    notes.push(m.why.clone());

    let has_dep = |name: &str| {
        ["dependencies", "devDependencies"]
            .iter()
            .any(|k| pkg[k].get(name).is_some())
    };
    let script = |name: &str| {
        pkg["scripts"][name]
            .as_str()
            .filter(|s| !s.trim().is_empty())
    };

    // Runtime and base image.
    let (runtime, base_image) = if m.pm == Pm::Bun {
        notes.push("Bun runs the app (oven/bun:1-slim).".into());
        (rt("bun", "1"), "oven/bun:1-slim".to_owned())
    } else {
        let (major, why) = node_version(src, &pkg, opts)?;
        notes.push(why);
        if NODE_EOL.contains(&major) {
            notes.push(format!(
                "Node {major} is past its end of life and gets no security fixes; move to Node {NODE_DEFAULT} or later."
            ));
        }
        (rt("node", &major.to_string()), format!("node:{major}-slim"))
    };

    let mut env = BTreeMap::new();
    env.insert("NPM_CONFIG_UPDATE_NOTIFIER".into(), "false".into());
    env.insert("NPM_CONFIG_FUND".into(), "false".into());

    // Corepack provides pnpm and Yarn at the version the app asks for.
    let mut setup = Vec::new();
    let prisma = (has_dep("prisma") || has_dep("@prisma/client"))
        && (src.exists("prisma") || pkg["prisma"]["schema"].is_string());
    let mut apt: Vec<&str> = Vec::new();
    if let Some(module) = native_module(src) {
        apt.extend(["python3", "make", "g++"]);
        notes.push(format!(
            "{module} may compile native code: python3, make and g++ are installed."
        ));
    }
    if prisma {
        apt.push("openssl");
        notes
            .push("Prisma: openssl is installed and prisma generate runs before the build.".into());
    }
    if !apt.is_empty() {
        setup.push(format!(
            "apt-get update && apt-get install -y --no-install-recommends {} && rm -rf /var/lib/apt/lists/*",
            apt.join(" ")
        ));
    }
    if matches!(m.pm, Pm::Pnpm | Pm::Yarn) {
        env.insert("COREPACK_ENABLE_DOWNLOAD_PROMPT".into(), "0".into());
        let major = runtime.version.parse().unwrap_or(NODE_DEFAULT);
        let mut cmd = format!("npm install -g {} && corepack enable", corepack(major));
        let pm = m.pm.name();
        match (&m.pinned, m.from_field) {
            (_, true) => {}
            (Some(v), false) if corepack_spec(v) => {
                cmd.push_str(&format!(" && corepack prepare '{pm}@{v}' --activate"));
            }
            (Some(v), false) => notes.push(format!(
                "{pm} \"{v}\" is not a version Corepack takes; its default {pm} is used."
            )),
            (None, false) => {
                let from_lock = match m.pm {
                    Pm::Pnpm => pnpm_for_lockfile(src),
                    _ if m.berry => yarn_for_lockfile(src),
                    _ => None,
                };
                if let Some(v) = from_lock {
                    cmd.push_str(&format!(" && corepack prepare {pm}@{v} --activate"));
                    notes.push(format!(
                        "{pm} {v} matches the lockfile format (no packageManager field)."
                    ));
                }
            }
        }
        setup.push(cmd);
    }

    // Dependencies.
    let full_copy = full_copy_reason(src, &pkg);
    let copy = match &full_copy {
        Some(why) => {
            notes.push(format!("The whole app is copied before installing: {why}."));
            Vec::new()
        }
        None => {
            let mut c: Vec<String> = INSTALL_FILES
                .iter()
                .filter(|f| src.exists(f))
                .map(|f| (*f).to_owned())
                .collect();
            if m.berry && src.exists(".yarn") {
                c.push(".yarn/".into());
            }
            c
        }
    };
    let locked = m.lock.is_some();
    let (install_cmd, caches) = match (m.pm, locked) {
        (Pm::Npm, true) => ("npm ci", vec!["/root/.npm"]),
        (Pm::Npm, false) => ("npm install", vec!["/root/.npm"]),
        (Pm::Pnpm, true) => (
            "pnpm install --frozen-lockfile",
            vec!["/root/.local/share/pnpm/store"],
        ),
        (Pm::Pnpm, false) => ("pnpm install", vec!["/root/.local/share/pnpm/store"]),
        // Plug'n'Play reads packages straight from Yarn's global cache, so that cache must
        // stay in the image: no cache mount then.
        (Pm::Yarn, true) if m.berry => ("yarn install --immutable", berry_cache(src)),
        (Pm::Yarn, false) if m.berry => ("yarn install", berry_cache(src)),
        (Pm::Yarn, true) => (
            "yarn install --frozen-lockfile",
            vec!["/usr/local/share/.cache/yarn"],
        ),
        (Pm::Yarn, false) => ("yarn install", vec!["/usr/local/share/.cache/yarn"]),
        // Hoisted, as npm lays packages out: Bun's isolated layout (its default for new
        // lockfiles) breaks tools that resolve their own dependencies' subpaths, such as Vite.
        (Pm::Bun, true) => (
            "bun install --frozen-lockfile --linker hoisted",
            vec!["/root/.bun/install/cache"],
        ),
        (Pm::Bun, false) => (
            "bun install --linker hoisted",
            vec!["/root/.bun/install/cache"],
        ),
    };
    if !locked {
        notes.push("No lockfile: dependency versions can change between builds.".into());
    }
    let install = Step {
        copy,
        command: install_cmd.into(),
        caches: caches.into_iter().map(String::from).collect(),
    };

    // Framework hints.
    let next = has_dep("next");
    let nuxt = has_dep("nuxt");
    if next {
        env.insert("NEXT_TELEMETRY_DISABLED".into(), "1".into());
    }

    // Build.
    let build_cmd = match (&opts.build_command, script("build")) {
        (Some(c), _) => {
            notes.push("Build command set by the caller.".into());
            Some(c.trim().to_owned())
        }
        (None, Some(_)) => {
            notes.push("Build runs the \"build\" script.".into());
            Some(m.pm.run("build"))
        }
        (None, None) => None,
    };
    let build_cmd = if prisma && opts.build_command.is_none() {
        let generate = m.pm.exec("prisma generate");
        Some(match build_cmd {
            Some(b) => format!("{generate} && {b}"),
            None => generate,
        })
    } else {
        build_cmd
    };
    let build = build_cmd.map(|command| Step {
        copy: Vec::new(),
        command,
        caches: if next {
            vec!["/app/.next/cache".into()]
        } else {
            Vec::new()
        },
    });

    // Start.
    let runner = if m.pm == Pm::Bun { "bun" } else { "node" };
    let chosen = crate::chosen_start(src, opts, &mut notes);
    let start_script = script("start");
    let dev_start = start_script.is_some_and(is_dev_server);
    if dev_start {
        notes.push("The \"start\" script runs a development server, so it is not used.".into());
    }
    let next_export = next && next_output(src, "export");
    let standalone = next
        && chosen.is_none()
        && build.is_some()
        && start_script
            .is_none_or(|s| dev_start || s.split_whitespace().take(2).eq(["next", "start"]))
        && next_output(src, "standalone");
    let build = match build {
        Some(mut b) if standalone => {
            b.command.push_str(" && cp -r .next/static .next/standalone/.next/static && if [ -d public ]; then cp -r public .next/standalone/public; fi");
            Some(b)
        }
        b => b,
    };
    // Frameworks whose build is a server, not a folder of files.
    let nitro = has_dep("nitro") || has_dep("nitropack");
    let ssr = next
        || nuxt
        || nitro
        || has_dep("@tanstack/react-start")
        || has_dep("@tanstack/solid-start")
        || (has_dep("@sveltejs/kit") && !has_dep("@sveltejs/adapter-static"));
    let spa_out = if chosen.is_none()
        && build.is_some()
        && (next_export || ((start_script.is_none() || dev_start) && !ssr))
    {
        spa_output(src, &pkg, &has_dep, next_export)
    } else {
        None
    };
    let start = if let Some(c) = chosen {
        c
    } else if spa_out.is_some() {
        String::new()
    } else if standalone {
        notes.push("Next.js standalone output: starts .next/standalone/server.js.".into());
        format!("{runner} .next/standalone/server.js")
    } else if start_script.is_some() && !dev_start {
        notes.push("Start runs the \"start\" script.".into());
        m.pm.run("start")
    } else if next && build.is_some() {
        notes.push("Next.js app without a start script: next start.".into());
        m.pm.exec("next start")
    } else if (nuxt || nitro) && build.is_some() {
        notes.push("Nitro app without a start script: the built server.".into());
        format!("{runner} .output/server/index.mjs")
    } else if has_dep("@sveltejs/adapter-node") && build.is_some() {
        notes.push("SvelteKit with adapter-node: the built server.".into());
        format!("{runner} build")
    } else if let Some(main) = pkg["main"]
        .as_str()
        .map(|s| s.trim_start_matches("./"))
        .filter(|s| safe_path(s) && src.exists(s))
    {
        notes.push(format!("Start runs \"main\" from package.json ({main})."));
        format!("{runner} {main}")
    } else if let Some(f) = ENTRY_FILES
        .iter()
        .chain(if m.pm == Pm::Bun {
            &BUN_ENTRY_FILES[..]
        } else {
            &[]
        })
        .find(|f| src.exists(f))
    {
        notes.push(format!("No start script: starts {f}."));
        format!("{runner} {f}")
    } else {
        return Err(Error::Unsupported(
            "No start command was found. Add a \"start\" script to package.json, or set a start command.".into(),
        ));
    };

    let mut runtime_env = BTreeMap::new();
    runtime_env.insert("NODE_ENV".into(), "production".into());
    if standalone {
        runtime_env.insert("HOSTNAME".into(), "0.0.0.0".into());
    }

    let mut ignore = vec![".git".to_owned(), "node_modules".to_owned()];
    if next {
        ignore.push(".next".into());
    }
    if nuxt {
        ignore.push(".nuxt".into());
        ignore.push(".output".into());
    }

    let plan = Plan {
        provider: "node".into(),
        runtime,
        base_image,
        package_manager: m.pm.name().into(),
        env,
        tools: Vec::new(),
        setup,
        install,
        build,
        runtime_env,
        runtime_stage: None,
        port: None,
        start,
        ignore,
        notes,
    };
    Ok(Some(match spa_out {
        Some(out) => crate::staticsite::from_node(plan, &out),
        None => plan,
    }))
}

fn rt(name: &str, version: &str) -> Runtime {
    Runtime {
        name: name.into(),
        version: version.into(),
    }
}

fn manager(src: &dyn Source, pkg: &Value) -> Result<Manager, Error> {
    let lock = LOCKFILES.iter().find(|(f, _)| src.exists(f));
    let parse = |name: &str, from: &str| {
        Pm::parse(name).ok_or_else(|| {
            Error::Unsupported(format!(
                "{from} names \"{name}\", which is not npm, pnpm, Yarn or Bun."
            ))
        })
    };
    // (manager, version, where it was declared, from the packageManager field)
    let mut declared: Option<(Pm, Option<String>, String, bool)> = None;
    if let Some(f) = pkg["packageManager"].as_str().map(str::trim) {
        let (name, ver) = f.split_once('@').unwrap_or((f, ""));
        let ver = ver.split('+').next().unwrap_or("").to_owned();
        let pm = parse(name, "packageManager")?;
        declared = Some((
            pm,
            (!ver.is_empty()).then_some(ver),
            "the packageManager field".into(),
            true,
        ));
    }
    if declared.is_none() {
        if let Some(d) = first(&pkg["devEngines"]["packageManager"]) {
            if let Some(name) = d["name"].as_str() {
                let pm = parse(name, "devEngines.packageManager")?;
                let ver = d["version"].as_str().map(str::to_owned);
                declared = Some((pm, ver, "devEngines.packageManager".into(), false));
            }
        }
    }
    if declared.is_none() {
        for (key, pm) in [("pnpm", Pm::Pnpm), ("yarn", Pm::Yarn), ("bun", Pm::Bun)] {
            if let Some(v) = pkg["engines"][key].as_str() {
                declared = Some((pm, Some(v.to_owned()), format!("engines.{key}"), false));
                break;
            }
        }
    }
    let bun_runtime = pkg["engines"].get("bun").is_some()
        || first(&pkg["devEngines"]["runtime"]).is_some_and(|r| r["name"] == "bun")
        || ["start", "build"].iter().any(|s| {
            pkg["scripts"][s]
                .as_str()
                .is_some_and(|c| c.trim_start().starts_with("bun "))
        });
    let (pm, pinned, why, from_field) = if let Some((pm, ver, from, field)) = declared {
        (pm, ver, format!("{} from {from}.", pm.name()), field)
    } else if let Some((file, pm)) = lock {
        (*pm, None, format!("{} from {file}.", pm.name()), false)
    } else if bun_runtime {
        (
            Pm::Bun,
            None,
            "Bun, as the scripts or engines use it (no lockfile).".into(),
            false,
        )
    } else {
        (
            Pm::Npm,
            None,
            "npm (no lockfile and no packageManager field).".into(),
            false,
        )
    };
    if bun_runtime && pm != Pm::Bun {
        return Err(Error::Unsupported(format!(
            "The app runs on Bun but installs with {}; ploypack supports Bun only with bun install.",
            pm.name()
        )));
    }
    let lock = LOCKFILES
        .iter()
        .find(|(f, p)| *p == pm && src.exists(f))
        .map(|(f, _)| *f);
    let berry = pm == Pm::Yarn
        && (pinned
            .as_deref()
            .and_then(|v| {
                v.trim_start_matches(['^', '~', '>', '=', 'v'])
                    .split('.')
                    .next()?
                    .parse::<u64>()
                    .ok()
            })
            .is_some_and(|major| major >= 2)
            || src.exists(".yarnrc.yml")
            || src
                .read("yarn.lock")
                .is_some_and(|l| l.contains("__metadata:")));
    Ok(Manager {
        pm,
        pinned,
        from_field,
        berry,
        lock,
        why,
    })
}

/// Yarn 2+ keeps its global cache on a cache mount only with a `node_modules`-style linker.
fn berry_cache(src: &dyn Source) -> Vec<&'static str> {
    let linker = src.read(".yarnrc.yml").and_then(|y| {
        y.lines().find_map(|l| {
            l.trim()
                .strip_prefix("nodeLinker:")
                .map(|v| v.trim().trim_matches(['"', '\'']).to_owned())
        })
    });
    match linker.as_deref() {
        Some("node-modules" | "pnpm") => vec!["/root/.yarn/berry/cache"],
        _ => Vec::new(),
    }
}

/// A start script that runs a development server rather than the built app.
fn is_dev_server(cmd: &str) -> bool {
    let mut w = cmd.split_whitespace();
    let (a, b) = (w.next().unwrap_or(""), w.next().unwrap_or(""));
    match a {
        "vite" => b.is_empty() || b == "dev" || b == "serve" || b.starts_with('-'),
        "ng" => b == "serve" || b == "s",
        "react-scripts" | "docusaurus" | "expo" => b == "start",
        "astro" => b == "dev" || b == "start",
        "next" | "nuxt" | "nuxi" => b == "dev",
        "vue-cli-service" | "webpack" => b == "serve",
        "webpack-dev-server" => true,
        "parcel" => b != "build",
        "gatsby" => b == "develop",
        _ => false,
    }
}

/// `output: '<kind>'` in the Next.js config: `export` is a static export in `out/`,
/// `standalone` a self-contained server in `.next/standalone/`.
fn next_output(src: &dyn Source, kind: &str) -> bool {
    [
        "next.config.js",
        "next.config.mjs",
        "next.config.ts",
        "next.config.cjs",
    ]
    .iter()
    .filter_map(|f| src.read(f))
    .any(|c| {
        let c: String = c.chars().filter(|c| !c.is_whitespace()).collect();
        c.contains(&format!("output:'{kind}'")) || c.contains(&format!("output:\"{kind}\""))
    })
}

/// The folder a static or single-page build writes, by framework.
fn spa_output(
    src: &dyn Source,
    pkg: &Value,
    has_dep: &dyn Fn(&str) -> bool,
    next_export: bool,
) -> Option<String> {
    if next_export {
        return Some("out".into());
    }
    if has_dep("@angular/core") {
        return angular_output(src);
    }
    if has_dep("vite") {
        if let Some(d) = vite_out_dir(src) {
            return Some(d);
        }
    }
    let out = if has_dep("react-scripts")
        || has_dep("@sveltejs/adapter-static")
        || has_dep("@docusaurus/core")
    {
        "build"
    } else if has_dep("gatsby") {
        "public"
    } else if has_dep("@11ty/eleventy") {
        "_site"
    } else if [
        "vite",
        "astro",
        "@vue/cli-service",
        "expo",
        "parcel",
        "@rsbuild/core",
    ]
    .iter()
    .any(|d| has_dep(d))
    {
        "dist"
    } else {
        return None;
    };
    let _ = pkg;
    Some(out.into())
}

/// `build.outDir` from the Vite config, when it is a plain relative path.
fn vite_out_dir(src: &dyn Source) -> Option<String> {
    let c = [
        "vite.config.ts",
        "vite.config.js",
        "vite.config.mjs",
        "vite.config.mts",
    ]
    .iter()
    .find_map(|f| src.read(f))?;
    let i = c.find("outDir")?;
    let rest = c[i + "outDir".len()..]
        .trim_start()
        .strip_prefix(':')?
        .trim_start();
    let q = rest
        .chars()
        .next()
        .filter(|q| ['"', '\'', '`'].contains(q))?;
    let v = &rest[1..rest[1..].find(q)? + 1];
    let v = v.trim_start_matches("./").trim_end_matches('/');
    (!v.is_empty()
        && !v.starts_with('/')
        && !v.contains("..")
        && !v.contains('$')
        && v.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./".contains(c)))
    .then(|| v.to_owned())
}

/// Angular's browser output folder from angular.json.
fn angular_output(src: &dyn Source) -> Option<String> {
    let a: Value = serde_json::from_str(&src.read("angular.json")?).ok()?;
    let projects = a["projects"].as_object()?;
    let name = a["defaultProject"]
        .as_str()
        .filter(|n| projects.contains_key(*n))
        .or_else(|| {
            projects
                .iter()
                .find(|(_, p)| p["projectType"] == "application")
                .map(|(n, _)| n.as_str())
        })?;
    let build = &projects[name]["architect"]["build"];
    let app_builder = build["builder"]
        .as_str()
        .is_some_and(|b| b.ends_with(":application"));
    let out = match &build["options"]["outputPath"] {
        Value::String(p) if app_builder => format!("{}/browser", p.trim_end_matches('/')),
        Value::String(p) => p.trim_end_matches('/').to_owned(),
        Value::Object(o) => format!(
            "{}/{}",
            o.get("base")?.as_str()?.trim_end_matches('/'),
            o.get("browser")
                .and_then(Value::as_str)
                .unwrap_or("browser")
        ),
        _ => format!("dist/{name}/browser"),
    };
    let out = out.trim_start_matches("./").to_owned();
    safe_path(&out).then_some(out)
}

/// `devEngines` entries may be one object or a list; the first one counts.
fn first(v: &Value) -> Option<&Value> {
    match v {
        Value::Array(a) => a.first(),
        Value::Object(_) => Some(v),
        _ => None,
    }
}

/// A version or range `corepack prepare` takes (`8.15.9`, `8`, `^11.5.0`, `11.5.x`), made only
/// of characters that are safe inside single quotes.
fn corepack_spec(v: &str) -> bool {
    !v.is_empty()
        && v.len() <= 40
        && v.chars().any(|c| c.is_ascii_digit())
        && v.chars()
            .all(|c| c.is_ascii_digit() || ".xX*^~<>= |-".contains(c))
}

/// The Yarn major that writes the `__metadata.version` in a Yarn 2+ `yarn.lock`.
fn yarn_for_lockfile(src: &dyn Source) -> Option<&'static str> {
    let lock = src.read("yarn.lock")?;
    let mut lines = lock.lines().skip_while(|l| !l.starts_with("__metadata:"));
    let v: u64 = lines
        .nth(1)?
        .trim()
        .strip_prefix("version:")?
        .trim()
        .parse()
        .ok()?;
    Some(match v {
        0..=4 => "2",
        5..=7 => "3",
        _ => "4",
    })
}

/// A dependency that builds native code from source when no prebuilt binary fits.
fn native_module(src: &dyn Source) -> Option<&'static str> {
    const NATIVE: [&str; 8] = [
        "better-sqlite3",
        "sqlite3",
        "bcrypt",
        "argon2",
        "canvas",
        "node-pty",
        "re2",
        "node-gyp",
    ];
    let locks: Vec<String> = [
        "package-lock.json",
        "pnpm-lock.yaml",
        "yarn.lock",
        "bun.lock",
        "package.json",
    ]
    .iter()
    .filter_map(|f| src.read(f))
    .collect();
    NATIVE.into_iter().find(|m| {
        locks.iter().any(|l| {
            [
                format!("\"{m}\""),
                format!("node_modules/{m}\""),
                format!("/{m}@"),
                format!("\n{m}@"),
                format!("\"{m}@"),
                format!(" {m}@"),
            ]
            .iter()
            .any(|p| l.contains(p.as_str()))
        })
    })
}

/// The Node version: the caller's option, then a version file, then `engines.node`.
fn node_version(src: &dyn Source, pkg: &Value, opts: &Options) -> Result<(u64, String), Error> {
    let mut asked: Option<(String, String)> = opts
        .node_version
        .clone()
        .map(|v| (v, "the caller's option".to_owned()));
    for file in [".nvmrc", ".node-version"] {
        if asked.is_some() {
            break;
        }
        if let Some(v) = src.read(file).and_then(|s| first_line(&s)) {
            asked = Some((v, file.to_owned()));
        }
    }
    if asked.is_none() {
        asked = src.read(".tool-versions").and_then(|s| {
            s.lines().find_map(|l| {
                let mut it = l.split_whitespace();
                matches!(it.next(), Some("nodejs" | "node"))
                    .then(|| {
                        it.next()
                            .map(|v| (v.to_owned(), ".tool-versions".to_owned()))
                    })
                    .flatten()
            })
        });
    }
    for file in ["mise.toml", ".mise.toml"] {
        if asked.is_none() {
            asked = src
                .read(file)
                .and_then(|t| mise_node(&t))
                .map(|v| (v, file.to_owned()));
        }
    }
    if asked.is_none() {
        asked = first(&pkg["devEngines"]["runtime"])
            .filter(|r| r["name"] == "node")
            .and_then(|r| r["version"].as_str())
            .map(|v| {
                (
                    v.to_owned(),
                    "devEngines.runtime in package.json".to_owned(),
                )
            });
    }
    if asked.is_none() {
        asked = pkg["engines"]["node"]
            .as_str()
            .map(|v| (v.to_owned(), "engines.node in package.json".to_owned()));
    }
    match asked {
        None => Ok((
            NODE_DEFAULT,
            format!("Node {NODE_DEFAULT}, the default (no version file and no engines.node)."),
        )),
        Some((req, from)) => match version::node_major(&req) {
            Ok(m) => Ok((m, format!("Node {m} from {from} (\"{req}\")."))),
            Err(r) => Err(Error::Unsupported(format!(
                "Node \"{r}\" from {from} is not supported. Supported: {}.",
                version::NODE_MAJORS
                    .iter()
                    .rev()
                    .map(u64::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            ))),
        },
    }
}

/// `node = "20"` under `[tools]` in a mise file.
fn mise_node(toml: &str) -> Option<String> {
    let mut in_tools = false;
    for l in toml.lines() {
        let l = l.split('#').next().unwrap_or("").trim();
        if l.starts_with('[') {
            in_tools = l == "[tools]";
        } else if in_tools {
            if let Some((k, v)) = l.split_once('=') {
                if matches!(k.trim(), "node" | "nodejs") {
                    return Some(v.trim().trim_matches(['"', '\'']).to_owned());
                }
            }
        }
    }
    None
}

fn first_line(s: &str) -> Option<String> {
    s.lines()
        .map(|l| l.split('#').next().unwrap_or("").trim())
        .find(|l| !l.is_empty())
        .map(str::to_owned)
}

/// The pnpm major that writes the lockfile format in `pnpm-lock.yaml`, when an older one is
/// needed (format 9 is read by the default pnpm).
fn pnpm_for_lockfile(src: &dyn Source) -> Option<&'static str> {
    let lock = src.read("pnpm-lock.yaml")?;
    let line = lock.lines().find(|l| l.starts_with("lockfileVersion:"))?;
    let v = line["lockfileVersion:".len()..]
        .trim()
        .trim_matches(['\'', '"']);
    match v.split('.').next()? {
        "5" => Some("7"),
        "6" => Some("8"),
        _ => None,
    }
}

/// Why installing needs the whole app rather than only the package files.
fn full_copy_reason(src: &dyn Source, pkg: &Value) -> Option<String> {
    if pkg.get("workspaces").is_some() || src.exists("pnpm-workspace.yaml") {
        return Some("it is a workspace (monorepo)".into());
    }
    for s in ["preinstall", "install", "postinstall", "prepare"] {
        if pkg["scripts"].get(s).is_some() {
            return Some(format!("package.json has a \"{s}\" script"));
        }
    }
    if pkg["pnpm"].get("patchedDependencies").is_some() {
        return Some("pnpm patches dependencies".into());
    }
    let local = ["dependencies", "devDependencies", "optionalDependencies"]
        .iter()
        .filter_map(|k| pkg[k].as_object())
        .flat_map(|o| o.values())
        .filter_map(Value::as_str)
        .any(|v| {
            ["file:", "link:", "workspace:", "portal:"]
                .iter()
                .any(|p| v.starts_with(p))
        });
    local.then(|| "a dependency points at a local folder".into())
}

/// A relative path inside the app, made of plain characters, safe to put in a shell command.
fn safe_path(p: &str) -> bool {
    !p.is_empty()
        && !p.starts_with('/')
        && !p.split('/').any(|c| c.is_empty() || c == "." || c == "..")
        && p.chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-/@".contains(c))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::MemSource;

    fn p(src: &MemSource) -> Plan {
        plan(src, &Options::default()).unwrap().unwrap()
    }

    #[test]
    fn no_package_json_is_not_node() {
        assert_eq!(plan(&MemSource::new(), &Options::default()), Ok(None));
    }

    #[test]
    fn express_with_npm_lock() {
        let s = MemSource::new()
            .file(
                "package.json",
                r#"{"scripts":{"start":"node server.js"},"dependencies":{"express":"^4"}}"#,
            )
            .file("package-lock.json", "{}")
            .file("server.js", "");
        let pl = p(&s);
        assert_eq!(pl.runtime, rt("node", "22"));
        assert_eq!(pl.base_image, "node:22-slim");
        assert_eq!(pl.install.command, "npm ci");
        assert_eq!(pl.install.copy, ["package.json", "package-lock.json"]);
        assert_eq!(pl.build, None);
        assert_eq!(pl.start, "npm run start");
        assert!(pl.setup.is_empty());
    }

    #[test]
    fn version_files_beat_engines() {
        let s = MemSource::new()
            .file(
                "package.json",
                r#"{"engines":{"node":">=20"},"main":"app.js"}"#,
            )
            .file(".nvmrc", "v24.1.0\n")
            .file("app.js", "");
        let pl = p(&s);
        assert_eq!(pl.runtime.version, "24");
        assert_eq!(pl.start, "node app.js");
        assert_eq!(pl.install.command, "npm install");
        let s = MemSource::new()
            .file(
                "package.json",
                r#"{"engines":{"node":">=24"},"main":"app.js"}"#,
            )
            .file("app.js", "");
        assert_eq!(p(&s).runtime.version, "26");
        let opts = Options {
            node_version: Some("20".into()),
            ..Default::default()
        };
        let pl = plan(&s, &opts).unwrap().unwrap();
        assert_eq!(pl.runtime.version, "20");
        assert!(pl.notes.iter().any(|n| n.contains("end of life")));
    }

    #[test]
    fn unsupported_node_is_refused() {
        let s = MemSource::new()
            .file(
                "package.json",
                r#"{"engines":{"node":"16.x"},"main":"a.js"}"#,
            )
            .file("a.js", "");
        let e = plan(&s, &Options::default()).unwrap_err();
        assert!(matches!(e, Error::Unsupported(m) if m.contains("16.x")));
    }

    #[test]
    fn next_with_pnpm() {
        let s = MemSource::new()
            .file(
                "package.json",
                r#"{"packageManager":"pnpm@9.15.0+sha512.abc","scripts":{"build":"next build","start":"next start"},"dependencies":{"next":"15"}}"#,
            )
            .file("pnpm-lock.yaml", "lockfileVersion: '9.0'\n");
        let pl = p(&s);
        assert_eq!(pl.package_manager, "pnpm");
        assert_eq!(pl.install.command, "pnpm install --frozen-lockfile");
        assert_eq!(
            pl.setup,
            ["npm install -g corepack@0.34 && corepack enable"]
        );
        assert_eq!(pl.build.as_ref().unwrap().command, "pnpm run build");
        assert_eq!(pl.build.as_ref().unwrap().caches, ["/app/.next/cache"]);
        assert_eq!(pl.start, "pnpm run start");
        assert_eq!(pl.env["NEXT_TELEMETRY_DISABLED"], "1");
    }

    #[test]
    fn old_pnpm_lockfile_activates_old_pnpm() {
        let s = MemSource::new()
            .file("package.json", r#"{"scripts":{"start":"node i.js"}}"#)
            .file("pnpm-lock.yaml", "lockfileVersion: '6.0'\n");
        assert!(p(&s).setup[0].ends_with("corepack prepare pnpm@8 --activate"));
    }

    #[test]
    fn next_without_start_script() {
        let s = MemSource::new().file(
            "package.json",
            r#"{"scripts":{"build":"next build"},"dependencies":{"next":"15"}}"#,
        );
        assert_eq!(p(&s).start, "npx --no-install next start");
    }

    #[test]
    fn next_standalone_runs_the_standalone_server() {
        let s = MemSource::new()
            .file(
                "package.json",
                r#"{"scripts":{"build":"next build","start":"next start -p $PORT"},"dependencies":{"next":"15"}}"#,
            )
            .file(
                "next.config.ts",
                "const nextConfig = {\n  output: \"standalone\",\n};\nexport default nextConfig;\n",
            );
        let pl = p(&s);
        assert_eq!(pl.start, "node .next/standalone/server.js");
        assert_eq!(
            pl.build.as_ref().unwrap().command,
            "npm run build && cp -r .next/static .next/standalone/.next/static && if [ -d public ]; then cp -r public .next/standalone/public; fi"
        );
        assert_eq!(pl.runtime_env["HOSTNAME"], "0.0.0.0");
        assert!(
            pl.notes.contains(
                &"Next.js standalone output: starts .next/standalone/server.js.".to_owned()
            )
        );
        let custom = MemSource::new()
            .file(
                "package.json",
                r#"{"scripts":{"build":"next build","start":"node server.js"},"dependencies":{"next":"15"}}"#,
            )
            .file("next.config.js", "module.exports = { output: 'standalone' }");
        let pl = p(&custom);
        assert_eq!(pl.start, "npm run start");
        assert_eq!(pl.build.as_ref().unwrap().command, "npm run build");
        assert_eq!(pl.runtime_env.get("HOSTNAME"), None);
    }

    #[test]
    fn yarn_classic_and_berry() {
        let classic = MemSource::new()
            .file("package.json", r#"{"scripts":{"start":"node a.js"}}"#)
            .file("yarn.lock", "# yarn lockfile v1\n");
        let pl = p(&classic);
        assert_eq!(pl.install.command, "yarn install --frozen-lockfile");
        assert_eq!(pl.install.caches, ["/usr/local/share/.cache/yarn"]);
        let berry = MemSource::new()
            .file(
                "package.json",
                r#"{"packageManager":"yarn@4.5.0","scripts":{"start":"node a.js"}}"#,
            )
            .file("yarn.lock", "__metadata:\n  version: 8\n")
            .file(".yarnrc.yml", "nodeLinker: node-modules\n")
            .dir(".yarn");
        let pl = p(&berry);
        assert_eq!(pl.install.command, "yarn install --immutable");
        assert_eq!(pl.install.caches, ["/root/.yarn/berry/cache"]);
        let pnp = MemSource::new()
            .file(
                "package.json",
                r#"{"packageManager":"yarn@4.9.2","scripts":{"start":"node a.js"}}"#,
            )
            .file("yarn.lock", "__metadata:\n");
        assert!(p(&pnp).install.caches.is_empty());
        assert_eq!(
            pl.install.copy,
            ["package.json", "yarn.lock", ".yarnrc.yml", ".yarn/"]
        );
    }

    #[test]
    fn engines_and_dev_engines_name_the_manager() {
        let s = MemSource::new().file(
            "package.json",
            r#"{"engines":{"node":"22.19.0","pnpm":"8.15.9"},"scripts":{"start":"node main.js"}}"#,
        );
        let pl = p(&s);
        assert_eq!(pl.package_manager, "pnpm");
        assert!(pl.setup[0].ends_with("corepack prepare 'pnpm@8.15.9' --activate"));
        let s = MemSource::new().file(
            "package.json",
            r#"{"devEngines":{"runtime":{"name":"node","version":"24.1.0"},"packageManager":{"name":"pnpm","version":"10.4.1"}},"scripts":{"start":"node main.js"}}"#,
        );
        let pl = p(&s);
        assert_eq!(pl.runtime.version, "24");
        assert!(pl.setup[0].ends_with("corepack prepare 'pnpm@10.4.1' --activate"));
        let s = MemSource::new().file(
            "package.json",
            r#"{"packageManager":"pnpm@10.4.1","scripts":{"start":"node main.js"}}"#,
        );
        assert_eq!(
            p(&s).setup[0],
            "npm install -g corepack@0.34 && corepack enable"
        );
    }

    #[test]
    fn bun_scripts_without_lockfile_use_bun() {
        let s = MemSource::new().file(
            "package.json",
            r#"{"engines":{"bun":">=1.0.0"},"scripts":{"start":"bun app.js"}}"#,
        );
        let pl = p(&s);
        assert_eq!(pl.runtime.name, "bun");
        assert_eq!(pl.install.command, "bun install --linker hoisted");
        let s = MemSource::new()
            .file("package.json", r#"{"scripts":{"start":"bun index.ts"}}"#)
            .file("pnpm-lock.yaml", "lockfileVersion: '9.0'\n");
        assert!(matches!(
            plan(&s, &Options::default()),
            Err(Error::Unsupported(_))
        ));
    }

    #[test]
    fn ranges_lockfiles_and_mise() {
        let s = MemSource::new().file(
            "package.json",
            r#"{"engines":{"pnpm":"11.5.x"},"scripts":{"start":"node a.js"}}"#,
        );
        assert!(p(&s).setup[0].ends_with("corepack prepare 'pnpm@11.5.x' --activate"));
        let s = MemSource::new().file(
            "package.json",
            r#"{"engines":{"pnpm":"8; curl x"},"scripts":{"start":"node a.js"}}"#,
        );
        assert!(!p(&s).setup[0].contains("curl"));
        let s = MemSource::new()
            .file("package.json", r#"{"scripts":{"start":"node a.js"}}"#)
            .file(
                "yarn.lock",
                "# x\n\n__metadata:\n  version: 4\n  cacheKey: 7\n",
            );
        assert!(p(&s).setup[0].ends_with("corepack prepare yarn@2 --activate"));
        let s = MemSource::new()
            .file(
                "package.json",
                r#"{"engines":{"node":">=20"},"scripts":{"start":"node a.js"}}"#,
            )
            .file(
                "mise.toml",
                "[env]\nnode = \"1\"\n[tools]\nnode = \"20\" # pinned\n",
            );
        assert_eq!(p(&s).runtime.version, "20");
    }

    #[test]
    fn native_modules_and_prisma() {
        let s = MemSource::new()
            .file(
                "package.json",
                r#"{"scripts":{"build":"tsc","start":"node d.js"},"dependencies":{"@prisma/client":"6","better-sqlite3":"11"}}"#,
            )
            .file("package-lock.json", r#"{"packages":{"node_modules/better-sqlite3":{}}}"#)
            .dir("prisma");
        let pl = p(&s);
        assert!(
            pl.setup[0].contains("install -y --no-install-recommends python3 make g++ openssl")
        );
        assert_eq!(
            pl.build.unwrap().command,
            "npx --no-install prisma generate && npm run build"
        );
        let s = MemSource::new().file(
            "package.json",
            r#"{"scripts":{"start":"node d.js"},"dependencies":{"express":"4"}}"#,
        );
        assert!(p(&s).setup.is_empty());
    }

    #[test]
    fn server_builds_and_other_languages() {
        let vite =
            r#"{"scripts":{"dev":"vite","build":"vite build"},"devDependencies":{"vite":"6"}}"#;
        let s = MemSource::new()
            .file("package.json", vite)
            .file("composer.json", "{}");
        assert!(plan(&s, &Options::default()).unwrap().is_none());
        let s = MemSource::new().file(
            "package.json",
            r#"{"scripts":{"build":"vite build"},"dependencies":{"vite":"6","@tanstack/react-start":"1","nitro":"3"}}"#,
        );
        let pl = p(&s);
        assert_eq!(pl.provider, "node");
        assert_eq!(pl.start, "node .output/server/index.mjs");
        let s = MemSource::new().file(
            "package.json",
            r#"{"scripts":{"build":"vite build"},"devDependencies":{"vite":"6","@sveltejs/kit":"2","@sveltejs/adapter-node":"5"}}"#,
        );
        assert_eq!(p(&s).start, "node build");
    }

    #[test]
    fn single_page_apps_become_static_sites() {
        let s = MemSource::new().file(
            "package.json",
            r#"{"scripts":{"dev":"vite","build":"vite build"},"devDependencies":{"vite":"6"}}"#,
        );
        let pl = p(&s);
        assert_eq!(pl.provider, "static");
        assert_eq!(pl.build.as_ref().unwrap().command, "npm run build");
        let rt = pl.runtime_stage.as_ref().unwrap();
        assert_eq!(rt.base_image, "caddy:2-alpine");
        assert_eq!(rt.copy[0].from, "/app/dist");
        assert_eq!(pl.port, Some(8080));
        let s = MemSource::new()
            .file(
                "package.json",
                r#"{"scripts":{"start":"ng serve","build":"ng build"},"dependencies":{"@angular/core":"19"}}"#,
            )
            .file(
                "angular.json",
                r#"{"projects":{"web":{"projectType":"application","architect":{"build":{"builder":"@angular/build:application","options":{"outputPath":"dist/web"}}}}}}"#,
            );
        assert_eq!(
            p(&s).runtime_stage.unwrap().copy[0].from,
            "/app/dist/web/browser"
        );
        let s = MemSource::new()
            .file(
                "package.json",
                r#"{"scripts":{"start":"next start","build":"next build"},"dependencies":{"next":"15"}}"#,
            )
            .file("next.config.mjs", "export default { output: 'export' }");
        assert_eq!(p(&s).runtime_stage.unwrap().copy[0].from, "/app/out");
        // A real server start script is kept.
        let s = MemSource::new().file(
            "package.json",
            r#"{"scripts":{"start":"node server.js","build":"vite build"},"devDependencies":{"vite":"6"}}"#,
        );
        assert_eq!(p(&s).provider, "node");
    }

    #[test]
    fn procfile_wins() {
        let s = MemSource::new()
            .file("package.json", r#"{"scripts":{"start":"node a.js"}}"#)
            .file("Procfile", "web: node web.js\n");
        assert_eq!(p(&s).start, "node web.js");
    }

    #[test]
    fn bun_app() {
        let s = MemSource::new()
            .file("package.json", r#"{"name":"b"}"#)
            .file("bun.lock", "{}")
            .file("index.ts", "");
        let pl = p(&s);
        assert_eq!(pl.runtime, rt("bun", "1"));
        assert_eq!(pl.base_image, "oven/bun:1-slim");
        assert_eq!(
            pl.install.command,
            "bun install --frozen-lockfile --linker hoisted"
        );
        assert_eq!(pl.start, "bun index.ts");
    }

    #[test]
    fn workspaces_and_postinstall_copy_everything() {
        let s = MemSource::new().file(
            "package.json",
            r#"{"workspaces":["apps/*"],"scripts":{"start":"x"}}"#,
        );
        assert!(p(&s).install.copy.is_empty());
        let s = MemSource::new().file(
            "package.json",
            r#"{"scripts":{"postinstall":"prisma generate","start":"x"}}"#,
        );
        assert!(p(&s).install.copy.is_empty());
    }

    #[test]
    fn no_start_is_unsupported() {
        let s = MemSource::new().file("package.json", r#"{"scripts":{"build":"tsc"}}"#);
        assert!(matches!(
            plan(&s, &Options::default()),
            Err(Error::Unsupported(_))
        ));
    }

    #[test]
    fn main_must_be_a_safe_existing_path() {
        let s = MemSource::new()
            .file("package.json", r#"{"main":"x.js; rm -rf /"}"#)
            .file("x.js; rm -rf /", "");
        assert!(plan(&s, &Options::default()).is_err());
    }

    #[test]
    fn bad_package_json() {
        let s = MemSource::new().file("package.json", "{nope");
        assert!(matches!(
            plan(&s, &Options::default()),
            Err(Error::Unsupported(_))
        ));
        let s = MemSource::new().file("package.json", r#"{"packageManager":"deno@2"}"#);
        assert!(matches!(
            plan(&s, &Options::default()),
            Err(Error::Unsupported(_))
        ));
    }
}
