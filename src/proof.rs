//! Collecting evidence: ppd runs the command, hashes and keeps the file, or resolves the commit itself.

use crate::plan::{now, Artifact, Evidence, Proof, Store};
use anyhow::{bail, Context, Result};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, UNIX_EPOCH};

/// Lines of command output kept in the plan itself; the full output is saved as a log.
const TAIL_LINES: usize = 40;
/// Bigger output is cut (the start and the end are kept).
const MAX_LOG: usize = 5 * 1024 * 1024;
/// Bigger files are hashed but not copied.
const MAX_SNAPSHOT: u64 = 50 * 1024 * 1024;

pub const DEFAULT_TIMEOUT: u64 = 600;

/// What the agent offers as proof.
#[derive(Debug, Clone)]
pub enum Offer {
    /// Run a command; `outputs` are files it must write, kept as evidence.
    Command {
        command: String,
        timeout: u64,
        outputs: Vec<String>,
    },
    File(String),
    Commit(String),
    Note(String),
    /// Run the step's own check command.
    Check {
        outputs: Vec<String>,
    },
}

/// Collect the proof for step `step`. Files and commits must be newer than `since` (the plan's
/// start), so something that existed before the work began does not prove it.
pub fn collect(store: &Store, step: u32, offer: &Offer, since: u64) -> Result<Proof> {
    let at = now();
    let (ok, evidence) = match offer {
        Offer::Command { command, timeout, outputs } => run(store, step, command, *timeout, outputs)?,
        Offer::File(path) => (true, Evidence::File { file: keep(store, path, since)? }),
        Offer::Commit(rev) => commit(&store.root, rev, since)?,
        Offer::Note(text) => {
            if text.trim().is_empty() {
                bail!("the note is empty");
            }
            (true, Evidence::Note { text: text.trim().to_string() })
        }
        Offer::Check { .. } => bail!("internal: resolve the check command first"),
    };
    Ok(Proof { at, ok, evidence })
}

fn tail(s: &str) -> String {
    let lines: Vec<&str> = s.lines().collect();
    lines[lines.len().saturating_sub(TAIL_LINES)..].join("\n")
}

fn mtime(p: &Path) -> Result<u64> {
    Ok(std::fs::metadata(p)?.modified()?.duration_since(UNIX_EPOCH)?.as_secs())
}

/// Snapshot `bytes` under `.ppd/artifacts/`, named by hash so equal files are stored once.
fn store_bytes(store: &Store, name: &str, bytes: &[u8]) -> Result<(String, String)> {
    let sha256 = format!("{:x}", Sha256::digest(bytes));
    let base = Path::new(name).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "file".into());
    let rel = store.artifact_rel(&format!("{}-{base}", &sha256[..16]));
    let full = store.resolve(&rel);
    if !full.exists() {
        std::fs::create_dir_all(full.parent().context("artifact dir")?)?;
        std::fs::write(&full, bytes)?;
    }
    Ok((sha256, rel))
}

/// Hash `path` (relative to the project root), check it changed since `since`, and keep a copy.
pub fn keep(store: &Store, path: &str, since: u64) -> Result<Artifact> {
    let full = store.root.join(path);
    let meta = std::fs::metadata(&full).with_context(|| format!("{path} does not exist"))?;
    if !meta.is_file() {
        bail!("{path} is not a file");
    }
    if mtime(&full)? < since {
        bail!("{path} has not changed since the plan started, so it does not prove this work");
    }
    if meta.len() > MAX_SNAPSHOT {
        let mut f = std::fs::File::open(&full)?;
        let mut h = Sha256::new();
        std::io::copy(&mut f, &mut h)?;
        return Ok(Artifact {
            path: path.into(),
            sha256: format!("{:x}", h.finalize()),
            bytes: meta.len(),
            snapshot: None,
        });
    }
    let bytes = std::fs::read(&full).with_context(|| format!("reading {path}"))?;
    let (sha256, rel) = store_bytes(store, path, &bytes)?;
    Ok(Artifact { path: path.into(), sha256, bytes: bytes.len() as u64, snapshot: Some(rel) })
}

/// Run `command` with `sh -c` in the project root; it passes when it exits 0 within `timeout`
/// seconds and has written every file in `outputs`.
fn run(store: &Store, step: u32, command: &str, timeout: u64, outputs: &[String]) -> Result<(bool, Evidence)> {
    if command.trim().is_empty() {
        bail!("the command is empty");
    }
    let started = now();
    let start = Instant::now();
    let mut child = Command::new("sh")
        .arg("-c")
        .arg(format!("{command} 2>&1"))
        .current_dir(&store.root)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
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
            // Kill the whole group: `sh -c` children would otherwise keep running and hold the pipe open.
            let _ = Command::new("kill").args(["-KILL", "--", &format!("-{}", child.id())]).status();
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let mut raw = reader.join().unwrap_or_default();
    if raw.len() > MAX_LOG {
        let end = raw.split_off(raw.len() - MAX_LOG / 2);
        raw.truncate(MAX_LOG / 2);
        raw.extend_from_slice(b"\n[ppd: output cut]\n");
        raw.extend_from_slice(&end);
    }
    let mut text = String::from_utf8_lossy(&raw).into_owned();
    if status.is_none() {
        text.push_str(&format!("\n[ppd: killed after {timeout}s]"));
    }
    let exit_code = status.and_then(|s| s.code());
    let mut ok = exit_code == Some(0);
    let mut kept = Vec::new();
    for o in outputs {
        match keep(store, o, started) {
            Ok(a) => kept.push(a),
            Err(e) => {
                ok = false;
                text.push_str(&format!("\n[ppd: output file {o}: {e:#}]"));
            }
        }
    }
    let log = (!text.trim().is_empty())
        .then(|| store_bytes(store, &format!("step{step}-{started}.log"), text.as_bytes()).map(|(_, rel)| rel))
        .transpose()?;
    Ok((
        ok,
        Evidence::Command {
            command: command.trim().to_string(),
            exit_code,
            output: tail(&text),
            secs: start.elapsed().as_secs_f64(),
            log,
            outputs: kept,
        },
    ))
}

fn git(root: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git").args(args).current_dir(root).output().context("running git")?;
    if !out.status.success() {
        bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

pub fn commit(root: &Path, rev: &str, since: u64) -> Result<(bool, Evidence)> {
    let sha = git(root, &["rev-parse", "--verify", &format!("{rev}^{{commit}}")])
        .with_context(|| format!("{rev} is not a commit in this repository"))?;
    let at: u64 = git(root, &["log", "-1", "--format=%ct", &sha])?.parse().unwrap_or(0);
    if at < since {
        bail!("{rev} was committed before the plan started, so it does not prove this work");
    }
    let subject = git(root, &["log", "-1", "--format=%s", &sha])?;
    Ok((true, Evidence::Commit { rev: rev.to_string(), sha, subject }))
}
