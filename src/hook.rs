//! Claude Code hooks: `ppd hook <event>` reads the hook's JSON on stdin and prints its answer.
//!
//! - `stop`: keeps Claude working while the plan has unfinished steps.
//! - `guard` (PreToolUse): keeps Claude from editing `.ppd/` by hand or running the human-only commands.
//! - `session-start`: puts the open plan in Claude's context.

use crate::ops;
use crate::plan::Store;
use anyhow::Result;
use serde_json::{json, Value};
use std::path::Path;

/// Times in a row the Stop hook blocks without any progress before it lets Claude stop.
pub const DEFAULT_MAX_BLOCKS: u32 = 3;

fn store_for(input: &Value) -> Result<Store> {
    Ok(match input["cwd"].as_str() {
        Some(cwd) if !cwd.is_empty() => Store::find_from(Path::new(cwd)),
        _ => Store::find()?,
    })
}

fn max_blocks() -> u32 {
    std::env::var("PPD_MAX_STOP_BLOCKS").ok().and_then(|v| v.parse().ok()).unwrap_or(DEFAULT_MAX_BLOCKS)
}

pub fn stop(input: &Value) -> Result<Option<Value>> {
    let store = store_for(input)?;
    let Some(mut plan) = store.load()? else { return Ok(None) };
    if plan.waiting_on_person() {
        plan.stop_blocks = 0;
        store.save(&plan)?;
        return Ok(Some(json!({
            "systemMessage": "ppd: every open step is proven and waits for you to validate what proves it. Run `ppd`, select step 0, press a (or x to send it back)."
        })));
    }
    let Some(next) = ops::next_action(&plan) else {
        plan.stop_blocks = 0;
        store.save(&plan)?;
        return Ok(None);
    };
    let fp = plan.fingerprint();
    if fp != plan.stop_fingerprint {
        plan.stop_fingerprint = fp;
        plan.stop_blocks = 0;
    }
    if plan.stop_blocks >= max_blocks() {
        let n = plan.stop_blocks;
        plan.stop_blocks = 0;
        store.save(&plan)?;
        return Ok(Some(json!({
            "systemMessage": format!("ppd: Claude stopped with unfinished steps after {n} reminders without progress. Run `ppd` to see the plan.")
        })));
    }
    plan.stop_blocks += 1;
    store.save(&plan)?;
    Ok(Some(json!({ "decision": "block", "reason": next })))
}

fn deny(reason: &str) -> Value {
    json!({ "hookSpecificOutput": {
        "hookEventName": "PreToolUse",
        "permissionDecision": "deny",
        "permissionDecisionReason": reason,
    }})
}

fn touches_store(path: &str) -> bool {
    Path::new(path).components().any(|c| c.as_os_str() == crate::plan::DIR)
}

/// Whether a shell command runs `ppd approve` or `ppd reopen`, which only a person may.
fn human_only(command: &str) -> bool {
    let words: Vec<&str> = command.split(|c: char| c.is_whitespace() || ";&|()".contains(c)).collect();
    words.windows(2).any(|w| {
        (w[0] == "ppd" || w[0].ends_with("/ppd")) && matches!(w[1], "approve" | "reopen" | "open" | "validate")
    })
}

pub fn guard(input: &Value) -> Result<Option<Value>> {
    let tool = input["tool_name"].as_str().unwrap_or_default();
    let ti = &input["tool_input"];
    let paths = ["file_path", "notebook_path", "path"].iter().filter_map(|k| ti[*k].as_str()).collect::<Vec<_>>();
    if matches!(tool, "Edit" | "Write" | "MultiEdit" | "NotebookEdit") && paths.iter().any(|p| touches_store(p)) {
        return Ok(Some(deny(
            "The plan in .ppd/ is changed only through ppd (the MCP tools or the ppd CLI), so every proof is checked.",
        )));
    }
    if tool == "Bash" {
        let cmd = ti["command"].as_str().unwrap_or_default();
        if human_only(cmd) {
            return Ok(Some(deny(
                "`ppd approve`, `reopen`, `open` and `validate` are for the person. Ask them to review the step.",
            )));
        }
        if cmd.contains(".ppd/") || cmd.split_whitespace().any(|w| w.trim_end_matches('/').ends_with(".ppd")) {
            return Ok(Some(deny(
                "The plan in .ppd/ is changed only through ppd. Use `ppd status` or the plan_status tool to read it.",
            )));
        }
    }
    Ok(None)
}

pub fn session_start(input: &Value) -> Result<Option<Value>> {
    let store = store_for(input)?;
    let Some(plan) = store.load()? else { return Ok(None) };
    let Some(next) = ops::next_action(&plan) else { return Ok(None) };
    Ok(Some(json!({ "hookSpecificOutput": {
        "hookEventName": "SessionStart",
        "additionalContext": format!("{}\n\n{next}", ops::render(&plan)),
    }})))
}

/// Run hook `event` on `stdin`, print its answer. Hooks never fail the session: errors go to stderr.
pub fn run(event: &str, stdin: &str) -> Result<i32> {
    let input: Value = serde_json::from_str(stdin).unwrap_or(Value::Null);
    let out = match event {
        "stop" => stop(&input),
        "guard" | "pre-tool-use" => guard(&input),
        "session-start" => session_start(&input),
        other => anyhow::bail!("unknown hook {other:?} (stop, guard, session-start)"),
    };
    match out {
        Ok(Some(v)) => println!("{v}"),
        Ok(None) => {}
        Err(e) => eprintln!("ppd hook {event}: {e:#}"),
    }
    Ok(0)
}
