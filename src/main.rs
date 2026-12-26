use clap::{Args, CommandFactory, Parser, Subcommand};
use clap_complete::Shell;
use fitz_cli::{Action, Platform, Scope, run};
use std::{path::PathBuf, process::ExitCode};

/// Provision a workstation from a TOML manifest.
#[derive(Parser)]
#[command(name = "fitz", version, arg_required_else_help = true)]
struct Cli {
    /// Manifest (overrides FITZ_CONFIG, then FITZ_CONFIG_DIR/config.toml, then $XDG_CONFIG_HOME/fitz/config.toml)
    #[arg(long, global = true, value_name = "PATH")]
    config: Option<PathBuf>,
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Print a shell completion script
    Completion {
        #[arg(value_enum)]
        shell: Shell,
    },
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
            eprintln!("fitz: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn execute(cli: Cli) -> anyhow::Result<bool> {
    let (action, selection) = match cli.command {
        Commands::Completion { shell } => {
            let mut command = Cli::command();
            let name = command.get_name().to_owned();
            clap_complete::generate(shell, &mut command, name, &mut std::io::stdout());
            return Ok(true);
        }
        Commands::Init => {
            fitz_cli::init(cli.config.as_deref())?;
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
