//! `habitat`: command-line interface for Habitat AI.
//!
//! Pre-alpha. `create`, `set`, `list`, `status` and `log` work on a local
//! history; `run` runs the agent loop with a real mind and built-in tools;
//! `run --demo` runs a scripted agent that can be crashed and resumed;
//! `move`, `sleep` and `retire` are declared but not implemented yet.

mod demo;

use habitat_broker::EgressPolicy;
use habitat_minds::{HttpMind, Mind, Pricing};
use habitat_runtime::agent::{self, AgentConfig, AgentEnd, AgentEvent, AgentSpec};
use habitat_runtime::memory::{self, Recall};
use habitat_runtime::{Outcome, tools};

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
        /// Default mind, for example `openrouter/<vendor>/<model>`.
        #[arg(long)]
        mind: Option<String>,
        /// A text or Markdown file with instructions for the agent. Its text is kept in the history.
        #[arg(long, value_name = "FILE")]
        instructions: Option<PathBuf>,
    },
    /// Change an agent's default mind or instructions. Every change is kept in the log.
    Set {
        /// Name of the agent.
        name: String,
        /// New default mind.
        #[arg(long)]
        mind: Option<String>,
        /// A file with the new instructions.
        #[arg(long, value_name = "FILE")]
        instructions: Option<PathBuf>,
    },
    /// List agents.
    List,
    /// Show an agent's goal, state and progress.
    Status {
        /// Name of the agent.
        name: String,
    },
    /// Show what an agent remembers: its facts and its latest summary.
    Memory {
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
        /// Model to think with, for this run: `anthropic/<model>`, `openai/<model>`,
        /// `openrouter/<vendor>/<model>`, `fireworks/<model>` or `ollama/<model>`.
        /// Defaults to the agent's own mind. With --demo, it writes the summary in step 5.
        #[arg(long)]
        mind: Option<String>,
        /// Stop after this step number, counting steps already in the log.
        #[arg(long, default_value_t = 60, value_name = "STEP")]
        max_steps: u64,
        /// Summarize older steps when the conversation passes this many tokens (estimated).
        #[arg(long, default_value_t = 24_000, value_name = "TOKENS")]
        compact_at: u64,
        /// Only let `web.fetch` reach this domain and its subdomains. Repeat for more.
        /// Without it, any domain is allowed.
        #[arg(long = "allow-domain", value_name = "DOMAIN")]
        allow_domains: Vec<String>,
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
            if let Some(CoreError::NotFound(name)) = err.downcast_ref::<CoreError>() {
                eprintln!("Looked in: {}", root.display());
                eprintln!(
                    "Create it with `habitat create {name} --goal ... --done ...`, or see existing agents with `habitat list`."
                );
                eprintln!(
                    "Agents live in $HABITAT_HOME/agents if HABITAT_HOME is set, otherwise in ~/.habitat/agents."
                );
            }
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
            mind,
            instructions,
        } => {
            // Check the inputs before creating anything.
            let instructions = instructions.map(read_instructions).transpose()?;
            if let Some(spec) = &mind {
                HttpMind::from_spec_with(spec, |_| Some(String::new()))?;
            }
            let goal = Goal {
                objective: goal,
                done_when: done,
            };
            let limits = Limits {
                budget_usd: budget,
                ttl_days,
            };
            let mut history = History::create(root, &name, goal, limits)?;
            if let Some(text) = &instructions {
                history.set_instructions(text)?;
            }
            if let Some(spec) = &mind {
                history.set_mind(spec)?;
            }
            let manifest = history.manifest()?;
            println!("Created agent `{name}` ({})", manifest.agent_id);
            println!("History: {}", history.dir().display());
            if mind.is_none() {
                println!(
                    "Next: give it a mind with `habitat set {name} --mind <provider>/<model>`."
                );
            } else {
                println!("Next: `habitat run {name}`.");
            }
        }
        Command::Set {
            name,
            mind,
            instructions,
        } => {
            if mind.is_none() && instructions.is_none() {
                eprintln!("habitat set: pass --mind and/or --instructions.");
                return Ok(ExitCode::from(2));
            }
            let mut history = History::open(root, &name)?;
            if let Some(path) = instructions {
                let digest = history.set_instructions(&read_instructions(path)?)?;
                println!("Instructions updated ({}).", short_digest(&digest));
            }
            if let Some(spec) = mind {
                HttpMind::from_spec_with(&spec, |_| Some(String::new()))?;
                history.set_mind(&spec)?;
                println!("Mind set to {spec}.");
            }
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
            println!("Mind:     {}", manifest.mind.as_deref().unwrap_or("(none)"));
            match history.instructions()? {
                Some(text) => println!(
                    "Instruct: {} ({} chars, {})",
                    text.lines()
                        .next()
                        .unwrap_or("")
                        .chars()
                        .take(50)
                        .collect::<String>(),
                    text.chars().count(),
                    short_digest(manifest.instructions_digest.as_deref().unwrap_or(""))
                ),
                None => println!("Instruct: (none)"),
            }
            println!("Created:  {}", manifest.created_at);
            let plural = if records.len() == 1 { "" } else { "s" };
            println!("Log:      {} record{plural}", records.len());
        }
        Command::Memory { name } => {
            let history = History::open(root, &name)?;
            let Recall { facts, summary } = memory::recall(&history.records()?);
            if facts.is_empty() {
                println!("Facts: none saved yet.");
            } else {
                println!("Facts ({}):", facts.len());
                for (key, value) in facts.iter() {
                    println!("  {key}: {value}");
                }
            }
            match summary {
                Some((step, text)) => println!("\nLatest summary (step {step}):\n{text}"),
                None => println!("\nNo summary yet: the conversation has not been compacted."),
            }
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
            max_steps,
            compact_at,
            allow_domains,
            price_in,
            price_out,
            demo,
            crash_after,
            crash_during,
            delay_ms,
            ..
        } => {
            if !demo {
                return run_agent(
                    root,
                    &name,
                    mind,
                    price_in,
                    price_out,
                    RunLimits {
                        max_steps,
                        compact_at,
                    },
                    allow_domains,
                );
            }
            let mind = mind
                .map(|spec| build_mind(&spec, price_in, price_out))
                .transpose()?;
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

/// Limits for one run of the agent loop.
struct RunLimits {
    max_steps: u64,
    compact_at: u64,
}

/// Runs the agent loop with a real mind and the built-in tools.
fn run_agent(
    root: &std::path::Path,
    name: &str,
    mind: Option<String>,
    price_in: Option<f64>,
    price_out: Option<f64>,
    limits: RunLimits,
    allow_domains: Vec<String>,
) -> Result<ExitCode, Box<dyn Error>> {
    let history = History::open(root, name)?;
    let manifest = history.manifest()?;
    if manifest.state == habitat_core::LifecycleState::Retired {
        println!("`{name}` already met its goal and is retired.");
        if let Some(summary) = finish_summary(&history)? {
            println!("Its summary: {summary}");
        }
        return Ok(ExitCode::SUCCESS);
    }
    let Some(spec) = mind.or(manifest.mind.clone()) else {
        eprintln!(
            "habitat run: `{name}` has no mind. Pass --mind <provider>/<model>, or set one with `habitat set {name} --mind ...`."
        );
        return Ok(ExitCode::from(2));
    };
    let mind = build_mind(&spec, price_in, price_out)?;
    let instructions = history.instructions()?;
    let workspace = history.dir().join("workspace");
    std::fs::create_dir_all(&workspace)?;
    let egress = (!allow_domains.is_empty()).then(|| EgressPolicy::allow(allow_domains));
    let tools = tools::builtin(&workspace, egress);

    let mut runner = Runner::new(history)?;
    if let Some(step) = runner.last_committed_step() {
        println!("Resuming `{name}`: steps 1 to {step} are in the log and will be replayed.");
    } else {
        println!("Starting `{name}` with {spec}.");
    }
    println!("Workspace: {}\n", workspace.display());

    let spec_view = AgentSpec {
        name,
        objective: &manifest.goal.objective,
        done_when: &manifest.goal.done_when,
        instructions: instructions.as_deref(),
    };
    let config = AgentConfig {
        max_steps: limits.max_steps,
        compact_at_tokens: limits.compact_at,
        ..AgentConfig::default()
    };
    let result = agent::run(
        &mut runner,
        &mind,
        &spec_view,
        &tools,
        &config,
        &mut print_event,
    );
    println!(
        "\nSpent on models: ${:.4} of ${:.2}.",
        runner.spent_usd(),
        runner.budget_usd()
    );
    match result? {
        AgentEnd::Finished { summary } => {
            println!("Goal met. `{name}` is now retired.\n{summary}");
            Ok(ExitCode::SUCCESS)
        }
        AgentEnd::StepLimit { step } => {
            println!(
                "Stopped at step {step} (--max-steps). Run again with a higher --max-steps to continue."
            );
            Ok(ExitCode::from(3))
        }
    }
}

fn print_event(event: AgentEvent<'_>) {
    match event {
        AgentEvent::Compacted {
            step,
            outcome,
            tokens_before,
            tokens_after,
            cost_usd,
        } => {
            let cost = cost_usd.map(|c| format!(" (${c:.4})")).unwrap_or_default();
            println!(
                "  step {step:<3} {:<12} {:<9} memory summarized: ~{tokens_before} -> ~{tokens_after} tokens{cost}",
                "compact",
                how(outcome)
            );
        }
        AgentEvent::Thought {
            step,
            outcome,
            answer,
        } => {
            let thought = answer
                .text
                .lines()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("");
            let tools: Vec<&str> = answer.tool_calls.iter().map(|c| c.name.as_str()).collect();
            let next = if tools.is_empty() {
                String::new()
            } else {
                format!(" -> {}", tools.join(", "))
            };
            let cost = answer
                .cost_usd
                .map(|c| format!(" (${c:.4})"))
                .unwrap_or_default();
            println!(
                "  step {step:<3} {:<12} {:<9} {}{next}{cost}",
                "think",
                how(outcome),
                clip(thought, 60)
            );
        }
        AgentEvent::Acted {
            step,
            call,
            outcome,
        } => {
            let value = outcome.value();
            let detail = if let Some(error) = value.get("error").and_then(|e| e.as_str()) {
                format!("error: {}", clip(error, 70))
            } else {
                ["url", "path", "key", "summary"]
                    .iter()
                    .find_map(|k| call.input.get(*k).and_then(|v| v.as_str()))
                    .map(|d| clip(d, 70))
                    .unwrap_or_default()
            };
            println!(
                "  step {step:<3} {:<12} {:<9} {detail}",
                call.name,
                how(outcome)
            );
        }
    }
}

fn how(outcome: &Outcome) -> &'static str {
    match outcome {
        Outcome::Executed(_) => "executed",
        Outcome::Replayed(_) => "replayed",
        Outcome::Resumed(_) => "resumed",
    }
}

fn clip(text: &str, max: usize) -> String {
    if text.chars().count() > max {
        format!("{}...", text.chars().take(max).collect::<String>())
    } else {
        text.to_owned()
    }
}

/// The summary the agent gave when it called `finish`.
fn finish_summary(history: &History) -> Result<Option<String>, CoreError> {
    Ok(history
        .records()?
        .into_iter()
        .rev()
        .find_map(|r| match r.entry {
            LogEntry::ToolCall { tool, result, .. } if tool == tools::FINISH => {
                result["summary"].as_str().map(str::to_owned)
            }
            _ => None,
        }))
}

fn build_mind(
    spec: &str,
    price_in: Option<f64>,
    price_out: Option<f64>,
) -> Result<HttpMind, Box<dyn Error>> {
    let mut mind = HttpMind::from_spec(spec)?;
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
    Ok(mind)
}

fn read_instructions(path: PathBuf) -> Result<String, Box<dyn Error>> {
    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("cannot read instructions from {}: {e}", path.display()))?;
    if text.trim().is_empty() {
        return Err(format!("{} is empty", path.display()).into());
    }
    Ok(text)
}

fn short_digest(digest: &str) -> String {
    digest.chars().take(15).collect()
}

/// One human-readable line per record.
fn summarize(record: &Record) -> String {
    let detail = match &record.entry {
        LogEntry::Born { goal, .. } => format!("born       {}", goal.objective),
        LogEntry::StepIntent { step, description } => {
            format!("intent     step {step}: {description}")
        }
        LogEntry::ModelCall {
            step,
            mind,
            purpose,
            ..
        } => match purpose {
            Some(purpose) => format!("model      step {step}: {mind} ({purpose})"),
            None => format!("model      step {step}: {mind}"),
        },
        LogEntry::ToolCall { step, tool, .. } => format!("tool       step {step}: {tool}"),
        LogEntry::Moved { from_body, to_body } => format!("moved      {from_body} -> {to_body}"),
        LogEntry::State { state } => format!("state      {state:?}"),
        LogEntry::Instructions { digest, text } => format!(
            "instruct   {} ({} chars, {})",
            text.lines()
                .next()
                .unwrap_or("")
                .chars()
                .take(40)
                .collect::<String>(),
            text.chars().count(),
            &digest[..digest.len().min(15)]
        ),
        LogEntry::Mind { mind } => format!("mind       {mind}"),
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
            mind: Some("ollama/qwen3".into()),
            instructions: None,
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

    #[test]
    fn run_needs_a_mind_and_set_records_changes() {
        let root = tempfile::tempdir().unwrap();
        let instructions = root.path().join("instructions.md");
        std::fs::write(&instructions, "Be brief.").unwrap();
        let create = Command::Create {
            name: "a".into(),
            goal: "g".into(),
            done: "d".into(),
            budget: 1.0,
            ttl_days: 1,
            mind: None,
            instructions: Some(instructions.clone()),
        };
        assert_eq!(execute(create, root.path()).unwrap(), ExitCode::SUCCESS);
        let run = |root: &std::path::Path| {
            run_agent(
                root,
                "a",
                None,
                None,
                None,
                RunLimits {
                    max_steps: 10,
                    compact_at: 24_000,
                },
                Vec::new(),
            )
            .unwrap()
        };
        assert_eq!(run(root.path()), ExitCode::from(2));

        let set = Command::Set {
            name: "a".into(),
            mind: Some("ollama/qwen3".into()),
            instructions: Some(instructions),
        };
        assert_eq!(execute(set, root.path()).unwrap(), ExitCode::SUCCESS);
        let history = History::open(root.path(), "a").unwrap();
        assert_eq!(
            history.manifest().unwrap().mind.as_deref(),
            Some("ollama/qwen3")
        );
        assert_eq!(
            history.instructions().unwrap().as_deref(),
            Some("Be brief.")
        );

        let bad = Command::Set {
            name: "a".into(),
            mind: Some("nonsense".into()),
            instructions: None,
        };
        assert!(execute(bad, root.path()).is_err());
    }
}
