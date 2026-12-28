//! The agent sessions that each folder had, per agent. They are kept in their own list, not only in
//! the job records, so that the session a folder had last survives the sweep that deletes old jobs.

use std::path::{Path, PathBuf};

use yukioshi_agent_protocol::{AgentKind, SessionMemory};

/// Sessions kept per agent and folder. Each one is a few hundred bytes, and the newest are kept.
pub const KEEP_PER_FOLDER: usize = 50;

/// Sessions kept in all, over every folder and agent. The oldest go first when there are more.
pub const MAX_SESSIONS: usize = 2000;

/// Drops the oldest sessions, by `created`, until there are at most `MAX_SESSIONS`. A session for
/// which `is_protected` is true is never dropped, even when it is the oldest.
pub fn cap(sessions: &mut Vec<SessionMemory>, is_protected: &dyn Fn(&SessionMemory) -> bool) {
    if sessions.len() <= MAX_SESSIONS {
        return;
    }
    let excess = sessions.len() - MAX_SESSIONS;
    let mut droppable: Vec<usize> =
        (0..sessions.len()).filter(|&index| !is_protected(&sessions[index])).collect();
    droppable.sort_by_key(|&index| sessions[index].created);
    let mut doomed: Vec<usize> = droppable.into_iter().take(excess).collect();
    doomed.sort_unstable_by(|a, b| b.cmp(a));
    for index in doomed {
        sessions.remove(index);
    }
}

/// The folder as the job keeps it: symlinks followed, so that two names of one folder match.
pub fn folder_key(folder: &Path) -> PathBuf {
    std::fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf())
}

fn same_folder(entry: &SessionMemory, agent: AgentKind, folder: &Path) -> bool {
    entry.agent == agent && entry.folder == folder
}

/// Remembers a session. The newest job that had it decides its place, and the oldest sessions of
/// the folder make room when there are more than `KEEP_PER_FOLDER`.
/// `remember_protecting` with nothing protected. The engine always protects the running jobs.
#[cfg(test)]
pub fn remember(sessions: &mut Vec<SessionMemory>, entry: SessionMemory) {
    remember_protecting(sessions, entry, &|_| false);
}

/// Remembers a session as `remember` does, but never drops one for which `is_protected` is true:
/// the sessions of running and queued jobs, which a later start may still need.
pub fn remember_protecting(
    sessions: &mut Vec<SessionMemory>,
    entry: SessionMemory,
    is_protected: &dyn Fn(&SessionMemory) -> bool,
) {
    let position = sessions.iter().position(|known| {
        same_folder(known, entry.agent, &entry.folder) && known.session == entry.session
    });
    if let Some(position) = position {
        if sessions[position].created > entry.created {
            return;
        }
        sessions.remove(position);
    }
    let agent = entry.agent;
    let folder = entry.folder.clone();
    let session = entry.session.clone();
    sessions.push(entry);
    let mut same: Vec<usize> = (0..sessions.len())
        .filter(|&index| same_folder(&sessions[index], agent, &folder))
        .collect();
    same.sort_by_key(|&index| sessions[index].created);
    let excess = same.len().saturating_sub(KEEP_PER_FOLDER);
    let mut doomed: Vec<usize> =
        same.into_iter().filter(|&index| !is_protected(&sessions[index])).take(excess).collect();
    doomed.sort_unstable_by(|a, b| b.cmp(a));
    for index in doomed {
        sessions.remove(index);
    }
    // The session just remembered is never the one the global cap drops.
    cap(sessions, &|known| {
        is_protected(known) || (same_folder(known, agent, &folder) && known.session == session)
    });
}

/// Forgets a session that the agent no longer has, so that nothing continues it.
pub fn forget(sessions: &mut Vec<SessionMemory>, agent: AgentKind, folder: &Path, session: &str) {
    sessions.retain(|known| !(same_folder(known, agent, folder) && known.session == session));
}

/// The session the folder had last, for this agent.
pub fn remembered<'a>(
    sessions: &'a [SessionMemory],
    agent: AgentKind,
    folder: &Path,
) -> Option<&'a str> {
    of_folder(sessions, agent, folder).first().map(|entry| entry.session.as_str())
}

/// Whether this folder had the session.
pub fn holds(sessions: &[SessionMemory], agent: AgentKind, folder: &Path, session: &str) -> bool {
    sessions.iter().any(|known| same_folder(known, agent, folder) && known.session == session)
}

/// The sessions of one folder and agent, the newest first.
pub fn of_folder<'a>(
    sessions: &'a [SessionMemory],
    agent: AgentKind,
    folder: &Path,
) -> Vec<&'a SessionMemory> {
    let mut found: Vec<&SessionMemory> =
        sessions.iter().filter(|known| same_folder(known, agent, folder)).collect();
    found.sort_by_key(|known| std::cmp::Reverse(known.created));
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(agent: AgentKind, folder: &str, session: &str, created: u64) -> SessionMemory {
        SessionMemory {
            agent,
            folder: PathBuf::from(folder),
            session: session.into(),
            job: format!("job-{created}"),
            created,
        }
    }

    #[test]
    fn the_newest_session_of_the_same_agent_and_folder_is_remembered() {
        let mut sessions = Vec::new();
        remember(&mut sessions, entry(AgentKind::Claude, "/w/a", "old", 1));
        remember(&mut sessions, entry(AgentKind::Claude, "/w/a", "new", 2));
        remember(&mut sessions, entry(AgentKind::Codex, "/w/a", "codex", 3));
        remember(&mut sessions, entry(AgentKind::Claude, "/w/b", "other", 4));
        assert_eq!(remembered(&sessions, AgentKind::Claude, Path::new("/w/a")), Some("new"));
        assert_eq!(remembered(&sessions, AgentKind::Claude, Path::new("/w/c")), None);
        assert!(holds(&sessions, AgentKind::Claude, Path::new("/w/a"), "old"));
        assert!(!holds(&sessions, AgentKind::Claude, Path::new("/w/b"), "old"));
    }

    #[test]
    fn an_older_job_does_not_replace_a_newer_session() {
        let mut sessions = Vec::new();
        remember(&mut sessions, entry(AgentKind::Claude, "/w/a", "s", 5));
        remember(&mut sessions, entry(AgentKind::Claude, "/w/a", "s", 2));
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].created, 5);
    }

    #[test]
    fn only_the_newest_sessions_of_a_folder_are_kept() {
        let mut sessions = Vec::new();
        for number in 0..(KEEP_PER_FOLDER as u64 + 3) {
            remember(
                &mut sessions,
                entry(AgentKind::Claude, "/w/a", &format!("s{number}"), number),
            );
        }
        let kept = of_folder(&sessions, AgentKind::Claude, Path::new("/w/a"));
        assert_eq!(kept.len(), KEEP_PER_FOLDER);
        assert_eq!(kept[0].session, format!("s{}", KEEP_PER_FOLDER + 2));
        assert!(!holds(&sessions, AgentKind::Claude, Path::new("/w/a"), "s0"));
    }

    #[test]
    fn the_sessions_of_all_folders_are_capped_and_the_oldest_go_first() {
        let mut sessions = Vec::new();
        for number in 0..(MAX_SESSIONS as u64 + 5) {
            let folder = format!("/w/{number}");
            remember(&mut sessions, entry(AgentKind::Claude, &folder, "s", number));
        }
        assert_eq!(sessions.len(), MAX_SESSIONS);
        assert!(!holds(&sessions, AgentKind::Claude, Path::new("/w/0"), "s"));
        assert!(holds(&sessions, AgentKind::Claude, Path::new("/w/5"), "s"));
    }

    #[test]
    fn a_protected_session_survives_the_global_cap() {
        let mut sessions: Vec<SessionMemory> = (0..(MAX_SESSIONS as u64 + 3))
            .map(|number| entry(AgentKind::Claude, &format!("/w/{number}"), "s", number))
            .collect();
        cap(&mut sessions, &|known| known.folder == Path::new("/w/0"));
        assert_eq!(sessions.len(), MAX_SESSIONS);
        assert!(holds(&sessions, AgentKind::Claude, Path::new("/w/0"), "s"));
        assert!(!holds(&sessions, AgentKind::Claude, Path::new("/w/1"), "s"));
        assert!(!holds(&sessions, AgentKind::Claude, Path::new("/w/2"), "s"));
    }

    /// The sessions of running and queued jobs are kept, even the oldest, when the cap is reached.
    #[test]
    fn a_session_of_a_running_job_is_not_pushed_out_by_the_cap() {
        let mut sessions: Vec<SessionMemory> = (0..MAX_SESSIONS as u64)
            .map(|number| entry(AgentKind::Claude, &format!("/w/{number}"), "s", number + 1))
            .collect();
        // The oldest session belongs to a job that is still running.
        let running = sessions[0].job.clone();
        remember_protecting(
            &mut sessions,
            entry(AgentKind::Claude, "/w/new", "new", 10_000),
            &|known| known.job == running,
        );
        assert_eq!(sessions.len(), MAX_SESSIONS);
        assert!(holds(&sessions, AgentKind::Claude, Path::new("/w/0"), "s"));
        assert!(!holds(&sessions, AgentKind::Claude, Path::new("/w/1"), "s"));
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_to_a_folder_names_the_same_folder() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real");
        let link = dir.path().join("link");
        std::fs::create_dir(&real).unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert_eq!(folder_key(&link), folder_key(&real));
    }
}
