//! Decides, from an object directory listing, whether an MSYS runtime made by a program outside
//! the sandbox is present. The Windows calls that feed it are in windows/msys.rs. This part has
//! no Windows calls, so its tests run on any system.

use anyhow::Result;
use anyhow::anyhow;

/// Listings longer than this are not read further: the check then reports that it failed.
pub const MAX_ENTRIES: usize = 100_000;

const RUNTIME_PREFIXES: [&str; 2] = ["msys-", "cygwin"];

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Clear,
    /// A runtime exists that the sandbox cannot write to, so one made outside is running.
    RunsOutside,
}

/// Reads the entries with `next_name` (None at the end) and asks `is_writable` for each runtime
/// name. The first runtime name the sandbox cannot write to decides the outcome.
pub fn decide(
    max_entries: usize,
    mut next_name: impl FnMut() -> Result<Option<String>>,
    mut is_writable: impl FnMut(&str) -> Result<bool>,
) -> Result<Outcome> {
    let mut seen = 0usize;
    while let Some(name) = next_name()? {
        seen += 1;
        if seen > max_entries {
            return Err(anyhow!("the object directory lists more than {max_entries} entries"));
        }
        if !is_runtime_name(&name) {
            continue;
        }
        if !is_writable(&name)? {
            return Ok(Outcome::RunsOutside);
        }
    }
    Ok(Outcome::Clear)
}

fn is_runtime_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    RUNTIME_PREFIXES.iter().any(|prefix| lower.starts_with(prefix))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// A listing that gives the names in order, then the end.
    fn listing(names: &[&str]) -> impl FnMut() -> Result<Option<String>> {
        let mut names: Vec<String> = names.iter().rev().map(|name| name.to_string()).collect();
        move || Ok(names.pop())
    }

    fn writable(_: &str) -> Result<bool> {
        Ok(true)
    }

    fn denied(_: &str) -> Result<bool> {
        Ok(false)
    }

    #[test]
    fn an_empty_listing_is_clear() {
        let outcome = decide(MAX_ENTRIES, listing(&[]), denied).unwrap();
        assert_eq!(outcome, Outcome::Clear);
    }

    #[test]
    fn a_runtime_the_sandbox_cannot_write_to_means_one_runs_outside() {
        let outcome = decide(MAX_ENTRIES, listing(&["msys-2.0S5-1888"]), denied).unwrap();
        assert_eq!(outcome, Outcome::RunsOutside);
    }

    #[test]
    fn a_runtime_the_sandbox_can_write_to_was_made_by_a_sandboxed_program() {
        let outcome = decide(MAX_ENTRIES, listing(&["msys-2.0S5-1888"]), writable).unwrap();
        assert_eq!(outcome, Outcome::Clear);
    }

    #[test]
    fn other_names_are_never_asked_about() {
        let asked = Cell::new(0);
        let is_writable = |_: &str| {
            asked.set(asked.get() + 1);
            Ok(false)
        };
        let names = ["BaseNamedObjects", "Global", "ShellNameMap", "msysless"];
        let outcome = decide(MAX_ENTRIES, listing(&names), is_writable).unwrap();
        // "msysless" starts with "msys" but not with "msys-", so it is not a runtime name.
        assert_eq!(outcome, Outcome::Clear);
        assert_eq!(asked.get(), 0);
    }

    #[test]
    fn prefixes_are_matched_without_regard_to_case() {
        let outcome = decide(MAX_ENTRIES, listing(&["MSYS-2.0S5-1"]), denied).unwrap();
        assert_eq!(outcome, Outcome::RunsOutside);
        let outcome = decide(MAX_ENTRIES, listing(&["Cygwin1.1"]), denied).unwrap();
        assert_eq!(outcome, Outcome::RunsOutside);
    }

    #[test]
    fn the_first_outside_runtime_ends_the_listing() {
        let names = ["msys-a", "msys-b", "msys-c"];
        let mut source = listing(&names);
        let asked = Cell::new(0);
        let is_writable = |_: &str| {
            asked.set(asked.get() + 1);
            Ok(false)
        };
        let outcome = decide(MAX_ENTRIES, &mut source, is_writable).unwrap();
        assert_eq!(outcome, Outcome::RunsOutside);
        assert_eq!(asked.get(), 1);
    }

    #[test]
    fn a_listing_that_never_ends_fails_after_the_limit() {
        // Like a broken enumeration that keeps returning the same entry.
        let endless = || Ok(Some("explorer".to_string()));
        let error = decide(10, endless, denied).unwrap_err();
        assert!(error.to_string().contains("more than 10 entries"), "{error}");
    }

    #[test]
    fn a_failed_listing_is_reported_not_hidden() {
        let failing = || Err(anyhow!("status 0xc0000008"));
        let error = decide(MAX_ENTRIES, failing, denied).unwrap_err();
        assert!(error.to_string().contains("0xc0000008"), "{error}");
    }

    #[test]
    fn a_failed_open_is_reported_not_hidden() {
        let failing = |_: &str| Err(anyhow!("status 0xc0000001"));
        let error = decide(MAX_ENTRIES, listing(&["msys-1"]), failing).unwrap_err();
        assert!(error.to_string().contains("0xc0000001"), "{error}");
    }
}
