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
    /// ppd ran the command; it passes when it exits 0.
    Command { command: String, exit_code: Option<i32>, output: String, secs: f64 },
    /// The file exists; its hash is recorded so later changes show.
    File { path: String, sha256: String, bytes: u64 },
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
            Evidence::File { path, sha256, bytes } => format!("{path} ({bytes} bytes, sha256 {})", &sha256[..12]),
            Evidence::Commit { sha, subject, .. } => format!("{} {subject}", &sha[..sha.len().min(10)]),
            Evidence::Note { text } | Evidence::Human { text } => text.clone(),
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

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Step {
    pub id: u32,
    pub title: String,
    /// What counts as proof that this step is done, written when the plan is made.
    #[serde(default)]
    pub done_when: String,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done_at: Option<u64>,
}

impl Step {
    pub fn new(id: u32, title: &str, done_when: &str) -> Step {
        Step {
            id,
            title: title.trim().to_string(),
            done_when: done_when.trim().to_string(),
            status: Status::Pending,
            proofs: Vec::new(),
            blocked_reason: None,
            review: None,
            reopened_at: None,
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
}

impl Plan {
    pub fn new(title: &str, steps: &[(String, String)]) -> Plan {
        let created = now();
        Plan {
            id: created.to_string(),
            title: title.trim().to_string(),
            created,
            steps: steps.iter().enumerate().map(|(i, (t, d))| Step::new(i as u32 + 1, t, d)).collect(),
            stop_blocks: 0,
            stop_fingerprint: String::new(),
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

    /// Changes whenever a step changes status or gets a proof: progress, for the Stop hook.
    pub fn fingerprint(&self) -> String {
        self.steps.iter().map(|s| format!("{}{:?}{}", s.id, s.status, s.proofs.len())).collect::<Vec<_>>().join(",")
    }
}

/// Where the plan lives: `.ppd/` at the project root.
pub struct Store {
    pub root: PathBuf,
}

impl Store {
    /// `$PPD_ROOT`, else the nearest directory up from `start` with `.ppd/` or `.git`, else `start`.
    pub fn find_from(start: &Path) -> Store {
        if let Some(r) = std::env::var_os("PPD_ROOT").filter(|r| !r.is_empty()) {
            return Store { root: PathBuf::from(r) };
        }
        let root =
            start.ancestors().find(|d| d.join(DIR).is_dir() || d.join(".git").exists()).unwrap_or(start).to_path_buf();
        Store { root }
    }

    pub fn find() -> Result<Store> {
        Ok(Store::find_from(&std::env::current_dir()?))
    }

    pub fn dir(&self) -> PathBuf {
        self.root.join(DIR)
    }

    pub fn plan_path(&self) -> PathBuf {
        self.dir().join("plan.json")
    }

    pub fn load(&self) -> Result<Option<Plan>> {
        let path = self.plan_path();
        match std::fs::read_to_string(&path) {
            Ok(s) => Ok(Some(serde_json::from_str(&s).with_context(|| format!("reading {}", path.display()))?)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
        }
    }

    pub fn require(&self) -> Result<Plan> {
        match self.load()? {
            Some(p) => Ok(p),
            None => bail!("no plan yet: create one with `ppd plan` or the plan_create tool"),
        }
    }

    /// Write atomically, so the TUI never reads half a file.
    pub fn save(&self, plan: &Plan) -> Result<()> {
        std::fs::create_dir_all(self.dir())?;
        let tmp = self.dir().join(format!("plan.json.{}.tmp", std::process::id()));
        std::fs::write(&tmp, serde_json::to_string_pretty(plan)? + "\n")?;
        std::fs::rename(&tmp, self.plan_path())?;
        Ok(())
    }

    /// Move the current plan to `.ppd/archive/<id>.json`.
    pub fn archive(&self, plan: &Plan) -> Result<PathBuf> {
        let dir = self.dir().join("archive");
        std::fs::create_dir_all(&dir)?;
        let to = dir.join(format!("{}.json", plan.id));
        std::fs::write(&to, serde_json::to_string_pretty(plan)? + "\n")?;
        Ok(to)
    }
}
