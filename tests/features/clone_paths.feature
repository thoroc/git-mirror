Feature: Clone destinations mirror remote URLs
  git-mirror derives the local checkout path from a git remote so that clones
  from different forges land in a predictable tree.

  Background:
    Given a fresh projects root

  Scenario Outline: Supported remote spellings map to a host directory and repository path
    When I resolve the clone path for "<remote>"
    Then the checkout path relative to the projects root is "<path>"

    Examples:
      | remote                                                     | path                          |
      | https://github.com/owner/repo.git                          | github/owner/repo             |
      | https://user@github.com/owner/repo.git                     | github/owner/repo             |
      | ssh://git@github.com/owner/repo.git                        | github/owner/repo             |
      | git+https://gitlab.com/owner/repo.git                      | gitlab/owner/repo             |
      | git@bitbucket.org:owner/repo.git                           | bitbucket/owner/repo          |
      | https://go.googlesource.com/crypto                         | googlesource/crypto           |
      | git@gitlab.com:group/subgroup/project.git                  | gitlab/group/subgroup/project |
      | github.com/owner/repo.git                                  | github/owner/repo             |
      | https://github.com/owner/repo.git/                         | github/owner/repo             |
      | ssh://git@bitbucket.example.com:2222/team/project.git     | bitbucket/team/project        |
      | git@bitbucket.org:team//project.git                        | bitbucket/team/project        |

  Scenario Outline: Self-hosted forges use a stable short host directory
    When I resolve the clone path for "<remote>"
    Then the checkout path relative to the projects root is "<path>"

    Examples:
      | remote                                               | path                    |
      | https://gitlab.example.com/team/project.git          | gitlab/team/project     |
      | https://github.example.com/team/project.git          | github/team/project     |
      | https://bitbucket.example.com/team/project.git       | bitbucket/team/project |
      | https://phabricator.example.com/source/app.git       | phabricator/source/app  |
      | https://gopkg.in/yaml.v3                             | gopkg/yaml.v3           |
      | https://git.example.com/owner/repo.git               | git/owner/repo          |

  Scenario: The full host domain can be preserved
    When I resolve the clone path for "git@github.com:owner/repo.git" with full host
    Then the checkout path relative to the projects root is "github.com/owner/repo"

  Scenario: The configured projects root is honoured
    When I resolve the clone path for "git@github.com:owner/repo.git" under the root
    Then the checkout path starts with the projects root

  Scenario Outline: Local paths are not network remotes
    When I try to resolve the clone path for "<remote>"
    Then the path cannot be resolved because "<reason>"

    Examples:
      | remote                          | reason                   |
      | /tmp/owner/repo                 | not a network git remote |
      | file:///var/jenkins/my-pipeline | not a network git remote |
      | ./owner/repo                    | not a network git remote |
      | ../owner/repo                   | not a network git remote |
      | ~/owner/repo                    | not a network git remote |

  Scenario Outline: Malformed remotes are rejected
    When I try to resolve the clone path for "<remote>"
    Then the path cannot be resolved because "<reason>"

    Examples:
      | remote                          | reason                       |
      | not-a-repo                      | invalid git repository URL   |
      | https://github.com/              | invalid git repository URL   |
      | git@github.com:owner/../repo.git | must not contain '..'        |
