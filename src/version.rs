//! Node.js version selection. ploypack builds on official images, one per major, so a request
//! (an exact version, a range or an alias) resolves to one supported major.

use semver::{Version, VersionReq};

/// Majors with an official image, newest first. Those in [`NODE_EOL`] get no fixes any more
/// but still build, so older apps keep working; the plan notes it.
pub const NODE_MAJORS: [u64; 8] = [26, 25, 24, 23, 22, 21, 20, 18];
/// Used when the app names no version, and preferred when a range allows it.
pub const NODE_DEFAULT: u64 = 22;
/// The newest LTS line on 2026-12-09 (Node 26 entered LTS in October 2026).
pub const NODE_LTS: u64 = 26;
pub const NODE_EOL: [u64; 6] = [25, 23, 21, 20, 18, 19];

/// Resolves a version request to a supported major. `Err` names what was asked for.
pub fn node_major(request: &str) -> Result<u64, String> {
    let r = request.trim().trim_start_matches(['v', 'V', '=']).trim();
    let lower = r.to_ascii_lowercase();
    match lower.as_str() {
        "" | "*" | "x" | "latest" | "current" | "node" | "stable" => {
            return Ok(if lower.is_empty() || lower == "*" || lower == "x" {
                NODE_DEFAULT
            } else {
                NODE_MAJORS[0]
            });
        }
        "lts" | "lts/*" => return Ok(NODE_LTS),
        "lts/iron" => return Ok(20),
        "lts/jod" => return Ok(22),
        "lts/krypton" => return Ok(24),
        _ => {}
    }
    let allowed: Vec<u64> = NODE_MAJORS
        .iter()
        .copied()
        .filter(|m| allows(&lower, *m))
        .collect();
    // A range prefers the default, then the newest supported line, then an old one.
    if allowed.contains(&NODE_DEFAULT) {
        Ok(NODE_DEFAULT)
    } else if let Some(m) = allowed
        .iter()
        .find(|m| !NODE_EOL.contains(m))
        .or(allowed.first())
    {
        Ok(*m)
    } else {
        Err(request.trim().to_owned())
    }
}

/// Whether an npm-style range allows some version of `major`.
fn allows(range: &str, major: u64) -> bool {
    range.split("||").any(|alt| {
        let Some(req) = to_req(alt.trim()) else {
            return false;
        };
        (0..100).any(|minor| {
            [0, 99]
                .iter()
                .any(|patch| req.matches(&Version::new(major, minor, *patch)))
        })
    })
}

/// Converts one npm range alternative (space-separated comparators, `x` wildcards, `a - b`
/// hyphen ranges) to the `semver` crate's syntax.
fn to_req(alt: &str) -> Option<VersionReq> {
    if alt.is_empty() {
        return VersionReq::parse("*").ok();
    }
    let parts: Vec<&str> = alt.split_whitespace().collect();
    let comparators: Vec<String> = if parts.len() == 3 && parts[1] == "-" {
        vec![format!(">={}", parts[0]), format!("<={}", upper(parts[2]))]
    } else {
        // `>= 18` is written with a space sometimes: glue an operator to the next token.
        let mut out: Vec<String> = Vec::new();
        let mut pending = String::new();
        for p in parts {
            if p.chars().all(|c| "<>=~^".contains(c)) {
                pending.push_str(p);
            } else {
                out.push(format!("{pending}{}", p.trim_start_matches(['v', 'V'])));
                pending.clear();
            }
        }
        out
    };
    VersionReq::parse(&comparators.join(", ")).ok()
}

/// The upper end of a hyphen range: `20` means every 20.x.
fn upper(v: &str) -> String {
    match v.split('.').count() {
        1 => format!("{v}.999.999"),
        2 => format!("{v}.999"),
        _ => v.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_requests() {
        for (req, want) in [
            ("22", 22),
            ("v24.3.1", 24),
            ("20.x", 20),
            ("26", 26),
            (">=18", 22),
            (">= 18", 22),
            (">=24", 26),
            ("^20 || ^22", 22),
            ("^24.1.0", 24),
            ("~20.11", 20),
            ("~22.11.5", 22),
            ("18 - 24", 22),
            (">=24 <26", 24),
            ("lts/*", NODE_LTS),
            ("lts/jod", 22),
            ("23.5.0", 23),
            ("18.20.5", 18),
            (">=23 <25", 24),
            ("^23", 23),
            ("node", 26),
            ("", 22),
            ("*", 22),
        ] {
            assert_eq!(node_major(req), Ok(want), "{req}");
        }
    }

    #[test]
    fn refuses_unsupported() {
        assert!(node_major("17").is_err());
        assert!(node_major("^16").is_err());
        assert!(node_major("lts/hydrogen").is_err());
        assert!(node_major("not a version").is_err());
    }
}
