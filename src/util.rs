//! Helpers every provider uses: safe values from repository files, version files, Procfile.

use crate::source::Source;

/// A relative path inside the app, made of plain characters, safe in a shell command and a
/// Dockerfile `COPY`.
pub fn safe_path(p: &str) -> bool {
    !p.is_empty()
        && p.len() <= 200
        && !p.starts_with('/')
        && !p.split('/').any(|c| c.is_empty() || c == "." || c == "..")
        && p.chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-/@+".contains(c))
}

/// A name safe as a shell word: a binary, module or package name.
pub fn safe_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 100
        && !s.starts_with('-')
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-+".contains(c))
}

/// A version or version range made only of characters safe inside single quotes.
pub fn safe_version(v: &str) -> bool {
    !v.is_empty()
        && v.len() <= 40
        && v.chars().any(|c| c.is_ascii_digit())
        && v.chars()
            .all(|c| c.is_ascii_alphanumeric() || ".*^~<>=!, |-_+".contains(c))
}

/// The first non-empty, non-comment line.
pub fn first_line(s: &str) -> Option<String> {
    s.lines()
        .map(|l| l.split('#').next().unwrap_or("").trim())
        .find(|l| !l.is_empty())
        .map(str::to_owned)
}

/// The version of a tool named in `.tool-versions` or a mise file, with the file it came from.
pub fn tool_version(src: &dyn Source, names: &[&str]) -> Option<(String, String)> {
    if let Some(t) = src.read(".tool-versions") {
        for l in t.lines() {
            let mut it = l.split('#').next().unwrap_or("").split_whitespace();
            if let (Some(k), Some(v)) = (it.next(), it.next()) {
                if names.contains(&k) {
                    return Some((v.to_owned(), ".tool-versions".into()));
                }
            }
        }
    }
    for file in ["mise.toml", ".mise.toml"] {
        if let Some(v) = src.read(file).and_then(|t| mise_tool(&t, names)) {
            return Some((v, file.into()));
        }
    }
    None
}

/// `name = "1.2"` (or `name = { version = "1.2" }`) under `[tools]` in a mise file.
pub fn mise_tool(toml: &str, names: &[&str]) -> Option<String> {
    let mut in_tools = false;
    for l in toml.lines() {
        let l = l.split('#').next().unwrap_or("").trim();
        if l.starts_with('[') {
            in_tools = l == "[tools]";
        } else if in_tools {
            if let Some((k, v)) = l.split_once('=') {
                let k = k.trim().trim_matches('"');
                if names.contains(&k) {
                    let v = v.trim();
                    let v = match v.find("version") {
                        Some(i) if v.starts_with('{') => v[i + 7..]
                            .trim_start_matches([' ', '='])
                            .split([',', '}'])
                            .next()
                            .unwrap_or(""),
                        _ => v,
                    };
                    let v = v.trim().trim_matches(['"', '\'']);
                    return (!v.is_empty()).then(|| v.to_owned());
                }
            }
        }
    }
    None
}

/// The `web:` command of a Procfile.
pub fn procfile_web(src: &dyn Source) -> Option<String> {
    let p = src.read("Procfile")?;
    p.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        let v = v.trim();
        (k.trim() == "web" && !v.is_empty() && !v.contains('\0')).then(|| v.to_owned())
    })
}

/// The value of a simple `key = "value"` line in a TOML section (`""` is the top level).
pub fn toml_value(toml: &str, section: &str, key: &str) -> Option<String> {
    let mut current = String::new();
    for l in toml.lines() {
        let l = l.split('#').next().unwrap_or("").trim();
        if l.starts_with('[') {
            current = l.trim_matches(['[', ']']).trim().to_owned();
        } else if current == section {
            if let Some((k, v)) = l.split_once('=') {
                if k.trim().trim_matches('"') == key {
                    let v = v.trim().trim_matches(['"', '\'']);
                    return Some(v.to_owned());
                }
            }
        }
    }
    None
}

/// apt packages, installed with no recommends and the lists removed.
pub fn apt(packages: &[&str]) -> String {
    format!(
        "apt-get update && apt-get install -y --no-install-recommends {} && rm -rf /var/lib/apt/lists/*",
        packages.join(" ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::MemSource;

    #[test]
    fn values_from_files() {
        assert!(safe_path("cmd/server"));
        assert!(!safe_path("../x"));
        assert!(!safe_path("a b"));
        assert!(!safe_path("a;b"));
        assert!(safe_name("my_app-2"));
        assert!(!safe_name("-rf"));
        assert!(!safe_name("a$(x)"));
        assert!(safe_version(">=3.10,<3.13"));
        assert!(!safe_version("3'; rm"));
        let s = MemSource::new()
            .file(".tool-versions", "nodejs 22\npython 3.12.1 # x\n")
            .file("mise.toml", "[tools]\nruby = { version = \"3.3\" }\n")
            .file(
                "Procfile",
                "release: x\nweb: gunicorn app:app --bind 0.0.0.0:$PORT\n",
            );
        assert_eq!(
            tool_version(&s, &["python"]),
            Some(("3.12.1".into(), ".tool-versions".into()))
        );
        assert_eq!(
            tool_version(&s, &["ruby"]),
            Some(("3.3".into(), "mise.toml".into()))
        );
        assert_eq!(
            procfile_web(&s).as_deref(),
            Some("gunicorn app:app --bind 0.0.0.0:$PORT")
        );
        assert_eq!(
            toml_value(
                "[package]\nname = \"x\"\n[bin]\nname = \"y\"\n",
                "package",
                "name"
            ),
            Some("x".into())
        );
    }
}
