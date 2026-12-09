# Candidate apps per provider

`ploypack plan` (0.2.0) over the Railpack examples (`railwayapp/railpack/examples`, MIT, 137 apps)
and the 19 CloudPloy `matrix-*` test repos, run on 2026-12-09. This checks **planning only**:
none of these were built or run with Docker for this file. Apps that plan are the candidates for
`e2e/run.py`; add one to `railpack-examples.txt` only after it builds, runs and passes its check.

Planned: **126 of 156**. Exit 1 (not detected): 20. Exit 2 (detected, refused): 10.

## Planned, by provider

| Provider | Count | Apps |
|---|---|---|
| deno | 2 | `deno-2`, `matrix-deno` |
| node | 47 | `config-file`, `dockerignore-planner`, `mise-config`, `node-astro-server`, `node-bun`, `node-bun-bunfig`, `node-bun-no-deps`, `node-bun-workspaces`, `node-corepack`, `node-latest-npm-native-deps`, `node-latest-pnpm-mise-native-deps`, `node-lts-npm-native-deps`, `node-next`, `node-npm`, `node-npm-install-in-build`, `node-npm-workspaces`, `node-nuxt`, `node-oldest`, `node-playwright`, `node-pnpm-11-engines`, `node-pnpm-dev-engines`, `node-pnpm-engines`, `node-pnpm-node-gyp-compatibility`, `node-pnpm-workspaces`, `node-prisma`, `node-puppeteer`, `node-remix`, `node-tanstack-start`, `node-turborepo`, `node-version-precedence`, `node-vite-react-router-spa`, `node-vite-react-router-ssr`, `node-yarn-1`, `node-yarn-2`, `node-yarn-2-node-linker`, `node-yarn-3`, `node-yarn-4`, `node-yarn-4-pnpm-linker`, `node-yarn-workspaces`, `npm-out-of-sync-package-lock`, `pnpm-corepack-runtime-usage`, `tanstack-nitro-nostart`, `matrix-astro`, `matrix-bun`, `matrix-nextjs`, `matrix-nodejs`, `matrix-nuxt` |
| static | 15 | `expo-spa`, `node-angular`, `node-astro`, `node-bun-vite`, `node-cra`, `node-next-spa`, `node-spa-staticfile`, `node-vite-custom-caddyfile`, `node-vite-react`, `node-vite-svelte`, `node-vite-vanilla`, `staticfile-config`, `staticfile-index`, `staticfile-index-fallback`, `matrix-static` |
| python | 25 | `python-bot-only`, `python-django`, `python-fastapi`, `python-fasthtml`, `python-flask`, `python-freethreaded`, `python-latest`, `python-latest-psycopg`, `python-oldest`, `python-pdm`, `python-pip`, `python-pipfile`, `python-playwright`, `python-poetry`, `python-psycopg-binary`, `python-system-deps`, `python-uv`, `python-uv-latest-locked`, `python-uv-packaged`, `python-uv-tool-versions`, `python-uv-workspace`, `python-uv-workspace-postgres`, `matrix-django`, `matrix-fastapi`, `matrix-python` |
| go | 4 | `go-cmd-dirs`, `go-mod`, `go-workspaces`, `matrix-go` |
| rust | 7 | `rust-cargo-workspaces`, `rust-cargo-workspaces-glob`, `rust-custom-version`, `rust-multiple-bins`, `rust-rocket`, `rust-system-deps`, `matrix-rust` |
| ruby | 16 | `ruby-3`, `ruby-3-precompiled`, `ruby-execjs`, `ruby-jemalloc`, `ruby-latest`, `ruby-local-deps`, `ruby-no-version`, `ruby-rails-api-app`, `ruby-rails-postgres`, `ruby-rails-with-frontend`, `ruby-sinatra`, `ruby-vanilla`, `ruby-with-node`, `matrix-rails`, `matrix-rails-db`, `matrix-ruby` |
| java | 4 | `java-gradle`, `java-maven`, `java-zulu-version`, `matrix-spring` |
| dotnet | 2 | `dotnet-api`, `matrix-dotnet` |
| elixir | 4 | `elixir-ecto`, `elixir-latest`, `elixir-phoenix`, `matrix-phoenix` |

## Not planned

| App | Exit | Why |
|---|---|---|
| `bun-pnpm` | 2 | The app runs on Bun but installs with pnpm; ploypack supports Bun only with bun install. |
| `cpp-cmake` | 1 | no supported language was found in this app |
| `cpp-meson` | 1 | no supported language was found in this app |
| `dockerignore` | 1 | no supported language was found in this app |
| `dotnet-cli` | 2 | .NET from TargetFramework net6.0 is not supported. Supported: 8, 9 and 10. |
| `exclude-merge` | 1 | no supported language was found in this app |
| `gleam` | 1 | no supported language was found in this app |
| `gleam-custom-version` | 1 | no supported language was found in this app |
| `gleam-include-source` | 1 | no supported language was found in this app |
| `node-nx-next` | 2 | No start command was found. Add a "start" script to package.json, or set a start command. |
| `node-pnpm-json5` | 1 | no supported language was found in this app |
| `node-svelte-kit` | 2 | No start command was found. Add a "start" script to package.json, or set a start command. |
| `node-turborepo-pnpm` | 2 | No start command was found. Add a "start" script to package.json, or set a start command. |
| `php-laravel-11-react` | 1 | no supported language was found in this app |
| `php-laravel-12-react` | 1 | no supported language was found in this app |
| `php-symfony` | 1 | no supported language was found in this app |
| `php-vanilla` | 1 | no supported language was found in this app |
| `php-vanilla-82` | 1 | no supported language was found in this app |
| `python-compiled` | 2 | Python "3.7" from mise.toml is not supported. Supported: 3.9 to 3.15. |
| `railpack-env-configuration` | 1 | no supported language was found in this app |
| `ruby-2` | 2 | Ruby "2.6.6" from .ruby-version is not supported. Supported: 3.1 to 4.0. |
| `rust-custom-toolchain` | 2 | Rust "1.59.0" from rust-toolchain.toml is not supported: use stable or a release from 1.70 on. |
| `secrets` | 1 | no supported language was found in this app |
| `shell-bash-arrays` | 1 | no supported language was found in this app |
| `shell-platform-arch` | 1 | no supported language was found in this app |
| `shell-script` | 1 | no supported language was found in this app |
| `tanstack-devdeps-spa` | 2 | No start command was found. Add a "start" script to package.json, or set a start command. |
| `tanstack-latest` | 2 | No start command was found. Add a "start" script to package.json, or set a start command. |
| `zig` | 1 | no supported language was found in this app |
| `matrix-monorepo` | 1 | no supported language was found in this app |

## Known gaps and expected differences

- **Not supported by design or yet:** PHP (Laravel, Symfony, vanilla), Gleam, C/C++, Zig, shell-script apps,
  apps described only by `railpack.json` (`secrets`, `exclude-merge`, `railpack-env-configuration`), and
  `node-pnpm-json5` (`package.json5`). These exit 1, so a caller falls back to Railpack.
- **Old versions refused on purpose:** Python 3.7, Ruby 2.6, Rust 1.59, .NET 6 have no supported official image line.
- **Monorepo tools:** Nx and Turborepo with pnpm need a start command (`--start-cmd`).
- **TanStack Start without Nitro and SvelteKit with `adapter-auto`** have no server output ploypack can run and
  are not static either; they exit 2. With Nitro (or `adapter-node`) they plan as Node servers.
- **Static sites serve on `$PORT` (default 8080) with Caddy.** `node-cra`, already in `railpack-examples.txt`,
  is now a static site instead of a Node server; `e2e/run.py` sets `PORT=8080`, so its check should still pass.
- **Planned but likely to fail at build or run time (check with Docker):** `python-playwright` and `node-playwright`/
  `node-puppeteer` (browser libraries not installed), `python-freethreaded` (no free-threaded image; plans the
  normal build), `python-system-deps` (only known packages get apt libraries), `ruby-jemalloc` (jemalloc not
  preloaded), `rust-system-deps` (only openssl-sys is handled), `go-workspaces` (builds the first module, `api`;
  Railpack's second case selects `worker` with an env var ploypack does not read).
- **Deno** uses the pinned image `denoland/deno:2.9.9` (the image has no floating `2` tag) unless the app names an
  exact 2.x version. Bump the default with Deno releases.
- **Elixir/Phoenix** need `SECRET_KEY_BASE` (and `DATABASE_URL` for Ecto) at run time.

## CI results (e2e-candidates, 2026-12-09)

Built and run on GitHub Actions (amd64). 44 apps passed and moved to `railpack-examples.txt`
(the required `e2e` job): deno 1/1, dotnet 1/1, java 3/3, static 14/14, go 2/3, python 15/22,
ruby 6/13, rust 2/6, elixir 1/3 (before the fixes: deno 1, dotnet 1, java 2, static 12, go 1,
python 9, ruby 3, rust 2, elixir 0).

Still in `candidates.txt`, and why:

| App | Why |
|---|---|
| `go-mod`, `ruby-vanilla`, `rust-cargo-workspaces`, `rust-custom-version`, `rust-multiple-bins`, `rust-system-deps` | They build and run; the test expects an exact older patch (go1.25.3, Ruby 3.3.0, rustc 1.56–1.98). ploypack builds on the newest patch of the line by design. |
| `ruby-3-precompiled`, `ruby-jemalloc` | Expect YJIT on and jemalloc preloaded (Railpack's own runtime). The official image does neither. |
| `python-pip`, `python-poetry` | They run; the test asserts a virtualenv at `/app/.venv`, Railpack's layout. ploypack installs into the image's Python. |
| `python-freethreaded` | No official free-threaded image. |
| `python-latest-psycopg`, `python-psycopg-binary` | Need a live Postgres. |
| `python-playwright` | Browser libraries are not installed. |
| `python-uv-tool-versions` | `.tool-versions` asks for Python 3.9 while `requires-python` says `>=3.11`; uv refuses. |
| `ruby-rails-api-app`, `ruby-rails-postgres`, `ruby-rails-with-frontend`, `ruby-sinatra` | The Gemfile pins Ruby 3.1.2 exactly, so ploypack uses `ruby:3.1.2-slim`, which is Debian 11; its security repository is gone, so apt fails. Ruby 3.1 is past its end of life. |
| `elixir-ecto` | Its lockfile pins Ecto 3.8, which does not compile on Elixir 1.18 (the newest line allowed by `~> 1.13`). |
| `elixir-phoenix` | Was run without its `SECRET_KEY_BASE`; `e2e/run.py` now passes the test's envs to HTTP checks. Recheck. |
