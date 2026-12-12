//! Every change to the plan goes through here: the CLI, the MCP server and the TUI share the rules.

use crate::plan::{now, Evidence, NewStep, Plan, Proof, Status, Store, STEP0};
use crate::proof::{self, Offer};
use anyhow::{bail, Result};

/// Parse `title`, `title :: done when` or `title :: done when :: check command`.
pub fn parse_step(s: &str) -> NewStep {
    let mut parts = s.splitn(3, "::").map(|p| p.trim().to_string());
    NewStep {
        title: parts.next().unwrap_or_default(),
        done_when: parts.next().unwrap_or_default(),
        check: parts.next().filter(|c| !c.is_empty()),
    }
}

pub fn create(store: &Store, title: &str, steps: &[NewStep], force: bool) -> Result<String> {
    let _lock = store.lock()?;
    if title.trim().is_empty() {
        bail!("the plan needs a title");
    }
    if steps.is_empty() || steps.iter().any(|s| s.title.trim().is_empty()) {
        bail!("the plan needs at least one step, and every step a title");
    }
    let mut note = String::new();
    if let Some(old) = store.load()? {
        let open = old.steps.len() - old.count(Status::Done);
        if open > 0 && !force {
            bail!(
                "plan \"{}\" still has {open} unfinished step(s); finish it first. Only the person can set it aside \
                 (`ppd plan --force` in their terminal)",
                old.title
            );
        }
        if open > 0 {
            note =
                format!("\nPlan \"{}\" was set aside with {open} unfinished step(s); `ppd plans` lists it.", old.title);
        }
    }
    let plan = Plan::new(store.new_id(), title, steps);
    store.save(&plan)?;
    store.set_active(&plan.id)?;
    Ok(format!("{}{note}", render(&plan)))
}

/// Every plan, newest first, the active one marked.
pub fn list(store: &Store) -> Result<String> {
    let active = store.active_id();
    let plans = store.list()?;
    if plans.is_empty() {
        return Ok("No plans yet.".into());
    }
    Ok(plans
        .iter()
        .map(|p| {
            format!(
                "{} {}  {}  ({}/{} done{})",
                if active.as_deref() == Some(&p.id) { "●" } else { " " },
                p.id,
                p.title,
                p.count(Status::Done),
                p.steps.len(),
                match p.count(Status::Blocked) {
                    0 => String::new(),
                    n => format!(", {n} blocked"),
                }
            )
        })
        .collect::<Vec<_>>()
        .join("\n"))
}

/// Make another plan the one the agent works on (the person's call).
pub fn open(store: &Store, id: &str) -> Result<String> {
    let _lock = store.lock()?;
    let plans = store.list()?;
    let matches: Vec<&Plan> = plans.iter().filter(|p| p.id.starts_with(id)).collect();
    let plan = match matches.as_slice() {
        [p] => *p,
        [] => bail!("no plan {id} (see `ppd plans`)"),
        _ => bail!("{id} matches {} plans; give more of the id", matches.len()),
    };
    store.set_active(&plan.id)?;
    Ok(format!("Plan \"{}\" is now active.\n\n{}", plan.title, render(plan)))
}

pub fn add_step(store: &Store, step: &NewStep) -> Result<String> {
    let _lock = store.lock()?;
    if step.title.trim().is_empty() {
        bail!("the step needs a title");
    }
    let mut plan = store.require()?;
    let id = plan.steps.iter().map(|s| s.id).max().unwrap_or(0) + 1;
    plan.steps.push(crate::plan::Step::new(id, step));
    store.save(&plan)?;
    Ok(format!("Added step {id}.\n\n{}", render(&plan)))
}

pub fn start(store: &Store, id: u32) -> Result<String> {
    let _lock = store.lock()?;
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
    let before = store.require()?;
    let offer = match offer {
        Offer::Check { outputs } => match &before.step(id)?.check {
            Some(c) => Offer::Command { command: c.clone(), timeout: proof::DEFAULT_TIMEOUT, outputs: outputs.clone() },
            None => bail!("step {id} has no check command; prove it with a command, file or commit"),
        },
        o => {
            before.step(id)?; // fail before running anything
            o.clone()
        }
    };
    let p = proof::collect(store, id, &offer, before.created)?;
    let _lock = store.lock()?;
    let mut plan = store.require()?;
    let step = plan.step_mut(id)?;
    if step.status == Status::Pending {
        step.status = Status::Active;
    }
    let kind = match (&p.evidence, p.ok) {
        (Evidence::Note { .. }, _) => "Note",
        (_, true) => "Passing proof",
        (_, false) => "FAILING proof",
    };
    let mut msg = format!("{kind} for step {id}: {}", p.evidence.summary());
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
        Ok(()) if step.validated_at.is_none() => {
            format!("\nStep {id} is proven. It can be marked done once the person validates what proves it (step 0).")
        }
        Ok(()) => format!("\nStep {id} can now be marked done."),
        Err(why) => format!("\nNot done yet: {why}"),
    });
    store.save(&plan)?;
    Ok(msg)
}

pub fn done(store: &Store, id: u32) -> Result<String> {
    let _lock = store.lock()?;
    let mut plan = store.require()?;
    let step = plan.step_mut(id)?;
    if step.status == Status::Done {
        return Ok(format!("Step {id} is already done."));
    }
    if let Err(why) = step.check_done() {
        bail!("step {id} cannot be marked done: {why}");
    }
    if step.validated_at.is_none() {
        bail!(
            "step {id} is proven, but the person has not validated what proves it yet (step 0). \
             Ask them to review it: in `ppd`, step 0, press a"
        );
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
    let _lock = store.lock()?;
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

/// Claude (re)writes what proves a step. The person has to validate it again (step 0).
pub fn define(store: &Store, id: u32, done_when: &str, check: Option<&str>) -> Result<String> {
    let _lock = store.lock()?;
    if done_when.trim().is_empty() {
        bail!("say what proves the step is done");
    }
    let mut plan = store.require()?;
    let step = plan.step_mut(id)?;
    if step.status == Status::Done {
        bail!("step {id} is already done");
    }
    step.done_when = done_when.trim().to_string();
    if let Some(c) = check {
        step.check = Some(c.trim().to_string()).filter(|c| !c.is_empty());
    }
    step.validated_at = None;
    store.save(&plan)?;
    Ok(format!(
        "Step {id} now done when: {}{}\nThe person has to validate it (step 0) before the step can be done.",
        done_when.trim(),
        plan.step(id)?.check.as_ref().map(|c| format!(" (check `{c}`)")).unwrap_or_default()
    ))
}

/// The person validates the proof definitions of every step not done yet (step 0).
fn validate_all(store: &Store) -> Result<String> {
    let mut plan = store.require()?;
    let at = now();
    let mut n = 0;
    for s in plan.steps.iter_mut().filter(|s| s.status != Status::Done && s.validated_at.is_none()) {
        s.validated_at = Some(at);
        n += 1;
    }
    plan.proof_review = None;
    store.save(&plan)?;
    Ok(format!("Validated what proves {n} step(s)."))
}

/// A person vouches for the step (human-only: the plugin's guard hook keeps the agent from running it).
/// Step 0 validates every step's definition of done.
pub fn approve(store: &Store, id: u32, text: &str) -> Result<String> {
    let _lock = store.lock()?;
    if id == 0 {
        return validate_all(store);
    }
    let mut plan = store.require()?;
    let step = plan.step_mut(id)?;
    step.validated_at.get_or_insert_with(now);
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
    let _lock = store.lock()?;
    if note.trim().is_empty() {
        bail!("say what is missing, so the agent can fix it");
    }
    let mut plan = store.require()?;
    if id == 0 {
        plan.proof_review = Some(note.trim().to_string());
        for s in plan.steps.iter_mut().filter(|s| s.status != Status::Done) {
            s.validated_at = None;
        }
        store.save(&plan)?;
        return Ok("Proof definitions sent back.".into());
    }
    let step = plan.step_mut(id)?;
    step.status = Status::Active;
    step.review = Some(note.trim().to_string());
    step.reopened_at = Some(now());
    step.blocked_reason = None;
    store.save(&plan)?;
    Ok(format!("Step {id} reopened."))
}

/// Check the proofs of the given steps (all done steps by default) again: commands are re-run,
/// files are hashed and commits looked up. A command that now fails, or a file or commit that is
/// gone, reopens the step; a file that changed since it was proven is reported.
pub fn verify(store: &Store, ids: &[u32]) -> Result<String> {
    let plan = store.require()?;
    let targets: Vec<&crate::plan::Step> = plan
        .steps
        .iter()
        .filter(|s| if ids.is_empty() { s.status == Status::Done } else { ids.contains(&s.id) })
        .collect();
    let mut lines = Vec::new();
    for s in targets {
        let id = s.id;
        let mut cmds: Vec<String> = Vec::new();
        let mut broken: Vec<String> = Vec::new();
        let mut checked = 0;
        for p in s.proofs.iter().filter(|p| p.ok) {
            match &p.evidence {
                Evidence::Command { command, .. } if !cmds.contains(command) => cmds.push(command.clone()),
                Evidence::File { file } => {
                    checked += 1;
                    match std::fs::read(store.root.join(&file.path)) {
                        Err(_) => broken.push(format!("{} is gone", file.path)),
                        Ok(b) => {
                            use sha2::{Digest, Sha256};
                            if format!("{:x}", Sha256::digest(&b)) == file.sha256 {
                                lines.push(format!("step {id}: ✓ {} unchanged", file.path));
                            } else {
                                lines.push(format!("step {id}: ~ {} changed since it was proven", file.path));
                            }
                        }
                    }
                }
                Evidence::Commit { sha, .. } => {
                    checked += 1;
                    let exists = std::process::Command::new("git")
                        .args(["cat-file", "-e", &format!("{sha}^{{commit}}")])
                        .current_dir(&store.root)
                        .status()
                        .is_ok_and(|st| st.success());
                    if exists {
                        lines.push(format!("step {id}: ✓ commit {} exists", &sha[..sha.len().min(10)]));
                    } else {
                        broken.push(format!("commit {} is gone", &sha[..sha.len().min(10)]));
                    }
                }
                _ => {}
            }
        }
        for b in &broken {
            lines.push(format!("step {id}: ✗ {b}"));
        }
        let mut failed = !broken.is_empty();
        let mut new_proofs = Vec::new();
        for c in cmds {
            checked += 1;
            let offer = Offer::Command { command: c, timeout: proof::DEFAULT_TIMEOUT, outputs: Vec::new() };
            let p = proof::collect(store, id, &offer, plan.created)?;
            lines.push(format!("step {id}: {} {}", if p.ok { "✓" } else { "✗" }, p.evidence.summary()));
            failed |= !p.ok;
            new_proofs.push(p);
        }
        if checked == 0 {
            lines.push(format!("step {id}: nothing to re-check"));
        }
        let _lock = store.lock()?;
        let mut plan = store.require()?;
        let step = plan.step_mut(id)?;
        step.proofs.extend(new_proofs);
        if failed && step.status == Status::Done {
            step.status = Status::Active;
            step.review = Some(if broken.is_empty() {
                "a proof command fails on re-verification".into()
            } else {
                format!("re-verification: {}", broken.join(", "))
            });
            step.reopened_at = Some(now());
            lines.push(format!("step {id}: reopened"));
        }
        store.save(&plan)?;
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
    let st0 = plan.step0_status();
    out.push_str(&format!("\n{} 0. {STEP0}", st0.icon()));
    match (&plan.proof_review, plan.unvalidated().count()) {
        (Some(r), _) => out.push_str(&format!("\n     sent back by the person: {r}")),
        (None, 0) => out.push_str("\n     validated by the person"),
        (None, n) => out.push_str(&format!("\n     waiting for the person to validate {n} step(s)")),
    }
    for s in &plan.steps {
        out.push_str(&format!("\n{} {}. {}", s.status.icon(), s.id, s.title));
        if s.status != Status::Done && s.validated_at.is_none() {
            out.push_str("  (proof not validated yet)");
        }
        if !s.done_when.is_empty() {
            out.push_str(&format!("\n     done when: {}", s.done_when));
        }
        if let Some(c) = &s.check {
            out.push_str(&format!("\n     check: `{c}`"));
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
    if let Some(r) = &plan.proof_review {
        return Some(format!(
            "The person sent back what proves the steps of \"{}\" (step 0): {r}. Revise each step's definition of \
             done with step_define (`ppd define N \"done when\" --check \"cmd\"`), then ask them to validate it \
             (in `ppd`, step 0, press a).",
            plan.title
        ));
    }
    if plan.waiting_on_person() {
        return Some(format!(
            "Every open step of \"{}\" is proven but waits for the person to validate what proves it (step 0). \
             Tell them: run `ppd`, select step 0, press a.",
            plan.title
        ));
    }
    // Proven steps waiting for validation are not the next thing to work on.
    let workable = |s: &&crate::plan::Step| s.validated_at.is_some() || s.check_done().is_err();
    let step = plan
        .open()
        .filter(workable)
        .find(|s| s.status == Status::Active)
        .or_else(|| plan.open().find(workable))
        .or_else(|| plan.open().next())?;
    let open = plan.open().count();
    let mut msg = format!(
        "Plan \"{}\" has {open} unfinished step(s). Next: step {} \"{}\"; done when: {}.",
        plan.title,
        step.id,
        step.title,
        or_unset(&step.done_when)
    );
    if let Some(c) = &step.check {
        msg.push_str(&format!(" Its check is `{c}`: prove it with `ppd prove {} --check`.", step.id));
    }
    if let Some(r) = step.review.as_ref() {
        msg.push_str(&format!(" The person reopened it: {r}."));
    }
    if step.validated_at.is_none() {
        msg.push_str(" The person has not validated what proves it yet (step 0): you can work on it and prove it, but it can only be marked done once they have.");
    }
    msg.push_str(
        " Do the work, then prove it (ppd prove / the prove tool: a command that passes, a file or a commit) \
         and mark it done. If you cannot finish it, mark it blocked with the reason and tell the person.",
    );
    Some(msg)
}

/// A step with its numbered proofs, or the content of one proof's file (`file` counts from 1).
pub fn show(store: &Store, step: u32, proof: Option<usize>, file: usize) -> Result<String> {
    let plan = store.require()?;
    let s = plan.step(step)?;
    let Some(n) = proof else {
        let mut out = format!("{} {}. {}", s.status.icon(), s.id, s.title);
        if !s.done_when.is_empty() {
            out.push_str(&format!("\ndone when: {}", s.done_when));
        }
        if let Some(c) = &s.check {
            out.push_str(&format!("\ncheck: `{c}`"));
        }
        for (i, p) in s.proofs.iter().enumerate() {
            out.push_str(&format!(
                "\n\n#{} {} {}: {}",
                i + 1,
                if p.ok { "✓" } else { "✗" },
                p.evidence.label(),
                p.evidence.summary()
            ));
            for (j, (title, rel)) in p.viewables().iter().enumerate() {
                let at = rel.as_ref().map_or("(not kept)".to_string(), |r| store.resolve(r).display().to_string());
                out.push_str(&format!("\n   file {}: {title}  {at}", j + 1));
            }
        }
        if s.proofs.is_empty() {
            out.push_str("\n\nNo proofs yet.");
        }
        return Ok(out);
    };
    let p = s.proofs.get(n.wrapping_sub(1)).ok_or_else(|| anyhow::anyhow!("step {step} has no proof #{n}"))?;
    let views = p.viewables();
    if views.is_empty() {
        return Ok(format!("{}: {}", p.evidence.label(), p.evidence.summary()));
    }
    let (title, rel) =
        views.get(file.wrapping_sub(1)).ok_or_else(|| anyhow::anyhow!("proof #{n} has {} file(s)", views.len()))?;
    let Some(rel) = rel else { bail!("{title} was too big to keep a copy of") };
    let bytes = std::fs::read(store.resolve(rel))?;
    Ok(match std::str::from_utf8(&bytes) {
        Ok(t) => t.trim_end().to_string(),
        Err(_) => format!(
            "{title}: binary file, {}. Open it from the TUI (`ppd`) or at {}",
            crate::plan::human_bytes(bytes.len() as u64),
            store.resolve(rel).display()
        ),
    })
}

/// The person accepts the plan as it is on disk after it was changed outside ppd, and signs it again.
pub fn trust(store: &Store) -> Result<String> {
    let _lock = store.lock()?;
    let Some(plan) = store.load()? else { bail!("no plan to trust") };
    if !plan.tampered {
        return Ok(format!("Plan \"{}\" is intact; nothing to do.", plan.title));
    }
    store.save(&plan)?;
    Ok(format!("Plan \"{}\" signed again as it is now.", plan.title))
}

/// The person removes a step from the plan (its number is not reused).
pub fn remove(store: &Store, id: u32) -> Result<String> {
    let _lock = store.lock()?;
    let mut plan = store.require()?;
    let title = plan.step(id)?.title.clone();
    plan.steps.retain(|s| s.id != id);
    if plan.steps.is_empty() {
        bail!("a plan needs at least one step");
    }
    store.save(&plan)?;
    Ok(format!("Removed step {id} \"{title}\"."))
}

/// Remember that a Claude Code session works on the active plan (PostToolUse hook).
/// The person typed `/ppd:resume [plan]` in a Claude session: make that plan active (the active one
/// when no id is given) and link the session to it, so its Stop hook keeps it at the plan.
pub fn resume(store: &Store, id: &str, session: &str) -> Result<String> {
    let _lock = store.lock()?;
    let mut plan = if id.is_empty() {
        store.require()?
    } else {
        let plans = store.list()?;
        let matches: Vec<&Plan> = plans.iter().filter(|p| p.id.starts_with(id)).collect();
        match matches.as_slice() {
            [p] => (*p).clone(),
            [] => bail!("no plan {id}. The plans are:\n{}", plan_list(&plans)),
            _ => bail!("{id} matches {} plans; give more of the id", matches.len()),
        }
    };
    if plan.tampered {
        bail!("plan \"{}\" was changed outside ppd; check it, then run `ppd trust` in a terminal", plan.title);
    }
    store.set_active(&plan.id)?;
    if !session.is_empty() && !plan.sessions.iter().any(|s| s == session) {
        plan.sessions.push(session.to_string());
        if plan.sessions.len() > 20 {
            plan.sessions.remove(0);
        }
        store.save(&plan)?;
    }
    let next = next_action(&plan).unwrap_or_else(|| "Every step is done.".into());
    Ok(format!("This session now works on plan \"{}\" ({}).\n\n{}\n\n{next}", plan.title, plan.id, render(&plan)))
}

fn plan_list(plans: &[Plan]) -> String {
    plans.iter().map(|p| format!("  {}  {}", p.id, p.title)).collect::<Vec<_>>().join("\n")
}

pub fn touch(store: &Store, session: &str) -> Result<()> {
    if session.is_empty() {
        return Ok(());
    }
    let _lock = store.lock()?;
    let Some(mut plan) = store.load()? else { return Ok(()) };
    if plan.tampered || plan.sessions.iter().any(|s| s == session) {
        return Ok(());
    }
    plan.sessions.push(session.to_string());
    if plan.sessions.len() > 20 {
        plan.sessions.remove(0);
    }
    store.save(&plan)
}
