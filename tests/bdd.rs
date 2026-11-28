//! Cucumber/Gherkin runner for the git-mirror command-line behaviour.
//!
//! The scenarios in `tests/features/` describe the observable behaviour of the
//! binary: where a remote is cloned, how `migrate` classifies checkouts, what
//! it writes to reports, and how duplicate work is consolidated.
//!
//! Run just the BDD suite with:
//!
//! ```sh
//! cargo test --test bdd
//! ```

mod steps;

use cucumber::World as _;
use steps::GitMirrorWorld;

#[tokio::main]
async fn main() {
    GitMirrorWorld::cucumber()
        // Do not parse libtest/CI arguments as Cucumber CLI options.
        .with_default_cli()
        // Git fixtures are process-heavy; a little parallelism keeps the suite
        // quick without exhausting the machine.
        .max_concurrent_scenarios(4)
        // An undefined step leaves the rest of the scenario skipped. Treat that
        // as a failure so missing coverage cannot pass silently.
        .fail_on_skipped()
        .run_and_exit("tests/features")
        .await;
}
