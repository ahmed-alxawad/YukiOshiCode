//! The JSON settings. Whatever this program cannot enforce is rejected here.

use anyhow::Context;
use anyhow::Result;
use anyhow::bail;
use anyhow::ensure;
use serde::Deserialize;
use std::io::Read;
use std::path::Path;
use std::path::PathBuf;

const MAX_SETTINGS_BYTES: u64 = 1024 * 1024;

/// Every field is required: a forgotten one must not quietly mean "allow".
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    /// Folders the command may write to. Empty means it may write to none.
    pub writable: Vec<PathBuf>,
    /// Folders the command must not be able to read.
    hidden: Vec<PathBuf>,
    network: Network,
}

#[derive(Debug, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Network {
    Allow,
    Deny,
}

/// Reads, checks and resolves the settings. The returned folders exist and are canonical.
pub fn load(file: &Path) -> Result<Settings> {
    let mut json = String::new();
    std::fs::File::open(file)
        .and_then(|open| open.take(MAX_SETTINGS_BYTES + 1).read_to_string(&mut json))
        .with_context(|| format!("cannot read the settings file {}", file.display()))?;
    ensure!(json.len() as u64 <= MAX_SETTINGS_BYTES, "the settings file is larger than 1 MiB");
    let mut settings = parse(&json)?;
    settings.writable =
        settings.writable.iter().map(|folder| resolve(folder)).collect::<Result<_>>()?;
    Ok(settings)
}

fn parse(json: &str) -> Result<Settings> {
    let settings: Settings = serde_json::from_str(json).context("invalid settings")?;
    // Both need a second user account and firewall rules, which take administrator rights.
    if !settings.hidden.is_empty() {
        bail!(
            "\"hidden\" cannot be enforced without the administrator setup, which this \
             program does not have; pass an empty list to run without hidden folders"
        );
    }
    if settings.network == Network::Deny {
        bail!(
            "\"network\": \"deny\" cannot be enforced without the administrator setup, which \
             this program does not have; pass \"allow\" to run with network access"
        );
    }
    Ok(settings)
}

fn resolve(folder: &Path) -> Result<PathBuf> {
    let shown = folder.display();
    ensure!(folder.is_absolute(), "writable folder {shown} is not an absolute path");
    let resolved = folder
        .canonicalize()
        .with_context(|| format!("writable folder {shown} cannot be opened"))?;
    // A command controls what is in its writable folders, so a link on the way could make a
    // later run open up another place. Checked after resolving, so that a late swap shows.
    for part in folder.ancestors().filter(|part| part.parent().is_some()) {
        let link = part
            .symlink_metadata()
            .with_context(|| format!("cannot inspect {}", part.display()))?
            .is_symlink();
        ensure!(
            !link,
            "writable folder {shown} is reached through a link or junction ({}); name the real \
             folder instead",
            part.display()
        );
    }
    ensure!(resolved.is_dir(), "writable folder {shown} is not a folder");
    ensure!(resolved.parent().is_some(), "writable folder {shown} is a whole drive");
    Ok(resolved)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn json(writable: &str, hidden: &str, network: &str) -> String {
        format!(r#"{{"writable":{writable},"hidden":{hidden},"network":"{network}"}}"#)
    }

    fn error(json: &str) -> String {
        format!("{:#}", parse(json).unwrap_err())
    }

    #[test]
    fn accepts_what_can_be_enforced() {
        assert!(parse(&json("[]", "[]", "allow")).is_ok());
    }

    #[test]
    fn refuses_hidden_folders() {
        assert!(error(&json("[]", r#"["C:\\secret"]"#, "allow")).contains("\"hidden\""));
    }

    #[test]
    fn refuses_to_deny_the_network() {
        assert!(error(&json("[]", "[]", "deny")).contains("\"deny\""));
    }

    #[test]
    fn refuses_missing_misspelled_and_unknown_values() {
        assert!(parse(r#"{"writable":[],"network":"allow"}"#).is_err());
        assert!(parse(r#"{"writable":[],"hidden":[],"network":"allow","hiden":[]}"#).is_err());
        assert!(parse(&json("[]", "[]", "proxy")).is_err());
        assert!(parse("").is_err());
    }

    #[test]
    fn resolves_only_existing_absolute_folders_below_a_drive() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("file");
        std::fs::write(&file, "").unwrap();
        assert_eq!(resolve(folder.path()).unwrap(), folder.path().canonicalize().unwrap());
        assert!(resolve(Path::new("relative")).is_err());
        assert!(resolve(&folder.path().join("missing")).is_err());
        assert!(resolve(&file).is_err());
        let drive = folder.path().ancestors().last().unwrap();
        assert!(resolve(drive).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn refuses_a_link_and_anything_behind_one() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(folder.path().join("target/below")).unwrap();
        let link = folder.path().join("link");
        std::os::unix::fs::symlink(folder.path().join("target"), &link).unwrap();
        assert!(resolve(&link).is_err());
        assert!(resolve(&link.join("below")).is_err());
    }
}
