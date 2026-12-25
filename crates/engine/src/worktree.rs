//! A git worktree per job, for agents that write at the same time.

use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use tokio::process::Command;

const GIT_TIMEOUT: Duration = Duration::from_secs(60);

/// Runs git without the parts of a repository's own configuration that start programs.
async fn git(program: &Path, folder: &Path, args: &[&str]) -> Result<String, String> {
    let mut command = Command::new(program);
    command
        .arg("-C")
        .arg(folder)
        .args(["-c", "core.hooksPath=/dev/null", "-c", "core.fsmonitor=false"])
        .args(args)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .stdin(Stdio::null())
        .kill_on_drop(true);
    let output = tokio::time::timeout(GIT_TIMEOUT, command.output())
        .await
        .map_err(|_| "git did not finish within a minute".to_owned())?
        .map_err(|error| format!("cannot run git: {error}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned());
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// The folder inside `worktree` that stands for `cwd`. Creates the worktree when it is missing.
pub async fn prepare(program: &Path, cwd: &Path, worktree: &Path) -> Result<PathBuf, String> {
    let fail = |reason| format!("cannot make a git worktree of {}: {reason}", cwd.display());
    let prefix = git(program, cwd, &["rev-parse", "--show-prefix"]).await.map_err(fail)?;
    if !worktree.exists() {
        let path = worktree
            .to_str()
            .ok_or_else(|| fail("the data folder path is not valid UTF-8".into()))?;
        git(program, cwd, &["worktree", "add", "--detach", path, "HEAD"]).await.map_err(fail)?;
    }
    Ok(worktree.join(prefix))
}

/// Removes the worktree unless it holds changes: modified or new files, or commits that no branch
/// has. Returns whether it is gone.
pub async fn remove_if_unchanged(
    program: &Path,
    cwd: &Path,
    worktree: &Path,
) -> Result<bool, String> {
    if !worktree.exists() {
        return Ok(true);
    }
    // Ignored files count too: a fresh worktree has none, so they were made by the job.
    let status = git(program, worktree, &["status", "--porcelain", "--ignored"]).await?;
    let only_here = git(
        program,
        worktree,
        &["rev-list", "--count", "HEAD", "--not", "--branches", "--tags", "--remotes"],
    )
    .await?;
    if !status.is_empty() || only_here != "0" {
        return Ok(false);
    }
    let path = worktree.to_str().ok_or("the worktree path is not UTF-8")?;
    git(program, cwd, &["worktree", "remove", path]).await?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIT: &str = "git";

    async fn setup(repo: &Path) {
        std::fs::create_dir_all(repo).unwrap();
        git(Path::new(GIT), repo, &["init", "-q"]).await.unwrap();
        std::fs::write(repo.join(".gitignore"), "*.log\n").unwrap();
        std::fs::write(repo.join("a.txt"), "a\n").unwrap();
        git(Path::new(GIT), repo, &["add", "-A"]).await.unwrap();
        let identity = ["-c", "user.name=test", "-c", "user.email=test@example.invalid"];
        let commit = [&identity[..], &["commit", "-q", "-m", "init"]].concat();
        git(Path::new(GIT), repo, &commit).await.unwrap();
    }

    #[tokio::test]
    async fn a_worktree_with_an_ignored_file_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        setup(&repo).await;
        let tree = prepare(Path::new(GIT), &repo, &dir.path().join("tree")).await.unwrap();
        std::fs::write(tree.join("build.log"), "output\n").unwrap();

        let removed = remove_if_unchanged(Path::new(GIT), &repo, &tree).await.unwrap();

        assert!(!removed);
        assert!(tree.join("build.log").exists());
    }
}
