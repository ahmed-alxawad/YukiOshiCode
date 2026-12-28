//! Finds the installed Chromium-based browser and builds the arguments it starts with.
//!
//! Brave, Chrome, Chromium and Edge share these switches; only the places where they are
//! installed differ. Nothing here starts a browser or touches a profile that the user uses.
//! Chromium skips the proxy for localhost by default; `<-loopback>` removes that default, so local
//! addresses also go through the proxy.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use thiserror::Error;

#[derive(Debug, Error)]
pub enum LaunchError {
    #[error(
        "no Brave, Chrome, Chromium or Edge was found; install one of them or name the program"
    )]
    NotFound,
}

/// The installed programs to try, in order of preference. `env` reads an environment variable;
/// it is a parameter so that tests can give their own.
pub fn candidates(os: &str, env: &dyn Fn(&str) -> Option<String>) -> Vec<PathBuf> {
    match os {
        "linux" => linux_candidates(env("PATH").as_deref()),
        "macos" => MACOS_PROGRAMS.iter().map(PathBuf::from).collect(),
        "windows" => windows_candidates(env),
        _ => Vec::new(),
    }
}

/// The first candidate that `is_program` accepts. The check is a parameter so that tests need no
/// real browser.
pub fn find_browser(
    os: &str,
    env: &dyn Fn(&str) -> Option<String>,
    is_program: &dyn Fn(&Path) -> bool,
) -> Result<PathBuf, LaunchError> {
    candidates(os, env).into_iter().find(|path| is_program(path)).ok_or(LaunchError::NotFound)
}

/// Program names looked up on the search path, after the fixed places.
const LINUX_NAMES: [&str; 8] = [
    "brave-browser",
    "brave",
    "google-chrome-stable",
    "google-chrome",
    "chromium",
    "chromium-browser",
    "microsoft-edge-stable",
    "microsoft-edge",
];

const LINUX_FIXED: [&str; 10] = [
    "/opt/brave.com/brave/brave",
    "/opt/google/chrome/chrome",
    "/snap/bin/chromium",
    "/usr/bin/chromium",
    "/usr/bin/chromium-browser",
    "/opt/microsoft/msedge/msedge",
    "/usr/bin/microsoft-edge-stable",
    "/usr/bin/microsoft-edge",
    "/usr/bin/brave-browser",
    "/usr/bin/google-chrome-stable",
];

const MACOS_PROGRAMS: [&str; 4] = [
    "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
    "/Applications/Chromium.app/Contents/MacOS/Chromium",
    "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
];

/// Fixed places first, then the names on the search path: a distribution's own package wins
/// over a copy that someone placed on the path.
fn linux_candidates(path: Option<&str>) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = LINUX_FIXED.iter().map(PathBuf::from).collect();
    for dir in std::env::split_paths(path.unwrap_or("")) {
        if !dir.is_absolute() {
            continue;
        }
        found.extend(LINUX_NAMES.iter().map(|name| dir.join(name)));
    }
    found
}

/// Brave first, then Chrome, Chromium and Edge. Each program may sit in the machine-wide or the
/// per-user installation folder.
fn windows_candidates(env: &dyn Fn(&str) -> Option<String>) -> Vec<PathBuf> {
    let roots: Vec<PathBuf> = ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"]
        .iter()
        .filter_map(|name| env(name))
        .map(PathBuf::from)
        .collect();
    let parts: [&[&str]; 4] = [
        &["BraveSoftware", "Brave-Browser", "Application", "brave.exe"],
        &["Google", "Chrome", "Application", "chrome.exe"],
        &["Chromium", "Application", "chrome.exe"],
        &["Microsoft", "Edge", "Application", "msedge.exe"],
    ];
    parts
        .iter()
        .flat_map(|parts| {
            roots
                .iter()
                .map(move |root| parts.iter().fold(root.clone(), |path, part| path.join(part)))
        })
        .collect()
}

/// How the browser is told to talk DevTools over pipes. Windows has no fixed descriptors, so the
/// handle numbers are named; the supervisor fills them in when it starts the program.
fn pipe_argument() -> String {
    if cfg!(windows) {
        format!(
            "--remote-debugging-io-pipes={},{}",
            yukioshi_agent_supervisor::PIPE_READ_PLACEHOLDER,
            yukioshi_agent_supervisor::PIPE_WRITE_PLACEHOLDER
        )
    } else {
        "--remote-debugging-pipe".to_owned()
    }
}

/// Switches of a browser that the backend starts for one session.
///
/// `--remote-debugging-pipe` takes the DevTools connection over fd 3 and 4, so no port is open.
/// A profile folder of its own keeps the user's profile out of reach. QUIC and WebRTC are kept
/// off the proxy's path: their UDP traffic would not go through it.
///
pub fn start_arguments(profile: &Path, proxy_server: &str, headless: bool) -> Vec<String> {
    let mut args = vec![
        pipe_argument(),
        format!("--user-data-dir={}", profile.display()),
        format!("--proxy-server={proxy_server}"),
        "--proxy-bypass-list=<-loopback>".to_owned(),
        "--disable-quic".to_owned(),
        "--force-webrtc-ip-handling-policy=disable_non_proxied_udp".to_owned(),
        // No look-ups of host names ahead of time: they would not go through the proxy's checks.
        "--dns-prefetch-disable".to_owned(),
        "--no-first-run".to_owned(),
        "--no-default-browser-check".to_owned(),
        "--disable-sync".to_owned(),
        "--disable-extensions".to_owned(),
        "--disable-background-networking".to_owned(),
        // A back step must load the page again, so that its load event tells when it is ready.
        "--disable-back-forward-cache".to_owned(),
        "--disable-component-update".to_owned(),
        "--disable-dev-shm-usage".to_owned(),
    ];
    if headless {
        args.push("--headless=new".to_owned());
        args.push("--disable-gpu".to_owned());
    }
    args
}

/// Converts the start arguments to what the process spawner takes.
pub fn os_args(args: Vec<String>) -> Vec<OsString> {
    args.into_iter().map(OsString::from).collect()
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn env_of(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<String, String> =
            pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        move |name| map.get(name).cloned()
    }

    #[test]
    fn local_addresses_go_through_the_proxy() {
        let args = start_arguments(Path::new("/tmp/p"), "http://127.0.0.1:4321", false);
        assert!(args.contains(&"--proxy-server=http://127.0.0.1:4321".to_owned()));
        assert!(args.contains(&"--proxy-bypass-list=<-loopback>".to_owned()));
    }

    #[test]
    fn session_arguments_keep_the_user_profile_and_the_ports_out() {
        let args = start_arguments(Path::new("/work/profile"), "http://127.0.0.1:1", true);
        assert!(args.contains(&pipe_argument()));
        assert!(args.contains(&"--user-data-dir=/work/profile".to_owned()));
        assert!(args.contains(&"--disable-quic".to_owned()));
        assert!(
            args.contains(&"--force-webrtc-ip-handling-policy=disable_non_proxied_udp".to_owned())
        );
        assert!(args.contains(&"--dns-prefetch-disable".to_owned()));
        assert!(args.contains(&"--headless=new".to_owned()));
        assert!(!args.iter().any(|arg| arg.starts_with("--remote-debugging-port")));
        assert!(!args.iter().any(|arg| arg == "--no-sandbox"));
    }

    #[test]
    fn headed_start_has_no_headless_switch() {
        let args = start_arguments(Path::new("/work/profile"), "http://127.0.0.1:1", false);
        assert!(!args.iter().any(|arg| arg.starts_with("--headless")));
    }

    #[test]
    fn linux_search_prefers_fixed_places_then_the_path() {
        let env = env_of(&[("PATH", "/usr/local/bin:relative:/usr/bin")]);
        let found = candidates("linux", &env);
        assert_eq!(found[0], PathBuf::from("/opt/brave.com/brave/brave"));
        let on_path = found.iter().position(|p| p == Path::new("/usr/local/bin/brave-browser"));
        assert!(on_path.is_some_and(|index| index > LINUX_FIXED.len() - 1));
        assert!(!found.iter().any(|p| p.starts_with("relative")));
    }

    #[test]
    fn first_installed_program_wins() {
        let env = env_of(&[]);
        let only_chromium = |path: &Path| path == Path::new("/usr/bin/chromium");
        let found = find_browser("linux", &env, &only_chromium).expect("chromium is there");
        assert_eq!(found, PathBuf::from("/usr/bin/chromium"));
    }

    #[test]
    fn missing_browser_is_an_error_that_says_what_to_do() {
        let env = env_of(&[]);
        let none = |_: &Path| false;
        let error = find_browser("linux", &env, &none).expect_err("nothing is installed");
        assert!(error.to_string().contains("install one of them"));
    }

    #[test]
    fn windows_lists_brave_before_chrome_in_both_install_roots() {
        let env = env_of(&[
            ("ProgramFiles", "C:\\Program Files"),
            ("LOCALAPPDATA", "C:\\Users\\u\\AppData\\Local"),
        ]);
        let found = candidates("windows", &env);
        let brave = found.iter().position(|p| p.ends_with("brave.exe")).expect("brave is listed");
        let chrome =
            found.iter().position(|p| p.ends_with("chrome.exe")).expect("chrome is listed");
        assert!(brave < chrome);
        assert!(found.iter().any(|p| p.starts_with("C:\\Users\\u\\AppData\\Local")));
    }

    #[test]
    fn macos_lists_the_app_bundles() {
        let env = env_of(&[]);
        let found = candidates("macos", &env);
        assert!(
            found.iter().any(|p| p.ends_with("Google Chrome.app/Contents/MacOS/Google Chrome"))
        );
    }
}
