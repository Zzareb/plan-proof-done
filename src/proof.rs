//! Collecting evidence: ppd runs the command, hashes the file or resolves the commit itself.

use crate::plan::{now, Evidence, Proof};
use anyhow::{bail, Context, Result};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Lines of command output kept as evidence.
const TAIL_LINES: usize = 40;

pub const DEFAULT_TIMEOUT: u64 = 600;

/// What the agent offers as proof.
#[derive(Debug, Clone)]
pub enum Offer {
    Command { command: String, timeout: u64 },
    File(String),
    Commit(String),
    Note(String),
}

pub fn collect(root: &Path, offer: &Offer) -> Result<Proof> {
    let (ok, evidence) = match offer {
        Offer::Command { command, timeout } => run(root, command, *timeout)?,
        Offer::File(path) => file(root, path)?,
        Offer::Commit(rev) => commit(root, rev)?,
        Offer::Note(text) => {
            if text.trim().is_empty() {
                bail!("the note is empty");
            }
            (true, Evidence::Note { text: text.trim().to_string() })
        }
    };
    Ok(Proof { at: now(), ok, evidence })
}

fn tail(s: &str) -> String {
    let lines: Vec<&str> = s.lines().collect();
    lines[lines.len().saturating_sub(TAIL_LINES)..].join("\n")
}

/// Run `command` with `sh -c` in `root`; it passes when it exits 0 within `timeout` seconds.
pub fn run(root: &Path, command: &str, timeout: u64) -> Result<(bool, Evidence)> {
    if command.trim().is_empty() {
        bail!("the command is empty");
    }
    let start = Instant::now();
    let mut child = Command::new("sh")
        .arg("-c")
        .arg(format!("{command} 2>&1"))
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("running sh")?;
    let mut out = child.stdout.take().context("no stdout")?;
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = out.read_to_end(&mut buf);
        buf
    });
    let limit = Duration::from_secs(timeout.max(1));
    let status = loop {
        if let Some(st) = child.try_wait()? {
            break Some(st);
        }
        if start.elapsed() > limit {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let mut output = tail(&String::from_utf8_lossy(&reader.join().unwrap_or_default()));
    if status.is_none() {
        output.push_str(&format!("\n[ppd: killed after {timeout}s]"));
    }
    let exit_code = status.and_then(|s| s.code());
    Ok((
        exit_code == Some(0),
        Evidence::Command {
            command: command.trim().to_string(),
            exit_code,
            output,
            secs: start.elapsed().as_secs_f64(),
        },
    ))
}

pub fn file(root: &Path, path: &str) -> Result<(bool, Evidence)> {
    let full = root.join(path);
    let bytes = std::fs::read(&full).with_context(|| format!("{path} does not exist or cannot be read"))?;
    let sha256 = format!("{:x}", Sha256::digest(&bytes));
    Ok((true, Evidence::File { path: path.to_string(), sha256, bytes: bytes.len() as u64 }))
}

fn git(root: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git").args(args).current_dir(root).output().context("running git")?;
    if !out.status.success() {
        bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

pub fn commit(root: &Path, rev: &str) -> Result<(bool, Evidence)> {
    let sha = git(root, &["rev-parse", "--verify", &format!("{rev}^{{commit}}")])
        .with_context(|| format!("{rev} is not a commit in this repository"))?;
    let subject = git(root, &["log", "-1", "--format=%s", &sha])?;
    Ok((true, Evidence::Commit { rev: rev.to_string(), sha, subject }))
}
