//! `ppd mcp`: a Model Context Protocol server on stdin/stdout. Each tool applies the same rules as the CLI.

use crate::ops;
use crate::plan::NewStep;
use crate::plan::Store;
use crate::proof::{Offer, DEFAULT_TIMEOUT};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::io::{BufRead, Write};

const PROTOCOL: &str = "2025-06-18";

const INSTRUCTIONS: &str =
    "Plans with proof of done. Before multi-step work, call plan_create with the steps and, for \
each, what proves it is done (done_when, and a check command when one fits). That definition is step 0: the person \
validates it in the ppd TUI before any step can be marked done, and may send it back with a note; then revise it with \
step_define. Work one step at a time: step_start, do the work, prove (the step's check, a command ppd runs itself, a \
file, or a commit; a note alone never counts), then step_done. step_done refuses a step without passing proof or \
without the person's validation. If you cannot finish a step, step_block with the reason and tell the person. While \
steps are open, Claude Code keeps you working";

fn prop(kind: &str, desc: &str) -> Value {
    json!({ "type": kind, "description": desc })
}

fn step_prop() -> Value {
    prop("integer", "Step number, from plan_status")
}

fn tools() -> Vec<Value> {
    let step_only = json!({ "type": "object", "required": ["step"], "properties": { "step": step_prop() } });
    let new_step = json!({ "type": "object", "required": ["title", "done_when"], "properties": {
        "title": prop("string", "What to do, as an action"),
        "done_when": prop("string", "What proves it is done, checkable: e.g. `cargo test parser` passes, docs/api.md exists"),
        "check": prop("string", "Optional command that proves the step (e.g. `cargo test parser`). When set, only a passing run of exactly this command counts"),
    }});
    vec![
        json!({ "name": "plan_create", "description": "Start a plan: a title and ordered steps, each with what proves it done. Refuses while the active plan has unfinished steps: finish it, or block steps you cannot do; only the person can set a plan aside.",
        "inputSchema": { "type": "object", "required": ["title", "steps"], "properties": {
            "title": prop("string", "The goal"),
            "steps": { "type": "array", "items": new_step.clone(), "minItems": 1 },
        }}}),
        json!({ "name": "plan_list", "description": "Every plan in this project, newest first; the active one is marked ●.",
                "inputSchema": { "type": "object", "properties": {} } }),
        json!({ "name": "plan_status", "description": "The plan: every step with its status and proofs, and what to do next.",
                "inputSchema": { "type": "object", "properties": {} } }),
        json!({ "name": "step_add", "description": "Append a step the plan missed.", "inputSchema": new_step }),
        json!({ "name": "step_define", "description": "Rewrite what proves a step (done_when, and optionally check). The person must validate it again (step 0) before the step can be done. Use it when they send the definitions back.",
        "inputSchema": { "type": "object", "required": ["step", "done_when"], "properties": {
            "step": step_prop(),
            "done_when": prop("string", "What proves the step is done"),
            "check": prop("string", "The command that proves it; empty removes the check"),
        }}}),
        json!({ "name": "step_start", "description": "Mark a step as the one you are working on.", "inputSchema": step_only.clone() }),
        json!({ "name": "prove", "description": "Attach proof to a step. Give exactly one of: check (run the step's check command), command (ppd runs it in the project root; passes on exit 0), file (path that must exist; its hash is recorded), commit (a git rev), note (recorded, never enough alone).",
        "inputSchema": { "type": "object", "required": ["step"], "properties": {
            "step": step_prop(),
                    "check": prop("boolean", "Run the step's own check command (preferred when the step has one)"),
            "command": prop("string", "A command the person validated as some step's check. Any other command: run `ppd prove N --cmd ...` through Bash, so Claude Code asks for permission"),
            "outputs": { "type": "array", "items": { "type": "string" }, "description": "With command or check: files the command writes (report.json, results.csv, screenshot.png...). Each must be written by this run; ppd keeps a copy for the person to review" },
            "timeout_secs": prop("integer", "Kill the command after this many seconds (default 600)"),
            "file": prop("string", "Path relative to the project root"),
            "commit": prop("string", "Commit sha or ref"),
            "note": prop("string", "Context for the person"),
        }}}),
        json!({ "name": "step_done", "description": "Mark a step done. Refused unless it has passing proof and its latest command proof passed.", "inputSchema": step_only }),
        json!({ "name": "step_block", "description": "Mark a step blocked when you cannot finish it; say what you need from the person.",
                "inputSchema": { "type": "object", "required": ["step", "reason"], "properties": { "step": step_prop(), "reason": prop("string", "What blocks it") } } }),
        json!({ "name": "verify", "description": "Re-run the command proofs of done steps (or the given ones); a step whose proof now fails is reopened.",
                "inputSchema": { "type": "object", "properties": { "steps": { "type": "array", "items": { "type": "integer" } } } } }),
    ]
}

fn step_arg(a: &Value) -> Result<u32> {
    a["step"].as_u64().map(|n| n as u32).context("step is required (a number)")
}

fn str_arg<'a>(a: &'a Value, k: &str) -> Result<&'a str> {
    a[k].as_str().filter(|s| !s.trim().is_empty()).with_context(|| format!("{k} is required"))
}

fn strings(v: &Value, key: &str) -> Vec<String> {
    v[key].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default()
}

fn new_step(s: &Value) -> NewStep {
    let text = |k: &str| s[k].as_str().unwrap_or_default().trim().to_string();
    NewStep { title: text("title"), done_when: text("done_when"), check: Some(text("check")).filter(|c| !c.is_empty()) }
}

fn call_tool(store: &Store, name: &str, a: &Value) -> Result<String> {
    match name {
        "plan_create" => {
            let steps: Vec<NewStep> = a["steps"]
                .as_array()
                .context("steps is required")?
                .iter()
                .map(|s| match s {
                    Value::String(t) => ops::parse_step(t),
                    _ => new_step(s),
                })
                .collect();
            ops::create(store, str_arg(a, "title")?, &steps, false)
        }
        "plan_list" => ops::list(store),
        "plan_status" => {
            let plan = store.require()?;
            let next = ops::next_action(&plan).unwrap_or_else(|| "Nothing open.".into());
            Ok(format!("{}\n\n{next}", ops::render(&plan)))
        }
        "step_add" => {
            str_arg(a, "title")?;
            ops::add_step(store, &new_step(a))
        }
        "step_define" => ops::define(store, step_arg(a)?, str_arg(a, "done_when")?, a["check"].as_str()),
        "step_start" => ops::start(store, step_arg(a)?),
        "prove" => {
            // ppd runs MCP commands without Claude Code's Bash permission prompt, so only commands the
            // person validated (a step's check) run here; anything else goes through Bash.
            let plan = store.require()?;
            let validated =
                |c: &str| plan.steps.iter().any(|s| s.validated_at.is_some() && s.check.as_deref() == Some(c));
            let via_bash = |c: &str| {
                format!(
                    "the person has not validated `{c}` as a step's check, so the prove tool will not run it. \
                     Run it through Bash instead, where Claude Code asks for permission: ppd prove {} --cmd '{c}'",
                    a["step"]
                )
            };
            if a["check"].as_bool() == Some(true) {
                let step = plan.step(step_arg(a)?)?;
                if let (Some(c), None) = (&step.check, step.validated_at) {
                    bail!(
                        "the person has not validated step {}'s check `{c}` yet, so the prove tool will not run it. \
                         Run it through Bash, where Claude Code asks for permission: ppd prove {} --check",
                        step.id,
                        step.id
                    );
                }
                return ops::prove(store, step_arg(a)?, &Offer::Check { outputs: strings(a, "outputs") });
            }
            if let Some(c) = a["command"].as_str() {
                if !validated(c.trim()) {
                    bail!("{}", via_bash(c.trim()));
                }
            }
            let given: Vec<&str> =
                ["command", "file", "commit", "note"].into_iter().filter(|k| a[*k].is_string()).collect();
            if given.len() != 1 {
                bail!("give exactly one of check, command, file, commit or note");
            }
            let v = str_arg(a, given[0])?.to_string();
            let offer = match given[0] {
                "command" => {
                    let timeout = a["timeout_secs"].as_u64().unwrap_or(DEFAULT_TIMEOUT);
                    Offer::Command { command: v, timeout, outputs: strings(a, "outputs") }
                }
                "file" => Offer::File(v),
                "commit" => Offer::Commit(v),
                _ => Offer::Note(v),
            };
            ops::prove(store, step_arg(a)?, &offer)
        }
        "step_done" => ops::done(store, step_arg(a)?),
        "step_block" => ops::block(store, step_arg(a)?, str_arg(a, "reason")?),
        "verify" => {
            let ids: Vec<u32> = a["steps"]
                .as_array()
                .map(|v| v.iter().filter_map(|x| x.as_u64()).map(|n| n as u32).collect())
                .unwrap_or_default();
            ops::verify(store, &ids)
        }
        other => bail!("unknown tool {other:?}"),
    }
}

/// Answer one JSON-RPC message; `None` for notifications.
pub fn handle(store: &Store, msg: &Value) -> Option<Value> {
    let id = msg.get("id")?.clone();
    let method = msg["method"].as_str().unwrap_or_default();
    let result = match method {
        "initialize" => json!({
            "protocolVersion": msg["params"]["protocolVersion"].as_str().unwrap_or(PROTOCOL),
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "ppd", "version": env!("CARGO_PKG_VERSION") },
            "instructions": INSTRUCTIONS,
        }),
        "ping" => json!({}),
        "tools/list" => json!({ "tools": tools() }),
        "tools/call" => {
            let p = &msg["params"];
            let (text, err) = match call_tool(store, p["name"].as_str().unwrap_or_default(), &p["arguments"]) {
                Ok(t) => (t, false),
                Err(e) => (format!("{e:#}"), true),
            };
            json!({ "content": [{ "type": "text", "text": text }], "isError": err })
        }
        _ => {
            return Some(json!({ "jsonrpc": "2.0", "id": id,
                "error": { "code": -32601, "message": format!("method not found: {method}") } }))
        }
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

/// Serve until stdin closes.
pub fn serve() -> Result<()> {
    let store = Store::find()?;
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(msg) => handle(&store, &msg),
            Err(e) => {
                Some(json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": e.to_string() } }))
            }
        };
        if let Some(r) = reply {
            writeln!(out, "{r}")?;
            out.flush()?;
        }
    }
    Ok(())
}
