use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Client sends requests, once per connection to the sentinel.
/// It expects for each request a corresponding response.
#[derive(Debug, Serialize, Deserialize)]
pub enum Request {
    /// Client requests a Sync at the start of a run.
    /// Registers or updates the watch set for a dozefile and asks what may have
    /// changed since the last Commit.
    /// `dozefile_path` is absolute, ArtifactTags are relative to its parent
    /// directory, similarly to how the Graph holds them.
    Sync {
        dozefile_path: PathBuf,
        tags: Vec<String>,
    },
    /// Request sent at the end of a build, after the ledger has been flushed.
    /// Orders the sentinel to consider the set of changes indicated by `generation`
    /// as processed.
    Commit {
        dozefile_path: PathBuf,
        generation: u64,
    },
    /// Clients requests an orderly shutdown of the sentinel.
    Shutdown,
}

/// One response is sent back per request.
#[derive(Debug, Serialize, Deserialize)]
pub enum Response {
    /// Response to Sync request; if there are some changes to report since last Commit request.
    /// `generation` is a counter kept by the sentinel of the number of change sets it reported.
    /// `changed` is the set of changes associated with this `generation`.
    /// ArtifactTag are exchanged as Strings.
    Known {
        generation: u64,
        changed: Vec<String>,
    },
    /// Response to Sync request; if the sentinel cannot vouch for the changes set and the client
    /// must re-process all Artifacts, e.g: new session, overflow, restart, etc.
    Unknown { generation: u64 },
    /// Response to Commit and Shutdown requests. Acknowledgement.
    Ok,
    /// Response to anything that could not be honored, i.e:
    ///  - Malformed or unexpected request.
    ///  - Stale Commit; if there is a Commit request for a generation that has expired.
    ///  - Watch setup failed; if there is an issue with the watch implementation.
    Error(String),
}
