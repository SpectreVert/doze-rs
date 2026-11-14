use std::collections::HashSet;
use std::io;
use std::os::fd::AsFd;

use crate::ArtifactTag;

/// What a source of file-changes (a Watchchable) knows at a given moment.
#[derive(Debug)]
pub enum Changes {
    /// Artifacts that have may have been mutated.
    Known(HashSet<ArtifactTag>),
    /// Source is new or events were lost. Every Artifact must be checked.
    Unknown,
}

impl Changes {
    /// The state a session enters right after a Commit.
    pub fn empty() -> Self {
        Changes::Known(HashSet::new())
    }

    /// Record that the Artifact may have mutated.
    /// Once Unknown, silently no-op.
    pub fn mark(&mut self, tag: ArtifactTag) {
        if let Changes::Known(set) = self {
            set.insert(tag);
        }
    }

    /// Events were lost, forget the set.
    pub fn invalidate(&mut self) {
        *self = Changes::Unknown;
    }
}

/// A source of file-changes that exposes a non-blocking fd for epoll.
///
/// @contract When the fd is readable, `drain` reads until `WouldBlock`
/// and merges what it learned into `out`. It must never block.
pub trait Watchable: AsFd + Send {
    fn drain(&mut self, out: &mut Changes) -> io::Result<()>;
}
