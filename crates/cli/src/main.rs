//! `habitat`: command-line interface for Habitat AI.
//!
//! Pre-alpha. `create`, `list`, `status` and `log` work on a local history;
//! `run --demo` runs a simulated agent that can be crashed and resumed;
//! `move`, `sleep` and `retire` are declared but not implemented yet.

mod demo;

use habitat_minds::{HttpMind, Mind, Pricing};

use clap::{Parser, Subcommand};
use habitat_core::history::{History, Record};
use habitat_core::{CoreError, Goal, Limits, LogEntry};
use habitat_runtime::Runner;
use std::error::Error;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

/// Agents that outlive their machines.
#[derive(Debug, Parser)]
#[command(name = "habitat", version, about, long_about = None)]
struct Cli {
    /// Directory holding agent histories. Defaults to `$HABITAT_HOME/agents`
    /// or `~/.habitat/agents`.
    #[arg(long, global = true, value_name = "DIR")]
    home: Option<PathBuf>,

    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Create an agent with a goal, a done condition, a budget and a lifetime.
    Create {
        /// Name of the agent (a-z, 0-9, `-`, `_`).
        name: String,
        /// What the agent should achieve.
        #[arg(long)]
        goal: String,
        /// How we know the goal is met.
        #[arg(long)]
        done: String,
        /// Maximum spend in US dollars.
        #[arg(long, default_value_t = 10.0)]
        budget: f64,
        /// Maximum lifetime in days.
        #[arg(long, default_value_t = 30)]
        ttl_days: u32,
    },
    /// List agents.
    List,
    /// Show an agent's goal, state and progress.
    Status {
        /// Name of the agent.
        name: String,
    },
    /// Show an agent's log.
    Log {
        /// Name of the agent.
        name: String,
        /// Print raw JSON lines instead of a table.
        #[arg(long)]
        json: bool,
    },
    /// Run an agent in a body with a given mind.
    Run {
        /// Name of the agent.
        name: String,
        /// Body to run in, for example `local` or an SSH host.
        #[arg(long, default_value = "local")]
        body: String,
        /// Model to think with: `anthropic/<model>`, `openai/<model>`,
        /// `openrouter/<vendor>/<model>`, `fireworks/<model>` or `ollama/<model>`.
        /// With --demo, it writes the summary in step 5 instead of the simulated one.
        #[arg(long)]
        mind: Option<String>,
        /// Price of the mind's input, in US dollars per million tokens. Used for the budget.
        #[arg(long, value_name = "USD", requires = "price_out")]
        price_in: Option<f64>,
        /// Price of the mind's output, in US dollars per million tokens. Used for the budget.
        #[arg(long, value_name = "USD", requires = "price_in")]
        price_out: Option<f64>,
        /// Run the built-in demo plan (simulated, no model or network needed).
        #[arg(long)]
        demo: bool,
        /// Demo only: exit right after this step is recorded.
        #[arg(long, value_name = "STEP", requires = "demo")]
        crash_after: Option<u64>,
        /// Demo only: exit in the middle of this step, after its intent and before its result.
        #[arg(long, value_name = "STEP", requires = "demo")]
        crash_during: Option<u64>,
        /// Demo only: pause before each executed step, in milliseconds.
        #[arg(long, default_value_t = 400, value_name = "MS")]
        delay_ms: u64,
    },
    /// Move an agent to another body; it resumes from its last step.
    Move {
        /// Name of the agent.
        name: String,
        /// Destination body.
        #[arg(long)]
        to: String,
    },
    /// Put an agent to sleep until a time or event, releasing its body.
    Sleep {
        /// Name of the agent.
        name: String,
        /// When to wake up.
        #[arg(long)]
        until: String,
    },
    /// Retire an agent: write its legacy and revoke its secrets.
    Retire {
        /// Name of the agent.
        name: String,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let root = match cli.home.clone().or_else(default_root) {
        Some(root) => root,
        None => {
            eprintln!("error: cannot find a home directory; pass --home or set HABITAT_HOME");
            return ExitCode::FAILURE;
        }
    };
    match execute(cli.command, &root) {
        Ok(code) => code,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn execute(command: Command, root: &std::path::Path) -> Result<ExitCode, Box<dyn Error>> {
    match command {
        Command::Create {
            name,
            goal,
            done,
            budget,
            ttl_days,
        } => {
            let goal = Goal {
                objective: goal,
                done_when: done,
            };
            let limits = Limits {
                budget_usd: budget,
                ttl_days,
            };
            let history = History::create(root, &name, goal, limits)?;
            let manifest = history.manifest()?;
            println!("Created agent `{name}` ({})", manifest.agent_id);
            println!("History: {}", history.dir().display());
        }
        Command::List => {
            let names = History::list(root)?;
            if names.is_empty() {
                println!("No agents yet. Create one with `habitat create`.");
            }
            for name in names {
                let manifest = History::open(root, &name)?.manifest()?;
                println!("{name:<24} {:?}", manifest.state);
            }
        }
        Command::Status { name } => {
            let history = History::open(root, &name)?;
            let manifest = history.manifest()?;
            let records = history.records()?;
            println!("Agent:    {} ({})", manifest.name, manifest.agent_id);
            println!("State:    {:?}", manifest.state);
            println!("Goal:     {}", manifest.goal.objective);
            println!("Done:     {}", manifest.goal.done_when);
            println!(
                "Limits:   ${:.2} budget, {} days",
                manifest.limits.budget_usd, manifest.limits.ttl_days
            );
            println!("Created:  {}", manifest.created_at);
            let plural = if records.len() == 1 { "" } else { "s" };
            println!("Log:      {} record{plural}", records.len());
        }
        Command::Log { name, json } => {
            let history = History::open(root, &name)?;
            for record in history.records()? {
                if json {
                    match serde_json::to_string(&record) {
                        Ok(line) => println!("{line}"),
                        Err(e) => return Err(CoreError::Corrupt(e.to_string()).into()),
                    }
                } else {
                    println!("{}", summarize(&record));
                }
            }
        }
        Command::Run {
            name,
            mind,
            price_in,
            price_out,
            demo,
            crash_after,
            crash_during,
            delay_ms,
            ..
        } => {
            if !demo {
                eprintln!(
                    "habitat run: only the demo plan is available yet. Try `habitat run {name} --demo`."
                );
                return Ok(ExitCode::from(2));
            }
            let mind = match mind {
                Some(spec) => {
                    let mut mind = HttpMind::from_spec(&spec)?;
                    if let (Some(input), Some(output)) = (price_in, price_out) {
                        mind = mind.with_pricing(Pricing {
                            input_per_mtok: input,
                            output_per_mtok: output,
                        });
                    }
                    if mind.pricing().is_none() && !mind.reports_cost() {
                        eprintln!(
                            "note: no price for {spec}; its cost will not count toward the budget. Pass --price-in and --price-out."
                        );
                    }
                    Some(mind)
                }
                None => None,
            };
            let mut runner = Runner::new(History::open(root, &name)?)?;
            let options = demo::DemoOptions {
                crash_after,
                crash_during,
                delay: Duration::from_millis(delay_ms),
                mind: mind.as_ref().map(|m| m as &dyn Mind),
            };
            demo::run(&mut runner, &options)?;
        }
        Command::Move { .. } => return Ok(not_implemented("move")),
        Command::Sleep { .. } => return Ok(not_implemented("sleep")),
        Command::Retire { .. } => return Ok(not_implemented("retire")),
    }
    Ok(ExitCode::SUCCESS)
}

/// One human-readable line per record.
fn summarize(record: &Record) -> String {
    let detail = match &record.entry {
        LogEntry::Born { goal, .. } => format!("born       {}", goal.objective),
        LogEntry::StepIntent { step, description } => {
            format!("intent     step {step}: {description}")
        }
        LogEntry::ModelCall { step, mind, .. } => format!("model      step {step}: {mind}"),
        LogEntry::ToolCall { step, tool, .. } => format!("tool       step {step}: {tool}"),
        LogEntry::Moved { from_body, to_body } => format!("moved      {from_body} -> {to_body}"),
        LogEntry::State { state } => format!("state      {state:?}"),
    };
    format!("{:>5}  {}  {detail}", record.seq, record.at)
}

fn not_implemented(command: &str) -> ExitCode {
    eprintln!(
        "habitat {command}: not implemented yet. Follow progress at https://github.com/LuisCarvaja/habitat"
    );
    ExitCode::from(2)
}

/// `$HABITAT_HOME/agents`, or `~/.habitat/agents`.
fn default_root() -> Option<PathBuf> {
    if let Some(home) = std::env::var_os("HABITAT_HOME") {
        return Some(PathBuf::from(home).join("agents"));
    }
    let user_home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?;
    Some(PathBuf::from(user_home).join(".habitat").join("agents"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn cli_definition_is_valid() {
        Cli::command().debug_assert();
    }

    #[test]
    fn create_then_status_and_log_work() {
        let root = tempfile::tempdir().unwrap();
        let create = Command::Create {
            name: "watcher".into(),
            goal: "Track prices".into(),
            done: "8 reports".into(),
            budget: 30.0,
            ttl_days: 90,
        };
        assert_eq!(execute(create, root.path()).unwrap(), ExitCode::SUCCESS);
        let status = Command::Status {
            name: "watcher".into(),
        };
        assert_eq!(execute(status, root.path()).unwrap(), ExitCode::SUCCESS);
        let log = Command::Log {
            name: "watcher".into(),
            json: true,
        };
        assert_eq!(execute(log, root.path()).unwrap(), ExitCode::SUCCESS);
    }
}
