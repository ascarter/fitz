use anyhow::{Context, Result, ensure};
use std::os::unix::fs::PermissionsExt;
use std::process::{Command, Output};

pub fn executable(path: &std::path::Path) -> bool {
    path.metadata()
        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

pub fn available(program: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|p| executable(&p.join(program))))
}
pub fn capture(cmd: &mut Command) -> Result<Output> {
    cmd.env("LC_ALL", "C")
        .output()
        .with_context(|| format!("cannot start {cmd:?}"))
}
pub fn query(cmd: &mut Command) -> Result<String> {
    let out = capture(cmd)?;
    ensure!(
        out.status.success(),
        "{cmd:?} failed ({}): {}",
        out.status,
        String::from_utf8_lossy(&out.stderr).trim()
    );
    String::from_utf8(out.stdout).with_context(|| format!("invalid UTF-8 in {cmd:?} output"))
}
pub fn run(cmd: &mut Command) -> Result<()> {
    let status = cmd
        .status()
        .with_context(|| format!("cannot start {cmd:?}"))?;
    ensure!(status.success(), "{cmd:?} failed ({status})");
    Ok(())
}
pub fn digest(file: &std::path::Path) -> Result<String> {
    use sha2::{Digest, Sha256};
    let mut data = std::fs::File::open(file)?;
    let mut hash = Sha256::new();
    std::io::copy(&mut data, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}
