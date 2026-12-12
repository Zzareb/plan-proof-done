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
    let _lock = store.lock()?;
    let Some(mut plan) = store.load()? else { return Ok(None) };
    if plan.tampered {
        return Ok(Some(json!({
            "systemMessage": format!("ppd: plan \"{}\" was changed outside ppd (its signature does not match). Check it with `ppd status`, then run `ppd trust` to accept it.", plan.title)
        })));
    }
    // Only sessions that worked on this plan are kept at it; a plan nobody touched yet binds every session.
    let session = input["session_id"].as_str().unwrap_or_default();
    if !plan.sessions.is_empty() && !session.is_empty() && !plan.sessions.iter().any(|s| s == session) {
        return Ok(None);
    }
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
        let blocked: Vec<String> = plan
            .steps
            .iter()
            .filter_map(|s| s.blocked_reason.as_ref().map(|r| format!("step {} ({}): {r}", s.id, s.title)))
            .collect();
        if blocked.is_empty() {
            return Ok(None);
        }
        return Ok(Some(json!({
            "systemMessage": format!("ppd: Claude stopped; the steps left are blocked and need you. {}", blocked.join("; "))
        })));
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

/// Whether text names the signing key (`~/.config/ppd/key` or `$PPD_KEY_FILE`).
fn touches_key(text: &str) -> bool {
    let key = crate::plan::key_path();
    text.contains("ppd/key") || text.contains("PPD_KEY_FILE") || text.contains(&*key.to_string_lossy())
}

/// Whether a shell command runs `ppd approve` or `ppd reopen`, which only a person may.
fn human_only(command: &str) -> bool {
    let words: Vec<&str> = command.split(|c: char| c.is_whitespace() || ";&|()".contains(c)).collect();
    words.windows(2).any(|w| {
        (w[0] == "ppd" || w[0].ends_with("/ppd"))
            && matches!(w[1], "approve" | "reopen" | "open" | "validate" | "trust" | "remove")
    })
}

pub fn guard(input: &Value) -> Result<Option<Value>> {
    let tool = input["tool_name"].as_str().unwrap_or_default();
    let ti = &input["tool_input"];
    let paths = ["file_path", "notebook_path", "path"].iter().filter_map(|k| ti[*k].as_str()).collect::<Vec<_>>();
    if paths.iter().any(|p| touches_key(p))
        || (tool == "Bash" && touches_key(ti["command"].as_str().unwrap_or_default()))
    {
        return Ok(Some(deny("The ppd signing key is the person's; it is what makes edits to the plan detectable.")));
    }
    if matches!(tool, "Edit" | "Write" | "MultiEdit" | "NotebookEdit") && paths.iter().any(|p| touches_store(p)) {
        return Ok(Some(deny(
            "The plan in .ppd/ is changed only through ppd (the MCP tools or the ppd CLI), so every proof is checked.",
        )));
    }
    if tool == "Bash" {
        let cmd = ti["command"].as_str().unwrap_or_default();
        if human_only(cmd) {
            return Ok(Some(deny(
                "`ppd approve`, `reopen`, `open`, `validate`, `trust` and `remove` are for the person. Ask them.",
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

/// PostToolUse on ppd's MCP tools and `ppd` shell commands: this session works on the active plan.
pub fn touch(input: &Value) -> Result<Option<Value>> {
    let tool = input["tool_name"].as_str().unwrap_or_default();
    let cmd = input["tool_input"]["command"].as_str().unwrap_or_default();
    let is_ppd = tool.starts_with("mcp__") && tool.contains("ppd")
        || tool == "Bash" && cmd.split_whitespace().next().is_some_and(|w| w == "ppd" || w.ends_with("/ppd"));
    if is_ppd {
        ops::touch(&store_for(input)?, input["session_id"].as_str().unwrap_or_default())?;
    }
    Ok(None)
}

pub fn session_start(input: &Value) -> Result<Option<Value>> {
    let store = store_for(input)?;
    let Some(plan) = store.load()? else { return Ok(None) };
    if plan.tampered {
        return Ok(Some(json!({ "hookSpecificOutput": {
            "hookEventName": "SessionStart",
            "additionalContext": format!("The ppd plan \"{}\" was changed outside ppd. Tell the person; only they can accept it (`ppd trust`).", plan.title),
        }})));
    }
    let Some(next) = ops::next_action(&plan) else { return Ok(None) };
    Ok(Some(json!({ "hookSpecificOutput": {
        "hookEventName": "SessionStart",
        "additionalContext": format!("{}\n\n{next}", ops::render(&plan)),
    }})))
}

/// `/ppd:resume [plan]`, typed by the person (UserPromptExpansion only fires for typed commands, never
/// for Claude's own tool calls): link this session to the plan and give Claude its state.
pub fn resume(input: &Value) -> Result<Option<Value>> {
    let name = input["command_name"].as_str().unwrap_or_default();
    if !(name == "ppd:resume" || name.ends_with(":resume") && name.contains("ppd")) {
        return Ok(None);
    }
    let id = input["command_args"].as_str().unwrap_or_default().split_whitespace().next().unwrap_or_default();
    let session = input["session_id"].as_str().unwrap_or_default();
    let store = store_for(input)?;
    Ok(Some(match ops::resume(&store, id, session) {
        Ok(text) => json!({
            "systemMessage": text.lines().next().unwrap_or_default(),
            "hookSpecificOutput": { "hookEventName": "UserPromptExpansion", "additionalContext": text },
        }),
        Err(e) => json!({ "decision": "block", "reason": format!("ppd: {e:#}") }),
    }))
}

/// Run hook `event` on `stdin`, print its answer. Hooks never fail the session: errors go to stderr.
pub fn run(event: &str, stdin: &str) -> Result<i32> {
    let input: Value = serde_json::from_str(stdin).unwrap_or(Value::Null);
    let out = match event {
        "stop" => stop(&input),
        "guard" | "pre-tool-use" => guard(&input),
        "session-start" => session_start(&input),
        "touch" => touch(&input),
        "resume" => resume(&input),
        other => anyhow::bail!("unknown hook {other:?} (stop, guard, session-start, touch, resume)"),
    };
    match out {
        Ok(Some(v)) => println!("{v}"),
        Ok(None) => {}
        Err(e) => eprintln!("ppd hook {event}: {e:#}"),
    }
    Ok(0)
}
