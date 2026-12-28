//! The operating system a rule is evaluated for.
//!
//! Some matches depend on the system: Windows compares names without case, and macOS compares file paths without case.
//! The platform is a value, not a compile-time switch, so the same rules give the same answer on every computer.

/// An operating system whose naming rules apply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Linux,
    Darwin,
    Windows,
}

impl Platform {
    /// The platform this program was built for.
    pub fn current() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::Darwin
        } else {
            Self::Linux
        }
    }

    /// Windows compares action names and most names without case.
    pub fn is_windows(self) -> bool {
        self == Self::Windows
    }

    /// macOS and Windows volumes ignore case in file paths by default.
    pub fn ignores_path_case_by_default(self) -> bool {
        matches!(self, Self::Darwin | Self::Windows)
    }
}

impl Default for Platform {
    fn default() -> Self {
        Self::current()
    }
}
