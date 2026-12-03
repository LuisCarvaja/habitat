//! A scripted demo agent that shows how the runner records and resumes steps.
//!
//! It uses no real model or network: prices and the summary are simulated.
//! Run it, kill it with `--crash-after` or `--crash-during`, then run it again
//! and watch it continue from where it stopped.

use habitat_runtime::{Effect, Outcome, RunError, Runner, StepContext};
use serde_json::{Value, json};
use std::fs;
use std::path::PathBuf;
use std::thread;
use std::time::Duration;

/// Options for the demo run.
pub struct DemoOptions {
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
pub fn run(runner: &mut Runner, options: &DemoOptions) -> Result<(), RunError> {
    let workspace = runner.history().dir().join("workspace");
    let delay = options.delay;
    let crash_during = options.crash_during;

    if let Some(step) = runner.last_committed_step() {
        println!("Resuming: steps 1 to {step} are already in the log.\n");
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
    let summary = outcome.value().as_str().unwrap_or_default().to_owned();
    maybe_crash(step, options.crash_after);

    let step = 6;
    let report_path = workspace.join("report.md");
    let outcome = runner.step(
        step,
        "report.write",
        Effect::External,
        "write the weekly report",
        |ctx| {
            act(ctx, delay, crash_during);
            write_report_once(ctx, &report_path, &summary)
        },
    )?;
    report(
        step,
        "report.write",
        &outcome,
        &report_path.display().to_string(),
    );
    maybe_crash(step, options.crash_after);

    println!(
        "\nAll 6 steps are recorded. Run it again: every step will be replayed, none executed."
    );
    Ok(())
}

/// Simulates the work of a step, and a crash in the middle of it if asked.
fn act(ctx: &StepContext, delay: Duration, crash_during: Option<u64>) {
    thread::sleep(delay);
    if crash_during == Some(ctx.step) {
        println!("  !  simulating a crash in the middle of step {}", ctx.step);
        std::process::exit(CRASH_EXIT_CODE);
    }
}

fn maybe_crash(step: u64, crash_after: Option<u64>) {
    if crash_after == Some(step) {
        println!("  !  simulating a crash right after step {step}");
        std::process::exit(CRASH_EXIT_CODE);
    }
}

fn report(step: u64, tool: &str, outcome: &Outcome, detail: &str) {
    let how = if outcome.was_replayed() {
        "replayed"
    } else {
        "executed"
    };
    println!("  step {step}  {tool:<13} {how:<9} {detail}");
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
