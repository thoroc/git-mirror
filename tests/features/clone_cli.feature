Feature: Clone command behaviour
  The clone command, also reachable without naming the subcommand, resolves the
  destination, prints a shell-friendly `cd` command, and stays non-interactive
  when asked to.

  Background:
    Given a fresh projects root

  Scenario: --print-cd prints exactly the cd command and does not clone
    When I run git-mirror with "--print-cd --root {root} https://github.com/owner/repo.git"
    Then the command succeeds
    And stdout is a single line
    And stdout is a cd command for "github/owner/repo"
    And stdout does not contain "Repository cloned"

  Scenario: A dry run reports the clone it would perform
    When I run git-mirror with "--dry-run --no-prompt --root {root} git@github.com:owner/repo.git"
    Then the command succeeds
    And stdout contains "Dry run: git clone git@github.com:owner/repo.git"
    And stdout contains "Repository cloned to"
    And the checkout at "github/owner/repo" does not exist

  Scenario: --full-host keeps the complete domain in the checkout path
    When I run git-mirror with "--print-cd --full-host --root {root} git@github.com:owner/repo.git"
    Then the command succeeds
    And stdout is a cd command for "github.com/owner/repo"

  Scenario: An existing checkout is fetched instead of cloned
    Given a git repository at "github/owner/repo" with origin "git@github.com:owner/repo.git"
    When I run git-mirror with "--dry-run --no-prompt --root {root} git@github.com:owner/repo.git"
    Then the command succeeds
    And stdout contains "Dry run: Fetching repository"
    And stdout does not contain "Dry run: git clone"

  Scenario: --open-vs-code opens the checkout after cloning
    When I run git-mirror with "--dry-run --no-prompt --open-vs-code --root {root} git@github.com:owner/repo.git"
    Then the command succeeds
    And stdout contains "Dry run: open VS Code at"

  Scenario: --no-open-vs-code suppresses VS Code
    When I run git-mirror with "--dry-run --no-prompt --no-open-vs-code --root {root} git@github.com:owner/repo.git"
    Then the command succeeds
    And stdout does not contain "VS Code"

  Scenario: An invalid remote is rejected
    When I run git-mirror with "--root {root} not-a-repo"
    Then the command fails with exit code 1
    And stderr contains "Error building local path"
    And stderr contains "invalid git repository URL"

  Scenario: A local path is not treated as a remote
    When I run git-mirror with "--root {root} /tmp/owner/repo"
    Then the command fails with exit code 1
    And stderr contains "not a network git remote"

  Scenario: A missing projects root is a migrate error
    When I run git-mirror with "migrate --root {root}/missing"
    Then the command fails with exit code 2
    And stderr contains "projects root not found"

  Scenario: Help lists the available subcommands
    When I run git-mirror with "--help"
    Then the command succeeds
    And stdout contains "clone"
    And stdout contains "migrate"
