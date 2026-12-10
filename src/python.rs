//! Python apps: requirements.txt, pyproject.toml (uv, Poetry, PDM or plain), Pipfile, or a
//! Django `manage.py`.

use std::collections::BTreeMap;

use crate::plan::{Plan, Runtime, Step};
use crate::source::Source;
use crate::util::{apt, first_line, safe_name, safe_path, toml_value, tool_version};
use crate::version::{Line, pick};
use crate::{Error, Options};

const LINES: [Line; 7] = [(3, 15), (3, 14), (3, 13), (3, 12), (3, 11), (3, 10), (3, 9)];
const DEFAULT: Line = (3, 13);
const EOL: [Line; 1] = [(3, 9)];
const PORT: u16 = 8000;
const MARKERS: [&str; 10] = [
    "requirements.txt",
    "pyproject.toml",
    "Pipfile",
    "setup.py",
    "uv.lock",
    "poetry.lock",
    "manage.py",
    "main.py",
    "app.py",
    "bot.py",
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Pm {
    Pip,
    Uv,
    Poetry,
    Pipenv,
    Pdm,
    /// `pip install .` for a pyproject without a lockfile.
    PipProject,
}

pub fn plan(src: &dyn Source, opts: &Options) -> Result<Option<Plan>, Error> {
    if !MARKERS.iter().any(|m| src.exists(m)) {
        return Ok(None);
    }
    let mut notes = Vec::new();
    let pyproject = src.read("pyproject.toml").unwrap_or_default();

    let (line, why) = version(src, &pyproject)?;
    notes.push(why);
    if EOL.contains(&line) {
        notes.push(format!(
            "Python {}.{} is past its end of life; move to {}.{} or later.",
            line.0, line.1, DEFAULT.0, DEFAULT.1
        ));
    }

    let pm = if src.exists("uv.lock") {
        Pm::Uv
    } else if src.exists("poetry.lock") || pyproject.contains("[tool.poetry]") {
        Pm::Poetry
    } else if src.exists("pdm.lock") {
        Pm::Pdm
    } else if src.exists("Pipfile") {
        Pm::Pipenv
    } else if src.exists("requirements.txt") {
        Pm::Pip
    } else if !pyproject.is_empty() || src.exists("setup.py") {
        Pm::PipProject
    } else {
        Pm::Pip
    };

    let deps = DepText::read(src);
    let mut env = BTreeMap::from([
        ("PYTHONUNBUFFERED".to_owned(), "1".to_owned()),
        ("PYTHONDONTWRITEBYTECODE".to_owned(), "1".to_owned()),
        ("PIP_DISABLE_PIP_VERSION_CHECK".to_owned(), "1".to_owned()),
        ("PIP_ROOT_USER_ACTION".to_owned(), "ignore".to_owned()),
    ]);

    // System packages for common packages that compile against C libraries.
    let mut setup = Vec::new();
    let mut pkgs: Vec<&str> = Vec::new();
    if deps.has("psycopg2") {
        pkgs.extend(["build-essential", "libpq-dev"]);
        notes.push(
            "psycopg2 builds against libpq: build-essential and libpq-dev are installed.".into(),
        );
    } else if deps.has("psycopg") && !deps.has("psycopg-binary") && !deps.has("psycopg[binary") {
        pkgs.push("libpq5");
        notes.push("psycopg needs libpq: libpq5 is installed.".into());
    }
    if deps.has("mysqlclient") {
        pkgs.extend([
            "build-essential",
            "pkg-config",
            "default-libmysqlclient-dev",
        ]);
        notes.push("mysqlclient builds against MySQL: its build packages are installed.".into());
    }
    for (dep, need, why) in [
        (
            "pycairo",
            &["build-essential", "pkg-config", "libcairo2-dev"][..],
            "pycairo builds against Cairo",
        ),
        (
            "pdf2image",
            &["poppler-utils"][..],
            "pdf2image runs Poppler",
        ),
        ("pydub", &["ffmpeg"][..], "pydub runs ffmpeg"),
    ] {
        if deps.has(dep) {
            pkgs.extend(need);
            notes.push(format!("{why}: {} installed.", need.join(", ")));
        }
    }
    if deps.0.contains("git+") || deps.0.contains("git = ") {
        pkgs.push("git");
        notes.push("Dependencies install from Git: git is installed.".into());
    }
    pkgs.sort();
    pkgs.dedup();
    if !pkgs.is_empty() {
        setup.push(apt(&pkgs));
    }

    let (install, why) = match pm {
        Pm::Pip if !src.exists("requirements.txt") => (
            Step::none(),
            "No requirements.txt or pyproject.toml: there is nothing to install.",
        ),
        Pm::Pip => {
            let req = src.read("requirements.txt").unwrap_or_default();
            // Requirements that point at other files need the whole app.
            let refs_files = req.lines().any(|l| {
                let l = l.trim();
                l.starts_with("-r")
                    || l.starts_with("-c")
                    || l.starts_with("-e")
                    || l.starts_with('.')
                    || l.contains("file:")
            });
            let step = Step::new("pip install -r requirements.txt").cached(&["/root/.cache/pip"]);
            (
                if refs_files {
                    step
                } else {
                    step.copying(vec!["requirements.txt".into()])
                },
                "pip from requirements.txt.",
            )
        }
        Pm::Uv => {
            env.insert("UV_LINK_MODE".into(), "copy".into());
            env.insert("UV_PYTHON_DOWNLOADS".into(), "never".into());
            // The image's Python, whatever patch .python-version names.
            env.insert("UV_PYTHON".into(), "/usr/local/bin/python3".into());
            env.insert("UV_COMPILE_BYTECODE".into(), "1".into());
            env.insert(
                "PATH".into(),
                "/app/.venv/bin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin".into(),
            );
            setup.push("pip install 'uv>=0.9,<1'".into());
            (
                Step::new("uv sync --locked --no-dev").cached(&["/root/.cache/uv"]),
                "uv from uv.lock.",
            )
        }
        Pm::Poetry => {
            env.insert("POETRY_VIRTUALENVS_CREATE".into(), "false".into());
            env.insert("POETRY_NO_INTERACTION".into(), "1".into());
            setup.push("pip install 'poetry>=2,<3'".into());
            (
                Step::new("poetry install --only main --no-root")
                    .cached(&["/root/.cache/pypoetry", "/root/.cache/pip"]),
                "Poetry from poetry.lock or pyproject.toml.",
            )
        }
        Pm::Pdm => {
            env.insert("PDM_CHECK_UPDATE".into(), "false".into());
            env.insert(
                "PATH".into(),
                "/app/.venv/bin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin".into(),
            );
            setup.push("pip install 'pdm>=2,<3'".into());
            (
                Step::new("pdm sync --prod --no-editable").cached(&["/root/.cache/pdm"]),
                "PDM from pdm.lock.",
            )
        }
        Pm::Pipenv => {
            setup.push("pip install pipenv".into());
            let cmd = if src.exists("Pipfile.lock") {
                "pipenv install --system --ignore-pipfile"
            } else {
                "pipenv install --system --skip-lock"
            };
            (
                Step::new(cmd).cached(&["/root/.cache/pip", "/root/.cache/pipenv"]),
                "Pipenv from Pipfile.",
            )
        }
        Pm::PipProject => (
            Step::new("pip install .").cached(&["/root/.cache/pip"]),
            "pip installs the project from pyproject.toml or setup.py.",
        ),
    };
    notes.push(why.into());

    // Start.
    let bind = format!("0.0.0.0:${{PORT:-{PORT}}}");
    let start = if let Some(s) = crate::chosen_start(src, opts, &mut notes) {
        s
    } else if src.exists("manage.py") {
        let project = django_project(src)
            .ok_or_else(|| crate::no_start("Django (no settings module in manage.py)"))?;
        let serve = if deps.has("gunicorn") {
            notes.push(format!("Django: gunicorn serves {project}.wsgi."));
            format!("gunicorn {project}.wsgi --bind {bind}")
        } else if deps.has("uvicorn") && src.exists(&format!("{project}/asgi.py")) {
            notes.push(format!("Django: uvicorn serves {project}.asgi."));
            format!("uvicorn {project}.asgi:application --host 0.0.0.0 --port ${{PORT:-{PORT}}}")
        } else {
            notes.push("Django without gunicorn: the development server runs. Add gunicorn to serve production traffic.".into());
            format!("python manage.py runserver {bind}")
        };
        // An app with a database driver gets its migrations applied before it serves (as
        // Railpack does), so a newly linked database has its tables. A failed migrate (no
        // database reachable yet) is logged and the app still starts.
        if DJANGO_DB_DRIVERS.iter().any(|d| deps.has(d)) {
            notes.push("Django: migrations run before the app starts (manage.py migrate); a failed migrate is logged and the app still starts.".into());
            format!(
                "python manage.py migrate --noinput || echo \"ploypack: manage.py migrate failed; starting the app anyway.\" >&2; exec {serve}"
            )
        } else {
            serve
        }
    } else if deps.has("fastapi") {
        let (module, var) = find_app(src, "FastAPI(").unwrap_or(("main".into(), "app".into()));
        notes.push(format!("FastAPI: uvicorn serves {module}:{var}."));
        format!("uvicorn {module}:{var} --host 0.0.0.0 --port ${{PORT:-{PORT}}}")
    } else if deps.has("python-fasthtml") {
        let (module, var) = find_app(src, "FastHTML(").unwrap_or(("main".into(), "app".into()));
        notes.push(format!("FastHTML: uvicorn serves {module}:{var}."));
        format!("uvicorn {module}:{var} --host 0.0.0.0 --port ${{PORT:-{PORT}}}")
    } else if deps.has("flask") {
        let (module, var) = find_app(src, "Flask(").unwrap_or(("app".into(), "app".into()));
        if deps.has("gunicorn") {
            notes.push(format!("Flask: gunicorn serves {module}:{var}."));
            format!("gunicorn {module}:{var} --bind {bind}")
        } else {
            notes.push("Flask without gunicorn: the development server runs. Add gunicorn to serve production traffic.".into());
            format!("flask --app {module}:{var} run --host 0.0.0.0 --port ${{PORT:-{PORT}}}")
        }
    } else if let Some(f) = ["main.py", "app.py", "server.py", "bot.py"]
        .iter()
        .find(|f| src.exists(f))
    {
        notes.push(format!("Starts {f}."));
        format!("python {f}")
    } else if let Some(script) = single_script(&pyproject) {
        notes.push(format!("Starts the project script {script}."));
        script
    } else {
        return Err(crate::no_start("Python"));
    };

    let build = opts.build_command.as_ref().map(|b| Step::new(b.trim()));
    let v = format!("{}.{}", line.0, line.1);
    Ok(Some(Plan {
        provider: "python".into(),
        runtime: Runtime {
            name: "python".into(),
            version: v.clone(),
        },
        base_image: format!("python:{v}-slim"),
        package_manager: match pm {
            Pm::Pip | Pm::PipProject => "pip",
            Pm::Uv => "uv",
            Pm::Poetry => "poetry",
            Pm::Pipenv => "pipenv",
            Pm::Pdm => "pdm",
        }
        .into(),
        env,
        tools: Vec::new(),
        setup,
        install,
        build,
        runtime_env: BTreeMap::new(),
        runtime_stage: None,
        port: Some(PORT),
        start,
        ignore: vec![
            ".git".into(),
            ".venv".into(),
            "__pycache__".into(),
            ".pytest_cache".into(),
        ],
        notes,
    }))
}

fn version(src: &dyn Source, pyproject: &str) -> Result<(Line, String), Error> {
    let mut asked: Option<(String, String)> = None;
    if let Some(v) = src.read(".python-version").and_then(|s| first_line(&s)) {
        asked = Some((v, ".python-version".into()));
    }
    if asked.is_none() {
        asked = src
            .read("runtime.txt")
            .and_then(|s| first_line(&s))
            .map(|v| {
                (
                    v.trim_start_matches("python-").to_owned(),
                    "runtime.txt".into(),
                )
            });
    }
    if asked.is_none() {
        asked = tool_version(src, &["python"]);
    }
    if asked.is_none() {
        asked = toml_value(pyproject, "project", "requires-python")
            .map(|v| (v, "requires-python in pyproject.toml".into()));
    }
    if asked.is_none() {
        asked = toml_value(pyproject, "tool.poetry.dependencies", "python")
            .map(|v| (v, "Poetry's python dependency".into()));
    }
    if asked.is_none() {
        asked = src
            .read("Pipfile")
            .and_then(|p| toml_value(&p, "requires", "python_version"))
            .map(|v| (v, "the Pipfile".into()));
    }
    let Some((req, from)) = asked else {
        return Ok((
            DEFAULT,
            format!(
                "Python {}.{}, the default (no version named).",
                DEFAULT.0, DEFAULT.1
            ),
        ));
    };
    match pick(&req, &LINES, DEFAULT, &EOL) {
        Ok(l) => Ok((
            l,
            format!("Python {}.{} from {from} (\"{req}\").", l.0, l.1),
        )),
        Err(r) => Err(Error::Unsupported(format!(
            "Python \"{r}\" from {from} is not supported. Supported: 3.9 to 3.15."
        ))),
    }
}

/// The text of every file that lists dependencies, lowercased, to look for package names.
struct DepText(String);

impl DepText {
    fn read(src: &dyn Source) -> Self {
        let mut t = String::new();
        for f in [
            "requirements.txt",
            "pyproject.toml",
            "Pipfile",
            "uv.lock",
            "poetry.lock",
            "pdm.lock",
            "setup.py",
        ] {
            if let Some(s) = src.read(f) {
                t.push('\n');
                t.push_str(&s.to_ascii_lowercase());
            }
        }
        DepText(t)
    }

    /// Whether `name` appears as a package: at a line start (requirements), quoted, or as a
    /// TOML key; followed by a version operator, extra, quote or the line end.
    fn has(&self, name: &str) -> bool {
        let name = name.to_ascii_lowercase();
        let t = &self.0;
        let mut from = 0;
        while let Some(i) = t[from..].find(&name) {
            let at = from + i;
            let before = t[..at].chars().next_back().unwrap_or('\n');
            let after = t[at + name.len()..].chars().next().unwrap_or('\n');
            let starts = matches!(before, '\n' | '"' | '\'' | ' ' | '\t' | '[' | ',');
            let ends = matches!(
                after,
                '\n' | '\r' | '"' | '\'' | ' ' | '=' | '>' | '<' | '~' | '!' | '[' | ';' | ','
            );
            if starts && ends {
                return true;
            }
            from = at + name.len();
        }
        false
    }
}

/// Database drivers that mean a Django app uses a real database.
const DJANGO_DB_DRIVERS: [&str; 7] = [
    "psycopg",
    "psycopg2",
    "psycopg2-binary",
    "psycopg-binary",
    "mysqlclient",
    "dj-database-url",
    "dj_database_url",
];

/// The Django project package from `DJANGO_SETTINGS_MODULE` in manage.py.
fn django_project(src: &dyn Source) -> Option<String> {
    let m = src.read("manage.py")?;
    let i = m.find("DJANGO_SETTINGS_MODULE")?;
    let rest = &m[i..];
    let q = rest.find(['"', '\''])?;
    let rest = &rest[q + 1..];
    let rest = &rest[rest.find(['"', '\''])? + 1..];
    let end = rest.find(['"', '\''])?;
    let module = &rest[..end];
    let project = module
        .strip_suffix(".settings")
        .or_else(|| module.rsplit_once(".settings").map(|(p, _)| p))?;
    (project.split('.').all(safe_name) && !project.is_empty()).then(|| project.to_owned())
}

/// Finds `<var> = <ctor>...` in the usual entry files: returns the module path and variable.
fn find_app(src: &dyn Source, ctor: &str) -> Option<(String, String)> {
    for f in [
        "main.py",
        "app.py",
        "app/main.py",
        "app/__init__.py",
        "src/main.py",
        "src/app.py",
        "api.py",
        "server.py",
        "wsgi.py",
        "application.py",
    ] {
        let Some(code) = src.read(f) else { continue };
        for l in code.lines() {
            let l = l.trim();
            if let Some((var, rhs)) = l.split_once('=') {
                let var = var.trim().split(':').next().unwrap_or("").trim();
                if rhs.trim_start().starts_with(ctor)
                    && !var.is_empty()
                    && var.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                {
                    let module = f
                        .trim_end_matches(".py")
                        .trim_end_matches("/__init__")
                        .replace('/', ".");
                    if module.split('.').all(safe_name) && safe_path(f) {
                        return Some((module, var.to_owned()));
                    }
                }
            }
        }
    }
    None
}

/// The only `[project.scripts]` entry.
fn single_script(pyproject: &str) -> Option<String> {
    let mut in_scripts = false;
    let mut found = Vec::new();
    for l in pyproject.lines() {
        let l = l.trim();
        if l.starts_with('[') {
            in_scripts = l == "[project.scripts]";
        } else if in_scripts {
            if let Some((k, _)) = l.split_once('=') {
                let k = k.trim().trim_matches('"');
                if safe_name(k) {
                    found.push(k.to_owned());
                }
            }
        }
    }
    (found.len() == 1).then(|| found.remove(0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::MemSource;

    fn p(s: &MemSource) -> Plan {
        plan(s, &Options::default()).unwrap().unwrap()
    }

    #[test]
    fn flask_with_gunicorn() {
        let s = MemSource::new()
            .file("requirements.txt", "Flask==3.0\ngunicorn>=22\n")
            .file(
                "main.py",
                "from flask import Flask\napp = Flask(__name__)\n",
            );
        let pl = p(&s);
        assert_eq!(pl.base_image, "python:3.13-slim");
        assert_eq!(pl.install.copy, ["requirements.txt"]);
        assert_eq!(pl.start, "gunicorn main:app --bind 0.0.0.0:${PORT:-8000}");
        assert_eq!(pl.port, Some(8000));
    }

    #[test]
    fn fastapi_finds_the_app() {
        let s = MemSource::new()
            .file("requirements.txt", "fastapi[standard]\n")
            .file(
                "app/main.py",
                "from fastapi import FastAPI\napi: FastAPI = FastAPI()\n",
            );
        assert_eq!(
            p(&s).start,
            "uvicorn app.main:api --host 0.0.0.0 --port ${PORT:-8000}"
        );
    }

    #[test]
    fn django_project_from_manage_py() {
        let s = MemSource::new()
            .file("requirements.txt", "django\ngunicorn\npsycopg2\n")
            .file(
                "manage.py",
                "os.environ.setdefault('DJANGO_SETTINGS_MODULE', 'config.settings')\n",
            );
        let pl = p(&s);
        assert_eq!(
            pl.start,
            "python manage.py migrate --noinput || echo \"ploypack: manage.py migrate failed; starting the app anyway.\" >&2; exec gunicorn config.wsgi --bind 0.0.0.0:${PORT:-8000}"
        );
        assert!(pl.setup[0].contains("build-essential libpq-dev"));
        // No database driver: no migrate step.
        let plain = MemSource::new()
            .file("requirements.txt", "django\ngunicorn\n")
            .file(
                "manage.py",
                "os.environ.setdefault('DJANGO_SETTINGS_MODULE', 'config.settings')\n",
            );
        assert_eq!(
            p(&plain).start,
            "gunicorn config.wsgi --bind 0.0.0.0:${PORT:-8000}"
        );
        let evil = MemSource::new().file("requirements.txt", "django\n").file(
            "manage.py",
            "os.environ.setdefault('DJANGO_SETTINGS_MODULE', 'x;rm -rf /.settings')\n",
        );
        assert!(plan(&evil, &Options::default()).is_err());
    }

    #[test]
    fn package_managers_and_versions() {
        let s = MemSource::new()
            .file(
                "pyproject.toml",
                "[project]\nrequires-python = \">=3.11,<3.13\"\n",
            )
            .file("uv.lock", "")
            .file("main.py", "");
        let pl = p(&s);
        assert_eq!(pl.package_manager, "uv");
        assert_eq!(pl.runtime.version, "3.12");
        assert_eq!(pl.install.command, "uv sync --locked --no-dev");
        assert!(pl.install.copy.is_empty());
        let s = MemSource::new()
            .file(
                "pyproject.toml",
                "[tool.poetry]\nname='x'\n[tool.poetry.dependencies]\npython = \"^3.11\"\n",
            )
            .file("poetry.lock", "")
            .file("main.py", "");
        let pl = p(&s);
        assert_eq!(pl.package_manager, "poetry");
        assert_eq!(pl.runtime.version, "3.13");
        let s = MemSource::new()
            .file(".python-version", "3.10.4\n")
            .file("requirements.txt", "-r base.txt\n")
            .file("main.py", "");
        let pl = p(&s);
        assert_eq!(pl.runtime.version, "3.10");
        assert!(pl.install.copy.is_empty());
        let s = MemSource::new()
            .file("runtime.txt", "python-2.7.18\n")
            .file("main.py", "");
        assert!(matches!(
            plan(&s, &Options::default()),
            Err(Error::Unsupported(_))
        ));
    }

    #[test]
    fn dependency_matching_is_by_whole_name() {
        let d = DepText("\nflask-cors==1\npytest\n".into());
        assert!(!d.has("flask"));
        assert!(d.has("flask-cors"));
        let d = DepText("\ndependencies = [\"fastapi>=0.1\"]\n".into());
        assert!(d.has("fastapi"));
    }

    #[test]
    fn not_python() {
        assert_eq!(
            plan(&MemSource::new().file("go.mod", ""), &Options::default()),
            Ok(None)
        );
    }
}
