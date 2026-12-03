Contributing
============

Thank you for considering contributing to git-mirror! This document contains developer and contributor information moved out of the main README.

Quick notes
-----------

- The Rust implementation lives in `src/`. Contributions (bug fixes, parsing improvements, tests) are welcome.
- Coding agents should start with `AGENTS.md`; it covers commands, layout and safety invariants.
- The `enter` hook installs the pinned tools when you enter the project; run `mise install` manually if needed.
- To run locally during development: `cargo run -- <repo> --print-cd`.
- Consider adding unit tests for parsing edge cases; run tests with `cargo test`.
- User-visible CLI behaviour is specified with Cucumber/Gherkin in `tests/features/`; see [Behaviour tests (BDD)](#behaviour-tests-bdd).

Setting up release automation
-----------------------------

- Create a GitHub Personal Access Token (PAT) with `repo` scope (or `public_repo` for public repositories).
- In your repository settings, go to `Settings > Secrets and variables > Actions` and create a new secret named `RELEASE_PLEASE_TOKEN` with the PAT value.
- The workflow `.github/workflows/release-please.yml` uses this secret to create and update the release pull request. The draft release itself is created with the ephemeral `GITHUB_TOKEN` (`contents: write`), and asset publishing also uses `GITHUB_TOKEN`.

Note: rotate the PAT periodically and limit its permissions to only what's necessary.

Fine-grained token permissions (recommended)
--------------------------------------------

- Create a **Fine‑grained personal access token** instead of a classic PAT and restrict it to this repository.
- Minimum repository permissions to set when creating the token:
  - `Contents` → Read & write
  - `Pull requests` → Read & write
  - `Metadata` → Read-only
- Optional permissions (enable only if needed):
  - `Workflows` → Read-only (or Read & write if you need the token to re-run or manage workflow runs)

Step-by-step: create a fine-grained token and add the secret

1. Go to GitHub → your avatar → **Settings** → **Developer settings** → **Personal access tokens** → **Fine-grained tokens** → **Generate new token**.
2. Under **Resource owner** choose your account.
3. Under **Repositories**, select **Only select repositories** and pick this repository.
4. Under **Permissions**, set the permissions listed above.
5. Set an expiration (choose a short lifecycle if possible) and create the token.
6. Copy the token value once (you won't be able to see it later).
7. In the repository, go to **Settings → Secrets and variables → Actions → New repository secret** and add a secret:
   - Name: `RELEASE_PLEASE_TOKEN`
   - Value: the token you copied

Notes & security recommendations
--------------------------------

- Use the narrowest scope possible and limit the token to this repository only.
- Prefer fine-grained tokens over classic PATs when available.
- Rotate the token regularly and remove it if the user account is removed or compromised.
- If you need CI runs on release-please pull requests, the PAT must be from a user with write access to the repository. Releases are created with `GITHUB_TOKEN`, not the PAT.

PR review automation
---------------------

- `.github/workflows/pr-agent.yml` posts an LLM-generated description and review on pull requests via [PR-Agent](https://github.com/qodo-ai/pr-agent). It is advisory only (`continue-on-error: true`) and never blocks a merge.
- It only runs if at least one provider key is configured as a repository secret: `GEMINI_API_KEY` (primary), `MISTRAL_API_KEY`, or `CEREBRAS_API_KEY` (fallbacks). With none set, the workflow skips cleanly and posts a notice.
- Add secrets under `Settings > Secrets and variables > Actions`. Remove all three to disable the review entirely.

CI/CD security scanning (Plumber)
---------------------------------

- [Plumber](https://github.com/getplumber/plumber) (`.github/workflows/plumber.yml`) scans this repository's own GitHub Actions workflows and configuration for issues like unpinned actions, untrusted shell input, missing branch protection, and over-broad permissions. Config lives in `.plumber.yaml` (extends Plumber's default control set). Runs on push to `main`, on PRs, and weekly.
- Findings are graded Critical/High/Medium/Low. Only **Critical** blocks the PR (`.github/scripts/plumber-gate.sh`); High/Medium/Low are tracked but never blocking — they land in a rolling backlog issue on push to `main` (`.github/scripts/plumber-file-issues.sh`) and a per-PR comment (`.github/scripts/plumber-pr-comment.sh`). All findings also upload to the Security tab as SARIF.
- The Plumber action itself runs with `continue-on-error: true`, so its own score gate or a transient runtime error never blocks a merge — the only blocking signal is a Critical finding via `plumber-gate.sh`.

Secret scanning
----------------

- [Kingfisher](https://github.com/mongodb/kingfisher) scans for leaked credentials in two places: a pre-commit hook (`kingfisher scan . --staged`, only the staged diff) and `.github/workflows/kingfisher.yml` (full working tree + git history, on push to `main`, on PRs, and weekly). `mise install` installs the binary and wires up the hook automatically via the local `postinstall` hook.
- Unlike Plumber's High/Medium/Low backlog model, any new finding here fails the check — a leaked secret is always-blocking, not tracked-and-deferred. Findings also upload to the Security tab as SARIF.
- `.kingfisher-baseline.yml` (repo root) suppresses known non-issues so the scan can actually pass — currently a deleted knowledge-base document that still exists in git history (`.opencode/knowledge-base/rust-security-review.md`) and credential-looking test-fixture strings in `src/util.rs`. It is not a place to hide a real secret.
- Fingerprints are per scan context: the hook's staged diff and the CI repository scan hash the same fixture differently, so moving or editing a fixture usually needs both entries. To reproduce CI locally, clone with a GitHub-shaped remote (`git remote set-url origin git@github.com:thoroc/git-mirror.git`); with a `local:` remote no baseline entry matches and every finding reappears.
- If the scan flags something new:
  - **A real secret**: rotate/revoke it immediately, then remove it from the code. Don't baseline it.
  - **A false positive**: add one entry to `.kingfisher-baseline.yml` for the context that reported it, and commit the file. Do not run `kingfisher scan . --manage-baseline` from a working tree: it also baselines `.context`, `.osgrep` and `.git/hk` artifacts that CI never checks out, and it can drop the history-only suppressions.

Agent config linting
--------------------

`agnix` validates the agent instruction files (`AGENTS.md`, `CLAUDE.md`, and any
OpenCode/Codex configuration). It runs in the pre-commit hook and in CI with
`--strict`, using `.agnix.toml` to select the tools this repository uses. `mise
install` provides the binary; run `agnix --strict .` after editing an agent file.

Dependency hygiene
------------------

CI runs `cargo machete` to flag crates declared in `Cargo.toml` but never used.
It is a dependency check, not a dead-code detector: unused functions, test-only
helpers and unreachable branches still need review and tests. `mise install`
provides the tool locally; run `cargo machete` after adding or removing a
dependency.

The minimum supported Rust version is `rust-version` in `Cargo.toml`. It is
enforced twice: `resolver = "3"` keeps `cargo update` from resolving a crate
whose own MSRV is higher, and the `msrv` CI job builds and runs the unit tests
with that exact toolchain (read from `Cargo.toml`, so the job cannot drift from
the field it checks). The BDD suite is not part of that job: dev-dependency
MSRVs may be newer than the binary's.

Renovate proposes MSRV bumps through the `customManagers` regex entry in
`.github/renovate.json`, because the cargo manager ignores `rust-version` by
design. Those PRs are deliberately not automerged — raising the floor drops
support for older compilers, which is a support decision, not a dependency bump.
Do not add a `constraints.rust` value: Renovate derives the `rust` constraint
for its own `cargo` runs from the `mise.toml` pin, and an explicit constraint
takes precedence over that detection and would go stale as the pin moves.

Dependency updates
------------------

- [Renovate](https://github.com/renovatebot/renovate) is configured via `.github/renovate.json`. It covers four ecosystems: Cargo (`Cargo.toml`/`Cargo.lock`), GitHub Actions (including regenerating `actions.lock`), mise (`mise.toml`/`mise.lock` — every tool: `rust`, `hk`, `pkl`, `shellcheck`, `jactionlint`, `cargo-audit`, `cargo-machete`, `cargo-tarpaulin`, `agnix-cli`, `kingfisher`, `trivy`), and `rust-toolchain.toml`. Rust is pinned to an exact version in both `mise.toml` and `rust-toolchain.toml`; Renovate bumps the pair in the same non-major PR, so do not edit one without the other.
- All non-major updates (minor, patch, pin, digest) land in a single weekly PR across every ecosystem, to keep review overhead low. Major updates each get their own independent PR.
- Renovate only looks for updates once a week: Monday, 00:00-03:59 UTC.
- Non-major PRs automerge once CI and Plumber pass. Automerge uses `platformAutomerge: false` on purpose: this repo has no required status checks (the `main` ruleset is disabled), so GitHub's native auto-merge would merge without waiting for CI. Pre-1.0 packages (e.g. `pkl`, `dialoguer`) are excluded because SemVer allows breaking changes in `0.x` minor releases.
- A weekly `lockFileMaintenance` PR refreshes the whole lock file (`cargo update`) and is merged manually. It prevents per-package updates from failing on a stale transitive crate (Renovate's `cargo update -p …` cannot move an already-locked transitive dependency).
- GitHub Actions are pinned by `.github/workflows/actions.lock`, generated by `gh actions-lock`. Workflow files use readable version tags; the lockfile records the exact commit for every direct and transitive action, and satisfies the repository's "Require actions to be pinned to a full-length commit SHA" policy for onboarded workflows. Run `gh actions-lock` after changing an action; the `verify-lockfile` workflow checks it on PRs. Renovate keeps it current (experimental lockfile support; the extension is pinned via `constraints.ghActionsLock`).
- Rust is installed through mise (`jdx/mise-action`, pinned via the lockfile, reading `mise.toml`/`mise.lock`) rather than `dtolnay/rust-toolchain`, whose own source downloads and runs `rustup-init` from a mutable ref (Plumber `ISSUE-714`) — a fetch SHA-pinning the action cannot cover. Actions from owners we use are allowlisted in `.plumber.yaml` so a bump does not surface a fresh owner-trust finding.
- The Renovate GitHub App is installed on this repository; the configuration alone does not activate it. If it is ever removed, re-install it at <https://github.com/apps/renovate> (or run it self-hosted via a scheduled GitHub Actions workflow) and grant it access to this repo.

Behaviour tests (BDD)
---------------------

User-visible behaviour is specified with Cucumber/Gherkin under `tests/features/`.
The scenarios are executable documentation: they drive the compiled binary
against isolated temporary projects trees and assert files, git refs, reports,
stdout, stderr and exit codes. Implementation details live in
`tests/steps/mod.rs`; the runner is `tests/bdd.rs` (`harness = false`).

```sh
cargo test --test bdd                 # behaviour suite only
cargo test --workspace --all-features # everything, as CI runs it
```

Add or update a `.feature` scenario when changing observable behaviour. Keep
scenarios black-box; if a behaviour cannot be observed from the CLI, it belongs
in a unit test instead. See `tests/features/README.md` for the layout, the
`{root}` placeholder convention, and the `@known-issue` tag.

Mutation testing
----------------

`cargo-mutants` (`.cargo/mutants.toml`) checks whether the tests catch small
mutations in the code. CI mutates the changed lines of a pull request, and runs
the sharded full sweep on every push to `main` and weekly. The push run matters
because an in-diff PR run can only ever mutate the lines it touched, so it never
checks how two individually green branches combine.

Install it locally with `cargo install cargo-mutants`, then:

```sh
git diff origin/main.. > git.diff
cargo mutants --in-diff git.diff --in-place
```

A full run can be sharded: `cargo mutants --shard 0/8 --baseline=skip --in-place`.
Configuration lives in `.cargo/mutants.toml`; results are written to
`mutants.out/`.

A surviving mutant should get a test. `exclude_re` in `.cargo/mutants.toml` is
only for mutants that no test can distinguish from the original — an exact-match
arm shadowed by an identical `contains()` guard, or a defensive branch the caller
can never reach. Every entry carries the reason, and patterns are matched against
the full `path:line:col: description` string, so do not anchor them with `^`.

Troubleshooting
---------------

- Permission denied when cloning via SSH: ensure your SSH key is added to your GitHub/GitLab account and `ssh-agent` is running.
- Remote not found / invalid URL: check the remote URL format (SSH vs HTTPS) and ensure it is correct.
- Path collisions when using `--full-host`: double-check existing directories under the root and consider `--full-host` only for preserving old layouts.
- `git` not found: install `git` and ensure it's on your `PATH`.
