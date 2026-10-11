//! `vibetrace inspect --json` (spec #214, ticket #215), through the real
//! binary: each agent carries the LLM calls its totals derive from.

use std::path::PathBuf;
use std::process::Command;

use serde_json::Value;

fn inspect_json(source: &str, relative: &str) -> Value {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures")
        .join(relative);
    let output = Command::new(env!("CARGO_BIN_EXE_vibetrace"))
        .args(["inspect", "--json", "--source", source])
        .arg(path)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn every_agent_carries_one_call_per_llm_call_it_counts() {
    for (source, relative) in [
        (
            "claude-code",
            "claude-code/projects/-Users-demo-code-demo-app/0f6c2a4e-1111-4c2b-9d3e-5a6b7c8d9e0f.jsonl",
        ),
        (
            "omp",
            "omp/sessions/-Users-demo-code-omp-app/2026-09-20T10-00-00-000Z_01a0d900-1a2b-7000-8000-0a0b0c0d0e0f.jsonl",
        ),
    ] {
        let session = inspect_json(source, relative);

        let agents = session["agents"].as_array().unwrap();
        assert!(!agents.is_empty(), "{source}");
        for agent in agents {
            let calls = agent["calls"].as_array().expect("calls");
            assert_eq!(
                calls.len() as u64,
                agent["llm_calls"].as_u64().unwrap(),
                "{source} {}",
                agent["id"]
            );
        }
    }
}

#[test]
fn an_omp_call_carries_its_model_usage_and_recorded_cost() {
    let session = inspect_json(
        "omp",
        "omp/sessions/-Users-demo-code-omp-app/2026-09-20T10-00-00-000Z_01a0d900-1a2b-7000-8000-0a0b0c0d0e0f.jsonl",
    );

    let first = &session["agents"][0]["calls"][0];

    assert_eq!(first["model"], "claude-opus-5-5");
    assert_eq!(first["provider"], "anthropic");
    assert_eq!(first["usage"]["output"], 80);
    assert_eq!(first["recorded_cost"]["total"], 0.000448);
}
