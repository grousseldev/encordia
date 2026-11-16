//! The pure rules of a Trigger's Arming (milestone 10, spec #387, ticket
//! #392, ADR 0042): the fingerprint and its hash.

use vibetrace_core::arming::{ArmingText, fingerprint, fnv1a64};

fn text(role: &str, path: &str, text: &str) -> ArmingText {
    ArmingText {
        role: role.to_string(),
        path: path.to_string(),
        text: text.to_string(),
    }
}

#[test]
fn fnv1a64_gives_the_published_test_vectors() {
    assert_eq!(fnv1a64(b""), 0xcbf29ce484222325);
    assert_eq!(fnv1a64(b"a"), 0xaf63dc4c8601ec8c);
    assert_eq!(fnv1a64(b"foobar"), 0x85944171f73967e8);
}

#[test]
fn the_fingerprint_of_the_texts_is_sixteen_hex_digits_and_stays_stable() {
    let texts = [
        text(
            "trigger",
            ".vibetrace/triggers/nightly.yaml",
            "version: 1\n",
        ),
        text("template", ".vibetrace/workflows/deps.yaml", "steps: []\n"),
    ];

    assert_eq!(fingerprint(&texts), "4d781b6e806cc2c5");
}

#[test]
fn the_fingerprint_follows_the_order_the_role_the_path_and_the_text() {
    let a = text("skill", "a/SKILL.md", "one");
    let b = text("skill", "b/SKILL.md", "two");
    let base = fingerprint(&[a.clone(), b.clone()]);

    assert_ne!(fingerprint(&[b.clone(), a.clone()]), base, "order");
    assert_ne!(
        fingerprint(std::slice::from_ref(&a)),
        base,
        "a removed text"
    );
    assert_ne!(
        fingerprint(&[a.clone(), b.clone(), a.clone()]),
        base,
        "an added text"
    );
    assert_ne!(
        fingerprint(&[a.clone(), text("skill", "b/SKILL.md", "twp")]),
        base,
        "text"
    );
    assert_ne!(
        fingerprint(&[a.clone(), text("script", "b/SKILL.md", "two")]),
        base,
        "role"
    );
    assert_ne!(
        fingerprint(&[a, text("skill", "c/SKILL.md", "two")]),
        base,
        "path"
    );
}

#[test]
fn moving_a_character_between_two_fields_changes_the_fingerprint() {
    assert_eq!(fingerprint(&[text("a", "b", "c")]), "3ab336ed30c133fc");
    assert_eq!(fingerprint(&[text("a", "bc", "")]), "ae885aefb55b8ebc");
}

mod state {
    use vibetrace_core::arming::{ArmedTexts, TriggerState, trigger_state};

    use super::{ArmingText, text};

    fn texts() -> Vec<ArmingText> {
        vec![
            text(
                "trigger",
                ".vibetrace/triggers/nightly.yaml",
                "version: 1\n",
            ),
            text("template", ".vibetrace/workflows/deps.yaml", "steps: []\n"),
            text("skill", ".agents/skills/grilling/SKILL.md", "ask\n"),
        ]
    }

    fn armed(texts: Vec<ArmingText>) -> ArmedTexts {
        ArmedTexts {
            removed: false,
            texts,
        }
    }

    #[test]
    fn a_trigger_never_armed_is_unarmed_or_invalid() {
        assert_eq!(
            trigger_state(true, true, None, &texts()),
            TriggerState::Unarmed
        );
        assert_eq!(
            trigger_state(true, false, None, &texts()),
            TriggerState::Invalid
        );
    }

    #[test]
    fn an_armed_trigger_whose_texts_are_unchanged_is_armed() {
        assert_eq!(
            trigger_state(true, true, Some(&armed(texts())), &texts()),
            TriggerState::Armed
        );
    }

    #[test]
    fn a_changed_trigger_file_template_or_skill_needs_review() {
        for index in 0..3 {
            let mut current = texts();
            current[index].text.push_str("changed\n");

            assert_eq!(
                trigger_state(true, true, Some(&armed(texts())), &current),
                TriggerState::NeedsReview,
                "text {index}"
            );
        }
    }

    #[test]
    fn an_added_or_removed_skill_needs_review() {
        let mut added = texts();
        added.push(text("skill", ".agents/skills/other/SKILL.md", "more\n"));
        let mut removed = texts();
        removed.pop();

        assert_eq!(
            trigger_state(true, true, Some(&armed(texts())), &added),
            TriggerState::NeedsReview
        );
        assert_eq!(
            trigger_state(true, true, Some(&armed(texts())), &removed),
            TriggerState::NeedsReview
        );
    }

    #[test]
    fn a_path_that_moved_needs_review_even_with_the_same_text() {
        let mut moved = texts();
        moved[2].path = ".claude/skills/grilling/SKILL.md".to_string();

        assert_eq!(
            trigger_state(true, true, Some(&armed(texts())), &moved),
            TriggerState::NeedsReview
        );
    }

    #[test]
    fn an_armed_trigger_that_became_invalid_is_invalid_and_needs_review_once_fixed() {
        let mut fixed = texts();
        fixed[0].text = "version: 1\nname: fixed\n".to_string();

        assert_eq!(
            trigger_state(true, false, Some(&armed(texts())), &fixed),
            TriggerState::Invalid
        );
        assert_eq!(
            trigger_state(true, true, Some(&armed(texts())), &fixed),
            TriggerState::NeedsReview
        );
        // Fixed back to exactly what was armed: nothing to review.
        assert_eq!(
            trigger_state(true, true, Some(&armed(texts())), &texts()),
            TriggerState::Armed
        );
    }

    #[test]
    fn a_file_that_is_gone_is_removed_whatever_its_arming_says() {
        assert_eq!(
            trigger_state(false, false, Some(&armed(texts())), &[]),
            TriggerState::Removed
        );
        let flagged = ArmedTexts {
            removed: true,
            texts: Vec::new(),
        };
        assert_eq!(
            trigger_state(false, false, Some(&flagged), &[]),
            TriggerState::Removed
        );
    }

    #[test]
    fn a_removed_trigger_whose_file_came_back_is_a_new_unarmed_trigger() {
        let flagged = ArmedTexts {
            removed: true,
            texts: Vec::new(),
        };

        assert_eq!(
            trigger_state(true, true, Some(&flagged), &texts()),
            TriggerState::Unarmed
        );
        assert_eq!(
            trigger_state(true, false, Some(&flagged), &texts()),
            TriggerState::Invalid
        );
    }

    #[test]
    fn the_states_serialize_in_snake_case() {
        assert_eq!(
            serde_json::to_string(&TriggerState::NeedsReview).unwrap(),
            "\"needs_review\""
        );
        assert_eq!(
            serde_json::to_string(&TriggerState::Unarmed).unwrap(),
            "\"unarmed\""
        );
    }
}

// --- Manual check: what holds a click back (spec #449).

mod manual_check {
    use vibetrace_core::arming::{ManualCheckBlock, TriggerState, manual_check_block};

    #[test]
    fn an_armed_trigger_that_is_neither_paused_nor_checking_can_be_checked_by_hand() {
        assert_eq!(manual_check_block(TriggerState::Armed, false, false), None);
    }

    #[test]
    fn each_state_that_does_not_run_gives_its_own_reason() {
        let block = |state| manual_check_block(state, false, false);

        assert_eq!(
            block(TriggerState::Unarmed),
            Some(ManualCheckBlock::NotArmed)
        );
        assert_eq!(
            block(TriggerState::NeedsReview),
            Some(ManualCheckBlock::NeedsReview)
        );
        assert_eq!(
            block(TriggerState::Invalid),
            Some(ManualCheckBlock::Invalid)
        );
        assert_eq!(
            block(TriggerState::Removed),
            Some(ManualCheckBlock::Removed)
        );
    }

    #[test]
    fn the_pause_and_a_check_in_progress_hold_an_armed_trigger_back_the_pause_first() {
        assert_eq!(
            manual_check_block(TriggerState::Armed, true, true),
            Some(ManualCheckBlock::Paused)
        );
        assert_eq!(
            manual_check_block(TriggerState::Armed, false, true),
            Some(ManualCheckBlock::Checking)
        );
    }

    #[test]
    fn a_trigger_that_needs_review_says_so_even_while_paused() {
        assert_eq!(
            manual_check_block(TriggerState::NeedsReview, true, false),
            Some(ManualCheckBlock::NeedsReview)
        );
    }
}
