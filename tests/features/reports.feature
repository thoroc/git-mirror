Feature: Migration reports
  Besides the console output, `git-mirror migrate` can write the plan to a file.
  The format is inferred from the file extension and can be overridden.

  Background:
    Given a fresh projects root
    And a git repository at "old/a" with origin "https://github.com/owner/repo.git"

  Scenario: A CSV report is written for a .csv path
    When I run a migrate dry run with "--report {root}/plan.csv"
    Then the migration succeeds
    And the report "{root}/plan.csv" exists
    And the report "{root}/plan.csv" starts with "status,current,origin,target,detail"
    And the report "{root}/plan.csv" contains "move,"

  Scenario: A TSV report is written for a .tsv path
    When I run a migrate dry run with "--report {root}/plan.tsv"
    Then the migration succeeds
    And the report "{root}/plan.tsv" starts with "status	current	origin	target	detail"
    And the report "{root}/plan.tsv" contains "move	"

  Scenario: A JSON report includes the schema and summary
    When I run a migrate dry run with "--report {root}/plan.json"
    Then the migration succeeds
    And the report "{root}/plan.json" contains '"schema_version": 1'
    And the report "{root}/plan.json" contains '"planned": 1'
    And the report "{root}/plan.json" contains '"status": "move"'

  Scenario: A Markdown report contains a table and a summary
    When I run a migrate dry run with "--report {root}/plan.md"
    Then the migration succeeds
    And the report "{root}/plan.md" starts with "| Status | Current | Origin | Target | Detail |"
    And the report "{root}/plan.md" contains "## Summary"
    And the report "{root}/plan.md" contains "**Dry run:** 1 repo(s) would move."

  Scenario: A text report describes the plan
    When I run a migrate dry run with "--report {root}/plan.txt"
    Then the migration succeeds
    And the report "{root}/plan.txt" contains "PLAN"
    And the report "{root}/plan.txt" contains "Dry run: 1 repo(s) would move."

  Scenario: --report-format overrides the extension
    When I run a migrate dry run with "--report {root}/plan.out --report-format json"
    Then the migration succeeds
    And the report "{root}/plan.out" contains '"schema_version": 1'

  Scenario: An unknown extension falls back to CSV
    When I run a migrate dry run with "--report {root}/plan.data"
    Then the migration succeeds
    And the report "{root}/plan.data" starts with "status,current,origin,target,detail"

  Scenario: Missing report directories are created
    When I run a migrate dry run with "--report {root}/reports/nested/plan.json"
    Then the migration succeeds
    And the report "{root}/reports/nested/plan.json" exists
