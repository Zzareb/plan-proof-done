---
name: ppd
description: Use for multi-step work in a project that uses ppd (plan proof done), when the user asks for a plan with proof, or when a Stop hook says plan steps are unfinished. Covers planning steps with done_when criteria, proving each step and marking it done.
---

## Plans with proof of done (ppd)

This project uses **ppd**: you write the plan as steps, and you cannot mark a step
done until ppd itself has checked the proof. Use the `ppd` MCP tools when you have
them; otherwise the same commands exist as `ppd <command>` in the shell.

### Plan

`plan_create` (`ppd plan "Title" "Step :: done when :: check command" ...`) with
ordered steps. For each step, `done_when` says what will prove it, in a form ppd
can check:

- a command that must exit 0: `cargo test export`, `npm run lint`, `curl -sf localhost:8080/health`.
  Put it in the step's `check`: then only a passing run of exactly that command counts.
- files a command must write, for the person to review: a report (`bench.csv`,
  `results.json`), a screenshot (`ui.png`)...
- a file that must exist and be new or changed: `docs/export.md`
- a commit made during this plan

What proves each step is **step 0**: the person reads your definitions in the
ppd TUI and validates them, or sends them back with a note. No step can be marked
done before they validate it, so write definitions a skeptical reviewer would
accept. If they send them back, revise each one with `step_define`
(`ppd define N "done when" --check "cmd"`) and ask them to validate again.
Changing a definition later also needs their validation. You can work on and
prove steps while you wait.

If a plan with unfinished steps exists, continue it. Replacing it (`force`) is the
person's decision.

### Work one step at a time

1. `step_start` the step (`ppd start N`).
2. Do the work.
3. `prove` it: `check: true` (`ppd prove N --check`) runs the step's check;
   otherwise `command` (`--cmd "..."`), `file` (`--file PATH`) or `commit`
   (`--commit REV`). Add `outputs` (`--output PATH`, repeatable) for files the
   command writes, such as reports or screenshots: each must be written by that
   run, and ppd keeps a copy. ppd runs commands itself in the project root and
   keeps the exit code and the full output. Through MCP, `prove` only runs a
   step's validated check; any other command goes through Bash
   (`ppd prove N --cmd "..."`), where the person's permission settings apply. A failing run is recorded too, and
   blocks `done` until a later run passes. A `note` is context for the person,
   never proof on its own. Files and commits from before the plan don't count.
4. `step_done` (`ppd done N`). If it is refused, read why, fix it, prove again.
5. Can't finish it? `step_block` (`ppd block N "what you need"`) and tell the person.

### Rules

- Don't edit `.ppd/` by hand or touch ppd's signing key, and don't run `ppd approve`,
  `ppd reopen`, `ppd open`, `ppd validate`, `ppd remove`, `ppd trust` or `ppd plan --force`:
  those are for the person (they need a terminal, and the
  plugin's hooks refuse them). If a plan is unfinished, finish it or block the
  steps you cannot do; you cannot start another plan over it.
- While steps are open, the Stop hook sends you back to work, naming the next step.
- A step the person reopened shows their note: address it, then prove again; proofs
  from before the reopen no longer count.
- `verify` re-checks the proofs of done steps (re-runs commands, compares files with
  the copies ppd kept, looks up commits); a step whose proof no longer holds is reopened.
- A new session picks up a plan when the person types `/ppd:resume [plan id]`, or when you
  first call a ppd tool on the active plan. Switching to another plan is the person's call.
- If ppd says the plan was changed outside ppd, stop and tell the person: only they can
  check it and run `ppd trust`.
- A step that no longer belongs in the plan: block it with the reason, and the person
  can remove it.
- When done, summarize each step with its proof.
