# Behaviour specifications

These `.feature` files are Gherkin specifications for the `git-mirror`
command-line interface. They are executable documentation: every scenario
drives the compiled binary against an isolated temporary projects tree and
asserts what a user can actually observe (files, git refs, reports, stdout,
stderr and exit codes).

## Running the suite

```sh
# Just the behaviour suite
cargo test --test bdd

# The whole project, as CI runs it
cargo test --workspace --all-features
```

The runner uses `harness = false` so Cucumber can report scenario-by-scenario
instead of libtest's one-line output. It intentionally ignores test-runner
arguments (such as `--nocapture`), so the complete suite always runs.

## Layout

| Path | Purpose |
| --- | --- |
| `tests/bdd.rs` | Cucumber runner and World wiring |
| `tests/steps/mod.rs` | Step definitions and git/fixture helpers |
| `tests/features/clone_paths.feature` | Remote parsing and local path mapping |
| `tests/features/clone_cli.feature` | `--print-cd`, dry runs, VS Code, error handling |
| `tests/features/migrate.feature` | Migrate classification, moves and nesting |
| `tests/features/duplicates.feature` | Keeper scoring, `--keep`, consolidation |
| `tests/features/reports.feature` | CSV, TSV, JSON, Markdown and text reports |

## Conventions

- **Black box only.** Steps run `target/.../git-mirror` and inspect its
  effects. Do not import private modules; if a behaviour cannot be observed,
  it is not specified here.
- **Isolated roots.** Each scenario gets a fresh `tempfile::TempDir`. The
  `{root}` placeholder in step arguments is replaced with that directory, so
  feature files do not contain machine-specific paths.
- **Real git.** Fixtures run `git init`, create commits, branches and stashes,
  and point `origin` at a remote URL. No network access is required.
- **Describe intent, not implementation.** A scenario should read as a rule a
  user cares about, for example “An existing target with the same remote is a
  conflict”.

## Tags

`@known-issue` marks a scenario that was written to pin down current, not
desirable, behaviour discovered while specifying the CLI. Update or delete the
scenario (and this note) when the underlying issue is fixed.

Current known issue:

- **A detached HEAD is archived rather than imported.** `git branch --contains
  <HEAD>` lists the detached HEAD itself as a pseudo-entry, so
  `consolidate::detached_head` treats the commit as already covered and never
  creates the `detached-<sha>` migration ref. The checkout is still archived in
  full, so the commit survives in the archive.

## Adding a scenario

1. Describe the rule in the relevant `.feature` file.
2. Add or reuse steps in `tests/steps/mod.rs`.
3. Run `cargo test --test bdd`.
