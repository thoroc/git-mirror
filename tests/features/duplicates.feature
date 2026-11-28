Feature: Duplicate checkouts
  Two checkouts can point at the same remote. git-mirror scores the local work
  in each, keeps the strongest checkout, and can either report the duplicate or
  consolidate its unique work into the keeper before archiving it.

  Background:
    Given a fresh projects root
    And a git repository at "old/a" with origin "git@github.com:org/repo.git"
    And a git repository at "old/b" with origin "git@github.com:org/repo.git"

  Scenario: A duplicate checkout is reported against the keeper
    When I run a migrate dry run
    Then the migration succeeds
    And the status for "old/a" is "move"
    And the status for "old/b" is "duplicate"
    And the detail for "old/b" contains "keeping"

  Scenario: --keep forces which checkout is kept
    When I run a migrate dry run with "--keep {root}/old/b"
    Then the migration succeeds
    And the status for "old/b" is "move"
    And the status for "old/a" is "duplicate"

  Scenario: An unmatched --keep path produces a warning
    When I run a migrate dry run with "--keep {root}/old/does-not-exist"
    Then the migration succeeds
    And stderr contains "does not match a checkout in a duplicate group"

  Scenario: A consolidate dry run describes the work it would move
    Given the repository at "old/a" has a committed file "base.txt"
    And the repository at "old/b" has a committed file "base.txt"
    And the repository at "old/a" records HEAD as the remote branch "main"
    And the repository at "old/b" records HEAD as the remote branch "main"
    And the repository at "old/a" has a committed file "keeper1.txt"
    And the repository at "old/a" has a committed file "keeper2.txt"
    And the repository at "old/b" has a branch "feature" with a committed file "feature.txt"
    And the repository at "old/b" has a stash of a change to "base.txt"
    And the repository at "old/b" has uncommitted changes to "base.txt"
    And the repository at "old/b" has an untracked file "untracked.txt"
    When I run a migrate dry run with "--duplicates consolidate"
    Then the migration succeeds
    And the status for "old/b" is "consolidate"
    And the detail for "old/b" contains "would consolidate"
    And the archive does not exist
    And the repository at "old/a" has no migration refs

  Scenario: Consolidation imports unique refs and archives the duplicate
    Given the repository at "old/a" has a committed file "base.txt"
    And the repository at "old/b" has a committed file "base.txt"
    And the repository at "old/a" records HEAD as the remote branch "main"
    And the repository at "old/b" records HEAD as the remote branch "main"
    And the repository at "old/a" has a committed file "keeper1.txt"
    And the repository at "old/a" has a committed file "keeper2.txt"
    And the repository at "old/b" has a branch "feature" with a committed file "feature.txt"
    And the repository at "old/b" has a stash of a change to "base.txt"
    And the repository at "old/b" has uncommitted changes to "base.txt"
    And the repository at "old/b" has an untracked file "untracked.txt"
    When I run migrate apply with "--duplicates consolidate"
    Then the migration succeeds
    And the status for "old/a" is "moved"
    And the status for "old/b" is "consolidated"
    And "old/b" does not exist
    And "github/org/repo" exists
    And the repository at "github/org/repo" has a migration ref containing "/feature"
    And the repository at "github/org/repo" has a migration ref containing "stash-0"
    And the archive contains "manifest.txt"
    And the archive contains "worktree.patch"
    And the archive contains "untracked/untracked.txt"
    And the archive contains "source"
    And the archive manifest names the source "old/b"

  @known-issue
  Scenario: A detached HEAD is archived rather than imported
    # Known issue: `git branch --contains <HEAD>` lists the detached HEAD
    # pseudo-entry itself, so git-mirror treats a detached commit as covered
    # and never creates the `detached-<sha>` migration ref. The checkout is
    # still archived in full, so the commit survives in the archive.
    Given the repository at "old/a" has a committed file "base.txt"
    And the repository at "old/b" has a committed file "base.txt"
    And the repository at "old/a" records HEAD as the remote branch "main"
    And the repository at "old/b" records HEAD as the remote branch "main"
    And the repository at "old/a" has a committed file "keeper1.txt"
    And the repository at "old/a" has a committed file "keeper2.txt"
    And the repository at "old/b" has a detached commit adding file "detached.txt"
    When I run migrate apply with "--duplicates consolidate"
    Then the migration succeeds
    And the status for "old/b" is "consolidated"
    And the repository at "github/org/repo" has no migration refs
    And the archive contains "source"
    And the archive manifest names the source "old/b"
