use anyhow::{bail, Result};
use clap::{Args, Parser, Subcommand};
use plan_proof_done::plan::Store;
use plan_proof_done::proof::{Offer, DEFAULT_TIMEOUT};
use plan_proof_done::{hook, mcp, ops, tui};
use std::io::Read;

const LONG_ABOUT: &str = "\
ppd: plans for coding agents where every step needs proof of done.

The agent writes the plan as steps, each with what proves it is done. It cannot
mark a step done until ppd itself has seen the proof: a command ppd ran that
exited 0, a file that exists, or a commit. A note alone never counts. With the
Claude Code plugin, Claude is kept working while steps are open, and cannot
edit the plan by hand.

Run `ppd` with no command to watch the plan: approve steps (a), or send one
back with a note (x) and Claude picks it up.";

const AFTER_LONG_HELP: &str = "\
EXAMPLES
  ppd                                         watch the plan (TUI)
  ppd plan \"Add CSV export\" \"Write exporter :: cargo test export passes\" \"Document it :: docs/export.md exists\"
  ppd start 1
  ppd prove 1 --cmd \"cargo test export\"
  ppd prove 2 --file docs/export.md
  ppd done 1
  ppd status
  ppd verify                                  re-run the command proofs of done steps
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
    /// Seconds before the command is killed
    #[arg(long, default_value_t = DEFAULT_TIMEOUT)]
    timeout: u64,
}

#[derive(Subcommand)]
enum Cmd {
    /// Start a plan: a title and steps written as "step" or "step :: what proves it is done"
    Plan {
        title: String,
        #[arg(required = true)]
        steps: Vec<String>,
        /// Replace a plan that still has unfinished steps (it is archived)
        #[arg(long)]
        force: bool,
    },
    /// Append a step: "step" or "step :: what proves it is done"
    Add { step: String },
    /// The plan, every step, its status and proofs
    Status {
        /// The plan as JSON
        #[arg(long)]
        json: bool,
    },
    /// Mark a step as the one being worked on
    Start { step: u32 },
    /// Attach proof to a step (exactly one of --cmd, --file, --commit, --note)
    Prove(ProofArgs),
    /// Mark a step done; refused without passing proof
    Done { step: u32 },
    /// Mark a step blocked, with the reason
    Block {
        step: u32,
        #[arg(required = true, num_args = 1..)]
        reason: Vec<String>,
    },
    /// Re-run command proofs (of done steps, or the given ones); a failure reopens the step
    Verify { steps: Vec<u32> },
    /// (Person) approve a step yourself and mark it done
    Approve {
        step: u32,
        #[arg(num_args = 0..)]
        note: Vec<String>,
    },
    /// (Person) send a step back to the agent with what is missing
    Reopen {
        step: u32,
        #[arg(required = true, num_args = 1..)]
        note: Vec<String>,
    },
    /// Serve the plan as MCP tools on stdin/stdout
    Mcp,
    /// Claude Code hook handler: stop, guard or session-start (reads the hook JSON on stdin)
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

fn run() -> Result<i32> {
    let cli = Cli::parse();
    let store = Store::find()?;
    let Some(cmd) = cli.cmd else {
        tui::run(store)?;
        return Ok(0);
    };
    let out = match cmd {
        Cmd::Plan { title, steps, force } => {
            let steps: Vec<_> = steps.iter().map(|s| ops::parse_step(s)).collect();
            ops::create(&store, &title, &steps, force)?
        }
        Cmd::Add { step } => {
            let (t, d) = ops::parse_step(&step);
            ops::add_step(&store, &t, &d)?
        }
        Cmd::Status { json } => {
            let plan = store.require()?;
            if json {
                serde_json::to_string_pretty(&plan)?
            } else {
                let next = ops::next_action(&plan).unwrap_or_else(|| "Nothing open.".into());
                format!("{}\n\n{next}", ops::render(&plan))
            }
        }
        Cmd::Start { step } => ops::start(&store, step)?,
        Cmd::Prove(a) => {
            let offer = match (a.cmd, a.file, a.commit, a.note) {
                (Some(c), ..) => Offer::Command { command: c, timeout: a.timeout },
                (_, Some(f), ..) => Offer::File(f),
                (_, _, Some(c), _) => Offer::Commit(c),
                (.., Some(n)) => Offer::Note(n),
                _ => bail!("give one of --cmd, --file, --commit or --note"),
            };
            ops::prove(&store, a.step, &offer)?
        }
        Cmd::Done { step } => ops::done(&store, step)?,
        Cmd::Block { step, reason } => ops::block(&store, step, &reason.join(" "))?,
        Cmd::Verify { steps } => ops::verify(&store, &steps)?,
        Cmd::Approve { step, note } => ops::approve(&store, step, &note.join(" "))?,
        Cmd::Reopen { step, note } => ops::reopen(&store, step, &note.join(" "))?,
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
