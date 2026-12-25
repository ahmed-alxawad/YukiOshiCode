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
}
