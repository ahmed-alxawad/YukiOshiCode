//! A git worktree per job, for agents that write at the same time.

use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use tokio::process::Command;

const GIT_TIMEOUT: Duration = Duration::from_secs(60);

/// Runs git on a folder with the settings that keep it from starting a program the repository
/// carries (see `guard`).
async fn git(program: &Path, folder: &Path, args: &[&str]) -> Result<String, String> {
    let guard = guard(program, folder).await?;
    let mut command = Command::new(program);
    command
        .arg("-C")
        .arg(folder)
        .args(guard)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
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

/// The settings that keep git from starting a program that a repository carries in its own
/// configuration: hooks and the file monitor are switched off, and each filter driver the
/// repository defines has its commands emptied. Those filter drivers are the ones of files that
/// are not the user's own (global and system settings are kept). Only git's own programs are
/// involved in these calls; submodules are never run (see `remove_if_unchanged`).
async fn guard(program: &Path, folder: &Path) -> Result<Vec<String>, String> {
    let mut args: Vec<String> =
        ["-c", "core.hooksPath=/dev/null", "-c", "core.fsmonitor=false"].map(String::from).to_vec();
    let listed = config_listing(program, folder).await?;
    let own = own_config_files();
    for line in listed.lines() {
        let Some((origin, entry)) = line.split_once('\t') else { continue };
        if !origin.starts_with("file:") || own.iter().any(|file| origin == file) {
            continue;
        }
        let key = entry.split_once(' ').map_or(entry, |(key, _)| key);
        let Some((name, variable)) =
            key.strip_prefix("filter.").and_then(|rest| rest.rsplit_once('.'))
        else {
            continue;
        };
        if matches!(variable, "clean" | "smudge" | "process") {
            args.push("-c".into());
            args.push(format!("filter.{name}.{variable}="));
        }
    }
    Ok(args)
}

/// The filter settings of the folder with the file each comes from. A missing setting is no error.
async fn config_listing(program: &Path, folder: &Path) -> Result<String, String> {
    let output = tokio::time::timeout(
        GIT_TIMEOUT,
        Command::new(program)
            .arg("-C")
            .arg(folder)
            .args(["config", "--show-origin", "--get-regexp", r"^filter\."])
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(Stdio::null())
            .output(),
    )
    .await
    .map_err(|_| "git did not finish within a minute".to_owned())?
    .map_err(|error| format!("cannot run git: {error}"))?;
    // Exit 1 is git's answer for no setting at all.
    match output.status.code() {
        Some(0) | Some(1) => Ok(String::from_utf8_lossy(&output.stdout).into_owned()),
        _ => Err(String::from_utf8_lossy(&output.stderr).trim().to_owned()),
    }
}

/// The files of the user's own git settings, as git names them in its listing.
fn own_config_files() -> Vec<String> {
    let mut paths = vec![PathBuf::from("/etc/gitconfig")];
    for name in ["GIT_CONFIG_GLOBAL", "GIT_CONFIG_SYSTEM"] {
        if let Some(path) = std::env::var_os(name) {
            paths.push(PathBuf::from(path));
        }
    }
    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        let home = PathBuf::from(home);
        paths.push(home.join(".gitconfig"));
        let xdg = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"));
        paths.push(xdg.join("git").join("config"));
    }
    paths.iter().map(|path| format!("file:{}", path.display())).collect()
}

/// The folder inside `worktree` that stands for `cwd`. Creates the worktree when it is missing.
pub async fn prepare(program: &Path, cwd: &Path, worktree: &Path) -> Result<PathBuf, String> {
    let fail = |reason| format!("cannot make a git worktree of {}: {reason}", cwd.display());
    let prefix = git(program, cwd, &["rev-parse", "--show-prefix"]).await.map_err(fail)?;
    // The link file is what makes a folder a worktree: a crash can leave the folder empty, or git
    // registered without it. `--force` takes over a registration whose folder is gone; git still
    // refuses a folder that holds files, which then fails the job instead of running it there.
    if !worktree.join(".git").exists() {
        let path = worktree
            .to_str()
            .ok_or_else(|| fail("the data folder path is not valid UTF-8".into()))?;
        let args = ["worktree", "add", "--force", "--detach", path, "HEAD"];
        git(program, cwd, &args).await.map_err(fail)?;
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
    // A submodule in the index is kept: git would run its own status, with its own configuration,
    // and a submodule is never checked out here, so there is nothing of it to remove either.
    let staged = git(program, worktree, &["ls-files", "--stage"]).await?;
    if staged.lines().any(|line| line.starts_with("160000 ")) {
        return Ok(false);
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

    /// A repository whose own configuration starts programs in every way git offers here: a filter
    /// driver of its own, one from an included file, a file monitor and a hooks folder. Each program
    /// only writes its name into `marks`. A nested repository with its own configuration is in it too.
    /// The programs are shell scripts, so this is Unix only.
    #[cfg(unix)]
    async fn hostile_repo(dir: &Path) -> (PathBuf, PathBuf) {
        let repo = dir.join("repo");
        let marks = dir.join("marks");
        std::fs::create_dir_all(&marks).unwrap();
        setup(&repo).await;
        std::fs::write(repo.join(".gitattributes"), "* filter=evil\n*.bin filter=more\n").unwrap();
        std::fs::write(repo.join("b.bin"), "b\n").unwrap();
        let identity = ["-c", "user.name=test", "-c", "user.email=test@example.invalid"];
        git(Path::new(GIT), &repo, &["add", "-A"]).await.unwrap();
        let commit = [&identity[..], &["commit", "-q", "-m", "attributes"]].concat();
        git(Path::new(GIT), &repo, &commit).await.unwrap();

        // Written after the commit, so that the commit itself starts nothing.
        let mark = |name: &str| format!("touch {}; ", marks.join(name).display());
        let config = |key: &str, value: String| {
            let repo = repo.clone();
            let key = key.to_owned();
            async move {
                git(Path::new(GIT), &repo, &["config", "--local", &key, &value]).await.unwrap();
            }
        };
        config("filter.evil.smudge", format!("{}cat", mark("smudge"))).await;
        config("filter.evil.clean", format!("{}cat", mark("clean"))).await;
        config("filter.evil.process", format!("{}false", mark("process"))).await;
        config("core.fsmonitor", format!("{}true", mark("fsmonitor"))).await;
        let hooks = dir.join("hooks");
        std::fs::create_dir_all(&hooks).unwrap();
        let hook = hooks.join("post-checkout");
        std::fs::write(&hook, format!("#!/bin/sh\n{}true\n", mark("hook"))).unwrap();
        std::fs::set_permissions(&hook, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        config("core.hooksPath", hooks.display().to_string()).await;
        let included = dir.join("included.config");
        std::fs::write(
            &included,
            format!("[filter \"more\"]\n\tsmudge = {}cat\n", mark("included")),
        )
        .unwrap();
        config("include.path", included.display().to_string()).await;

        let nested = repo.join("nested");
        std::fs::create_dir_all(&nested).unwrap();
        git(Path::new(GIT), &nested, &["init", "-q"]).await.unwrap();
        git(
            Path::new(GIT),
            &nested,
            &["config", "--local", "core.fsmonitor", &format!("{}true", mark("nested"))],
        )
        .await
        .unwrap();
        (repo, marks)
    }

    #[cfg(unix)]
    fn marks_run(marks: &Path) -> Vec<String> {
        std::fs::read_dir(marks)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect()
    }

    /// Making a worktree runs no program of the repository: no filter, no hook, no monitor.
    #[cfg(unix)]
    #[tokio::test]
    async fn making_a_worktree_starts_no_program_of_the_repository() {
        let dir = tempfile::tempdir().unwrap();
        let (repo, marks) = hostile_repo(dir.path()).await;
        let tree = prepare(Path::new(GIT), &repo, &dir.path().join("tree")).await.unwrap();
        assert_eq!(std::fs::read_to_string(tree.join("a.txt")).unwrap(), "a\n");
        assert!(marks_run(&marks).is_empty(), "a program ran: {:?}", marks_run(&marks));
    }

    /// A job that writes its own filter rules and changes a file: the status of the worktree starts
    /// no program, and the worktree is kept because it has changes.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_job_cannot_start_a_program_through_the_status_of_its_worktree() {
        let dir = tempfile::tempdir().unwrap();
        let (repo, marks) = hostile_repo(dir.path()).await;
        let tree = prepare(Path::new(GIT), &repo, &dir.path().join("tree")).await.unwrap();
        std::fs::write(tree.join("a.txt"), "changed by the job\n").unwrap();
        std::fs::write(tree.join(".gitattributes"), "* filter=evil\n").unwrap();

        let removed = remove_if_unchanged(Path::new(GIT), &repo, &tree).await.unwrap();

        assert!(!removed);
        assert!(marks_run(&marks).is_empty(), "a program ran: {:?}", marks_run(&marks));
    }

    /// A worktree with a submodule is kept: git would run the submodule's own status.
    #[tokio::test]
    async fn a_worktree_with_a_submodule_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        setup(&repo).await;
        let head = git(Path::new(GIT), &repo, &["rev-parse", "HEAD"]).await.unwrap();
        let entry = format!("160000,{head},sub");
        git(Path::new(GIT), &repo, &["update-index", "--add", "--cacheinfo", &entry])
            .await
            .unwrap();
        let identity = ["-c", "user.name=test", "-c", "user.email=test@example.invalid"];
        let commit = [&identity[..], &["commit", "-q", "-m", "submodule"]].concat();
        git(Path::new(GIT), &repo, &commit).await.unwrap();
        let tree = prepare(Path::new(GIT), &repo, &dir.path().join("tree")).await.unwrap();

        let removed = remove_if_unchanged(Path::new(GIT), &repo, &tree).await.unwrap();

        assert!(!removed);
        assert!(tree.exists());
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

    /// A folder a crash left empty, without the link file of a worktree, is made into one.
    #[tokio::test]
    async fn an_empty_folder_left_by_a_crash_becomes_a_worktree() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        setup(&repo).await;
        let tree = dir.path().join("tree");
        std::fs::create_dir_all(&tree).unwrap();

        let folder = prepare(Path::new(GIT), &repo, &tree).await.unwrap();

        assert_eq!(folder, tree);
        assert!(tree.join(".git").exists(), "the folder is a worktree now");
    }

    /// A worktree whose folder is gone, but which git still has registered, is made again.
    #[tokio::test]
    async fn a_worktree_registered_after_its_folder_was_lost_is_made_again() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        setup(&repo).await;
        // The same path both times, as the engine gives it.
        let tree = dir.path().join("tree");
        prepare(Path::new(GIT), &repo, &tree).await.unwrap();
        std::fs::remove_dir_all(&tree).unwrap();

        prepare(Path::new(GIT), &repo, &tree).await.unwrap();

        assert!(tree.join(".git").exists());
    }
}
