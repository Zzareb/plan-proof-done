# plan-proof-done (`ppd`)

**Plans for coding agents where every step needs proof of done.**

In agentic workflows you rely more and more on features and proof, and less on reading the code. So the
plan, and what proves each step of it, is where you keep control. ppd makes proving the plan part of
the work.

Claude writes the plan as steps, each with what will prove it is done, and you validate that definition
(step 0) before any step can be marked done. It can't mark a step done until
`ppd` itself has checked the proof: a command that ppd ran and that exited 0, a file that changed during
the plan, or a commit made during the plan. A note alone never counts. ppd keeps a copy of every proof
(full command output, reports, screenshots), and you review them in a terminal UI. With the Claude Code
plugin, Claude is sent back to work while steps are still open, and it can't edit the plan by hand.

![Claude works through the plan while you watch: a failing test blocks a step, a report and a chart are kept as proof, you open them and send a step back](docs/gifs/tui.gif)

<sup>A scripted stand-in for Claude works through a plan while the TUI follows along. A failing test keeps
step 2 open until a later run passes. The report step keeps a CSV and a chart as proof. You open the
proofs, then send step 4 back with a note.</sup>

- [What "proof of done" means](#what-proof-of-done-means)
- [What counts as proof](#what-counts-as-proof)
- [What ppd needs to work](#what-ppd-needs-to-work)
- [Install](#install)
- [The terminal UI](#the-terminal-ui)
- [The Claude Code plugin](#the-claude-code-plugin)
- [The CLI](#the-cli)
- [Where things are stored](#where-things-are-stored)
- [Known gaps](#known-gaps)
- [Development](#development)

## What "proof of done" means

Coding agents are quick to say "done": tests pass, the docs are written, the bug is fixed. Sometimes they
are right. ppd makes "done" something you can check instead of something you have to believe:

1. **The plan says up front what done looks like, and you agree to it.** Each step has a `done_when` (for
   example "the export tests pass"), and preferably a `check`, which is the exact command that proves it
   (`cargo test export`). Claude writes these. Agreeing on them is **step 0** of every plan: you read them
   in the TUI and validate them (`a`) or send them back with a note (`x`). No step can be marked done
   until you have validated what proves it, and if Claude changes a definition later (`step_define`), you
   have to validate it again. That way Claude doesn't set its own bar.
2. **The proof is collected by ppd, not reported by the agent.** ppd runs the command itself and records
   the exit code and the full output. It hashes and copies files. It resolves commits in git. The agent
   can't type "tests pass" and get credit for it.
3. **"Done" is refused until the proof is there.** `step_done` fails if a step has no passing proof, if its
   latest command run failed, if it has a `check` that hasn't passed, or if you haven't validated what
   proves it yet. You can still approve a step by hand.
4. **Claude can't wander off.** While steps are open, the plugin's Stop hook sends Claude back with the next
   step and how to prove it. Claude can mark a step **blocked** with a reason when it needs you, and the
   hook then lets it stop.
5. **You get the last word.** You can browse every proof, approve a step, or send it back with a note.
   Proofs from before you sent a step back no longer count.

![The CLI refuses "done" without proof and refuses an easier command than the check, and accepts the step's check once it passes](docs/gifs/cli.gif)

## What counts as proof

| Proof | How to give it | Passes when | What's kept |
| --- | --- | --- | --- |
| **Check** | `prove --check` / `prove {check: true}` | The step's own `check` command exits 0. When a step has a check, only that exact command counts. | Exit code, full output, run time |
| **Command** | `prove --cmd "cargo test"` | ppd runs it in the project root (`sh -c`, 10 minute timeout by default) and it exits 0 | Exit code, full output, run time |
| **Output files** | `--output report.csv --output chart.png` with `--cmd` or `--check` | Each file was written by that run. A missing or stale file fails the proof. | A copy of each file (JSON, CSV, YAML, images, anything) |
| **File** | `prove --file docs/api.md` | The file exists and has changed since the plan started | sha256 and a copy |
| **Commit** | `prove --commit HEAD` | The commit exists and was made after the plan started | sha and subject |
| **Note** | `prove --note "..."` | Never on its own. It's context for the reviewer. | The text |
| **Human** | `a` in the TUI, or `ppd approve` in your terminal | Always. You vouched for it. | Your note |

A step is done when you have validated what proves it (step 0), it has at least one passing proof that
isn't a note, its latest command run passed, its `check` (if it has one) passed on its latest run, and, if
you sent it back, the proof is newer than your note.

Good `done_when` and `check` pairs:

- "the export tests pass" → `cargo test export`
- "lint is clean" → `npm run lint`
- "the API answers" → `curl -sf localhost:8080/health`
- "the benchmark report exists" → `python3 bench.py` with `--output bench.csv`
- "the screenshot shows the new button" → `npx playwright test ui --update-snapshots` with `--output shots/button.png`

## What ppd needs to work

- **The `ppd` binary on your PATH** (Linux or macOS). The plugin's MCP server and hooks call it.
- **A project directory.** ppd keeps its data in `.ppd/` at the root, which is the nearest parent folder
  with `.ppd/` or `.git`, or the folder you set in `$PPD_ROOT`.
- **`sh`** to run command proofs, and **git** for commit proofs.
- **Claude Code with the plugin** (or the MCP server plus `ppd guide` in your `CLAUDE.md`) for the
  enforcement. Without the hooks, ppd still refuses "done" without proof, but nothing stops Claude from
  ending its turn early.
- A terminal with true color for the TUI's images and syntax highlighting.

## Install

```bash
cargo install --git https://github.com/Zzareb/plan-proof-done      # needs Rust 1.88+
claude plugin marketplace add Zzareb/plan-proof-done
claude plugin install ppd@plan-proof-done
```

Without the plugin: `claude mcp add ppd -- ppd mcp`, and paste the output of `ppd guide` into `CLAUDE.md`
or `AGENTS.md`.

## The terminal UI

Run `ppd` in a pane next to Claude. It follows the active plan live.

| Screen | Keys |
| --- | --- |
| **Plans**: every plan, newest first, ● marks the one the agent works on | `j`/`k` move · `Enter` open · `o` make it the active plan · `q` quit |
| **Step 0**: what proves each step, as Claude wrote it; `?` marks a step you haven't validated | `a` validate them all · `x` send them back with a note |
| **Plan**: steps on the left; the step, its proofs and a preview of the selected proof on the right | `j`/`k` step · `Enter`/`Tab` go to its proofs · `a` approve · `x` send back with a note · `v` re-run its command proofs · `p` plans |
| **Proofs** | `j`/`k` proof or file · `Enter` open it · `Esc` back to steps |
| **Viewer**: one proof file, full screen | `j`/`k` scroll · `d`/`u` half page · `g`/`G` top/end · `o` open in the system viewer · `Esc` back |

The viewer shows each file in a useful form:

- **Code and config files** (YAML, TOML, JSON, Markdown, shell, Python, Rust, SQL, HTML, diffs and more)
  are syntax highlighted, with line numbers. JSON is pretty-printed.
- **CSV and TSV files** are shown as an aligned table with a header row, and numbers are right-aligned.
- **Images** (PNG, JPEG, GIF, WebP) are drawn with colored half blocks.
- **Command output** has ANSI codes stripped. Errors and failures are shown in red and passes in green,
  and the viewer opens at the end of the output.
- **Other binary files** are shown as a hex dump.

![Step 0: what proves each step, waiting for you to validate it](docs/gifs/step0.png)

| | |
| --- | --- |
| ![A failing proof keeps the step open; its output is shown with the error in red](docs/gifs/plan.png) | ![A CSV report as a table](docs/gifs/csv.png) |
| ![A chart kept as proof, drawn in the terminal](docs/gifs/image.png) | ![A YAML file, highlighted](docs/gifs/yaml.png) |

## The Claude Code plugin

The plugin in [`plugin/`](plugin/) has these parts:

| Part | What it does |
| --- | --- |
| MCP server (`ppd mcp`) | `plan_create`, `plan_list`, `plan_status`, `step_add`, `step_define`, `step_start`, `prove`, `step_done`, `step_block`, `verify` |
| `Stop` hook | Keeps Claude working while steps are open, and names the next step (or tells Claude to revise step 0 when you sent it back). It lets Claude stop when every open step is proven and only waits for your validation, and tells you so. After 3 reminders in a row with no progress (`PPD_MAX_STOP_BLOCKS`), it lets Claude stop and tells you. Notes don't count as progress. |
| `PreToolUse` hook | Refuses edits to `.ppd/`, and refuses the person-only commands (`ppd approve`, `reopen`, `open`, `validate`) |
| `SessionStart` hook | Puts the open plan in Claude's context |
| `/ppd:plan <task>` | Plans the task with proof, then works through it |
| `ppd` skill | Explains to Claude how to plan, prove and finish |

## The CLI

```
ppd: plans for coding agents where every step needs proof of done.

The agent writes the plan as steps, each with what proves it is done, and you
validate those definitions (step 0) before any step can be done. It cannot
mark a step done until ppd itself has checked the proof: a command ppd ran that
exited 0 (and wrote the files it promised), a file that changed since the plan
started, or a new commit. A note alone never counts. ppd keeps a copy of every
proof file and the full output of every command, so you can review them later.
With the Claude Code plugin, Claude is kept working while steps are open, and
cannot edit the plan by hand.

Run `ppd` with no command for the terminal UI: browse plans and steps, open any
proof (logs, scripts, JSON, YAML, CSV, images...), approve a step (a), or send
it back with a note (x) and Claude picks it up.

Usage: ppd [COMMAND]

Commands:
  plan      Start a plan: a title and steps written as "step", "step :: done when" or "step :: done when :: check command"
  plans     List every plan, newest first (● marks the active one)
  open      (Person) make another plan the active one; a unique prefix of its id works
  show      Print a step with its proofs, or one proof's full content (output log, file)
  add       Append a step: "step", "step :: done when" or "step :: done when :: check command"
  status    The plan, every step, its status and proofs
  define    Rewrite what proves a step (its done-when and check); the person must validate it again
  validate  (Person) validate what proves each step (step 0), so the steps can be marked done
  start     Mark a step as the one being worked on
  prove     Attach proof to a step (exactly one of --check, --cmd, --file, --commit, --note)
  done      Mark a step done; refused without passing proof
  block     Mark a step blocked, with the reason
  verify    Re-run command proofs (of done steps, or the given ones); a failure reopens the step
  approve   (Person) approve a step yourself and mark it done (step 0: validate every step's proof)
  reopen    (Person) send a step back to the agent with what is missing (step 0: send the proof definitions back)
  mcp       Serve the plan as MCP tools on stdin/stdout
  hook      Claude Code hook handler: stop, guard or session-start (reads the hook JSON on stdin)
  guide     Print instructions for coding agents (paste into AGENTS.md or CLAUDE.md)
  help      Print this message or the help of the given subcommand(s)

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

EXAMPLES
  ppd                                         watch the plan (TUI)
  ppd plan "Add CSV export" "Write exporter :: export tests pass :: cargo test export" "Document it :: docs/export.md exists"
  ppd start 1
  ppd prove 1 --check                         run the step's check (cargo test export)
  ppd prove 1 --cmd "cargo test"
  ppd prove 2 --file docs/export.md
  ppd prove 3 --cmd "python3 bench.py" --output bench.csv --output chart.png
  ppd done 1
  ppd status
  ppd plans                                   every plan, the active one marked
  ppd show 3                                  a step's proofs and their files
  ppd show 3 1 --file 2                       print one proof file
  ppd verify                                  re-run the command proofs of done steps
  ppd mcp                                     serve the plan as MCP tools
  claude mcp add ppd -- ppd mcp               use it from Claude Code without the plugin
```

<details><summary><code>ppd prove --help</code></summary>

```
Attach proof to a step (exactly one of --check, --cmd, --file, --commit, --note)

Usage: ppd prove [OPTIONS] <STEP>

Arguments:
  <STEP>  Step number

Options:
      --check              Run the step's own check command (set when the plan was made)
      --cmd <CMD>          Command ppd runs in the project root; the proof passes when it exits 0
      --file <FILE>        File that must exist (its sha256 is recorded)
      --commit <COMMIT>    Commit sha or ref
      --note <NOTE>        A note: recorded, never enough on its own
      --output <PATH>      With --cmd or --check: a file the command writes (report, CSV, JSON, screenshot...); repeatable. It must be written by this run, and ppd keeps a copy for review
      --timeout <TIMEOUT>  Seconds before the command is killed [default: 600]
  -h, --help               Print help
```

</details>

## Where things are stored

```
.ppd/
  .gitignore           "*": proof output can contain secrets, so .ppd/ stays out of git by default
  active               the id of the plan the agent works on
  plans/<id>.json      one file per plan: steps, statuses, proofs
  artifacts/           copies of proof files and full command logs, named by hash
```

## Known gaps

These are the results of an audit of the current version. The items marked **fixed** were fixed in this
change.

**Fixed**

- A step could be proved with an easier command (`echo ok`). Steps can now have a `check`, and only that
  exact command counts.
- Files and commits from before the plan counted as proof. They now have to be newer than the plan.
- Claude wrote the checks it then had to pass. What proves each step is now step 0, and you validate it
  before any step can be done.
- Claude could run `ppd approve` / `reopen` through Bash. These commands, plus `open` and `plan --force`,
  now need a real terminal, and the guard hook refuses them as well.
- Claude could escape an unfinished plan by creating a new one with `force`. The MCP server no longer
  offers `force`. Only the person can set a plan aside.
- A timed-out command left its child processes running, and ppd could hang waiting on them. ppd now kills
  the whole process group.
- Proof output could be committed by accident. `.ppd/.gitignore` now keeps it out of git.
- Claude could stay in the Stop hook loop forever by adding notes. Notes no longer reset the hook's
  reminder count.
- Proof files changed after the proof was given. ppd now keeps a copy, and the copy is what you review.

**Still open**

- **The plan file isn't tamper-proof.** The guard hook blocks Claude's edit tools and obvious shell
  commands on `.ppd/`, but a script (for example `python -c ...`) could still rewrite it. Signing each
  proof with a key Claude can't read would close this.
- **MCP command proofs skip Claude Code's Bash permission prompt.** A command given to the `prove` tool is
  run by ppd. If you've allowed that tool once, any command goes through. Restricting MCP commands to
  approved `check` commands would fix this.
- **Blocking every step ends the Stop hook loop.** That's by design, since Claude may genuinely need you,
  but the reasons are only shown in the TUI and in `ppd status`.
- **Only file and command proofs are re-checked.** `ppd verify` re-runs commands. File and commit proofs
  aren't re-checked against the current tree.
- **There's no session binding.** An unfinished plan nags every Claude session in that repository, even
  one working on something else.
- **There's no file locking.** The TUI and Claude write the plan with atomic renames, but two writes at
  the same moment can lose one update.
- **Missing features:** removing or reordering steps; ready-made binaries
  and a release workflow (install currently needs cargo); Windows support (`sh`, process groups);
  inline images through the kitty or iTerm protocols; search in the viewer.

## Development

```bash
cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
```

The demo GIFs are recorded from [`docs/demo/`](docs/demo/): `setup.sh` builds a small project, `rec.py`
records a scripted terminal session, and `agent.sh` plays Claude. They are rendered with
[agg](https://github.com/asciinema/agg).

The structure follows [revu](https://github.com/Zzareb/revu): one Rust binary for the TUI, the CLI, the
MCP server (stdio JSON-RPC) and the hook handlers, plus a plugin folder and a marketplace manifest.
