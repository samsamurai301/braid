use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Args, Parser, Subcommand};

mod blame;
mod client;
mod daemon;
mod hook;
mod init;
mod install;
mod worktree;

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
    /// Open the map in your browser, starting braidd if needed
    Open {
        /// Print the link instead of opening a browser
        #[arg(long)]
        no_browser: bool,
    },
    /// Repos, branches and changes in your workspaces
    Status,
    /// Stop braidd
    Stop,
    /// Who or what wrote each line of a file, with the evidence
    Blame {
        file: PathBuf,
        /// Blame this revision instead of the working tree
        #[arg(long)]
        rev: Option<String>,
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// A worktree per task: create, list, park and remove
    Wt {
        #[command(subcommand)]
        command: worktree::WtCommand,
    },
    /// Add Braid's hooks to Claude Code, Codex and your repos' git hooks
    Install {
        /// Only show what would change
        #[arg(long)]
        dry_run: bool,
        /// Don't ask before changing anything
        #[arg(long)]
        yes: bool,
    },
    /// Undo `braid install`, restoring the original files
    Uninstall {
        /// Only show what would change
        #[arg(long)]
        dry_run: bool,
        /// Don't ask before changing anything
        #[arg(long)]
        yes: bool,
    },
    /// What an agent's hook runs (payload on stdin); prints nothing
    #[command(hide = true)]
    Hook { agent: String },
    /// What a git hook runs; prints nothing unless sealing fails
    #[command(hide = true)]
    GitHook {
        hook: String,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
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
    // Hooks first, before clap: a usage error exits 2, and exit 2 is the
    // one code that makes Claude Code block the tool call, the prompt or
    // the stop. Whatever the arguments, a hook prints nothing and exits 0.
    let argv: Vec<String> = std::env::args().skip(1).collect();
    match argv.first().map(String::as_str) {
        Some("hook") => {
            hook::agent(argv.get(1).map_or("", String::as_str));
            return ExitCode::SUCCESS;
        }
        Some("git-hook") => {
            let name = argv.get(1).map_or("", String::as_str);
            hook::git(name, argv.get(2..).unwrap_or_default());
            return ExitCode::SUCCESS;
        }
        _ => {}
    }
    let cli = Cli::parse();
    // Where the person starts, and where they look when something is off.
    let start = matches!(
        cli.command,
        Command::Init(_) | Command::Ws { .. } | Command::Open { .. } | Command::Status
    );
    if start && let Some(why) = braid_git::version::check().problem {
        eprintln!("{why}");
    }
    let result = match cli.command {
        Command::Init(args)
        | Command::Ws {
            command: WsCommand::Init(args),
        } => init::run(args.dir, args.depth),
        Command::Open { no_browser } => daemon::open(no_browser),
        Command::Status => daemon::status(),
        Command::Stop => daemon::stop(),
        Command::Blame { file, rev, json } => blame::run(&file, rev.as_deref(), json),
        Command::Wt { command } => worktree::run(command),
        Command::Install { dry_run, yes } => install::install(dry_run, yes),
        Command::Uninstall { dry_run, yes } => install::uninstall(dry_run, yes),
        // Hooks never fail the agent or git.
        Command::Hook { agent } => {
            hook::agent(&agent);
            Ok(())
        }
        Command::GitHook { hook: name, args } => {
            hook::git(&name, &args);
            Ok(())
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("braid: {err:#}");
            ExitCode::FAILURE
        }
    }
}
