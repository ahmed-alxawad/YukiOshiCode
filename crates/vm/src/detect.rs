//! Looks at this computer: which engines are installed and answer, whether `sbx` is there, KVM
//! and the distribution. It only runs read-only commands with a time limit.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::process::Command;
use tokio::time::timeout;

use crate::commands::info_args;
use crate::engine::{
    Detection, EngineKind, EngineStatus, Kvm, kvm_state, parse_docker_info, parse_os_release_id,
    parse_podman_info, parse_sbx_version,
};

const PROBE_LIMIT: Duration = Duration::from_secs(15);

/// Runs one command and returns its standard output when it exits with success. Used for the
/// read-only probes and for the stop and remove commands of a job.
pub(crate) async fn output(program: &Path, args: &[String]) -> Option<String> {
    output_within(program, args, PROBE_LIMIT).await
}

/// As [`output`], with its own time limit: a stop waits for the container's grace period.
pub(crate) async fn output_within(
    program: &Path,
    args: &[String],
    limit: Duration,
) -> Option<String> {
    let run = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .output();
    let result = timeout(limit, run).await.ok()?.ok()?;
    result.status.success().then(|| String::from_utf8_lossy(&result.stdout).into_owned())
}

/// The folders where engines are looked for: the absolute entries of PATH, and never the project
/// folder or a folder inside it. Nothing else is searched, so a file planted in a project cannot
/// stand in for an installed engine.
pub fn search_dirs(project: &Path) -> Vec<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    dirs_on(&path, project)
}

/// [`search_dirs`] with the PATH value given, so tests need not change the process.
fn dirs_on(path: &OsStr, project: &Path) -> Vec<PathBuf> {
    std::env::split_paths(path)
        .filter(|dir| dir.is_absolute() && !yukioshi_agent_resolve::is_inside(dir, project))
        .collect()
}

/// The first program of this name in the folders, when it is a file that can run.
pub fn find_in(dirs: &[PathBuf], name: &str) -> Option<PathBuf> {
    yukioshi_agent_resolve::find_in_dirs(
        dirs.iter().map(PathBuf::as_path),
        name,
        &yukioshi_agent_resolve::default_exts(),
    )
}

/// Finds the engines, `sbx`, KVM and the distribution. Nothing is installed or started.
pub async fn detect(dirs: &[PathBuf]) -> Detection {
    let mut found = Detection::default();
    for kind in [EngineKind::Podman, EngineKind::Docker] {
        if let Some(program) = find_in(dirs, kind.program_name()) {
            found.engines.push(probe_engine(kind, program).await);
        }
    }
    if let Some(sbx) = find_in(dirs, "sbx") {
        found.sbx_version =
            output(&sbx, &["version".to_owned()]).await.and_then(|text| parse_sbx_version(&text));
        found.sbx = Some(sbx);
    }
    found.krun = find_in(dirs, "krun");
    found.kvm = kvm_probe();
    found.distro_id =
        std::fs::read_to_string("/etc/os-release").ok().and_then(|text| parse_os_release_id(&text));
    found
}

async fn probe_engine(kind: EngineKind, program: PathBuf) -> EngineStatus {
    let facts = match output(&program, &info_args(kind)).await {
        Some(text) => match kind {
            EngineKind::Docker => parse_docker_info(&text),
            EngineKind::Podman => parse_podman_info(&text),
        },
        None => None,
    };
    match facts {
        Some(facts) => EngineStatus {
            kind,
            program,
            version: Some(facts.version),
            running: true,
            rootless: facts.rootless,
            desktop: facts.desktop,
        },
        None => EngineStatus {
            kind,
            program,
            version: None,
            running: false,
            rootless: false,
            desktop: false,
        },
    }
}

/// Opening the device read and write does not start a virtual machine; it only tells whether
/// this user may use KVM.
fn kvm_probe() -> Kvm {
    let path = Path::new("/dev/kvm");
    let exists = path.exists();
    let writable = exists && std::fs::OpenOptions::new().read(true).write(true).open(path).is_ok();
    kvm_state(exists, writable)
}

/// The user and group ids that own a folder. The VM's files are made to belong to them.
#[cfg(unix)]
pub fn owner_ids(path: &Path) -> Option<(u32, u32)> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path).ok().map(|meta| (meta.uid(), meta.gid()))
}

#[cfg(not(unix))]
pub fn owner_ids(_path: &Path) -> Option<(u32, u32)> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// The file name a program has on this system: Windows programs end in `.exe`.
    fn program_name(name: &str) -> String {
        if cfg!(windows) { format!("{name}.exe") } else { name.to_owned() }
    }

    fn program(dir: &Path, name: &str) {
        fs::create_dir_all(dir).unwrap();
        let file = dir.join(name);
        fs::write(&file, "x").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    #[test]
    fn an_engine_in_the_project_folder_is_not_found() {
        let root = tempfile::tempdir().unwrap();
        let (project, bin) = (root.path().join("project"), root.path().join("bin"));
        program(&project, &program_name("docker"));
        let path = std::env::join_paths([&project, &PathBuf::from("relative"), &bin]).unwrap();
        let dirs = dirs_on(&path, &project);
        assert_eq!(dirs, vec![bin.clone()]);
        assert_eq!(find_in(&dirs, "docker"), None);
    }

    #[test]
    fn an_engine_on_an_absolute_path_entry_is_found() {
        let root = tempfile::tempdir().unwrap();
        let (project, bin) = (root.path().join("project"), root.path().join("bin"));
        fs::create_dir_all(&project).unwrap();
        program(&bin, &program_name("docker"));
        let path = std::env::join_paths([&bin]).unwrap();
        let dirs = dirs_on(&path, &project);
        let found = find_in(&dirs, "docker").expect("docker is found in the absolute entry");
        assert_eq!(found.parent(), Some(bin.as_path()), "{found:?}");
        // Windows takes the extension's case from PATHEXT (docker.EXE), so the names compare without case.
        let name = found.file_name().unwrap().to_string_lossy().into_owned();
        assert!(name.eq_ignore_ascii_case(&program_name("docker")), "{found:?}");
        assert_eq!(find_in(&dirs, "podman"), None);
    }
}
