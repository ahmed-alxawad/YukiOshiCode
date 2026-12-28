//! The private temporary folder of one job on macOS. The Seatbelt rules deny every write outside the
//! profile's roots, so without it a job could not write to `$TMPDIR` at all. On Linux the sandbox
//! mounts an empty `/tmp` of its own instead.

use std::fs;
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use yukioshi_agent_protocol::ProcessSpec;

use crate::profile::{Profile, Root, TargetKind};

/// Removes its folder when the job's lease is dropped.
#[derive(Debug)]
pub(crate) struct JobTemp(PathBuf);

impl Drop for JobTemp {
    fn drop(&mut self) {
        // What cannot be removed stays for the system's own cleanup of its temporary folder.
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Creates a new folder in `base` that only this user can open, and gives it to the job: writable in
/// the profile and named by `TMPDIR`. Its path has links resolved (`/var` is `/private/var`), because
/// Seatbelt compares real paths.
pub(crate) fn give(
    base: &Path,
    profile: &mut Profile,
    spec: &mut ProcessSpec,
) -> io::Result<JobTemp> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::UNIX_EPOCH.elapsed().map_or(0, |age| age.subsec_nanos());
    let name = format!(
        "yukioshi-job-{}-{}-{nanos:x}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    );
    let folder = fs::canonicalize(base)?.join(name);
    // Not recursive: a folder or link that is already there is an error, never used.
    fs::DirBuilder::new().mode(0o700).create(&folder)?;
    let temp = JobTemp(folder.clone());
    for variable in ["TMPDIR", "TMP", "TEMP"] {
        spec.env_set.insert(variable.to_owned(), folder.to_string_lossy().into_owned());
    }
    profile.roots.push(Root { path: folder, kind: TargetKind::Folder, writable: true });
    Ok(temp)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::{PermissionsExt, symlink};

    use yukioshi_agent_protocol::{Network, ProcessSpec};

    use super::give;
    use crate::profile::Profile;
    use crate::seatbelt::rules;

    #[test]
    fn the_job_may_write_the_real_path_of_its_own_temporary_folder() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("private");
        fs::create_dir(&real).unwrap();
        let link = dir.path().join("var");
        symlink(&real, &link).unwrap();
        let mut profile = Profile {
            home: None,
            network: Network::Off,
            relay: None,
            endpoint: None,
            roots: Vec::new(),
            hidden: Vec::new(),
            replaced: Vec::new(),
            own_terminal: false,
        };
        let mut spec = ProcessSpec {
            program: "/bin/sh".into(),
            args: Vec::new(),
            cwd: "/".into(),
            env_set: Default::default(),
            env_remove: Vec::new(),
            env_keep: Vec::new(),
        };

        let first = give(&link, &mut profile, &mut spec).unwrap();
        let folder = profile.roots[0].path.clone();
        assert!(folder.starts_with(fs::canonicalize(&real).unwrap()), "{folder:?}");
        assert_eq!(spec.env_set["TMPDIR"], folder.to_string_lossy());
        assert_eq!(fs::metadata(&folder).unwrap().permissions().mode() & 0o777, 0o700);
        let allow =
            format!("(allow file-read* file-write* (subpath \"{}\"))", folder.to_string_lossy());
        assert!(rules(&profile).contains(&allow), "{}", rules(&profile));

        let second = give(&link, &mut profile, &mut spec).unwrap();
        assert_ne!(profile.roots[1].path, folder, "each job has its own");
        fs::write(folder.join("left"), "by the job").unwrap();
        drop(first);
        assert!(!folder.exists(), "it goes with the job's lease");
        drop(second);
    }
}
