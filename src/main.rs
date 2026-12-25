use clap::{Args, Parser, Subcommand};
use makeitso::{Action, Platform, Scope, run};
use std::{path::PathBuf, process::ExitCode};

/// Make it so. Provision a workstation from local, Git-tracked profiles.
#[derive(Parser)]
#[command(version, arg_required_else_help = true)]
struct Cli {
    /// Host settings (default $XDG_CONFIG_HOME/makeitso/config.toml)
    #[arg(long, global = true, value_name = "PATH")]
    config: Option<PathBuf>,
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Write new host settings without changing the checkout or deploying anything
    Init {
        /// Checkout path (absolute, ~/ or XDG prefix)
        #[arg(
            long,
            default_value = "${XDG_CONFIG_HOME}/dotfiles",
            value_name = "PATH"
        )]
        repository: String,
        /// Default profile (repeatable)
        #[arg(long = "profile", default_value = "base", value_name = "NAME")]
        profiles: Vec<String>,
    },
    /// Discover tracked profiles, without inspecting the host
    Profile {
        #[command(subcommand)]
        command: Profile,
    },
    /// Show pending changes and conflicts
    Plan {
        #[command(flatten)]
        selection: Selection,
        /// Include unified text diffs for conflicts (may reveal private data)
        #[arg(long)]
        diff: bool,
    },
    /// Preflight the selection, deploy missing resources and verify
    Apply(Selection),
    /// Fail if any selected requirement is unsatisfied
    Status(Selection),
}

#[derive(Subcommand)]
enum Profile {
    /// Print tracked profile names, one per line
    List,
}

#[derive(Args, Default)]
struct Selection {
    /// Select a profile instead of the host defaults (repeatable)
    #[arg(long = "profile", value_name = "NAME")]
    profiles: Vec<String>,
    /// Limit work to one resource type
    #[arg(long, value_enum)]
    only: Option<Scope>,
    /// Include satisfied resources
    #[arg(short, long)]
    verbose: bool,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match execute(cli) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("makeitso: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn execute(cli: Cli) -> anyhow::Result<bool> {
    let (action, selection) = match cli.command {
        Commands::Init {
            repository,
            profiles,
        } => {
            makeitso::init(cli.config.as_deref(), repository, profiles)?;
            return Ok(true);
        }
        Commands::Profile { .. } => (Action::List, Selection::default()),
        Commands::Plan { diff, selection } => (Action::Plan { diff }, selection),
        Commands::Apply(sel) => (Action::Apply, sel),
        Commands::Status(sel) => (Action::Status, sel),
    };
    run(
        Platform::detect()?,
        cli.config.as_deref(),
        &selection.profiles,
        selection.only,
        action,
        selection.verbose,
    )
}
