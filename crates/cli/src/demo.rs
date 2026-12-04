//! A scripted demo agent that shows how the runner records and resumes steps.
//!
//! It uses no real model or network: prices and the summary are simulated.
//! Run it, kill it with `--crash-after` or `--crash-during`, then run it again
//! and watch it continue from where it stopped.

use habitat_minds::{Message, Mind, MindError, ModelRequest, ModelResponse};
use habitat_runtime::{Effect, Outcome, RunError, Runner, StepContext};
use serde_json::{Value, json};
use std::fs;
use std::path::PathBuf;
use std::thread;
use std::time::Duration;

/// Options for the demo run.
pub struct DemoOptions<'a> {
    /// A real mind for the summary in step 5. Without it, the summary is simulated.
    pub mind: Option<&'a dyn Mind>,
    /// Exit right after this step is recorded.
    pub crash_after: Option<u64>,
    /// Exit in the middle of this step: after its intent, before its result.
    pub crash_during: Option<u64>,
    /// Pause before each executed step, to make the run easy to follow.
    pub delay: Duration,
}

const SUPPLIERS: [&str; 4] = ["acme", "globex", "initech", "umbrella"];
const CRASH_EXIT_CODE: i32 = 137;

/// Runs the demo plan for the agent held by `runner`.
pub fn run(runner: &mut Runner, options: &DemoOptions<'_>) -> Result<(), RunError> {
    let workspace = runner.history().dir().join("workspace");
    let delay = options.delay;
    let crash_during = options.crash_during;

    let last = runner.last_committed_step();
    let interrupted = runner.interrupted_steps();
    if let Some(step) = last {
        println!("Resuming: steps 1 to {step} are already in the log and will be replayed.");
    }
    for step in &interrupted {
        println!(
            "Step {step} was interrupted: it runs again (an external tool first checks whether it already acted)."
        );
    }
    if last.is_some() || !interrupted.is_empty() {
        println!();
    }

    let mut prices = Vec::new();
    for (i, supplier) in SUPPLIERS.iter().enumerate() {
        let step = i as u64 + 1;
        let outcome = runner.step(
            step,
            "web.fetch",
            Effect::Read,
            &format!("fetch prices from {supplier}"),
            |ctx| {
                act(ctx, delay, crash_during);
                Ok(json!({ "supplier": supplier, "price_usd": 100 + 7 * step }))
            },
        )?;
        report(
            step,
            "web.fetch",
            &outcome,
            &format!("{supplier}: ${}", outcome.value()["price_usd"]),
        );
        prices.push(outcome.value().clone());
        maybe_crash(step, options.crash_after);
    }

    let step = 5;
    let summary = match options.mind {
        Some(mind) => {
            let mind = Paced {
                inner: mind,
                delay,
                crash: crash_during == Some(step),
            };
            let (outcome, answer) = runner.model_step(
                step,
                &mind,
                "summarize the prices",
                &summary_request(&prices),
            )?;
            let cost = match answer.cost_usd {
                Some(c) => format!("${c:.4}"),
                None => "cost unknown".into(),
            };
            let tokens = answer.usage.input_tokens + answer.usage.output_tokens;
            report(
                step,
                mind.spec(),
                &outcome,
                &format!("{} ({tokens} tokens, {cost})", first_line(&answer.text)),
            );
            answer.text
        }
        None => {
            let outcome = runner.step(
                step,
                "demo/mind",
                Effect::Model,
                "summarize the prices",
                |ctx| {
                    act(ctx, delay, crash_during);
                    Ok(json!(summarize(&prices)))
                },
            )?;
            report(
                step,
                "demo/mind",
                &outcome,
                outcome.value().as_str().unwrap_or(""),
            );
            outcome.value().as_str().unwrap_or_default().to_owned()
        }
    };
    maybe_crash(step, options.crash_after);

    let step = 6;
    let report_path = workspace.join("report.md");
    let outcome = runner.step(
        step,
        "report.write",
        Effect::External,
        "write the weekly report",
        |ctx| {
            thread::sleep(delay);
            let result = write_report_once(ctx, &report_path, &summary)?;
            // Crash after the file is written but before the result is
            // recorded: the hardest case, where the effect already happened.
            crash_mid_step(
                ctx.step,
                crash_during,
                "after writing the report, before recording it",
            );
            Ok(result)
        },
    )?;
    let detail = if outcome.value()["already_written"] == json!(true) {
        format!(
            "{} (already written before the crash; not written again)",
            report_path.display()
        )
    } else {
        report_path.display().to_string()
    };
    report(step, "report.write", &outcome, &detail);
    maybe_crash(step, options.crash_after);

    println!(
        "\nAll 6 steps are recorded. Run it again: every step will be replayed, none executed."
    );
    if options.mind.is_some() {
        println!("Spent on models so far: ${:.4}.", runner.spent_usd());
    }
    Ok(())
}

/// Simulates the work of a step, and a crash in the middle of it if asked.
fn act(ctx: &StepContext, delay: Duration, crash_during: Option<u64>) {
    thread::sleep(delay);
    crash_mid_step(ctx.step, crash_during, "in the middle of it");
}

fn crash_mid_step(step: u64, crash_during: Option<u64>, when: &str) {
    if crash_during == Some(step) {
        crash(&format!("step {step}, {when}"));
    }
}

fn maybe_crash(step: u64, crash_after: Option<u64>) {
    if crash_after == Some(step) {
        crash(&format!("right after step {step}"));
    }
}

/// Ends the process abruptly, like a `kill -9` or a lost machine.
fn crash(when: &str) -> ! {
    println!("  !  simulated crash: {when}");
    println!("     The process now exits with code {CRASH_EXIT_CODE} on purpose.");
    println!("     If you used `cargo run`, cargo reports that as an error: that is expected.");
    println!("     Run the same command without --crash-* to resume.");
    std::process::exit(CRASH_EXIT_CODE);
}

fn report(step: u64, tool: &str, outcome: &Outcome, detail: &str) {
    let how = match outcome {
        Outcome::Replayed(_) => "replayed",
        Outcome::Resumed(_) => "resumed",
        Outcome::Executed(_) => "executed",
    };
    println!("  step {step}  {tool:<16} {how:<9} {detail}");
}

/// Wraps a real mind to pause before it is called, and to crash while
/// waiting for its answer when asked.
struct Paced<'a> {
    inner: &'a dyn Mind,
    delay: Duration,
    crash: bool,
}

impl Mind for Paced<'_> {
    fn spec(&self) -> &str {
        self.inner.spec()
    }

    fn complete(&self, request: &ModelRequest) -> Result<ModelResponse, MindError> {
        thread::sleep(self.delay);
        if self.crash {
            crash("step 5, while waiting for the model's answer");
        }
        self.inner.complete(request)
    }
}

/// The prompt for a real mind. It must not change between runs, or the
/// recorded answer would no longer match (a divergence).
fn summary_request(prices: &[Value]) -> ModelRequest {
    let lines: Vec<String> = prices
        .iter()
        .map(|p| {
            format!(
                "- {}: ${}",
                p["supplier"].as_str().unwrap_or("?"),
                p["price_usd"]
            )
        })
        .collect();
    ModelRequest {
        system: Some("You write short, plain business summaries.".into()),
        messages: vec![Message::user(format!(
            "Weekly prices for the same part from four suppliers:\n{}\n\nIn two sentences, say which supplier is cheapest and how much more the most expensive one costs.",
            lines.join("\n")
        ))],
        tools: Vec::new(),
        max_tokens: 200,
    }
}

fn first_line(text: &str) -> String {
    let line = text
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim();
    if line.chars().count() > 70 {
        format!("{}...", line.chars().take(70).collect::<String>())
    } else {
        line.to_owned()
    }
}

fn summarize(prices: &[Value]) -> String {
    let cheapest = prices
        .iter()
        .min_by_key(|p| p["price_usd"].as_u64().unwrap_or(u64::MAX))
        .and_then(|p| p["supplier"].as_str())
        .unwrap_or("none");
    format!("{} suppliers checked; cheapest is {cheapest}", prices.len())
}

/// Writes the report, unless a resumed step finds it was already written with
/// this step's idempotency key. This is how external tools avoid doing the
/// same thing twice.
fn write_report_once(ctx: &StepContext, path: &PathBuf, summary: &str) -> Result<Value, String> {
    let marker = format!("<!-- habitat:{} -->", ctx.idempotency_key);
    if ctx.resumed {
        if let Ok(existing) = fs::read_to_string(path) {
            if existing.contains(&marker) {
                return Ok(json!({ "path": path.display().to_string(), "already_written": true }));
            }
        }
    }
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let body = format!("# Weekly price report\n\n{summary}\n\n{marker}\n");
    fs::write(path, body).map_err(|e| e.to_string())?;
    Ok(json!({ "path": path.display().to_string(), "already_written": false }))
}
