mod log;
mod run;
mod sentinel;

use std::fmt;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use tracing_appender::non_blocking::WorkerGuard;

use run::RunError;
use sentinel::SentinelError;

#[derive(Debug)]
enum Error {
    Run(run::RunError),
    Sentinel(sentinel::SentinelError),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Run(e) => write!(f, "build error: {e}"),
            Error::Sentinel(e) => write!(f, "sentinel error: {e}"),
        }
    }
}

impl From<RunError> for Error {
    fn from(e: RunError) -> Self {
        Error::Run(e)
    }
}
impl From<SentinelError> for Error {
    fn from(e: SentinelError) -> Self {
        Error::Sentinel(e)
    }
}

#[derive(Parser)]
#[command(version, about, long_about = None)]
struct Cli {
    #[command(subcommand)]
    command: DozeCmd,
}

#[derive(Subcommand, Debug)]
enum DozeCmd {
    Run,
    Sentinel {
        #[command(subcommand)]
        command: SentinelCmd,
    },
}

#[derive(Subcommand, Debug)]
enum SentinelCmd {
    Start,
    Stop,
    Serve,
}

// Create the tracing logger.
// In `run` mode, log to the local `.doze` directory.
// In `sentinel` mode, log to the system `/var/log/doze/` directory.
fn init_log(command: &DozeCmd) -> WorkerGuard {
    let log_dir = match command {
        DozeCmd::Run => PathBuf::from(".doze/logs"),
        DozeCmd::Sentinel { .. } => PathBuf::from("/var/log/doze/"),
    };

    log::init(&log_dir)
}

fn dispatch(command: &DozeCmd) -> Result<(), Error> {
    match command {
        DozeCmd::Run => run::run()?,
        DozeCmd::Sentinel {
            command: SentinelCmd::Start,
        } => sentinel::start()?,
        DozeCmd::Sentinel {
            command: SentinelCmd::Stop,
        } => todo!(), /* sentinel::stop()?, */
        DozeCmd::Sentinel {
            command: SentinelCmd::Serve,
        } => sentinel::serve()?,
    }

    Ok(())
}

fn main() -> ExitCode {
    let args = Cli::parse();
    let _guard = init_log(&args.command);

    if let Err(e) = dispatch(&args.command) {
        tracing::error!("{e}");
        eprintln!("doze: {e}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
