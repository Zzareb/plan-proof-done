//! The plan, its steps and their proofs, and where they are stored (`.ppd/plan.json`).

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const DIR: &str = ".ppd";

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Pending,
    Active,
    Done,
    Blocked,
}

impl Status {
    pub fn icon(self) -> &'static str {
        match self {
            Status::Pending => "○",
            Status::Active => "◐",
            Status::Done => "✓",
            Status::Blocked => "✗",
        }
    }

    pub fn is_open(self) -> bool {
        matches!(self, Status::Pending | Status::Active)
    }
}

/// What a proof shows. Everything but `Note` is checked by ppd itself, not taken on the agent's word.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Evidence {
    /// ppd ran the command; it passes when it exits 0 (and every declared output file was written).
    Command {
        command: String,
        exit_code: Option<i32>,
        /// The last lines of output.
        output: String,
        secs: f64,
        /// The full output, saved under `.ppd/`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        log: Option<String>,
        /// Files the command was declared to produce (reports, CSV, JSON, screenshots...), snapshotted.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        outputs: Vec<Artifact>,
    },
    /// The file exists and changed since the plan started; a copy is kept so it can be reviewed later.
    File { file: Artifact },
    /// The commit exists in this repository.
    Commit { rev: String, sha: String, subject: String },
    /// Free text from the agent. Recorded, but never enough on its own.
    Note { text: String },
    /// A person approved the step in the TUI or with `ppd approve`.
    Human { text: String },
}

impl Evidence {
    pub fn label(&self) -> &'static str {
        match self {
            Evidence::Command { .. } => "command",
            Evidence::File { .. } => "file",
            Evidence::Commit { .. } => "commit",
            Evidence::Note { .. } => "note",
            Evidence::Human { .. } => "human",
        }
    }

    pub fn summary(&self) -> String {
        match self {
            Evidence::Command { command, exit_code, secs, .. } => {
                let code = exit_code.map_or("killed".to_string(), |c| format!("exit {c}"));
                format!("`{command}` → {code} in {secs:.1}s")
            }
            Evidence::File { file } => file.summary(),
            Evidence::Commit { sha, subject, .. } => format!("{} {subject}", &sha[..sha.len().min(10)]),
            Evidence::Note { text } | Evidence::Human { text } => text.clone(),
        }
    }
}

/// A file kept as evidence: its hash, and a snapshot under `.ppd/artifacts/`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Artifact {
    pub path: String,
    pub sha256: String,
    pub bytes: u64,
    /// Path of the snapshot, relative to `.ppd/`; none when the file was too big to copy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<String>,
}

impl Artifact {
    pub fn summary(&self) -> String {
        format!("{} ({}, sha256 {})", self.path, human_bytes(self.bytes), &self.sha256[..12])
    }
}

pub fn human_bytes(n: u64) -> String {
    match n {
        0..1024 => format!("{n} B"),
        1024..1_048_576 => format!("{:.1} KB", n as f64 / 1024.0),
        _ => format!("{:.1} MB", n as f64 / 1_048_576.0),
    }
}

impl Proof {
    /// Everything that can be opened for this proof: (title, file under `.ppd/`).
    pub fn viewables(&self) -> Vec<(String, Option<String>)> {
        match &self.evidence {
            Evidence::Command { command, log, outputs, .. } => {
                let mut v = vec![(format!("output of `{command}`"), log.clone())];
                v.extend(outputs.iter().map(|a| (a.path.clone(), a.snapshot.clone())));
                v
            }
            Evidence::File { file } => vec![(file.path.clone(), file.snapshot.clone())],
            _ => Vec::new(),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Proof {
    pub at: u64,
    pub ok: bool,
    #[serde(flatten)]
    pub evidence: Evidence,
}

/// A step as the agent (or person) writes it when planning.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NewStep {
    pub title: String,
    pub done_when: String,
    /// The command that proves the step: when set, only a passing run of exactly this command counts.
    pub check: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Step {
    pub id: u32,
    pub title: String,
    /// What counts as proof that this step is done, written when the plan is made.
    #[serde(default)]
    pub done_when: String,
    /// When set, the step is done only once ppd has run exactly this command and it passed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<String>,
    pub status: Status,
    #[serde(default)]
    pub proofs: Vec<Proof>,
    /// Why the agent marked the step blocked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked_reason: Option<String>,
    /// A person's note when they reopened the step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reopened_at: Option<u64>,
    /// When the person validated this step's definition of done (`done_when` and `check`).
    /// Changing the definition clears it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub validated_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done_at: Option<u64>,
}

impl Step {
    pub fn new(id: u32, s: &NewStep) -> Step {
        Step {
            id,
            title: s.title.trim().to_string(),
            done_when: s.done_when.trim().to_string(),
            check: s.check.as_deref().map(str::trim).filter(|c| !c.is_empty()).map(str::to_string),
            status: Status::Pending,
            proofs: Vec::new(),
            blocked_reason: None,
            review: None,
            reopened_at: None,
            validated_at: None,
            done_at: None,
        }
    }

    /// Whether the step's proofs are enough to mark it done; the error says what is missing.
    pub fn check_done(&self) -> std::result::Result<(), String> {
        let last_cmd = self.proofs.iter().rev().find(|p| matches!(p.evidence, Evidence::Command { .. }));
        if let Some(p) = last_cmd.filter(|p| !p.ok) {
            return Err(format!("the latest command proof failed ({}); fix it and prove again", p.evidence.summary()));
        }
        let reopened_at = self.reopened_at.unwrap_or(0);
        if let Some(check) = &self.check {
            let last = self
                .proofs
                .iter()
                .rev()
                .find(|p| matches!(&p.evidence, Evidence::Command { command, .. } if command == check));
            return match last {
                Some(p) if p.ok && p.at >= reopened_at => Ok(()),
                Some(p) if !p.ok => {
                    Err(format!("the step's check `{check}` failed on its latest run; fix it and prove again"))
                }
                _ => Err(format!("run the step's check: `ppd prove {} --check` (runs `{check}`)", self.id)),
            };
        }
        let counts = |p: &&Proof| p.ok && !matches!(p.evidence, Evidence::Note { .. }) && p.at >= reopened_at;
        if self.proofs.iter().any(|p| counts(&p)) {
            Ok(())
        } else if self.reopened_at.is_some() {
            Err("a person reopened this step; add a new proof that addresses their note".into())
        } else {
            Err("no proof yet: add a command, file or commit proof (a note alone is not proof)".into())
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Plan {
    pub id: String,
    pub title: String,
    pub created: u64,
    pub steps: Vec<Step>,
    /// How many times in a row the Stop hook kept Claude working without progress.
    #[serde(default)]
    pub stop_blocks: u32,
    #[serde(default)]
    pub stop_fingerprint: String,
    /// The person's note when they sent the proof definitions (step 0) back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proof_review: Option<String>,
    /// Claude Code sessions that worked on this plan; the Stop hook only keeps those working.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sessions: Vec<String>,
    /// The file on disk does not match its signature: something other than ppd changed it.
    #[serde(skip)]
    pub tampered: bool,
}

/// Step 0 of every plan: agreeing on what proves each step. Claude writes it, the person validates it.
pub const STEP0: &str = "Agree on what proves each step";

impl Plan {
    pub fn new(id: String, title: &str, steps: &[NewStep]) -> Plan {
        let created = now();
        Plan {
            id,
            title: title.trim().to_string(),
            created,
            steps: steps.iter().enumerate().map(|(i, s)| Step::new(i as u32 + 1, s)).collect(),
            stop_blocks: 0,
            stop_fingerprint: String::new(),
            proof_review: None,
            sessions: Vec::new(),
            tampered: false,
        }
    }

    pub fn step(&self, id: u32) -> Result<&Step> {
        self.steps
            .iter()
            .find(|s| s.id == id)
            .with_context(|| format!("no step {id} (steps are 1..={})", self.steps.len()))
    }

    pub fn step_mut(&mut self, id: u32) -> Result<&mut Step> {
        let n = self.steps.len();
        self.steps.iter_mut().find(|s| s.id == id).with_context(|| format!("no step {id} (steps are 1..={n})"))
    }

    pub fn open(&self) -> impl Iterator<Item = &Step> {
        self.steps.iter().filter(|s| s.status.is_open())
    }

    pub fn is_complete(&self) -> bool {
        self.steps.iter().all(|s| s.status == Status::Done)
    }

    pub fn count(&self, st: Status) -> usize {
        self.steps.iter().filter(|s| s.status == st).count()
    }

    /// Steps whose definition of done the person has not validated yet (done steps excluded).
    pub fn unvalidated(&self) -> impl Iterator<Item = &Step> {
        self.steps.iter().filter(|s| s.status != Status::Done && s.validated_at.is_none())
    }

    /// Step 0's status: done once every definition is validated, blocked when the person sent it back.
    pub fn step0_status(&self) -> Status {
        if self.unvalidated().next().is_none() {
            Status::Done
        } else if self.proof_review.is_some() {
            Status::Blocked
        } else {
            Status::Active
        }
    }

    /// Only the person can move on: every open step is proven and waits for its definition to be validated.
    pub fn waiting_on_person(&self) -> bool {
        self.proof_review.is_none()
            && self.open().next().is_some()
            && self.open().all(|s| s.validated_at.is_none() && s.check_done().is_ok())
    }

    /// Changes whenever a step changes status, definition or validation, or gets a proof: progress, for the Stop hook.
    pub fn fingerprint(&self) -> String {
        let evidence = |s: &Step| s.proofs.iter().filter(|p| !matches!(p.evidence, Evidence::Note { .. })).count();
        let def = |s: &Step| s.done_when.len() + s.check.as_ref().map_or(0, |c| c.len() + 1);
        self.steps
            .iter()
            .map(|s| format!("{}{:?}{}/{}{}", s.id, s.status, evidence(s), def(s), s.validated_at.is_some()))
            .collect::<Vec<_>>()
            .join(",")
    }
}

/// Where plans live: `.ppd/plans/<id>.json` at the project root, with `.ppd/active` naming the
/// plan the agent works on.
#[derive(Clone)]
pub struct Store {
    pub root: PathBuf,
    /// Look at this plan instead of the active one (the TUI browsing an older plan).
    pub plan_id: Option<String>,
}

impl Store {
    pub fn at(root: impl Into<PathBuf>) -> Store {
        Store { root: root.into(), plan_id: None }
    }

    /// `$PPD_ROOT`, else the nearest directory up from `start` with `.ppd/` or `.git`, else `start`.
    pub fn find_from(start: &Path) -> Store {
        if let Some(r) = std::env::var_os("PPD_ROOT").filter(|r| !r.is_empty()) {
            return Store::at(r);
        }
        let root = start.ancestors().find(|d| d.join(DIR).is_dir() || d.join(".git").exists()).unwrap_or(start);
        Store::at(root)
    }

    pub fn find() -> Result<Store> {
        Ok(Store::find_from(&std::env::current_dir()?))
    }

    pub fn for_plan(&self, id: &str) -> Store {
        Store { root: self.root.clone(), plan_id: Some(id.to_string()) }
    }

    pub fn dir(&self) -> PathBuf {
        self.root.join(DIR)
    }

    fn plans_dir(&self) -> PathBuf {
        self.dir().join("plans")
    }

    fn path_of(&self, id: &str) -> PathBuf {
        self.plans_dir().join(format!("{id}.json"))
    }

    pub fn active_id(&self) -> Option<String> {
        let id = std::fs::read_to_string(self.dir().join("active")).ok()?.trim().to_string();
        (!id.is_empty()).then_some(id)
    }

    /// The file of the plan this store looks at (for the TUI to watch).
    pub fn plan_path(&self) -> Option<PathBuf> {
        self.plan_id.clone().or_else(|| self.active_id()).map(|id| self.path_of(&id))
    }

    pub fn load_id(&self, id: &str) -> Result<Option<Plan>> {
        let path = self.path_of(id);
        match std::fs::read_to_string(&path) {
            Ok(s) => {
                let mut plan: Plan = serde_json::from_str(&s).with_context(|| format!("reading {}", path.display()))?;
                let sig = std::fs::read_to_string(path.with_extension("sig")).unwrap_or_default();
                plan.tampered = sig.trim() != sign(s.as_bytes())?;
                Ok(Some(plan))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
        }
    }

    /// The plan this store looks at: the active one unless `plan_id` is set.
    pub fn load(&self) -> Result<Option<Plan>> {
        match self.plan_id.clone().or_else(|| self.active_id()) {
            Some(id) => self.load_id(&id),
            None => Ok(None),
        }
    }

    pub fn require(&self) -> Result<Plan> {
        match self.load()? {
            Some(p) if p.tampered => bail!(
                "plan \"{}\" was changed outside ppd (its signature does not match). Nothing can change until \
                 the person checks it and runs `ppd trust` in their terminal",
                p.title
            ),
            Some(p) => Ok(p),
            None => bail!("no plan yet: create one with `ppd plan` or the plan_create tool"),
        }
    }

    /// Every plan, newest first.
    pub fn list(&self) -> Result<Vec<Plan>> {
        let mut plans = Vec::new();
        let Ok(entries) = std::fs::read_dir(self.plans_dir()) else { return Ok(plans) };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if let Some(id) = name.strip_suffix(".json") {
                if let Some(p) = self.load_id(id)? {
                    plans.push(p);
                }
            }
        }
        plans.sort_by(|a, b| b.created.cmp(&a.created).then(b.id.cmp(&a.id)));
        Ok(plans)
    }

    fn init(&self) -> Result<()> {
        std::fs::create_dir_all(self.plans_dir())?;
        let ignore = self.dir().join(".gitignore");
        if !ignore.exists() {
            // Proof output can hold secrets: keep .ppd/ out of git unless the person removes this file.
            std::fs::write(
                &ignore,
                "# Written by ppd: proof output can contain secrets. Delete this file to commit plans.\n*\n",
            )?;
        }
        Ok(())
    }

    /// Write atomically, so the TUI never reads half a file.
    pub fn save(&self, plan: &Plan) -> Result<()> {
        self.init()?;
        let path = self.path_of(&plan.id);
        let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
        let text = serde_json::to_string_pretty(plan)? + "\n";
        let sig_tmp = path.with_extension(format!("sig.{}.tmp", std::process::id()));
        std::fs::write(&sig_tmp, sign(text.as_bytes())? + "\n")?;
        std::fs::write(&tmp, text)?;
        std::fs::rename(&sig_tmp, path.with_extension("sig"))?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }

    pub fn set_active(&self, id: &str) -> Result<()> {
        if !self.path_of(id).exists() {
            bail!("no plan {id} (see `ppd plans`)");
        }
        self.init()?;
        std::fs::write(self.dir().join("active"), format!("{id}\n"))?;
        Ok(())
    }

    /// Hold `.ppd/lock` while reading, changing and writing a plan, so two writers (the TUI and
    /// Claude) never lose each other's change. A lock older than 30 seconds is stale and taken over.
    pub fn lock(&self) -> Result<Lock> {
        self.init()?;
        let path = self.dir().join("lock");
        let start = std::time::Instant::now();
        loop {
            match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(_) => return Ok(Lock { path }),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    let age = std::fs::metadata(&path)
                        .and_then(|m| m.modified())
                        .ok()
                        .and_then(|t| t.elapsed().ok())
                        .unwrap_or_default();
                    if age > std::time::Duration::from_secs(30) {
                        let _ = std::fs::remove_file(&path);
                        continue;
                    }
                    if start.elapsed() > std::time::Duration::from_secs(10) {
                        bail!("{} is held by another ppd; if none is running, delete it", path.display());
                    }
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                Err(e) => return Err(e).with_context(|| format!("creating {}", path.display())),
            }
        }
    }

    /// A new, unused plan id: the time in milliseconds.
    pub fn new_id(&self) -> String {
        let mut ms = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
        while self.path_of(&ms.to_string()).exists() {
            ms += 1;
        }
        ms.to_string()
    }

    /// Where artifacts are kept, and a path for one, relative to `.ppd/`.
    pub fn artifact_rel(&self, name: &str) -> String {
        format!("artifacts/{name}")
    }

    pub fn resolve(&self, rel: &str) -> PathBuf {
        self.dir().join(rel)
    }
}

/// Removes the lock file when dropped.
pub struct Lock {
    path: PathBuf,
}

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Where the signing key lives: `$PPD_KEY_FILE`, else `~/.config/ppd/key` (outside the project,
/// so a script in the repository cannot re-sign a plan it edited; the guard hook keeps Claude out).
pub fn key_path() -> PathBuf {
    if let Some(p) = std::env::var_os("PPD_KEY_FILE").filter(|p| !p.is_empty()) {
        return PathBuf::from(p);
    }
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(|| PathBuf::from("."));
    config.join("ppd").join("key")
}

fn key() -> Result<Vec<u8>> {
    let path = key_path();
    if let Ok(k) = std::fs::read(&path) {
        if k.len() >= 32 {
            return Ok(k);
        }
    }
    use std::io::{Read, Write};
    use std::os::unix::fs::OpenOptionsExt;
    let mut k = vec![0u8; 32];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut k)?;
    std::fs::create_dir_all(path.parent().context("key dir")?)?;
    match std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path) {
        Ok(mut f) => f.write_all(&k)?,
        // Another ppd created it first: use that one.
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            std::thread::sleep(std::time::Duration::from_millis(50));
            return std::fs::read(&path).with_context(|| format!("reading {}", path.display()));
        }
        Err(e) => return Err(e).with_context(|| format!("creating {}", path.display())),
    }
    Ok(k)
}

/// HMAC-SHA256 of `msg` with the signing key, as hex.
pub fn sign(msg: &[u8]) -> Result<String> {
    use sha2::{Digest, Sha256};
    let mut k = key()?;
    if k.len() > 64 {
        k = Sha256::digest(&k).to_vec();
    }
    k.resize(64, 0);
    let pad = |b: u8| k.iter().map(|x| x ^ b).collect::<Vec<u8>>();
    let inner = Sha256::new().chain_update(pad(0x36)).chain_update(msg).finalize();
    let outer = Sha256::new().chain_update(pad(0x5c)).chain_update(inner).finalize();
    Ok(format!("{outer:x}"))
}
