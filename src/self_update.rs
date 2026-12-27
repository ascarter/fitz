use crate::{config, process};
use anyhow::{Context, Result, ensure};
use std::{
    env, fs,
    os::unix::{fs::MetadataExt, process::CommandExt},
    process::Command,
};

const RELEASES: &str = "https://github.com/ascarter/fitz/releases";
const CURRENT: &str = env!("CARGO_PKG_VERSION");

fn version(input: &str) -> Result<[u64; 3]> {
    let mut parts = input.split('.');
    let mut numbers = [0; 3];
    for n in &mut numbers {
        let part = parts.next().context("missing version component")?;
        *n = part.parse()?;
        ensure!(part == n.to_string(), "invalid version component");
    }
    ensure!(parts.next().is_none(), "unexpected version suffix");
    Ok(numbers)
}

fn latest() -> Result<String> {
    let url = process::query(Command::new("curl").args([
        "-q",
        "--proto",
        "=https",
        "--proto-redir",
        "=https",
        "-fsSIL",
        "--max-time",
        "30",
        "-o",
        "/dev/null",
        "-w",
        "%{url_effective}",
        &format!("{RELEASES}/latest"),
    ]))?;
    let tag = url
        .trim()
        .strip_prefix(&format!("{RELEASES}/tag/v"))
        .context("unexpected GitHub release URL")?;
    Ok(tag.to_owned())
}

/// A standalone update can run even when the current manifest is unreadable.
pub fn self_update(resume: bool) -> Result<()> {
    let home = config::home()?;
    let dest = home.join(".local/bin/fitz");
    let running = env::current_exe()?.canonicalize()?;
    let standalone = running == dest && !dest.is_symlink() && fs::metadata(&running)?.nlink() == 1;
    if !standalone {
        ensure!(
            resume,
            "self-update requires the standalone executable at {}. Update this installation with its original manager",
            dest.display()
        );
        println!("Fitz {CURRENT} (external installation).");
        return Ok(());
    }
    let old = process::digest(&running)?;
    let release = latest().context("checking for a Fitz release")?;
    let latest_version = version(&release).context("invalid Fitz release version")?;
    let current = version(CURRENT)?;
    if latest_version <= current {
        if latest_version == current {
            println!("Fitz {CURRENT} is up to date.");
        } else {
            println!("Fitz {CURRENT} is newer than the latest release ({release}).");
        }
        return Ok(());
    }
    // Use the same archive checks and same-filesystem replacement as first install.
    let status = Command::new("/bin/sh")
        .args([
            "-c",
            include_str!("../install.sh"),
            "install.sh",
            "--version",
            &release,
            "--replace-sha256",
            &old,
        ])
        .status()
        .context("starting the embedded Fitz installer")?;
    ensure!(status.success(), "Fitz installer failed ({status})");
    if !resume {
        println!("Updated Fitz {CURRENT} to {release}");
    }
    if resume {
        // The new version must parse the original arguments and load the manifest.
        let err = Command::new(&dest)
            .args(env::args_os().skip(1))
            .arg("--no-self-update")
            .exec();
        return Err(err).context("Fitz was updated. Rerun fitz update to continue");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compare_stable_versions_numerically() {
        assert!(version("0.10.0").unwrap() > version("0.9.9").unwrap());
        for bad in [
            "",
            "0.3",
            "0.3.0-rc1",
            "0.3.0.1",
            "00.3.0",
            "+1.2.3",
            "1.2.3/other",
        ] {
            assert!(version(bad).is_err());
        }
    }
}
