# plan-proof-done (`ppd`)

**Plans for coding agents where every step needs proof of done.**

Claude writes the plan as steps, each with what will prove it is done. It cannot mark a step done until
`ppd` itself has checked the proof: a command ppd ran that exited 0, a file that exists (hashed), or a
commit that resolves. A note alone never counts. With the Claude Code plugin, Claude is sent back to work
while steps are open, and cannot edit the plan by hand. You watch it all in a terminal UI, and can
approve a step or send it back with a note.

## How it works

```
Claude ──plan_create──▶ .ppd/plan.json ◀── ppd (TUI): watch, approve (a), send back (x)
   │                         ▲
   ├─ step_start / prove ────┘  ppd runs the command / hashes the file / resolves the commit
   ├─ step_done  ── refused unless the step has passing proof
   └─ tries to stop ── Stop hook: "step 3 is still open, prove it or block it"
```

- **Plan**: `plan_create` with ordered steps, each with `done_when` (e.g. `cargo test export` passes,
  `docs/export.md` exists).
- **Prove**: `prove` with exactly one of `command`, `file`, `commit` or `note`. Commands run in the project
  root with a timeout; the exit code and the last 40 lines of output are recorded. A failing run is
  recorded too, and blocks `done` until a later run passes.
- **Done**: `step_done` is refused without passing proof.
- **Blocked**: `step_block` with the reason, when the agent needs you.
- **Reopened**: when you send a step back, proofs from before don't count any more.
- **Verify**: `ppd verify` re-runs the command proofs of done steps; a failure reopens the step.

## The Claude Code plugin

The plugin in [`plugin/`](plugin/) adds:

| Piece | What it does |
| --- | --- |
| MCP server (`ppd mcp`) | `plan_create`, `plan_status`, `step_add`, `step_start`, `prove`, `step_done`, `step_block`, `verify` |
| `Stop` hook | Keeps Claude working while steps are open, naming the next one. After 3 reminders in a row without progress (`PPD_MAX_STOP_BLOCKS`) it lets Claude stop and tells you |
| `PreToolUse` hook | Refuses edits to `.ppd/` and the human-only `ppd approve` / `ppd reopen` |
| `SessionStart` hook | Puts the open plan in Claude's context |
| `/ppd:plan <task>` | Plan the task with proof, then work through it |
| `ppd` skill | How to plan, prove and finish |

Install (needs the `ppd` binary on your PATH):

```bash
cargo install --git https://github.com/Zzareb/plan-proof-done
claude plugin marketplace add Zzareb/plan-proof-done
claude plugin install ppd@plan-proof-done
```

Without the plugin: `claude mcp add ppd -- ppd mcp`, and paste `ppd guide` into `CLAUDE.md` or `AGENTS.md`.

## The CLI and TUI

```bash
ppd                                     # watch the plan; a approve, x send back with a note, v re-run proofs
ppd plan "Add CSV export" "Write exporter :: cargo test export passes" "Document it :: docs/export.md exists"
ppd start 1
ppd prove 1 --cmd "cargo test export"
ppd done 1
ppd status [--json]
ppd verify
```

## Development

```bash
cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
```

The structure follows [revu](https://github.com/Zzareb/revu): one Rust binary for the TUI, the CLI, the
MCP server (stdio JSON-RPC) and the hook handlers, plus a plugin directory and marketplace manifest.

## Limits (for now)

- The guard hook stops Claude's Edit/Write tools and obvious shell commands from touching `.ppd/`, but a
  determined script could still write the file. Proofs are checked, not signed.
- Proofs are not tied to the code they were run against yet: `ppd verify` re-runs commands, but file and
  commit proofs are not re-checked.
