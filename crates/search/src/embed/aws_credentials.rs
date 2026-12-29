//! AWS sign-in data for Bedrock, read from the same places the AWS SDK reads them, in the same order:
//! the environment first, then the shared credentials file for the profile.
//!
//! Sources this port does not support (SSO, `credential_process`, assumed roles, instance metadata) are not
//! skipped in silence: when the profile names one of them and no keys were found, the request is refused with a
//! message that says what to do. Messages never include a key or a token.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use yukioshi_ai::http::secret::Secret;
use yukioshi_ai::http::sigv4::Credentials;

use crate::error::{Error, Result};

const DEFAULT_REGION: &str = "us-east-1";
const DEFAULT_PROFILE: &str = "default";

/// Everything the chain reads from outside: environment variables and files. Tests pass a fake.
pub trait Environment {
    fn var(&self, name: &str) -> Option<String>;
    fn home_dir(&self) -> Option<PathBuf>;
    fn read_to_string(&self, path: &Path) -> Option<String>;
}

/// The real environment of the process.
pub struct SystemEnvironment;

impl Environment for SystemEnvironment {
    fn var(&self, name: &str) -> Option<String> {
        std::env::var(name).ok().filter(|value| !value.is_empty())
    }

    fn home_dir(&self) -> Option<PathBuf> {
        self.var("HOME").or_else(|| self.var("USERPROFILE")).map(PathBuf::from)
    }

    fn read_to_string(&self, path: &Path) -> Option<String> {
        std::fs::read_to_string(path).ok()
    }
}

/// The profile name: the configured one, else `AWS_PROFILE`, else `default`.
pub fn profile_name(configured: Option<&str>, env: &dyn Environment) -> String {
    configured
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .or_else(|| env.var("AWS_PROFILE"))
        .unwrap_or_else(|| DEFAULT_PROFILE.to_string())
}

/// The region: the configured one, else `AWS_REGION`, else the profile's region, else `AWS_DEFAULT_REGION`,
/// else `us-east-1`.
pub fn resolve_region(configured: Option<&str>, profile: &str, env: &dyn Environment) -> String {
    let profile_region =
        config_section(env, profile).and_then(|section| section.get("region").cloned());
    configured
        .filter(|region| !region.is_empty())
        .map(str::to_string)
        .or_else(|| env.var("AWS_REGION"))
        .or(profile_region)
        .or_else(|| env.var("AWS_DEFAULT_REGION"))
        .unwrap_or_else(|| DEFAULT_REGION.to_string())
}

/// The credentials for one profile, from the environment or the shared files. Fails closed when no keys are found.
pub fn resolve_credentials(
    env: &dyn Environment,
    region: &str,
    profile: &str,
) -> Result<Credentials> {
    if let Some(credentials) = environment_credentials(env, region)? {
        return Ok(credentials);
    }
    if let Some(credentials) = file_credentials(env, region, profile) {
        return Ok(credentials);
    }
    if let Some(reason) = unsupported_source(env, profile) {
        return Err(Error::AwsCredentials(reason));
    }
    Err(Error::AwsCredentials(format!(
        "no AWS keys were found for profile {profile}: set AWS_ACCESS_KEY_ID and AWS_SECRET_ACCESS_KEY, or add them to the shared credentials file"
    )))
}

fn environment_credentials(env: &dyn Environment, region: &str) -> Result<Option<Credentials>> {
    let access = env.var("AWS_ACCESS_KEY_ID");
    let secret = env.var("AWS_SECRET_ACCESS_KEY");
    match (access, secret) {
        (None, None) => Ok(None),
        (Some(access_key_id), Some(secret)) => Ok(Some(Credentials {
            region: region.to_string(),
            access_key_id,
            secret_access_key: Secret::new(secret),
            session_token: env.var("AWS_SESSION_TOKEN").map(Secret::new),
        })),
        _ => Err(Error::AwsCredentials(
            "AWS_ACCESS_KEY_ID and AWS_SECRET_ACCESS_KEY must be set together".to_string(),
        )),
    }
}

fn file_credentials(env: &dyn Environment, region: &str, profile: &str) -> Option<Credentials> {
    let section = shared_credentials_section(env, profile)?;
    let access_key_id = section.get("aws_access_key_id").filter(|value| !value.is_empty())?.clone();
    let secret = section.get("aws_secret_access_key").filter(|value| !value.is_empty())?.clone();
    Some(Credentials {
        region: region.to_string(),
        access_key_id,
        secret_access_key: Secret::new(secret),
        session_token: section
            .get("aws_session_token")
            .filter(|value| !value.is_empty())
            .cloned()
            .map(Secret::new),
    })
}

/// Names the source the profile uses when it is one this port does not read.
fn unsupported_source(env: &dyn Environment, profile: &str) -> Option<String> {
    let section = config_section(env, profile)?;
    let reason = if section.contains_key("sso_start_url") || section.contains_key("sso_session") {
        "uses AWS SSO, which this version does not read yet"
    } else if section.contains_key("credential_process") {
        "uses credential_process, which this version does not run yet"
    } else if section.contains_key("role_arn") {
        "assumes a role, which this version does not do yet"
    } else {
        return None;
    };
    Some(format!(
        "profile {profile} {reason}; use access keys in the shared credentials file or in the environment"
    ))
}

fn shared_credentials_section(
    env: &dyn Environment,
    profile: &str,
) -> Option<BTreeMap<String, String>> {
    let path = env
        .var("AWS_SHARED_CREDENTIALS_FILE")
        .map(PathBuf::from)
        .or_else(|| env.home_dir().map(|home| home.join(".aws").join("credentials")))?;
    let text = env.read_to_string(&path)?;
    parse_ini(&text).remove(profile)
}

/// The config file section of a profile. The default profile is `[default]`; others are `[profile name]`.
fn config_section(env: &dyn Environment, profile: &str) -> Option<BTreeMap<String, String>> {
    let path = env
        .var("AWS_CONFIG_FILE")
        .map(PathBuf::from)
        .or_else(|| env.home_dir().map(|home| home.join(".aws").join("config")))?;
    let text = env.read_to_string(&path)?;
    let mut sections = parse_ini(&text);
    if profile == DEFAULT_PROFILE {
        sections.remove(DEFAULT_PROFILE)
    } else {
        sections.remove(&format!("profile {profile}"))
    }
}

/// A small INI reader: `[section]` headers, `key = value` lines, `#` and `;` comments. A value is never printed.
pub fn parse_ini(text: &str) -> BTreeMap<String, BTreeMap<String, String>> {
    let mut sections: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    let mut current: Option<String> = None;
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|rest| rest.strip_suffix(']')) {
            let name = name.trim().to_string();
            sections.entry(name.clone()).or_default();
            current = Some(name);
            continue;
        }
        let (Some(section), Some((key, value))) = (current.as_ref(), line.split_once('=')) else {
            continue;
        };
        if let Some(values) = sections.get_mut(section) {
            values.insert(key.trim().to_string(), value.trim().to_string());
        }
    }
    sections
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct FakeEnv {
        vars: BTreeMap<String, String>,
        files: BTreeMap<PathBuf, String>,
    }

    impl FakeEnv {
        fn with(mut self, name: &str, value: &str) -> Self {
            self.vars.insert(name.to_string(), value.to_string());
            self
        }

        fn file(mut self, path: &str, text: &str) -> Self {
            self.files.insert(PathBuf::from(path), text.to_string());
            self
        }
    }

    impl Environment for FakeEnv {
        fn var(&self, name: &str) -> Option<String> {
            self.vars.get(name).cloned()
        }

        fn home_dir(&self) -> Option<PathBuf> {
            Some(PathBuf::from("/home/test-person"))
        }

        fn read_to_string(&self, path: &Path) -> Option<String> {
            self.files.get(path).cloned()
        }
    }

    const CREDENTIALS: &str = "[default]\naws_access_key_id = FILEKEY1\naws_secret_access_key = file-secret\n\n[work]\naws_access_key_id = WORKKEY2\naws_secret_access_key = work-secret\naws_session_token = work-token\n";
    const CONFIG: &str = "[default]\nregion = eu-central-1\n\n[profile sso-role]\nsso_start_url = https://example.invalid/start\nregion = eu-west-2\n\n[profile process]\ncredential_process = /usr/bin/none\n\n[profile assumed]\nrole_arn = arn:aws:iam::123456789012:role/example\nsource_profile = work\n";

    fn files() -> FakeEnv {
        FakeEnv::default()
            .file("/home/test-person/.aws/credentials", CREDENTIALS)
            .file("/home/test-person/.aws/config", CONFIG)
    }

    #[test]
    fn environment_keys_win_over_the_files() {
        let env =
            files().with("AWS_ACCESS_KEY_ID", "ENVKEY").with("AWS_SECRET_ACCESS_KEY", "env-secret");

        let credentials = resolve_credentials(&env, "us-east-1", "default").expect("credentials");

        assert_eq!(credentials.access_key_id, "ENVKEY");
        assert_eq!(credentials.secret_access_key.expose(), "env-secret");
        assert!(credentials.session_token.is_none());
    }

    #[test]
    fn environment_session_token_is_used_when_present() {
        let env = files()
            .with("AWS_ACCESS_KEY_ID", "ENVKEY")
            .with("AWS_SECRET_ACCESS_KEY", "env-secret")
            .with("AWS_SESSION_TOKEN", "env-token");

        let credentials = resolve_credentials(&env, "us-east-1", "default").expect("credentials");

        assert_eq!(credentials.session_token.as_ref().map(Secret::expose), Some("env-token"));
    }

    #[test]
    fn a_lone_access_key_is_refused_without_printing_it() {
        let env = FakeEnv::default().with("AWS_ACCESS_KEY_ID", "ENVKEY");

        let error = resolve_credentials(&env, "us-east-1", "default").expect_err("refused");

        assert!(error.to_string().contains("must be set together"));
        assert!(!error.to_string().contains("ENVKEY"));
    }

    #[test]
    fn the_shared_file_supplies_the_named_profile() {
        let credentials = resolve_credentials(&files(), "eu-west-1", "work").expect("credentials");

        assert_eq!(credentials.access_key_id, "WORKKEY2");
        assert_eq!(credentials.region, "eu-west-1");
        assert_eq!(credentials.session_token.as_ref().map(Secret::expose), Some("work-token"));
    }

    #[test]
    fn the_profile_comes_from_the_setting_then_aws_profile_then_default() {
        let env = files().with("AWS_PROFILE", "work");
        assert_eq!(profile_name(None, &env), "work");
        assert_eq!(profile_name(Some("default"), &env), "default");
        assert_eq!(profile_name(None, &files()), "default");
    }

    #[test]
    fn sso_and_process_profiles_are_refused_with_a_reason() {
        let sso = resolve_credentials(&files(), "us-east-1", "sso-role").expect_err("refused");
        assert!(sso.to_string().contains("AWS SSO"));
        let process = resolve_credentials(&files(), "us-east-1", "process").expect_err("refused");
        assert!(process.to_string().contains("credential_process"));
        let assumed = resolve_credentials(&files(), "us-east-1", "assumed").expect_err("refused");
        assert!(assumed.to_string().contains("role"));
    }

    #[test]
    fn a_profile_without_keys_says_what_to_add() {
        let error = resolve_credentials(&files(), "us-east-1", "nobody").expect_err("refused");
        assert!(error.to_string().contains("no AWS keys were found for profile nobody"));
    }

    #[test]
    fn region_order_is_setting_then_environment_then_profile_then_default() {
        let env = files().with("AWS_REGION", "ap-south-1");
        assert_eq!(resolve_region(Some("sa-east-1"), "default", &env), "sa-east-1");
        assert_eq!(resolve_region(None, "default", &env), "ap-south-1");
        assert_eq!(resolve_region(None, "default", &files()), "eu-central-1");
        assert_eq!(resolve_region(None, "nobody", &FakeEnv::default()), "us-east-1");
    }

    #[test]
    fn ini_reader_skips_comments_and_keeps_sections() {
        let sections = parse_ini("# note\n[a]\nk = v = w\n; x\n\n[b]\nz=1\n");
        assert_eq!(sections["a"]["k"], "v = w");
        assert_eq!(sections["b"]["z"], "1");
    }
}
