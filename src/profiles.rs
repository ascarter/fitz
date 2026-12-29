//! Profiles are ordinary manifests selected through the local include array.
use crate::config;
use anyhow::{Context, Result, ensure};
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
};
use toml_edit::{Array, DocumentMut, Item};

#[derive(clap::Subcommand)]
pub enum Command {
    /// Show available profiles and their current selection
    List,
    /// Show only active profile names
    Status,
    /// Add a profile to config.local.toml without applying it
    Enable { name: String },
    /// Remove a profile from local selection without uninstalling anything
    Disable { name: String },
}

fn discover(root: &Path) -> Result<BTreeMap<String, PathBuf>> {
    let dir = root.join("profiles");
    let mut profiles = BTreeMap::new();
    ensure!(!dir.is_symlink(), "expected a real profiles directory");
    if !dir.try_exists()? {
        return Ok(profiles);
    }
    for file in fs::read_dir(dir)? {
        let file = file?;
        let path = file.path();
        let Some(name) = path.file_stem().and_then(|n| n.to_str()) else {
            continue;
        };
        if path.extension().is_some_and(|ext| ext == "toml")
            && crate::model::identifier(name)
            && !name.ends_with(".local")
            && file.file_type()?.is_file()
        {
            profiles.insert(name.to_owned(), path);
        }
    }
    Ok(profiles)
}

pub fn run(explicit: Option<&Path>, command: Command) -> Result<()> {
    let entry = config::entry(&config::discover(explicit)?)?;
    ensure!(
        entry.ends_with("config.toml"),
        "profiles require a config.toml entry point"
    );
    let root = entry.parent().context("missing configuration directory")?;
    let profiles = discover(root)?;
    let (name, enable) = match command {
        Command::List | Command::Status => {
            let list = matches!(command, Command::List);
            let loaded = config::load(entry.clone())?;
            if list && profiles.is_empty() {
                println!("No profiles found in {}.", root.join("profiles").display());
            }
            for (name, path) in profiles {
                let active = loaded.iter().any(|m| m.origin == path);
                if list && active {
                    println!("{name} (active)");
                } else if list || active {
                    println!("{name}");
                }
            }
            return Ok(());
        }
        Command::Enable { name } => (name, true),
        Command::Disable { name } => (name, false),
    };
    let local = root.join("config.local.toml");
    let exists = local.try_exists()?;
    ensure!(
        !local.is_symlink() && (!exists || local.is_file()),
        "expected a regular file at {}",
        local.display()
    );
    let original = if exists {
        fs::read_to_string(&local)?
    } else {
        String::new()
    };
    let mut doc = original
        .parse::<DocumentMut>()
        .with_context(|| format!("parsing {}", local.display()))?;
    let includes = doc
        .entry("include")
        .or_insert_with(|| Item::Value(Array::new().into()))
        .as_array_mut()
        .context("config.local.toml include must be an array")?;
    let file = format!("profiles/{name}.toml");
    let selected =
        |v: &toml_edit::Value| v.as_str().is_some_and(|s| Path::new(s) == Path::new(&file));
    let direct = includes.iter().any(selected);
    let profile = profiles.get(&name);
    ensure!(
        profile.is_some() || (!enable && direct && config::missing_profile(root, &file)?),
        "unknown profile {name:?}. Run fitz profiles list"
    );
    let active = |m: &config::Loaded| Some(&m.origin) == profile;
    let state = if enable { "enabled" } else { "disabled" };
    if enable && !direct {
        if config::load(entry.clone())?.iter().any(active) {
            println!("{name} is already enabled by another include.");
            return Ok(());
        }
        includes.push(&file);
    } else if !enable {
        includes.retain(|v| !selected(v));
    }
    let updated = doc.to_string();
    let loaded = config::load_with_local(entry.clone(), Some(toml::from_str(&updated)?))?;
    ensure!(
        loaded.iter().any(active) == enable,
        "{name} is enabled by another include. Review shared manifests and wildcard includes"
    );
    if direct == enable {
        println!("{name} is already {state}.");
        return Ok(());
    }
    let mut temp = tempfile::NamedTempFile::new_in(root)?;
    temp.write_all(updated.as_bytes())?;
    if exists {
        ensure!(
            !local.is_symlink() && fs::read_to_string(&local)? == original,
            "config.local.toml changed during selection"
        );
        temp.as_file()
            .set_permissions(fs::metadata(&local)?.permissions())?;
        temp.persist(&local)?;
    } else {
        temp.persist_noclobber(&local)?;
    }
    println!("Profile {name} {state}. Run fitz plan to review changes.");
    Ok(())
}
