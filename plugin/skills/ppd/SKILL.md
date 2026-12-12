---
name: ppd
description: Use for multi-step work in a project that uses ppd (plan proof done), when the user asks for a plan with proof, or when a Stop hook says plan steps are unfinished. Covers planning steps with done_when criteria, proving each step and marking it done.
---

## Plans with proof of done (ppd)

This project uses **ppd**: you write the plan as steps, and you cannot mark a step
done until ppd itself has checked the proof. Use the `ppd` MCP tools when you have
them; otherwise the same commands exist as `ppd <command>` in the shell.

### Plan

`plan_create` (`ppd plan "Title" "Step :: done when" ...`) with ordered steps. For
each step, `done_when` says what will prove it, in a form ppd can check:

- a command that must exit 0: `cargo test export`, `npm run lint`, `curl -sf localhost:8080/health`
- a file that must exist: `docs/export.md`
- a commit: the commit that lands the change

If a plan with unfinished steps exists, continue it. Replacing it (`force`) is the
person's decision.

### Work one step at a time

1. `step_start` the step (`ppd start N`).
2. Do the work.
3. `prove` it (`ppd prove N --cmd "..."`, `--file PATH`, `--commit REV`). ppd runs
   the command itself in the project root and records the exit code and the last
   lines of output. A failing command is recorded too, and blocks `done` until a
   later run passes. A `note` is context for the person, never proof on its own.
4. `step_done` (`ppd done N`). If it is refused, read why, fix it, prove again.
5. Can't finish it? `step_block` (`ppd block N "what you need"`) and tell the person.

### Rules

- Don't edit `.ppd/` by hand, and don't run `ppd approve` or `ppd reopen`: those are
  for the person, and the plugin's hooks refuse them.
- While steps are open, the Stop hook sends you back to work, naming the next step.
- A step the person reopened shows their note: address it, then prove again; proofs
  from before the reopen no longer count.
- `verify` re-runs the command proofs of done steps; a step whose proof now fails is
  reopened.
- When done, summarize each step with its proof.
