use anyhow::{bail, Result};
use clap::{Args, Parser, Subcommand};
use plan_proof_done::plan::Store;
use plan_proof_done::proof::{Offer, DEFAULT_TIMEOUT};
use plan_proof_done::{hook, mcp, ops, tui};
use std::io::{IsTerminal, Read};

const LONG_ABOUT: &str = "\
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
it back with a note (x) and Claude picks it up.";

const AFTER_LONG_HELP: &str = "\
EXAMPLES
  ppd                                         watch the plan (TUI)
  ppd plan \"Add CSV export\" \"Write exporter :: export tests pass :: cargo test export\" \"Document it :: docs/export.md exists\"
  ppd start 1
  ppd prove 1 --check                         run the step's check (cargo test export)
  ppd prove 1 --cmd \"cargo test\"
  ppd prove 2 --file docs/export.md
  ppd prove 3 --cmd \"python3 bench.py\" --output bench.csv --output chart.png
  ppd done 1
  ppd status
  ppd plans                                   every plan, the active one marked
  ppd show 3                                  a step's proofs and their files
  ppd show 3 1 --file 2                       print one proof file
  ppd verify                                  re-check the proofs of done steps
  ppd mcp                                     serve the plan as MCP tools
  claude mcp add ppd -- ppd mcp               use it from Claude Code without the plugin";

#[derive(Parser)]
#[command(name = "ppd", version, about = "Plans for coding agents where every step needs proof of done", long_about = LONG_ABOUT, after_long_help = AFTER_LONG_HELP)]
struct Cli {
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Args)]
struct ProofArgs {
    /// Step number
    step: u32,
    /// Run the step's own check command (set when the plan was made)
    #[arg(long, group = "kind")]
    check: bool,
    /// Command ppd runs in the project root; the proof passes when it exits 0
    #[arg(long, group = "kind")]
    cmd: Option<String>,
    /// File that must exist (its sha256 is recorded)
    #[arg(long, group = "kind")]
    file: Option<String>,
    /// Commit sha or ref
    #[arg(long, group = "kind")]
    commit: Option<String>,
    /// A note: recorded, never enough on its own
    #[arg(long, group = "kind")]
    note: Option<String>,
    /// With --cmd or --check: a file the command writes (report, CSV, JSON, screenshot...); repeatable.
    /// It must be written by this run, and ppd keeps a copy for review.
    #[arg(long, value_name = "PATH")]
    output: Vec<String>,
    /// Seconds before the command is killed
    #[arg(long, default_value_t = DEFAULT_TIMEOUT)]
    timeout: u64,
}

#[derive(Subcommand)]
enum Cmd {
    /// Start a plan: a title and steps written as "step", "step :: done when" or "step :: done when :: check command"
    Plan {
        title: String,
        #[arg(required = true)]
        steps: Vec<String>,
        /// (Person) set aside the active plan even though it has unfinished steps
        #[arg(long)]
        force: bool,
    },
    /// List every plan, newest first (● marks the active one)
    Plans,
    /// (Person) make another plan the active one; a unique prefix of its id works
    Open { id: String },
    /// Print a step with its proofs, or one proof's full content (output log, file)
    Show {
        step: u32,
        /// Proof number, from `ppd show <step>`
        proof: Option<usize>,
        /// Which file of the proof, when it has several (1 is the command's output)
        #[arg(long, default_value_t = 1)]
        file: usize,
    },
    /// Append a step: "step", "step :: done when" or "step :: done when :: check command"
    Add { step: String },
    /// The plan, every step, its status and proofs
    Status {
        /// The plan as JSON
        #[arg(long)]
        json: bool,
    },
    /// Rewrite what proves a step (its done-when and check); the person must validate it again
    Define {
        step: u32,
        /// What proves the step is done
        done_when: String,
        /// The command that proves it ("" removes the check)
        #[arg(long)]
        check: Option<String>,
    },
    /// (Person) validate what proves each step (step 0), so the steps can be marked done
    Validate,
    /// (Person) remove a step from the plan
    Remove { step: u32 },
    /// (Person) accept the plan as it is after it was changed outside ppd, and sign it again
    Trust,
    /// Mark a step as the one being worked on
    Start { step: u32 },
    /// Attach proof to a step (exactly one of --check, --cmd, --file, --commit, --note)
    Prove(ProofArgs),
    /// Mark a step done; refused without passing proof
    Done { step: u32 },
    /// Mark a step blocked, with the reason
    Block {
        step: u32,
        #[arg(required = true, num_args = 1..)]
        reason: Vec<String>,
    },
    /// Re-check proofs (of done steps, or the given ones): re-run commands, compare files, look up commits; a failure reopens the step
    Verify { steps: Vec<u32> },
    /// (Person) approve a step yourself and mark it done (step 0: validate every step's proof)
    Approve {
        step: u32,
        #[arg(num_args = 0..)]
        note: Vec<String>,
    },
    /// (Person) send a step back to the agent with what is missing (step 0: send the proof definitions back)
    Reopen {
        step: u32,
        #[arg(required = true, num_args = 1..)]
        note: Vec<String>,
    },
    /// Serve the plan as MCP tools on stdin/stdout
    Mcp,
    /// Claude Code hook handler: stop, guard, touch, resume or session-start (reads the hook JSON on stdin)
    Hook { event: String },
    /// Print instructions for coding agents (paste into AGENTS.md or CLAUDE.md)
    Guide,
}

fn main() {
    let code = match run() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("ppd: {e:#}");
            1
        }
    };
    std::process::exit(code);
}

/// Approving and reopening are the person's: an agent's shell has no terminal.
fn person_only(cmd: &str) -> Result<()> {
    if !std::io::stdin().is_terminal() {
        bail!("`ppd {cmd}` is for the person and needs a terminal (or use the TUI: run `ppd`)");
    }
    Ok(())
}

fn run() -> Result<i32> {
    let cli = Cli::parse();
    let store = Store::find()?;
    let Some(cmd) = cli.cmd else {
        tui::run(store)?;
        return Ok(0);
    };
    let out = match cmd {
        Cmd::Plan { title, steps, force } => {
            if force {
                person_only("plan --force")?;
            }
            let steps: Vec<_> = steps.iter().map(|s| ops::parse_step(s)).collect();
            ops::create(&store, &title, &steps, force)?
        }
        Cmd::Add { step } => ops::add_step(&store, &ops::parse_step(&step))?,
        Cmd::Status { json } => {
            let plan = store.require()?;
            if json {
                serde_json::to_string_pretty(&plan)?
            } else {
                let next = ops::next_action(&plan).unwrap_or_else(|| "Nothing open.".into());
                format!("{}\n\n{next}", ops::render(&plan))
            }
        }
        Cmd::Plans => ops::list(&store)?,
        Cmd::Open { id } => {
            person_only("open")?;
            ops::open(&store, &id)?
        }
        Cmd::Show { step, proof, file } => ops::show(&store, step, proof, file)?,
        Cmd::Define { step, done_when, check } => ops::define(&store, step, &done_when, check.as_deref())?,
        Cmd::Remove { step } => {
            person_only("remove")?;
            ops::remove(&store, step)?
        }
        Cmd::Trust => {
            person_only("trust")?;
            ops::trust(&store)?
        }
        Cmd::Validate => {
            person_only("validate")?;
            ops::approve(&store, 0, "")?
        }
        Cmd::Start { step } => ops::start(&store, step)?,
        Cmd::Prove(a) => {
            let offer = match (a.cmd, a.file, a.commit, a.note) {
                _ if a.check => Offer::Check { outputs: a.output },
                (Some(c), ..) => Offer::Command { command: c, timeout: a.timeout, outputs: a.output },
                (_, Some(f), ..) => Offer::File(f),
                (_, _, Some(c), _) => Offer::Commit(c),
                (.., Some(n)) => Offer::Note(n),
                _ => bail!("give one of --check, --cmd, --file, --commit or --note"),
            };
            ops::prove(&store, a.step, &offer)?
        }
        Cmd::Done { step } => ops::done(&store, step)?,
        Cmd::Block { step, reason } => ops::block(&store, step, &reason.join(" "))?,
        Cmd::Verify { steps } => ops::verify(&store, &steps)?,
        Cmd::Approve { step, note } => {
            person_only("approve")?;
            ops::approve(&store, step, &note.join(" "))?
        }
        Cmd::Reopen { step, note } => {
            person_only("reopen")?;
            ops::reopen(&store, step, &note.join(" "))?
        }
        Cmd::Mcp => {
            mcp::serve()?;
            return Ok(0);
        }
        Cmd::Hook { event } => {
            let mut input = String::new();
            std::io::stdin().read_to_string(&mut input)?;
            return hook::run(&event, &input);
        }
        Cmd::Guide => {
            include_str!("../plugin/skills/ppd/SKILL.md").split("\n---\n").nth(1).unwrap_or_default().trim().into()
        }
    };
    println!("{out}");
    Ok(0)
}
