use clap::{Args, Parser, Subcommand};
use makeitso::{Action, Platform, Scope, run};
use std::{path::PathBuf, process::ExitCode};

/// Make it so. Provision a workstation from local, Git-tracked roles.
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
    /// Discover tracked roles, without inspecting the host
    Roles {
        #[command(subcommand)]
        command: Roles,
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
enum Roles {
    /// Print tracked role names, one per line
    List,
}

#[derive(Args, Default)]
struct Selection {
    /// Select a role instead of the host defaults (repeatable)
    #[arg(long = "role", value_name = "NAME")]
    roles: Vec<String>,
    /// Limit work to one resource type
    #[arg(long, value_enum)]
    only: Option<Scope>,
    /// Include satisfied resources
    #[arg(short, long)]
    verbose: bool,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let (action, selection) = match cli.command {
        Commands::Roles { .. } => (Action::List, Selection::default()),
        Commands::Plan { diff, selection } => (Action::Plan { diff }, selection),
        Commands::Apply(sel) => (Action::Apply, sel),
        Commands::Status(sel) => (Action::Status, sel),
    };
    let result = Platform::detect().and_then(|platform| {
        run(
            platform,
            cli.config.as_deref(),
            &selection.roles,
            selection.only,
            action,
            selection.verbose,
        )
    });
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("makeitso: {error:#}");
            ExitCode::FAILURE
        }
    }
}
