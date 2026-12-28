//! Where a job's endpoint lives: one folder per job, readable by this user only, under the
//! backend's endpoint folder. The folder is outside the hidden backend folder, so that the
//! agent's sandbox can be allowed to see its own job's folder and nothing else.

use std::path::{Path, PathBuf};

use yukioshi_agent_protocol::JobId;

/// Unix socket paths hold at most 103 bytes plus the end mark (104 on macOS).
const MAX_SOCKET_PATH: usize = 103;

/// The file that marks a folder as the job tools folder. A reset deletes only a folder that has it.
const MARKER: &str = ".yukioshi-job-tools";

/// Empties the endpoint folder of the last backend run, then makes it again. Only a folder with
/// our marker is emptied. A folder of the same name that someone else made, or a link, is refused
/// and left as it is: the folder sits beside the user's data, so its name is not ours alone.
pub fn reset(root: &Path) -> Result<(), String> {
    match std::fs::symlink_metadata(root) {
        Ok(meta) if meta.file_type().is_symlink() => {
            return Err(format!(
                "{} is a link; the job tools folder must be a real folder",
                root.display()
            ));
        }
        Ok(meta) if meta.is_dir() => {
            if is_ours(root) {
                std::fs::remove_dir_all(root)
                    .map_err(|error| format!("cannot clear {}: {error}", root.display()))?;
            } else if has_entries(root) {
                return Err(format!(
                    "{} exists and is not the job tools folder; move it away",
                    root.display()
                ));
            }
        }
        Ok(_) => return Err(format!("{} is not a folder", root.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(format!("cannot look at {}: {error}", root.display())),
    }
    make_private_dir(root)?;
    write_marker(root)
}

/// Whether the folder carries our marker as a plain file, not a link.
fn is_ours(root: &Path) -> bool {
    std::fs::symlink_metadata(root.join(MARKER)).is_ok_and(|meta| meta.is_file())
}

/// An unreadable folder counts as not empty, so that it is never deleted.
fn has_entries(root: &Path) -> bool {
    std::fs::read_dir(root).map_or(true, |mut entries| entries.next().is_some())
}

fn write_marker(root: &Path) -> Result<(), String> {
    use std::io::Write;
    let path = root.join(MARKER);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|error| format!("cannot mark {}: {error}", root.display()))?;
    file.write_all(b"yukioshi job tools folder\n")
        .map_err(|error| format!("cannot mark {}: {error}", root.display()))
}

/// The file name of a job's socket. On Windows it names the pipe and the job's AppContainer, so it
/// ends in random digits that nothing else can name ahead of time.
fn socket_name(job: &JobId, windows: bool) -> Result<String, String> {
    if !windows {
        return Ok(format!("{job}.sock"));
    }
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|error| format!("cannot make a pipe name: {error}"))?;
    let random: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    Ok(format!("{job}-{random}.sock"))
}

/// The job's own folder, made new and private, and the socket path inside it. The socket is
/// named after the job, since a Windows named pipe takes its name from the file name.
pub fn job_socket(root: &Path, job: &JobId) -> Result<(PathBuf, PathBuf), String> {
    let folder = root.join(job);
    let socket = folder.join(socket_name(job, cfg!(windows))?);
    // The limit is the Unix socket path limit. On Windows the name is a named pipe, which takes
    // its name from the file name and has no such limit, so a long profile path is not refused.
    if cfg!(unix) {
        let length = socket.as_os_str().len();
        if length > MAX_SOCKET_PATH {
            return Err(format!(
                "the job tools folder is too long for a socket ({length} bytes, at most \
                 {MAX_SOCKET_PATH}): move the backend's endpoint folder to a shorter path"
            ));
        }
    }
    remove_job_folder(&folder);
    make_private_dir(&folder)?;
    Ok((folder, socket))
}

/// Removes a job's folder with its socket. A folder that cannot be removed is logged, since the
/// next start clears the endpoint folder anyway.
pub fn remove_job_folder(folder: &Path) {
    if !folder.exists() {
        return;
    }
    if let Err(error) = std::fs::remove_dir_all(folder) {
        tracing::warn!(folder = %folder.display(), %error, "cannot remove the job tools folder");
    }
}

#[cfg(unix)]
fn make_private_dir(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .mode(0o700)
        .recursive(true)
        .create(path)
        .map_err(|error| format!("cannot make {}: {error}", path.display()))
}

/// On Windows the socket is a named pipe with its own access check; the folder only holds the
/// name, so it needs no permission of its own here.
#[cfg(not(unix))]
fn make_private_dir(path: &Path) -> Result<(), String> {
    std::fs::create_dir_all(path)
        .map_err(|error| format!("cannot make {}: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_windows_pipe_name_is_random_and_names_a_container_of_its_own() {
        let job: JobId = "job-1a-2".into();
        let [first, second] = [0, 1].map(|_| socket_name(&job, true).unwrap());
        assert_ne!(first, second);
        assert!(first.starts_with("job-1a-2-") && first.len() == "job-1a-2-.sock".len() + 32);
        let container = yukioshi_agent_protocol::job_container_name(Path::new(&first)).unwrap();
        assert!(container.len() <= 64 && container.ends_with(&first[9..41]), "{container}");
        assert_eq!(socket_name(&job, false).unwrap(), "job-1a-2.sock");
    }

    #[test]
    fn a_job_folder_is_made_private_and_a_long_path_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let job: JobId = "job-1a-2".into();
        let (folder, socket) = job_socket(dir.path(), &job).unwrap();
        assert!(folder.is_dir());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&folder).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700, "only this user may open the job's folder");
        }
        #[cfg(unix)]
        {
            assert_eq!(socket.file_name().unwrap(), "job-1a-2.sock");
            let long = dir.path().join("x".repeat(90));
            let refused = job_socket(&long, &job).unwrap_err();
            assert!(refused.contains("too long for a socket"), "{refused}");
        }
        #[cfg(windows)]
        {
            let name = socket.file_name().unwrap().to_string_lossy().into_owned();
            assert!(name.starts_with("job-1a-2-") && name.ends_with(".sock"), "{name}");
        }
    }

    #[test]
    fn leftovers_of_an_earlier_backend_are_removed_at_start() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("endpoints");
        let job: JobId = "job-1a-3".into();
        // The backend makes the folder with reset at its start, so that it carries the marker.
        reset(&root).unwrap();
        job_socket(&root, &job).unwrap();
        reset(&root).unwrap();
        assert!(root.is_dir());
        assert!(!root.join(&job).exists());
    }

    /// A folder of the same name that belongs to the user is refused, and nothing in it is deleted.
    #[test]
    fn a_folder_of_the_same_name_that_is_not_ours_is_never_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("yukioshi-jobs");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("notes.txt"), "mine\n").unwrap();
        assert!(reset(&root).is_err());
        assert_eq!(std::fs::read_to_string(root.join("notes.txt")).unwrap(), "mine\n");
    }

    #[cfg(unix)]
    #[test]
    fn a_link_at_the_root_is_refused_and_its_target_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("user");
        std::fs::create_dir(&target).unwrap();
        std::fs::write(target.join("notes.txt"), "mine\n").unwrap();
        let root = dir.path().join("yukioshi-jobs");
        std::os::unix::fs::symlink(&target, &root).unwrap();
        assert!(reset(&root).is_err());
        assert_eq!(std::fs::read_to_string(target.join("notes.txt")).unwrap(), "mine\n");
    }
}
