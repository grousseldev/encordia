//! The items block of a deliverable (ADR 0010): `check_items` on values.

use vibetrace_core::workflow::{
    ID_RULE, ITEMS_FORMAT_INSTRUCTION, Item, TemplateError, check_items, conflict_instruction,
    worktree_instruction,
};

/// A deliverable holding one `items` block with `content` (the text after
/// the opening fence, each line ending with a newline).
fn block(content: &str) -> String {
    format!("Here are the items.\n\n```items\n{content}```\n\nDone.\n")
}

fn errors_of(deliverable: &str) -> Vec<String> {
    render(&check_items(deliverable).unwrap_err())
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

fn item(id: &str, needs: &[&str], prompt: &str) -> Item {
    Item {
        id: id.to_string(),
        needs: needs.iter().map(|need| need.to_string()).collect(),
        prompt: prompt.to_string(),
    }
}

#[test]
fn a_valid_block_gives_its_items_in_block_order() {
    let deliverable = block(
        "- id: t2\n  needs: [t1]\n  prompt: Second.\n- id: t1\n  prompt: |\n    First,\n    on two lines.\n- id: t3\n  needs: [t1, t2]\n  prompt: Third.\n",
    );
    assert_eq!(
        check_items(&deliverable).unwrap(),
        vec![
            item("t2", &["t1"], "Second."),
            item("t1", &[], "First,\non two lines.\n"),
            item("t3", &["t1", "t2"], "Third."),
        ]
    );
}

#[test]
fn the_format_instruction_example_is_a_valid_block_of_two_items() {
    let items = check_items(ITEMS_FORMAT_INSTRUCTION).unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[1].needs, vec![items[0].id.clone()]);
}

#[test]
fn the_format_instruction_states_the_id_rule_the_checker_applies() {
    assert!(ITEMS_FORMAT_INSTRUCTION.contains(ID_RULE));
}

#[test]
fn the_format_instruction_is_fixed() {
    insta::assert_snapshot!(ITEMS_FORMAT_INSTRUCTION);
}

#[test]
fn the_worktree_instruction_names_the_branch_and_is_fixed() {
    let text = worktree_instruction("vibetrace/7/t101");
    assert!(text.contains("`vibetrace/7/t101`"), "{text}");
    insta::assert_snapshot!(text);
}

#[test]
fn the_conflict_instruction_names_the_commit_and_every_file_and_gives_the_five_points_in_order() {
    let sha = "0123456789abcdef0123456789abcdef01234567";
    let files = ["src/lib.rs".to_string(), "docs/a b.md".to_string()];
    let text = conflict_instruction(sha, &files);

    assert!(text.contains(&format!("`{sha}`")), "{text}");
    for file in &files {
        assert!(text.contains(&format!("`{file}`")), "{file}: {text}");
    }
    let points = [
        "Merge the commit",
        "Resolve the conflicts in",
        "Commit the merge",
        "Do not switch branches and do not push",
        "No deliverable is needed",
    ];
    let mut from = 0;
    for point in points {
        let at = text[from..]
            .find(point)
            .unwrap_or_else(|| panic!("{point:?} is missing or out of order in: {text}"));
        from += at + point.len();
    }
}

#[test]
fn a_deliverable_without_a_block_is_an_error_without_a_line() {
    assert_eq!(
        errors_of("No list here.\n\n```yaml\n- id: a\n  prompt: p\n```\n"),
        vec!["no ```items block found in the deliverable"]
    );
}

#[test]
fn two_blocks_are_an_error_without_a_line() {
    let one = "```items\n- id: a\n  prompt: p\n```\n";
    assert_eq!(
        errors_of(&format!("{one}\nand again\n\n{one}")),
        vec!["found 2 ```items blocks, expected exactly one"]
    );
}

#[test]
fn an_unclosed_block_is_an_error_without_a_line() {
    assert_eq!(
        errors_of("```items\n- id: a\n  prompt: p\n"),
        vec!["the ```items block is never closed, end it with a line of at least 3 backticks"]
    );
}

#[test]
fn a_closing_fence_shorter_than_the_opening_one_does_not_close_it() {
    assert_eq!(
        errors_of("````items\n- id: a\n  prompt: p\n```\n"),
        vec!["the ```items block is never closed, end it with a line of at least 4 backticks"]
    );
}

#[test]
fn a_longer_fence_and_spaces_around_the_info_string_are_accepted() {
    let deliverable = "Intro\n  ````   items  \n- id: a\n  prompt: p\n`````  \nOutro\n";
    assert_eq!(check_items(deliverable).unwrap(), vec![item("a", &[], "p")]);
}

#[test]
fn a_block_inside_another_fence_does_not_count() {
    // The agent quotes the example in a longer fence, then writes its own.
    let deliverable = "````markdown\n```items\n- id: x\n  prompt: example\n```\n````\n\n```items\n- id: a\n  prompt: p\n```\n";
    assert_eq!(check_items(deliverable).unwrap(), vec![item("a", &[], "p")]);
}

#[test]
fn an_empty_block_is_an_error() {
    assert_eq!(
        errors_of("```items\n```\n"),
        vec!["the ```items block is empty, expected a list of at least one item"]
    );
}

#[test]
fn a_block_that_is_not_a_list_is_an_error_at_its_line() {
    assert_eq!(
        errors_of(&block("\n\nid: a\nprompt: p\n")),
        vec!["line 3: the ```items block must be a list of items, found a mapping"]
    );
}

#[test]
fn an_empty_list_is_an_error() {
    assert_eq!(
        errors_of(&block("[]\n")),
        vec!["line 1: the ```items block must hold at least one item"]
    );
}

#[test]
fn text_that_is_not_yaml_is_an_error() {
    let errors = errors_of(&block("- id: a\n  prompt: [unclosed\n"));
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("invalid YAML"), "{errors:?}");
}

#[test]
fn an_item_that_is_not_a_mapping_is_an_error_at_its_line() {
    assert_eq!(
        errors_of(&block("- id: a\n  prompt: p\n- just text\n")),
        vec!["line 3: item #2 must be a mapping, found the string \"just text\""]
    );
}

#[test]
fn a_missing_id_is_reported_at_the_item() {
    assert_eq!(
        errors_of(&block("- prompt: p\n")),
        vec!["line 1: item #1: missing required key \"id\""]
    );
}

#[test]
fn a_missing_prompt_is_reported_at_the_item() {
    assert_eq!(
        errors_of(&block("- id: a\n  prompt: p\n- id: b\n")),
        vec!["line 3: item \"b\": missing required key \"prompt\""]
    );
}

#[test]
fn an_empty_prompt_is_reported_at_its_value() {
    assert_eq!(
        errors_of(&block("- id: a\n  prompt: \"  \"\n")),
        vec!["line 2: item \"a\": \"prompt\" must not be empty"]
    );
}

#[test]
fn a_malformed_id_is_reported_with_the_id_rule() {
    assert_eq!(
        errors_of(&block("- id: Ticket_1\n  prompt: p\n")),
        vec![
            "line 1: item \"Ticket_1\": malformed id \"Ticket_1\", use a-z, 0-9 and \"-\", not starting with \"-\""
        ]
    );
}

#[test]
fn a_duplicate_id_is_reported_at_the_second_item() {
    assert_eq!(
        errors_of(&block("- id: a\n  prompt: p\n- id: a\n  prompt: q\n")),
        vec!["line 3: item \"a\": duplicate item id, already used at line 1"]
    );
}

#[test]
fn an_unknown_need_is_reported_at_the_need() {
    assert_eq!(
        errors_of(&block("- id: a\n  needs:\n    - ghost\n  prompt: p\n")),
        vec!["line 3: item \"a\": \"needs\" names \"ghost\", which is not an item of the block"]
    );
}

#[test]
fn a_repeated_need_is_reported_at_the_second_one() {
    assert_eq!(
        errors_of(&block(
            "- id: a\n  prompt: p\n- id: b\n  needs: [a, a]\n  prompt: q\n"
        )),
        vec!["line 4: item \"b\": \"needs\" lists \"a\" twice"]
    );
}

#[test]
fn a_cycle_is_reported_once_at_its_first_item() {
    assert_eq!(
        errors_of(&block(
            "- id: a\n  needs: [b]\n  prompt: p\n- id: b\n  needs: [a]\n  prompt: q\n"
        )),
        vec!["line 1: dependency cycle: a -> b -> a (each item needs the next one)"]
    );
}

#[test]
fn an_item_needing_itself_is_a_cycle() {
    assert_eq!(
        errors_of(&block("- id: a\n  needs: [a]\n  prompt: p\n")),
        vec!["line 1: dependency cycle: a -> a (each item needs the next one)"]
    );
}

#[test]
fn an_unknown_key_is_reported_at_the_key() {
    assert_eq!(
        errors_of(&block("- id: a\n  title: T\n  prompt: p\n")),
        vec!["line 2: item \"a\": unknown key \"title\", expected id, needs, prompt"]
    );
}

#[test]
fn step_keys_are_not_allowed_in_an_item() {
    let keys = [
        "model: m",
        "permissions: all",
        "source: omp",
        "skills: [tdd]",
        "gate: true",
        "interactive: true",
        "effort: low",
        "for_each: a",
        "deliverable: d",
        "deliverables_from: [a]",
        "input: The idea",
    ];
    for entry in keys {
        let key = entry.split(':').next().unwrap();
        assert_eq!(
            errors_of(&block(&format!("- id: a\n  {entry}\n  prompt: p\n"))),
            vec![format!(
                "line 2: item \"a\": {key:?} is not allowed in an item, expected id, needs, prompt"
            )],
            "{key}"
        );
    }
}

#[test]
fn every_error_is_reported_at_once_sorted_by_line() {
    let errors = errors_of(&block(concat!(
        "- id: a\n",          // 1
        "  needs: [ghost]\n", // 2
        "  model: m\n",       // 3
        "  prompt: p\n",      // 4
        "- id: a\n",          // 5
        "  prompt: q\n",      // 6
        "- prompt: \"\"\n",   // 7
        "- id: b\n",          // 8
        "  needs: [c]\n",     // 9
        "  prompt: r\n",      // 10
        "- id: c\n",          // 11
        "  needs: [b]\n",     // 12
        "  prompt: s\n",      // 13
    )));
    assert_eq!(
        errors,
        vec![
            "line 2: item \"a\": \"needs\" names \"ghost\", which is not an item of the block",
            "line 3: item \"a\": \"model\" is not allowed in an item, expected id, needs, prompt",
            "line 5: item \"a\": duplicate item id, already used at line 1",
            "line 7: item #3: missing required key \"id\"",
            "line 7: item #3: \"prompt\" must not be empty",
            "line 8: dependency cycle: b -> c -> b (each item needs the next one)",
        ]
    );
}
