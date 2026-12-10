//! Java apps built with Maven or Gradle into a runnable jar (Spring Boot and others). Built on a
//! JDK, run on the matching JRE.

use std::collections::BTreeMap;

use crate::plan::{Plan, Runtime, RuntimeStage, Step, copy};
use crate::source::Source;
use crate::util::{first_line, tool_version};
use crate::{Error, Options};

/// LTS releases with official Temurin images, newest first.
const LTS: [u64; 5] = [25, 21, 17, 11, 8];
const DEFAULT: u64 = 21;
const PORT: u16 = 8080;

#[derive(PartialEq, Clone, Copy)]
enum Tool {
    Maven,
    Gradle,
}

pub fn plan(src: &dyn Source, opts: &Options) -> Result<Option<Plan>, Error> {
    let tool = if src.exists("pom.xml") || src.exists("mvnw") {
        Tool::Maven
    } else if [
        "build.gradle",
        "build.gradle.kts",
        "settings.gradle",
        "settings.gradle.kts",
        "gradlew",
    ]
    .iter()
    .any(|f| src.exists(f))
    {
        Tool::Gradle
    } else {
        return Ok(None);
    };
    let mut notes = Vec::new();

    let (java, why) = version(src, tool)?;
    notes.push(why);

    let wrapper = match tool {
        Tool::Maven => src.exists("mvnw") && src.exists(".mvn/wrapper"),
        Tool::Gradle => src.exists("gradlew") && src.exists("gradle/wrapper"),
    };
    let image = if wrapper {
        format!("eclipse-temurin:{java}-jdk")
    } else {
        match tool {
            Tool::Maven => format!("maven:3-eclipse-temurin-{java}"),
            Tool::Gradle => format!("gradle:jdk{java}"),
        }
    };
    let spring = [
        "pom.xml",
        "build.gradle",
        "build.gradle.kts",
        "app/build.gradle",
        "app/build.gradle.kts",
    ]
    .iter()
    .filter_map(|f| src.read(f))
    .any(|t| t.contains("spring-boot") || t.contains("org.springframework.boot"));

    let (build_cmd, cache) = match (&opts.build_command, tool) {
        (Some(b), _) => {
            notes.push("Build command set by the caller.".into());
            (b.trim().to_owned(), "/root/.m2")
        }
        (None, Tool::Maven) => {
            let mvn = if wrapper {
                "chmod +x mvnw && ./mvnw"
            } else {
                "mvn"
            };
            notes.push(format!(
                "Maven{} packages the jar, tests skipped.",
                if wrapper { " (wrapper)" } else { "" }
            ));
            (format!("{mvn} -B -DskipTests package"), "/root/.m2")
        }
        (None, Tool::Gradle) => {
            let gradle = if wrapper {
                "chmod +x gradlew && ./gradlew"
            } else {
                "gradle"
            };
            let task = if spring { "bootJar" } else { "build -x test" };
            notes.push(format!(
                "Gradle{} runs {task}.",
                if wrapper { " (wrapper)" } else { "" }
            ));
            (format!("{gradle} --no-daemon {task}"), "/root/.gradle")
        }
    };
    // The runnable jar is the largest one the build wrote, leaving out plain, source and
    // javadoc jars.
    let collect = "jar=$(ls -S target/*.jar build/libs/*.jar */target/*.jar */build/libs/*.jar 2>/dev/null | grep -v -e '-plain.jar$' -e '-sources.jar$' -e '-javadoc.jar$' -e '/original-' | head -n 1) && test -n \"$jar\" && cp \"$jar\" /app/app.jar";
    let build = Step::new(format!("{build_cmd} && {collect}")).cached(&[cache]);
    // The Maven wrapper unpacks Maven with unzip when it is there, else with tar. The JDK
    // images ship no unzip, and their tar (Ubuntu 26.04) fails with "Function not implemented"
    // under older Docker seccomp profiles (such as AWS CodeBuild's), so unzip is installed.
    let setup = if wrapper && tool == Tool::Maven {
        notes.push("Maven wrapper: unzip is installed to unpack Maven.".into());
        vec![crate::util::apt(&["unzip"])]
    } else {
        Vec::new()
    };
    if spring {
        notes.push("Spring Boot: server.port follows PORT.".into());
    }

    let mut start =
        format!("java -XX:MaxRAMPercentage=75.0 -Dserver.port=${{PORT:-{PORT}}} -jar /app/app.jar");
    if let Some(s) = crate::chosen_start(src, opts, &mut notes) {
        start = s;
    }
    let jre = if java == 8 || java == 11 || java >= 17 {
        format!("eclipse-temurin:{java}-jre")
    } else {
        format!("eclipse-temurin:{java}-jdk")
    };
    notes.push(format!("Runs on {jre}."));

    Ok(Some(Plan {
        provider: "java".into(),
        runtime: Runtime {
            name: "java".into(),
            version: java.to_string(),
        },
        base_image: image,
        package_manager: match tool {
            Tool::Maven => "maven",
            Tool::Gradle => "gradle",
        }
        .into(),
        env: BTreeMap::new(),
        tools: Vec::new(),
        setup,
        install: Step::none(),
        build: Some(build),
        runtime_env: BTreeMap::new(),
        runtime_stage: Some(RuntimeStage {
            base_image: jre,
            env: BTreeMap::new(),
            setup: Vec::new(),
            copy: vec![copy("/app/app.jar", "/app/app.jar")],
        }),
        port: Some(PORT),
        start,
        ignore: vec![
            ".git".into(),
            "target".into(),
            "build".into(),
            ".gradle".into(),
        ],
        notes,
    }))
}

/// The Java release: a version file, then the build file; an in-between release builds on the
/// next LTS.
fn version(src: &dyn Source, tool: Tool) -> Result<(u64, String), Error> {
    let from_build = || -> Option<(String, String)> {
        let files: &[&str] = match tool {
            Tool::Maven => &["pom.xml"],
            Tool::Gradle => &[
                "build.gradle",
                "build.gradle.kts",
                "app/build.gradle",
                "app/build.gradle.kts",
            ],
        };
        for f in files {
            let Some(t) = src.read(f) else { continue };
            for (pat, end) in [
                ("<java.version>", "<"),
                ("<maven.compiler.release>", "<"),
                ("<release>", "<"),
                ("<maven.compiler.target>", "<"),
                ("JavaLanguageVersion.of(", ")"),
                ("JavaVersion.VERSION_", "\n"),
                ("sourceCompatibility = ", "\n"),
                ("jvmToolchain(", ")"),
            ] {
                if let Some(i) = t.find(pat) {
                    let rest = &t[i + pat.len()..];
                    let v = rest
                        .split(end)
                        .next()
                        .unwrap_or("")
                        .trim()
                        .trim_matches(['\'', '"'])
                        .replace('_', ".");
                    if !v.is_empty() {
                        return Some((v, (*f).to_owned()));
                    }
                }
            }
        }
        None
    };
    let asked = src
        .read(".java-version")
        .and_then(|s| first_line(&s))
        .map(|v| (v, ".java-version".to_owned()))
        .or_else(|| tool_version(src, &["java"]))
        .or_else(|| {
            src.read("system.properties").and_then(|p| {
                p.lines().find_map(|l| {
                    l.strip_prefix("java.runtime.version=")
                        .map(|v| (v.trim().to_owned(), "system.properties".to_owned()))
                })
            })
        })
        .or_else(from_build);
    let Some((req, from)) = asked else {
        return Ok((
            DEFAULT,
            format!("Java {DEFAULT}, the default (no version named)."),
        ));
    };
    // `17`, `1.8`, `21.0.2`, `temurin-21`, `zulu-17.0.9`.
    let digits = req
        .rsplit('-')
        .next()
        .unwrap_or(&req)
        .trim_start_matches("1.");
    let major: Option<u64> = digits.split('.').next().and_then(|m| m.parse().ok());
    match major.and_then(|m| LTS.iter().rev().find(|l| **l >= m).copied()) {
        Some(l) => Ok((l, format!("Java {l} from {from} (\"{req}\")."))),
        None => Err(Error::Unsupported(format!(
            "Java \"{req}\" from {from} is not supported. Supported: 8, 11, 17, 21 and 25."
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::MemSource;

    #[test]
    fn spring_boot_maven_wrapper() {
        let s = MemSource::new()
            .file("pom.xml", "<project><parent><artifactId>spring-boot-starter-parent</artifactId></parent><properties><java.version>17</java.version></properties></project>")
            .file("mvnw", "")
            .dir(".mvn/wrapper");
        let pl = plan(&s, &Options::default()).unwrap().unwrap();
        assert_eq!(pl.base_image, "eclipse-temurin:17-jdk");
        assert!(
            pl.build
                .as_ref()
                .unwrap()
                .command
                .starts_with("chmod +x mvnw && ./mvnw -B -DskipTests package && jar=")
        );
        // unzip, so the wrapper never unpacks Maven with tar.
        assert_eq!(pl.setup.len(), 1);
        assert!(pl.setup[0].contains("install -y --no-install-recommends unzip"));
        assert_eq!(
            pl.runtime_stage.unwrap().base_image,
            "eclipse-temurin:17-jre"
        );
        assert!(pl.start.contains("-Dserver.port=${PORT:-8080}"));
    }

    #[test]
    fn gradle_toolchain_and_versions() {
        let s = MemSource::new().file(
            "build.gradle.kts",
            "plugins { id(\"org.springframework.boot\") }\njava { toolchain { languageVersion = JavaLanguageVersion.of(23) } }\n",
        );
        let pl = plan(&s, &Options::default()).unwrap().unwrap();
        assert_eq!(pl.runtime.version, "25");
        assert_eq!(pl.base_image, "gradle:jdk25");
        assert!(
            pl.build
                .unwrap()
                .command
                .starts_with("gradle --no-daemon bootJar")
        );
        let s = MemSource::new()
            .file("pom.xml", "<project/>")
            .file(".java-version", "1.8\n");
        assert_eq!(
            plan(&s, &Options::default())
                .unwrap()
                .unwrap()
                .runtime
                .version,
            "8"
        );
        let s = MemSource::new()
            .file("pom.xml", "<project/>")
            .file(".java-version", "26\n");
        assert!(plan(&s, &Options::default()).is_err());
    }
}
