use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::PathBuf;

/// Keeps one previous log and rotates before the next write exceeds the cap.
pub struct LogFile {
    path: PathBuf,
    old: PathBuf,
    limit: u64,
    size: u64,
    file: Option<File>,
}

impl LogFile {
    pub fn open(path: PathBuf, old: PathBuf, limit: u64) -> io::Result<Self> {
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        let size = file.metadata()?.len();
        Ok(Self { path, old, limit, size, file: Some(file) })
    }

    fn rotate(&mut self) -> io::Result<()> {
        self.file.take();
        match std::fs::rename(&self.path, &self.old) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        self.size = 0;
        Ok(())
    }
}

impl Write for LogFile {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.len() as u64 > self.limit { return Ok(buf.len()); }
        if self.size.saturating_add(buf.len() as u64) > self.limit { self.rotate()?; }
        if self.file.is_none() {
            self.file = Some(OpenOptions::new().create(true).append(true).open(&self.path)?);
        }
        let written = self.file.as_mut().unwrap().write(buf)?;
        self.size += written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.as_mut().map_or(Ok(()), Write::flush)
    }
}
