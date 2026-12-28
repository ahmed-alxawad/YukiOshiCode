//! macOS: the backend as a launchd agent of the user, loaded with `launchctl` into the user's
//! session. The agent starts at login and is restarted after a failure, after a fixed pause of 30
//! seconds. The program counts its failed starts and gives up after five in ten minutes (see
//! `supervise`), so a broken install does not restart forever.

use std::{
    fs,
    path::{Path, PathBuf},
};

use super::{
    program_path, refuse_temporary, run_tool, search_path,
    supervise::{self, START_LOG},
    write_file,
};

const LABEL: &str = "dev.yukioshi.agentd";

/// The plist text. It holds the program path, the data folder and the PATH, and nothing secret.
/// Errors at a start go to a small log in the agents folder; the program cuts that log back.
pub fn plist_text(program: &Path, data_dir: &Path, search_path: Option<&str>) -> String {
    let mut text =
        String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict>\n");
    text += &format!("<key>Label</key><string>{LABEL}</string>\n");
    text += "<key>ProgramArguments</key><array>";
    let program = program.to_string_lossy();
    let data_dir_text = data_dir.to_string_lossy();
    for word in [&*program, "--data-dir", &data_dir_text, "--keep-running", "--service"] {
        text += &format!("<string>{}</string>", xml(word));
    }
    text += "</array>\n";
    if let Some(path) = search_path {
        text += &format!(
            "<key>EnvironmentVariables</key><dict><key>PATH</key><string>{}</string></dict>\n",
            xml(path)
        );
    }
    text += &format!("<key>WorkingDirectory</key><string>{}</string>\n", xml(&data_dir_text));
    text += "<key>RunAtLoad</key><true/>\n";
    // Restarted only after a failed exit; the program itself exits with success when it gives up.
    text += "<key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict>\n";
    text += "<key>ThrottleInterval</key><integer>30</integer>\n";
    text += "<key>StandardOutPath</key><string>/dev/null</string>\n";
    let start_log = data_dir.join("agents").join(START_LOG);
    text += &format!(
        "<key>StandardErrorPath</key><string>{}</string>\n",
        xml(&start_log.to_string_lossy())
    );
    text += "</dict></plist>\n";
    text
}

fn xml(word: &str) -> String {
    word.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The text of one `<key>` value, unescaped.
fn plist_value(text: &str, key: &str) -> Option<String> {
    let start = format!("<key>{key}</key><string>");
    let from = text.find(&start)? + start.len();
    let length = text[from..].find("</string>")?;
    let escaped = &text[from..from + length];
    Some(
        escaped
            .replace("&quot;", "\"")
            .replace("&gt;", ">")
            .replace("&lt;", "<")
            .replace("&amp;", "&"),
    )
}

fn plist_path() -> Result<PathBuf, String> {
    let home = std::env::var_os("HOME").ok_or("HOME is not set")?;
    Ok(PathBuf::from(home).join("Library/LaunchAgents").join(format!("{LABEL}.plist")))
}

fn service_name() -> Result<String, String> {
    let uid = run_tool("id", &["-u"])?;
    Ok(format!("gui/{uid}/{LABEL}"))
}

/// The job is loaded into the user's session when launchctl reports it.
fn is_loaded(service: &str) -> bool {
    run_tool("launchctl", &["print", service]).is_ok()
}

pub fn install(data_dir: &Path) -> Result<String, String> {
    let program = program_path()?;
    refuse_temporary(&program)?;
    let path = plist_path()?;
    let agents = data_dir.join("agents");
    super::make_private_folder(&agents)?;
    supervise::reset(data_dir)?;
    let search = search_path()?;
    write_file(&path, &plist_text(&program, data_dir, search.as_deref()))?;
    let service = service_name()?;
    let domain = service.rsplit_once('/').map_or(String::new(), |(domain, _)| domain.to_owned());
    if is_loaded(&service) {
        run_tool("launchctl", &["bootout", &service])?;
    }
    if let Err(message) = run_tool("launchctl", &["bootstrap", &domain, &path.to_string_lossy()]) {
        return Err(match fs::remove_file(&path) {
            Ok(()) => format!("the service did not start, its file was removed again: {message}"),
            Err(err) => format!("{message}; the file {} is still there: {err}", path.display()),
        });
    }
    Ok(format!(
        "Installed the agent backend as a launchd agent.\n\
         file: {}\n\
         runs: {} --data-dir {} --keep-running --service\n\
         It starts at login. After a failure it restarts every 30 seconds, and stops for good after\n\
         five failed starts in ten minutes. Remove it with: yukioshi-agentd service remove",
        path.display(),
        program.display(),
        data_dir.display(),
    ))
}

/// Works also when the file is gone but launchd still runs the agent, and when the program is gone.
pub fn remove() -> Result<String, String> {
    let path = plist_path()?;
    let service = service_name()?;
    let loaded = is_loaded(&service);
    if !path.exists() {
        if !loaded {
            return Ok("No service is installed; nothing to remove.".into());
        }
        run_tool("launchctl", &["bootout", &service])?;
        return Ok("No file was present; the loaded agent was stopped.".into());
    }
    let stopped =
        if loaded { run_tool("launchctl", &["bootout", &service]).map(|_| ()) } else { Ok(()) };
    fs::remove_file(&path).map_err(|err| format!("cannot remove {}: {err}", path.display()))?;
    stopped
        .map(|()| format!("Removed the service and its file {}.", path.display()))
        .map_err(|err| format!("removed the file {}, but stopping failed: {err}", path.display()))
}

pub fn status() -> Result<String, String> {
    let path = plist_path()?;
    if !path.exists() {
        return Ok("Not installed (off by default). Install with: yukioshi-agentd service install --data-dir <folder>".into());
    }
    let text = fs::read_to_string(&path)
        .map_err(|err| format!("cannot read {}: {err}", path.display()))?;
    let current = program_path().is_ok_and(|program| {
        text.contains(&format!("<string>{}</string>", xml(&program.to_string_lossy())))
    });
    let loaded = is_loaded(&service_name()?);
    let renew = if current {
        "up to date"
    } else {
        "renew: run `yukioshi-agentd service install --data-dir <folder>` again"
    };
    let mut lines = format!(
        "Installed: {}\nstate: {}\nprogram: {renew}",
        path.display(),
        if loaded { "loaded" } else { "not loaded" }
    );
    if let Some(data_dir) = plist_value(&text, "WorkingDirectory")
        && let Some(reason) = supervise::stop_reason(Path::new(&data_dir))?
    {
        lines += &format!("\nstopped by the program: {reason}");
    }
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_agent_starts_the_program_and_restarts_only_after_a_failure() {
        let text = plist_text(
            Path::new("/opt/yukioshi/yukioshi-agentd"),
            Path::new("/Users/me/yuki"),
            Some("/usr/bin"),
        );

        assert!(text.contains("<key>Label</key><string>dev.yukioshi.agentd</string>"));
        assert!(text.contains(
            "<key>ProgramArguments</key><array><string>/opt/yukioshi/yukioshi-agentd</string>\
             <string>--data-dir</string><string>/Users/me/yuki</string>\
             <string>--keep-running</string><string>--service</string></array>"
        ));
        assert!(
            text.contains("<key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict>")
        );
        assert!(text.contains("<key>ThrottleInterval</key><integer>30</integer>"));
        assert!(text.contains("<key>PATH</key><string>/usr/bin</string>"));
    }

    #[test]
    fn errors_at_a_start_go_to_the_start_log_and_nothing_else_is_logged() {
        let text = plist_text(Path::new("/opt/a"), Path::new("/Users/me/yuki"), None);

        assert!(text.contains("<key>StandardOutPath</key><string>/dev/null</string>"));
        let log = Path::new("/Users/me/yuki").join("agents").join("service-start.log");
        assert!(
            text.contains(&format!(
                "<key>StandardErrorPath</key><string>{}</string>",
                log.display()
            )),
            "{text}"
        );
        assert!(!text.contains("EnvironmentVariables"));
    }

    #[test]
    fn words_are_escaped_for_xml_and_read_back() {
        let text = plist_text(Path::new("/opt/a&b/<agentd>"), Path::new("/Users/me/x&y"), None);

        assert!(text.contains("<string>/opt/a&amp;b/&lt;agentd&gt;</string>"));
        assert_eq!(plist_value(&text, "WorkingDirectory").as_deref(), Some("/Users/me/x&y"));
    }
}
