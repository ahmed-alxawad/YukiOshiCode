//! The log file. It never grows beyond its limit: the full one is kept as `.1`, older ones are
//! dropped. Every line is masked.

use std::{
    fs::{File, OpenOptions},
    io::{self, Write},
    path::PathBuf,
    sync::{Arc, Mutex},
};

use tracing_subscriber::fmt::MakeWriter;

use crate::mask::Masker;

pub const LIMIT: u64 = 5 * 1024 * 1024;

/// The flag that makes an open fail on a link instead of following it.
#[cfg(target_os = "linux")]
const O_NOFOLLOW: i32 = 0o400000;
#[cfg(all(unix, not(target_os = "linux")))]
const O_NOFOLLOW: i32 = 0x0100;

struct LogFile {
    path: PathBuf,
    file: File,
    size: u64,
    limit: u64,
}

impl LogFile {
    fn open(path: PathBuf, limit: u64) -> io::Result<Self> {
        let mut options = OpenOptions::new();
        options.create(true).append(true);
        // The log may name programs and folders, so only the owner reads it.
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
            // A link at the log's place is refused, not followed: the log would go elsewhere.
            options.custom_flags(O_NOFOLLOW);
        }
        // Windows renames a file only when every open handle allows it, and this one is renamed
        // while it is open.
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            const READ_WRITE_DELETE: u32 = 0x1 | 0x2 | 0x4;
            options.share_mode(READ_WRITE_DELETE);
        }
        let file = options.open(&path)?;
        let size = file.metadata()?.len();
        Ok(Self { path, file, size, limit })
    }

    fn write(&mut self, line: &[u8]) -> io::Result<()> {
        if self.size > 0 && self.size + line.len() as u64 > self.limit {
            let mut old = self.path.clone().into_os_string();
            old.push(".1");
            std::fs::rename(&self.path, old)?;
            *self = Self::open(self.path.clone(), self.limit)?;
        }
        self.file.write_all(line)?;
        self.size += line.len() as u64;
        Ok(())
    }
}

#[derive(Clone)]
pub struct Log {
    file: Arc<Mutex<LogFile>>,
    masker: Arc<Masker>,
}

impl Log {
    pub fn open(path: PathBuf, limit: u64, masker: Arc<Masker>) -> io::Result<Self> {
        let file = Arc::new(Mutex::new(LogFile::open(path, limit)?));
        Ok(Self { file, masker })
    }
}

/// `tracing` writes one whole record with each call.
impl Write for Log {
    fn write(&mut self, record: &[u8]) -> io::Result<usize> {
        let masked = self.masker.text(&String::from_utf8_lossy(record));
        let mut file = self.file.lock().map_err(|_| io::Error::other("the log lock is broken"))?;
        file.write(masked.as_bytes())?;
        Ok(record.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for Log {
    type Writer = Log;

    fn make_writer(&'a self) -> Log {
        self.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_log_stays_within_its_limit_and_is_masked() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("agentd.log");
        let mut log = Log::open(path.clone(), 100, Arc::new(Masker::new().unwrap())).unwrap();
        for _ in 0..20 {
            log.write_all(b"token=abcdefghijklmnop and more text\n").unwrap();
        }
        let now = std::fs::read_to_string(&path).unwrap();
        assert!(now.len() <= 100 && !now.contains("abcdefgh"), "{now}");
        assert!(folder.path().join("agentd.log.1").exists());
    }

    #[cfg(unix)]
    #[test]
    fn the_log_file_is_for_the_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("agentd.log");
        LogFile::open(path.clone(), LIMIT).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_at_the_log_place_is_refused_and_never_followed() {
        let dir = tempfile::tempdir().unwrap();
        let elsewhere = dir.path().join("elsewhere.txt");
        std::fs::write(&elsewhere, "kept\n").unwrap();
        let path = dir.path().join("agentd.log");
        std::os::unix::fs::symlink(&elsewhere, &path).unwrap();
        assert!(LogFile::open(path, LIMIT).is_err());
        assert_eq!(std::fs::read_to_string(&elsewhere).unwrap(), "kept\n");
    }
}
