//! Trigger files (milestone 10, spec #387, ADR 0044): `check` and the pure
//! rules of the `trigger` module, on values.

use std::collections::HashSet;
use std::time::Duration;

use vibetrace_core::cron::parse;
use vibetrace_core::trigger::{
    CommandMode, Edge, EndStatus, MAX_VALUE_BYTES, TemplateFacts, Trigger, When, cap_value, check,
    closing_cycle, edge_of, parse_duration, sanitize_name, substitute,
};
use vibetrace_core::workflow::TemplateError;

/// A repository with a `feature-spec` template (input `idea`, steps `grill`
/// and `spec`), a `feature-impl` one (input `spec-issue`), a `no-inputs` one,
/// a `step-input` one (it asks a Step input) and a `broken` one (invalid).
fn templates() -> Vec<TemplateFacts> {
    vec![
        facts("feature-spec", &["idea"], &["grill", "spec"]),
        facts("feature-impl", &["spec-issue"], &["implement"]),
        facts("no-inputs", &[], &["only"]),
        facts("rebase", &["pr", "branch", "base"], &["rebase"]),
        TemplateFacts {
            uses_step_input: true,
            ..facts("step-input", &[], &["only"])
        },
        TemplateFacts::invalid("broken"),
    ]
}

/// The skills the repository has.
fn skills() -> HashSet<String> {
    ["tdd", "grilling"].map(String::from).into_iter().collect()
}

fn facts(name: &str, inputs: &[&str], steps: &[&str]) -> TemplateFacts {
    TemplateFacts {
        name: name.to_string(),
        valid: true,
        inputs: inputs.iter().map(|id| id.to_string()).collect(),
        steps: steps.iter().map(|id| id.to_string()).collect(),
        uses_step_input: false,
    }
}

/// A valid trigger text: `feature-spec` ends, `feature-impl` starts. `extra`
/// is appended after the `template` line.
fn trigger_text(when_template: &str, template: &str, rest: &str) -> String {
    format!(
        "version: 1\nwhen:\n  workflow_end:\n    template: {when_template}\ntemplate: {template}\n{rest}"
    )
}

fn valid(text: &str) -> Trigger {
    check("t", text, &templates(), &[], &skills())
        .unwrap_or_else(|errors| panic!("{}", render(&errors).join("\n")))
}

fn errors_of(text: &str) -> Vec<String> {
    render(&check("t", text, &templates(), &[], &skills()).unwrap_err())
}

fn render(errors: &[TemplateError]) -> Vec<String> {
    errors
        .iter()
        .map(|error| match error.line {
            Some(line) => format!("line {line}: {}", error.message),
            None => error.message.clone(),
        })
        .collect()
}

#[test]
fn a_trigger_gives_its_template_inputs_and_name() {
    let trigger = valid(&trigger_text(
        "feature-spec",
        "feature-impl",
        "name: \"impl {{workflow-name}}\"\ninputs:\n  spec-issue: \"{{deliverable-spec}}\"\n",
    ));

    assert_eq!(trigger.kind(), "workflow_end");
    assert_eq!(trigger.template, "feature-impl");
    assert_eq!(trigger.name.as_deref(), Some("impl {{workflow-name}}"));
    assert_eq!(
        trigger.inputs,
        [("spec-issue".to_string(), "{{deliverable-spec}}".to_string())]
    );
}

#[test]
fn a_template_that_takes_no_input_takes_an_empty_inputs_or_none() {
    valid(&trigger_text("feature-spec", "no-inputs", "inputs: {}\n"));
    valid(&trigger_text("feature-spec", "no-inputs", ""));
}

#[test]
fn an_unknown_or_invalid_template_is_refused_on_its_line() {
    assert_eq!(
        errors_of(&trigger_text("feature-spec", "ghost", "")),
        ["line 5: template \"ghost\" is not a template of this repository"]
    );
    assert_eq!(
        errors_of(&trigger_text("feature-spec", "broken", "")),
        ["line 5: template \"broken\" is invalid, fix its errors first"]
    );
}

#[test]
fn a_watched_template_must_exist_and_be_valid_too() {
    assert_eq!(
        errors_of(&trigger_text("ghost", "no-inputs", "")),
        ["line 4: workflow_end: template \"ghost\" is not a template of this repository"]
    );
    assert_eq!(
        errors_of(&trigger_text("broken", "no-inputs", "")),
        ["line 4: workflow_end: template \"broken\" is invalid, fix its errors first"]
    );
}

#[test]
fn a_template_that_asks_a_step_input_cannot_be_launched() {
    assert_eq!(
        errors_of(&trigger_text("feature-spec", "step-input", "")),
        [
            "line 5: template \"step-input\" asks a Step input, which a trigger cannot give: declare Workflow inputs instead"
        ]
    );
}

#[test]
fn every_input_must_be_given_and_none_may_be_unknown() {
    assert_eq!(
        errors_of(&trigger_text("feature-spec", "feature-impl", "")),
        ["line 5: missing input \"spec-issue\", template \"feature-impl\" asks for it"]
    );
    assert_eq!(
        errors_of(&trigger_text(
            "feature-spec",
            "feature-impl",
            "inputs:\n  spec-issue: \"1\"\n  extra: x\n"
        )),
        ["line 8: unknown input \"extra\", template \"feature-impl\" declares spec-issue"]
    );
    assert_eq!(
        errors_of(&trigger_text(
            "feature-spec",
            "no-inputs",
            "inputs:\n  extra: x\n"
        )),
        ["line 7: unknown input \"extra\", template \"no-inputs\" declares no input"]
    );
}

#[test]
fn an_input_that_is_not_a_string_is_refused() {
    assert_eq!(
        errors_of(&trigger_text(
            "feature-spec",
            "feature-impl",
            "inputs:\n  spec-issue: 42\n"
        )),
        [
            "line 7: input \"spec-issue\" must be a string, found the number 42 (quote it to use it as text)"
        ]
    );
}

#[test]
fn the_markers_of_the_kind_and_the_occurrence_are_known_in_the_name_and_the_inputs() {
    valid(&trigger_text(
        "feature-spec",
        "feature-impl",
        "name: \"{{key}} {{subject}} {{workflow-id}} {{workflow-name}} {{workflow-status}}\"\ninputs:\n  spec-issue: \"{{ deliverable-grill }}/{{deliverable-spec}}\"\n",
    ));
}

#[test]
fn a_marker_naming_no_value_is_refused_once_per_name_on_its_line() {
    assert_eq!(
        errors_of(&trigger_text(
            "feature-spec",
            "feature-impl",
            "name: \"{{nope}} and {{nope}}\"\ninputs:\n  spec-issue: \"{{scheduled-at}}\"\n"
        )),
        [
            "line 6: \"name\" uses {{nope}}, which names no value of the workflow_end kind",
            "line 8: input \"spec-issue\" uses {{scheduled-at}}, which names no value of the workflow_end kind",
        ]
    );
}

#[test]
fn a_deliverable_marker_must_name_a_step_of_the_watched_template() {
    assert_eq!(
        errors_of(&trigger_text(
            "feature-spec",
            "feature-impl",
            "inputs:\n  spec-issue: \"{{deliverable-ghost}}\"\n"
        )),
        [
            "line 7: input \"spec-issue\" uses {{deliverable-ghost}}, but template \"feature-spec\" has no step \"ghost\""
        ]
    );
}

#[test]
fn text_that_only_looks_like_a_marker_is_plain_text() {
    valid(&trigger_text(
        "feature-spec",
        "feature-impl",
        "inputs:\n  spec-issue: \"{{ Nope }} {{a b}} {x}\"\n",
    ));
}

fn statuses_of(trigger: &Trigger) -> Vec<EndStatus> {
    match &trigger.when {
        When::WorkflowEnd { statuses, .. } => statuses.clone(),
        other => panic!("not a workflow_end trigger: {other:?}"),
    }
}

/// A trigger whose `when` is `when` (indented under `when:`), launching
/// `no-inputs`.
fn with_when(when: &str) -> String {
    let when: String = when.lines().map(|line| format!("  {line}\n")).collect();
    format!("version: 1\nwhen:\n{when}template: no-inputs\n")
}

#[test]
fn the_status_is_done_by_default_and_done_and_failed_are_allowed() {
    let default = valid(&trigger_text("feature-spec", "no-inputs", ""));
    assert_eq!(statuses_of(&default), [EndStatus::Done]);

    let both = valid(&with_when(
        "workflow_end:\n  template: feature-spec\n  status: [failed, done]",
    ));
    assert_eq!(statuses_of(&both), [EndStatus::Failed, EndStatus::Done]);
}

#[test]
fn a_bad_status_list_is_refused_on_its_line() {
    let cases = [
        (
            "status: []",
            "line 5: workflow_end: \"status\" must not be empty",
        ),
        (
            "status: [done, done]",
            "line 5: workflow_end: status \"done\" is listed twice",
        ),
        (
            "status: [cancelled]",
            "line 5: workflow_end: status \"cancelled\" is refused, a cancelled Workflow never triggers",
        ),
        (
            "status: [running]",
            "line 5: workflow_end: unknown status \"running\", expected done or failed",
        ),
        (
            "status: done",
            "line 5: workflow_end: \"status\" must be a list, found the string \"done\"",
        ),
        (
            "status: [7]",
            "line 5: workflow_end: \"status\" must hold strings, found the number 7 (quote it to use it as text)",
        ),
    ];
    for (status, expected) in cases {
        let text = with_when(&format!(
            "workflow_end:\n  template: feature-spec\n  {status}"
        ));
        assert_eq!(errors_of(&text), [expected], "{status}");
    }
}

#[test]
fn an_unknown_key_is_refused_at_the_top_level_and_in_the_kind() {
    let text = "version: 1\nschedule: nightly\nwhen:\n  workflow_end:\n    template: feature-spec\n    every: 1h\ntemplate: no-inputs\n";
    assert_eq!(
        errors_of(text),
        [
            "line 2: unknown key \"schedule\" at the top level, expected version, description, when, template, name, inputs",
            "line 6: workflow_end: unknown key \"every\", expected template, status",
        ]
    );
}

#[test]
fn a_key_spelled_on_is_the_string_on_never_a_boolean() {
    let text = "version: 1\non: push\nwhen:\n  workflow_end:\n    template: feature-spec\ntemplate: no-inputs\n";
    assert_eq!(
        errors_of(text),
        [
            "line 2: unknown key \"on\" at the top level, expected version, description, when, template, name, inputs"
        ]
    );
}

#[test]
fn the_version_and_the_required_keys_are_checked() {
    assert_eq!(
        errors_of("version: 2\nwhen: {}\n"),
        ["line 1: unsupported version: found the number 2, only version 1 is supported"]
    );
    assert_eq!(
        errors_of("description: x\n"),
        [
            "missing required key \"version\"",
            "missing required key \"when\"",
            "missing required key \"template\"",
        ]
    );
}

#[test]
fn when_names_exactly_one_kind() {
    assert_eq!(
        errors_of(&with_when("{}")),
        ["line 2: \"when\" names no kind, available kinds: cron, workflow_end, command, agent"]
    );
    assert_eq!(
        errors_of(&with_when(
            "workflow_end:\n  template: feature-spec\ncommand:\n  run: [true]"
        )),
        ["line 2: \"when\" names 2 kinds (workflow_end, command), name exactly one"]
    );
    assert_eq!(
        errors_of("version: 1\nwhen: workflow_end\ntemplate: no-inputs\n"),
        ["line 2: \"when\" must be a mapping naming one kind, found the string \"workflow_end\""]
    );
}

#[test]
fn an_unknown_kind_is_refused_with_the_available_kinds() {
    assert_eq!(
        errors_of(&with_when("webhook: x")),
        ["line 3: unknown kind \"webhook\", available kinds: cron, workflow_end, command, agent"]
    );
}

fn edge(trigger: &str, watched: &str, launched: &str) -> Edge {
    Edge {
        trigger: trigger.to_string(),
        watched: watched.to_string(),
        launched: launched.to_string(),
    }
}

#[test]
fn a_trigger_is_an_edge_from_its_watched_template_to_its_launched_one() {
    let text = trigger_text("feature-spec", "feature-impl", "");

    assert_eq!(
        edge_of("spec-to-impl", &text),
        Some(edge("spec-to-impl", "feature-spec", "feature-impl"))
    );
    assert_eq!(edge_of("t", &with_when("command:\n  run: [true]")), None);
    assert_eq!(edge_of("t", "not: [a trigger"), None);
}

#[test]
fn an_edge_closing_a_cycle_is_named_with_the_cycle() {
    let edges = [
        edge("a", "x", "y"),
        edge("b", "y", "z"),
        edge("c", "z", "x"),
    ];

    assert_eq!(closing_cycle(&edges, "a"), None);
    assert_eq!(closing_cycle(&edges, "b"), None);
    assert_eq!(
        closing_cycle(&edges, "c"),
        Some(vec![
            "z".to_string(),
            "x".to_string(),
            "y".to_string(),
            "z".to_string()
        ])
    );
}

#[test]
fn a_trigger_that_launches_what_it_watches_is_a_cycle_by_itself() {
    let edges = [edge("a", "x", "x")];

    assert_eq!(
        closing_cycle(&edges, "a"),
        Some(vec!["x".to_string(), "x".to_string()])
    );
}

#[test]
fn triggers_are_added_in_file_name_order_so_the_last_name_closes_the_cycle() {
    // Given in any order, `a` comes first: `b` is the one that closes it.
    let edges = [edge("b", "y", "x"), edge("a", "x", "y")];

    assert_eq!(closing_cycle(&edges, "a"), None);
    assert!(closing_cycle(&edges, "b").is_some());
}

#[test]
fn an_edge_that_closed_a_cycle_does_not_make_the_triggers_after_it_cyclic() {
    // `b` closes x -> y -> x; `c` (y -> z) is only cyclic if `b` counted.
    let edges = [
        edge("a", "x", "y"),
        edge("b", "y", "x"),
        edge("c", "y", "z"),
    ];

    assert!(closing_cycle(&edges, "b").is_some());
    assert_eq!(closing_cycle(&edges, "c"), None);
}

#[test]
fn the_cycle_is_an_error_on_the_workflow_end_line_of_the_trigger_that_closes_it() {
    let edges = [edge("a-first", "feature-spec", "feature-impl")];
    // `feature-impl` ends, `feature-spec` starts: `t` sorts after `a-first`.
    let text = trigger_text("feature-impl", "feature-spec", "inputs:\n  idea: x\n");

    let errors = render(&check("t", &text, &templates(), &edges, &skills()).unwrap_err());

    assert_eq!(
        errors,
        [
            "line 3: workflow_end closes a cycle of triggers: feature-impl -> feature-spec -> feature-impl"
        ]
    );
}

#[test]
fn a_trigger_launching_the_template_it_watches_is_refused_on_its_workflow_end_line() {
    let text = trigger_text("feature-impl", "feature-impl", "inputs:\n  spec-issue: x\n");

    assert_eq!(
        errors_of(&text),
        ["line 3: workflow_end closes a cycle of triggers: feature-impl -> feature-impl"]
    );
}

#[test]
fn the_edge_of_the_checked_text_replaces_the_one_given_for_the_same_trigger() {
    // The repository holds an older `t` that watched the other way round.
    let edges = [
        edge("a-first", "feature-spec", "feature-impl"),
        edge("t", "feature-spec", "feature-impl"),
    ];
    let text = trigger_text("feature-spec", "no-inputs", "");

    assert!(check("t", &text, &templates(), &edges, &skills()).is_ok());
}

#[test]
fn a_name_loses_its_control_characters_and_is_cut_to_100_characters() {
    assert_eq!(sanitize_name("  impl\nspec\t7\u{7}  "), "impl spec 7 ");
    let long = "é".repeat(130);
    assert_eq!(sanitize_name(&long), "é".repeat(100));
    assert_eq!(sanitize_name("   "), "");
}

#[test]
fn a_value_past_64_kib_is_cut_on_a_character_boundary_and_marked() {
    assert_eq!(cap_value("short"), "short");
    let exact = "a".repeat(MAX_VALUE_BYTES);
    assert_eq!(cap_value(&exact), exact);

    // 'é' is two bytes: the cut must not split the last one.
    let long = "é".repeat(MAX_VALUE_BYTES);
    let capped = cap_value(&long);
    assert!(
        capped.ends_with("… [truncated]"),
        "{}",
        &capped[capped.len() - 20..]
    );
    let kept = capped.strip_suffix("… [truncated]").unwrap();
    assert_eq!(kept.len(), MAX_VALUE_BYTES);
    assert!(kept.chars().all(|c| c == 'é'));
}

fn values(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .collect()
}

#[test]
fn markers_are_replaced_in_one_pass_and_an_inserted_text_is_never_read_again() {
    let values = values(&[("key", "{{subject}}"), ("subject", "pr-7")]);

    assert_eq!(
        substitute("{{key}} / {{ subject }} / {{other}} / {{Key}}", &values),
        "{{subject}} / pr-7 / {{other}} / {{Key}}"
    );
}

#[test]
fn a_substituted_value_is_capped() {
    let values = values(&[("key", &"x".repeat(MAX_VALUE_BYTES + 1))]);

    let text = substitute("[{{key}}]", &values);

    assert_eq!(
        text,
        format!("[{}… [truncated]]", "x".repeat(MAX_VALUE_BYTES))
    );
}

#[test]
fn a_duration_is_a_positive_integer_and_one_unit() {
    assert_eq!(parse_duration("90s"), Ok(Duration::from_secs(90)));
    assert_eq!(parse_duration("30m"), Ok(Duration::from_secs(1800)));
    assert_eq!(parse_duration("2h"), Ok(Duration::from_secs(7200)));
    for bad in [
        "", "m", "0s", "-5m", "1.5h", "10", "10d", "1h30m", " 5m", "5 m", "+5m",
    ] {
        let message = parse_duration(bad).unwrap_err();
        assert!(
            message.starts_with(&format!("malformed duration {bad:?}")),
            "{bad}: {message}"
        );
    }
    assert!(parse_duration("99999999999999999999s").is_err());
}

#[test]
fn an_unsupported_version_is_the_only_error_even_for_a_trigger_that_would_close_a_cycle() {
    let text =
        "version: 2\nwhen:\n  workflow_end:\n    template: feature-impl\ntemplate: feature-impl\n";

    assert_eq!(
        render(&check("t", text, &templates(), &[], &skills()).unwrap_err()),
        ["line 1: unsupported version: found the number 2, only version 1 is supported"]
    );
}

/// A trigger whose `when` holds the cron expression `expression` (YAML text,
/// quoted by the caller when needed), launching `no-inputs`.
fn cron_text(expression: &str, rest: &str) -> String {
    format!("version: 1\nwhen:\n  cron: {expression}\ntemplate: no-inputs\n{rest}")
}

#[test]
fn a_cron_trigger_holds_its_expression_and_may_use_the_scheduled_time() {
    let trigger = valid(&cron_text(
        "\"0 3 * * 1-5\"",
        "name: \"nightly {{scheduled-at}} {{key}}\"\n",
    ));

    assert_eq!(trigger.kind(), "cron");
    assert_eq!(
        trigger.name.as_deref(),
        Some("nightly {{scheduled-at}} {{key}}")
    );
    let When::Cron { expression, rule } = &trigger.when else {
        panic!("not a cron trigger: {:?}", trigger.when);
    };
    assert_eq!(expression, "0 3 * * 1-5");
    assert_eq!(rule, &parse("0 3 * * 1-5").unwrap());
}

#[test]
fn a_cron_trigger_gives_the_scheduled_time_to_the_inputs_of_its_template() {
    let text = "version: 1\nwhen:\n  cron: \"0 3 * * *\"\ntemplate: feature-impl\ninputs:\n  spec-issue: \"night of {{scheduled-at}}\"\n";

    assert_eq!(valid(text).inputs.len(), 1);
}

#[test]
fn an_invalid_cron_expression_is_reported_on_its_cron_line() {
    let cases = [
        (
            "\"@daily\"",
            "line 3: cron: macros such as \"@daily\" are not supported, write the five fields",
        ),
        (
            "\"0 0 * * MON\"",
            "line 3: cron: day of the week: names such as \"MON\" are not supported, use numbers",
        ),
        (
            "\"60 * * * *\"",
            "line 3: cron: minute: 60 is out of range, expected 0-59",
        ),
        (
            "\"* * * *\"",
            "line 3: cron: expected 5 fields (minute hour day-of-month month day-of-week), found 4",
        ),
        (
            "\"0 0 31 2 *\"",
            "line 3: cron: never due: no month of \"2\" has the day \"31\"",
        ),
    ];
    for (expression, expected) in cases {
        assert_eq!(
            errors_of(&cron_text(expression, "")),
            [expected],
            "{expression}"
        );
    }
}

#[test]
fn a_cron_value_that_is_not_a_string_is_refused() {
    assert_eq!(
        errors_of(&cron_text("5", "")),
        ["line 3: cron: must be a string, found the number 5 (quote it to use it as text)"]
    );
    assert_eq!(
        errors_of(&with_when("cron:\n  every: 1h")),
        ["line 3: cron: must be a string, found a mapping"]
    );
}

#[test]
fn a_cron_trigger_has_only_the_values_of_the_occurrence_and_the_scheduled_time() {
    assert_eq!(
        errors_of(&cron_text(
            "\"0 3 * * *\"",
            "name: \"{{workflow-id}} {{deliverable-spec}}\"\n"
        )),
        [
            "line 5: \"name\" uses {{workflow-id}}, which names no value of the cron kind",
            "line 5: \"name\" uses {{deliverable-spec}}, which names no value of the cron kind",
        ]
    );
}

#[test]
fn a_cron_trigger_adds_no_edge_to_the_cycle_rule() {
    assert_eq!(edge_of("t", &cron_text("\"0 3 * * *\"", "")), None);
}

// --- The command kind, edge mode (ticket #400, ADR 0045).

#[test]
fn a_command_trigger_in_edge_mode_may_use_the_stdout_and_the_exit_code() {
    let trigger = valid(&format!(
        "{}name: \"red {{{{exit-code}}}} {{{{key}}}}\"\n",
        with_when("command:\n  run: [./scripts/check.sh, --fast]\n  every: 5m\n  on: failure")
    ));

    assert_eq!(trigger.kind(), "command");
    assert_eq!(trigger.template, "no-inputs");
    assert_eq!(trigger.name.as_deref(), Some("red {{exit-code}} {{key}}"));
    valid(&with_when(
        "command:\n  run: [cargo, test]\n  every: 1m\n  timeout: 10m\n  mode: edge\n  on: success",
    ));
    valid(&format!(
        "{}inputs:\n  spec-issue: \"{{{{stdout}}}}\"\n",
        "version: 1\nwhen:\n  command:\n    run: [x]\n    every: 2h\n    timeout: 1s\n    on: failure\ntemplate: feature-impl\n"
    ));
}

#[test]
fn a_command_trigger_has_only_the_values_of_the_occurrence_the_stdout_and_the_exit_code() {
    let text = format!(
        "{}name: \"{{{{scheduled-at}}}} {{{{workflow-id}}}}\"\n",
        with_when("command:\n  run: [x]\n  every: 5m\n  on: failure")
    );

    assert_eq!(
        errors_of(&text),
        [
            "line 8: \"name\" uses {{scheduled-at}}, which names no value of the command kind",
            "line 8: \"name\" uses {{workflow-id}}, which names no value of the command kind",
        ]
    );
}

#[test]
fn a_command_trigger_adds_no_edge_to_the_cycle_rule() {
    assert_eq!(
        edge_of(
            "t",
            &with_when("command:\n  run: [x]\n  every: 5m\n  on: failure")
        ),
        None
    );
}

#[test]
fn a_bad_command_is_refused_on_its_line() {
    let cases = [
        (
            "command:\n  every: 5m\n  on: failure",
            "line 3: command: missing required key \"run\"",
        ),
        (
            "command:\n  run: ./check.sh\n  every: 5m\n  on: failure",
            "line 4: command: \"run\" must be a list [program, arg...], found the string \"./check.sh\"",
        ),
        (
            "command:\n  run: []\n  every: 5m\n  on: failure",
            "line 4: command: \"run\" must name a program",
        ),
        (
            "command:\n  run: [\"\"]\n  every: 5m\n  on: failure",
            "line 4: command: the program of \"run\" must not be empty",
        ),
        (
            "command:\n  run: [x, true]\n  every: 5m\n  on: failure",
            "line 4: command: \"run\" must hold strings, found true",
        ),
        (
            "command:\n  run: [x]\n  every: soon\n  on: failure",
            "line 5: command: every: malformed duration \"soon\", use a positive integer and one unit s, m or h (90s, 30m, 2h)",
        ),
        (
            "command:\n  run: [x]\n  every: 30s\n  on: failure",
            "line 5: command: every: 30s is under the minimum of 1m",
        ),
        (
            "command:\n  run: [x]\n  every: 30\n  on: failure",
            "line 5: command: \"every\" must be a string like 30m, found the number 30 (quote it to use it as text)",
        ),
        (
            "command:\n  run: [x]\n  every: 5m\n  timeout: 11m\n  on: failure",
            "line 6: command: timeout: 11m is over the maximum of 10m",
        ),
        (
            "command:\n  run: [x]\n  every: 5m\n  timeout: 0s\n  on: failure",
            "line 6: command: timeout: malformed duration \"0s\", use a positive integer and one unit s, m or h (90s, 30m, 2h)",
        ),
        (
            "command:\n  run: [x]\n  every: 5m",
            "line 3: command: edge mode needs \"on\": failure or success",
        ),
        (
            "command:\n  run: [x]\n  every: 5m\n  on: maybe",
            "line 6: command: unknown \"on\" value \"maybe\", expected failure or success",
        ),
        (
            "command:\n  run: [x]\n  every: 5m\n  mode: level\n  on: failure",
            "line 6: command: unknown mode \"level\", available modes: edge, structured",
        ),
        (
            "command:\n  run: [x]\n  every: 5m\n  on: failure\n  retries: 3",
            "line 7: command: unknown key \"retries\", expected run, every, timeout, mode, on",
        ),
        (
            "command: x",
            "line 3: \"command\" must be a mapping with the keys run, every, timeout, mode, on, found the string \"x\"",
        ),
    ];
    for (when, expected) in cases {
        assert_eq!(errors_of(&with_when(when)), [expected], "{when}");
    }
}

mod peek {
    use vibetrace_core::trigger::{TriggerKind, peek};

    #[test]
    fn a_trigger_gives_its_description_kind_and_template_even_when_it_has_errors() {
        let found = peek(
            "version: 1\ndescription: Nightly\nwhen:\n  cron: \"nonsense\"\ntemplate: deps\nbogus: 1\n",
        );

        assert_eq!(found.description.as_deref(), Some("Nightly"));
        assert_eq!(found.kind, Some(TriggerKind::Cron));
        assert_eq!(found.template.as_deref(), Some("deps"));
    }

    #[test]
    fn a_kind_not_available_yet_is_still_the_kind_it_names() {
        let found = peek("version: 1\nwhen:\n  command:\n    run: [x]\ntemplate: deps\n");

        assert_eq!(found.kind, Some(TriggerKind::Command));
    }

    #[test]
    fn no_kind_or_several_or_an_unknown_one_gives_none() {
        for when in [
            "when: {}\n",
            "when:\n  cron: \"* * * * *\"\n  workflow_end: {template: a}\n",
            "when:\n  webhook: {}\n",
            "when: cron\n",
        ] {
            let found = peek(&format!("version: 1\n{when}template: deps\n"));

            assert_eq!(found.kind, None, "{when}");
            assert_eq!(found.template.as_deref(), Some("deps"), "{when}");
        }
    }

    #[test]
    fn text_that_is_not_a_mapping_gives_nothing() {
        for text in ["", "- a\n- b\n", "just text", "key: [unclosed"] {
            let found = peek(text);

            assert_eq!(
                (found.description, found.kind, found.template),
                (None, None, None),
                "{text:?}"
            );
        }
    }

    #[test]
    fn a_template_that_is_not_text_gives_none() {
        let found = peek("version: 1\nwhen:\n  cron: \"* * * * *\"\ntemplate: [a, b]\n");

        assert_eq!(found.template, None);
    }
}

mod kind {
    use vibetrace_core::trigger::TriggerKind;

    #[test]
    fn the_kinds_are_named_as_the_file_spells_them_and_serialize_in_snake_case() {
        assert_eq!(TriggerKind::parse("cron"), Some(TriggerKind::Cron));
        assert_eq!(
            TriggerKind::parse("workflow_end"),
            Some(TriggerKind::WorkflowEnd)
        );
        assert_eq!(TriggerKind::parse("command"), Some(TriggerKind::Command));
        assert_eq!(TriggerKind::parse("agent"), Some(TriggerKind::Agent));
        assert_eq!(TriggerKind::parse("webhook"), None);
        for kind in [
            TriggerKind::Cron,
            TriggerKind::WorkflowEnd,
            TriggerKind::Command,
            TriggerKind::Agent,
        ] {
            assert_eq!(TriggerKind::parse(kind.name()), Some(kind));
        }
        assert_eq!(TriggerKind::WorkflowEnd.name(), "workflow_end");
        assert_eq!(
            serde_json::to_string(&TriggerKind::WorkflowEnd).unwrap(),
            "\"workflow_end\""
        );
    }
}

// --- Workflow-end Occurrences and what a trigger launches (ticket #394).

use chrono::{DateTime, TimeZone, Utc};
use vibetrace_core::firing::Occurrence;
use vibetrace_core::trigger::{EndedWorkflow, launch_texts, workflow_end_occurrence};

fn at(text: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(text)
        .unwrap()
        .with_timezone(&Utc)
}

fn ended(template: &str, status: EndStatus, end: &str) -> EndedWorkflow {
    EndedWorkflow {
        id: 12,
        name: "first spec".to_string(),
        template: template.to_string(),
        status,
        ended_at: at(end),
        deliverables: vec![
            ("grill".to_string(), "questions".to_string()),
            ("spec".to_string(), "issue-42".to_string()),
        ],
    }
}

#[test]
fn a_watched_workflow_that_ends_in_a_listed_status_after_the_arming_is_an_occurrence() {
    let found = workflow_end_occurrence(
        "feature-spec",
        &[EndStatus::Done],
        at("2026-03-01T10:00:00Z"),
        &ended("feature-spec", EndStatus::Done, "2026-03-01T10:05:00Z"),
    )
    .unwrap();

    assert_eq!(found.key, "12");
    assert_eq!(found.subject.as_deref(), Some("12"));
    let values: Vec<(&str, &str)> = found
        .values
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    assert_eq!(
        values,
        [
            ("deliverable-grill", "questions"),
            ("deliverable-spec", "issue-42"),
            ("workflow-id", "12"),
            ("workflow-name", "first spec"),
            ("workflow-status", "done"),
        ]
    );
}

#[test]
fn a_workflow_of_another_template_a_status_not_listed_or_an_end_before_the_arming_is_none() {
    let armed = at("2026-03-01T10:00:00Z");
    let after = "2026-03-01T10:05:00Z";

    let other_template = ended("feature-impl", EndStatus::Done, after);
    let not_listed = ended("feature-spec", EndStatus::Failed, after);
    let before = ended("feature-spec", EndStatus::Done, "2026-03-01T09:59:59Z");
    let same_instant = ended("feature-spec", EndStatus::Done, "2026-03-01T10:00:00Z");

    for workflow in [other_template, not_listed, before, same_instant] {
        assert_eq!(
            workflow_end_occurrence("feature-spec", &[EndStatus::Done], armed, &workflow),
            None,
            "{workflow:?}"
        );
    }
}

#[test]
fn a_failed_end_is_an_occurrence_when_failed_is_listed() {
    let found = workflow_end_occurrence(
        "feature-spec",
        &[EndStatus::Failed, EndStatus::Done],
        at("2026-03-01T10:00:00Z"),
        &ended("feature-spec", EndStatus::Failed, "2026-03-01T10:05:00Z"),
    )
    .unwrap();

    assert_eq!(found.values["workflow-status"], "failed");
}

use vibetrace_core::trigger::{CheckResult, workflow_end_check};

#[test]
fn the_end_of_a_watched_workflow_after_the_arming_is_a_check_that_found_one_when_its_status_is_listed()
 {
    let check = workflow_end_check(
        "feature-spec",
        &[EndStatus::Done],
        at("2026-03-01T10:00:00Z"),
        &ended("feature-spec", EndStatus::Done, "2026-03-01T10:05:00Z"),
    );

    assert_eq!(check, Some(CheckResult::Found { occurrences: 1 }));
}

#[test]
fn the_end_of_a_watched_workflow_with_a_status_not_listed_is_a_check_that_found_nothing() {
    let check = workflow_end_check(
        "feature-spec",
        &[EndStatus::Done],
        at("2026-03-01T10:00:00Z"),
        &ended("feature-spec", EndStatus::Failed, "2026-03-01T10:05:00Z"),
    );

    assert_eq!(check, Some(CheckResult::Found { occurrences: 0 }));
}

#[test]
fn the_end_of_another_template_or_at_or_before_the_arming_is_not_a_check() {
    let armed = at("2026-03-01T10:00:00Z");

    let other_template = ended("feature-impl", EndStatus::Done, "2026-03-01T10:05:00Z");
    let before = ended("feature-spec", EndStatus::Done, "2026-03-01T09:59:59Z");
    let same_instant = ended("feature-spec", EndStatus::Failed, "2026-03-01T10:00:00Z");

    for workflow in [other_template, before, same_instant] {
        assert_eq!(
            workflow_end_check("feature-spec", &[EndStatus::Done], armed, &workflow),
            None,
            "{workflow:?}"
        );
    }
}

fn occurrence_of(subject: Option<&str>, values: &[(&str, &str)]) -> Occurrence {
    Occurrence {
        key: "12".to_string(),
        subject: subject.map(str::to_string),
        values: values
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect(),
    }
}

#[test]
fn the_name_and_the_inputs_have_their_markers_filled_from_the_occurrence() {
    let trigger = valid(&trigger_text(
        "feature-spec",
        "feature-impl",
        "name: \"impl {{workflow-name}} #{{key}}\"\ninputs:\n  spec-issue: \"{{deliverable-spec}} for {{subject}}\"\n",
    ));
    let found = occurrence_of(
        Some("12"),
        &[
            ("workflow-name", "first spec"),
            ("deliverable-spec", "issue-42"),
        ],
    );

    let texts = launch_texts(&trigger, &found);

    assert_eq!(texts.name.as_deref(), Some("impl first spec #12"));
    assert_eq!(
        texts.inputs.into_iter().collect::<Vec<_>>(),
        [("spec-issue".to_string(), "issue-42 for 12".to_string())]
    );
}

#[test]
fn a_name_is_cleaned_and_cut_never_refused_and_a_missing_or_blank_name_is_none() {
    let named = |name: &str| {
        valid(&trigger_text(
            "feature-spec",
            "no-inputs",
            &format!("name: \"{name}\"\n"),
        ))
    };
    let found = occurrence_of(None, &[("workflow-name", "two\nlines\u{7}")]);

    let cleaned = launch_texts(&named("run {{workflow-name}}"), &found)
        .name
        .unwrap();
    let blank = launch_texts(&named("   "), &found).name;
    let absent = launch_texts(
        &valid(&trigger_text("feature-spec", "no-inputs", "")),
        &found,
    )
    .name;
    let long = launch_texts(&named(&"é".repeat(150)), &found).name.unwrap();

    assert_eq!(cleaned, "run two lines ");
    assert_eq!((blank, absent), (None, None));
    assert_eq!(long, "é".repeat(100));
}

#[test]
fn an_inserted_value_is_never_read_for_markers_again() {
    let trigger = valid(&trigger_text(
        "feature-spec",
        "feature-impl",
        "inputs:\n  spec-issue: \"{{deliverable-spec}}\"\n",
    ));
    let found = occurrence_of(None, &[("deliverable-spec", "{{key}} and {{subject}}")]);

    let texts = launch_texts(&trigger, &found);

    assert_eq!(texts.inputs["spec-issue"], "{{key}} and {{subject}}");
}

#[test]
fn the_subject_marker_is_empty_without_a_subject() {
    let trigger = valid(&trigger_text(
        "feature-spec",
        "feature-impl",
        "inputs:\n  spec-issue: \"[{{subject}}]\"\n",
    ));

    let texts = launch_texts(&trigger, &occurrence_of(None, &[]));

    assert_eq!(texts.inputs["spec-issue"], "[]");
}

// --- Cron Occurrences (ticket #396).

#[test]
fn a_cron_due_time_is_an_occurrence_keyed_by_its_rfc_3339_text_with_no_subject() {
    let due = chrono::FixedOffset::east_opt(2 * 3600)
        .unwrap()
        .with_ymd_and_hms(2026, 3, 14, 3, 0, 0)
        .unwrap();

    let found = vibetrace_core::trigger::cron_occurrence(&due);

    assert_eq!(found.key, "2026-03-14T03:00:00+02:00");
    assert_eq!(found.subject, None);
    let values: Vec<(&str, &str)> = found
        .values
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    assert_eq!(values, [("scheduled-at", "2026-03-14 03:00")]);
}

// --- Manual check of a cron trigger (spec #449).

#[test]
fn a_cron_manual_check_is_an_occurrence_keyed_manual_with_the_click_time_and_no_subject() {
    let clicked = chrono::FixedOffset::east_opt(2 * 3600)
        .unwrap()
        .with_ymd_and_hms(2026, 3, 14, 3, 0, 0)
        .unwrap();

    let found = vibetrace_core::trigger::cron_manual_occurrence(&clicked);

    assert_eq!(found.key, "manual:2026-03-14T03:00:00+02:00");
    assert_ne!(found.key, vibetrace_core::cron::due_key(&clicked));
    assert_eq!(found.subject, None);
    let values: Vec<(&str, &str)> = found
        .values
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    assert_eq!(values, [("scheduled-at", "2026-03-14 03:00")]);
}

// --- Command Occurrences in edge mode (ticket #400).

fn checked_at() -> chrono::DateTime<chrono::FixedOffset> {
    chrono::FixedOffset::east_opt(3600)
        .unwrap()
        .with_ymd_and_hms(2026, 11, 6, 10, 30, 0)
        .unwrap()
}

#[test]
fn an_edge_command_fires_on_the_transition_into_the_result_it_names() {
    use vibetrace_core::trigger::{EdgeOn, edge_occurrence};

    // Passing then failing is a transition into failure.
    let found = edge_occurrence(
        EdgeOn::Failure,
        Some(true),
        2,
        "boom\n",
        false,
        &checked_at(),
    )
    .unwrap();

    assert_eq!(found.key, "exit:2@2026-11-06T10:30:00+01:00");
    assert_eq!(found.subject, None);
    let values: Vec<(&str, &str)> = found
        .values
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    assert_eq!(values, [("exit-code", "2"), ("stdout", "boom\n")]);
    // Failing then passing is one into success.
    let found = edge_occurrence(EdgeOn::Success, Some(false), 0, "", false, &checked_at()).unwrap();
    assert_eq!(found.key, "exit:0@2026-11-06T10:30:00+01:00");
}

#[test]
fn a_cut_edge_stdout_ends_with_the_truncation_mark_once_substituted() {
    use vibetrace_core::trigger::{EdgeOn, MAX_VALUE_BYTES, edge_occurrence, substitute};

    let stdout = "x".repeat(MAX_VALUE_BYTES);
    let cut = edge_occurrence(EdgeOn::Failure, None, 1, &stdout, true, &checked_at()).unwrap();
    let whole = edge_occurrence(EdgeOn::Failure, None, 1, &stdout, false, &checked_at()).unwrap();
    let inserted = |found: &vibetrace_core::firing::Occurrence| {
        let values: Vec<(String, String)> = found.values.clone().into_iter().collect();
        substitute("{{stdout}}", &values)
    };

    let text = inserted(&cut);
    assert!(text.len() <= MAX_VALUE_BYTES, "{}", text.len());
    assert!(text.starts_with("xxx"));
    assert!(
        text.ends_with("x… [truncated]"),
        "{}",
        &text[text.len() - 30..]
    );
    assert_eq!(text.matches("[truncated]").count(), 1);
    assert_eq!(inserted(&whole), stdout);
}

#[test]
fn an_edge_command_fires_on_its_first_result_after_the_arming_when_it_matches() {
    use vibetrace_core::trigger::{EdgeOn, edge_occurrence};

    assert!(edge_occurrence(EdgeOn::Failure, None, 1, "", false, &checked_at()).is_some());
    assert!(edge_occurrence(EdgeOn::Success, None, 0, "", false, &checked_at()).is_some());
    assert_eq!(
        edge_occurrence(EdgeOn::Failure, None, 0, "", false, &checked_at()),
        None
    );
}

#[test]
fn an_edge_command_that_stays_in_the_result_it_names_or_goes_the_other_way_fires_nothing() {
    use vibetrace_core::trigger::{EdgeOn, edge_occurrence};

    assert_eq!(
        edge_occurrence(EdgeOn::Failure, Some(false), 1, "", false, &checked_at()),
        None
    );
    assert_eq!(
        edge_occurrence(EdgeOn::Failure, Some(false), 0, "", false, &checked_at()),
        None
    );
    assert_eq!(
        edge_occurrence(EdgeOn::Success, Some(true), 0, "", false, &checked_at()),
        None
    );
}

// --- The structured mode of a command (ticket #401, ADR 0045).

#[test]
fn a_structured_command_declares_its_values_and_may_use_them_as_markers() {
    let trigger = valid(&format!(
        "{}name: \"rebase {{{{subject}}}} {{{{pr-title}}}} {{{{key}}}}\"\n",
        with_when(
            "command:\n  run: [./scripts/behind.sh]\n  every: 15m\n  mode: structured\n  values: [pr-title, base]"
        )
    ));

    assert_eq!(trigger.kind(), "command");
    let When::Command { mode, .. } = &trigger.when else {
        panic!("a command");
    };
    assert_eq!(
        *mode,
        CommandMode::Structured {
            values: vec!["pr-title".to_string(), "base".to_string()]
        }
    );
    valid(&with_when(
        "command:\n  run: [x]\n  every: 1m\n  timeout: 10m\n  mode: structured\n  values: []",
    ));
    valid(&format!(
        "{}inputs:\n  spec-issue: \"{{{{pr}}}}\"\n",
        "version: 1\nwhen:\n  command:\n    run: [x]\n    every: 2h\n    mode: structured\n    values: [pr]\ntemplate: feature-impl\n"
    ));
}

#[test]
fn a_structured_command_has_its_declared_values_and_not_the_stdout_or_the_exit_code() {
    let text = format!(
        "{}name: \"{{{{stdout}}}} {{{{exit-code}}}} {{{{other}}}}\"\n",
        with_when("command:\n  run: [x]\n  every: 5m\n  mode: structured\n  values: [pr]")
    );

    assert_eq!(
        errors_of(&text),
        [
            "line 9: \"name\" uses {{stdout}}, which names no value of the command kind",
            "line 9: \"name\" uses {{exit-code}}, which names no value of the command kind",
            "line 9: \"name\" uses {{other}}, which names no value of the command kind",
        ]
    );
}

#[test]
fn a_bad_structured_command_is_refused_on_its_line() {
    let cases = [
        (
            "command:\n  run: [x]\n  every: 5m\n  mode: structured",
            "line 3: command: structured mode needs \"values\": a list of ids, [] for none",
        ),
        (
            "command:\n  run: [x]\n  every: 5m\n  mode: structured\n  values: []\n  on: failure",
            "line 8: command: \"on\" is for edge mode, structured mode reads every Occurrence from the output",
        ),
        (
            "command:\n  run: [x]\n  every: 5m\n  mode: structured\n  values: [Bad Id, key, pr, pr]",
            "line 7: values: malformed id \"Bad Id\", use a-z, 0-9 and \"-\", not starting with \"-\"\n\
             line 7: values: \"key\" is provided by every Occurrence, declare another id\n\
             line 7: values: \"pr\" is declared twice",
        ),
        (
            "command:\n  run: [x]\n  every: 5m\n  mode: structured\n  values: pr",
            "line 7: \"values\" must be a list of ids, found the string \"pr\"",
        ),
        (
            "command:\n  run: [x]\n  every: 5m\n  mode: structured\n  values: []\n  retries: 3",
            "line 8: command: unknown key \"retries\", expected run, every, timeout, mode, values",
        ),
        (
            "command:\n  run: [x]\n  every: 5m\n  on: failure\n  values: [pr]",
            "line 7: command: unknown key \"values\", expected run, every, timeout, mode, on",
        ),
    ];
    for (when, expected) in cases {
        let expected: Vec<&str> = expected.split('\n').map(str::trim).collect();
        assert_eq!(errors_of(&with_when(when)), expected, "{when}");
    }
}

#[test]
fn a_command_without_every_is_manual_only_in_both_modes() {
    let edge = valid(&with_when("command:\n  run: [x]\n  on: failure"));
    let structured = valid(&with_when(
        "command:\n  run: [x]\n  mode: structured\n  values: [pr]",
    ));
    let timed = valid(&with_when(
        "command:\n  run: [x]\n  every: 5m\n  on: failure",
    ));
    let cron = valid(&with_when("cron: \"0 3 * * *\""));

    assert!(edge.is_manual_only());
    assert!(structured.is_manual_only());
    assert!(!timed.is_manual_only());
    assert!(!cron.is_manual_only());
    assert!(!structured.has_baseline_check());
}

#[test]
fn a_present_every_of_a_command_is_still_checked() {
    assert_eq!(
        errors_of(&with_when(
            "command:\n  run: [x]\n  every: 30s\n  on: failure"
        )),
        ["line 5: command: every: 30s is under the minimum of 1m"]
    );
    assert_eq!(
        errors_of(&with_when(
            "command:\n  run: [x]\n  every: 30\n  on: failure"
        )),
        [
            "line 5: command: \"every\" must be a string like 30m, found the number 30 (quote it to use it as text)"
        ]
    );
    assert_eq!(
        errors_of(&with_when(
            "command:\n  run: [x]\n  every: soon\n  on: failure"
        )),
        [
            "line 5: command: every: malformed duration \"soon\", use a positive integer and one unit s, m or h (90s, 30m, 2h)"
        ]
    );
}

#[test]
fn only_a_structured_command_has_a_baseline_check() {
    let structured = valid(&with_when(
        "command:\n  run: [x]\n  every: 5m\n  mode: structured\n  values: []",
    ));
    let edge = valid(&with_when(
        "command:\n  run: [x]\n  every: 5m\n  on: failure",
    ));
    let cron = valid(&with_when("cron: \"0 3 * * *\""));
    let end = valid(&trigger_text("feature-spec", "no-inputs", ""));

    assert!(structured.has_baseline_check());
    assert!(!edge.has_baseline_check());
    assert!(!cron.has_baseline_check());
    assert!(!end.has_baseline_check());
}

// --- The structured output of a command (ticket #401, ADR 0045).

mod structured {
    use vibetrace_core::trigger::{MAX_VALUE_BYTES, StructuredOutput, parse_structured};

    fn declared(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|id| id.to_string()).collect()
    }

    fn parse(output: &str, ids: &[&str]) -> StructuredOutput {
        parse_structured(output, false, &declared(ids))
    }

    fn problems(output: &StructuredOutput) -> Vec<String> {
        output
            .problems
            .iter()
            .map(|problem| format!("line {}: {}", problem.line, problem.reason))
            .collect()
    }

    #[test]
    fn each_json_line_is_an_occurrence_with_its_key_subject_and_declared_values() {
        let output = parse(
            "{\"key\":\"pr-7@abc\",\"subject\":\"7\",\"values\":{\"title\":\"Fix it\",\"base\":\"main\"}}\n\
             {\"key\":\"pr-9@def\",\"values\":{\"title\":\"Add it\",\"base\":\"dev\"}}\n",
            &["title", "base"],
        );

        assert_eq!(problems(&output), Vec::<String>::new());
        assert_eq!(output.occurrences.len(), 2);
        assert_eq!(output.occurrences[0].key, "pr-7@abc");
        assert_eq!(output.occurrences[0].subject.as_deref(), Some("7"));
        assert_eq!(
            output.occurrences[0]
                .values
                .get("title")
                .map(String::as_str),
            Some("Fix it")
        );
        assert_eq!(output.occurrences[1].key, "pr-9@def");
        assert_eq!(output.occurrences[1].subject, None);
        assert_eq!(
            output.occurrences[1].values.get("base").map(String::as_str),
            Some("dev")
        );
    }

    #[test]
    fn blank_lines_are_ignored_and_the_line_numbers_still_count_them() {
        let output = parse("\n   \n{\"key\":\"a\",\"values\":{}}\n\nnot json\n", &[]);

        assert_eq!(output.occurrences.len(), 1);
        assert_eq!(output.problems.len(), 1);
        assert_eq!(output.problems[0].line, 5);
        assert!(output.problems[0].reason.starts_with("not a JSON object: "));
    }

    #[test]
    fn a_bad_line_is_a_problem_with_its_number_and_the_other_lines_still_count() {
        let output = parse(
            "{\"key\":\"a\",\"values\":{}}\n\
             [1, 2]\n\
             {\"values\":{}}\n\
             {\"key\":\"\",\"values\":{}}\n\
             {\"key\":\"two\\nlines\",\"values\":{}}\n\
             {\"key\":7,\"values\":{}}\n\
             {\"key\":\"s\",\"subject\":3,\"values\":{}}\n\
             {\"key\":\"v\"}\n\
             {\"key\":\"w\",\"values\":[\"x\"]}\n\
             {\"key\":\"z\",\"values\":{}}\n",
            &[],
        );

        let keys: Vec<&str> = output
            .occurrences
            .iter()
            .map(|occurrence| occurrence.key.as_str())
            .collect();
        assert_eq!(keys, ["a", "z"]);
        assert_eq!(
            problems(&output),
            [
                "line 2: not a JSON object",
                "line 3: missing \"key\"",
                "line 4: \"key\" must not be empty",
                "line 5: \"key\" must be a single line",
                "line 6: \"key\" must be a string",
                "line 7: \"subject\" must be a string",
                "line 8: missing \"values\"",
                "line 9: \"values\" must be an object of strings",
            ]
        );
    }

    #[test]
    fn a_missing_or_non_string_declared_value_is_a_bad_line() {
        let output = parse(
            "{\"key\":\"a\",\"values\":{\"title\":\"T\"}}\n\
             {\"key\":\"b\",\"values\":{\"title\":\"T\",\"base\":2}}\n\
             {\"key\":\"c\",\"values\":{\"title\":\"T\",\"base\":\"main\"}}\n",
            &["title", "base"],
        );

        assert_eq!(output.occurrences.len(), 1);
        assert_eq!(output.occurrences[0].key, "c");
        assert_eq!(
            problems(&output),
            [
                "line 1: missing value \"base\"",
                "line 2: value \"base\" must be a string",
            ]
        );
    }

    #[test]
    fn undeclared_values_are_ignored() {
        let output = parse(
            "{\"key\":\"a\",\"values\":{\"title\":\"T\",\"extra\":\"x\",\"more\":3}}\n",
            &["title"],
        );

        assert_eq!(problems(&output), Vec::<String>::new());
        let names: Vec<&str> = output.occurrences[0]
            .values
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(names, ["title"]);
    }

    #[test]
    fn an_output_that_was_cut_at_64_kib_is_a_problem_after_its_last_line() {
        let line = format!("{{\"key\":\"{}\",\"values\":{{}}}}\n", "k".repeat(1000));
        let output = parse_structured(&line.repeat(3), true, &[]);

        assert_eq!(output.occurrences.len(), 3);
        assert_eq!(
            problems(&output),
            ["line 4: the output is longer than 64 KiB, the rest was ignored"]
        );
        assert_eq!(MAX_VALUE_BYTES, 64 * 1024);
    }

    #[test]
    fn the_reason_of_a_check_with_bad_lines_names_the_first_and_counts_the_others() {
        let one = parse("{\"key\":\"a\",\"values\":{}}\nbroken\n", &[]);
        let three = parse("x\n{\"key\":\"a\",\"values\":{}}\ny\nz\n", &[]);
        let none = parse("{\"key\":\"a\",\"values\":{}}\n", &[]);

        let one = one.failure().unwrap();
        assert!(one.starts_with("line 2: not a JSON object: "), "{one}");
        assert!(!one.contains("more bad line"), "{one}");
        let three = three.failure().unwrap();
        assert!(three.starts_with("line 1: not a JSON object: "), "{three}");
        assert!(three.ends_with(" (and 2 more bad lines)"), "{three}");
        assert_eq!(none.failure(), None);
    }
}

// --- The occurrences block of an agent check (ticket #402, ADR 0046).

mod occurrences {
    use vibetrace_core::trigger::{StructuredOutput, parse_occurrences};

    fn declared(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|id| id.to_string()).collect()
    }

    fn parse(deliverable: &str, ids: &[&str]) -> Result<StructuredOutput, String> {
        parse_occurrences(deliverable, &declared(ids))
    }

    fn problems(output: &StructuredOutput) -> Vec<String> {
        output
            .problems
            .iter()
            .map(|problem| format!("line {}: {}", problem.line, problem.reason))
            .collect()
    }

    #[test]
    fn the_block_holds_one_json_line_per_occurrence_like_a_structured_command() {
        let output = parse(
            "Two pull requests are behind.\n\n```occurrences\n\
             {\"key\":\"pr-7@abc\",\"subject\":\"pr-7\",\"values\":{\"pr\":\"7\",\"base\":\"main\"}}\n\
             {\"key\":\"pr-9@def\",\"values\":{\"pr\":\"9\",\"base\":\"dev\"}}\n\
             ```\n\nDone.",
            &["pr", "base"],
        )
        .unwrap();

        assert_eq!(problems(&output), Vec::<String>::new());
        assert_eq!(output.occurrences.len(), 2);
        assert_eq!(output.occurrences[0].key, "pr-7@abc");
        assert_eq!(output.occurrences[0].subject.as_deref(), Some("pr-7"));
        assert_eq!(
            output.occurrences[0].values.get("pr").map(String::as_str),
            Some("7")
        );
        assert_eq!(output.occurrences[1].subject, None);
    }

    #[test]
    fn an_empty_block_means_no_occurrence() {
        for text in [
            "```occurrences\n```",
            "```occurrences\n\n  \n```",
            "Nothing is behind.\n```occurrences\n```\n",
        ] {
            let output = parse(text, &["pr"]).unwrap();
            assert!(output.occurrences.is_empty(), "{text:?}");
            assert!(output.problems.is_empty(), "{text:?}");
        }
    }

    #[test]
    fn a_deliverable_without_the_block_is_a_failure() {
        assert_eq!(
            parse("Nothing to report.", &[]).unwrap_err(),
            "no ```occurrences block found in the deliverable"
        );
        // Another block, or the right info string inside another fence, is
        // not the block.
        let items = "```items\n- id: a\n  prompt: p\n```";
        assert_eq!(
            parse(items, &[]).unwrap_err(),
            "no ```occurrences block found in the deliverable"
        );
        let nested = "````text\n```occurrences\n{\"key\":\"a\",\"values\":{}}\n```\n````";
        assert_eq!(
            parse(nested, &[]).unwrap_err(),
            "no ```occurrences block found in the deliverable"
        );
    }

    #[test]
    fn several_blocks_are_a_failure() {
        let text = "```occurrences\n```\n\n```occurrences\n{\"key\":\"a\",\"values\":{}}\n```";

        assert_eq!(
            parse(text, &[]).unwrap_err(),
            "found 2 ```occurrences blocks, expected exactly one"
        );
    }

    #[test]
    fn a_block_that_is_never_closed_is_a_failure() {
        assert_eq!(
            parse("```occurrences\n{\"key\":\"a\",\"values\":{}}", &[]).unwrap_err(),
            "the ```occurrences block is never closed, end it with a line of at least 3 backticks"
        );
    }

    #[test]
    fn a_bad_line_is_a_problem_numbered_inside_the_block_and_the_good_lines_still_count() {
        let output = parse(
            "text\n```occurrences\n{\"key\":\"a\",\"values\":{\"pr\":\"1\"}}\nnot json\n\n{\"key\":\"b\",\"values\":{}}\n{\"key\":\"c\",\"values\":{\"pr\":\"3\",\"other\":\"x\"}}\n```",
            &["pr"],
        )
        .unwrap();

        let keys: Vec<&str> = output
            .occurrences
            .iter()
            .map(|occurrence| occurrence.key.as_str())
            .collect();
        assert_eq!(keys, ["a", "c"]);
        let found = problems(&output);
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(
            found[0].starts_with("line 2: not a JSON object"),
            "{found:?}"
        );
        assert_eq!(found[1], "line 4: missing value \"pr\"");
        // The undeclared value is ignored.
        assert_eq!(output.occurrences[1].values.len(), 1);
    }
}

// --- The agent kind (ticket #402, ADR 0046).

mod agent {
    use super::*;
    use vibetrace_core::workflow::{Effort, Permissions, StepSource};

    const REBASE: &str = "\
version: 1
description: Rebase my pull requests
when:
  agent:
    every: 30m
    source: opencode
    model: anthropic/claude-haiku-5-5
    effort: low
    permissions: all
    skills: [tdd]
    values: [pr, branch, base]
    prompt: |
      List the open pull requests behind their base.
      Give one occurrence per pull request.
template: rebase
name: \"rebase PR {{pr}}\"
inputs:
  pr: \"{{pr}}\"
  branch: \"{{branch}}\"
  base: \"{{base}}\"
";

    /// `REBASE` with the line `from` replaced by `to`.
    fn with(from: &str, to: &str) -> String {
        assert!(REBASE.contains(from), "{from}");
        REBASE.replacen(from, to, 1)
    }

    #[test]
    fn an_agent_trigger_names_its_session_like_a_step_does() {
        let trigger = valid(REBASE);

        assert_eq!(trigger.kind(), "agent");
        let When::Agent {
            every,
            source,
            model,
            effort,
            permissions,
            skills,
            values,
            prompt,
        } = &trigger.when
        else {
            panic!("not an agent trigger: {:?}", trigger.when);
        };
        assert_eq!(*every, Some(Duration::from_secs(30 * 60)));
        assert_eq!(*source, StepSource::OpenCode);
        assert_eq!(model, "anthropic/claude-haiku-5-5");
        assert_eq!(*effort, Effort::Low);
        assert_eq!(*permissions, Permissions::All);
        assert_eq!(skills, &["tdd"]);
        assert_eq!(values, &["pr", "branch", "base"]);
        assert!(
            prompt.starts_with("List the open pull requests"),
            "{prompt}"
        );
        assert!(trigger.has_baseline_check());
    }

    #[test]
    fn permissions_and_skills_are_optional() {
        let text = with("    permissions: all\n    skills: [tdd]\n", "");

        let When::Agent {
            permissions,
            skills,
            ..
        } = valid(&text).when
        else {
            panic!("not an agent trigger");
        };

        assert_eq!(permissions, Permissions::Default);
        assert!(skills.is_empty());
    }

    #[test]
    fn a_source_model_effort_or_permissions_a_step_would_refuse_is_refused() {
        let cases = [
            (
                "source: opencode",
                "source: gemini",
                "line 6: agent: unknown source \"gemini\", expected one of claude-code, omp, opencode",
            ),
            (
                "model: anthropic/claude-haiku-5-5",
                "model: haiku",
                "line 7: agent: \"model\" must be \"provider/model\" for an OpenCode agent, found \"haiku\"",
            ),
            (
                "model: anthropic/claude-haiku-5-5",
                "model: anthropic/claude-haiku-5-5#high",
                "line 7: agent: \"model\" must not contain \"#\" for an OpenCode agent (the variant comes from \"effort\"), found \"anthropic/claude-haiku-5-5#high\"",
            ),
            (
                "effort: low",
                "effort: lazy",
                "line 8: agent: unknown effort \"lazy\", expected one of low, medium, high, xhigh, max",
            ),
            (
                "permissions: all",
                "permissions: everything",
                "line 9: agent: unknown permissions \"everything\", expected one of default, edits, all",
            ),
            (
                "permissions: all",
                "permissions: edits",
                "line 9: agent: OpenCode has no \"edits\" permissions, use default or all",
            ),
        ];
        for (from, to, expected) in cases {
            assert_eq!(errors_of(&with(from, to)), [expected], "{to}");
        }
    }

    #[test]
    fn another_source_takes_any_model_and_edits_permissions() {
        let text = with("source: opencode", "source: claude-code")
            .replace("anthropic/claude-haiku-5-5", "haiku")
            .replace("permissions: all", "permissions: edits");

        valid(&text);
    }

    #[test]
    fn a_skill_the_repository_lacks_or_lists_twice_is_refused_on_its_line() {
        assert_eq!(
            errors_of(&with("skills: [tdd]", "skills: [tdd, ghost]")),
            ["line 10: agent: skill \"ghost\" not found in .agents/skills/ or .claude/skills/"]
        );
        assert_eq!(
            errors_of(&with("skills: [tdd]", "skills: [tdd, tdd]")),
            ["line 10: agent: \"skills\" lists \"tdd\" twice"]
        );
    }

    #[test]
    fn every_is_optional_and_at_least_one_minute_when_present() {
        let manual = valid(&with("    every: 30m\n", ""));
        assert!(manual.is_manual_only());
        assert!(!manual.has_baseline_check());
        assert_eq!(
            errors_of(&with("every: 30m", "every: 30s")),
            ["line 5: agent: every: 30s is under the minimum of 1m"]
        );
        assert_eq!(
            errors_of(&with("every: 30m", "every: soon")),
            [
                "line 5: agent: every: malformed duration \"soon\", use a positive integer and one unit s, m or h (90s, 30m, 2h)"
            ]
        );
    }

    #[test]
    fn an_agent_check_has_no_timeout_and_no_other_unknown_key() {
        assert_eq!(
            errors_of(&with(
                "    every: 30m\n",
                "    every: 30m\n    timeout: 5m\n"
            )),
            [
                "line 6: agent: unknown key \"timeout\", expected every, source, model, effort, permissions, skills, values, prompt"
            ]
        );
    }

    #[test]
    fn the_session_keys_and_the_prompt_are_required() {
        let lines = [
            ("source", "    source: opencode\n"),
            ("model", "    model: anthropic/claude-haiku-5-5\n"),
            ("effort", "    effort: low\n"),
            ("values", "    values: [pr, branch, base]\n"),
            (
                "prompt",
                "    prompt: |\n      List the open pull requests behind their base.\n      Give one occurrence per pull request.\n",
            ),
        ];
        for (key, line) in lines {
            let errors = errors_of(&with(line, ""));
            assert!(
                errors
                    .iter()
                    .any(|error| error.ends_with(&format!("agent: missing required key {key:?}"))),
                "{key}: {errors:?}"
            );
        }
    }

    #[test]
    fn the_declared_values_are_the_markers_of_the_name_and_the_inputs() {
        assert_eq!(
            errors_of(&with(
                "name: \"rebase PR {{pr}}\"",
                "name: \"{{title}} {{pr}}\""
            )),
            ["line 16: \"name\" uses {{title}}, which names no value of the agent kind"]
        );
        // `key` and `subject` come with every Occurrence.
        valid(&with(
            "name: \"rebase PR {{pr}}\"",
            "name: \"{{key}} {{subject}}\"",
        ));
    }

    #[test]
    fn the_declared_values_follow_the_id_rule() {
        assert_eq!(
            errors_of(&with(
                "values: [pr, branch, base]",
                "values: [pr, Bad Id, key, pr, branch, base]"
            )),
            [
                "line 11: values: malformed id \"Bad Id\", use a-z, 0-9 and \"-\", not starting with \"-\"",
                "line 11: values: \"key\" is provided by every Occurrence, declare another id",
                "line 11: values: \"pr\" is declared twice",
            ]
        );
    }
}

// --- What an agent check is told (ticket #402, ADR 0046).

mod agent_prompt {
    use super::*;
    use vibetrace_core::trigger::{occurrences_format_instruction, parse_occurrences};
    use vibetrace_core::workflow::{Effort, Permissions, StepSource};

    const AGENT: &str = "\
version: 1
when:
  agent:
    every: 30m
    source: claude-code
    model: haiku
    effort: low
    permissions: edits
    skills: [tdd, grilling]
    values: [pr, branch]
    prompt: List the pull requests that are behind.
template: no-inputs
";

    #[test]
    fn the_session_is_a_step_with_the_agents_source_model_effort_permissions_and_skills() {
        let step = valid(AGENT).agent_step().unwrap();

        assert_eq!(step.source, StepSource::ClaudeCode);
        assert_eq!(step.model, "haiku");
        assert_eq!(step.effort, Effort::Low);
        assert_eq!(step.permissions, Permissions::Edits);
        assert_eq!(step.skills, ["tdd", "grilling"]);
        assert!(!step.interactive && !step.gate && !step.parallel);
        assert!(
            valid(&trigger_text("feature-spec", "no-inputs", ""))
                .agent_step()
                .is_none()
        );
    }

    #[test]
    fn the_prompt_goes_prompt_then_skills_then_deliverable_then_occurrences_then_values() {
        let paths = [
            ".agents/skills/tdd/SKILL.md".to_string(),
            ".claude/skills/grilling/SKILL.md".to_string(),
        ];

        let prompt = valid(AGENT).agent_prompt(&paths).unwrap();

        let at = |needle: &str| {
            prompt
                .find(needle)
                .unwrap_or_else(|| panic!("{needle:?} is not in:\n{prompt}"))
        };
        assert!(prompt.starts_with("List the pull requests that are behind."));
        let order = [
            at("List the pull requests that are behind."),
            at("Read and follow the skill at `.agents/skills/tdd/SKILL.md`."),
            at("Read and follow the skill at `.claude/skills/grilling/SKILL.md`."),
            at("between a line `<deliverable>` and a line `</deliverable>`"),
            at("fenced code block whose info string is `occurrences`"),
            at("The occurrences block goes inside the deliverable."),
            at("`pr`, `branch`"),
        ];
        assert!(order.windows(2).all(|pair| pair[0] < pair[1]), "{order:?}");
        // An agent check is not about items.
        assert!(!prompt.contains("`items`"), "{prompt}");
    }

    #[test]
    fn the_example_of_the_instruction_is_a_block_the_parser_accepts_with_the_declared_values() {
        let declared = ["pr".to_string(), "branch".to_string()];

        let instruction = occurrences_format_instruction(&declared);

        let parsed = parse_occurrences(&instruction, &declared).unwrap();
        assert!(parsed.problems.is_empty(), "{:?}", parsed.problems);
        assert_eq!(parsed.occurrences.len(), 2);
        assert!(parsed.occurrences.iter().all(|o| o.values.len() == 2));
        // With nothing declared, the example has no values either.
        let bare = occurrences_format_instruction(&[]);
        let parsed = parse_occurrences(&bare, &[]).unwrap();
        assert!(parsed.problems.is_empty(), "{:?}", parsed.problems);
    }
}
