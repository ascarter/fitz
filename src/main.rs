use clap::{Args, Parser, Subcommand};
use outpost_cli::{Action, Platform, Scope, run};
use std::{path::PathBuf, process::ExitCode};

/// Provision a workstation from a TOML manifest.
#[derive(Parser)]
#[command(name = "outpost", version, arg_required_else_help = true)]
struct Cli {
    /// Manifest (overrides OUTPOST_CONFIG, then OUTPOST_CONFIG_DIR/config.toml, then $XDG_CONFIG_HOME/outpost/config.toml)
    #[arg(long, global = true, value_name = "PATH")]
    config: Option<PathBuf>,
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Create a commented manifest without overwriting an existing file
    Init,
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
    /// Fast-forward configuration, upgrade all packages in selected managers, apply and verify
    Update {
        #[command(flatten)]
        selection: Selection,
        /// Skip Git synchronization, using current files as-is
        #[arg(long)]
        no_sync: bool,
    },
}

#[derive(Args)]
struct Selection {
    /// Limit inspection and deployment to one resource type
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
            eprintln!("outpost: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn execute(cli: Cli) -> anyhow::Result<bool> {
    let (action, selection) = match cli.command {
        Commands::Init => {
            outpost_cli::init(cli.config.as_deref())?;
            return Ok(true);
        }
        Commands::Plan { diff, selection } => (Action::Plan { diff }, selection),
        Commands::Apply(sel) => (Action::Apply, sel),
        Commands::Status(sel) => (Action::Status, sel),
        Commands::Update { no_sync, selection } => (Action::Update { no_sync }, selection),
    };
    run(
        Platform::detect()?,
        cli.config.as_deref(),
        selection.only,
        action,
        selection.verbose,
    )
}
