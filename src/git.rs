use anyhow::{Context, Result};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use which::which;

/// Resolve (and cache) the git executable once per process.
fn git_binary() -> Result<&'static Path> {
    static GIT: OnceLock<PathBuf> = OnceLock::new();

    if let Some(path) = GIT.get() {
        return Ok(path.as_path());
    }

    let path = which("git").context("git executable not found in PATH")?;
    Ok(GIT.get_or_init(|| path).as_path())
}

/// Run git in `repo` and return the full process output.
pub fn run(repo: &Path, args: &[&str]) -> Result<std::process::Output> {
    let git = git_binary()?;

    Command::new(git)
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .context("failed to run git")
}

/// Run git in `repo` and return its trimmed stdout, or `None` when the command
/// fails (for example an empty repository with no `HEAD`).
pub fn git_stdout(repo: &Path, args: &[&str]) -> Result<Option<String>> {
    let output = run(repo, args)?;

    if !output.status.success() {
        return Ok(None);
    }

    Ok(Some(
        String::from_utf8_lossy(&output.stdout)
            .trim_end()
            .to_string(),
    ))
}

fn clone_repo_with_writer<W: Write>(
    repo: &str,
    local_path: &Path,
    dry_run: bool,
    writer: &mut W,
) -> Result<()> {
    let git = git_binary()?;

    if dry_run {
        writeln!(
            writer,
            "Dry run: git clone {} {}",
            repo,
            local_path.display()
        )?;
        return Ok(());
    }

    let parent = local_path
        .parent()
        .ok_or_else(|| anyhow::anyhow!("Invalid local path"))?;
    fs::create_dir_all(parent).context("failed to create parent directories")?;

    let status = Command::new(git)
        .arg("clone")
        .arg(repo)
        .arg(local_path)
        .status()
        .context("failed to spawn git clone")?;

    if !status.success() {
        anyhow::bail!("git clone failed with status: {}", status);
    }

    writeln!(
        writer,
        "Repository cloned successfully to {}",
        local_path.display()
    )?;
    Ok(())
}

pub fn clone_repo(repo: &str, local_path: &Path, dry_run: bool) -> Result<()> {
    let mut stdout = std::io::stdout();
    clone_repo_with_writer(repo, local_path, dry_run, &mut stdout)
}

/// Return true if the given local path appears to be an existing git repository
pub fn repo_exists(local_path: &Path) -> bool {
    local_path.exists() && local_path.join(".git").is_dir()
}

/// Return the `origin` remote URL for a repository, if one is configured.
pub fn origin_url(repo_path: &Path) -> Result<Option<String>> {
    let git = git_binary()?;

    let output = Command::new(git)
        .arg("-C")
        .arg(repo_path)
        .args(["remote", "get-url", "origin"])
        .output()
        .context("failed to run git remote get-url")?;

    if !output.status.success() {
        return Ok(None);
    }

    let url = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if url.is_empty() {
        Ok(None)
    } else {
        Ok(Some(url))
    }
}

/// Fetch an existing repository using `git -C <path> fetch --all --prune`
pub fn fetch_repo(local_path: &Path, dry_run: bool) -> Result<()> {
    let git = git_binary()?;

    if dry_run {
        println!(
            "Dry run: git -C {} fetch --all --prune",
            local_path.display()
        );
        return Ok(());
    }

    let status = Command::new(git)
        .arg("-C")
        .arg(local_path)
        .arg("fetch")
        .arg("--all")
        .arg("--prune")
        .status()
        .context("failed to spawn git fetch")?;

    if !status.success() {
        anyhow::bail!("git fetch failed with status: {}", status);
    }

    Ok(())
}

/// Open the given local path in VS Code using the `code` command-line tool.
/// If `dry_run` is true, print the command that would be executed instead of running it.
pub fn open_in_vscode(local_path: &Path, dry_run: bool) -> Result<()> {
    let mut stdout = std::io::stdout();
    open_in_vscode_with_writer(local_path, dry_run, &mut stdout)
}

fn open_in_vscode_with_writer<W: Write>(
    local_path: &Path,
    dry_run: bool,
    writer: &mut W,
) -> Result<()> {
    if dry_run {
        writeln!(writer, "Dry run: open VS Code at {}", local_path.display())?;
        return Ok(());
    }

    let code = which("code").context("`code` executable not found in PATH")?;

    let status = Command::new(code)
        .arg(local_path)
        .status()
        .context("failed to spawn code")?;

    if !status.success() {
        anyhow::bail!("`code` failed with status: {}", status);
    }

    writeln!(writer, "Opened VS Code at {}", local_path.display())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        clone_repo_with_writer, fetch_repo, open_in_vscode_with_writer, origin_url, repo_exists,
    };
    use std::env;
    use std::fs;
    use std::path::{Path, PathBuf};
    use tempfile::TempDir;

    /// Writes a `code` stand-in that always fails, so the non-zero exit branch
    /// can be tested without launching a real editor.
    #[cfg(unix)]
    fn failing_code_shim(dir: &Path) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;

        let path = dir.join("code");
        fs::write(&path, "#!/bin/sh\nexit 1\n").expect("write shim");
        let mut permissions = fs::metadata(&path).expect("stat shim").permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&path, permissions).expect("chmod shim");
        path
    }

    #[cfg(windows)]
    fn failing_code_shim(dir: &Path) -> PathBuf {
        let path = dir.join("code.bat");
        fs::write(&path, "@exit /b 1\r\n").expect("write shim");
        path
    }

    fn git(dir: &Path, args: &[&str]) {
        let status = std::process::Command::new("git")
            .current_dir(dir)
            .args(args)
            .status()
            .expect("run git");
        assert!(status.success(), "git {args:?} failed");
    }

    #[test]
    fn test_clone_repo_dry_run_captures_output() {
        let repo = "git@github.com:owner/repo.git";
        let mut tmp = env::temp_dir();
        tmp.push("git_mirror_test_dry_run_capture");

        let mut buf: Vec<u8> = Vec::new();
        let res = clone_repo_with_writer(repo, &tmp, true, &mut buf);
        assert!(res.is_ok());
        let s = String::from_utf8(buf).expect("utf8");
        assert!(s.contains("Dry run: git clone"));
        assert!(s.contains(&tmp.display().to_string()));
    }

    #[test]
    fn test_clone_repo_reports_failure() {
        let tmp = TempDir::new().expect("tempdir");
        let dest = tmp.path().join("dest");
        let mut buf: Vec<u8> = Vec::new();

        let res = clone_repo_with_writer(
            tmp.path().join("missing").to_str().expect("utf8"),
            &dest,
            false,
            &mut buf,
        );

        assert!(res.is_err(), "cloning a missing repository must fail");
        assert!(!dest.exists());
    }

    #[test]
    fn test_repo_exists_false() {
        let mut tmp = env::temp_dir();
        tmp.push("git_mirror_repo_exists_false_unit");
        let _ = fs::remove_dir_all(&tmp);
        assert!(!repo_exists(&tmp));
    }

    #[test]
    fn test_repo_exists_false_for_plain_directory() {
        // The directory exists but holds no `.git`, so AND must not become OR.
        let tmp = TempDir::new().expect("tempdir");
        assert!(!repo_exists(tmp.path()));
    }

    #[test]
    fn test_repo_exists_true() {
        let mut tmp = env::temp_dir();
        tmp.push("git_mirror_repo_exists_true_unit");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join(".git")).expect("create .git");
        assert!(repo_exists(&tmp));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_origin_url_reads_configured_remote() {
        let tmp = TempDir::new().expect("tempdir");
        git(tmp.path(), &["init", "--quiet"]);
        git(
            tmp.path(),
            &[
                "remote",
                "add",
                "origin",
                "https://github.com/owner/repo.git",
            ],
        );

        let url = origin_url(tmp.path()).expect("origin_url");
        assert_eq!(url.as_deref(), Some("https://github.com/owner/repo.git"));
    }

    #[test]
    fn test_origin_url_none_without_remote() {
        let tmp = TempDir::new().expect("tempdir");
        git(tmp.path(), &["init", "--quiet"]);
        assert_eq!(origin_url(tmp.path()).expect("origin_url"), None);
    }

    #[test]
    fn test_fetch_repo_reports_failure() {
        let tmp = TempDir::new().expect("tempdir");
        assert!(
            fetch_repo(tmp.path(), false).is_err(),
            "fetching a directory that is not a repository must fail"
        );
    }

    #[test]
    fn test_open_in_vscode_reports_failure() {
        let tmp = TempDir::new().expect("tempdir");
        let shim_dir = TempDir::new().expect("tempdir");
        failing_code_shim(shim_dir.path());

        let original = env::var_os("PATH");
        let mut paths = vec![shim_dir.path().to_path_buf()];
        if let Some(value) = &original {
            paths.extend(env::split_paths(value));
        }
        env::set_var("PATH", env::join_paths(paths).expect("join PATH"));

        let mut buf: Vec<u8> = Vec::new();
        let res = open_in_vscode_with_writer(tmp.path(), false, &mut buf);

        match &original {
            Some(value) => env::set_var("PATH", value),
            None => env::remove_var("PATH"),
        }

        assert!(res.is_err(), "a failing `code` must surface an error");
        assert!(buf.is_empty());
    }

    #[test]
    fn test_open_in_vscode_dry_run() {
        let mut tmp = env::temp_dir();
        tmp.push("git_mirror_open_vscode_dry_run");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).expect("create tmp");

        let mut buf: Vec<u8> = Vec::new();
        let res = open_in_vscode_with_writer(&tmp, true, &mut buf);
        assert!(res.is_ok());
        let s = String::from_utf8(buf).expect("utf8");
        assert!(s.contains("Dry run: open VS Code"));
        assert!(s.contains(&tmp.display().to_string()));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_fetch_repo_dry_run() {
        let mut tmp = env::temp_dir();
        tmp.push("git_mirror_fetch_repo_dry_run");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).expect("create tmp");

        let res = fetch_repo(&tmp, true);
        assert!(res.is_ok());
        let _ = fs::remove_dir_all(&tmp);
    }
}
