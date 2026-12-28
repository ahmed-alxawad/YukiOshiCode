//! Linux: the backend as a systemd user unit, started with `systemctl --user`. Herdr's
//! `platform/systemd.rs` starts transient units for its own cores, so only its unit options were
//! used as a guide here; no code was copied.

use std::{
    fs,
    path::{Path, PathBuf},
};

use super::{program_path, refuse_temporary, run_tool, search_path, tool_answer, write_file};

const UNIT: &str = "yukioshi-agentd.service";

/// The unit text. It holds the program path, the data folder and the PATH, and nothing secret:
/// the program reads its settings and keys from its own files.
pub fn unit_text(program: &Path, data_dir: &Path, search_path: Option<&str>) -> String {
    let mut text = format!(
        "# Written by yukioshi-agentd {}. Written again by `yukioshi-agentd service install`.\n",
        env!("CARGO_PKG_VERSION")
    );
    text += "[Unit]\nDescription=YukiOshi Code agent backend\n";
    // Five failed starts in ten minutes end the restarts; the pause between them grows to five minutes.
    text += "StartLimitIntervalSec=600\nStartLimitBurst=5\n\n[Service]\n";
    text += &format!(
        "ExecStart={} --data-dir {} --keep-running\n",
        quote(&program.to_string_lossy()),
        quote(&data_dir.to_string_lossy())
    );
    if let Some(path) = search_path {
        text += &format!("Environment={}\n", quote(&format!("PATH={path}")));
    }
    text += &format!("WorkingDirectory={}\n", escape(&data_dir.to_string_lossy()));
    text += "Restart=on-failure\nRestartSec=5\nRestartSteps=5\nRestartMaxDelaySec=300\n";
    text += "NoNewPrivileges=yes\nStandardOutput=journal\nStandardError=journal\n\n";
    text += "[Install]\nWantedBy=default.target\n";
    text
}

/// A word in double quotes, with the characters that systemd would otherwise expand escaped.
fn quote(word: &str) -> String {
    let escaped = word.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{}\"", escape(&escaped))
}

fn escape(word: &str) -> String {
    word.replace('$', "$$").replace('%', "%%")
}

fn unit_dir() -> Result<PathBuf, String> {
    let config = match std::env::var_os("XDG_CONFIG_HOME") {
        Some(dir) if Path::new(&dir).is_absolute() => PathBuf::from(dir),
        _ => PathBuf::from(std::env::var_os("HOME").ok_or("HOME is not set")?).join(".config"),
    };
    Ok(config.join("systemd/user"))
}

fn systemctl(args: &[&str]) -> Result<String, String> {
    let mut all = vec!["--user"];
    all.extend_from_slice(args);
    run_tool("systemctl", &all).map_err(|err| format!("{err} (is systemd running for this user?)"))
}

pub fn install(data_dir: &Path) -> Result<String, String> {
    let program = program_path()?;
    refuse_temporary(&program)?;
    let path = unit_dir()?.join(UNIT);
    let search = search_path()?;
    write_file(&path, &unit_text(&program, data_dir, search.as_deref()))?;
    let started = systemctl(&["daemon-reload"])
        .and_then(|_| systemctl(&["enable", UNIT]))
        .and_then(|_| systemctl(&["restart", UNIT]));
    if let Err(message) = started {
        // A unit that cannot start is removed again, so that nothing is left behind.
        return Err(match fs::remove_file(&path) {
            Ok(()) => format!("the service did not start, its unit was removed again: {message}"),
            Err(err) => format!("{message}; the unit {} is still there: {err}", path.display()),
        });
    }
    let user = std::env::var("USER").unwrap_or_else(|_| "<your user>".into());
    Ok(format!(
        "Installed the agent backend as a systemd user service.\n\
         unit: {}\n\
         runs: {} --data-dir {} --keep-running\n\
         It runs while you are logged in. To keep it running without a login, run once:\n\
         loginctl enable-linger {user}\n\
         (not done by this command). Remove it with: yukioshi-agentd service remove",
        path.display(),
        program.display(),
        data_dir.display(),
    ))
}

/// Works also when the unit file is gone but systemd still runs the service, and when the program
/// is gone: the file is removed in any case.
pub fn remove() -> Result<String, String> {
    let path = unit_dir()?.join(UNIT);
    if !path.exists() {
        let stopped = systemctl(&["disable", "--now", UNIT]).is_ok();
        return Ok(if stopped {
            "No unit file was present; the loaded service was stopped.".into()
        } else {
            "No service is installed; nothing to remove.".into()
        });
    }
    let stopped = systemctl(&["disable", "--now", UNIT]);
    fs::remove_file(&path).map_err(|err| format!("cannot remove {}: {err}", path.display()))?;
    let reloaded = systemctl(&["daemon-reload"]);
    stopped
        .and(reloaded)
        .map(|_| format!("Removed the service and its unit {}.", path.display()))
        .map_err(|err| format!("removed the unit {}, but: {err}", path.display()))
}

pub fn status() -> Result<String, String> {
    let path = unit_dir()?.join(UNIT);
    if !path.exists() {
        return Ok("Not installed (off by default). Install with: yukioshi-agentd service install --data-dir <folder>".into());
    }
    let text = fs::read_to_string(&path)
        .map_err(|err| format!("cannot read {}: {err}", path.display()))?;
    let current = program_path().is_ok_and(|program| {
        text.contains(&format!("ExecStart={}", quote(&program.to_string_lossy())))
    });
    let version = format!("yukioshi-agentd {}", env!("CARGO_PKG_VERSION"));
    let written_by_this = text.lines().next().is_some_and(|line| line.contains(&version));
    let renew = if current && written_by_this {
        "up to date".to_owned()
    } else {
        "renew: run `yukioshi-agentd service install --data-dir <folder>` again".to_owned()
    };
    Ok(format!(
        "Installed: {}\nenabled: {}\nactive: {}\nunit: {renew}",
        path.display(),
        tool_answer("systemctl", &["--user", "is-enabled", UNIT]),
        tool_answer("systemctl", &["--user", "is-active", UNIT]),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_for(program: &str, data_dir: &str) -> String {
        unit_text(Path::new(program), Path::new(data_dir), Some("/usr/bin:/home/me/bin"))
    }

    #[test]
    fn the_unit_starts_the_program_for_its_folder_and_restarts_with_limits() {
        let text = text_for("/opt/yukioshi/yukioshi-agentd", "/home/me/yukioshi");

        assert!(text.contains(
            "ExecStart=\"/opt/yukioshi/yukioshi-agentd\" --data-dir \"/home/me/yukioshi\" --keep-running\n"
        ));
        assert!(text.contains("Restart=on-failure\n"));
        assert!(text.contains("RestartSteps=5\nRestartMaxDelaySec=300\n"));
        assert!(text.contains("StartLimitIntervalSec=600\nStartLimitBurst=5\n"));
        assert!(text.contains("Environment=\"PATH=/usr/bin:/home/me/bin\"\n"));
        assert!(text.contains("WantedBy=default.target\n"));
    }

    #[test]
    fn words_with_spaces_or_systemd_specifiers_are_escaped() {
        let text = text_for("/opt/my tools/agentd", "/home/me/100%$ folder");

        assert!(text.contains("ExecStart=\"/opt/my tools/agentd\""));
        assert!(text.contains("\"/home/me/100%%$$ folder\""));
        assert!(text.contains("WorkingDirectory=/home/me/100%%$$ folder\n"));
    }

    #[test]
    fn no_path_means_no_environment_line() {
        let text = unit_text(Path::new("/opt/a"), Path::new("/home/me/y"), None);

        assert!(!text.contains("Environment="));
    }
}
