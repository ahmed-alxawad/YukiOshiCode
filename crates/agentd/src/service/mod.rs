//! Keeps the backend running as the user's own service: a systemd user unit on Linux, a launchd
//! agent on macOS, a scheduled task of the user at logon on Windows. Nothing is installed until the
//! user runs `service install`. The files go to the
//! user's folders, no administrator rights are needed, and `service remove` deletes them again.

#[cfg(any(target_os = "linux", test))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod systemd;

#[cfg(any(target_os = "macos", test))]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod launchd;

#[cfg(any(target_os = "windows", test))]
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
mod task;

pub mod supervise;

use std::{ffi::OsString, fs, path::Path, path::PathBuf, process::ExitCode};

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows", test))]
use std::process::Command;

const USAGE: &str = "usage: yukioshi-agentd service install --data-dir <folder> | remove | status";

#[derive(Debug, PartialEq, Eq)]
enum Action {
    Install { data_dir: PathBuf },
    Remove,
    Status,
}

/// Handles `yukioshi-agentd service ...`. Returns `None` for any other command line.
pub fn command(args: &[OsString]) -> Option<ExitCode> {
    let [word, rest @ ..] = args else { return None };
    if word != "service" {
        return None;
    }
    Some(match parse(rest).and_then(run) {
        Ok(text) => {
            println!("{text}");
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("yukioshi-agentd: {message}");
            ExitCode::FAILURE
        }
    })
}

fn parse(args: &[OsString]) -> Result<Action, String> {
    match args {
        [word] if word == "remove" => Ok(Action::Remove),
        [word] if word == "status" => Ok(Action::Status),
        [word, flag, folder] if word == "install" && flag == "--data-dir" => {
            let data_dir = PathBuf::from(folder);
            if !data_dir.is_absolute() {
                return Err("--data-dir must be a full path".into());
            }
            refuse_control_characters("--data-dir", &data_dir.to_string_lossy())?;
            Ok(Action::Install { data_dir })
        }
        _ => Err(USAGE.into()),
    }
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn run(action: Action) -> Result<String, String> {
    #[cfg(target_os = "macos")]
    use launchd as manager;
    #[cfg(target_os = "linux")]
    use systemd as manager;
    #[cfg(target_os = "windows")]
    use task as manager;

    match action {
        Action::Install { data_dir } => manager::install(&data_dir),
        Action::Remove => manager::remove(),
        Action::Status => manager::status(),
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
fn run(_action: Action) -> Result<String, String> {
    Err("the background service is not available on this system yet".into())
}

/// The program that runs now, written into the service so that it starts this same version.
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows", test))]
fn program_path() -> Result<PathBuf, String> {
    let program =
        std::env::current_exe().map_err(|err| format!("cannot find this program: {err}"))?;
    refuse_control_characters("the program path", &program.to_string_lossy())?;
    Ok(program)
}

/// A line break or a control character would end a line of the unit or plist file early, and the
/// rest would be read as a new setting. Such a path or PATH is refused, not rewritten.
fn refuse_control_characters(what: &str, text: &str) -> Result<(), String> {
    if text.chars().any(char::is_control) {
        return Err(format!(
            "{what} contains a line break or a control character, which a service file cannot hold; use a plain path"
        ));
    }
    Ok(())
}

/// A program in a temporary or build folder is removed or replaced by the next cleanup or build,
/// so a service that starts it would soon fail. `temp` is the system's temporary folder.
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows", test))]
fn is_temporary(program: &Path, temp: &Path) -> bool {
    let components: Vec<_> = program.components().map(|part| part.as_os_str()).collect();
    let in_build_folder = components
        .windows(2)
        .any(|pair| pair[0] == "target" && (pair[1] == "debug" || pair[1] == "release"));
    let in_temp_folder = ["/tmp", "/var/tmp", "/var/folders", "/private/var/folders"]
        .iter()
        .any(|folder| program.starts_with(folder));
    in_build_folder || in_temp_folder || program.starts_with(temp)
}

/// Refuses a program that a service must not run from; the message says where to put it.
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows", test))]
fn refuse_temporary(program: &Path) -> Result<(), String> {
    if is_temporary(program, &std::env::temp_dir()) {
        return Err(format!(
            "{} is in a temporary or build folder that gets cleaned up or rebuilt; copy yukioshi-agentd to a lasting place, for example ~/.local/bin, and run install from there",
            program.display()
        ));
    }
    Ok(())
}

/// The PATH of this shell, for the service. A service gets no PATH of its own, and agent programs
/// are looked up in it. Relative entries and folders that others can write to are left out, so a
/// later lookup cannot pick up a planted program.
#[cfg(any(target_os = "linux", target_os = "macos", test))]
fn search_path() -> Result<Option<String>, String> {
    match std::env::var("PATH") {
        Ok(path) => safe_search_path(&path),
        Err(_) => Ok(None),
    }
}

#[cfg(any(target_os = "linux", target_os = "macos", test))]
fn safe_search_path(path: &str) -> Result<Option<String>, String> {
    refuse_control_characters("PATH", path)?;
    let (kept, dropped): (Vec<&str>, Vec<&str>) =
        path.split(':').partition(|dir| is_private_folder(dir));
    // Said at install: on macOS a folder of Homebrew can be group-writable, and its tools would then
    // be missing from the service's PATH without a word.
    for dir in dropped.iter().filter(|dir| Path::new(dir).is_dir()) {
        eprintln!(
            "not in the service's PATH: {dir} (relative, or others than you can write to it); \
             programs found only there will not start"
        );
    }
    Ok((!kept.is_empty()).then(|| kept.join(":")))
}

#[cfg(any(target_os = "linux", target_os = "macos", test))]
fn is_private_folder(dir: &str) -> bool {
    let folder = Path::new(dir);
    folder.is_absolute()
        && fs::metadata(folder).is_ok_and(|meta| meta.is_dir() && no_others_write(&meta))
}

/// Whether the group and others cannot write to the folder. Windows has no such mode bits.
#[cfg(all(unix, any(target_os = "linux", target_os = "macos", test)))]
fn no_others_write(meta: &fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode() & 0o022 == 0
}

#[cfg(all(not(unix), any(target_os = "linux", target_os = "macos", test)))]
fn no_others_write(_meta: &fs::Metadata) -> bool {
    true
}

/// Makes a folder that only this user can enter, and sets that mode even on a folder that was
/// there before. The agents folder holds the job tools' secrets and the logs of the agents.
#[cfg(any(target_os = "macos", target_os = "windows", test))]
pub fn make_private_folder(folder: &Path) -> Result<(), String> {
    let describe = |err: std::io::Error| format!("cannot create {}: {err}", folder.display());
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        fs::DirBuilder::new().recursive(true).mode(0o700).create(folder).map_err(describe)?;
        fs::set_permissions(folder, fs::Permissions::from_mode(0o700)).map_err(describe)
    }
    #[cfg(not(unix))]
    {
        // The store gives the folder its permission list, so that it is private from the start.
        fs::create_dir_all(folder).map_err(describe)?;
        yukioshi_agent_store::private_folder(folder).map_err(describe)
    }
}

/// Writes the text through a temporary file, so that a crash leaves the old file or the new one.
pub fn write_file(path: &Path, text: &str) -> Result<(), String> {
    write_bytes(path, text.as_bytes())
}

/// Writes the bytes through a temporary file, so that a crash leaves the old file or the new one.
pub fn write_bytes(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let describe = |err: std::io::Error| format!("cannot write {}: {err}", path.display());
    let folder = path.parent().ok_or_else(|| format!("no folder for {}", path.display()))?;
    fs::create_dir_all(folder).map_err(describe)?;
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    write_private(&tmp, bytes).map_err(describe)?;
    fs::rename(&tmp, path).map_err(describe)
}

/// A new file for the owner only, flushed to disk before it takes the place of the old one. A file
/// left by an earlier crash is removed first, so its old permissions do not stay.
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    std::io::Write::write_all(&mut file, bytes)?;
    file.sync_all()
}

/// Runs a system tool and gives its standard output. A failure carries the tool's own words; a
/// tool that writes its errors to standard output, as schtasks may, is read there.
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows", test))]
fn run_tool(program: &str, args: &[&str]) -> Result<String, String> {
    let output = Command::new(program)
        .args(args)
        .output()
        .map_err(|err| format!("cannot run {program}: {err}"))?;
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned());
    }
    let mut reason = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    if reason.is_empty() {
        reason = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    }
    Err(format!("{program} {}: {reason}", args.join(" ")))
}

/// Looks up a system tool's answer without treating a non-zero exit as an error.
#[cfg(any(target_os = "linux", target_os = "windows", test))]
fn tool_answer(program: &str, args: &[&str]) -> String {
    match Command::new(program).args(args).output() {
        Ok(output) => {
            let text = if output.stdout.is_empty() { &output.stderr } else { &output.stdout };
            String::from_utf8_lossy(text).trim().to_owned()
        }
        Err(err) => format!("unknown ({err})"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(list: &[&str]) -> Vec<OsString> {
        list.iter().map(OsString::from).collect()
    }

    #[test]
    fn a_program_in_a_temporary_or_build_folder_is_refused() {
        let temp = Path::new("/tmp");
        for (program, expected) in [
            ("/var/tmp/x/yukioshi-agentd", true),
            ("/tmp/build/yukioshi-agentd", true),
            ("/var/folders/ab/T/yukioshi-agentd", true),
            ("/home/me/src/target/debug/yukioshi-agentd", true),
            ("/home/me/src/target/release/yukioshi-agentd", true),
            ("/home/me/tmp-tools/yukioshi-agentd", false),
            ("/home/me/.local/bin/yukioshi-agentd", false),
        ] {
            assert_eq!(is_temporary(Path::new(program), temp), expected, "{program}");
        }
        assert!(is_temporary(Path::new("/home/me/x/yukioshi-agentd"), Path::new("/home/me/x")));
    }

    #[test]
    fn the_service_commands_are_read_and_others_are_left_alone() {
        let folder = std::env::temp_dir();
        let folder = folder.to_str().unwrap();
        assert_eq!(parse(&words(&["status"])), Ok(Action::Status));
        assert_eq!(parse(&words(&["remove"])), Ok(Action::Remove));
        assert_eq!(
            parse(&words(&["install", "--data-dir", folder])),
            Ok(Action::Install { data_dir: PathBuf::from(folder) })
        );
        assert!(parse(&words(&["install", "--data-dir", "relative"])).is_err());
        assert!(parse(&words(&["install"])).is_err());
        assert!(parse(&words(&["start"])).is_err());
        assert!(command(&words(&["--data-dir", folder])).is_none());
    }

    #[cfg(any(target_os = "linux", target_os = "macos", test))]
    #[test]
    fn a_file_is_replaced_in_one_step_and_no_temporary_file_stays() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested/unit.service");

        write_file(&path, "first\n").unwrap();
        write_file(&path, "second\n").unwrap();

        assert_eq!(fs::read_to_string(&path).unwrap(), "second\n");
        assert!(!dir.path().join("nested/unit.service.tmp").exists());
    }
    #[cfg(unix)]
    #[test]
    fn the_agents_folder_is_for_the_owner_only_even_when_it_was_there_before() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("agents");
        make_private_folder(&folder).unwrap();
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&folder), 0o700);
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
        make_private_folder(&folder).unwrap();
        assert_eq!(mode(&folder), 0o700);
    }

    #[test]
    fn a_data_folder_with_a_line_break_is_refused() {
        assert!(parse(&words(&["install", "--data-dir", "/var/a\nExecStartPre=/bin/sh"])).is_err());
        let data = std::env::temp_dir().join("yuki-data").display().to_string();
        assert!(parse(&words(&["install", "--data-dir", &data])).is_ok());
    }

    #[test]
    fn a_path_with_a_line_break_is_refused_and_a_plain_one_is_kept() {
        assert!(refuse_control_characters("the program path", "/usr/bin/agentd").is_ok());
        assert!(refuse_control_characters("PATH", "/usr/bin\n/evil").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_shared_or_relative_path_entry_is_left_out() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let private = dir.path().join("private");
        let shared = dir.path().join("shared");
        for (folder, mode) in [(&private, 0o755), (&shared, 0o777)] {
            fs::create_dir(folder).unwrap();
            fs::set_permissions(folder, fs::Permissions::from_mode(mode)).unwrap();
        }
        let path = format!("{}:{}:relative:", shared.display(), private.display());
        let kept = safe_search_path(&path).unwrap();
        assert_eq!(kept, Some(private.display().to_string()));
    }

    #[cfg(unix)]
    #[test]
    fn a_service_file_is_written_for_the_owner_only_even_over_a_leftover() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("unit.service");
        let leftover = dir.path().join("unit.service.tmp");
        fs::write(&leftover, "old").unwrap();
        fs::set_permissions(&leftover, fs::Permissions::from_mode(0o644)).unwrap();

        write_file(&path, "new\n").unwrap();

        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
}
