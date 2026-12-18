use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::io;
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use rustix::fs::inotify::{self, CreateFlags, ReadFlags, Reader, WatchFlags};
use rustix::io::Errno;

use doze::watch::{Changes, Watchable};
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
        Ok(Self {
            fd,
            root,
            watches: HashMap::new(),
        })
    }

    const FLAGS: WatchFlags = WatchFlags::ATTRIB
        .union(WatchFlags::CLOSE_WRITE)
        .union(WatchFlags::CREATE)
        .union(WatchFlags::DELETE)
        .union(WatchFlags::DELETE_SELF) // directory deleted
        .union(WatchFlags::MODIFY)
        .union(WatchFlags::MOVE_SELF) // directory moved
        .union(WatchFlags::MOVE) // MOVE_TO | MOVE_FROM
        .union(WatchFlags::ONLYDIR); // error if not a path to dir
}

impl AsFd for InotifyWatch {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.fd.as_fd()
    }
}

impl Watchable for InotifyWatch {
    /// Record each Artifact that may have changed.
    fn drain(&mut self, out: &mut Changes) -> io::Result<()> {
        let mut buf = [MaybeUninit::<u8>::uninit(); 4096];
        let mut iter = Reader::new(&self.fd, &mut buf);

        loop {
            let entry = match iter.next() {
                Err(Errno::WOULDBLOCK) => return Ok(()),
                Err(e) => return Err(e.into()),
                Ok(entry) => entry,
            };

            let flags = entry.events();
            if flags.intersects(
                ReadFlags::DELETE_SELF
                    | ReadFlags::MOVE_SELF
                    | ReadFlags::QUEUE_OVERFLOW
                    | ReadFlags::UNMOUNT,
            ) {
                // The set is invalidated. This is how the sentinel returns Unknown.
                out.invalidate();
                continue;
            }
            if flags.contains(ReadFlags::IGNORED) {
                // The kernel dropped this watch.
                self.watches.remove(&entry.wd());
                continue;
            }

            let Some(names) = self.watches.get(&entry.wd()) else {
                continue;
            };
            let Some(name) = entry.file_name() else {
                continue;
            };
            if let Some(tag) = names.get(OsStr::from_bytes(name.to_bytes())) {
                out.mark(tag.clone());
            }
        }
    }

    fn watch(&mut self, tag: ArtifactTag) -> io::Result<()> {
        let full_path = self.root.join(&tag.0);
        let dir = full_path.parent().unwrap_or(Path::new("."));
        let name = full_path.file_name().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("tag has no file name: {}", tag.0),
            )
        })?;

        let wd = inotify::add_watch(&self.fd, dir, Self::FLAGS)?;
        self.watches
            .entry(wd)
            .or_default()
            .insert(name.to_owned(), tag);

        Ok(())
    }

    fn unwatch(&mut self, tag: &ArtifactTag) -> io::Result<()> {
        // Find the directory that carries this Artifact.
        // None = watched.
        // @speed
        let Some(wd) = self
            .watches
            .iter()
            .find(|(_, names)| names.values().any(|t| t == tag))
            .map(|(wd, _)| *wd)
        else {
            return Ok(());
        };

        let names = self
            .watches
            .get_mut(&wd)
            .expect("inotify: watch descriptor found above");
        names.retain(|_, t| t != tag);

        // If this was the last Artifact watched in that directory, release the kernel watch too.
        if names.is_empty() {
            self.watches.remove(&wd);
            inotify::remove_watch(&self.fd, wd)?;
        }

        Ok(())
    }
}
