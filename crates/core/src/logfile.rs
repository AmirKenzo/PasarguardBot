use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

pub struct RotatingFile {
    path: PathBuf,
    max_bytes: u64,
    backups: u32,
    file: File,
    size: u64,
}

impl RotatingFile {
    pub fn open(path: PathBuf, max_bytes: u64, backups: u32) -> io::Result<Self> {
        let file = append(&path)?;
        let size = file.metadata()?.len();
        Ok(Self {
            path,
            max_bytes,
            backups,
            file,
            size,
        })
    }

    fn is_full(&self, incoming: usize) -> bool {
        self.max_bytes > 0
            && self.backups > 0
            && self.size > 0
            && self.size + incoming as u64 >= self.max_bytes
    }

    fn backup(&self, number: u32) -> PathBuf {
        let mut name = self.path.as_os_str().to_owned();
        name.push(format!(".{number}"));
        name.into()
    }

    fn rotate(&mut self) -> io::Result<()> {
        for number in (1..self.backups).rev() {
            let from = self.backup(number);
            if from.exists() {
                fs::rename(from, self.backup(number + 1))?;
            }
        }
        fs::rename(&self.path, self.backup(1))?;
        self.file = append(&self.path)?;
        self.size = 0;
        Ok(())
    }
}

fn append(path: &Path) -> io::Result<File> {
    OpenOptions::new().create(true).append(true).open(path)
}

impl Write for RotatingFile {
    fn write(&mut self, line: &[u8]) -> io::Result<usize> {
        // A failed rotation must not lose the line.
        if self.is_full(line.len())
            && let Err(err) = self.rotate()
        {
            eprintln!("could not rotate {}: {err}", self.path.display());
        }
        self.file.write_all(line)?;
        self.size += line.len() as u64;
        Ok(line.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_lines(max_bytes: u64, backups: u32, lines: &[&str]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let mut log = RotatingFile::open(dir.path().join("app.log"), max_bytes, backups).unwrap();
        for line in lines {
            log.write_all(line.as_bytes()).unwrap();
        }
        dir
    }

    fn read(dir: &tempfile::TempDir, name: &str) -> Option<String> {
        fs::read_to_string(dir.path().join(name)).ok()
    }

    #[test]
    fn keeps_the_newest_backups() {
        let dir = write_lines(8, 2, &["one__\n", "two__\n", "three\n", "four_\n"]);
        assert_eq!(read(&dir, "app.log").unwrap(), "four_\n");
        assert_eq!(read(&dir, "app.log.1").unwrap(), "three\n");
        assert_eq!(read(&dir, "app.log.2").unwrap(), "two__\n");
        assert_eq!(read(&dir, "app.log.3"), None);
    }

    #[test]
    fn grows_without_backups() {
        let dir = write_lines(8, 0, &["one__\n", "two__\n"]);
        assert_eq!(read(&dir, "app.log").unwrap(), "one__\ntwo__\n");
    }

    #[test]
    fn continues_an_existing_file() {
        let dir = write_lines(20, 1, &["old\n"]);
        let mut log = RotatingFile::open(dir.path().join("app.log"), 20, 1).unwrap();
        log.write_all(b"new\n").unwrap();
        assert_eq!(read(&dir, "app.log").unwrap(), "old\nnew\n");
    }
}
