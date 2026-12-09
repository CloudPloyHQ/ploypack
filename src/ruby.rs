//! Ruby apps: a `Gemfile`. Rails, Rack (`config.ru`) and plain scripts.

use std::collections::BTreeMap;

use crate::plan::{ImageCopy, Plan, Runtime, Step};
use crate::source::Source;
use crate::util::{apt, first_line, safe_version, tool_version};
use crate::version::{Line, pick};
use crate::{Error, Options};

const LINES: [Line; 5] = [(4, 0), (3, 4), (3, 3), (3, 2), (3, 1)];
const DEFAULT: Line = (3, 4);
const EOL: [Line; 2] = [(3, 2), (3, 1)];
const NODE_FOR_ASSETS: &str = "node:22-slim";

/// Gems that compile C code when installed from source.
const NATIVE_GEMS: [&str; 14] = [
    "puma",
    "nio4r",
    "bcrypt",
    "json",
    "bootsnap",
    "msgpack",
    "racc",
    "date",
    "io-console",
    "websocket-driver",
    "ffi",
    "byebug",
    "psych",
    "bigdecimal",
];

pub fn plan(src: &dyn Source, opts: &Options) -> Result<Option<Plan>, Error> {
    let Some(gemfile) = src.read("Gemfile") else {
        return Ok(None);
    };
    let lock = src.read("Gemfile.lock").unwrap_or_default();
    let mut notes = Vec::new();
    let has_gem = |g: &str| {
        lock.lines().any(|l| {
            l.trim_start().starts_with(&format!("{g} ("))
                && l.starts_with("    ")
                && !l.starts_with("      ")
        }) || gemfile.lines().any(|l| {
            let l = l.trim();
            l.starts_with(&format!("gem \"{g}\"")) || l.starts_with(&format!("gem '{g}'"))
        })
    };

    // Version.
    let lock_ruby = lock
        .split("RUBY VERSION")
        .nth(1)
        .and_then(|r| r.lines().nth(1))
        .map(|l| {
            l.trim()
                .trim_start_matches("ruby ")
                .split('p')
                .next()
                .unwrap_or("")
                .to_owned()
        });
    let gemfile_ruby: Option<String> = gemfile.lines().find_map(|l| {
        let l = l.trim();
        let rest = l.strip_prefix("ruby ")?.trim();
        if rest.contains("file:") {
            return None;
        }
        Some(rest.trim_matches(['"', '\'']).to_owned())
    });
    let asked = src
        .read(".ruby-version")
        .and_then(|s| first_line(&s))
        .map(|v| {
            (
                v.trim_start_matches("ruby-").to_owned(),
                ".ruby-version".to_owned(),
            )
        })
        .or_else(|| tool_version(src, &["ruby"]))
        .or_else(|| gemfile_ruby.clone().map(|v| (v, "the Gemfile".into())))
        .or_else(|| {
            lock_ruby
                .filter(|v| !v.is_empty())
                .map(|v| (v, "Gemfile.lock".into()))
        });
    let line = match &asked {
        None => {
            notes.push(format!(
                "Ruby {}.{}, the default (no version named).",
                DEFAULT.0, DEFAULT.1
            ));
            DEFAULT
        }
        Some((req, from)) => match pick(req, &LINES, DEFAULT, &EOL) {
            Ok(l) => {
                notes.push(format!("Ruby {}.{} from {from} (\"{req}\").", l.0, l.1));
                l
            }
            Err(r) => {
                return Err(Error::Unsupported(format!(
                    "Ruby \"{r}\" from {from} is not supported. Supported: 3.1 to 4.0."
                )));
            }
        },
    };
    if EOL.contains(&line) {
        notes.push(format!(
            "Ruby {}.{} is past its end of life.",
            line.0, line.1
        ));
    }
    // Bundler refuses any other Ruby than an exact version the Gemfile names, so that
    // version's own image is used.
    let exact = gemfile_ruby.filter(|g| {
        let p: Vec<&str> = g.split('.').collect();
        p.len() == 3
            && p.iter()
                .all(|x| !x.is_empty() && x.chars().all(|c| c.is_ascii_digit()))
            && format!("{}.{}", p[0], p[1]) == format!("{}.{}", line.0, line.1)
    });
    let v = match exact {
        Some(e) => {
            notes.push(format!(
                "The Gemfile names Ruby {e} exactly, so that version builds."
            ));
            e
        }
        None => format!("{}.{}", line.0, line.1),
    };

    let rails = src.exists("config/application.rb") && has_gem("rails");
    let mut env = BTreeMap::from([
        ("BUNDLE_WITHOUT".to_owned(), "development:test".to_owned()),
        ("RACK_ENV".to_owned(), "production".to_owned()),
        ("LANG".to_owned(), "C.UTF-8".to_owned()),
    ]);
    // No BUNDLE_DEPLOYMENT: a lockfile made on a Mac often lists only darwin, and deployment
    // mode refuses to add the Linux platform. Bundler still installs the locked versions.
    if rails {
        env.insert("RAILS_ENV".into(), "production".into());
        env.insert("RAILS_LOG_TO_STDOUT".into(), "1".into());
        env.insert("RAILS_SERVE_STATIC_FILES".into(), "1".into());
    }

    // System packages.
    let mut pkgs: Vec<&str> = Vec::new();
    if let Some(g) = NATIVE_GEMS.iter().find(|g| has_gem(g)) {
        pkgs.extend(["build-essential", "libyaml-dev"]);
        notes.push(format!(
            "{g} and similar gems compile C code: build-essential is installed."
        ));
    }
    if has_gem("pg") {
        pkgs.push("libpq-dev");
    }
    if has_gem("mysql2") || has_gem("trilogy") {
        pkgs.push("default-libmysqlclient-dev");
    }
    if has_gem("sqlite3") {
        pkgs.push("libsqlite3-0");
    }
    if lock.contains("\nGIT\n") || lock.starts_with("GIT\n") {
        pkgs.push("git");
    }
    if has_gem("ruby-vips") || has_gem("image_processing") {
        pkgs.push("libvips42");
    }
    if has_gem("execjs") && !src.exists("package.json") {
        notes.push("execjs needs a JavaScript runtime: Node.js is added.".into());
    }
    pkgs.sort();
    pkgs.dedup();
    let mut setup = Vec::new();
    if !pkgs.is_empty() {
        setup.push(apt(&pkgs));
    }
    if let Some(b) = lock
        .split("BUNDLED WITH")
        .nth(1)
        .and_then(|r| r.lines().nth(1))
        .map(|l| l.trim().to_owned())
        .filter(|b| safe_version(b) && b.starts_with(|c: char| c.is_ascii_digit()))
    {
        setup.push(format!("gem install bundler -v '{b}' --no-document"));
        notes.push(format!("Bundler {b} from Gemfile.lock."));
    }

    // Node.js for apps with JavaScript assets (jsbundling, cssbundling, execjs).
    let mut tools = Vec::new();
    let needs_node = src.exists("package.json") || has_gem("execjs");
    let mut js_install = None;
    if needs_node {
        tools = vec![
            ImageCopy {
                image: NODE_FOR_ASSETS.into(),
                from: "/usr/local/bin/node".into(),
                to: "/usr/local/bin/node".into(),
            },
            ImageCopy {
                image: NODE_FOR_ASSETS.into(),
                from: "/usr/local/lib/node_modules".into(),
                to: "/usr/local/lib/node_modules".into(),
            },
        ];
        setup.push(
            "ln -s ../lib/node_modules/npm/bin/npm-cli.js /usr/local/bin/npm && ln -s ../lib/node_modules/npm/bin/npx-cli.js /usr/local/bin/npx && ln -s ../lib/node_modules/corepack/dist/corepack.js /usr/local/bin/corepack"
                .into(),
        );
        if src.exists("package.json") {
            env.insert("COREPACK_ENABLE_DOWNLOAD_PROMPT".into(), "0".into());
            js_install = Some(if src.exists("yarn.lock") {
                "corepack enable && yarn install --frozen-lockfile"
            } else if src.exists("pnpm-lock.yaml") {
                "corepack enable && pnpm install --frozen-lockfile"
            } else if src.exists("bun.lock") || src.exists("bun.lockb") {
                "npm install -g bun && bun install --frozen-lockfile"
            } else if src.exists("package-lock.json") {
                "npm ci"
            } else {
                "npm install"
            });
        }
        notes.push(format!(
            "Node.js comes from {NODE_FOR_ASSETS} for JavaScript assets."
        ));
    }

    // Install: the Gemfile first, so the gems layer stays cached. A Gemfile with local gems
    // (path:, gemspec) needs the whole app.
    let local = gemfile.lines().any(|l| {
        let l = l.trim();
        l.starts_with("gemspec") || l.contains("path:") || l.contains(":path")
    });
    let mut copy = Vec::new();
    if !local {
        copy.push("Gemfile".to_owned());
        if !lock.is_empty() {
            copy.push("Gemfile.lock".into());
        }
        for f in [".ruby-version", ".tool-versions"] {
            if src.exists(f) {
                copy.push(f.into());
            }
        }
        if js_install.is_some() {
            for f in [
                "package.json",
                "package-lock.json",
                "yarn.lock",
                "pnpm-lock.yaml",
                "bun.lock",
                "bun.lockb",
                ".npmrc",
                ".yarnrc",
            ] {
                if src.exists(f) {
                    copy.push(f.into());
                }
            }
        }
    }
    let mut install_cmd = "bundle install --jobs 4".to_owned();
    if let Some(js) = js_install {
        install_cmd.push_str(" && ");
        install_cmd.push_str(js);
    }
    let install = Step::new(install_cmd).copying(copy);

    // Build.
    let build = if let Some(b) = &opts.build_command {
        notes.push("Build command set by the caller.".into());
        Some(Step::new(b.trim()))
    } else if rails
        && (has_gem("sprockets-rails")
            || has_gem("propshaft")
            || has_gem("jsbundling-rails")
            || has_gem("cssbundling-rails"))
    {
        notes.push("Rails: assets are precompiled.".into());
        Some(Step::new(
            "SECRET_KEY_BASE_DUMMY=1 bundle exec rails assets:precompile",
        ))
    } else {
        None
    };

    // Start.
    let start = if let Some(s) = crate::chosen_start(src, opts, &mut notes) {
        s
    } else if rails {
        notes.push("Rails: rails server on PORT.".into());
        "bundle exec rails server -b 0.0.0.0 -p ${PORT:-3000}".into()
    } else if src.exists("config.ru") {
        if has_gem("puma") {
            notes.push("Rack app: puma serves config.ru.".into());
            "bundle exec puma -b tcp://0.0.0.0:${PORT:-8080}".into()
        } else {
            notes.push("Rack app: rackup serves config.ru.".into());
            "bundle exec rackup --host 0.0.0.0 -p ${PORT:-8080}".into()
        }
    } else if let Some(f) = ["app.rb", "main.rb", "server.rb"]
        .iter()
        .find(|f| src.exists(f))
    {
        notes.push(format!("Starts {f}."));
        if has_gem("sinatra") {
            format!("bundle exec ruby {f} -o 0.0.0.0 -p ${{PORT:-8080}}")
        } else {
            format!("bundle exec ruby {f}")
        }
    } else {
        return Err(crate::no_start("Ruby"));
    };

    Ok(Some(Plan {
        provider: "ruby".into(),
        runtime: Runtime {
            name: "ruby".into(),
            version: v.clone(),
        },
        base_image: format!("ruby:{v}-slim"),
        package_manager: "bundler".into(),
        env,
        tools,
        setup,
        install,
        build,
        runtime_env: BTreeMap::new(),
        runtime_stage: None,
        port: Some(if rails { 3000 } else { 8080 }),
        start,
        ignore: vec![
            ".git".into(),
            "log".into(),
            "tmp".into(),
            "node_modules".into(),
            ".bundle".into(),
        ],
        notes,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::MemSource;

    fn p(s: &MemSource) -> Result<Option<Plan>, Error> {
        plan(s, &Options::default())
    }

    const LOCK: &str = "GEM\n  remote: https://rubygems.org/\n  specs:\n    puma (6.4.0)\n      nio4r (~> 2.0)\n    nio4r (2.7.0)\n    pg (1.5.4)\n    rails (8.0.0)\n    propshaft (1.0)\n\nRUBY VERSION\n   ruby 3.3.6p108\n\nBUNDLED WITH\n   2.5.22\n";

    #[test]
    fn rails_app() {
        let s = MemSource::new()
            .file("Gemfile", "source 'https://rubygems.org'\ngem \"rails\"\n")
            .file("Gemfile.lock", LOCK)
            .file("config/application.rb", "");
        let pl = p(&s).unwrap().unwrap();
        assert_eq!(pl.base_image, "ruby:3.3-slim");
        assert!(pl.setup[0].contains("build-essential libpq-dev libyaml-dev"));
        assert_eq!(pl.setup[1], "gem install bundler -v '2.5.22' --no-document");
        assert_eq!(pl.install.copy, ["Gemfile", "Gemfile.lock"]);
        assert!(pl.build.unwrap().command.contains("assets:precompile"));
        assert_eq!(
            pl.start,
            "bundle exec rails server -b 0.0.0.0 -p ${PORT:-3000}"
        );
        assert_eq!(pl.port, Some(3000));
        assert!(pl.tools.is_empty());
    }

    #[test]
    fn rack_and_versions() {
        let s = MemSource::new()
            .file("Gemfile", "gem 'sinatra'\ngem 'puma'\n")
            .file(".ruby-version", "ruby-3.4.1\n")
            .file("config.ru", "");
        let pl = p(&s).unwrap().unwrap();
        assert_eq!(pl.runtime.version, "3.4");
        assert_eq!(pl.start, "bundle exec puma -b tcp://0.0.0.0:${PORT:-8080}");
        let s = MemSource::new()
            .file("Gemfile", "gem 'sinatra'\n")
            .file(".ruby-version", "2.7.8\n")
            .file("app.rb", "");
        assert!(matches!(p(&s), Err(Error::Unsupported(_))));
        let s = MemSource::new()
            .file("Gemfile", "gemspec\n")
            .file("app.rb", "");
        let pl = p(&s).unwrap().unwrap();
        assert!(pl.install.copy.is_empty());
        assert_eq!(pl.start, "bundle exec ruby app.rb");
    }

    #[test]
    fn javascript_assets_bring_node() {
        let s = MemSource::new()
            .file("Gemfile", "gem 'rails'\ngem 'jsbundling-rails'\n")
            .file("config/application.rb", "")
            .file("package.json", "{}")
            .file("yarn.lock", "");
        let pl = p(&s).unwrap().unwrap();
        assert_eq!(pl.tools.len(), 2);
        assert!(
            pl.install
                .command
                .ends_with("corepack enable && yarn install --frozen-lockfile")
        );
        assert!(pl.install.copy.contains(&"yarn.lock".to_owned()));
    }

    #[test]
    fn bundler_version_is_validated() {
        let s = MemSource::new()
            .file("Gemfile", "gem 'rack'\n")
            .file("Gemfile.lock", "BUNDLED WITH\n   2.5'; curl x\n")
            .file("config.ru", "");
        let pl = p(&s).unwrap().unwrap();
        assert!(!pl.setup.iter().any(|c| c.contains("curl")));
    }
}
