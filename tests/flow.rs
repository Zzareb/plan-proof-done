use serde_json::{json, Value};
use std::io::Write;
use std::process::{Command, Output, Stdio};
use tempfile::TempDir;

fn ppd(dir: &TempDir, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_ppd"))
        .args(args)
        .current_dir(dir.path())
        .env("PPD_ROOT", dir.path())
        .output()
        .unwrap()
}

fn ok(dir: &TempDir, args: &[&str]) -> String {
    let o = ppd(dir, args);
    assert!(o.status.success(), "ppd {args:?} failed: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn err(dir: &TempDir, args: &[&str]) -> String {
    let o = ppd(dir, args);
    assert!(!o.status.success(), "ppd {args:?} should fail: {}", String::from_utf8_lossy(&o.stdout));
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn hook(dir: &TempDir, event: &str, input: Value) -> Option<Value> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_ppd"))
        .args(["hook", event])
        .env("PPD_ROOT", dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input.to_string().as_bytes()).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    (!s.trim().is_empty()).then(|| serde_json::from_str(&s).unwrap())
}

/// What the person does in the TUI (step 0, `a`): validate what proves each step.
fn validate(dir: &TempDir) {
    plan_proof_done::ops::approve(&plan_proof_done::plan::Store::at(dir.path()), 0, "").unwrap();
}

fn plan(dir: &TempDir) {
    ok(dir, &["plan", "Ship it", "Write the file :: out.txt exists", "Make tests pass :: test -f out.txt"]);
    validate(dir);
}

#[test]
fn done_needs_proof_that_ppd_checked() {
    let d = TempDir::new().unwrap();
    plan(&d);
    assert!(err(&d, &["done", "1"]).contains("no proof yet"));
    ok(&d, &["prove", "1", "--note", "I wrote it, trust me"]);
    assert!(err(&d, &["done", "1"]).contains("no proof yet"));
    assert!(err(&d, &["prove", "1", "--file", "out.txt"]).contains("does not exist"));
    std::fs::write(d.path().join("out.txt"), "hi").unwrap();
    ok(&d, &["prove", "1", "--file", "out.txt"]);
    assert!(ok(&d, &["done", "1"]).contains("Next: step 2"));
}

#[test]
fn failing_command_blocks_done_until_it_passes() {
    let d = TempDir::new().unwrap();
    plan(&d);
    let out = ok(&d, &["prove", "2", "--cmd", "echo boom; exit 3"]);
    assert!(out.contains("FAILING") && out.contains("boom"), "{out}");
    assert!(err(&d, &["done", "2"]).contains("latest command proof failed"));
    std::fs::write(d.path().join("out.txt"), "hi").unwrap();
    ok(&d, &["prove", "2", "--cmd", "test -f out.txt"]);
    ok(&d, &["done", "2"]);
    // breaking it again and re-verifying reopens the step
    std::fs::remove_file(d.path().join("out.txt")).unwrap();
    assert!(ok(&d, &["verify"]).contains("reopened"));
    let st: Value = serde_json::from_str(&ok(&d, &["status", "--json"])).unwrap();
    assert_eq!(st["steps"][1]["status"], "active");
}

#[test]
fn reopen_needs_new_proof() {
    let d = TempDir::new().unwrap();
    plan(&d);
    std::fs::write(d.path().join("out.txt"), "hi").unwrap();
    ok(&d, &["prove", "1", "--file", "out.txt"]);
    ok(&d, &["done", "1"]);
    assert!(err(&d, &["reopen", "1", "agent tries"]).contains("needs a terminal"), "no TTY: not the person");
    assert!(err(&d, &["approve", "2"]).contains("needs a terminal"));
    std::thread::sleep(std::time::Duration::from_millis(1100));
    let store = plan_proof_done::plan::Store::at(d.path());
    plan_proof_done::ops::reopen(&store, 1, "it should say hello").unwrap();
    assert!(err(&d, &["done", "1"]).contains("reopened"));
}

#[test]
fn a_step_with_a_check_needs_that_exact_command() {
    let d = TempDir::new().unwrap();
    ok(&d, &["plan", "T", "Make out.txt :: the check passes :: test -f out.txt"]);
    validate(&d);
    ok(&d, &["prove", "1", "--cmd", "true"]);
    assert!(err(&d, &["done", "1"]).contains("--check"), "an easier command does not count");
    let out = ok(&d, &["prove", "1", "--check"]);
    assert!(out.contains("FAILING"), "{out}");
    std::fs::write(d.path().join("out.txt"), "hi").unwrap();
    ok(&d, &["prove", "1", "--check"]);
    ok(&d, &["done", "1"]);
}

#[test]
fn old_files_and_commits_are_not_proof() {
    let d = TempDir::new().unwrap();
    let git = |args: &[&str]| {
        let o = Command::new("git")
            .args(args)
            .current_dir(d.path())
            .env("GIT_COMMITTER_DATE", "2000-01-01T00:00:00")
            .env("GIT_AUTHOR_DATE", "2000-01-01T00:00:00")
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    };
    git(&["init", "-q"]);
    std::fs::write(d.path().join("old.txt"), "x").unwrap();
    git(&["add", "old.txt"]);
    git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "old"]);
    assert!(Command::new("touch")
        .args(["-t", "200001010000", "old.txt"])
        .current_dir(d.path())
        .status()
        .unwrap()
        .success());
    plan(&d);
    assert!(err(&d, &["prove", "1", "--file", "old.txt"]).contains("has not changed since the plan started"));
    assert!(err(&d, &["prove", "1", "--commit", "HEAD"]).contains("committed before the plan started"));
}

#[test]
fn ppd_writes_a_gitignore_so_proof_output_stays_out_of_git() {
    let d = TempDir::new().unwrap();
    plan(&d);
    assert!(std::fs::read_to_string(d.path().join(".ppd/.gitignore")).unwrap().contains('*'));
}

#[test]
fn notes_are_not_progress_for_the_stop_hook() {
    let d = TempDir::new().unwrap();
    plan(&d);
    ok(&d, &["start", "1"]);
    for i in 0..3 {
        assert_eq!(hook(&d, "stop", json!({})).unwrap()["decision"], "block");
        ok(&d, &["prove", "1", "--note", &format!("still working {i}")]);
    }
    assert!(hook(&d, "stop", json!({})).unwrap().get("decision").is_none(), "notes did not reset the count");
}

#[test]
fn a_timed_out_command_is_killed_with_its_children() {
    let d = TempDir::new().unwrap();
    plan(&d);
    let t = std::time::Instant::now();
    let out = ok(&d, &["prove", "1", "--cmd", "sleep 30 | cat", "--timeout", "1"]);
    assert!(out.contains("killed after 1s"), "{out}");
    assert!(t.elapsed().as_secs() < 10, "took {:?}", t.elapsed());
}

#[test]
fn replacing_an_unfinished_plan_needs_force() {
    let d = TempDir::new().unwrap();
    plan(&d);
    assert!(err(&d, &["plan", "Other", "x"]).contains("unfinished"));
    assert!(
        err(&d, &["plan", "Other", "x", "--force"]).contains("needs a terminal"),
        "only the person sets a plan aside"
    );
}

#[test]
fn plans_are_listed_and_kept() {
    let d = TempDir::new().unwrap();
    ok(&d, &["plan", "First", "a :: a.txt exists"]);
    validate(&d);
    std::fs::write(d.path().join("a.txt"), "x").unwrap();
    ok(&d, &["prove", "1", "--file", "a.txt"]);
    ok(&d, &["done", "1"]);
    ok(&d, &["plan", "Second", "b"]);
    let list = ok(&d, &["plans"]);
    assert!(list.contains("● ") && list.contains("Second") && list.contains("First"), "{list}");
    assert!(list.lines().next().unwrap().contains("Second"), "newest first, active marked: {list}");
    assert!(err(&d, &["open", "1"]).contains("needs a terminal"), "switching plans is the person's call");
}

#[test]
fn command_output_files_are_kept_for_review() {
    let d = TempDir::new().unwrap();
    plan(&d);
    let out =
        ok(&d, &["prove", "1", "--cmd", "printf 'a,b\\n1,2\\n' > report.csv; echo made it", "--output", "report.csv"]);
    assert!(out.contains("Passing"), "{out}");
    let missing = ok(&d, &["prove", "1", "--cmd", "true", "--output", "nope.json"]);
    assert!(missing.contains("FAILING"), "a declared output that was not written fails the proof: {missing}");
    let show = ok(&d, &["show", "1"]);
    assert!(show.contains("file 2: report.csv"), "{show}");
    assert_eq!(ok(&d, &["show", "1", "1"]).trim(), "made it");
    assert_eq!(ok(&d, &["show", "1", "1", "--file", "2"]).trim(), "a,b\n1,2");
    // the snapshot survives the file changing
    std::fs::write(d.path().join("report.csv"), "changed").unwrap();
    assert_eq!(ok(&d, &["show", "1", "1", "--file", "2"]).trim(), "a,b\n1,2");
}

#[test]
fn stop_hook_blocks_while_steps_are_open_then_gives_up_without_progress() {
    let d = TempDir::new().unwrap();
    assert_eq!(hook(&d, "stop", json!({})), None, "no plan: stop freely");
    plan(&d);
    for _ in 0..3 {
        let out = hook(&d, "stop", json!({ "stop_hook_active": true })).unwrap();
        assert_eq!(out["decision"], "block");
        assert!(out["reason"].as_str().unwrap().contains("step 1"));
    }
    let out = hook(&d, "stop", json!({})).unwrap();
    assert!(out.get("decision").is_none() && out["systemMessage"].is_string(), "{out}");
    // progress resets the count
    ok(&d, &["block", "1", "need", "the", "API", "key"]);
    assert_eq!(hook(&d, "stop", json!({})).unwrap()["decision"], "block");
    ok(&d, &["block", "2", "waiting"]);
    assert_eq!(hook(&d, "stop", json!({})), None, "only blocked steps left");
}

#[test]
fn guard_hook_protects_the_plan() {
    let d = TempDir::new().unwrap();
    let deny = |v: Option<Value>| v.map(|v| v["hookSpecificOutput"]["permissionDecision"] == "deny").unwrap_or(false);
    assert!(deny(hook(
        &d,
        "guard",
        json!({ "tool_name": "Write", "tool_input": { "file_path": "/repo/.ppd/plan.json" } })
    )));
    assert!(deny(hook(
        &d,
        "guard",
        json!({ "tool_name": "Bash", "tool_input": { "command": "sed -i s/active/done/ .ppd/plan.json" } })
    )));
    assert!(deny(hook(&d, "guard", json!({ "tool_name": "Bash", "tool_input": { "command": "ppd approve 2" } }))));
    assert!(deny(hook(&d, "guard", json!({ "tool_name": "Bash", "tool_input": { "command": "ppd validate" } }))));
    assert!(!deny(hook(
        &d,
        "guard",
        json!({ "tool_name": "Bash", "tool_input": { "command": "ppd prove 2 --cmd 'cargo test'" } })
    )));
    assert!(!deny(hook(
        &d,
        "guard",
        json!({ "tool_name": "Edit", "tool_input": { "file_path": "/repo/src/main.rs" } })
    )));
}

#[test]
fn mcp_server_plans_and_enforces() {
    let d = TempDir::new().unwrap();
    std::fs::write(d.path().join("a.txt"), "x").unwrap();
    let msgs = [
        json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-06-18" } }),
        json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
        json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
        json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": { "name": "plan_create", "arguments": {
            "title": "T", "steps": [{ "title": "A", "done_when": "a.txt exists" }] } } }),
        json!({ "jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": { "name": "step_done", "arguments": { "step": 1 } } }),
        json!({ "jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": { "name": "prove", "arguments": { "step": 1, "file": "a.txt" } } }),
        json!({ "jsonrpc": "2.0", "id": 6, "method": "tools/call", "params": { "name": "step_done", "arguments": { "step": 1 } } }),
    ];
    let mut child = Command::new(env!("CARGO_BIN_EXE_ppd"))
        .arg("mcp")
        .env("PPD_ROOT", d.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let input: String = msgs.iter().map(|m| format!("{m}\n")).collect();
    child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
    let out = child.wait_with_output().unwrap();
    let replies: Vec<Value> =
        String::from_utf8_lossy(&out.stdout).lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert_eq!(replies.len(), 6, "the notification gets no reply");
    assert_eq!(replies[0]["result"]["serverInfo"]["name"], "ppd");
    assert!(replies[1]["result"]["tools"].as_array().unwrap().len() >= 8);
    assert_eq!(replies[2]["result"]["isError"], false);
    assert_eq!(replies[3]["result"]["isError"], true, "done without proof is refused");
    assert_eq!(replies[5]["result"]["isError"], true, "proven, but the person has not validated the proof");
    assert!(replies[5]["result"]["content"][0]["text"].as_str().unwrap().contains("not validated"));
    validate(&d);
    assert!(ok(&d, &["done", "1"]).contains("Every step is done"));
}

#[test]
fn step_zero_the_person_validates_what_proves_each_step() {
    let d = TempDir::new().unwrap();
    ok(&d, &["plan", "T", "Make out.txt :: out.txt exists", "Check it :: out.txt says hi :: grep -q hi out.txt"]);
    let st = ok(&d, &["status"]);
    assert!(
        st.contains("0. Agree on what proves each step") && st.contains("waiting for the person to validate 2"),
        "{st}"
    );
    std::fs::write(d.path().join("out.txt"), "hi").unwrap();
    ok(&d, &["prove", "1", "--file", "out.txt"]);
    assert!(err(&d, &["done", "1"]).contains("not validated"), "proven is not enough");
    assert!(err(&d, &["validate"]).contains("needs a terminal"), "the agent cannot validate its own bar");

    // The person sends the definitions back; Claude revises one; the person validates.
    let store = plan_proof_done::plan::Store::at(d.path());
    plan_proof_done::ops::reopen(&store, 0, "step 1 must check the content too").unwrap();
    assert!(ok(&d, &["status"]).contains("sent back by the person: step 1 must check the content too"));
    let stop = hook(&d, "stop", json!({})).unwrap();
    assert!(stop["reason"].as_str().unwrap().contains("step_define"), "{stop}");
    ok(&d, &["define", "1", "out.txt says hi", "--check", "grep -q hi out.txt"]);
    validate(&d);
    assert!(err(&d, &["done", "1"]).contains("--check"), "the new definition applies");
    ok(&d, &["prove", "1", "--check"]);
    ok(&d, &["done", "1"]);

    // Changing a validated definition needs the person again.
    ok(&d, &["define", "2", "anything goes", "--check", "true"]);
    ok(&d, &["prove", "2", "--check"]);
    assert!(err(&d, &["done", "2"]).contains("not validated"));
}

#[test]
fn stop_hook_lets_claude_stop_when_only_the_person_can_move_on() {
    let d = TempDir::new().unwrap();
    ok(&d, &["plan", "T", "Make out.txt :: out.txt exists"]);
    assert_eq!(hook(&d, "stop", json!({})).unwrap()["decision"], "block", "work to do first");
    std::fs::write(d.path().join("out.txt"), "hi").unwrap();
    ok(&d, &["prove", "1", "--file", "out.txt"]);
    let out = hook(&d, "stop", json!({})).unwrap();
    assert!(out.get("decision").is_none(), "{out}");
    assert!(out["systemMessage"].as_str().unwrap().contains("validate"));
}

#[test]
fn guide_prints_the_skill_body() {
    let d = TempDir::new().unwrap();
    let g = ok(&d, &["guide"]);
    assert!(g.starts_with("## Plans with proof of done"));
}
