use std::collections::{HashMap, HashSet};
use std::io;
use std::io::{BufRead, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net;
use std::path::{Path, PathBuf};
use std::time;

use rustix::buffer::spare_capacity;
use rustix::event::epoll::{self, CreateFlags, EventData, EventFlags};

use doze::ArtifactTag;
use doze::watch::{Changes, Watchable};

use crate::protocol::{Request, Response};

const LISTENER_TOKEN: u64 = u64::MAX;

/// The sentinel keeps one Session per Dozefile under watch.
struct Session {
    /// The Watchable object to which the Session is bound. It is drained
    /// whenever the epoll event loop receives a readable event for it.
    watchable: Box<dyn Watchable>,
    /// Counter of Sync since the start.
    /// Used to identify out-of-sync Commits whenever they are requested.
    generation: u64,
    /// Changes since the last Commit that are waiting to be Sync'ed with
    /// the client, filled up by the Watchable thru `drain()`.
    changes: Changes,
    /// Changes that have been Sync'ed with the client and are waiting for Commit.
    /// Can be `Unknown` if the changes were lost.
    snapshot: Option<Changes>,
    /// Artifacts being watched in this Session. Updated as the Dozefile evolves.
    watched: HashSet<ArtifactTag>,
}

/// A blocking, resource monitoring job.
/// Communicates with the doze client through a Unix socket.
pub struct Sentinel {
    /// For now only support Linux through Epoll.
    epoll_fd: OwnedFd,
    /// The listening socket that the client connects to.
    listener: net::UnixListener,
    /// The Sessions are pushed on this vector.
    /// The index of a Session is used as its Epoll token.
    sessions: Vec<Session>,
    /// Maps Dozefile to their Session epoll token.
    session_indices: HashMap<PathBuf, usize>,
}

impl Sentinel {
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

        let listener = net::UnixListener::bind(socket_path)?;
        listener.set_nonblocking(true)?;

        let epoll_fd = epoll::create(CreateFlags::CLOEXEC)?;
        epoll::add(
            &epoll_fd,
            listener.as_fd(),
            EventData::new_u64(LISTENER_TOKEN),
            EventFlags::IN,
        )?;

        Ok(Self { epoll_fd, listener, sessions: Vec::new(), session_indices: HashMap::new() })
    }

    pub fn run(&mut self) -> io::Result<()> {
        let mut events: Vec<epoll::Event> = Vec::with_capacity(64);

        loop {
            events.clear();
            match epoll::wait(&self.epoll_fd, spare_capacity(&mut events), None) { // Timeout is None.
                Ok(_) => { /* _ is here the count (usize) of returned events */ }
                Err(rustix::io::Errno::INTR) => continue,
                Err(e) => return Err(e.into()),
            }

            for event in &events {
                // `Event` is packed so we can copy instead of borrowing.
                let token = event.data.u64();
                let flags = event.flags;

                // Special path: listener socket readable.
                if token == LISTENER_TOKEN {
                    match self.listener.accept() {
                        Ok((stream, _)) => { /* _ is here the SocketAddr of the peer. Could be useful later. */
                            // If handle_client() returns `true`, a Shutdown of the sentinel has been requested (or is inevitable).
                            if self.handle_client(stream)? {
                                return Ok(())
                            }
                        }
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                        Err(e) => return Err(e),
                    }
                    continue;
                }

                // The rest of the path now handles Session's watchable readable events.
                let Some(session) = self.sessions.get_mut(token as usize) else {
                    /* @log(warn): epoll event for unknown session */
                    continue;
                };
                if flags.intersects(EventFlags::ERR | EventFlags::HUP) {
                    session.changes.invalidate();
                }
                if let Err(_e) = session.watchable.drain(&mut session.changes) {
                    /* @log(warn): error=_e, drain failed */
                    session.changes.invalidate();
                }
            }
        }
    }

    fn handle_client(&mut self, stream: net::UnixStream) -> io::Result<bool> {
        // Accepted sockets are blocking.
        // Max timeout 2 secs.
        let mut line = String::new();
        let mut reader = io::BufReader::new(&stream);
        let _ = stream.set_read_timeout(Some(time::Duration::from_secs(2)));
        let _ = stream.set_write_timeout(Some(time::Duration::from_secs(2)));

        let (response, shutdown) = match reader.read_line(&mut line) {
            Err(e) => (Response::Error(format!("read: {e}")), false),
            Ok(0) => (Response::Error("empty request".into()), false),
            Ok(_) => match serde_json::from_str::<Request>(&line) {
                Err(e) => (Response::Error(format!("malformed request: {e}")), false),
                Ok(Request::Sync { dozefile_path, tags }) => (self.sync(dozefile_path, tags)?, false),
                Ok(Request::Commit { dozefile_path, generation }) => (self.commit(&dozefile_path, generation)?, false),
                Ok(Request::Shutdown) => (Response::Ok, true),
            },
        };

        let mut stream = &stream;
        if let Err(_e) = serde_json::to_writer(&mut stream, &response)
            .map_err(io::Error::from)
            .and_then(|()| stream.write_all(b"\n"))
        {
            // @log(warn) failed to deliver answer
        }

        Ok(shutdown)
    }
}
