Feature: Migrating existing checkouts
  `git-mirror migrate` scans a projects tree, classifies every checkout by its
  `origin` remote, and can move each one to the path that remote implies.
  A dry run reports the plan; `--apply` performs it.

  Background:
    Given a fresh projects root

  Scenario: A dry run plans a move without touching the tree
    Given a git repository at "old/a" with origin "https://github.com/owner/repo.git"
    When I run a migrate dry run
    Then the migration succeeds
    And the status for "old/a" is "move"
    And the target for "old/a" is "github/owner/repo"
    And "old/a" exists
    And "github/owner/repo" does not exist
    And stderr contains "Dry run: 1 repo(s) would move"

  Scenario: Applying the plan moves the checkout
    Given a git repository at "old/a" with origin "https://github.com/owner/repo.git"
    When I run migrate apply
    Then the migration succeeds
    And the status for "old/a" is "moved"
    And "old/a" does not exist
    And "github/owner/repo" exists
    And stderr contains "Moved: 1"

  Scenario: A checkout already at its target is left alone
    Given a git repository at "github/owner/repo" with origin "git@github.com:owner/repo.git"
    When I run a migrate dry run
    Then the migration succeeds
    And the status for "github/owner/repo" is "ok"
    And "github/owner/repo" exists

  Scenario: A checkout without an origin is skipped
    Given a git repository at "old/a" without an origin
    When I run a migrate dry run
    Then the migration succeeds
    And the status for "old/a" is "no-origin"

  Scenario: A local-path origin is unsupported
    Given a git repository at "old/a" with origin "/tmp/local/repo"
    When I run a migrate dry run
    Then the migration succeeds
    And the status for "old/a" is "unsupported-remote"

  Scenario: An unparsable origin is reported
    Given a git repository at "old/a" with origin "not-a-repo"
    When I run a migrate dry run
    Then the migration succeeds
    And the status for "old/a" is "unparsable"

  Scenario: An excluded prefix is skipped
    Given a git repository at "old/go/app" with origin "git@github.com:org/app.git"
    When I run a migrate dry run with "--exclude {root}/old/go"
    Then the migration succeeds
    And the status for "old/go/app" is "excluded"

  Scenario: An existing target blocks a move
    Given a directory at "github/owner/repo"
    And a git repository at "old/a" with origin "https://github.com/owner/repo.git"
    When I run a migrate dry run
    Then the migration succeeds
    And the status for "old/a" is "conflict"
    And the detail for "old/a" contains "from"
    And "old/a" exists

  Scenario: An existing target with the same remote is a conflict
    Given a git repository at "github/owner/repo" with origin "git@github.com:owner/repo.git"
    And a git repository at "old/a" with origin "git@github.com:owner/repo.git"
    When I run a migrate dry run with "--exclude {root}/github"
    Then the migration succeeds
    And the status for "github/owner/repo" is "excluded"
    And the status for "old/a" is "conflict"
    And the detail for "old/a" contains "with the same remote"

  Scenario: Two different remotes mapping to one target collide
    Given a git repository at "old/a" with origin "git@bitbucket.org:org/repo.git"
    And a git repository at "old/b" with origin "ssh://git@bitbucket.example.com/org/repo.git"
    When I run a migrate dry run
    Then the migration succeeds
    And the status for "old/a" is "move"
    And the status for "old/b" is "collision"
    And the detail for "old/b" contains "vs"

  Scenario: A checkout with linked worktrees is not moved by default
    Given a git repository at "old/a" with origin "git@github.com:owner/repo.git"
    And a linked worktree marker in the repository at "old/a"
    When I run a migrate dry run
    Then the migration succeeds
    And the status for "old/a" is "worktree"

  Scenario: --force permits moving a checkout with linked worktrees
    Given a git repository at "old/a" with origin "git@github.com:owner/repo.git"
    And a linked worktree marker in the repository at "old/a"
    When I run a migrate dry run with "--force"
    Then the migration succeeds
    And the status for "old/a" is "move"

  Scenario: Nested repositories are skipped by default
    Given a git repository at "old/f/parent" with origin "git@github.com:org/parent.git"
    And a git repository at "old/f/parent/kid" with origin "git@github.com:org/kid.git"
    When I run a migrate dry run
    Then the migration succeeds
    And the status for "old/f/parent" is "move"
    And there is no entry for "old/f/parent/kid"

  Scenario: --include-nested migrates nested repositories as well
    Given a git repository at "old/f/parent" with origin "git@github.com:org/parent.git"
    And a git repository at "old/f/parent/kid" with origin "git@github.com:org/kid.git"
    When I run a migrate dry run with "--include-nested"
    Then the migration succeeds
    And the status for "old/f/parent" is "move"
    And the status for "old/f/parent/kid" is "move"
    And the target for "old/f/parent/kid" is "github/org/kid"

  Scenario: Applying with nested repositories moves the child before the parent
    Given a git repository at "old/f/parent" with origin "git@github.com:org/parent.git"
    And a git repository at "old/f/parent/kid" with origin "git@github.com:org/kid.git"
    When I run migrate apply with "--include-nested"
    Then the migration succeeds
    And "old/f/parent" does not exist
    And "github/org/parent" exists
    And "github/org/kid" exists

  Scenario: A repository at the projects root is skipped
    Given a git repository at "." with origin "git@github.com:org/root.git"
    When I run a migrate dry run
    Then the migration succeeds
    And the status for "." is "root"

  Scenario: The default text output shows the plan and the summary
    Given a git repository at "old/a" with origin "https://github.com/owner/repo.git"
    When I run migrate with ""
    Then the migration succeeds
    And stdout contains "PLAN"
    And stdout contains "Dry run: 1 repo(s) would move"

  Scenario: A move that cannot create its target fails with exit code 1
    Given a fresh projects root
    And a git repository at "old/a" with origin "https://github.com/owner/repo.git"
    And a file at "github"
    When I run migrate apply
    Then the migration fails with exit code 1
    And stderr contains "Failed: 1"
    And "old/a" exists

  Scenario: A failed move in text output is reported on stderr only
    Given a fresh projects root
    And a git repository at "old/a" with origin "https://github.com/owner/repo.git"
    And a file at "github"
    When I run a text-format migrate apply
    Then the migration fails with exit code 1
    And stdout contains "Failed: 1"
    And stdout does not contain "cannot create"
    And stderr contains "cannot create"
