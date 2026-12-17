# ploypack

ploypack looks at an app's source, works out how to build it, and writes a **plain Dockerfile**
you can read, keep and edit.

- **Readable output.** The result is an ordinary Dockerfile, not a hidden build plan. Copy it
  into your repository as `Dockerfile` and you own the build.
- **Standard images, no tool downloads during the build.** Each Dockerfile starts from an official
  language image (`node:22-slim`, `oven/bun:1-slim`, ...). No custom BuildKit frontend and no
  version manager inside the build. Image names can be remapped, for example to a mirror pinned by digest.
- **Builds with plain `docker build`.** It needs only Docker's built-in BuildKit (Docker 23 or
  later). Package manager caches use BuildKit cache mounts, so they stay out of the image.
- **Explains itself.** Every choice (version, package manager, commands) is written as a comment
  at the top of the Dockerfile and in the JSON plan.

ploypack is made by [CloudPloy](https://cloudploy.com), which uses it to build apps that have no
Dockerfile. It draws on ideas from [Railpack](https://github.com/railwayapp/railpack) and
[Nixpacks](https://github.com/railwayapp/nixpacks). The code is its own.

## Status

Early (0.x). Providers are tried in this order; the first that recognises the app plans it.

| Language | Detected by | Versions (default) | Package managers / build | Image | Port |
|---|---|---|---|---|---|
| Deno | `deno.json`, `deno.jsonc` | 2.x (2.9.9) | `deno install`; `build` task | `denoland/deno` | 8000 |
| Node.js | `package.json` | 18 to 26 (22) | npm, pnpm, Yarn 1 to 4 (Corepack), Bun | `node:N-slim` | from the app |
| Bun | `bun.lock`, `bun.lockb`, or Bun in `engines`/scripts | 1 | bun | `oven/bun:1-slim` | from the app |
| Python | `requirements.txt`, `pyproject.toml`, `Pipfile`, `setup.py`, `uv.lock`, `poetry.lock`, `manage.py`, `main.py`, `app.py`, `bot.py` | 3.9 to 3.15 (3.13) | pip, uv, Poetry, PDM, Pipenv | `python:3.N-slim` | 8000 |
| Go | `go.mod`, `go.work` | 1.22 to 1.27 (from `go.mod`) | `go build`, two stages | `golang:1.N` → `debian:trixie-slim` | 8080 |
| Rust | `Cargo.toml` | stable, or 1.70 and later | `cargo build --release`, two stages | `rust:1-slim` → `debian:trixie-slim` | 8080 |
| Ruby | `Gemfile` | 3.1 to 4.0 (3.4) | Bundler; Rails assets with Node | `ruby:3.N-slim` | 3000 (Rails), 8080 |
| Java | `pom.xml`, `build.gradle(.kts)` | LTS 8, 11, 17, 21, 25 (21) | Maven, Gradle (wrapper when present), two stages | `eclipse-temurin:N-jre` | 8080 |
| .NET | `*.csproj`, `*.fsproj`, `*.vbproj` | 8, 9, 10 | `dotnet publish`, two stages | `mcr.microsoft.com/dotnet/aspnet:N.0` | 8080 |
| Elixir | `mix.exs` | 1.15 to 1.19 (1.18) | Mix release; Phoenix assets | `elixir:1.N-slim` | 4000 |
| Static | `Staticfile`, `index.html`, or a Node app that builds to files | — | Caddy | `caddy:2-alpine` | 8080 |

A Node app with no server (a Vite, Create React App, Angular, Astro or Next.js export build)
is built with Node and served by Caddy. Node tooling inside another language's app (Laravel,
Rails, Django with Vite) is left to that language's provider. A `Procfile` `web:` line
overrides the start command for every provider; `--start-cmd` overrides both.

Not yet: PHP, Gleam, C/C++, Zig, shell-script apps, monorepo tools (Nx, Turborepo with pnpm).

## Use

```sh
cargo install ploypack            # or: cargo build --release

ploypack plan path/to/app         # the build plan as JSON
ploypack dockerfile path/to/app   # the Dockerfile on stdout
ploypack generate path/to/app     # writes path/to/app/.ploypack/Dockerfile (+ .dockerignore)
docker build -f path/to/app/.ploypack/Dockerfile path/to/app
```

`generate` writes `Dockerfile.dockerignore` next to the Dockerfile: your own `.dockerignore`
plus `.git` and `node_modules`. BuildKit uses it for that Dockerfile only, so your repository
is never changed.

Options: `--build-cmd`, `--start-cmd`, `--node-version`, `--image FROM=TO` (repeatable),
`--cache-key KEY` (keeps the app's own build caches, such as `.next/cache`, under that key),
`--out DIR`.

Exit codes: `0` done, `1` no supported language found (a platform can fall back to another
builder), `2` found but cannot be built (the message says why), `64` wrong usage.

The app gets its port from the `PORT` environment variable at run time.

### As a library

```rust
let src = ploypack::DirSource::new("path/to/app");
let opts = ploypack::Options::default();
let plan = ploypack::plan(&src, &opts)?;
let dockerfile = ploypack::dockerfile(&plan, &opts);
```

`Source` is a trait, so the files can come from anywhere (`MemSource` holds them in memory).

## How apps are planned

Every provider follows the same steps: pick the language version from the app's version file
(`.python-version`, `.ruby-version`, `.tool-versions`, `mise.toml`, `go.mod`, `global.json`,
...), refuse versions with no official image (exit 2), install dependencies from the copied
lockfiles first so that layer stays cached, run the build, then start a server on `$PORT`.
Compiled languages (Go, Rust, Java, .NET) build in one stage and run in a smaller second one.

### Node.js

1. **Version:** `--node-version`, then `.nvmrc`, `.node-version`, `.tool-versions`,
   `devEngines.runtime`, `engines.node`, else 22. A range picks 22 when it allows it, else the
   newest supported line.
2. **Package manager:** the `packageManager` field, then `devEngines.packageManager`,
   `engines.pnpm|yarn|bun`, then the lockfile, else npm. pnpm and Yarn come from Corepack.
3. **Install:** the package files are copied first, so the dependency layer stays cached
   while only source changes. Workspaces, install scripts and local dependencies copy the whole
   app first.
4. **Build:** the `build` script, if there is one, with `NODE_ENV=production`.
5. **Start:** for Next.js with `output: "standalone"` (and no start script other than
   `next start`), `node .next/standalone/server.js` with `.next/static` and `public` copied
   beside it. Else the `start` script, else `next start` for Next.js, the Nitro server for Nuxt,
   `main` from `package.json`, or a common entry file (`server.js`, `index.js`, ...).

## Develop

```sh
cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
e2e/run.py target/debug/ploypack path/to/app ...   # build, run and check real apps (needs Docker)
```

## License

[Apache-2.0](LICENSE).
