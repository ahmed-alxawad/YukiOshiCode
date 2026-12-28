//! The AppContainer of a job on Windows. Its name comes from the job's endpoint, so the server of the
//! endpoint and the launcher of the program name the same container without telling each other.

use std::path::Path;

/// The longest name Windows takes for an AppContainer profile.
const MAX_NAME: usize = 64;

/// How many programs of one job can run at once, each in a container of its own.
const SLOTS: usize = 8;

/// The containers of one job, one for each program that runs at the same time: the job's name and a
/// counter. The job's pipe names all of them; a launcher takes the first that is free. The names are
/// fixed, so a profile left by a crash is found and removed by the next launch.
pub fn job_container_slots(base: &str) -> Vec<String> {
    (0..SLOTS).map(|slot| format!("{base}.{slot}")).collect()
}

/// The container name for the job endpoint at `endpoint`: `yk.` and the end of the file name, which
/// holds the random part. None for a path without a usable file name.
pub fn job_container_name(endpoint: &Path) -> Option<String> {
    let stem = endpoint.file_stem()?.to_str()?;
    let kept: Vec<char> = stem.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
    // Two characters stay free for the slot's `.n`.
    let start = kept.len().saturating_sub(MAX_NAME - "yk..n".len());
    (!kept.is_empty()).then(|| format!("yk.{}", kept[start..].iter().collect::<String>()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_job_has_distinct_slot_names_that_fit() {
        let base = job_container_name(Path::new(&format!("{}.sock", "a".repeat(90)))).unwrap();
        let slots = job_container_slots(&base);
        assert_eq!(slots.len(), 8);
        assert!(slots.iter().all(|name| name.len() <= MAX_NAME && name.starts_with(&base)));
        assert_eq!(slots.iter().collect::<std::collections::HashSet<_>>().len(), 8);
    }

    #[test]
    fn the_name_keeps_the_random_end_and_only_plain_characters() {
        let name = job_container_name(Path::new("jobs/job-1/job-1-abc123.sock")).unwrap();
        assert_eq!(name, "yk.job-1-abc123");
        let long = format!("jobs/{}-END.sock", "x y!".repeat(40));
        let name = job_container_name(Path::new(&long)).unwrap();
        assert!(name.len() == 62 && name.ends_with("-END") && !name.contains(' '), "{name}");
        assert_eq!(job_container_name(Path::new("/")), None);
    }
}
