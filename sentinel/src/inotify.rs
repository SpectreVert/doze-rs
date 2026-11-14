use std::collections::HashMap;
use std::ffi::OsString;
use std::io;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::path::{Path, PathBuf};

use rustix::fs::inotify::{self, CreateFlags, WatchFlags};

use doze::ArtifactTag;

/// Watches the parent directory of a set of Artifacts from a single Dozefile.
pub struct InotifyWatch {
    /// The inotify instance's fd.
    fd: OwnedFd,
    /// Dozefile's parent directory, base path relative to where the Artifacts are located.
    root: PathBuf,
    /// Key #1 -> Inotify watch descriptor for a directory that contains files under watch.
    /// Key #2 -> File name of an Artifact under watch, in that directory.
    /// End value -> Tag of the Artifact under watch.
    watches: HashMap<i32, HashMap<OsString, ArtifactTag>>,
}

impl InotifyWatch {
    pub fn new(root: PathBuf) -> io::Result<Self> {
        let fd = inotify::init(CreateFlags::NONBLOCK | CreateFlags::CLOEXEC)?;
        Ok(Self { fd, root, watches: HashMap::new() })
    }

    /// Start reporting changes to the Artifact.
    /// Idempotent.
    pub fn watch(&mut self, tag: ArtifactTag) -> io::Result<()> {
        let full_path = self.root.join(&tag.0);
        let dir = full_path.parent().unwrap_or(Path::new("."));
        let name = full_path.file_name().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, format!("tag has no file name: {}", tag.0))
        })?;

        let wd = inotify::add_watch(&self.fd, dir, Self::FLAGS)?;
        self.watches.entry(wd).or_default().insert(name.to_owned(), tag);

        Ok(())
    }

    const FLAGS: WatchFlags = WatchFlags::ATTRIB
        .union(WatchFlags::CLOSE_WRITE)
        .union(WatchFlags::CREATE)
        .union(WatchFlags::DELETE)
        .union(WatchFlags::DELETE_SELF) // directory deleted
        .union(WatchFlags::MODIFY)
        .union(WatchFlags::MOVE_SELF) // directory moved
        .union(WatchFlags::MOVE) // MOVE_TO | MOVE_FROM
        .union(WatchFlags::ONLYDIR);
}

impl AsFd for InotifyWatch {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.fd.as_fd()
    }
}
