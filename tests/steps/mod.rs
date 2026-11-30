//! Step definitions for the Gherkin scenarios in `tests/features/`.
//!
//! The suite is deliberately black-box: every scenario drives the compiled
//! `git-mirror` binary and inspects the files, git repositories, reports and
//! process output it produces. That keeps the feature files honest as
//! documentation of what a user can actually observe.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use cucumber::{given, then, when, World};
use tempfile::TempDir;

#[derive(Debug, Default, World)]
pub struct GitMirrorWorld {
    root: Option<TempDir>,
    output: Option<Output>,
    checkout: Option<PathBuf>,
    tsv: Vec<Vec<String>>,
}

impl GitMirrorWorld {
    /// The temporary projects root for this scenario, created on first use.
    fn root(&mut self) -> PathBuf {
        if self.root.is_none() {
            self.root = Some(TempDir::new().expect("create temporary projects root"));
        }
        self.root
            .as_ref()
            .expect("projects root")
            .path()
            .to_path_buf()
    }

    fn current_root(&self) -> &Path {
        self.root
            .as_ref()
            .expect("projects root has not been created")
            .path()
    }

    fn path(&mut self, relative: &str) -> PathBuf {
        let root = self.root();
        path_in(&root, relative)
    }

    fn path_in_root(&self, relative: &str) -> PathBuf {
        path_in(self.current_root(), relative)
    }

    fn expand(&self, value: &str) -> String {
        value.replace("{root}", &self.current_root().display().to_string())
    }

    fn report_path(&self, value: &str) -> PathBuf {
        let expanded = self.expand(value);
        let path = PathBuf::from(expanded);
        if path.is_absolute() {
            path
        } else {
            self.current_root().join(path)
        }
    }

    fn run_cli(&mut self, args: &[String]) {
        let root = self.root();
        let expanded: Vec<String> = args
            .iter()
            .map(|argument| argument.replace("{root}", &root.display().to_string()))
            .collect();

        let executable = env!("CARGO_BIN_EXE_git-mirror");
        let output = Command::new(executable)
            .args(&expanded)
            .output()
            .expect("run the git-mirror binary");

        self.tsv = parse_tsv(&sanitize(&output.stdout));
        self.output = Some(output);
    }

    fn output(&self) -> &Output {
        self.output
            .as_ref()
            .expect("no git-mirror command has been run")
    }

    fn stdout(&self) -> String {
        sanitize(&self.output().stdout)
    }

    fn stderr(&self) -> String {
        sanitize(&self.output().stderr)
    }

    fn exit_code(&self) -> i32 {
        self.output().status.code().unwrap_or(-1)
    }

    fn row(&self, relative: &str) -> Option<&Vec<String>> {
        let current = self.path_in_root(relative);
        self.tsv
            .iter()
            .find(|row| Path::new(&row[1]) == current.as_path())
    }
}

fn path_in(root: &Path, relative: &str) -> PathBuf {
    if relative.is_empty() || relative == "." {
        return root.to_path_buf();
    }

    let mut path = root.to_path_buf();
    for segment in relative.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        path.push(segment);
    }
    path
}

/// Remove ANSI SGR sequences so assertions can look at the text a user sees.
fn sanitize(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let mut cleaned = String::with_capacity(text.len());
    let mut characters = text.chars().peekable();

    while let Some(character) = characters.next() {
        if character == '\x1b' && characters.peek() == Some(&'[') {
            characters.next();
            for next in characters.by_ref() {
                // CSI sequences end with a byte in the range @..~.
                if ('@'..='~').contains(&next) {
                    break;
                }
            }
        } else {
            cleaned.push(character);
        }
    }

    cleaned
}

fn parse_tsv(text: &str) -> Vec<Vec<String>> {
    let mut lines = text.lines();
    let header = "status\tcurrent\torigin\ttarget\tdetail";
    if lines.next().map(str::trim_end) != Some(header) {
        return Vec::new();
    }

    lines
        .filter(|line| !line.is_empty())
        .filter_map(|line| {
            let fields: Vec<String> = line.splitn(5, '\t').map(str::to_string).collect();
            (fields.len() == 5).then_some(fields)
        })
        .collect()
}

fn split_args(arguments: &str) -> Vec<String> {
    arguments.split_whitespace().map(str::to_string).collect()
}

fn assert_success(world: &GitMirrorWorld) {
    assert!(
        world.output().status.success(),
        "expected git-mirror to succeed, got {:?}\nstdout:\n{}\nstderr:\n{}",
        world.output().status.code(),
        world.stdout(),
        world.stderr()
    );
}

fn parse_cd(output: &str) -> PathBuf {
    let line = output
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with("cd \""))
        .unwrap_or_else(|| panic!("expected a cd command in output:\n{output}"));

    let path = line
        .strip_prefix("cd \"")
        .and_then(|value| value.strip_suffix('"'))
        .unwrap_or_else(|| panic!("malformed cd command: {line}"));

    PathBuf::from(path)
}

fn migrate_args(world: &mut GitMirrorWorld, extra: &str, apply: bool, tsv: bool) -> Vec<String> {
    let root = world.root();
    let mut args = vec![
        "migrate".to_string(),
        "--root".to_string(),
        root.display().to_string(),
    ];

    if tsv {
        args.push("--format".to_string());
        args.push("tsv".to_string());
    }
    if apply {
        args.push("--apply".to_string());
    }

    args.extend(split_args(extra));
    args
}

// ---------------------------------------------------------------------------
// Clone path resolution
// ---------------------------------------------------------------------------

#[given(expr = "a fresh projects root")]
async fn fresh_projects_root(world: &mut GitMirrorWorld) {
    let _ = world.root();
}

#[when(expr = "I resolve the clone path for {string}")]
async fn resolve_clone_path(world: &mut GitMirrorWorld, remote: String) {
    let root = world.root();
    world.run_cli(&[
        remote,
        "--print-cd".to_string(),
        "--root".to_string(),
        root.display().to_string(),
    ]);
    assert_success(world);
    world.checkout = Some(parse_cd(&world.stdout()));
}

#[when(expr = "I resolve the clone path for {string} with full host")]
async fn resolve_clone_path_with_full_host(world: &mut GitMirrorWorld, remote: String) {
    let root = world.root();
    world.run_cli(&[
        remote,
        "--print-cd".to_string(),
        "--full-host".to_string(),
        "--root".to_string(),
        root.display().to_string(),
    ]);
    assert_success(world);
    world.checkout = Some(parse_cd(&world.stdout()));
}

#[when(expr = "I resolve the clone path for {string} under the root")]
async fn resolve_clone_path_under_root(world: &mut GitMirrorWorld, remote: String) {
    resolve_clone_path(world, remote).await;
}

#[when(expr = "I try to resolve the clone path for {string}")]
async fn try_resolve_clone_path(world: &mut GitMirrorWorld, remote: String) {
    let root = world.root();
    world.run_cli(&[
        remote,
        "--print-cd".to_string(),
        "--root".to_string(),
        root.display().to_string(),
    ]);
}

#[then(expr = "the checkout path relative to the projects root is {string}")]
async fn checkout_path_is(world: &mut GitMirrorWorld, relative: String) {
    let actual = world
        .checkout
        .as_ref()
        .expect("no checkout path was resolved");
    let expected = world.path_in_root(&relative);
    assert_eq!(
        actual,
        &expected,
        "checkout path mismatch: expected {}, got {}",
        expected.display(),
        actual.display()
    );
}

#[then(expr = "the checkout path starts with the projects root")]
async fn checkout_path_starts_with_root(world: &mut GitMirrorWorld) {
    let actual = world
        .checkout
        .as_ref()
        .expect("no checkout path was resolved");
    assert!(
        actual.starts_with(world.current_root()),
        "{} does not start with {}",
        actual.display(),
        world.current_root().display()
    );
}

#[then(expr = "the path cannot be resolved because {string}")]
async fn path_cannot_be_resolved(world: &mut GitMirrorWorld, reason: String) {
    assert!(
        !world.output().status.success(),
        "expected failure, but git-mirror succeeded\nstdout:\n{}\nstderr:\n{}",
        world.stdout(),
        world.stderr()
    );
    let combined = format!("{}{}", world.stdout(), world.stderr());
    assert!(
        combined.contains(&reason),
        "expected output to contain {reason:?}\nstdout:\n{}\nstderr:\n{}",
        world.stdout(),
        world.stderr()
    );
}

// ---------------------------------------------------------------------------
// Clone command
// ---------------------------------------------------------------------------

#[given(expr = "a git repository at {string} with origin {string}")]
async fn repository_with_origin(world: &mut GitMirrorWorld, relative: String, origin: String) {
    let path = world.path(&relative);
    fs::create_dir_all(&path).expect("create repository directory");
    git_ok(&path, &["init", "-q"]);
    git_ok(&path, &["remote", "add", "origin", &origin]);
}

#[given(expr = "a git repository at {string} without an origin")]
async fn repository_without_origin(world: &mut GitMirrorWorld, relative: String) {
    let path = world.path(&relative);
    fs::create_dir_all(&path).expect("create repository directory");
    git_ok(&path, &["init", "-q"]);
}

#[given(expr = "a directory at {string}")]
async fn directory_at(world: &mut GitMirrorWorld, relative: String) {
    let path = world.path(&relative);
    fs::create_dir_all(&path).expect("create directory");
}

#[given(expr = "a file at {string}")]
async fn file_at(world: &mut GitMirrorWorld, relative: String) {
    let path = world.path(&relative);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create file parent directory");
    }
    fs::write(&path, b"placeholder").expect("create file");
}

#[given(expr = "a linked worktree marker in the repository at {string}")]
async fn linked_worktree_marker(world: &mut GitMirrorWorld, relative: String) {
    let path = world.path(&relative);
    fs::create_dir_all(path.join(".git").join("worktrees").join("marker"))
        .expect("create linked worktree marker");
}

#[when(expr = "I run git-mirror with {string}")]
async fn run_git_mirror(world: &mut GitMirrorWorld, arguments: String) {
    let args = split_args(&arguments);
    world.run_cli(&args);
}

#[when(expr = "I run git-mirror without arguments")]
async fn run_git_mirror_without_arguments(world: &mut GitMirrorWorld) {
    world.run_cli(&[]);
}

#[then(expr = "the command succeeds")]
async fn command_succeeds(world: &mut GitMirrorWorld) {
    assert_success(world);
}

#[then(expr = "the command fails with exit code {int}")]
async fn command_fails_with_exit_code(world: &mut GitMirrorWorld, code: i32) {
    assert_eq!(
        world.exit_code(),
        code,
        "unexpected exit code\nstdout:\n{}\nstderr:\n{}",
        world.stdout(),
        world.stderr()
    );
}

#[then(expr = "stdout contains {string}")]
async fn stdout_contains(world: &mut GitMirrorWorld, expected: String) {
    assert!(
        world.stdout().contains(&expected),
        "stdout does not contain {expected:?}\nstdout:\n{}",
        world.stdout()
    );
}

#[then(expr = "stdout does not contain {string}")]
async fn stdout_does_not_contain(world: &mut GitMirrorWorld, unexpected: String) {
    assert!(
        !world.stdout().contains(&unexpected),
        "stdout unexpectedly contains {unexpected:?}\nstdout:\n{}",
        world.stdout()
    );
}

#[then(expr = "stderr does not contain {string}")]
async fn stderr_does_not_contain(world: &mut GitMirrorWorld, unexpected: String) {
    assert!(
        !world.stderr().contains(&unexpected),
        "stderr unexpectedly contains {unexpected:?}\nstderr:\n{}",
        world.stderr()
    );
}

#[then(expr = "stderr contains {string}")]
async fn stderr_contains(world: &mut GitMirrorWorld, expected: String) {
    assert!(
        world.stderr().contains(&expected),
        "stderr does not contain {expected:?}\nstderr:\n{}",
        world.stderr()
    );
}

#[then(expr = "stdout is a single line")]
async fn stdout_is_a_single_line(world: &mut GitMirrorWorld) {
    let stdout = world.stdout();
    let lines: Vec<&str> = stdout
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    assert_eq!(
        lines.len(),
        1,
        "expected one line, got {lines:?}\nstdout:\n{stdout}"
    );
}

#[then(expr = "stdout is a cd command for {string}")]
async fn stdout_is_cd_command_for(world: &mut GitMirrorWorld, relative: String) {
    let expected = format!("cd \"{}\"", world.path_in_root(&relative).display());
    let lines: Vec<String> = world
        .stdout()
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| line.trim().to_string())
        .collect();
    assert_eq!(
        lines,
        vec![expected.clone()],
        "expected exactly {expected:?}\nstdout:\n{}",
        world.stdout()
    );
}

#[then(expr = "the checkout at {string} exists")]
async fn checkout_exists(world: &mut GitMirrorWorld, relative: String) {
    let path = world.path_in_root(&relative);
    assert!(path.exists(), "expected {} to exist", path.display());
}

#[then(expr = "the checkout at {string} does not exist")]
async fn checkout_does_not_exist(world: &mut GitMirrorWorld, relative: String) {
    let path = world.path_in_root(&relative);
    assert!(!path.exists(), "expected {} not to exist", path.display());
}

// ---------------------------------------------------------------------------
// Migrate actions
// ---------------------------------------------------------------------------

#[when(expr = "I run a migrate dry run")]
async fn migrate_dry_run(world: &mut GitMirrorWorld) {
    let args = migrate_args(world, "", false, true);
    world.run_cli(&args);
}

#[when(expr = "I run migrate apply")]
async fn migrate_apply(world: &mut GitMirrorWorld) {
    let args = migrate_args(world, "", true, true);
    world.run_cli(&args);
}

#[when(expr = "I run a text-format migrate apply")]
async fn migrate_apply_text(world: &mut GitMirrorWorld) {
    let args = migrate_args(world, "", true, false);
    world.run_cli(&args);
}

#[when(expr = "I run a migrate dry run with {string}")]
async fn migrate_dry_run_with(world: &mut GitMirrorWorld, extra: String) {
    let args = migrate_args(world, &extra, false, true);
    world.run_cli(&args);
}

#[when(expr = "I run migrate apply with {string}")]
async fn migrate_apply_with(world: &mut GitMirrorWorld, extra: String) {
    let args = migrate_args(world, &extra, true, true);
    world.run_cli(&args);
}

#[when(expr = "I run migrate with {string}")]
async fn migrate_with(world: &mut GitMirrorWorld, extra: String) {
    let args = migrate_args(world, &extra, false, false);
    world.run_cli(&args);
}

#[when(expr = "I run migrate for a missing root")]
async fn migrate_for_missing_root(world: &mut GitMirrorWorld) {
    let missing = world.root().join("missing");
    world.run_cli(&[
        "migrate".to_string(),
        "--root".to_string(),
        missing.display().to_string(),
    ]);
}

#[then(expr = "the migration succeeds")]
async fn migration_succeeds(world: &mut GitMirrorWorld) {
    assert_success(world);
}

#[then(expr = "the migration fails with exit code {int}")]
async fn migration_fails_with_exit_code(world: &mut GitMirrorWorld, code: i32) {
    assert_eq!(
        world.exit_code(),
        code,
        "unexpected exit code\nstdout:\n{}\nstderr:\n{}",
        world.stdout(),
        world.stderr()
    );
}

#[then(expr = "the status for {string} is {string}")]
async fn status_for(world: &mut GitMirrorWorld, relative: String, status: String) {
    let row = world.row(&relative).unwrap_or_else(|| {
        panic!(
            "no TSV row for {}; rows: {:?}",
            world.path_in_root(&relative).display(),
            world.tsv
        )
    });
    assert_eq!(
        row[0], status,
        "unexpected status for {}; row: {row:?}",
        relative
    );
}

#[then(expr = "there is no entry for {string}")]
async fn no_entry_for(world: &mut GitMirrorWorld, relative: String) {
    assert!(
        world.row(&relative).is_none(),
        "unexpected TSV row for {}; rows: {:?}",
        world.path_in_root(&relative).display(),
        world.tsv
    );
}

#[then(expr = "the target for {string} is {string}")]
async fn target_for(world: &mut GitMirrorWorld, relative: String, target: String) {
    let row = world
        .row(&relative)
        .unwrap_or_else(|| panic!("no TSV row for {relative}; rows: {:?}", world.tsv));
    let expected = world.path_in_root(&target);
    assert_eq!(
        Path::new(&row[3]),
        expected.as_path(),
        "unexpected target for {relative}; row: {row:?}"
    );
}

#[then(expr = "the detail for {string} contains {string}")]
async fn detail_for_contains(world: &mut GitMirrorWorld, relative: String, expected: String) {
    let row = world
        .row(&relative)
        .unwrap_or_else(|| panic!("no TSV row for {relative}; rows: {:?}", world.tsv));
    assert!(
        row[4].contains(&expected),
        "detail for {relative} does not contain {expected:?}; row: {row:?}"
    );
}

#[then(expr = "{string} exists")]
async fn path_exists(world: &mut GitMirrorWorld, relative: String) {
    let path = world.path_in_root(&relative);
    assert!(path.exists(), "expected {} to exist", path.display());
}

#[then(expr = "{string} does not exist")]
async fn path_does_not_exist(world: &mut GitMirrorWorld, relative: String) {
    let path = world.path_in_root(&relative);
    assert!(!path.exists(), "expected {} not to exist", path.display());
}

// ---------------------------------------------------------------------------
// Git fixtures for duplicate/consolidation scenarios
// ---------------------------------------------------------------------------

#[given(expr = "the repository at {string} has a committed file {string}")]
async fn repository_has_committed_file(world: &mut GitMirrorWorld, relative: String, file: String) {
    let path = world.path(&relative);
    commit_file(&path, &file);
}

#[given(expr = "the repository at {string} records HEAD as the remote branch {string}")]
async fn repository_records_remote_branch(
    world: &mut GitMirrorWorld,
    relative: String,
    branch: String,
) {
    let path = world.path(&relative);
    git_ok(
        &path,
        &[
            "update-ref",
            &format!("refs/remotes/origin/{branch}"),
            "HEAD",
        ],
    );
}

#[given(expr = "the repository at {string} has a branch {string} with a committed file {string}")]
async fn repository_has_branch_with_commit(
    world: &mut GitMirrorWorld,
    relative: String,
    branch: String,
    file: String,
) {
    let path = world.path(&relative);
    let base = git_line(&path, &["rev-parse", "--abbrev-ref", "HEAD"]);
    git_ok(&path, &["checkout", "-q", "-b", &branch]);
    commit_file(&path, &file);
    git_ok(&path, &["checkout", "-q", &base]);
}

#[given(expr = "the repository at {string} has a stash of a change to {string}")]
async fn repository_has_stash(world: &mut GitMirrorWorld, relative: String, file: String) {
    let path = world.path(&relative);
    fs::write(path.join(&file), "stashed change\n").expect("write stashed change");
    git_ok(
        &path,
        &[
            "-c",
            "user.name=BDD",
            "-c",
            "user.email=bdd@example.com",
            "stash",
            "push",
            "-q",
            "-m",
            "bdd stash",
        ],
    );
}

#[given(expr = "the repository at {string} has uncommitted changes to {string}")]
async fn repository_has_dirty_change(world: &mut GitMirrorWorld, relative: String, file: String) {
    let path = world.path(&relative);
    fs::write(path.join(&file), "dirty change\n").expect("write dirty change");
}

#[given(expr = "the repository at {string} has an untracked file {string}")]
async fn repository_has_untracked_file(world: &mut GitMirrorWorld, relative: String, file: String) {
    let path = world.path(&relative);
    fs::write(path.join(&file), "untracked\n").expect("write untracked file");
}

#[given(expr = "the repository at {string} has a detached commit adding file {string}")]
async fn repository_has_detached_commit(
    world: &mut GitMirrorWorld,
    relative: String,
    file: String,
) {
    let path = world.path(&relative);
    git_ok(&path, &["checkout", "-q", "--detach"]);
    commit_file(&path, &file);
}

#[then(expr = "the repository at {string} has a migration ref containing {string}")]
async fn repository_has_migration_ref(
    world: &mut GitMirrorWorld,
    relative: String,
    expected: String,
) {
    let path = world.path_in_root(&relative);
    let refs = git_line(
        &path,
        &[
            "for-each-ref",
            "--format=%(refname)",
            "refs/heads/migration",
        ],
    );
    assert!(
        refs.lines().any(|line| line.contains(&expected)),
        "no migration ref containing {expected:?} in {}; refs:\n{refs}",
        path.display()
    );
}

#[then(expr = "the repository at {string} has no migration refs")]
async fn repository_has_no_migration_refs(world: &mut GitMirrorWorld, relative: String) {
    let path = world.path_in_root(&relative);
    let refs = git_line(
        &path,
        &[
            "for-each-ref",
            "--format=%(refname)",
            "refs/heads/migration",
        ],
    );
    assert!(
        refs.trim().is_empty(),
        "expected no migration refs in {}, found:\n{refs}",
        path.display()
    );
}

// ---------------------------------------------------------------------------
// Consolidation archive
// ---------------------------------------------------------------------------

#[then(expr = "the archive contains {string}")]
async fn archive_contains(world: &mut GitMirrorWorld, expected: String) {
    let needle = expected.replace('\\', "/");
    let entries = archive_entries(world.current_root());
    let found = entries.iter().any(|entry| {
        entry
            .to_string_lossy()
            .replace('\\', "/")
            .ends_with(&needle)
    });
    assert!(
        found,
        "no archive entry ending with {needle:?}; entries: {:?}",
        entries
    );
}

#[then(expr = "the archive does not exist")]
async fn archive_does_not_exist(world: &mut GitMirrorWorld) {
    let archive = world.current_root().join(".migration-archive");
    assert!(
        !archive.exists(),
        "expected {} not to exist",
        archive.display()
    );
}

#[then(expr = "the archive manifest names the source {string}")]
async fn archive_manifest_names_source(world: &mut GitMirrorWorld, relative: String) {
    let source = world.path_in_root(&relative);
    let expected = format!("source: {}", source.display());

    let manifests: Vec<PathBuf> = archive_entries(world.current_root())
        .into_iter()
        .filter(|entry| entry.file_name().is_some_and(|name| name == "manifest.txt"))
        .collect();

    let found = manifests.iter().any(|manifest| {
        fs::read_to_string(manifest)
            .map(|contents| contents.contains(&expected))
            .unwrap_or(false)
    });

    assert!(
        found,
        "no archive manifest contains {expected:?}; manifests: {:?}",
        manifests
    );
}

fn archive_entries(root: &Path) -> Vec<PathBuf> {
    let mut entries = Vec::new();
    collect_entries(&root.join(".migration-archive"), &mut entries);
    entries
}

fn collect_entries(directory: &Path, entries: &mut Vec<PathBuf>) {
    let Ok(read) = fs::read_dir(directory) else {
        return;
    };

    for entry in read.flatten() {
        let path = entry.path();
        entries.push(path.clone());
        if path.is_dir() {
            collect_entries(&path, entries);
        }
    }
}

// ---------------------------------------------------------------------------
// Reports
// ---------------------------------------------------------------------------

#[then(expr = "the report {string} exists")]
async fn report_exists(world: &mut GitMirrorWorld, path: String) {
    let report = world.report_path(&path);
    assert!(report.is_file(), "expected {} to exist", report.display());
}

#[then(expr = "the report {string} contains {string}")]
async fn report_contains(world: &mut GitMirrorWorld, path: String, expected: String) {
    let report = world.report_path(&path);
    let contents = fs::read_to_string(&report)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", report.display()));
    assert!(
        contents.contains(&expected),
        "report {} does not contain {expected:?}:\n{contents}",
        report.display()
    );
}

#[then(expr = "the report {string} starts with {string}")]
async fn report_starts_with(world: &mut GitMirrorWorld, path: String, expected: String) {
    let report = world.report_path(&path);
    let contents = fs::read_to_string(&report)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", report.display()));
    assert!(
        contents.starts_with(&expected),
        "report {} does not start with {expected:?}:\n{contents}",
        report.display()
    );
}

// ---------------------------------------------------------------------------
// Git helpers
// ---------------------------------------------------------------------------

fn git_ok(directory: &Path, args: &[&str]) -> Output {
    let output = Command::new("git")
        .arg("-C")
        .arg(directory)
        .args(args)
        .output()
        .expect("run git");

    assert!(
        output.status.success(),
        "git {:?} failed in {}: {}",
        args,
        directory.display(),
        String::from_utf8_lossy(&output.stderr)
    );

    output
}

fn git_line(directory: &Path, args: &[&str]) -> String {
    String::from_utf8_lossy(&git_ok(directory, args).stdout)
        .trim()
        .to_string()
}

fn commit_file(directory: &Path, file: &str) {
    fs::write(directory.join(file), format!("{file}\n")).expect("write committed file");
    git_ok(directory, &["add", file]);
    git_ok(
        directory,
        &[
            "-c",
            "user.name=BDD",
            "-c",
            "user.email=bdd@example.com",
            "commit",
            "-q",
            "-m",
            &format!("add {file}"),
        ],
    );
}
