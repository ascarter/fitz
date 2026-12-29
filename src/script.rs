//! Explicitly invoked local scripts, independent of deployment.
use crate::{config, process};
use anyhow::{Context, Result, ensure};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs,
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
};

#[derive(clap::Subcommand)]
pub enum Command {
    /// List executable files relative to scripts/
    List,
    /// Run a listed script from the configuration directory
    Run {
        /// Script name followed by arguments passed directly to it
        #[arg(required = true, num_args = 1.., trailing_var_arg = true, value_name = "SCRIPT")]
        args: Vec<OsString>,
    },
}

fn discover(root: &Path, dir: &Path, scripts: &mut BTreeMap<String, PathBuf>) -> Result<()> {
    for entry in fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))? {
        let entry = entry?;
        let path = entry.path();
        let Some(name) = path.strip_prefix(root)?.to_str() else {
            continue;
        };
        if entry.file_name().as_encoded_bytes().starts_with(b".") || name.contains(char::is_control)
        {
            continue;
        }
        let kind = entry.file_type()?;
        if kind.is_dir() {
            discover(root, &path, scripts)?;
        } else if kind.is_file() && process::executable(&path) {
            scripts.insert(name.to_owned(), path);
        }
    }
    Ok(())
}

pub fn run(explicit: Option<&Path>, command: Command) -> Result<()> {
    let entry = config::entry(&config::discover(explicit)?)?;
    let root = entry.parent().context("missing configuration directory")?;
    let dir = root.join("scripts");
    ensure!(!dir.is_symlink(), "expected a real scripts directory");
    let mut scripts = BTreeMap::new();
    if dir.try_exists()? {
        discover(&dir, &dir, &mut scripts)?;
    }
    match command {
        Command::List => {
            if scripts.is_empty() {
                println!("No scripts found in {}.", dir.display());
            }
            for name in scripts.keys() {
                println!("{name}");
            }
            Ok(())
        }
        Command::Run { args } => {
            let (name, args) = args.split_first().context("missing script name")?;
            let name = name.to_str().context("expected UTF-8 script name")?;
            let args = match args {
                [first, rest @ ..] if first == "--" => rest,
                _ => args,
            };
            let path = scripts
                .get(name)
                .with_context(|| format!("unknown script {name:?}, see fitz script list"))?;
            let error = std::process::Command::new(path)
                .current_dir(root)
                .args(args)
                .exec();
            Err(error).with_context(|| format!("running {}", path.display()))
        }
    }
}
