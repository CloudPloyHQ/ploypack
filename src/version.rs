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

/// A `major.minor` line, such as Python 3.13 or Go 1.26.
pub type Line = (u64, u64);

/// Picks a supported line for a version request in the usual notations: exact (`3.12.4`,
/// `3.12`), comparators (`>=3.10,<3.13`, `>= 3.1`), PEP 440 (`~=3.11`, `==3.12.*`), Ruby
/// (`~> 3.2`) and Poetry (`^3.11`, `~3.11`). `lines` is newest first. A request several lines
/// allow picks `default` when allowed, else the newest line not in `eol`, else the newest.
pub fn pick(request: &str, lines: &[Line], default: Line, eol: &[Line]) -> Result<Line, String> {
    let r = request.trim();
    // `latest` and `stable` (mise, asdf): the newest supported line.
    if matches!(r, "latest" | "stable") {
        return lines.first().copied().ok_or_else(|| r.to_owned());
    }
    let alts: Vec<Vec<Cmp>> = r
        .split("||")
        .map(|alt| parse_cmps(alt.trim()))
        .collect::<Option<_>>()
        .ok_or_else(|| r.to_owned())?;
    let allowed: Vec<Line> = lines
        .iter()
        .copied()
        .filter(|l| {
            alts.iter()
                .any(|cmps| (0..200).any(|p| cmps.iter().all(|c| c.matches((l.0, l.1, p)))))
        })
        .collect();
    if allowed.contains(&default) {
        Ok(default)
    } else if let Some(l) = allowed
        .iter()
        .find(|l| !eol.contains(l))
        .or(allowed.first())
    {
        Ok(*l)
    } else {
        Err(r.to_owned())
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Op {
    Eq,
    Ne,
    Ge,
    Gt,
    Le,
    Lt,
}

#[derive(Debug, Clone, Copy)]
struct Cmp {
    op: Op,
    /// major, minor, patch; `None` parts are wildcards for `Eq`/`Ne` and 0 otherwise.
    v: (u64, Option<u64>, Option<u64>),
}

impl Cmp {
    fn matches(&self, (ma, mi, pa): (u64, u64, u64)) -> bool {
        let (vm, vn, vp) = self.v;
        match self.op {
            Op::Eq | Op::Ne => {
                let eq = ma == vm && vn.is_none_or(|n| n == mi) && vp.is_none_or(|p| p == pa);
                (self.op == Op::Eq) == eq
            }
            op => {
                let have = (ma, mi, pa);
                let want = (vm, vn.unwrap_or(0), vp.unwrap_or(0));
                match op {
                    Op::Ge => have >= want,
                    Op::Gt => have > want,
                    Op::Le => have <= want,
                    _ => have < want,
                }
            }
        }
    }
}

fn parse_version(s: &str) -> Option<(u64, Option<u64>, Option<u64>)> {
    let s = s.trim().trim_start_matches(['v', 'V']);
    let mut parts = s.split('.');
    let num = |p: Option<&str>| -> Option<Option<u64>> {
        match p {
            None | Some("*") | Some("x") | Some("X") => Some(None),
            Some(p) => {
                // `3.12.4rc1`, `1.23.0-beta`: keep the leading digits.
                let d: String = p.chars().take_while(char::is_ascii_digit).collect();
                d.parse().ok().map(Some)
            }
        }
    };
    let major = num(parts.next())??;
    let minor = num(parts.next())?;
    let patch = if minor.is_some() {
        num(parts.next())?
    } else {
        None
    };
    Some((major, minor, patch))
}

fn parse_cmps(alt: &str) -> Option<Vec<Cmp>> {
    if alt.is_empty() || alt == "*" {
        return Some(Vec::new());
    }
    // Glue an operator written apart from its version (`>= 3.1`).
    let mut tokens: Vec<String> = Vec::new();
    for t in alt.split([',', ' ']).filter(|t| !t.is_empty()) {
        if t.chars().all(|c| "<>=!~^".contains(c)) {
            tokens.push(t.to_owned());
        } else if let Some(last) = tokens
            .last_mut()
            .filter(|l| l.chars().all(|c| "<>=!~^".contains(c)))
        {
            last.push_str(t);
        } else {
            tokens.push(t.to_owned());
        }
    }
    let mut out = Vec::new();
    for t in tokens {
        let ops = ["~>", "~=", "==", "!=", ">=", "<=", "^", "~", ">", "<", "="];
        let (op, rest) = ops
            .iter()
            .find_map(|o| t.strip_prefix(o).map(|r| (*o, r)))
            .unwrap_or(("", t.as_str()));
        let v = parse_version(rest)?;
        let (ma, mi, pa) = v;
        match op {
            "" | "=" | "==" => out.push(Cmp { op: Op::Eq, v }),
            "!=" => out.push(Cmp { op: Op::Ne, v }),
            ">=" => out.push(Cmp { op: Op::Ge, v }),
            ">" => out.push(Cmp { op: Op::Gt, v }),
            "<=" => out.push(Cmp { op: Op::Le, v }),
            "<" => out.push(Cmp { op: Op::Lt, v }),
            // Pessimistic: `~> 3.2` is >=3.2 and 3.x; `~> 3.2.1` is >=3.2.1 and 3.2.x.
            "~>" | "~=" => {
                out.push(Cmp { op: Op::Ge, v });
                let fixed = match (mi, pa) {
                    (Some(n), Some(_)) => (ma, Some(n), None),
                    _ => (ma, None, None),
                };
                out.push(Cmp {
                    op: Op::Eq,
                    v: fixed,
                });
            }
            // Caret: same major (same minor for 0.x).
            "^" => {
                out.push(Cmp { op: Op::Ge, v });
                out.push(Cmp {
                    op: Op::Eq,
                    v: if ma == 0 {
                        (0, mi, None)
                    } else {
                        (ma, None, None)
                    },
                });
            }
            // Tilde: same minor.
            "~" => {
                out.push(Cmp { op: Op::Ge, v });
                out.push(Cmp {
                    op: Op::Eq,
                    v: (ma, Some(mi.unwrap_or(0)), None),
                });
            }
            _ => return None,
        }
    }
    Some(out)
}

#[cfg(test)]
mod pick_tests {
    use super::*;

    const PY: [Line; 7] = [(3, 15), (3, 14), (3, 13), (3, 12), (3, 11), (3, 10), (3, 9)];

    #[test]
    fn picks_lines() {
        let p = |r: &str| pick(r, &PY, (3, 13), &[(3, 9)]);
        assert_eq!(p("3.11.4"), Ok((3, 11)));
        assert_eq!(p("3.12"), Ok((3, 12)));
        assert_eq!(p(">=3.10,<3.13"), Ok((3, 12)));
        assert_eq!(p(">= 3.8"), Ok((3, 13)));
        assert_eq!(p("~=3.11"), Ok((3, 13)));
        assert_eq!(p("~=3.11.2"), Ok((3, 11)));
        assert_eq!(p("==3.12.*"), Ok((3, 12)));
        assert_eq!(p("^3.10"), Ok((3, 13)));
        assert_eq!(p("~3.10"), Ok((3, 10)));
        assert_eq!(p(">3.13"), Ok((3, 13)));
        assert_eq!(p(">=3.14"), Ok((3, 15)));
        assert_eq!(p("3.14.0rc2"), Ok((3, 14)));
        assert_eq!(p("<3.10"), Ok((3, 9)));
        assert!(p("3.8").is_err());
        assert!(p("2.7").is_err());
        assert!(p("nope").is_err());
        let rb = [(4, 0), (3, 4), (3, 3), (3, 2)];
        assert_eq!(pick("~> 3.2", &rb, (3, 4), &[]), Ok((3, 4)));
        assert_eq!(pick("~> 3.2.1", &rb, (3, 4), &[]), Ok((3, 2)));
        assert_eq!(pick(">= 3.3", &rb, (3, 4), &[]), Ok((3, 4)));
        assert_eq!(pick("4.0.0", &rb, (3, 4), &[]), Ok((4, 0)));
    }
}
