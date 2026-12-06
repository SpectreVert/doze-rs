use std::fmt;
use std::io;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use ::sentinel::server::Sentinel;

#[derive(Debug)]
pub enum SentinelError {
    NoRuntimeDir,
    Executable(io::Error),
    Spawn(io::Error),
    Connect(io::Error), // not implemented yet, error when trying to connect to sentinel to shut it down.
    Init(io::Error),
    EventLoop(io::Error),
}

impl fmt::Display for SentinelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SentinelError::NoRuntimeDir => write!(f, "$XDG_RUNTIME_DIR is not set"),
            SentinelError::Executable(e) => write!(f, "cannot locate doze executable: {e}"),
            SentinelError::Spawn(e) => write!(f, "cannot spawn sentinel process: {e}"),
            SentinelError::Connect(e) => write!(f, "cannot connect to sentinel: {e}"),
            SentinelError::Init(e) => write!(f, "cannot initialize sentinel: {e}"),
            SentinelError::EventLoop(e) => write!(f, "event loop failed: {e}"),
        }
    }
}

pub(crate) fn socket_path() -> Result<PathBuf, SentinelError> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").ok_or(SentinelError::NoRuntimeDir)?;
    Ok(PathBuf::from(dir).join("doze").join("sentinel.sock"))
}

pub fn start() -> Result<(), SentinelError> {
    let doze_exe = std::env::current_exe().map_err(SentinelError::Executable)?;

    Command::new(doze_exe)
        .args(["sentinel", "serve"])
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(SentinelError::Spawn)?;

    Ok(())
}

pub fn serve() -> Result<(), SentinelError> {
    tracing::debug!("starting sentinel server");

    let path = socket_path()?;
    let mut sentinel = Sentinel::new(&path).map_err(SentinelError::Init)?;
    tracing::info!("sentinel listening on {}", path.display());

    sentinel.run().map_err(SentinelError::EventLoop)?;

    tracing::info!("stopping sentinel server");
    Ok(())
}
