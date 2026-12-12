//! Every change to the plan goes through here: the CLI, the MCP server and the TUI share the rules.

use crate::plan::{now, Evidence, Plan, Proof, Status, Store};
use crate::proof::{self, Offer};
use anyhow::{bail, Result};

/// Parse `title` or `title :: done when` into its two parts.
pub fn parse_step(s: &str) -> (String, String) {
    match s.split_once("::") {
        Some((t, d)) => (t.trim().to_string(), d.trim().to_string()),
        None => (s.trim().to_string(), String::new()),
    }
}

pub fn create(store: &Store, title: &str, steps: &[(String, String)], force: bool) -> Result<String> {
    if title.trim().is_empty() {
        bail!("the plan needs a title");
    }
    if steps.is_empty() || steps.iter().any(|(t, _)| t.trim().is_empty()) {
        bail!("the plan needs at least one step, and every step a title");
    }
    let mut note = String::new();
    if let Some(old) = store.load()? {
        if !old.is_complete() && !force {
            bail!(
                "plan \"{}\" still has {} unfinished step(s); finish it, or replace it with force (the person's call)",
                old.title,
                old.steps.len() - old.count(Status::Done)
            );
        }
        let to = store.archive(&old)?;
        note = format!("\nPrevious plan archived to {}", to.display());
    }
    let plan = Plan::new(title, steps);
    store.save(&plan)?;
    Ok(format!("{}{note}", render(&plan)))
}

pub fn add_step(store: &Store, title: &str, done_when: &str) -> Result<String> {
    if title.trim().is_empty() {
        bail!("the step needs a title");
    }
    let mut plan = store.require()?;
    let id = plan.steps.iter().map(|s| s.id).max().unwrap_or(0) + 1;
    plan.steps.push(crate::plan::Step::new(id, title, done_when));
    store.save(&plan)?;
    Ok(format!("Added step {id}.\n\n{}", render(&plan)))
}

pub fn start(store: &Store, id: u32) -> Result<String> {
    let mut plan = store.require()?;
    let step = plan.step_mut(id)?;
    if step.status == Status::Done {
        bail!("step {id} is already done");
    }
    step.status = Status::Active;
    step.blocked_reason = None;
    let msg = format!("Step {id} started: {}\nDone when: {}", step.title, or_unset(&step.done_when));
    store.save(&plan)?;
    Ok(msg)
}

pub fn prove(store: &Store, id: u32, offer: &Offer) -> Result<String> {
    store.require()?.step(id)?; // fail before running anything
    let p = proof::collect(&store.root, offer)?;
    let mut plan = store.require()?;
    let step = plan.step_mut(id)?;
    if step.status == Status::Pending {
        step.status = Status::Active;
    }
    let mut msg = format!("{} proof for step {id}: {}", if p.ok { "Passing" } else { "FAILING" }, p.evidence.summary());
    if let Evidence::Command { output, .. } = &p.evidence {
        if !p.ok && !output.is_empty() {
            msg.push_str(&format!("\n\nOutput (last lines):\n{output}"));
        }
    }
    if matches!(p.evidence, Evidence::Note { .. }) {
        msg.push_str("\nA note is recorded but is not proof on its own.");
    }
    step.proofs.push(p);
    msg.push_str(&match step.check_done() {
        Ok(()) => format!("\nStep {id} can now be marked done."),
        Err(why) => format!("\nNot done yet: {why}"),
    });
    store.save(&plan)?;
    Ok(msg)
}

pub fn done(store: &Store, id: u32) -> Result<String> {
    let mut plan = store.require()?;
    let step = plan.step_mut(id)?;
    if step.status == Status::Done {
        return Ok(format!("Step {id} is already done."));
    }
    if let Err(why) = step.check_done() {
        bail!("step {id} cannot be marked done: {why}");
    }
    step.status = Status::Done;
    step.done_at = Some(now());
    step.blocked_reason = None;
    let mut msg = format!("Step {id} done.");
    match plan.open().next() {
        Some(next) => msg.push_str(&format!("\nNext: step {} {}", next.id, next.title)),
        None if plan.is_complete() => msg.push_str("\nEvery step is done and proven."),
        None => msg.push_str("\nNo open steps left; the rest are blocked and need the person."),
    }
    store.save(&plan)?;
    Ok(msg)
}

pub fn block(store: &Store, id: u32, reason: &str) -> Result<String> {
    if reason.trim().is_empty() {
        bail!("say why the step is blocked");
    }
    let mut plan = store.require()?;
    let step = plan.step_mut(id)?;
    if step.status == Status::Done {
        bail!("step {id} is already done");
    }
    step.status = Status::Blocked;
    step.blocked_reason = Some(reason.trim().to_string());
    store.save(&plan)?;
    Ok(format!("Step {id} blocked: {}\nTell the person what you need from them.", reason.trim()))
}

/// A person vouches for the step (human-only: the plugin's guard hook keeps the agent from running it).
pub fn approve(store: &Store, id: u32, text: &str) -> Result<String> {
    let mut plan = store.require()?;
    let step = plan.step_mut(id)?;
    let text = if text.trim().is_empty() { "approved".to_string() } else { text.trim().to_string() };
    step.proofs.push(Proof { at: now(), ok: true, evidence: Evidence::Human { text } });
    step.status = Status::Done;
    step.done_at = Some(now());
    step.blocked_reason = None;
    store.save(&plan)?;
    Ok(format!("Step {id} approved and done."))
}

/// A person sends the step back with a note (human-only).
pub fn reopen(store: &Store, id: u32, note: &str) -> Result<String> {
    if note.trim().is_empty() {
        bail!("say what is missing, so the agent can fix it");
    }
    let mut plan = store.require()?;
    let step = plan.step_mut(id)?;
    step.status = Status::Active;
    step.review = Some(note.trim().to_string());
    step.reopened_at = Some(now());
    step.blocked_reason = None;
    store.save(&plan)?;
    Ok(format!("Step {id} reopened."))
}

/// Run every command proof of the given steps (all done steps by default) again; a failure reopens the step.
pub fn verify(store: &Store, ids: &[u32]) -> Result<String> {
    let plan = store.require()?;
    let targets: Vec<(u32, Vec<String>)> = plan
        .steps
        .iter()
        .filter(|s| if ids.is_empty() { s.status == Status::Done } else { ids.contains(&s.id) })
        .map(|s| {
            let mut cmds: Vec<String> = Vec::new();
            for p in &s.proofs {
                if let Evidence::Command { command, .. } = &p.evidence {
                    if !cmds.contains(command) {
                        cmds.push(command.clone());
                    }
                }
            }
            (s.id, cmds)
        })
        .collect();
    let mut lines = Vec::new();
    for (id, cmds) in targets {
        if cmds.is_empty() {
            lines.push(format!("step {id}: no command proofs to re-run"));
            continue;
        }
        for c in cmds {
            let p = proof::collect(&store.root, &Offer::Command { command: c, timeout: proof::DEFAULT_TIMEOUT })?;
            let ok = p.ok;
            lines.push(format!("step {id}: {} {}", if ok { "✓" } else { "✗" }, p.evidence.summary()));
            let mut plan = store.require()?;
            let step = plan.step_mut(id)?;
            step.proofs.push(p);
            if !ok && step.status == Status::Done {
                step.status = Status::Active;
                step.review = Some("a proof command fails on re-verification".into());
                lines.push(format!("step {id}: reopened"));
            }
            store.save(&plan)?;
        }
    }
    if lines.is_empty() {
        lines.push("nothing to verify".into());
    }
    Ok(lines.join("\n"))
}

fn or_unset(s: &str) -> &str {
    if s.is_empty() {
        "(not set: agree with the person what proves it)"
    } else {
        s
    }
}

/// The plan as text, for the agent and the terminal.
pub fn render(plan: &Plan) -> String {
    let mut out = format!(
        "Plan: {} ({}/{} done{})\n",
        plan.title,
        plan.count(Status::Done),
        plan.steps.len(),
        match plan.count(Status::Blocked) {
            0 => String::new(),
            n => format!(", {n} blocked"),
        }
    );
    for s in &plan.steps {
        out.push_str(&format!("\n{} {}. {}", s.status.icon(), s.id, s.title));
        if !s.done_when.is_empty() {
            out.push_str(&format!("\n     done when: {}", s.done_when));
        }
        if let Some(r) = &s.blocked_reason {
            out.push_str(&format!("\n     blocked: {r}"));
        }
        if let Some(r) = s.review.as_ref().filter(|_| s.status != Status::Done) {
            out.push_str(&format!("\n     reopened by the person: {r}"));
        }
        for p in &s.proofs {
            out.push_str(&format!(
                "\n     {} {}: {}",
                if p.ok { "+" } else { "!" },
                p.evidence.label(),
                p.evidence.summary()
            ));
        }
    }
    out
}

/// What the agent must do next, or `None` when nothing is open.
pub fn next_action(plan: &Plan) -> Option<String> {
    let step = plan.open().find(|s| s.status == Status::Active).or_else(|| plan.open().next())?;
    let open = plan.open().count();
    let mut msg = format!(
        "Plan \"{}\" has {open} unfinished step(s). Next: step {} \"{}\"; done when: {}.",
        plan.title,
        step.id,
        step.title,
        or_unset(&step.done_when)
    );
    if let Some(r) = step.review.as_ref() {
        msg.push_str(&format!(" The person reopened it: {r}."));
    }
    msg.push_str(
        " Do the work, then prove it (ppd prove / the prove tool: a command that passes, a file or a commit) \
         and mark it done. If you cannot finish it, mark it blocked with the reason and tell the person.",
    );
    Some(msg)
}
