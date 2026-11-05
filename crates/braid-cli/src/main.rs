use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Args, Parser, Subcommand};

mod init;

#[derive(Parser)]
#[command(
    name = "braid",
    version,
    about = "A live map of your repos and the agents working on them."
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Find the git repos in a folder and write braid.toml
    Init(InitArgs),
    /// Workspace commands kept from v0.1
    #[command(hide = true)]
    Ws {
        #[command(subcommand)]
        command: WsCommand,
    },
}

#[derive(Subcommand)]
enum WsCommand {
    /// Same as `braid init`
    Init(InitArgs),
}

#[derive(Args)]
struct InitArgs {
    /// Folder to search (default: the current folder)
    dir: Option<PathBuf>,
    /// How many folders deep to look for repos
    #[arg(long, default_value_t = braid_ws::DEFAULT_DEPTH)]
    depth: usize,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match cli.command {
        Command::Init(args)
        | Command::Ws {
            command: WsCommand::Init(args),
        } => init::run(args.dir, args.depth),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("braid: {err:#}");
            ExitCode::FAILURE
        }
    }
}
