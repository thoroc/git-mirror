mod consolidate;
mod fs;
mod git;
mod migrate;
mod util;

use clap::{Args, Parser, Subcommand};
use dialoguer::Confirm;
use owo_colors::OwoColorize;
use std::env;
use std::ffi::OsString;
use std::path::Path;
use std::process;

#[derive(Parser)]
#[command(author, version, about, long_about = None)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Clone (or update) a repository into the projects tree
    Clone(CloneArgs),
    /// Move existing repositories into the projects tree based on their origin remote
    Migrate(MigrateArgs),
}

#[derive(Args)]
struct CloneArgs {
    /// Git repository URL
    repo: String,

    /// Root directory where projects are stored
    #[arg(short, long, default_value_t = String::from("~/Projects"))]
    root: String,

    /// Print a shell-friendly cd command instead of executing
    #[arg(long)]
    print_cd: bool,

    /// Dry run: show commands without executing
    #[arg(long)]
    dry_run: bool,

    /// Open the repo in VS Code after cloning or when it exists
    #[arg(long)]
    open_vs_code: bool,

    /// Do not open the repo in VS Code
    #[arg(long)]
    no_open_vs_code: bool,

    /// Disable interactive prompts (useful in CI)
    #[arg(long)]
    no_prompt: bool,

    /// Use full host domain in local path (e.g. `github.com` instead of `github`)
    #[arg(long)]
    full_host: bool,
}

#[derive(Args)]
struct MigrateArgs {
    /// Root directory where projects are stored
    #[arg(short, long, default_value_t = String::from("~/Projects"))]
    root: String,

    /// Perform the moves (default is a dry run)
    #[arg(long)]
    apply: bool,

    /// Output format: text or tsv
    #[arg(long, value_enum, default_value_t = migrate::Format::Text)]
    format: migrate::Format,

    /// Write a report to this file in addition to console output
    #[arg(long, value_name = "FILE")]
    report: Option<String>,

    /// Report format (default: inferred from FILE extension, else csv)
    #[arg(long, value_enum, requires = "report")]
    report_format: Option<migrate::ReportFormat>,

    /// Also scan inside repositories for nested repositories (including vendored clones)
    #[arg(long)]
    include_nested: bool,

    /// Move repos that have linked worktrees (those worktrees will break)
    #[arg(long)]
    force: bool,

    /// Skip repositories at or under this path prefix (repeatable)
    #[arg(long = "exclude", value_name = "PREFIX")]
    exclude: Vec<String>,

    /// Force the keeper checkout for a duplicate group (repeatable)
    #[arg(long = "keep", value_name = "PATH")]
    keep: Vec<String>,

    /// Duplicate handling: report only, or consolidate unique work into the keeper
    #[arg(long, value_enum, default_value_t = migrate::DuplicateMode::Report)]
    duplicates: migrate::DuplicateMode,

    /// Directory for consolidated sources and patches (default: <root>/.migration-archive)
    #[arg(long, value_name = "DIR")]
    archive_dir: Option<String>,

    /// Use full host domain in the target path (e.g. `github.com` instead of `github`)
    #[arg(long)]
    full_host: bool,
}

/// Keep the historical `git-mirror <repo>` invocation working by treating it
/// as `git-mirror clone <repo>`. Explicit subcommands and help/version flags
/// are left untouched.
fn normalize_args<I, T>(args: I) -> Vec<OsString>
where
    I: IntoIterator<Item = T>,
    T: Into<OsString>,
{
    let mut args: Vec<OsString> = args.into_iter().map(Into::into).collect();

    if args.len() >= 2 {
        let first = args[1].to_string_lossy();
        let known = matches!(
            first.as_ref(),
            "clone" | "migrate" | "-h" | "--help" | "-V" | "--version"
        );
        if !known {
            args.insert(1, OsString::from("clone"));
        }
    }

    args
}

/// Build a shell-safe `cd` command for `path`.
///
/// The result is uncoloured on purpose: it is printed for command substitution
/// and `eval`, where ANSI escapes would corrupt the path.
fn cd_command(path: &Path) -> String {
    #[cfg(windows)]
    {
        windows_cd_command(path)
    }
    #[cfg(not(windows))]
    {
        posix_cd_command(path)
    }
}

/// Windows paths use `\` as the separator, and neither `cmd.exe` nor PowerShell
/// treats it as an escape inside double quotes.
#[allow(dead_code)] // Used by Windows and exercised by tests on every platform.
fn windows_cd_command(path: &Path) -> String {
    format!("cd \"{}\"", path.display())
}

/// Escape the characters a POSIX shell would otherwise interpret inside the
/// double-quoted `cd` argument.
#[allow(dead_code)] // Used on POSIX and exercised by tests on every platform.
fn posix_cd_command(path: &Path) -> String {
    let mut escaped = String::with_capacity(path.as_os_str().len() + 8);

    for character in path.display().to_string().chars() {
        match character {
            '\\' | '"' | '$' | '`' => {
                escaped.push('\\');
                escaped.push(character);
            }
            other => escaped.push(other),
        }
    }

    format!("cd \"{escaped}\"")
}

fn main() {
    let cli = Cli::parse_from(normalize_args(env::args_os()));

    match cli.command {
        Command::Clone(args) => run_clone(args),
        Command::Migrate(args) => run_migrate(args),
    }
}

fn run_migrate(args: MigrateArgs) {
    let root = match fs::expand_root(&args.root) {
        Ok(root) => root,
        Err(error) => {
            eprintln!("Error resolving projects root: {error}");
            process::exit(2);
        }
    };

    if !root.is_dir() {
        eprintln!("error: projects root not found: {}", root.display());
        process::exit(2);
    }

    let mut excludes = Vec::with_capacity(args.exclude.len());
    for prefix in &args.exclude {
        match fs::expand_root(prefix) {
            Ok(path) => excludes.push(path),
            Err(error) => {
                eprintln!("Error resolving exclude prefix {prefix}: {error}");
                process::exit(2);
            }
        }
    }

    let report = match args.report {
        Some(path) => match fs::expand_root(&path) {
            Ok(path) => Some(path),
            Err(error) => {
                eprintln!("Error resolving report path {path}: {error}");
                process::exit(2);
            }
        },
        None => None,
    };

    let report_format = args.report_format.unwrap_or_else(|| {
        report
            .as_deref()
            .map(migrate::ReportFormat::from_path)
            .unwrap_or(migrate::ReportFormat::Csv)
    });

    let mut keeps = Vec::with_capacity(args.keep.len());
    for path in &args.keep {
        match fs::expand_root(path) {
            Ok(path) => keeps.push(path),
            Err(error) => {
                eprintln!("Error resolving keep path {path}: {error}");
                process::exit(2);
            }
        }
    }

    let archive_root = match args.archive_dir {
        Some(path) => match fs::expand_root(&path) {
            Ok(path) => path,
            Err(error) => {
                eprintln!("Error resolving archive directory {path}: {error}");
                process::exit(2);
            }
        },
        None => root.join(".migration-archive"),
    };

    let options = migrate::Options {
        root,
        apply: args.apply,
        include_nested: args.include_nested,
        force: args.force,
        full_host: args.full_host,
        excludes,
        keeps,
        duplicates: args.duplicates,
        archive_root,
        format: args.format,
        report,
        report_format,
    };

    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    let stderr = std::io::stderr();
    let mut err = stderr.lock();

    match migrate::run(&options, &mut out, &mut err) {
        Ok(summary) => process::exit(if summary.failed > 0 { 1 } else { 0 }),
        Err(error) => {
            eprintln!("Error: {error:#}");
            process::exit(1);
        }
    }
}

fn run_clone(args: CloneArgs) {
    let local = match fs::build_local_repo_path(&args.root, &args.repo, args.full_host) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{}", format!("Error building local path: {}", e).red());
            process::exit(1);
        }
    };

    // If the user only wants the cd command, print it and exit early. The output
    // is meant for `eval "$(git-mirror ... --print-cd)"`, so it must be
    // uncoloured: ANSI escapes would become part of the path.
    if args.print_cd {
        println!("{}", cd_command(&local));
        return;
    }

    // Decide whether to open VS Code: explicit flags take precedence,
    // otherwise prompt the user. If running in CI or `--no-prompt` is set, do not prompt.
    let is_ci = env::var("CI").is_ok();
    let decide_open = |default: bool| -> bool {
        // Always open if explicitly requested
        if args.open_vs_code {
            return true;
        }

        // Never open if explicitly disabled
        if args.no_open_vs_code {
            return false;
        }

        // Never open in CI environments
        if is_ci {
            return false;
        }

        // Use default without prompting if --no-prompt is set
        if args.no_prompt {
            return default;
        }

        // Otherwise, prompt the user
        Confirm::new()
            .with_prompt("Open the repository in VS Code?")
            .default(default)
            .interact()
            .unwrap_or(default)
    };

    // If the repo already exists locally, fetch updates
    if git::repo_exists(&local) {
        if args.dry_run {
            println!(
                "{}",
                format!("> Dry run: Fetching repository: {}", local.display()).yellow()
            );
        } else {
            if let Err(e) = git::fetch_repo(&local, args.dry_run) {
                eprintln!("{}", format!("Error fetching repo: {}", e).red());
                process::exit(1);
            }
            println!(
                "{}",
                format!("Fetched repository at {}", local.display()).green()
            );
        }

        let open = decide_open(true);
        if open {
            if let Err(e) = git::open_in_vscode(&local, args.dry_run) {
                eprintln!(
                    "{}",
                    format!("Warning: failed to open VS Code: {}", e).yellow()
                );
            }
        }

        println!(
            "{}",
            format!(
                "To move to the project's directory, please run: \"cd {}\"",
                local.display()
            )
            .cyan()
        );
        return;
    }

    // Repo doesn't exist: clone it
    if let Err(e) = git::clone_repo(&args.repo, &local, args.dry_run) {
        eprintln!("{}", format!("Error cloning repo: {}", e).red());
        process::exit(1);
    } else {
        println!(
            "{}",
            format!("Repository cloned to {}", local.display()).green()
        );
    }

    let open = decide_open(true);
    if open {
        if let Err(e) = git::open_in_vscode(&local, args.dry_run) {
            eprintln!(
                "{}",
                format!("Warning: failed to open VS Code: {}", e).yellow()
            );
        }
    }

    println!(
        "{}",
        format!(
            "To move to the project's directory, please run: \"cd {}\"",
            local.display()
        )
        .cyan()
    );

    // Emit the path as the last line for scripts and shell wrappers.
    println!("{}", local.display());
}

#[cfg(test)]
mod tests {
    use super::{cd_command, normalize_args, posix_cd_command, windows_cd_command};
    use std::ffi::OsString;
    use std::path::Path;
    fn args(values: &[&str]) -> Vec<String> {
        normalize_args(values.iter().map(|v| OsString::from(*v)))
            .into_iter()
            .map(|v| v.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn test_bare_repo_becomes_clone() {
        assert_eq!(
            args(&["git-mirror", "git@github.com:owner/repo.git"]),
            vec!["git-mirror", "clone", "git@github.com:owner/repo.git"]
        );
    }

    #[test]
    fn test_flags_before_repo_become_clone() {
        assert_eq!(
            args(&["git-mirror", "--root", "/tmp", "git@github.com:o/r.git"]),
            vec![
                "git-mirror",
                "clone",
                "--root",
                "/tmp",
                "git@github.com:o/r.git"
            ]
        );
    }

    #[test]
    fn test_explicit_clone_is_untouched() {
        assert_eq!(
            args(&["git-mirror", "clone", "git@github.com:o/r.git"]),
            vec!["git-mirror", "clone", "git@github.com:o/r.git"]
        );
    }

    #[test]
    fn test_migrate_is_untouched() {
        assert_eq!(
            args(&["git-mirror", "migrate", "--apply"]),
            vec!["git-mirror", "migrate", "--apply"]
        );
    }

    #[test]
    fn test_help_and_version_are_untouched() {
        assert_eq!(
            args(&["git-mirror", "--help"]),
            vec!["git-mirror", "--help"]
        );
        assert_eq!(args(&["git-mirror", "-V"]), vec!["git-mirror", "-V"]);
    }

    #[test]
    fn test_no_args_is_untouched() {
        assert_eq!(args(&["git-mirror"]), vec!["git-mirror"]);
    }

    #[test]
    fn test_migrate_report_args() {
        use super::{Cli, Command};
        use clap::Parser;

        let cli = Cli::parse_from([
            "git-mirror",
            "migrate",
            "--report",
            "plan.json",
            "--report-format",
            "json",
        ]);

        match cli.command {
            Command::Migrate(migrate_args) => {
                assert_eq!(migrate_args.report.as_deref(), Some("plan.json"));
                assert_eq!(
                    migrate_args.report_format,
                    Some(super::migrate::ReportFormat::Json)
                );
            }
            Command::Clone(_) => panic!("expected migrate"),
        }
    }

    #[test]
    fn test_report_format_can_be_inferred() {
        use super::{Cli, Command};
        use clap::Parser;

        let cli = Cli::parse_from(["git-mirror", "migrate", "--report", "plan.csv"]);

        match cli.command {
            Command::Migrate(migrate_args) => {
                assert_eq!(migrate_args.report.as_deref(), Some("plan.csv"));
                assert_eq!(migrate_args.report_format, None);
            }
            Command::Clone(_) => panic!("expected migrate"),
        }
    }

    #[test]
    fn test_migrate_duplicate_mode_args() {
        use super::{Cli, Command};
        use clap::Parser;

        let cli = Cli::parse_from([
            "git-mirror",
            "migrate",
            "--duplicates",
            "consolidate",
            "--archive-dir",
            "/tmp/migration-archive",
        ]);

        match cli.command {
            Command::Migrate(migrate_args) => {
                assert_eq!(
                    migrate_args.duplicates,
                    super::migrate::DuplicateMode::Consolidate
                );
                assert_eq!(
                    migrate_args.archive_dir.as_deref(),
                    Some("/tmp/migration-archive")
                );
            }
            Command::Clone(_) => panic!("expected migrate"),
        }
    }

    #[test]
    fn test_report_format_requires_report() {
        use super::Cli;
        use clap::Parser;

        let result = Cli::try_parse_from(["git-mirror", "migrate", "--report-format", "json"]);
        assert!(result.is_err());
    }

    #[test]
    fn test_cd_command_is_uncoloured() {
        let line = cd_command(Path::new("/tmp/a b/repo"));
        assert_eq!(line, "cd \"/tmp/a b/repo\"");
        assert!(!line.contains('\x1b'));
    }

    #[test]
    fn test_posix_cd_command_escapes_shell_metacharacters() {
        assert_eq!(
            posix_cd_command(Path::new("/tmp/a\"b/$HOME/`cmd`/back\\slash")),
            "cd \"/tmp/a\\\"b/\\$HOME/\\`cmd\\`/back\\\\slash\""
        );
    }

    #[test]
    fn test_windows_cd_command_preserves_separators() {
        assert_eq!(
            windows_cd_command(Path::new(r"C:\Users\me\repo")),
            "cd \"C:\\Users\\me\\repo\""
        );
    }

    #[test]
    #[cfg(not(windows))]
    fn test_cd_command_uses_posix_escaping() {
        assert_eq!(
            cd_command(Path::new("/tmp/a\"b/$HOME/`cmd`/back\\slash")),
            posix_cd_command(Path::new("/tmp/a\"b/$HOME/`cmd`/back\\slash"))
        );
    }

    #[test]
    #[cfg(windows)]
    fn test_cd_command_uses_windows_escaping() {
        assert_eq!(
            cd_command(Path::new(r"C:\Users\me\repo")),
            windows_cd_command(Path::new(r"C:\Users\me\repo"))
        );
    }
}
