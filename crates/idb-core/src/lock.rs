use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// Exclusive process-level writer lease represented by an atomic create-new file.
/// The lease is removed when Database is dropped. After an unclean process crash,
/// an operator must inspect and remove the stale `idb.writer.lock` file.
pub(crate) struct WriterLock {
    path: PathBuf,
    file: Option<File>,
}

impl WriterLock {
    pub(crate) fn acquire_at(path: &Path) -> io::Result<Self> {
        let path = path.to_path_buf();
        let mut file = OpenOptions::new().write(true).create_new(true).open(&path)
            .map_err(|error| {
                if error.kind() == io::ErrorKind::AlreadyExists {
                    io::Error::new(io::ErrorKind::WouldBlock,
                        "IDB writer lock already exists; another process may own this database, or a stale lock needs operator inspection")
                } else { error }
            })?;
        if let Err(error) = writeln!(file, "pid={}", std::process::id()).and_then(|_| file.sync_all()) {
            let _ = std::fs::remove_file(&path);
            return Err(error);
        }
        Ok(Self { path, file: Some(file) })
    }
}

impl Drop for WriterLock {
    fn drop(&mut self) {
        // Close the handle before unlinking: Windows does not permit deleting an
        // open file under the default sharing mode.
        self.file.take();
        // Best effort: OS process cleanup is not guaranteed after power loss.
        let _ = std::fs::remove_file(&self.path);
    }
}
