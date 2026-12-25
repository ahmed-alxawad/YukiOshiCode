//! The only place that knows how executables are named on each system.

/// File names that a program name can have on this system, in the order to try.
#[cfg(windows)]
pub fn executable_names(name: &str) -> Vec<String> {
    let extensions = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
    std::iter::once(name.to_string())
        .chain(
            extensions.split(';').filter(|ext| !ext.is_empty()).map(|ext| format!("{name}{ext}")),
        )
        .collect()
}

#[cfg(not(windows))]
pub fn executable_names(name: &str) -> Vec<String> {
    vec![name.to_string()]
}
