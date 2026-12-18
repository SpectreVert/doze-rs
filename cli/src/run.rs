use std::fmt;
use std::path::Path;

use doze::{
    execute, ArtifactTag, CacheError, ExecuteError, Graph, LocalCache, PlanningError, Registry,
    ResolveMode, Resolver, TopologicalResolver,
};
use doze_procedures_utils as _;
use dozefile::yaml::{build_graph, from_path};
use sentinel::client::request_blocking;
use sentinel::protocol::{Request, Response};

#[derive(Debug)]
pub enum RunError {
    Dozefile(dozefile::Error),
    Cache(CacheError),
    Planning(PlanningError),
    Execute(ExecuteError),
    Io(std::io::Error),
}

impl fmt::Display for RunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RunError::Dozefile(e) => write!(f, "dozefile: {e:?}"),
            RunError::Cache(e) => write!(f, "{e}"),
            RunError::Planning(e) => write!(f, "planning: {e}"),
            RunError::Execute(e) => write!(f, "execution: {e}"),
            RunError::Io(e) => write!(f, "execution: {e}"),
        }
    }
}

impl From<dozefile::Error> for RunError {
    fn from(e: dozefile::Error) -> Self {
        RunError::Dozefile(e)
    }
}
impl From<CacheError> for RunError {
    fn from(e: CacheError) -> Self {
        RunError::Cache(e)
    }
}
impl From<PlanningError> for RunError {
    fn from(e: PlanningError) -> Self {
        RunError::Planning(e)
    }
}
impl From<ExecuteError> for RunError {
    fn from(e: ExecuteError) -> Self {
        RunError::Execute(e)
    }
}
impl From<std::io::Error> for RunError {
    fn from(e: std::io::Error) -> Self {
        RunError::Io(e)
    }
}

pub fn run() -> Result<(), RunError> {
    tracing::debug!("running build");

    let resolver = TopologicalResolver {};
    let registry = Registry::with_builtins();

    let dozefile_path = Path::new("Dozefile.yml");
    let dozefile = from_path(dozefile_path)?;
    let mut graph = build_graph(dozefile, &registry)?;

    // Use a canonicalized Path for the Sync / Commit.
    let dozefile_path = std::fs::canonicalize(dozefile_path)?;

    let (mode, generation) = sync(&dozefile_path, &graph);
    match mode {
        ResolveMode::Full => tracing::debug!("mode: full"),
        ResolveMode::Hinted(_) => tracing::debug!("mode: hinted"),
        ResolveMode::Terse => tracing::debug!("mode: terse"),
    };

    let mut cache = LocalCache::new(".doze")?;
    let plan = resolver.resolve(mode, &graph, &mut cache)?;
    let _report = execute(&plan, &mut graph, &registry, &mut cache)?;

    if let Some(generation) = generation {
        commit(&dozefile_path, generation);
    }

    Ok(())
}

/// Tries to sync with the sentinel and get a list of changed Artifacts.
/// Returns Hinted if the sentinel can vouch for a change set, Terse otherwise.
/// A generation ID is also returned unless the sentinel is unreachable.
fn sync(dozefile_path: &Path, graph: &Graph) -> (ResolveMode, Option<u64>) {
    let Ok(socket_path) = crate::sentinel::socket_path() else {
        return (ResolveMode::Terse, None);
    };

    let tags = graph.primordial_artifacts().map(|t| t.0.clone()).collect();
    let req = Request::Sync {
        dozefile_path: dozefile_path.to_path_buf(),
        tags,
    };
    match request_blocking(&socket_path, &req) {
        Ok(Response::Known {
            generation,
            changed,
        }) => {
            let hints = changed.into_iter().map(ArtifactTag).collect();
            (ResolveMode::Hinted(hints), Some(generation))
        }
        Ok(Response::Unknown { generation }) => (ResolveMode::Terse, Some(generation)),
        Ok(Response::Error(e)) => {
            tracing::warn!("sentinel refused Sync: {e}");
            (ResolveMode::Terse, None)
        }
        Ok(other) => {
            tracing::warn!("unexpected sentinel response to Sync: {other:?}");
            (ResolveMode::Terse, None)
        }
        Err(e) => {
            tracing::debug!("sentinel unreachable: {e}");
            (ResolveMode::Terse, None)
        }
    }
}

/// Tells the sentinel the change set for `generation` has been built and recorded.
/// Must only be called after the ledger is flushed. A failure is logged, the sentinel
/// keeps the snapshot and reports it again on the next Sync.
fn commit(dozefile_path: &Path, generation: u64) {
    let Ok(socket_path) = crate::sentinel::socket_path() else {
        return;
    };

    let req = Request::Commit {
        dozefile_path: dozefile_path.to_path_buf(),
        generation,
    };
    match request_blocking(&socket_path, &req) {
        Ok(Response::Ok) => {}
        Ok(Response::Error(e)) => tracing::warn!("sentinel refused Commit: {e}"),
        Ok(other) => tracing::warn!("unexpected sentinel response to Commit: {other:?}"),
        Err(e) => tracing::warn!("sentinel unreachable on Commit: {e}"),
    }
}
