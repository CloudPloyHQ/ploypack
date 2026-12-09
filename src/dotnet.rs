//! .NET apps: a project file (`.csproj`, `.fsproj`, `.vbproj`) at the root or one level down.
//! Published with the SDK, run on the ASP.NET Core or .NET runtime image.

use std::collections::BTreeMap;

use crate::plan::{Plan, Runtime, RuntimeStage, Step, copy};
use crate::source::Source;
use crate::util::{safe_name, safe_path};
use crate::{Error, Options};

const VERSIONS: [u64; 3] = [10, 9, 8];
const PORT: u16 = 8080;
const PROJECT_EXT: [&str; 3] = [".csproj", ".fsproj", ".vbproj"];

pub fn plan(src: &dyn Source, opts: &Options) -> Result<Option<Plan>, Error> {
    let projects = find_projects(src);
    if projects.is_empty() {
        if src.exists("global.json")
            || src
                .list("")
                .iter()
                .any(|f| f.ends_with(".sln") || f.ends_with(".slnx"))
        {
            return Err(Error::Unsupported(
                "A .NET solution was found but no project file at the root or one folder down."
                    .into(),
            ));
        }
        return Ok(None);
    }
    let mut notes = Vec::new();

    // A web project wins; else the only project.
    let read: Vec<(String, String)> = projects
        .iter()
        .filter_map(|p| src.read(p).map(|t| (p.clone(), t)))
        .collect();
    let web: Vec<&(String, String)> = read
        .iter()
        .filter(|(_, t)| t.contains("Microsoft.NET.Sdk.Web"))
        .collect();
    let (path, text) = match (web.as_slice(), read.as_slice()) {
        ([one], _) => (*one).clone(),
        ([], [one]) => one.clone(),
        _ => {
            let runnable: Vec<&(String, String)> = read
                .iter()
                .filter(|(_, t)| {
                    t.contains("<OutputType>Exe</OutputType>")
                        || t.contains("Microsoft.NET.Sdk.Web")
                })
                .collect();
            match runnable.as_slice() {
                [one] => (*one).clone(),
                _ => {
                    return Err(Error::Unsupported(format!(
                        "Several .NET projects ({}). Set a build command.",
                        projects.join(", ")
                    )));
                }
            }
        }
    };
    let is_web = text.contains("Microsoft.NET.Sdk.Web");
    notes.push(format!(
        "Publishes {path}{}.",
        if is_web { " (ASP.NET Core)" } else { "" }
    ));

    // Version: global.json SDK, else the target framework.
    let tfm = tag(&text, "TargetFramework").or_else(|| {
        tag(&text, "TargetFrameworks").and_then(|t| t.split(';').next_back().map(str::to_owned))
    });
    let global = src.read("global.json").and_then(|g| {
        let v: serde_json::Value = serde_json::from_str(&g).ok()?;
        v["sdk"]["version"].as_str().map(str::to_owned)
    });
    let (major, from) = if let Some(g) = &global {
        (
            g.split('.').next().and_then(|m| m.parse::<u64>().ok()),
            format!("global.json (\"{g}\")"),
        )
    } else if let Some(t) = &tfm {
        (
            t.strip_prefix("net")
                .and_then(|r| r.split('.').next())
                .and_then(|m| m.parse::<u64>().ok()),
            format!("TargetFramework {t}"),
        )
    } else {
        (Some(VERSIONS[0]), "the default".into())
    };
    let major = match major {
        Some(m) if VERSIONS.contains(&m) => m,
        _ => {
            return Err(Error::Unsupported(format!(
                ".NET from {from} is not supported. Supported: 8, 9 and 10."
            )));
        }
    };
    notes.push(format!(".NET {major} from {from}."));

    let assembly = tag(&text, "AssemblyName").unwrap_or_else(|| {
        path.rsplit('/')
            .next()
            .unwrap_or(&path)
            .rsplit_once('.')
            .map(|(n, _)| n.to_owned())
            .unwrap_or_default()
    });
    if !safe_name(&assembly) || !safe_path(&path) {
        return Err(Error::Unsupported(format!(
            "The project name \"{assembly}\" has characters ploypack does not accept."
        )));
    }

    let build_cmd = match &opts.build_command {
        Some(b) => b.trim().to_owned(),
        None => format!("dotnet publish {path} -c Release -o /app/out"),
    };
    let mut start = format!("ASPNETCORE_HTTP_PORTS=${{PORT:-{PORT}}} dotnet /app/{assembly}.dll");
    if let Some(s) = crate::chosen_start(src, opts, &mut notes) {
        start = s;
    }
    let runtime_image = if is_web {
        format!("mcr.microsoft.com/dotnet/aspnet:{major}.0")
    } else {
        format!("mcr.microsoft.com/dotnet/runtime:{major}.0")
    };

    Ok(Some(Plan {
        provider: "dotnet".into(),
        runtime: Runtime {
            name: "dotnet".into(),
            version: format!("{major}.0"),
        },
        base_image: format!("mcr.microsoft.com/dotnet/sdk:{major}.0"),
        package_manager: "nuget".into(),
        env: BTreeMap::from([
            ("DOTNET_CLI_TELEMETRY_OPTOUT".to_owned(), "1".to_owned()),
            ("DOTNET_NOLOGO".to_owned(), "1".to_owned()),
        ]),
        tools: Vec::new(),
        setup: Vec::new(),
        install: Step::none(),
        build: Some(Step::new(build_cmd).cached(&["/root/.nuget/packages"])),
        runtime_env: BTreeMap::new(),
        runtime_stage: Some(RuntimeStage {
            base_image: runtime_image,
            env: BTreeMap::new(),
            setup: Vec::new(),
            copy: vec![copy("/app/out", "/app")],
        }),
        port: Some(PORT),
        start,
        ignore: vec![".git".into(), "bin".into(), "obj".into()],
        notes,
    }))
}

/// Project files at the root, else one folder down.
fn find_projects(src: &dyn Source) -> Vec<String> {
    let is_proj = |f: &str| PROJECT_EXT.iter().any(|e| f.ends_with(e));
    let root: Vec<String> = src.list("").into_iter().filter(|f| is_proj(f)).collect();
    if !root.is_empty() {
        return root;
    }
    let mut out = Vec::new();
    for d in src.list("") {
        let Some(d) = d.strip_suffix('/') else {
            continue;
        };
        if d.starts_with('.') || ["node_modules", "bin", "obj", "test", "tests"].contains(&d) {
            continue;
        }
        for f in src.list(d) {
            if is_proj(&f) {
                out.push(format!("{d}/{f}"));
            }
        }
    }
    out
}

/// The text of `<name>...</name>` in an MSBuild file.
fn tag(xml: &str, name: &str) -> Option<String> {
    let open = format!("<{name}>");
    let i = xml.find(&open)? + open.len();
    let end = xml[i..].find('<')?;
    let v = xml[i..i + end].trim();
    (!v.is_empty()).then(|| v.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::MemSource;

    #[test]
    fn web_project() {
        let s = MemSource::new()
            .file(
                "api.csproj",
                "<Project Sdk=\"Microsoft.NET.Sdk.Web\"><PropertyGroup><TargetFramework>net9.0</TargetFramework></PropertyGroup></Project>",
            )
            .file("Program.cs", "");
        let pl = plan(&s, &Options::default()).unwrap().unwrap();
        assert_eq!(pl.base_image, "mcr.microsoft.com/dotnet/sdk:9.0");
        assert_eq!(
            pl.build.unwrap().command,
            "dotnet publish api.csproj -c Release -o /app/out"
        );
        assert_eq!(
            pl.runtime_stage.unwrap().base_image,
            "mcr.microsoft.com/dotnet/aspnet:9.0"
        );
        assert_eq!(
            pl.start,
            "ASPNETCORE_HTTP_PORTS=${PORT:-8080} dotnet /app/api.dll"
        );
        let d = crate::dockerfile(
            &plan(&s, &Options::default()).unwrap().unwrap(),
            &Options::default(),
        );
        assert!(d.contains("ASPNETCORE_HTTP_PORTS=${PORT:-8080} exec dotnet /app/api.dll"));
    }

    #[test]
    fn global_json_and_subfolder() {
        let s = MemSource::new()
            .file("global.json", r#"{"sdk":{"version":"8.0.404"}}"#)
            .file("src/App/App.csproj", "<Project Sdk=\"Microsoft.NET.Sdk\"><OutputType>Exe</OutputType><TargetFramework>net8.0</TargetFramework></Project>");
        // Two levels down is not searched.
        assert!(plan(&s, &Options::default()).is_err());
        let s = MemSource::new()
            .file("global.json", r#"{"sdk":{"version":"8.0.404"}}"#)
            .file("App/App.csproj", "<Project Sdk=\"Microsoft.NET.Sdk\"><TargetFramework>net8.0</TargetFramework></Project>");
        let pl = plan(&s, &Options::default()).unwrap().unwrap();
        assert_eq!(pl.runtime.version, "8.0");
        assert_eq!(
            pl.runtime_stage.unwrap().base_image,
            "mcr.microsoft.com/dotnet/runtime:8.0"
        );
        let s = MemSource::new().file("x.csproj", "<TargetFramework>net6.0</TargetFramework>");
        assert!(plan(&s, &Options::default()).is_err());
    }
}
