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

    /// Fold another set of Changes into this one.
    /// Unknown absorbs this set.
    pub fn merge(&mut self, other: Changes) {
        match other {
            Changes::Known(rest) => {
                // This syntax is confusing to me still, but this basically is
                // a `match self { }` with just one branch.
                if let Changes::Known(set) = self {
                    set.extend(rest);
                }
            }
            Changes::Unknown => self.invalidate(),
        }
    }
}

/// A source of file-changes that exposes a non-blocking fd to wait on.
/// /!\ Currently only takes FDs that are useable for Epoll.
pub trait Watchable: AsFd + Send {
    /// Called when the fd is readable, reads the events (non-blocking).
    /// `out` gets filled with the changes received.
    fn drain(&mut self, out: &mut Changes) -> io::Result<()>;

    /// Turn on monitoring of changes to Artifact.
    /// @robustness idempotent.
    fn watch(&mut self, tag: ArtifactTag) -> io::Result<()>;

    /// Stop monitoring changes to Artifact.
    /// @robustness no-op if not monitored.
    fn unwatch(&mut self, tag: &ArtifactTag) -> io::Result<()>;
}
