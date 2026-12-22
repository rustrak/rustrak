# Rustrak

Self-hosted error tracking, compatible with Sentry SDKs. A Rust API server with
a small memory footprint, which also hands out an optional dashboard compiled
to static files.

```
Sentry SDK  ──▶  Rustrak server  ──▶  SQLite (default)
(any app)        (Rust/Actix-web)       or PostgreSQL
                  serves /api and, if
                  one was built, / too
```

**One process and one image.** The dashboard is a Vite SPA compiled into
`apps/server/static`; the same Actix instance that answers `/api/projects`
answers `/`. That puts the browser and the API on one origin, which is what
keeps the session cookie first-party and removes CORS from the dashboard's path.

It stays optional, and that is still the point: an image built with no
dashboard serves the API and nothing else, and `cargo build` works for anyone
who never installs Node.

The official plugins (Web Traffic and the rest) and their signed registry live
in their own public repo, https://github.com/rustrak/plugins. This repo keeps
the plugin host, the authors' CLI (`packages/plugin`, `packages/rustrak-plugin`)
and the `hello` fixture the server's tests build.

## Commands

```bash
cd apps/server && cargo run       # server on :8080, SQLite
pnpm dev                          # dashboard and docs

# PostgreSQL instead of SQLite
docker compose -f docker-compose.dev.yml up -d postgres
cd apps/server && cargo run --no-default-features --features postgres

pnpm test                         # everything except the Rust side
(cd apps/server && cargo test)    # unit, integration and e2e
pnpm run ci                       # what CI runs: ci:web (turbo) then ci:rust (cargo)
```

## CI

- `ci.yml` and `docker-publish.yml` explain their own jobs and caching in
  comments. Read those before changing either.
- **The two crates stay separate.** `apps/server` and `packages/benchmarks`
  cannot share a Cargo workspace: `testcontainers` pins `bollard 0.21` and the
  benchmarks need `bollard 0.22`, and their `bollard-stubs` `=` pins conflict
  in one lockfile.

## First run

It needs a superuser and a session key:

```bash
openssl rand -hex 32              # put in .env as SESSION_SECRET_KEY
CREATE_SUPERUSER="admin@example.com:password" cargo run
```

## Conventions

- Commit messages are conventional and in English: `type: description`.
- Tests come with the change, not after it.
- Leave changes uncommitted until the maintainer has reviewed them, unless they
  asked for the commit: they review the whole change at once.
- Add a changeset only when asked. One that reaches `main` opens a version PR,
  and when to release is the maintainer's call.
- `scripts/bundle-dashboard.sh` is the seam between the two build systems: the
  dashboard owns `dist/`, the server owns `static/`, and the script copies one
  to the other. A missing build is not an error anywhere in that chain.

## Versioning

`@rustrak/server`, `@rustrak/dashboard`, `@rustrak/client`, `@rustrak/ui` and
`@rustrak/plugin` are a `fixed` group in `.changeset/config.json`, and the
`rustrak-plugin` crates follow it through `scripts/sync-version.sh`. Every
release publishes client, ui and plugin to npm and the crates to crates.io
(`docker-publish.yml`). They always share one number, even
when a package has no changes, because that number identifies the **Rustrak
release** rather than the semver of any single artifact. It is what lets someone
answer "which version am I running?" and makes `@rustrak/client@X.Y.Z`
known-compatible with server `X.Y.Z` without a compatibility matrix.

- A changeset only needs to name `@rustrak/server`; the group propagates it.
- The group takes the highest bump present.
- **While on `0.x`, breaking changes are `minor`.** A `major` would push the
  product to 1.0.0 as a side effect.
- `apps/docs` sits outside the group and bumps only when a changeset names it.
- `scripts/sync-version.sh` copies the version into `Cargo.toml` afterwards.
