use std::cmp::Ordering;
use std::collections::HashMap;
use std::fs as stdfs;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};

use anyhow::{anyhow, Context, Result};

use crate::consolidate;
use crate::fs;
use crate::git;
use crate::util::{self, RemoteError};

const RESET: &str = "\x1b[0m";
const GREEN: &str = "32";
const CYAN: &str = "36";
const YELLOW: &str = "33";
const RED: &str = "31";
const DIM: &str = "2";

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Format {
    Text,
    Tsv,
}

impl std::fmt::Display for Format {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Format::Text => "text",
            Format::Tsv => "tsv",
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum)]
pub enum ReportFormat {
    #[default]
    Csv,
    Tsv,
    Json,
    Markdown,
    Text,
}

impl ReportFormat {
    /// Infer the report format from a file extension. Unknown or missing
    /// extensions fall back to CSV.
    pub fn from_path(path: &Path) -> Self {
        let extension = path
            .extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext.to_ascii_lowercase());

        match extension.as_deref() {
            Some("csv") => ReportFormat::Csv,
            Some("tsv") | Some("tab") => ReportFormat::Tsv,
            Some("json") => ReportFormat::Json,
            Some("md") | Some("markdown") => ReportFormat::Markdown,
            Some("txt") | Some("text") => ReportFormat::Text,
            _ => ReportFormat::Csv,
        }
    }
}

impl std::fmt::Display for ReportFormat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            ReportFormat::Csv => "csv",
            ReportFormat::Tsv => "tsv",
            ReportFormat::Json => "json",
            ReportFormat::Markdown => "markdown",
            ReportFormat::Text => "text",
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum)]
pub enum DuplicateMode {
    #[default]
    Report,
    Consolidate,
}

impl std::fmt::Display for DuplicateMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            DuplicateMode::Report => "report",
            DuplicateMode::Consolidate => "consolidate",
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Move,
    Moved,
    Ok,
    NoOrigin,
    Unsupported,
    Excluded,
    Duplicate,
    Consolidate,
    Consolidated,
    Collision,
    Conflict,
    Worktree,
    Unparsable,
    Failed,
    Root,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Move => "move",
            Status::Moved => "moved",
            Status::Ok => "ok",
            Status::NoOrigin => "no-origin",
            Status::Unsupported => "unsupported-remote",
            Status::Excluded => "excluded",
            Status::Duplicate => "duplicate",
            Status::Consolidate => "consolidate",
            Status::Consolidated => "consolidated",
            Status::Collision => "collision",
            Status::Conflict => "conflict",
            Status::Worktree => "worktree",
            Status::Unparsable => "unparsable",
            Status::Failed => "failed",
            Status::Root => "root",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub status: Status,
    pub current: PathBuf,
    pub origin: Option<String>,
    pub target: Option<PathBuf>,
    pub detail: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub moved: usize,
    pub planned: usize,
    pub already: usize,
    pub no_origin: usize,
    pub unsupported: usize,
    pub excluded: usize,
    pub conflicts: usize,
    pub duplicates: usize,
    pub consolidate_planned: usize,
    pub consolidated: usize,
    pub worktrees: usize,
    pub unparsable: usize,
    pub root: usize,
    pub failed: usize,
}

impl Summary {
    fn record(&mut self, status: Status) {
        match status {
            Status::Move => self.planned += 1,
            Status::Moved => self.moved += 1,
            Status::Ok => self.already += 1,
            Status::NoOrigin => self.no_origin += 1,
            Status::Unsupported => self.unsupported += 1,
            Status::Excluded => self.excluded += 1,
            Status::Duplicate => self.duplicates += 1,
            Status::Consolidate => self.consolidate_planned += 1,
            Status::Consolidated => self.consolidated += 1,
            Status::Collision | Status::Conflict => self.conflicts += 1,
            Status::Worktree => self.worktrees += 1,
            Status::Unparsable => self.unparsable += 1,
            Status::Failed => self.failed += 1,
            Status::Root => self.root += 1,
        }
    }
}

pub struct Options {
    pub root: PathBuf,
    pub apply: bool,
    pub include_nested: bool,
    pub force: bool,
    pub full_host: bool,
    pub excludes: Vec<PathBuf>,
    pub keeps: Vec<PathBuf>,
    pub duplicates: DuplicateMode,
    pub archive_root: PathBuf,
    pub format: Format,
    pub report: Option<PathBuf>,
    pub report_format: ReportFormat,
}

/// Metrics used to choose which checkout of a duplicate group to keep.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Metrics {
    unique_commits: usize,
    dirty: usize,
    stashes: usize,
    untracked: usize,
    branches: usize,
    last_commit: String,
    detached: bool,
    in_place: bool,
    penalized: bool,
}

impl Metrics {
    fn summary(&self) -> String {
        let mut parts = vec![
            format!("unique={}", self.unique_commits),
            format!("dirty={}", self.dirty),
            format!("stash={}", self.stashes),
            format!("untracked={}", self.untracked),
            format!("branches={}", self.branches),
            format!(
                "last={}",
                if self.last_commit.is_empty() {
                    "unknown"
                } else {
                    self.last_commit.as_str()
                }
            ),
        ];

        if self.detached {
            parts.push("detached".to_string());
        }

        parts.join(" ")
    }
}

/// A repository after the cheap part of classification (origin, target, and
/// the statuses that need no further git work).
#[derive(Clone, Debug)]
struct Candidate {
    path: PathBuf,
    origin: Option<String>,
    target: Option<PathBuf>,
    remote_key: Option<String>,
    status: Option<Status>,
}

struct DuplicateInfo {
    keeper: PathBuf,
    metrics: String,
    status: Status,
    detail: Option<String>,
}

impl DuplicateInfo {
    fn new(keeper: PathBuf, metrics: String) -> Self {
        Self {
            keeper,
            metrics,
            status: Status::Duplicate,
            detail: None,
        }
    }
}

#[derive(Default)]
struct DuplicatePlan {
    /// index -> duplicate details
    duplicates: HashMap<usize, DuplicateInfo>,
    /// index -> collision detail
    collisions: HashMap<usize, String>,
    /// keeper index -> (group size, metrics of the keeper)
    keepers: HashMap<usize, (usize, String)>,
    /// `--keep` paths that matched a group
    used_keeps: Vec<PathBuf>,
}

/// Classify every repository under the root, optionally moving the ones that
/// need it. Returns the summary; individual move failures are reported but do
/// not abort the run.
pub fn run(opts: &Options, out: &mut dyn Write, err: &mut dyn Write) -> Result<Summary> {
    let color = color_enabled(opts.format, std::io::stdout().is_terminal());
    let candidates = scan(&opts.root, opts)?;
    let plan = analyze_duplicates(&candidates, opts, err)?;
    let mut summary = Summary::default();
    let mut entries = Vec::new();

    if opts.format == Format::Tsv {
        writeln!(out, "status\tcurrent\torigin\ttarget\tdetail")?;
    }

    for (index, candidate) in candidates.iter().enumerate() {
        let mut entry = build_entry(index, candidate, &plan, opts)?;

        if entry.status == Status::Move && opts.apply {
            match apply_move(&entry, &opts.root) {
                Ok(()) => entry.status = Status::Moved,
                Err(error) => {
                    entry.status = Status::Failed;
                    entry.detail = Some(format!("{error:#}"));
                    summary.record(entry.status);
                    if opts.format == Format::Tsv {
                        emit(&entry, opts.format, color, out)?;
                    }
                    writeln!(err, "{}", text_line(&entry, color))?;
                    entries.push(entry);
                    continue;
                }
            }
        }

        summary.record(entry.status);
        emit(&entry, opts.format, color, out)?;
        entries.push(entry);
    }

    if opts.format == Format::Tsv {
        print_summary(&summary, opts.apply, err)?;
    } else {
        print_summary(&summary, opts.apply, out)?;
    }

    if let Some(report) = &opts.report {
        write_report(report, opts.report_format, &entries, &summary, opts)?;
    }

    Ok(summary)
}

fn entry(status: Status, current: &Path) -> Entry {
    Entry {
        status,
        current: current.to_path_buf(),
        origin: None,
        target: None,
        detail: None,
    }
}

fn scan(root: &Path, opts: &Options) -> Result<Vec<Candidate>> {
    let repos = find_repos(root, opts.include_nested)?;
    let mut candidates = Vec::with_capacity(repos.len());

    for path in repos {
        let mut candidate = Candidate {
            path: path.clone(),
            origin: None,
            target: None,
            remote_key: None,
            status: None,
        };

        if path == root {
            candidate.status = Some(Status::Root);
            candidates.push(candidate);
            continue;
        }

        if path.starts_with(&opts.archive_root) {
            continue;
        }

        if is_excluded(&path, &opts.excludes) {
            candidate.status = Some(Status::Excluded);
            candidates.push(candidate);
            continue;
        }

        let Some(origin) = git::origin_url(&path)? else {
            candidate.status = Some(Status::NoOrigin);
            candidates.push(candidate);
            continue;
        };

        candidate.origin = Some(origin.clone());

        match util::parse_remote(&origin) {
            Ok(remote) => {
                candidate.target = Some(fs::target_path(root, &remote, opts.full_host));
                candidate.remote_key = Some(remote.key());
            }
            Err(RemoteError::LocalPath(_)) => candidate.status = Some(Status::Unsupported),
            Err(RemoteError::Invalid(_)) => candidate.status = Some(Status::Unparsable),
        }

        candidates.push(candidate);
    }

    Ok(candidates)
}

fn analyze_duplicates(
    candidates: &[Candidate],
    opts: &Options,
    err: &mut dyn Write,
) -> Result<DuplicatePlan> {
    let mut groups: HashMap<PathBuf, Vec<usize>> = HashMap::new();
    for (index, candidate) in candidates.iter().enumerate() {
        if candidate.status.is_none() {
            if let Some(target) = &candidate.target {
                groups.entry(target.clone()).or_default().push(index);
            }
        }
    }

    let mut targets: Vec<PathBuf> = groups.keys().cloned().collect();
    targets.sort();

    let date = consolidate::today_utc();
    let mut used_slugs: Vec<String> = Vec::new();
    let mut plan = DuplicatePlan::default();

    for target in targets {
        let group = &groups[&target];
        if group.len() < 2 {
            continue;
        }

        // The same target with different remotes is a collision: only the
        // first remote can occupy it.
        let mut by_key: Vec<(String, Vec<usize>)> = Vec::new();
        for &index in group {
            let key = candidates[index].remote_key.clone().unwrap_or_default();
            if let Some((_, indices)) = by_key
                .iter_mut()
                .find(|(candidate_key, _)| *candidate_key == key)
            {
                indices.push(index);
            } else {
                by_key.push((key, vec![index]));
            }
        }

        let (primary_key, primary) = &by_key[0];
        for (key, indices) in by_key.iter().skip(1) {
            for &index in indices {
                plan.collisions
                    .insert(index, format!("{primary_key} vs {key}"));
            }
        }

        if primary.len() < 2 {
            continue;
        }

        let metrics: Vec<Metrics> = primary
            .iter()
            .map(|&index| {
                let candidate = &candidates[index];
                let in_place = candidate.target.as_ref() == Some(&candidate.path);
                metrics_for(&candidate.path, in_place)
            })
            .collect();

        let forced = opts.keeps.iter().find_map(|keep| {
            primary
                .iter()
                .position(|&index| paths_equal(&candidates[index].path, keep))
                .map(|position| (position, keep))
        });

        let keeper_position = match forced {
            Some((position, keep)) => {
                plan.used_keeps.push(keep.clone());
                position
            }
            None => {
                let mut best = 0;
                for position in 1..primary.len() {
                    if compare_metrics(
                        &metrics[position],
                        &metrics[best],
                        &candidates[primary[position]].path,
                        &candidates[primary[best]].path,
                    ) == Ordering::Greater
                    {
                        best = position;
                    }
                }
                best
            }
        };

        let keeper_index = primary[keeper_position];
        let keeper_path = candidates[keeper_index].path.clone();
        plan.keepers.insert(
            keeper_index,
            (primary.len(), metrics[keeper_position].summary()),
        );

        for (position, &index) in primary.iter().enumerate() {
            if position == keeper_position {
                continue;
            }

            let mut info = DuplicateInfo::new(keeper_path.clone(), metrics[position].summary());

            if opts.duplicates == DuplicateMode::Consolidate {
                let source = &candidates[index].path;
                let base_slug = consolidate::slug_for(source, &opts.root);
                let slug = unique_slug(&base_slug, &mut used_slugs);
                let archive_dir =
                    consolidate::unique_archive_dir(&opts.archive_root.join(&date).join(&slug));

                match consolidate::plan(
                    source,
                    &date,
                    &slug,
                    &archive_dir,
                    metrics[position].dirty,
                    metrics[position].untracked,
                ) {
                    Ok(consolidation) => {
                        if !opts.apply {
                            info.status = Status::Consolidate;
                            info.detail = Some(format!(
                                "would consolidate {}",
                                consolidation.planned_detail(&keeper_path)
                            ));
                        } else {
                            let has_nested = candidates.iter().any(|other| {
                                other.path != *source && other.path.starts_with(source)
                            });

                            match consolidate::execute(
                                &consolidation,
                                &keeper_path,
                                &opts.root,
                                has_nested,
                            ) {
                                Ok(execution) => {
                                    info.status = Status::Consolidated;
                                    let mut detail = format!(
                                        "consolidated {} ({} refs)",
                                        consolidation.planned_detail(&keeper_path),
                                        execution.imported
                                    );
                                    if let Some(note) = execution.note {
                                        detail.push_str(&format!("; {note}"));
                                    }
                                    info.detail = Some(detail);
                                }
                                Err(error) => {
                                    info.status = Status::Failed;
                                    info.detail = Some(format!("consolidation failed: {error:#}"));
                                    writeln!(
                                        err,
                                        "warning: consolidation of {} failed: {error:#}",
                                        source.display()
                                    )?;
                                }
                            }
                        }
                    }
                    Err(error) => {
                        info.status = Status::Failed;
                        info.detail = Some(format!("consolidation planning failed: {error:#}"));
                        writeln!(
                            err,
                            "warning: cannot plan consolidation of {}: {error:#}",
                            source.display()
                        )?;
                    }
                }
            }

            plan.duplicates.insert(index, info);
        }
    }

    for keep in &opts.keeps {
        if !plan.used_keeps.iter().any(|used| paths_equal(used, keep)) {
            writeln!(
                err,
                "warning: --keep {} does not match a checkout in a duplicate group",
                keep.display()
            )?;
        }
    }

    Ok(plan)
}

fn build_entry(
    index: usize,
    candidate: &Candidate,
    plan: &DuplicatePlan,
    opts: &Options,
) -> Result<Entry> {
    if let Some(status) = candidate.status {
        let mut entry = entry(status, &candidate.path);
        entry.origin = candidate.origin.clone();
        return Ok(entry);
    }

    let target = candidate
        .target
        .as_ref()
        .ok_or_else(|| anyhow!("candidate has no target"))?;

    if let Some(detail) = plan.collisions.get(&index) {
        let mut entry = entry(Status::Collision, &candidate.path);
        entry.origin = candidate.origin.clone();
        entry.target = Some(target.clone());
        entry.detail = Some(detail.clone());
        return Ok(entry);
    }

    if let Some(info) = plan.duplicates.get(&index) {
        let mut entry = entry(info.status, &candidate.path);
        entry.origin = candidate.origin.clone();
        entry.target = Some(target.clone());
        entry.detail = Some(match info.status {
            Status::Duplicate => {
                format!("keeping {} ({})", info.keeper.display(), info.metrics)
            }
            _ => info.detail.clone().unwrap_or_default(),
        });
        return Ok(entry);
    }

    let keeper_detail = plan
        .keepers
        .get(&index)
        .map(|(count, metrics)| format!("keeper of {count} checkouts: {metrics}"));

    if &candidate.path == target {
        let mut entry = entry(Status::Ok, &candidate.path);
        entry.origin = candidate.origin.clone();
        entry.target = Some(target.clone());
        entry.detail = keeper_detail;
        return Ok(entry);
    }

    if target_is_taken(target) {
        let key = candidate.remote_key.as_deref().unwrap_or("");
        let same_remote = git::origin_url(target)?
            .and_then(|url| util::parse_remote(&url).ok())
            .map(|existing| existing.key() == key)
            .unwrap_or(false);

        let mut detail = if same_remote {
            " with the same remote".to_string()
        } else {
            format!(" (from {})", candidate.path.display())
        };
        if let Some(keeper_detail) = &keeper_detail {
            detail = format!("{detail}; {keeper_detail}");
        }

        let mut entry = entry(Status::Conflict, &candidate.path);
        entry.origin = candidate.origin.clone();
        entry.target = Some(target.clone());
        entry.detail = Some(detail);
        return Ok(entry);
    }

    if !opts.force && has_linked_worktrees(&candidate.path) {
        let mut entry = entry(Status::Worktree, &candidate.path);
        entry.origin = candidate.origin.clone();
        entry.target = Some(target.clone());
        entry.detail = keeper_detail;
        return Ok(entry);
    }

    let mut entry = entry(Status::Move, &candidate.path);
    entry.origin = candidate.origin.clone();
    entry.target = Some(target.clone());
    entry.detail = keeper_detail;
    Ok(entry)
}

fn metrics_for(path: &Path, in_place: bool) -> Metrics {
    Metrics {
        unique_commits: unique_commit_count(path),
        dirty: line_count(path, &["status", "--porcelain", "--untracked-files=no"]),
        stashes: line_count(path, &["stash", "list"]),
        untracked: line_count(path, &["ls-files", "--others", "--exclude-standard"]),
        branches: line_count(path, &["for-each-ref", "--format=%(refname)", "refs/heads"]),
        last_commit: git::git_stdout(path, &["log", "-1", "--format=%cs"])
            .ok()
            .flatten()
            .unwrap_or_default(),
        detached: git::git_stdout(path, &["symbolic-ref", "-q", "HEAD"])
            .ok()
            .flatten()
            .is_none(),
        in_place,
        penalized: path_penalized(path),
    }
}

fn line_count(path: &Path, args: &[&str]) -> usize {
    git::git_stdout(path, args)
        .ok()
        .flatten()
        .map(|output| output.lines().count())
        .unwrap_or(0)
}

fn unique_commit_count(path: &Path) -> usize {
    let count = |args: &[&str]| {
        git::git_stdout(path, args)
            .ok()
            .flatten()
            .and_then(|output| output.trim().parse::<usize>().ok())
    };

    count(&[
        "rev-list",
        "--count",
        "--branches",
        "HEAD",
        "--not",
        "--remotes=origin",
    ])
    .or_else(|| count(&["rev-list", "--count", "--branches", "HEAD"]))
    .unwrap_or(0)
}

fn compare_metrics(a: &Metrics, b: &Metrics, a_path: &Path, b_path: &Path) -> Ordering {
    a.unique_commits
        .cmp(&b.unique_commits)
        // Uncommitted tracked work: a dirty file and a stash both represent
        // work that would be lost, so compare their sum first.
        .then_with(|| (a.dirty + a.stashes).cmp(&(b.dirty + b.stashes)))
        .then_with(|| a.stashes.cmp(&b.stashes))
        .then_with(|| a.in_place.cmp(&b.in_place))
        .then_with(|| a.untracked.cmp(&b.untracked))
        .then_with(|| a.branches.cmp(&b.branches))
        .then_with(|| a.last_commit.cmp(&b.last_commit))
        .then_with(|| b.penalized.cmp(&a.penalized))
        .then_with(|| b_path.as_os_str().cmp(a_path.as_os_str()))
}

fn path_penalized(path: &Path) -> bool {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    ["-dup", "-test", "-old", "-copy", "-backup", ".bak", ".old"]
        .iter()
        .any(|suffix| name.contains(*suffix))
}

fn paths_equal(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }

    match (stdfs::canonicalize(a), stdfs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

fn unique_slug(base: &str, used: &mut Vec<String>) -> String {
    let mut candidate = base.to_string();

    // Bounded like `consolidate::unique_archive_dir`: an unbounded loop turns a
    // pathological input into a hang instead of an answer.
    if used.iter().any(|slug| slug == &candidate) {
        for suffix in 2..1_000 {
            candidate = format!("{base}-{suffix}");
            if !used.iter().any(|slug| slug == &candidate) {
                break;
            }
        }
    }

    used.push(candidate.clone());
    candidate
}

fn is_excluded(path: &Path, excludes: &[PathBuf]) -> bool {
    excludes
        .iter()
        .any(|prefix| path == prefix || path.starts_with(prefix))
}

fn has_linked_worktrees(repo: &Path) -> bool {
    match stdfs::read_dir(repo.join(".git").join("worktrees")) {
        Ok(mut entries) => entries.next().is_some(),
        Err(_) => false,
    }
}

fn find_repos(root: &Path, include_nested: bool) -> Result<Vec<PathBuf>> {
    let mut repos = Vec::new();

    if root.join(".git").is_dir() {
        repos.push(root.to_path_buf());
    }
    walk(root, &mut repos, include_nested);

    // Deepest paths first so nested repositories move before their parents.
    repos.sort_by(|a, b| {
        depth(b)
            .cmp(&depth(a))
            .then_with(|| a.as_os_str().cmp(b.as_os_str()))
    });

    Ok(repos)
}

fn depth(path: &Path) -> usize {
    path.components().count()
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>, descend_into_repos: bool) {
    let entries = match stdfs::read_dir(dir) {
        Ok(entries) => entries,
        Err(_) => return,
    };

    for entry in entries.flatten() {
        let file_type = match entry.file_type() {
            Ok(file_type) => file_type,
            Err(_) => continue,
        };

        if !file_type.is_dir() {
            continue;
        }

        let file_name = entry.file_name();
        let name = file_name.to_string_lossy();
        if name == ".git" || name == ".migration-archive" {
            continue;
        }

        let path = entry.path();
        let is_repo = path.join(".git").is_dir();
        if is_repo {
            out.push(path.clone());
            // Nested repositories are skipped by default, so there is no
            // reason to walk the (often huge) working tree of a repo.
            if !descend_into_repos {
                continue;
            }
        }
        walk(&path, out, descend_into_repos);
    }
}

fn apply_move(entry: &Entry, root: &Path) -> Result<()> {
    let target = entry
        .target
        .as_ref()
        .ok_or_else(|| anyhow!("move entry has no target"))?;

    if let Some(parent) = target.parent() {
        stdfs::create_dir_all(parent)
            .with_context(|| format!("cannot create {}", parent.display()))?;
    }

    stdfs::rename(&entry.current, target).with_context(|| {
        format!(
            "cannot move {} to {}",
            entry.current.display(),
            target.display()
        )
    })?;

    fs::prune_empty_parents(&entry.current, root);
    Ok(())
}

/// Colour is only for the human format on a real terminal: TSV is consumed by
/// scripts and `--print-cd`-style capture, so it must stay plain even on a tty.
fn color_enabled(format: Format, is_terminal: bool) -> bool {
    format == Format::Text && is_terminal
}

/// A path is taken when it exists, or when it is a symlink of any kind: a
/// dangling link still occupies the name, and moving onto it would destroy it.
fn target_is_taken(path: &Path) -> bool {
    path.exists() || path.symlink_metadata().is_ok()
}

fn paint(text: &str, code: &str, enabled: bool) -> String {
    if enabled {
        format!("\x1b[{code}m{text}{RESET}")
    } else {
        text.to_string()
    }
}

fn tsv_field(value: &str) -> String {
    value
        .replace('\t', "\\t")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}

fn tsv_row(entry: &Entry) -> String {
    let target = entry
        .target
        .as_ref()
        .map(|path| path.display().to_string())
        .unwrap_or_default();

    format!(
        "{}\t{}\t{}\t{}\t{}",
        entry.status.as_str(),
        tsv_field(&entry.current.display().to_string()),
        tsv_field(entry.origin.as_deref().unwrap_or("")),
        tsv_field(&target),
        tsv_field(entry.detail.as_deref().unwrap_or(""))
    )
}

fn csv_field(value: &str) -> String {
    if value.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}

fn csv_row(entry: &Entry) -> String {
    let current = entry.current.display().to_string();
    let target = entry
        .target
        .as_ref()
        .map(|path| path.display().to_string())
        .unwrap_or_default();

    [
        entry.status.as_str(),
        current.as_str(),
        entry.origin.as_deref().unwrap_or(""),
        target.as_str(),
        entry.detail.as_deref().unwrap_or(""),
    ]
    .iter()
    .copied()
    .map(csv_field)
    .collect::<Vec<_>>()
    .join(",")
}

fn markdown_field(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('|', "\\|")
        .replace('\n', "<br>")
        .replace('\r', "")
}

fn markdown_row(entry: &Entry) -> String {
    let current = entry.current.display().to_string();
    let target = entry
        .target
        .as_ref()
        .map(|path| path.display().to_string())
        .unwrap_or_default();

    format!(
        "| {} | {} | {} | {} | {} |",
        markdown_field(entry.status.as_str()),
        markdown_field(&current),
        markdown_field(entry.origin.as_deref().unwrap_or("")),
        markdown_field(&target),
        markdown_field(entry.detail.as_deref().unwrap_or(""))
    )
}

fn emit(entry: &Entry, format: Format, color: bool, out: &mut dyn Write) -> Result<()> {
    if format == Format::Tsv {
        writeln!(out, "{}", tsv_row(entry))?;
    } else {
        writeln!(out, "{}", text_line(entry, color))?;
    }
    Ok(())
}

fn text_line(entry: &Entry, color: bool) -> String {
    let current = entry.current.display().to_string();
    let target = entry
        .target
        .as_ref()
        .map(|path| path.display().to_string())
        .unwrap_or_default();
    let origin = entry.origin.as_deref().unwrap_or("");
    let detail = entry.detail.as_deref().unwrap_or("");
    let skip = paint("SKIP", YELLOW, color);

    match entry.status {
        Status::Move => {
            let line = format!("{} {current} -> {target}", paint("PLAN", CYAN, color));
            if detail.is_empty() {
                line
            } else {
                format!("{line} ({detail})")
            }
        }
        Status::Moved => format!("{} {current} -> {target}", paint("MOVE", GREEN, color)),
        Status::Ok => {
            let line = paint(&format!("  ok: {current}"), DIM, color);
            if detail.is_empty() {
                line
            } else {
                format!("{line} ({detail})")
            }
        }
        Status::Root => paint(&format!("  skip projects root repo: {current}"), DIM, color),
        Status::NoOrigin => format!("{skip} no origin remote: {current}"),
        Status::Unsupported => format!("{skip} unsupported remote ({origin}): {current}"),
        Status::Excluded => format!("{skip} excluded: {current}"),
        Status::Duplicate => {
            format!("{skip} duplicate checkout of the same remote (keeping {detail}): {current}")
        }
        Status::Consolidate => {
            format!("{} {current} ({detail})", paint("CONSOLIDATE", CYAN, color))
        }
        Status::Consolidated => {
            format!(
                "{} {current} ({detail})",
                paint("CONSOLIDATED", GREEN, color)
            )
        }
        Status::Collision => {
            format!("{skip} target collision, different remotes ({detail}): {target}")
        }
        Status::Conflict => format!("{skip} target already exists{detail}: {target}"),
        Status::Worktree => {
            let line = format!("{skip} linked worktrees present: {current}");
            if detail.is_empty() {
                line
            } else {
                format!("{line} ({detail})")
            }
        }
        Status::Unparsable => format!("{skip} unparsable origin ({origin}): {current}"),
        Status::Failed => format!(
            "{} {current} -> {target}: {detail}",
            paint("FAIL", RED, color)
        ),
    }
}

fn print_summary(summary: &Summary, apply: bool, out: &mut dyn Write) -> Result<()> {
    writeln!(out)?;

    if apply {
        writeln!(out, "Moved: {}", summary.moved)?;
    } else {
        writeln!(
            out,
            "Dry run: {} repo(s) would move. Re-run with --apply to perform the moves.",
            summary.planned
        )?;
    }

    writeln!(out, "Already in place: {}", summary.already)?;
    if summary.consolidated > 0 {
        writeln!(out, "Consolidated: {}", summary.consolidated)?;
    }
    if summary.consolidate_planned > 0 {
        writeln!(
            out,
            "Consolidation planned: {}",
            summary.consolidate_planned
        )?;
    }
    writeln!(
        out,
        "Skipped: {} no origin, {} unsupported remote, {} excluded, {} conflicts, {} duplicates, {} linked worktrees, {} unparsable, {} root repo",
        summary.no_origin,
        summary.unsupported,
        summary.excluded,
        summary.conflicts,
        summary.duplicates,
        summary.worktrees,
        summary.unparsable,
        summary.root
    )?;

    if summary.failed > 0 {
        writeln!(out, "Failed: {}", summary.failed)?;
    }

    Ok(())
}

/// Create the directories a report path needs. A bare file name has an empty
/// parent, which `create_dir_all` would reject.
fn create_parent_dirs(path: &Path) -> Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            stdfs::create_dir_all(parent)
                .with_context(|| format!("cannot create {}", parent.display()))?;
        }
    }
    Ok(())
}

fn write_report(
    path: &Path,
    format: ReportFormat,
    entries: &[Entry],
    summary: &Summary,
    opts: &Options,
) -> Result<()> {
    create_parent_dirs(path)?;

    let mut file = stdfs::File::create(path)
        .with_context(|| format!("cannot create report {}", path.display()))?;

    match format {
        ReportFormat::Text => {
            for entry in entries {
                writeln!(file, "{}", text_line(entry, false))?;
            }
            print_summary(summary, opts.apply, &mut file)?;
        }
        ReportFormat::Csv => {
            writeln!(file, "status,current,origin,target,detail")?;
            for entry in entries {
                writeln!(file, "{}", csv_row(entry))?;
            }
        }
        ReportFormat::Tsv => {
            writeln!(file, "status\tcurrent\torigin\ttarget\tdetail")?;
            for entry in entries {
                writeln!(file, "{}", tsv_row(entry))?;
            }
        }
        ReportFormat::Json => write_json_report(&mut file, entries, summary, opts)?,
        ReportFormat::Markdown => {
            writeln!(file, "| Status | Current | Origin | Target | Detail |")?;
            writeln!(file, "| --- | --- | --- | --- | --- |")?;
            for entry in entries {
                writeln!(file, "{}", markdown_row(entry))?;
            }
            write_markdown_summary(&mut file, summary, opts.apply)?;
        }
    }

    Ok(())
}

fn write_markdown_summary<W: Write>(out: &mut W, summary: &Summary, apply: bool) -> Result<()> {
    writeln!(out, "\n## Summary\n")?;

    if apply {
        writeln!(out, "- **Moved:** {}", summary.moved)?;
    } else {
        writeln!(
            out,
            "- **Dry run:** {} repo(s) would move. Re-run with `--apply` to perform the moves.",
            summary.planned
        )?;
    }

    writeln!(out, "- **Already in place:** {}", summary.already)?;
    if summary.consolidated > 0 {
        writeln!(out, "- **Consolidated:** {}", summary.consolidated)?;
    }
    if summary.consolidate_planned > 0 {
        writeln!(
            out,
            "- **Consolidation planned:** {}",
            summary.consolidate_planned
        )?;
    }
    writeln!(
        out,
        "- **Skipped:** {} no origin, {} unsupported remote, {} excluded, {} conflicts, {} duplicates, {} linked worktrees, {} unparsable, {} root repo",
        summary.no_origin,
        summary.unsupported,
        summary.excluded,
        summary.conflicts,
        summary.duplicates,
        summary.worktrees,
        summary.unparsable,
        summary.root
    )?;

    if summary.failed > 0 {
        writeln!(out, "- **Failed:** {}", summary.failed)?;
    }

    Ok(())
}

fn json_string(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len() + 2);
    escaped.push('"');

    for character in value.chars() {
        match character {
            '"' => escaped.push_str("\\\""),
            '\\' => escaped.push_str("\\\\"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            c if (c as u32) < 0x20 => escaped.push_str(&format!("\\u{:04x}", c as u32)),
            c => escaped.push(c),
        }
    }

    escaped.push('"');
    escaped
}

fn json_optional(value: Option<&str>) -> String {
    value.map(json_string).unwrap_or_else(|| "null".to_string())
}

fn write_json_report<W: Write>(
    out: &mut W,
    entries: &[Entry],
    summary: &Summary,
    opts: &Options,
) -> Result<()> {
    writeln!(out, "{{")?;
    writeln!(out, "  \"schema_version\": 1,")?;
    writeln!(
        out,
        "  \"root\": {},",
        json_string(&opts.root.display().to_string())
    )?;
    writeln!(out, "  \"apply\": {},", opts.apply)?;
    writeln!(out, "  \"summary\": {{")?;
    writeln!(out, "    \"moved\": {},", summary.moved)?;
    writeln!(out, "    \"planned\": {},", summary.planned)?;
    writeln!(out, "    \"already\": {},", summary.already)?;
    writeln!(out, "    \"no_origin\": {},", summary.no_origin)?;
    writeln!(out, "    \"unsupported\": {},", summary.unsupported)?;
    writeln!(out, "    \"excluded\": {},", summary.excluded)?;
    writeln!(out, "    \"conflicts\": {},", summary.conflicts)?;
    writeln!(out, "    \"duplicates\": {},", summary.duplicates)?;
    writeln!(
        out,
        "    \"consolidate_planned\": {},",
        summary.consolidate_planned
    )?;
    writeln!(out, "    \"consolidated\": {},", summary.consolidated)?;
    writeln!(out, "    \"worktrees\": {},", summary.worktrees)?;
    writeln!(out, "    \"unparsable\": {},", summary.unparsable)?;
    writeln!(out, "    \"root_repos\": {},", summary.root)?;
    writeln!(out, "    \"failed\": {}", summary.failed)?;
    writeln!(out, "  }},")?;
    writeln!(out, "  \"repositories\": [")?;

    for (index, entry) in entries.iter().enumerate() {
        let target = entry.target.as_ref().map(|path| path.display().to_string());

        writeln!(out, "    {{")?;
        writeln!(
            out,
            "      \"status\": {},",
            json_string(entry.status.as_str())
        )?;
        writeln!(
            out,
            "      \"current\": {},",
            json_string(&entry.current.display().to_string())
        )?;
        writeln!(
            out,
            "      \"origin\": {},",
            json_optional(entry.origin.as_deref())
        )?;
        writeln!(
            out,
            "      \"target\": {},",
            json_optional(target.as_deref())
        )?;
        writeln!(
            out,
            "      \"detail\": {}",
            json_optional(entry.detail.as_deref())
        )?;
        writeln!(
            out,
            "    }}{}",
            if index + 1 == entries.len() { "" } else { "," }
        )?;
    }

    writeln!(out, "  ]")?;
    writeln!(out, "}}")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        analyze_duplicates, color_enabled, compare_metrics, create_parent_dirs, find_repos,
        is_excluded, json_string, markdown_row, path_penalized, paths_equal, print_summary, run,
        unique_slug, write_markdown_summary, write_report, Candidate, DuplicateMode, Entry, Format,
        Metrics, Options, ReportFormat, Status, Summary,
    };
    use std::cmp::Ordering;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    fn unique_root(name: &str) -> PathBuf {
        let mut root = std::env::temp_dir();
        root.push(format!("git_mirror_{}_{}", name, std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("create temp root");
        root
    }

    /// Join path segments without ever embedding `/` or `\` in a single
    /// segment, so tests compare the same components on every platform.
    fn at(root: &Path, segments: &[&str]) -> PathBuf {
        let mut path = root.to_path_buf();
        for segment in segments {
            path.push(segment);
        }
        path
    }

    fn touch_repo(path: &Path) {
        fs::create_dir_all(path.join(".git")).expect("create .git");
    }

    fn init_repo(path: &Path, origin: Option<&str>) {
        fs::create_dir_all(path).expect("create repo dir");
        let status = Command::new("git")
            .args(["init", "-q"])
            .arg(path)
            .status()
            .expect("run git init");
        assert!(status.success(), "git init failed for {}", path.display());

        if let Some(origin) = origin {
            let status = Command::new("git")
                .arg("-C")
                .arg(path)
                .args(["remote", "add", "origin", origin])
                .status()
                .expect("run git remote add");
            assert!(
                status.success(),
                "git remote add failed for {}",
                path.display()
            );
        }
    }

    fn commit_file(repo: &Path, name: &str, contents: &str) {
        fs::write(repo.join(name), contents).expect("write tracked file");
        let status = Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(["add", name])
            .status()
            .expect("run git add");
        assert!(status.success(), "git add failed for {}", repo.display());

        let status = Command::new("git")
            .arg("-C")
            .arg(repo)
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.com",
                "commit",
                "-q",
                "-m",
                "base",
            ])
            .status()
            .expect("run git commit");
        assert!(status.success(), "git commit failed for {}", repo.display());
    }

    fn set_origin_head(repo: &Path) {
        let status = Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(["update-ref", "refs/remotes/origin/main", "HEAD"])
            .status()
            .expect("run git update-ref");
        assert!(
            status.success(),
            "git update-ref failed for {}",
            repo.display()
        );
    }

    fn git_line(repo: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(args)
            .output()
            .expect("run git");
        assert!(
            output.status.success(),
            "git {:?} failed for {}",
            args,
            repo.display()
        );
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    fn git_ok(repo: &Path, args: &[&str]) {
        let status = Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(args)
            .status()
            .expect("run git");
        assert!(
            status.success(),
            "git {:?} failed for {}",
            args,
            repo.display()
        );
    }

    fn consolidate_fixture(name: &str) -> (PathBuf, PathBuf, PathBuf, String) {
        let root = unique_root(name);
        let keeper = at(&root, &["old", "a"]);
        let loser = at(&root, &["old", "b"]);
        let origin = "git@github.com:org/repo.git";

        init_repo(&keeper, Some(origin));
        init_repo(&loser, Some(origin));
        commit_file(&keeper, "base.txt", "base");
        commit_file(&loser, "base.txt", "base");
        set_origin_head(&keeper);
        set_origin_head(&loser);

        // The keeper has two local-only commits, so it wins the score.
        commit_file(&keeper, "keeper1.txt", "one");
        commit_file(&keeper, "keeper2.txt", "two");

        // The loser has a unique feature branch, a stash, dirty tracked work
        // and an untracked file.
        let base_branch = git_line(&loser, &["rev-parse", "--abbrev-ref", "HEAD"]);
        git_ok(&loser, &["checkout", "-q", "-b", "feature"]);
        commit_file(&loser, "feature.txt", "feature");
        let unique_oid = git_line(&loser, &["rev-parse", "HEAD"]);
        git_ok(&loser, &["checkout", "-q", &base_branch]);

        fs::write(loser.join("base.txt"), "stashed").expect("stash change");
        let status = Command::new("git")
            .arg("-C")
            .arg(&loser)
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.com",
                "stash",
                "push",
                "-q",
                "-m",
                "work",
            ])
            .status()
            .expect("run git stash");
        assert!(status.success(), "git stash failed for {}", loser.display());

        fs::write(loser.join("base.txt"), "dirty").expect("dirty change");
        fs::write(loser.join("untracked.txt"), "untracked").expect("untracked file");

        (root, keeper, loser, unique_oid)
    }

    fn has_git() -> bool {
        Command::new("git")
            .arg("--version")
            .output()
            .map(|output| output.status.success())
            .unwrap_or(false)
    }

    fn options(root: &Path) -> Options {
        Options {
            root: root.to_path_buf(),
            apply: false,
            include_nested: false,
            force: false,
            full_host: false,
            excludes: Vec::new(),
            keeps: Vec::new(),
            duplicates: DuplicateMode::Report,
            archive_root: root.join(".migration-archive"),
            format: Format::Tsv,
            report: None,
            report_format: ReportFormat::Tsv,
        }
    }

    fn tsv_rows(output: &[u8]) -> Vec<Vec<String>> {
        String::from_utf8_lossy(output)
            .lines()
            .skip(1)
            .filter(|line| !line.is_empty() && !line.starts_with("Dry run"))
            .map(|line| line.split('\t').map(str::to_string).collect())
            .collect()
    }

    #[test]
    fn test_is_excluded() {
        let excludes = vec![PathBuf::from("/projects/go")];
        assert!(is_excluded(Path::new("/projects/go/src"), &excludes));
        assert!(is_excluded(Path::new("/projects/go"), &excludes));
        assert!(!is_excluded(Path::new("/projects/github"), &excludes));
        assert!(!is_excluded(Path::new("/projects/gopher"), &excludes));
    }

    #[test]
    fn test_find_repos_deepest_first() {
        let root = unique_root("find");
        let parent = at(&root, &["parent"]);
        let child = at(&parent, &["child"]);
        touch_repo(&parent);
        touch_repo(&child);

        let repos = find_repos(&root, true).expect("find");
        assert_eq!(repos, vec![child.clone(), parent.clone()]);

        // By default nested repos are not scanned at all.
        let repos = find_repos(&root, false).expect("find");
        assert_eq!(repos, vec![parent.clone()]);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_write_report_formats() {
        let root = unique_root("report");
        let entries = vec![
            Entry {
                status: Status::Move,
                current: root.join("old/repo"),
                origin: Some("git@github.com:org/repo.git".to_string()),
                target: Some(root.join("github/org/repo")),
                detail: None,
            },
            Entry {
                status: Status::Duplicate,
                current: root.join("old/dup"),
                origin: Some("git@github.com:org/repo.git".to_string()),
                target: Some(root.join("github/org/repo")),
                detail: Some(root.join("old/repo").display().to_string()),
            },
        ];
        let summary = Summary {
            planned: 1,
            duplicates: 1,
            ..Summary::default()
        };
        let opts = options(&root);

        let tsv = root.join("report.tsv");
        write_report(&tsv, ReportFormat::Tsv, &entries, &summary, &opts).expect("tsv report");
        let tsv_text = fs::read_to_string(&tsv).expect("read tsv");
        assert!(tsv_text.starts_with("status\tcurrent\torigin\ttarget\tdetail\n"));
        assert!(tsv_text.contains("move\t"));
        assert!(tsv_text.contains("duplicate\t"));

        let csv = root.join("report.csv");
        write_report(&csv, ReportFormat::Csv, &entries, &summary, &opts).expect("csv report");
        let csv_text = fs::read_to_string(&csv).expect("read csv");
        assert!(csv_text.starts_with("status,current,origin,target,detail\n"));
        assert!(csv_text.contains("move,"));
        assert!(csv_text.contains("duplicate,"));

        let markdown = root.join("report.md");
        write_report(&markdown, ReportFormat::Markdown, &entries, &summary, &opts)
            .expect("markdown report");
        let markdown_text = fs::read_to_string(&markdown).expect("read markdown");
        assert!(markdown_text.starts_with("| Status | Current | Origin | Target | Detail |\n"));
        assert!(markdown_text.contains("## Summary"));
        assert!(markdown_text.contains("**Dry run:** 1 repo(s) would move."));

        let json = root.join("report.json");
        write_report(&json, ReportFormat::Json, &entries, &summary, &opts).expect("json report");
        let json_text = fs::read_to_string(&json).expect("read json");
        assert!(json_text.contains("\"schema_version\": 1"));
        assert!(json_text.contains("\"planned\": 1"));
        assert!(json_text.contains("\"status\": \"move\""));
        assert!(json_text.contains("\"detail\": null"));

        let text = root.join("report.txt");
        write_report(&text, ReportFormat::Text, &entries, &summary, &opts).expect("text report");
        let text_text = fs::read_to_string(&text).expect("read text");
        assert!(text_text.contains("PLAN"));
        assert!(text_text.contains("Dry run: 1 repo(s) would move."));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_json_string_escapes() {
        assert_eq!(
            super::json_string("a\"b\\c\n"),
            "\"a\\\"b\\\\c\\n\"".to_string()
        );
    }

    #[test]
    fn test_report_format_from_path() {
        assert_eq!(
            ReportFormat::from_path(Path::new("plan.csv")),
            ReportFormat::Csv
        );
        assert_eq!(
            ReportFormat::from_path(Path::new("plan.CSV")),
            ReportFormat::Csv
        );
        assert_eq!(
            ReportFormat::from_path(Path::new("plan.tsv")),
            ReportFormat::Tsv
        );
        assert_eq!(
            ReportFormat::from_path(Path::new("plan.tab")),
            ReportFormat::Tsv
        );
        assert_eq!(
            ReportFormat::from_path(Path::new("plan.json")),
            ReportFormat::Json
        );
        assert_eq!(
            ReportFormat::from_path(Path::new("plan.md")),
            ReportFormat::Markdown
        );
        assert_eq!(
            ReportFormat::from_path(Path::new("plan.markdown")),
            ReportFormat::Markdown
        );
        assert_eq!(
            ReportFormat::from_path(Path::new("plan.txt")),
            ReportFormat::Text
        );
        assert_eq!(
            ReportFormat::from_path(Path::new("plan")),
            ReportFormat::Csv
        );
        assert_eq!(
            ReportFormat::from_path(Path::new("plan.unknown")),
            ReportFormat::Csv
        );
    }

    #[test]
    fn test_csv_field_quotes() {
        assert_eq!(super::csv_field("plain"), "plain");
        assert_eq!(super::csv_field("a,b"), "\"a,b\"");
        assert_eq!(super::csv_field("a\"b"), "\"a\"\"b\"");
        assert_eq!(super::csv_field("a\nb"), "\"a\nb\"");
    }

    #[test]
    fn test_markdown_field_escapes() {
        assert_eq!(super::markdown_field("a|b"), "a\\|b");
        assert_eq!(super::markdown_field("a\nb"), "a<br>b");
    }

    fn metrics(unique: usize, dirty: usize, stashes: usize) -> Metrics {
        Metrics {
            unique_commits: unique,
            dirty,
            stashes,
            ..Metrics::default()
        }
    }

    #[test]
    fn test_keeper_prefers_unique_work() {
        let clean = metrics(0, 0, 0);
        let work = metrics(2, 1, 1);
        let clean_path = PathBuf::from("/clean");
        let work_path = PathBuf::from("/work");

        assert_eq!(
            compare_metrics(&work, &clean, &work_path, &clean_path),
            Ordering::Greater
        );
        assert_eq!(
            compare_metrics(&clean, &work, &clean_path, &work_path),
            Ordering::Less
        );
    }

    #[test]
    fn test_keeper_tie_breaks() {
        let mut in_place = metrics(0, 0, 0);
        in_place.in_place = true;
        let clean = metrics(0, 0, 0);

        assert_eq!(
            compare_metrics(&in_place, &clean, Path::new("/z"), Path::new("/a")),
            Ordering::Greater
        );
        // Equal metrics: the lexicographically smaller path wins.
        assert_eq!(
            compare_metrics(&clean, &clean, Path::new("/a"), Path::new("/b")),
            Ordering::Greater
        );
    }

    #[test]
    fn test_keeper_balances_dirty_and_stashes() {
        let dirty = metrics(0, 4, 0);
        let stashed = metrics(0, 3, 1);

        // dirty + stash is 4 for both; the checkout with a stash wins.
        assert_eq!(
            compare_metrics(&stashed, &dirty, Path::new("/b"), Path::new("/a")),
            Ordering::Greater
        );
    }

    #[test]
    fn test_duplicate_keeper_scores_and_keep_override() {
        if !has_git() {
            return;
        }

        let root = unique_root("keeper");
        let clean = at(&root, &["old", "a"]);
        let dirty = at(&root, &["old", "b"]);
        let origin = "git@github.com:org/repo.git";

        init_repo(&clean, Some(origin));
        init_repo(&dirty, Some(origin));
        commit_file(&clean, "tracked.txt", "one");
        commit_file(&dirty, "tracked.txt", "one");
        fs::write(dirty.join("tracked.txt"), "two").expect("dirty file");

        let mut out = Vec::new();
        let mut err = Vec::new();
        let summary = run(&options(&root), &mut out, &mut err).expect("dry run");
        assert_eq!(summary.planned, 1);
        assert_eq!(summary.duplicates, 1);

        let rows = tsv_rows(&out);
        let row_for = |path: &Path| {
            rows.iter()
                .find(|row| Path::new(&row[1]) == path)
                .unwrap_or_else(|| panic!("missing row for {}: {rows:?}", path.display()))
        };

        assert_eq!(row_for(&dirty)[0], "move");
        assert!(row_for(&dirty)[4].contains("keeper of 2 checkouts:"));
        assert!(row_for(&dirty)[4].contains("dirty=1"));
        assert_eq!(row_for(&clean)[0], "duplicate");
        assert!(row_for(&clean)[4].contains("dirty=0"));

        let mut opts = options(&root);
        opts.keeps = vec![clean.clone()];
        let mut out = Vec::new();
        let mut err = Vec::new();
        let summary = run(&opts, &mut out, &mut err).expect("dry run with --keep");
        assert_eq!(summary.planned, 1);
        assert_eq!(summary.duplicates, 1);

        let rows = tsv_rows(&out);
        let row_for = |path: &Path| {
            rows.iter()
                .find(|row| Path::new(&row[1]) == path)
                .unwrap_or_else(|| panic!("missing row for {}: {rows:?}", path.display()))
        };

        assert_eq!(row_for(&clean)[0], "move");
        assert_eq!(row_for(&dirty)[0], "duplicate");
        assert!(row_for(&dirty)[4].contains("dirty=1"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_target_collision_between_hosts() {
        if !has_git() {
            return;
        }

        let root = unique_root("collision");
        let first = at(&root, &["old", "a"]);
        let second = at(&root, &["old", "b"]);

        init_repo(&first, Some("git@bitbucket.org:org/repo.git"));
        init_repo(
            &second,
            Some("ssh://git@bitbucket.example.com/org/repo.git"),
        );

        let mut out = Vec::new();
        let mut err = Vec::new();
        let summary = run(&options(&root), &mut out, &mut err).expect("dry run");

        assert_eq!(summary.planned, 1);
        assert_eq!(summary.conflicts, 1);
        let rows = tsv_rows(&out);
        assert_eq!(rows.iter().filter(|row| row[0] == "move").count(), 1);
        assert_eq!(rows.iter().filter(|row| row[0] == "collision").count(), 1);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_consolidate_duplicates_dry_run() {
        if !has_git() {
            return;
        }

        let (root, keeper, loser, _) = consolidate_fixture("consolidate-dry");
        let mut opts = options(&root);
        opts.duplicates = DuplicateMode::Consolidate;

        let mut out = Vec::new();
        let mut err = Vec::new();
        let summary = run(&opts, &mut out, &mut err).expect("consolidation plan");

        assert_eq!(summary.consolidate_planned, 1);
        assert_eq!(summary.duplicates, 0);
        assert!(loser.is_dir());
        assert!(!root.join(".migration-archive").exists());
        assert!(git_line(
            &keeper,
            &[
                "for-each-ref",
                "--format=%(refname)",
                "refs/heads/migration"
            ]
        )
        .is_empty());

        let rows = tsv_rows(&out);
        let consolidate = rows
            .iter()
            .find(|row| row[0] == "consolidate")
            .unwrap_or_else(|| panic!("missing consolidate row: {rows:?}"));
        assert!(consolidate[4].contains("would consolidate"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_consolidate_duplicates_apply() {
        if !has_git() {
            return;
        }

        let (root, _keeper, loser, unique_oid) = consolidate_fixture("consolidate-apply");
        let mut opts = options(&root);
        opts.duplicates = DuplicateMode::Consolidate;
        opts.apply = true;

        let mut out = Vec::new();
        let mut err = Vec::new();
        let summary = run(&opts, &mut out, &mut err).expect("consolidation");

        assert_eq!(summary.moved, 1);
        assert_eq!(summary.consolidated, 1);
        assert_eq!(summary.duplicates, 0);

        let moved_keeper = at(&root, &["github", "org", "repo"]);
        assert!(moved_keeper.is_dir());
        assert!(!loser.exists());

        let refs = git_line(
            &moved_keeper,
            &[
                "for-each-ref",
                "--format=%(refname) %(objectname)",
                "refs/heads/migration",
            ],
        );
        assert!(refs.contains(&unique_oid), "refs: {refs}");
        assert!(refs.contains("stash-0"), "refs: {refs}");

        let archive_root = root.join(".migration-archive");
        let date_dir = fs::read_dir(&archive_root)
            .expect("archive root")
            .next()
            .expect("date entry")
            .expect("date")
            .path();
        let slug_dir = fs::read_dir(&date_dir)
            .expect("date dir")
            .next()
            .expect("slug entry")
            .expect("slug")
            .path();

        assert!(slug_dir.join("manifest.txt").is_file());
        assert!(slug_dir.join("worktree.patch").is_file());
        assert!(slug_dir.join("untracked").join("untracked.txt").is_file());
        assert!(slug_dir.join("source").is_dir());
        assert!(fs::read_to_string(slug_dir.join("worktree.patch"))
            .expect("patch")
            .contains("dirty"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_migrate_dry_run_and_apply() {
        if !has_git() {
            return;
        }

        let root = unique_root("migrate");

        init_repo(
            &at(&root, &["old", "a", "repo1"]),
            Some("git@bitbucket.org:team/repo1.git"),
        );
        init_repo(
            &at(&root, &["old", "b", "repo2"]),
            Some("https://gitlab.com/group/sub/project.git"),
        );
        init_repo(
            &at(&root, &["old", "c", "duplicate"]),
            Some("git@bitbucket.org:team/repo1.git"),
        );
        init_repo(
            &at(&root, &["old", "d", "googlesource"]),
            Some("https://go.googlesource.com/crypto"),
        );
        init_repo(&at(&root, &["old", "e", "no-origin"]), None);
        init_repo(
            &at(&root, &["old", "f", "parent"]),
            Some("git@github.com:org/parent.git"),
        );
        init_repo(
            &at(&root, &["old", "f", "parent", "kid"]),
            Some("git@github.com:org/kid.git"),
        );
        init_repo(
            &at(&root, &["old", "g", "conflict"]),
            Some("git@github.com:org/conflict.git"),
        );
        init_repo(
            &at(&root, &["github", "org", "conflict"]),
            Some("git@github.com:other/conflict.git"),
        );
        init_repo(
            &at(&root, &["github", "org", "ok"]),
            Some("git@github.com:org/ok.git"),
        );

        // Dry run: nothing moves.
        let report = at(&root, &["plan.tsv"]);
        let mut dry = options(&root);
        dry.report = Some(report.clone());
        let mut out = Vec::new();
        let mut err = Vec::new();
        let summary = run(&dry, &mut out, &mut err).expect("dry run");
        assert_eq!(summary.planned, 5);
        assert_eq!(summary.duplicates, 1);
        assert_eq!(summary.no_origin, 1);
        assert_eq!(summary.conflicts, 1);
        assert_eq!(summary.already, 1);
        assert!(at(&root, &["old", "a", "repo1"]).is_dir());

        let plan = fs::read_to_string(&report).expect("read report");
        assert!(plan.starts_with("status\tcurrent\torigin\ttarget\tdetail\n"));
        assert!(plan.lines().any(|line| line.starts_with("move\t")));

        let rows = tsv_rows(&out);
        let row = |segments: &[&str]| {
            let expected = at(&root, segments);
            rows.iter()
                .find(|row| Path::new(&row[1]) == expected.as_path())
                .unwrap_or_else(|| panic!("missing row for {}: {rows:?}", expected.display()))
        };

        assert_eq!(row(&["old", "a", "repo1"])[0], "move");
        assert_eq!(
            Path::new(&row(&["old", "a", "repo1"])[3]),
            at(&root, &["bitbucket", "team", "repo1"]).as_path()
        );
        assert_eq!(
            Path::new(&row(&["old", "d", "googlesource"])[3]),
            at(&root, &["googlesource", "crypto"]).as_path()
        );
        assert_eq!(row(&["old", "c", "duplicate"])[0], "duplicate");
        assert_eq!(row(&["old", "e", "no-origin"])[0], "no-origin");
        assert_eq!(row(&["old", "g", "conflict"])[0], "conflict");
        assert_eq!(row(&["github", "org", "ok"])[0], "ok");

        // Apply.
        let mut opts = options(&root);
        opts.apply = true;
        let mut out = Vec::new();
        let mut err = Vec::new();
        let summary = run(&opts, &mut out, &mut err).expect("apply");
        // The misplaced `github/org/conflict` moves out of the way first, so
        // `old/g/conflict` can then take its place in the same run.
        assert_eq!(summary.moved, 6);
        assert!(at(&root, &["bitbucket", "team", "repo1"]).is_dir());
        assert!(at(&root, &["gitlab", "group", "sub", "project"]).is_dir());
        assert!(at(&root, &["googlesource", "crypto"]).is_dir());
        assert!(at(&root, &["github", "org", "parent"]).is_dir());
        assert!(at(&root, &["github", "other", "conflict"]).is_dir());
        assert!(at(&root, &["github", "org", "conflict"]).is_dir());
        assert!(!at(&root, &["old", "a"]).exists());
        assert!(!at(&root, &["old", "b"]).exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_status_names() {
        assert_eq!(Status::Move.as_str(), "move");
        assert_eq!(Status::Moved.as_str(), "moved");
        assert_eq!(Status::NoOrigin.as_str(), "no-origin");
        assert_eq!(Status::Unsupported.as_str(), "unsupported-remote");
        assert_eq!(Status::Root.as_str(), "root");
    }

    #[test]
    fn test_display_impls_are_stable() {
        assert_eq!(Format::Text.to_string(), "text");
        assert_eq!(Format::Tsv.to_string(), "tsv");
        assert_eq!(ReportFormat::Csv.to_string(), "csv");
        assert_eq!(ReportFormat::Tsv.to_string(), "tsv");
        assert_eq!(ReportFormat::Json.to_string(), "json");
        assert_eq!(ReportFormat::Markdown.to_string(), "markdown");
        assert_eq!(ReportFormat::Text.to_string(), "text");
        assert_eq!(DuplicateMode::Report.to_string(), "report");
        assert_eq!(DuplicateMode::Consolidate.to_string(), "consolidate");
    }

    #[test]
    fn test_summary_records_every_status() {
        let statuses = [
            Status::Move,
            Status::Moved,
            Status::Ok,
            Status::NoOrigin,
            Status::Unsupported,
            Status::Excluded,
            Status::Duplicate,
            Status::Consolidate,
            Status::Consolidated,
            Status::Collision,
            Status::Conflict,
            Status::Worktree,
            Status::Unparsable,
            Status::Failed,
            Status::Root,
        ];

        let mut summary = Summary::default();
        for status in statuses {
            summary.record(status);
        }

        assert_eq!(summary.planned, 1, "Move");
        assert_eq!(summary.moved, 1, "Moved");
        assert_eq!(summary.already, 1, "Ok");
        assert_eq!(summary.no_origin, 1, "NoOrigin");
        assert_eq!(summary.unsupported, 1, "Unsupported");
        assert_eq!(summary.excluded, 1, "Excluded");
        assert_eq!(summary.duplicates, 1, "Duplicate");
        assert_eq!(summary.consolidate_planned, 1, "Consolidate");
        assert_eq!(summary.consolidated, 1, "Consolidated");
        assert_eq!(
            summary.conflicts, 2,
            "Collision and Conflict share a counter"
        );
        assert_eq!(summary.worktrees, 1, "Worktree");
        assert_eq!(summary.unparsable, 1, "Unparsable");
        assert_eq!(summary.failed, 1, "Failed");
        assert_eq!(summary.root, 1, "Root");
    }

    #[test]
    fn test_color_enabled_only_for_text_on_a_terminal() {
        assert!(color_enabled(Format::Text, true));
        assert!(!color_enabled(Format::Text, false));
        assert!(!color_enabled(Format::Tsv, true));
        assert!(!color_enabled(Format::Tsv, false));
    }

    #[test]
    fn test_compare_metrics_weighs_all_uncommitted_work() {
        let a_path = Path::new("/a");
        let b_path = Path::new("/b");

        // dirty + stashes: 2 vs 3, so b is stronger even though a has the
        // larger product.
        let a = Metrics {
            dirty: 1,
            stashes: 1,
            ..Default::default()
        };
        let b = Metrics {
            dirty: 3,
            ..Default::default()
        };
        assert_eq!(compare_metrics(&a, &b, a_path, b_path), Ordering::Less);

        // Equal sums fall through to the stash count, which a wins.
        let a = Metrics {
            stashes: 1,
            ..Default::default()
        };
        let b = Metrics {
            dirty: 1,
            ..Default::default()
        };
        assert_eq!(compare_metrics(&a, &b, a_path, b_path), Ordering::Greater);

        // The sum is computed on both sides, so a stash-heavy checkout still
        // loses to a stash-heavier one.
        let a = Metrics {
            stashes: 1,
            ..Default::default()
        };
        let b = Metrics {
            stashes: 2,
            ..Default::default()
        };
        assert_eq!(compare_metrics(&a, &b, a_path, b_path), Ordering::Less);
    }

    #[test]
    fn test_path_penalized_detects_backup_names() {
        assert!(path_penalized(Path::new("/projects/github/org/repo-copy")));
        assert!(path_penalized(Path::new("/projects/github/org/repo.bak")));
        assert!(!path_penalized(Path::new("/projects/github/org/repo")));
    }

    #[test]
    fn test_paths_equal_resolves_the_same_directory() {
        let root = unique_root("paths_equal");
        fs::create_dir_all(root.join("nested")).expect("create nested");

        assert!(paths_equal(&root, &root));
        assert!(paths_equal(&root, &root.join("nested").join("..")));
        assert!(!paths_equal(&root, &root.join("missing")));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_create_parent_dirs_accepts_a_bare_file_name() {
        // A relative report name has an empty parent, which create_dir_all
        // rejects; it must be skipped rather than treated as a directory.
        assert!(create_parent_dirs(Path::new("plan.json")).is_ok());

        let root = unique_root("parent_dirs");
        let nested = root.join("reports").join("nested").join("plan.json");
        assert!(create_parent_dirs(&nested).is_ok());
        assert!(root.join("reports").join("nested").is_dir());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_unique_slug_skips_every_used_suffix() {
        let mut used = vec!["repo".to_string(), "repo-2".to_string()];

        assert_eq!(unique_slug("repo", &mut used), "repo-3");

        // A free base is used as-is even when a suffixed sibling is taken.
        let mut taken_suffix = vec!["fresh-2".to_string()];
        assert_eq!(unique_slug("fresh", &mut taken_suffix), "fresh");
        assert_eq!(unique_slug("repo", &mut used), "repo-4");
        assert_eq!(used, vec!["repo", "repo-2", "repo-3", "repo-4"]);
    }

    #[test]
    fn test_find_repos_skips_the_archive() {
        let root = unique_root("find_repos_archive");
        fs::create_dir_all(root.join("old").join("repo").join(".git")).expect("create repo");
        fs::create_dir_all(
            root.join(".migration-archive")
                .join("2026-01-01")
                .join("repo")
                .join(".git"),
        )
        .expect("create archived repo");

        let found = find_repos(&root, true).expect("find_repos");

        assert_eq!(found, vec![root.join("old").join("repo")]);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_target_is_taken_by_a_dangling_symlink() {
        // Only Unix can create a dangling symlink without extra privileges.
        #[cfg(unix)]
        {
            let root = unique_root("broken_symlink");
            let link = root.join("github");
            std::os::unix::fs::symlink(root.join("missing"), &link).expect("create symlink");

            assert!(super::target_is_taken(&link));

            let _ = fs::remove_dir_all(&root);
        }
    }

    #[test]
    fn test_markdown_row_escapes_pipes_and_newlines() {
        let entry = Entry {
            status: Status::Move,
            current: PathBuf::from("/projects/a|b"),
            origin: Some("https://example.com/org/repo.git".to_string()),
            target: Some(PathBuf::from("/projects/target")),
            detail: Some("line one\nline two".to_string()),
        };

        let row = markdown_row(&entry);

        assert!(row.starts_with("| move |"), "unexpected row: {row}");
        assert!(row.contains("a\\|b"), "pipe must be escaped: {row}");
        assert!(row.contains("line one<br>line two"), "newline: {row}");
        assert!(row.contains("/projects/target"), "target: {row}");
    }

    #[test]
    fn test_json_string_escapes_control_characters_only() {
        assert_eq!(
            json_string("a b"),
            "\"a b\"",
            "a space is not a control char"
        );
        assert_eq!(json_string("a\u{1}b"), "\"a\\u0001b\"");
        assert_eq!(json_string("say \"hi\""), "\"say \\\"hi\\\"\"");
        assert_eq!(json_string("back\\slash"), "\"back\\\\slash\"");
        assert_eq!(json_string("tab\there"), "\"tab\\there\"");
    }

    #[test]
    fn test_print_summary_omits_zero_count_lines() {
        let summary = Summary::default();
        let mut out: Vec<u8> = Vec::new();

        print_summary(&summary, false, &mut out).expect("print summary");
        let text = String::from_utf8(out).expect("utf8");

        assert!(!text.contains("Consolidated:"), "{text}");
        assert!(!text.contains("Consolidation planned:"), "{text}");
        assert!(!text.contains("Failed:"), "{text}");
    }

    #[test]
    fn test_print_summary_shows_nonzero_lines() {
        let summary = Summary {
            consolidated: 2,
            consolidate_planned: 3,
            failed: 4,
            ..Default::default()
        };
        let mut out: Vec<u8> = Vec::new();

        print_summary(&summary, true, &mut out).expect("print summary");
        let text = String::from_utf8(out).expect("utf8");

        assert!(text.contains("Consolidated: 2"), "{text}");
        assert!(text.contains("Consolidation planned: 3"), "{text}");
        assert!(text.contains("Failed: 4"), "{text}");
    }

    #[test]
    fn test_markdown_summary_omits_zero_count_lines() {
        let summary = Summary::default();
        let mut out: Vec<u8> = Vec::new();

        write_markdown_summary(&mut out, &summary, false).expect("markdown summary");
        let text = String::from_utf8(out).expect("utf8");

        assert!(!text.contains("**Consolidated:**"), "{text}");
        assert!(!text.contains("**Consolidation planned:**"), "{text}");
        assert!(!text.contains("**Failed:**"), "{text}");
    }

    #[test]
    fn test_markdown_summary_shows_nonzero_lines() {
        let summary = Summary {
            consolidated: 2,
            consolidate_planned: 3,
            failed: 4,
            ..Default::default()
        };
        let mut out: Vec<u8> = Vec::new();

        write_markdown_summary(&mut out, &summary, true).expect("markdown summary");
        let text = String::from_utf8(out).expect("utf8");

        assert!(text.contains("**Consolidated:** 2"), "{text}");
        assert!(text.contains("**Consolidation planned:** 3"), "{text}");
        assert!(text.contains("**Failed:** 4"), "{text}");
    }

    fn duplicate_options(root: &Path) -> Options {
        Options {
            root: root.to_path_buf(),
            apply: false,
            include_nested: false,
            force: false,
            full_host: false,
            excludes: Vec::new(),
            keeps: Vec::new(),
            duplicates: DuplicateMode::Report,
            archive_root: root.join(".migration-archive"),
            format: Format::Text,
            report: None,
            report_format: ReportFormat::Csv,
        }
    }

    fn candidate(path: &str, key: &str, target: &str) -> Candidate {
        Candidate {
            path: PathBuf::from(path),
            origin: Some(format!("https://{key}")),
            target: Some(PathBuf::from(target)),
            remote_key: Some(key.to_string()),
            status: None,
        }
    }

    #[test]
    fn test_analyze_duplicates_groups_by_remote_key() {
        let root = unique_root("analyze_groups");
        let candidates = vec![
            candidate("/a", "github.com/org/repo", "/target/repo"),
            candidate("/b", "github.com/org/repo", "/target/repo"),
            candidate("/c", "gitlab.com/org/repo", "/target/repo"),
        ];
        let mut err: Vec<u8> = Vec::new();

        let plan =
            analyze_duplicates(&candidates, &duplicate_options(&root), &mut err).expect("analyze");

        assert_eq!(plan.duplicates.len(), 1, "one duplicate, not a merged key");
        assert!(
            plan.collisions.contains_key(&2),
            "the different remote is a collision"
        );
        assert!(
            !plan.duplicates.contains_key(&2),
            "a checkout with another remote must not join the duplicate group"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_analyze_duplicates_prefers_the_checkout_already_in_place() {
        let root = unique_root("analyze_in_place");
        let candidates = vec![
            candidate("/target/repo", "github.com/org/repo", "/target/repo"),
            candidate("/elsewhere/repo", "github.com/org/repo", "/target/repo"),
        ];
        let mut err: Vec<u8> = Vec::new();

        let plan =
            analyze_duplicates(&candidates, &duplicate_options(&root), &mut err).expect("analyze");

        assert!(
            plan.keepers.contains_key(&0),
            "the checkout at its own target is the keeper: {:?}",
            plan.keepers
        );
        assert!(
            plan.duplicates.contains_key(&1),
            "the other checkout is the duplicate"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_analyze_duplicates_skips_groups_with_one_checkout_per_remote() {
        let root = unique_root("analyze_collision_only");
        let candidates = vec![
            candidate("/a", "github.com/org/repo", "/target/repo"),
            candidate("/b", "gitlab.com/org/repo", "/target/repo"),
        ];
        let mut err: Vec<u8> = Vec::new();

        let plan =
            analyze_duplicates(&candidates, &duplicate_options(&root), &mut err).expect("analyze");

        assert!(plan.duplicates.is_empty(), "no duplicates expected");
        assert!(
            plan.keepers.is_empty(),
            "a collision group has no keeper: {:?}",
            plan.keepers
        );
        assert!(plan.collisions.contains_key(&1), "second remote collides");

        let _ = fs::remove_dir_all(&root);
    }
}
