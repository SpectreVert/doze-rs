use std::collections::{HashMap, HashSet};
use std::io;
use std::io::{BufRead, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net;
use std::path::{Path, PathBuf};
use std::time;

use rustix::buffer::spare_capacity;
use rustix::event::epoll::{self, CreateFlags, EventData, EventFlags};
use tracing::{debug, error, info};

use doze::watch::{Changes, Watchable};
use doze::ArtifactTag;

use crate::inotify::InotifyWatch;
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

        Ok(Self {
            epoll_fd,
            listener,
            sessions: Vec::new(),
            session_indices: HashMap::new(),
        })
    }

    pub fn run(&mut self) -> io::Result<()> {
        let mut events: Vec<epoll::Event> = Vec::with_capacity(64);

        loop {
            events.clear();

            let start_time = time::Instant::now();
            let count = match epoll::wait(&self.epoll_fd, spare_capacity(&mut events), None) {
                // Timeout is None.
                Err(rustix::io::Errno::INTR) => continue,
                Err(e) => return Err(e.into()),
                Ok(count) => count,
            };
            info!(
                ev_count = count,
                wait_time = ?start_time.elapsed(),
                "received epoll event(s) from the kernel"
            );

            for event in &events {
                let token = event.data.u64();
                let flags = event.flags;

                // Special path: listener (server) socket is readable.
                if token == LISTENER_TOKEN {
                    match self.listener.accept() {
                        Ok((stream, _)) => {
                            /* _ is here the SocketAddr of the peer. Could be useful later. */
                            if self.handle_client(stream)? {
                                info!("shutdown requested or inevitable");
                                return Ok(());
                            }
                        }
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                        Err(e) => return Err(e),
                    }
                    continue;
                }

                // The rest of the path now handles Sessions' read events.
                let Some(session) = self.sessions.get_mut(token as usize) else {
                    debug!(ev_token = token, "epoll event for unknown session");
                    continue;
                };
                if flags.intersects(EventFlags::ERR | EventFlags::HUP) {
                    debug!(
                        ev_token = token,
                        "poll error or hanghup; invalidating Session"
                    );
                    session.changes.invalidate();
                }
                if let Err(e) = session.watchable.drain(&mut session.changes) {
                    error!(ev_token = token, "failed to drain Session: {e}");
                    session.changes.invalidate();
                }
            }
        }
    }

    fn handle_client(&mut self, stream: net::UnixStream) -> io::Result<bool> {
        // Accepted sockets are blocking.
        let mut line = String::new();
        let mut reader = io::BufReader::new(&stream);
        let _ = stream.set_read_timeout(Some(time::Duration::from_secs(2)));
        let _ = stream.set_write_timeout(Some(time::Duration::from_secs(2)));

        let (response, shutdown) = match reader.read_line(&mut line) {
            Err(e) => (Response::Error(format!("read: {e}")), false),
            Ok(0) => (Response::Error("empty request".into()), false),
            Ok(_) => match serde_json::from_str::<Request>(&line) {
                Err(e) => (Response::Error(format!("malformed request: {e}")), false),
                Ok(Request::Sync {
                    dozefile_path,
                    tags,
                }) => (self.sync(dozefile_path, tags)?, false),
                Ok(Request::Commit {
                    dozefile_path,
                    generation,
                }) => (self.commit(&dozefile_path, generation), false),
                Ok(Request::Shutdown) => (Response::Ok, true),
            },
        };

        let mut stream = &stream;
        if let Err(e) = serde_json::to_writer(&mut stream, &response)
            .map_err(io::Error::from)
            .and_then(|_| stream.write_all(b"\n"))
        {
            error!("failed to deliver response: {e}");
        }

        Ok(shutdown)
    }

    /// Registers or updates the Session for a Dozefile and hands out to the client
    /// every Artifact that may have changed since the last Commit.
    /// We have to return an io::Result because `epoll::add` could fail, but otherwise we
    /// always return `Ok(Response)`.
    fn sync(&mut self, dozefile_path: PathBuf, tags: Vec<String>) -> io::Result<Response> {
        let requested_tags: HashSet<ArtifactTag> = tags.into_iter().map(ArtifactTag).collect();

        // Mandatory as per protocol.
        if !dozefile_path.is_absolute() {
            return Ok(Response::Error(format!(
                "Dozefile is not absolute: {}",
                dozefile_path.display()
            )));
        }

        // Find the index of the current session, if it exists. Otherwise initialize one.
        let index = match self.session_indices.get(&dozefile_path) {
            Some(&index) => index,
            None => {
                let Some(root) = dozefile_path.parent() else {
                    return Ok(Response::Error(format!(
                        "Dozefile has no parent directory: {}",
                        dozefile_path.display()
                    )));
                };
                // @extend For now we hardcode the one kind of Watchable we have, Inotify.
                // In the future, we of course want to support customizing which Watchable is used on a per-Artifact basis.
                // The Watchables are always hard-linked to doze and there would be some kind of attribute in the Dozefile
                // to chose which Watchable to use for each Artifact (Inotify, webhook-style socket, etc.)
                // That should enable us to support watching remote repositories (like Git).
                let watchable = match InotifyWatch::new(root.to_path_buf()) {
                    Ok(w) => w,
                    Err(e) => {
                        return Ok(Response::Error(format!(
                            "setup failed for InotifyWatch: {e}"
                        )))
                    }
                };

                // There are no existing Sessions for that Dozefile, create one and assign it an epoll token.
                let index = self.sessions.len();
                epoll::add(
                    &self.epoll_fd,
                    watchable.as_fd(),
                    EventData::new_u64(index as u64),
                    EventFlags::IN,
                )?;

                self.sessions.push(Session {
                    watchable: Box::new(watchable),
                    generation: 0,
                    changes: Changes::Unknown,
                    snapshot: None,
                    watched: HashSet::new(), // we will update the watched set below, so we can leave it empty for now.
                });
                self.session_indices.insert(dozefile_path, index);

                index
            }
        };

        // We have the index of the Session, we can now set or update the watched Artifacts set.
        let session = &mut self.sessions[index];

        for tag in session.watched.difference(&requested_tags) {
            if let Err(e) = session.watchable.unwatch(tag) {
                error!(tag = tag.0, "failed to unwatch Artifact: {e}");
            }
        }
        for tag in requested_tags.difference(&session.watched) {
            match session.watchable.watch(tag.clone()) {
                Ok(()) => session.changes.mark(tag.clone()), // Watch on a new Artifact, report it as changed.
                Err(e) => {
                    return Ok(Response::Error(format!(
                        "InotifyWatch failed to register Artifact {}: {e}",
                        tag.0
                    )))
                }
            }
        }
        session.watched = requested_tags;

        // We updated the watch set, but we might still have changes from the last build that were
        // never committed by the client. Report them now to avoid losing them.
        if let Some(uncommitted) = session.snapshot.take() {
            session.changes.merge(uncommitted);
        }

        // Do the synchonization cycle:
        //  - Bump generation count for this Session.
        //  - Move the changes list to snapshot.
        //  - Set changes to empty.
        session.generation += 1;
        let taken_changes = std::mem::replace(&mut session.changes, Changes::empty());
        let response = match &taken_changes {
            Changes::Known(set) => Response::Known {
                generation: session.generation,
                changed: set.iter().map(|tag| tag.0.clone()).collect(),
            },
            Changes::Unknown => Response::Unknown {
                generation: session.generation,
            },
        };
        session.snapshot = Some(taken_changes);

        Ok(response)
    }

    /// Commit is requested by the client once they've ran their build and committed the ledger to permanent storage.
    /// When there aren't any Session errors, we can drop snapshot as we are guaranteed that the build went through.
    fn commit(&mut self, dozefile_path: &Path, generation: u64) -> Response {
        let Some(&index) = self.session_indices.get(dozefile_path) else {
            return Response::Error(format!(
                "Commit requested for unknown Dozefile: {}",
                dozefile_path.display()
            ));
        };
        let session = &mut self.sessions[index];

        if session.snapshot.is_none() {
            return Response::Error(format!(
                "Commit requested without a pending Sync, generation {generation}"
            ));
        }
        if generation != session.generation {
            return Response::Error(format!(
                "Stale Commit requested: {generation} requested, {} is the current generation",
                session.generation
            ));
        }

        session.snapshot = None;
        Response::Ok
    }
}
