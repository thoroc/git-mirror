# AGENTS.md

Guidance for coding agents working in this repository. User-facing behaviour is
documented in `README.md`; contributor, release and security process lives in
`CONTRIBUTING.md`. Keep this file short and update it when commands or layout
change.

## Project

`git-mirror` is a Rust CLI (binary crate, no `lib.rs`) with two commands:

- `clone` (default): clone a network git remote into a `~/Projects`-style tree,
  or fetch an existing checkout. `--print-cd` prints the computed path without
  touching the filesystem.
- `migrate`: classify checkouts by their `origin`, plan moves, optionally apply
  them, and optionally consolidate duplicate checkouts into a keeper.

## Commands

```sh
cargo fmt -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --workspace --all-features   # unit and BDD tests
cargo test --test bdd                   # behaviour suite only
cargo machete                           # unused dependencies
cargo run -- <repo> --print-cd          # manual clone-path check
```

The BDD runner uses `harness = false` and ignores test-runner arguments.

## Layout

- `src/main.rs` — clap wiring, `clone` flow, `cd` output.
- `src/migrate.rs` — scan, classification, keeper scoring, moves and reports.
- `src/consolidate.rs` — duplicate ref import and archive.
- `src/git.rs`, `src/fs.rs`, `src/util.rs` — git subprocesses, paths and remote parsing.
- `tests/features/*.feature` — black-box Gherkin behaviour contract.
- `tests/steps/mod.rs` — step definitions and git fixtures.
- `.context/findings/` — local, gitignored investigation records.

## Safety invariants

- `migrate` is a dry run unless `--apply`. Never run `--apply` against a real
  projects tree from an agent session; use a temporary root.
- Never delete a checkout. Consolidation archives sources, and an existing target
  is never overwritten.
- `--print-cd` output must remain uncoloured and shell-escaped: it is consumed by
  `eval` and command substitution.
- Sanitise credentials before printing or reporting URLs; `util::sanitize_url`
  exists for this.
- Use `std::process::Command` with argument arrays; never build a shell string.

## Test conventions

- Add or update a `.feature` scenario for observable CLI behaviour; keep it
  black-box (files, refs, stdout/stderr and exit codes).
- Use `tempfile::TempDir` and real git fixtures; never fixed temp paths or
  network access.
- Add unit tests for internal logic such as parsing, scoring and serialisers.
- BDD sanitises ANSI, so colour or raw-output regressions need explicit
  assertions.
- Tests must pass on Linux, macOS and Windows; avoid `/`-only path assumptions.

## Change conventions

- Keep dependencies lean. Use `anyhow` at the edges and the typed `RemoteError`
  at the parser boundary. Run `cargo machete` after dependency changes.
- Do not hand-edit `CHANGELOG.md`, `.release-please-manifest.json`, or generated
  `.context/*-index.*` files. Use conventional commits; release-please owns
  versions and changelog entries.
- Preserve the report schemas (`schema_version` in JSON) unless a schema change
  is intentional and covered by tests.
- Prefer small, focused modules over growing `migrate.rs` further.

## Toolchain

`Cargo.lock` may require a newer `rustc` than the shell default. If `cargo`
refuses because of MSRV, use an installed newer toolchain (`cargo +<version> …`)
or run `mise install`; do not downgrade dependencies to work around it.
