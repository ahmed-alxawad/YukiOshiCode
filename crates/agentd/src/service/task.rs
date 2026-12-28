//! Windows: the backend as a scheduled task of the current user. The task starts at logon with the
//! user's own token and no elevation, and restarts the backend after a failure. The task runs a
//! small script with `wscript.exe`, which starts the backend with its window hidden and passes its
//! exit code on, so that the task sees a failure. Not verified on Windows yet.

use std::{
    fs,
    path::{Path, PathBuf},
};

use super::{program_path, refuse_temporary, run_tool, tool_answer, write_bytes, write_file};

/// The name of the task in the Task Scheduler's root folder.
const TASK: &str = "YukiOshiAgentd";
/// The script that the task runs, and the task definition, kept in the service folder.
const LAUNCHER: &str = "start-agentd.vbs";
const TASK_FILE: &str = "task.xml";

/// The folder of the service files, inside the user's local application data.
fn service_folder() -> Result<PathBuf, String> {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|folder| folder.is_absolute())
        .map(|folder| folder.join("YukiOshi Code").join("service"))
        .ok_or_else(|| "LOCALAPPDATA is not set to a full path".to_owned())
}

/// A system tool from the Windows folder, so that a program in a folder on the PATH cannot take its
/// place.
fn system_tool(name: &str) -> String {
    let root = std::env::var("SystemRoot")
        .ok()
        .filter(|root| Path::new(root).is_absolute())
        .unwrap_or_else(|| "C:\\Windows".to_owned());
    format!("{root}\\System32\\{name}")
}

#[cfg(windows)]
fn user_sid() -> Result<String, String> {
    yukioshi_agent_transport::windows_security::current_user_sid()
        .map_err(|err| format!("cannot read this user's account: {err}"))
}

#[cfg(not(windows))]
fn user_sid() -> Result<String, String> {
    Err("a scheduled task can only be made on Windows".into())
}

fn schtasks(args: &[&str]) -> Result<String, String> {
    run_tool(&system_tool("schtasks.exe"), args)
}

fn task_exists() -> bool {
    schtasks(&["/Query", "/TN", TASK]).is_ok()
}

/// The text of a VBScript expression that gives `text`. Characters outside ASCII are written with
/// `ChrW`, so that the script stays plain ASCII whatever the user's folders are called.
fn vbs_text(text: &str) -> String {
    let mut parts = Vec::new();
    let mut plain = String::new();
    for ch in text.chars() {
        if ch.is_ascii() {
            plain.push(ch);
            continue;
        }
        if !plain.is_empty() {
            parts.push(vbs_quoted(&plain));
            plain.clear();
        }
        let mut units = [0u16; 2];
        parts.extend(ch.encode_utf16(&mut units).iter().map(|unit| format!("ChrW({unit})")));
    }
    if !plain.is_empty() || parts.is_empty() {
        parts.push(vbs_quoted(&plain));
    }
    parts.join(" & ")
}

fn vbs_quoted(text: &str) -> String {
    format!("\"{}\"", text.replace('"', "\"\""))
}

/// The script. It starts the program hidden, waits for it, and quits with its exit code. The
/// program's own line is kept as a plain assignment, so that `status` can recognise it.
pub fn launcher_text(program: &Path, data_dir: &Path) -> String {
    let program = vbs_text(&program.to_string_lossy());
    let folder = vbs_text(&data_dir.to_string_lossy());
    format!(
        r#"' Written by yukioshi-agentd {version}. Starts the agent backend without a window and
' passes its exit code on, so that the scheduled task restarts it after a failure.
Dim shell, program, folder, code
Set shell = CreateObject("WScript.Shell")
program = {program}
folder = {folder}
code = shell.Run(Chr(34) & program & Chr(34) & " --data-dir " & Chr(34) & folder & Chr(34) & " --keep-running --service", 0, True)
WScript.Quit code
"#,
        version = env!("CARGO_PKG_VERSION"),
    )
}

/// Escapes the characters that have a meaning in XML text.
fn xml_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// The task definition: starts at logon of `sid` with that user's token, at the user's own
/// rights, hidden behind `wscript`, and restarts up to five times, one minute apart, after a failure.
pub fn task_xml(wscript: &Path, launcher: &Path, sid: &str) -> String {
    let user = xml_escape(sid);
    let command = xml_escape(&wscript.to_string_lossy());
    let arguments = xml_escape(&format!("//B //Nologo \"{}\"", launcher.to_string_lossy()));
    let description = xml_escape(&format!(
        "Starts the YukiOshi Code agent backend when you log on. Written by yukioshi-agentd {}. Remove it with: yukioshi-agentd service remove",
        env!("CARGO_PKG_VERSION")
    ));
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>{description}</Description>
  </RegistrationInfo>
  <Triggers>
    <LogonTrigger>
      <Enabled>true</Enabled>
      <UserId>{user}</UserId>
    </LogonTrigger>
  </Triggers>
  <Principals>
    <Principal id="Author">
      <UserId>{user}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>LeastPrivilege</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>true</AllowHardTerminate>
    <StartWhenAvailable>true</StartWhenAvailable>
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>false</Hidden>
    <RunOnlyIfIdle>false</RunOnlyIfIdle>
    <WakeToRun>false</WakeToRun>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>7</Priority>
    <RestartOnFailure>
      <Interval>PT1M</Interval>
      <Count>5</Count>
    </RestartOnFailure>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>{command}</Command>
      <Arguments>{arguments}</Arguments>
    </Exec>
  </Actions>
</Task>
"#
    )
}

/// The task definition as the Task Scheduler reads an XML file: UTF-16 with a byte order mark.
fn utf16_file(text: &str) -> Vec<u8> {
    let mut bytes = vec![0xFF, 0xFE];
    for unit in text.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    bytes
}

pub fn install(data_dir: &Path) -> Result<String, String> {
    let program = program_path()?;
    refuse_temporary(&program)?;
    let folder = service_folder()?;
    let launcher = folder.join(LAUNCHER);
    let task_file = folder.join(TASK_FILE);
    let sid = user_sid()?;
    super::make_private_folder(&data_dir.join("agents"))?;
    let wscript = PathBuf::from(system_tool("wscript.exe"));
    write_file(&launcher, &launcher_text(&program, data_dir))?;
    write_bytes(&task_file, &utf16_file(&task_xml(&wscript, &launcher, &sid)))?;
    let task_path = task_file.to_string_lossy().into_owned();

    // A task that runs already is ended first, so that the new definition takes its place.
    let _ = schtasks(&["/End", "/TN", TASK]);
    let started = schtasks(&["/Create", "/TN", TASK, "/XML", task_path.as_str(), "/F"])
        .and_then(|_| schtasks(&["/Run", "/TN", TASK]));
    let _ = fs::remove_file(&task_file);
    if let Err(message) = started {
        // A task that cannot start is removed again, so that nothing is left behind.
        let _ = schtasks(&["/Delete", "/TN", TASK, "/F"]);
        let _ = fs::remove_file(&launcher);
        return Err(format!("the scheduled task did not start, it was removed again: {message}"));
    }
    Ok(format!(
        "Installed the agent backend as a scheduled task that starts when you log on.\n\
         task: {TASK}\n\
         launcher: {}\n\
         runs: {} --data-dir {} --keep-running --service, with no window, at your own rights\n\
         (no administrator rights), restarted up to five times a minute after a failure.\n\
         Remove it with: yukioshi-agentd service remove",
        launcher.display(),
        program.display(),
        data_dir.display(),
    ))
}

/// Ends and deletes the task and its files. Works also when only one of them is left. The
/// launcher is kept when the task cannot be deleted, so that a second try can find it.
pub fn remove() -> Result<String, String> {
    let folder = service_folder()?;
    let launcher = folder.join(LAUNCHER);
    let task_file = folder.join(TASK_FILE);
    let installed = task_exists();
    if !installed && !launcher.exists() && !task_file.exists() {
        return Ok("No service is installed; nothing to remove.".into());
    }
    let _ = schtasks(&["/End", "/TN", TASK]);
    if installed {
        schtasks(&["/Delete", "/TN", TASK, "/F"])
            .map_err(|err| format!("cannot delete the scheduled task {TASK}: {err}"))?;
    }
    for file in [&launcher, &task_file] {
        match fs::remove_file(file) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(format!("cannot remove {}: {err}", file.display())),
        }
    }
    Ok(format!("Removed the scheduled task {TASK} and its launcher {}.", launcher.display()))
}

pub fn status() -> Result<String, String> {
    let launcher = service_folder()?.join(LAUNCHER);
    let installed = task_exists();
    if !installed && !launcher.exists() {
        return Ok("Not installed (off by default). Install with: yukioshi-agentd service install --data-dir <folder>".into());
    }
    let text = fs::read_to_string(&launcher).unwrap_or_default();
    let written_by_this = text.contains(&format!("yukioshi-agentd {}.", env!("CARGO_PKG_VERSION")));
    let current = program_path().is_ok_and(|program| {
        text.contains(&format!("program = {}", vbs_text(&program.to_string_lossy())))
    });
    let renew = if current && written_by_this {
        "up to date".to_owned()
    } else {
        "renew: run `yukioshi-agentd service install --data-dir <folder>` again".to_owned()
    };
    let running = tool_answer(
        &system_tool("tasklist.exe"),
        &["/FI", "IMAGENAME eq yukioshi-agentd.exe", "/NH"],
    )
    .to_ascii_lowercase()
    .contains("yukioshi-agentd.exe");
    Ok(format!(
        "Installed: {} (task {TASK})\n\
         launcher: {} ({renew})\n\
         running: {}",
        if installed { "yes" } else { "no" },
        launcher.display(),
        if running { "yes" } else { "no" },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_launcher_starts_the_program_hidden_and_passes_its_exit_code_on() {
        let text =
            launcher_text(Path::new("C:\\Tools\\yukioshi-agentd.exe"), Path::new("D:\\data"));

        assert!(text.contains(", 0, True)\n"), "hidden and waiting");
        assert!(text.contains("WScript.Quit code\n"));
        assert!(text.contains("--keep-running --service"));
        assert!(text.contains("program = \"C:\\Tools\\yukioshi-agentd.exe\"\n"));
        assert!(text.is_ascii());
    }

    #[test]
    fn folders_with_spaces_and_letters_outside_ascii_are_kept_in_the_script() {
        let program = "C:\\Program Files\\Yuki Oshi\\é agent\\yukioshi-agentd.exe";
        let text = launcher_text(Path::new(program), Path::new("C:\\Users\\Zoë\\data"));

        assert!(text.is_ascii(), "the script stays plain ASCII");
        assert!(text.contains(
            "program = \"C:\\Program Files\\Yuki Oshi\\\" & ChrW(233) & \" agent\\yukioshi-agentd.exe\"\n"
        ));
        assert!(text.contains("folder = \"C:\\Users\\Zo\" & ChrW(235) & \"\\data\"\n"));
    }

    #[test]
    fn a_quote_is_doubled_and_a_character_beyond_the_basic_plane_is_two_units() {
        assert_eq!(vbs_text("a\"b"), "\"a\"\"b\"");
        assert_eq!(vbs_text("\u{1F600}"), "ChrW(55357) & ChrW(56832)");
        assert_eq!(vbs_text(""), "\"\"");
    }

    #[test]
    fn the_task_logs_on_for_this_user_with_no_elevation_and_restarts_after_a_failure() {
        let xml = task_xml(
            Path::new("C:\\Windows\\System32\\wscript.exe"),
            Path::new("C:\\Users\\me\\AppData\\Local\\YukiOshi Code\\service\\start-agentd.vbs"),
            "S-1-5-21-1-2-3-1001",
        );

        assert!(xml.contains("<LogonTrigger>"));
        assert!(xml.contains("<UserId>S-1-5-21-1-2-3-1001</UserId>"));
        assert!(xml.contains("<LogonType>InteractiveToken</LogonType>"));
        assert!(xml.contains("<RunLevel>LeastPrivilege</RunLevel>"));
        assert!(!xml.contains("Highest"), "never elevated");
        assert!(xml.contains(
            "<RestartOnFailure>\n      <Interval>PT1M</Interval>\n      <Count>5</Count>"
        ));
        assert!(xml.contains("<Command>C:\\Windows\\System32\\wscript.exe</Command>"));
        assert!(xml.contains(
            "<Arguments>//B //Nologo &quot;C:\\Users\\me\\AppData\\Local\\YukiOshi Code\\service\\start-agentd.vbs&quot;</Arguments>"
        ));
    }

    #[test]
    fn markup_characters_in_a_path_are_escaped_in_the_task() {
        let xml = task_xml(
            Path::new("C:\\Windows\\System32\\wscript.exe"),
            Path::new("C:\\R&D <test>\\start.vbs"),
            "S-1-5-21-1-2-3-1001",
        );

        assert!(xml.contains("R&amp;D &lt;test&gt;"));
        assert!(!xml.contains("R&D <test>"));
    }

    #[test]
    fn the_task_file_is_utf16_with_a_byte_order_mark() {
        let bytes = utf16_file("<a é/>");

        assert_eq!(&bytes[..2], &[0xFF, 0xFE]);
        let units: Vec<u16> =
            bytes[2..].chunks(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])).collect();
        assert_eq!(String::from_utf16(&units).unwrap(), "<a é/>");
    }

    #[test]
    fn the_system_tools_come_from_the_windows_folder() {
        let tool = system_tool("schtasks.exe");

        assert!(tool.ends_with("\\System32\\schtasks.exe"), "{tool}");
    }

    /// Runs only on Windows. It reads this user's SID and changes nothing, and installs nothing.
    #[cfg(windows)]
    #[test]
    fn this_users_sid_is_read_for_the_task() {
        let sid = user_sid().expect("the SID");

        assert!(sid.starts_with("S-1-"), "{sid}");
        assert!(sid.chars().all(|ch| ch.is_ascii_digit() || ch == 'S' || ch == '-'));
    }
}
