use std::io;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::UnixListener;
use std::path::Path;

use rustix::event::epoll::{self, CreateFlags, EventData, EventFlags};

use doze::watch::{Changes, Watchable};

const LISTENER_SOCKET: u64 = u64::MAX;

/// The sentinel keeps one Session per Dozefile under watch.
struct Session {
    /// The Watchable object to which the Session is bound. It is drained
    /// whenever the epoll event loop receives a readable event for it.
    watchable: Box<dyn Watchable>,
    /// The list of changes from the Watchable since the last Commit.
    changes: Changes,
    /// The changes generational counter. Bumped on every Sync request.
    generation: u64,
    /// What was handed out on the last Sync. None once committed.
    /// `Unknown` means the Sync answered Unknown, so Commit resets `changes` to empty.
    snapshot: Option<Changes>,
}

pub struct Server {
    /// For now only support Linux through Epoll.
    epoll_fd: OwnedFd,
    /// The listening socket that the client connects to.
    listener: UnixListener,
    /// Index is used as the Epoll token/cookie. Sessions are never removed (?)
    sessions: Vec<Session>,
}

impl Server {
    /// Removes stale socket file from a bad shutdown, then prepares the sentinel:
    /// binds to socket, creates the Epoll instance and registers the listener socket.
    pub fn new(socket_path: &Path) -> io::Result<Self> {
        if let Some(dir) = socket_path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        match std::fs::remove_file(socket_path) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }

        let listener = UnixListener::bind(socket_path)?;
        listener.set_nonblocking(true)?;

        let epoll_fd = epoll::create(CreateFlags::CLOEXEC)?;
        epoll::add(
            &epoll_fd,
            listener.as_fd(),
            EventData::new_u64(LISTENER_SOCKET),
            EventFlags::IN,
        )?;

        Ok(Self { epoll_fd, listener, sessions: Vec::new() })
    }
}
