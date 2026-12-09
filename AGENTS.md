# AGENTS.md: ploypack

Public, Apache-2.0. A Rust library and CLI that detects how to build an app and writes a plain
Dockerfile. CloudPloy's brain uses it as a library; anyone can use the CLI.

## Layout

- `src/lib.rs`: `plan()`, `Options`, `Error`; tries each provider in turn.
- `src/node.rs`: Node.js and Bun provider (hands builds with no server to `staticsite`).
- `src/deno.rs`, `src/python.rs`, `src/golang.rs`, `src/rust.rs`, `src/ruby.rs`, `src/java.rs`,
  `src/dotnet.rs`, `src/elixir.rs`, `src/staticsite.rs`: one provider per language, each
  `plan(src, opts) -> Result<Option<Plan>, Error>`; `lib.rs` tries them in order.
- `src/plan.rs`: `Plan`, `Step`, `RuntimeStage` (second stage for compiled languages).
- `src/util.rs`: validators (`safe_path`, `safe_name`, `safe_version`) and version-file readers.
- `src/version.rs`: version requests (Node majors; `pick` for `major.minor` lines).
- `src/dockerfile.rs`: renders a `Plan` as a Dockerfile and a `Dockerfile.dockerignore`.
- `src/source.rs`: `Source` trait, `DirSource` (never follows symlinks), `MemSource`.
- `src/main.rs`: the `ploypack` CLI.
- `e2e/run.py`: generates, builds with plain `docker build`, runs and checks real apps.
- `e2e/CANDIDATES.md`: which corpus apps each provider plans, and the known gaps.

## Rules

1. **Output is a plain Dockerfile.** No `# syntax=` line, no custom frontend, no version
   manager downloads during the build. Base images are official language images by plain name;
   callers remap them (`Options::images`).
2. **Never write to the app's repository.** `generate` writes only into its output folder.
3. **Untrusted input.** Repository files are attacker-controlled: never put a value read from
   them into the Dockerfile unless it is validated (see `safe_path`, version parsing). Caller
   commands must be one line.
4. **Explain every choice** in `Plan::notes`.
5. **Exit codes are a contract:** 1 means "not detected" (callers fall back), 2 "cannot build".
6. Few dependencies (`serde`, `serde_json`, `semver`). Ask before adding one.

## Commands

```sh
cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
e2e/run.py target/debug/ploypack <app dirs>
```

Railpack's `examples/` (MIT) make a good test corpus: `e2e/run.py` checks the
`expectedOutput` in their `test.json`.
