//! `habitat`: command-line interface for Habitat AI.
//!
//! Pre-alpha. Commands are declared so the shape of the tool is visible and can
//! be discussed; most of them are not implemented yet.

use clap::{Parser, Subcommand};
use std::process::ExitCode;

/// Agents that outlive their machines.
#[derive(Debug, Parser)]
#[command(name = "habitat", version, about, long_about = None)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Create an agent with a goal, a done condition, a budget and a lifetime.
    Create {
        /// Name of the agent.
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
    /// Run an agent in a body with a given mind.
    Run {
        /// Name of the agent.
        name: String,
        /// Body to run in, for example `local` or an SSH host.
        #[arg(long, default_value = "local")]
        body: String,
        /// Model to think with, for example `anthropic/claude` or `ollama/qwen`.
        #[arg(long)]
        mind: Option<String>,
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
    let name = match &cli.command {
        Command::Create { .. } => "create",
        Command::Run { .. } => "run",
        Command::Move { .. } => "move",
        Command::Sleep { .. } => "sleep",
        Command::Retire { .. } => "retire",
    };
    eprintln!(
        "habitat {name}: not implemented yet (history format v{}). \
         Follow progress at https://github.com/LuisCarvaja/habitat",
        habitat_core::HISTORY_FORMAT_VERSION
    );
    ExitCode::from(2)
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn cli_definition_is_valid() {
        Cli::command().debug_assert();
    }
}
