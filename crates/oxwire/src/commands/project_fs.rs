//! Filesystem operations for the console, anchored to a verified project directory.

use std::{
    ffi::OsString,
    fs::File,
    io::{self, Read as _, Write as _},
    path::{Component, Path, PathBuf},
    sync::Arc,
};

use rustix::fs::{
    AtFlags, Dir, FileType, Mode, OFlags, Stat, fstat, linkat, mkdirat, open, openat, renameat, statat,
    unlinkat,
};
use rustix::{fd::OwnedFd, io::Errno};

use crate::Result;

const DIR: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

pub(super) struct Project {
    base: PathBuf,
    dir: Arc<OwnedFd>,
}

impl Project {
    pub(super) fn open(base: &Path) -> Result<Self> {
        let base = std::path::absolute(base)?;
        let relative = base.strip_prefix("/")?;
        validate(relative)?;
        let root = Arc::new(open("/", DIR, Mode::empty()).map_err(io::Error::from)?);
        let dir = if let Some(name) = relative.file_name() {
            // Path components are opened without following links. Only the
            // application directory itself may be created here, not its parents.
            let parent = walk(root, relative.parent().unwrap_or(Path::new("")), false)?;
            open_child(&parent, name, true)?
        } else {
            root
        };
        Ok(Self { base, dir })
    }

    pub(super) fn entry(&self, path: &Path, create: bool) -> Result<Entry> {
        let relative = std::path::absolute(path)?;
        let relative = relative.strip_prefix(&self.base).map_err(|_| {
            laravel::Error::msg(format!("expected a path inside the project: {}", path.display()))
        })?;
        validate(relative)?;
        let name = relative
            .file_name()
            .ok_or_else(|| laravel::Error::msg("expected a file or subdirectory inside the project"))?;
        let dir = walk(
            Arc::clone(&self.dir),
            relative.parent().unwrap_or(Path::new("")),
            create,
        )?;
        Ok(Entry {
            dir,
            name: name.into(),
            path: path.into(),
        })
    }

    pub(super) fn existing_entry(&self, path: &Path) -> Result<Option<Entry>> {
        match self.entry(path, false) {
            Ok(entry) => Ok(Some(entry)),
            Err(error)
                if error
                    .downcast_ref::<io::Error>()
                    .is_some_and(|error| error.kind() == io::ErrorKind::NotFound) =>
            {
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    pub(super) fn read(&self, path: &Path) -> Result<Option<String>> {
        self.existing_entry(path)?
            .map_or(Ok(None), |entry| entry.read_text())
    }
}

fn validate(relative: &Path) -> Result<()> {
    if !relative
        .components()
        .all(|part| matches!(part, Component::Normal(_)))
    {
        return Err(laravel::Error::msg(format!(
            "invalid project path: {}",
            relative.display()
        )));
    }
    Ok(())
}

fn walk(mut dir: Arc<OwnedFd>, relative: &Path, create: bool) -> Result<Arc<OwnedFd>> {
    validate(relative)?;
    for part in relative.components() {
        dir = open_child(&dir, part.as_os_str(), create)?;
    }
    Ok(dir)
}

fn open_child(parent: &OwnedFd, child: &std::ffi::OsStr, create: bool) -> Result<Arc<OwnedFd>> {
    if create {
        match mkdirat(parent, child, Mode::from_bits_truncate(0o777)) {
            Ok(()) | Err(Errno::EXIST) => {}
            Err(error) => return Err(io::Error::from(error).into()),
        }
    }
    Ok(Arc::new(
        openat(parent, child, DIR, Mode::empty()).map_err(io::Error::from)?,
    ))
}

#[derive(Clone)]
pub(super) struct Entry {
    dir: Arc<OwnedFd>,
    name: OsString,
    pub(super) path: PathBuf,
}

impl Entry {
    pub(super) fn sibling(&self, name: OsString) -> Self {
        Self {
            dir: Arc::clone(&self.dir),
            path: self.path.with_file_name(&name),
            name,
        }
    }

    fn stat(&self) -> Result<Option<Stat>> {
        match statat(&*self.dir, &self.name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) => Ok(Some(stat)),
            Err(Errno::NOENT) => Ok(None),
            Err(error) => Err(io::Error::from(error).into()),
        }
    }

    pub(super) fn kind(&self) -> Result<Option<FileType>> {
        Ok(self.stat()?.map(|stat| FileType::from_raw_mode(stat.st_mode)))
    }

    fn names(&self, fd: &OwnedFd) -> Result<bool> {
        let expected = fstat(fd).map_err(io::Error::from)?;
        Ok(self
            .stat()?
            .is_some_and(|stat| (stat.st_dev, stat.st_ino) == (expected.st_dev, expected.st_ino)))
    }

    pub(super) fn check_write(&self, replace: bool) -> Result<()> {
        match self.kind()? {
            None => Ok(()),
            Some(FileType::RegularFile) if replace => Ok(()),
            Some(_) => Err(laravel::Error::msg(format!(
                "destination already exists or is not a regular file: {}",
                self.path.display()
            ))),
        }
    }

    fn read_open(&self, limit: usize) -> Result<Option<(Vec<u8>, Snapshot)>> {
        let not_file = || laravel::Error::msg(format!("not a regular file: {}", self.path.display()));
        match self.kind()? {
            None => return Ok(None),
            Some(FileType::RegularFile) => {}
            Some(_) => return Err(not_file()),
        }
        // Verify the opened object too. A concurrent FIFO replacement must not block.
        let fd = openat(
            &*self.dir,
            &self.name,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(io::Error::from)?;
        let stat = fstat(&fd).map_err(io::Error::from)?;
        if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile {
            return Err(not_file());
        }
        let mut bytes = Vec::new();
        let mut file = File::from(fd);
        (&mut file).take(limit as u64 + 1).read_to_end(&mut bytes)?;
        Ok(Some((
            bytes,
            Snapshot {
                entry: self.clone(),
                fd: file.into(),
            },
        )))
    }

    pub(super) fn read(&self, limit: usize) -> Result<Option<Vec<u8>>> {
        Ok(self.read_open(limit)?.map(|(bytes, _)| bytes))
    }

    pub(super) fn read_text(&self) -> Result<Option<String>> {
        Ok(self.read_text_snapshot()?.map(|(text, _)| text))
    }

    pub(super) fn read_text_snapshot(&self) -> Result<Option<(String, Snapshot)>> {
        let limit = crate::finder::MAX_SOURCE_BYTES;
        let Some((bytes, snapshot)) = self.read_open(limit)? else {
            return Ok(None);
        };
        if bytes.len() > limit {
            return Err(laravel::Error::msg(format!(
                "source exceeds the byte limit: {}",
                self.path.display()
            )));
        }
        Ok(Some((String::from_utf8(bytes)?, snapshot)))
    }

    pub(super) fn require_text(&self) -> Result<String> {
        Ok(self.require_text_snapshot()?.0)
    }

    pub(super) fn require_text_snapshot(&self) -> Result<(String, Snapshot)> {
        self.read_text_snapshot()?
            .ok_or_else(|| laravel::Error::msg(format!("source not found: {}", self.path.display())))
    }

    pub(super) fn write(&self, contents: &[u8], replace: bool) -> Result<Snapshot> {
        self.install(contents, replace, None)
    }

    fn install(&self, contents: &[u8], replace: bool, expected: Option<&OwnedFd>) -> Result<Snapshot> {
        self.check_write(replace)?;
        let stage = format!(".oxwire-{}", crate::page::random_id(20));
        let fd = openat(
            &*self.dir,
            &stage,
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::from_bits_truncate(0o666),
        )
        .map_err(io::Error::from)?;
        let mut file = File::from(fd);
        let result = (|| -> Result<()> {
            file.write_all(contents)?;
            if let Some(expected) = expected
                && !self.names(expected)?
            {
                return Err(laravel::Error::msg(format!(
                    "source changed: {}",
                    self.path.display()
                )));
            }
            if replace {
                // Rename replaces the entry itself, never a symlink target.
                renameat(&*self.dir, &stage, &*self.dir, &self.name)
            } else {
                // Install atomically without overwriting a concurrent creator.
                linkat(&*self.dir, &stage, &*self.dir, &self.name, AtFlags::empty())
            }
            .map_err(io::Error::from)?;
            Ok(())
        })();
        if !replace || result.is_err() {
            let cleanup = unlinkat(&*self.dir, &stage, AtFlags::empty());
            result?;
            cleanup.map_err(io::Error::from)?;
        } else {
            result?;
        }
        Ok(Snapshot {
            entry: self.clone(),
            fd: file.into(),
        })
    }

    pub(super) fn open_directory(self, create: bool) -> Result<Directory> {
        let dir = open_child(&self.dir, &self.name, create)?;
        Ok(Directory { entry: self, dir })
    }
}

/// Keep the opened inode alive so even an unlink followed by inode reuse
/// cannot make a replacement look like the file we read or just installed.
pub(super) struct Snapshot {
    entry: Entry,
    fd: OwnedFd,
}

impl Snapshot {
    pub(super) fn replace(&self, contents: &[u8]) -> Result<()> {
        self.entry.install(contents, true, Some(&self.fd))?;
        Ok(())
    }

    pub(super) fn remove_if_current(&self) -> Result<bool> {
        // Unix does not offer a conditional unlink by inode. Check immediately
        // before unlink, through the same held parent, without following links.
        if !self.entry.names(&self.fd)? {
            return Ok(false);
        }
        match unlinkat(&*self.entry.dir, &self.entry.name, AtFlags::empty()) {
            Ok(()) => Ok(true),
            Err(Errno::NOENT) => Ok(false),
            Err(error) => Err(io::Error::from(error).into()),
        }
    }

    pub(super) fn cleanup(&self, console: &mut laravel::console::Console) -> Result<()> {
        if !self.remove_if_current()? {
            console.warn(format!(
                "Skipped cleanup because the source changed: {}",
                self.entry.path.display()
            ));
        }
        Ok(())
    }
}

pub(super) struct Directory {
    entry: Entry,
    dir: Arc<OwnedFd>,
}

impl Directory {
    pub(super) fn child(&self, name: OsString) -> Entry {
        Entry {
            dir: Arc::clone(&self.dir),
            path: self.entry.path.join(&name),
            name,
        }
    }

    pub(super) fn check_empty(&self) -> Result<()> {
        for entry in Dir::read_from(&*self.dir).map_err(io::Error::from)? {
            let entry = entry.map_err(io::Error::from)?;
            if !matches!(entry.file_name().to_bytes(), b"." | b"..") {
                return Err(laravel::Error::msg(format!(
                    "destination directory is not empty: {}",
                    self.entry.path.display()
                )));
            }
        }
        Ok(())
    }

    pub(super) fn remove_if_empty(&self) -> Result<()> {
        if self.entry.names(&self.dir)? {
            match unlinkat(&*self.entry.dir, &self.entry.name, AtFlags::REMOVEDIR) {
                Ok(()) | Err(Errno::NOENT | Errno::NOTEMPTY | Errno::EXIST) => {}
                Err(error) => return Err(io::Error::from(error).into()),
            }
        }
        Ok(())
    }
}

#[cfg(test)]
pub(super) mod test_hook {
    use std::cell::RefCell;

    thread_local! {
        pub(in crate::commands) static BEFORE_INSTALL: RefCell<Option<Box<dyn FnOnce()>>> = RefCell::default();
    }

    pub(in crate::commands) fn before_install() {
        let hook = BEFORE_INSTALL.take();
        if let Some(hook) = hook {
            hook();
        }
    }
}
