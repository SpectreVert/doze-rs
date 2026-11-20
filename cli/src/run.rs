use std::fmt;
use std::path::Path;

use doze::{CacheError, ExecuteError, LocalCache, PlanningError, Registry, ResolveMode, Resolver, TopologicalResolver, execute};
use doze_procedures_utils as _;
use dozefile::yaml::{build_graph, from_path};

#[derive(Debug)]
pub enum RunError {
    Dozefile(dozefile::Error),
    Cache(CacheError),
    Planning(PlanningError),
    Execute(ExecuteError),
}

impl fmt::Display for RunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RunError::Dozefile(e) => write!(f, "dozefile: {e:?}"),
            RunError::Cache(e) => write!(f, "{e}"),
            RunError::Planning(e) => write!(f, "planning: {e}"),
            RunError::Execute(e) => write!(f, "execution: {e}"),
        }
    }
}

impl From<dozefile::Error> for RunError { fn from(e: dozefile::Error) -> Self { RunError::Dozefile(e) } }
impl From<CacheError> for RunError { fn from(e: CacheError) -> Self { RunError::Cache(e) } }
impl From<PlanningError> for RunError { fn from(e: PlanningError) -> Self { RunError::Planning(e) } }
impl From<ExecuteError> for RunError { fn from(e: ExecuteError) -> Self { RunError::Execute(e) } }

pub fn run() -> Result<(), RunError> {
    tracing::debug!("CMD run");

    let resolver = TopologicalResolver {};
    let registry = Registry::with_builtins();

    let dozefile = from_path(Path::new("Dozefile.yaml"))?;
    let mut graph = build_graph(dozefile, &registry)?;

    let mut cache = LocalCache::new(".doze")?;
    let plan = resolver
        .resolve(ResolveMode::Terse, &graph, &mut cache)?;

    let _report = execute(&plan, &mut graph, &registry, &mut cache)?;

    Ok(())
}
