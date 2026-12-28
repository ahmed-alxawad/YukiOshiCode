//! The git worktree of a job.

mod support;

use std::{path::Path, process::Command};

use serde_json::json;
use support::*;
use yukioshi_agent_protocol::*;

fn git(folder: &Path, args: &[&str]) {
    // No user settings: git gets the repository's own folder as HOME and no global config file.
    let status = Command::new("git")
        .arg("-C")
        .arg(folder)
        .env("HOME", folder)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .args(["-c", "user.name=test", "-c", "user.email=test@example.invalid"])
        .args(args)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

fn repository(h: &Harness) -> std::path::PathBuf {
    let repo = h.folder.path().join("repo");
    std::fs::create_dir_all(repo.join("sub")).unwrap();
    std::fs::write(repo.join("sub/file"), "one").unwrap();
    git(&repo, &["init", "-q"]);
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "first"]);
    repo
}

#[tokio::test]
async fn a_worktree_is_removed_only_when_it_holds_no_changes() {
    let mut h = Harness::new().await;
    let repo = repository(&h);
    let spec = json!({"prompt": "x", "cwd": repo.join("sub"), "worktree": true, "agent": "claude"});
    let mut trees = Vec::new();
    for change in [false, true] {
        let (job, mut agent) = h.working(spec.clone()).await;
        let tree = job_tree(&h, &job.id).await;
        assert_eq!(agent.spec.cwd, tree.join("sub/"));
        if change {
            std::fs::write(tree.join("new"), "kept").unwrap();
        }
        h.call("job.stop", json!({"job": job.id})).await.unwrap();
        agent.closed().await;
        trees.push(tree);
    }
    soon(h.engine.shutdown()).await;
    assert!(!trees[0].exists());
    assert!(trees[1].join("new").exists());
}

async fn job_tree(h: &Harness, job: &str) -> std::path::PathBuf {
    h.get(job).await.worktree.unwrap()
}

#[tokio::test]
async fn a_folder_outside_git_fails_with_the_reason() {
    let h = Harness::new().await;
    let mut spec = h.spec("x");
    spec["worktree"] = json!(true);
    let job = h.job("job.start", spec).await;
    h.until(&job.id, JobState::Failed).await;
    assert!(h.get(&job.id).await.error.unwrap().contains("git worktree"));
}
