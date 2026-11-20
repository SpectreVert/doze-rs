mod log;
mod run;
mod sentinel;

use run::RunError;
use sentinel::SentinelError;

use std::process::ExitCode;
use std::fmt;

use clap::{Parser, Subcommand};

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

impl From<RunError> for Error { fn from(e: RunError) -> Self { Error::Run(e) } }
impl From<SentinelError> for Error { fn from(e: SentinelError) -> Self { Error::Sentinel(e) } }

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

fn dispatch(command: DozeCmd) -> Result<(), Error> {
    match command {
        DozeCmd::Run => run::run()?,
        DozeCmd::Sentinel { command: SentinelCmd::Start } => sentinel::start()?,
        DozeCmd::Sentinel { command: SentinelCmd::Stop } => todo!() /* sentinel::stop()?, */,
        DozeCmd::Sentinel { command: SentinelCmd::Serve } => sentinel::serve()?,
    }

    Ok(())
}

fn main() -> ExitCode {
    let args = Cli::parse();
    let _guard = log::init();

    if let Err(e) = dispatch(args.command) {
        tracing::error!("{e}");
        eprintln!("doze: {e}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
