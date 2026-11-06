//! `diff::parse` on synthetic `git diff` outputs written as values (milestone
//! 6e, spec #177): the files changed, their statuses and counts, and the
//! patch each one keeps.
//!
//! Snapshots fix the parsed files: first run or intended change,
//! `cargo insta review` to accept them.

use vibetrace_core::diff::{FileStatus, line_diff, parse};

#[test]
fn an_added_file_has_its_lines_counted_as_additions() {
    let text = "\
diff --git a/src/new.rs b/src/new.rs
new file mode 100644
index 0000000..e69de29
--- /dev/null
+++ b/src/new.rs
@@ -0,0 +1,2 @@
+fn main() {}
+// done
";
    insta::assert_yaml_snapshot!(parse(text));
}

#[test]
fn a_deleted_file_keeps_its_old_path_and_counts_deletions() {
    let text = "\
diff --git a/old.txt b/old.txt
deleted file mode 100644
index 3b18e51..0000000
--- a/old.txt
+++ /dev/null
@@ -1,2 +0,0 @@
-one
-two
";
    insta::assert_yaml_snapshot!(parse(text));
}

#[test]
fn a_modified_file_counts_added_and_deleted_lines_over_several_hunks() {
    let text = "\
diff --git a/lib.rs b/lib.rs
index 83db48f..bf2a3c1 100644
--- a/lib.rs
+++ b/lib.rs
@@ -1,3 +1,3 @@
 keep
-old
+new
 keep
@@ -10,2 +10,3 @@ fn tail() {
 keep
+extra
+more
";
    insta::assert_yaml_snapshot!(parse(text));
}

#[test]
fn a_hunk_line_that_looks_like_a_header_is_content() {
    let text = "\
diff --git a/notes.md b/notes.md
index 83db48f..bf2a3c1 100644
--- a/notes.md
+++ b/notes.md
@@ -1,2 +1,2 @@
---- a/not-a-header
++++ b/not-a-header
";
    insta::assert_yaml_snapshot!(parse(text));
}

#[test]
fn a_renamed_file_without_a_content_change_has_no_patch() {
    let text = "\
diff --git a/before.txt b/after.txt
similarity index 100%
rename from before.txt
rename to after.txt
";
    insta::assert_yaml_snapshot!(parse(text));
}

#[test]
fn a_renamed_file_with_a_content_change_has_old_path_and_patch() {
    let text = "\
diff --git a/before.txt b/dir/after.txt
similarity index 80%
rename from before.txt
rename to dir/after.txt
index 3b18e51..bf2a3c1 100644
--- a/before.txt
+++ b/dir/after.txt
@@ -1,2 +1,2 @@
 same
-was
+is
";
    insta::assert_yaml_snapshot!(parse(text));
}

#[test]
fn a_binary_file_has_no_patch_and_no_counts() {
    let text = "\
diff --git a/logo.png b/logo.png
index 3b18e51..bf2a3c1 100644
Binary files a/logo.png and b/logo.png differ
diff --git a/new.bin b/new.bin
new file mode 100644
index 0000000..bf2a3c1
Binary files /dev/null and b/new.bin differ
";
    insta::assert_yaml_snapshot!(parse(text));
}

#[test]
fn a_path_with_a_space_or_non_ascii_characters_is_kept_as_written() {
    let text = "\
diff --git a/my notes/résumé 日本.md b/my notes/résumé 日本.md
index 3b18e51..bf2a3c1 100644
--- a/my notes/résumé 日本.md\t
+++ b/my notes/résumé 日本.md\t
@@ -1 +1 @@
-a
+b
diff --git a/my notes/empty file.txt b/my notes/empty file.txt
new file mode 100644
index 0000000..e69de29
diff --git a/my notes/old name.txt b/my notes/new name.txt
similarity index 100%
rename from my notes/old name.txt
rename to my notes/new name.txt
";
    insta::assert_yaml_snapshot!(parse(text));
}

#[test]
fn a_path_git_still_quotes_is_unquoted() {
    let text = "\
diff --git \"a/tab\\tname \\\"q\\\".txt\" \"b/tab\\tname \\\"q\\\".txt\"
new file mode 100644
index 0000000..e69de29
--- /dev/null
+++ \"b/tab\\tname \\\"q\\\".txt\"
@@ -0,0 +1 @@
+x
diff --git \"a/old\\tname.txt\" \"b/new\\tname.txt\"
similarity index 100%
rename from \"old\\tname.txt\"
rename to \"new\\tname.txt\"
";
    insta::assert_yaml_snapshot!(parse(text));
}

#[test]
fn a_missing_newline_marker_is_kept_in_the_patch_and_not_counted() {
    let text = "\
diff --git a/f.txt b/f.txt
index 3b18e51..bf2a3c1 100644
--- a/f.txt
+++ b/f.txt
@@ -1 +1 @@
-a
\\ No newline at end of file
+b
\\ No newline at end of file
";
    insta::assert_yaml_snapshot!(parse(text));
}

#[test]
fn a_mode_change_is_a_modified_file_with_no_patch() {
    let text = "\
diff --git a/run.sh b/run.sh
old mode 100644
new mode 100755
";
    insta::assert_yaml_snapshot!(parse(text));
}

#[test]
fn an_unknown_header_line_does_not_stop_the_parse() {
    let text = "\
warning: something git said first
diff --git a/a.txt b/a.txt
index 3b18e51..bf2a3c1 100644
dissimilarity index 12%
some line from a future git
--- a/a.txt
+++ b/a.txt
@@ -1 +1 @@
-a
+b
";
    insta::assert_yaml_snapshot!(parse(text));
}

#[test]
fn a_crlf_line_keeps_its_carriage_return_in_the_patch() {
    let text = "diff --git a/w.txt b/w.txt\nindex 3b18e51..bf2a3c1 100644\n--- a/w.txt\n+++ b/w.txt\n@@ -1 +1 @@\n-a\r\n+b\r\n";
    insta::assert_yaml_snapshot!(parse(text));
}

#[test]
fn an_empty_input_gives_no_file() {
    assert!(parse("").is_empty());
}

#[test]
fn a_file_names_its_new_blob_from_the_index_line() {
    let text = "\
diff --git a/src/new.rs b/src/new.rs
new file mode 100644
index 0000000..e69de29
--- /dev/null
+++ b/src/new.rs
@@ -0,0 +1 @@
+x
diff --git a/lib.rs b/lib.rs
index 83db48f..bf2a3c1 100644
--- a/lib.rs
+++ b/lib.rs
@@ -1 +1 @@
-a
+b
diff --git a/before.md b/dir/after.md
similarity index 80%
rename from before.md
rename to dir/after.md
index 3b18e51..4d5e6f7 100644
--- a/before.md
+++ b/dir/after.md
@@ -1 +1 @@
-was
+is
";
    let blobs: Vec<Option<String>> = parse(text).into_iter().map(|f| f.new_blob).collect();
    assert_eq!(
        blobs,
        vec![
            Some("e69de29".to_string()),
            Some("bf2a3c1".to_string()),
            Some("4d5e6f7".to_string()),
        ]
    );
}

#[test]
fn a_file_without_new_content_has_no_new_blob() {
    let text = "\
diff --git a/old.txt b/old.txt
deleted file mode 100644
index 3b18e51..0000000
--- a/old.txt
+++ /dev/null
@@ -1 +0,0 @@
-one
diff --git a/before.txt b/after.txt
similarity index 100%
rename from before.txt
rename to after.txt
diff --git a/run.sh b/run.sh
old mode 100644
new mode 100755
diff --git a/logo.png b/logo.png
Binary files a/logo.png and b/logo.png differ
";
    let files = parse(text);
    assert_eq!(files.len(), 4);
    assert!(files.iter().all(|f| f.new_blob.is_none()));
}

#[test]
fn a_binary_file_with_an_index_line_names_its_new_blob() {
    let text = "\
diff --git a/new.bin b/new.bin
new file mode 100644
index 0000000..bf2a3c1
Binary files /dev/null and b/new.bin differ
";
    let files = parse(text);
    assert!(files[0].binary);
    assert_eq!(files[0].new_blob.as_deref(), Some("bf2a3c1"));
}

#[test]
fn a_malformed_index_line_gives_no_new_blob_and_never_fails_the_parse() {
    let text = "\
diff --git a/a.txt b/a.txt
index nonsense
--- a/a.txt
+++ b/a.txt
@@ -1 +1 @@
-a
+b
diff --git a/b.txt b/b.txt
index 3b18e51..zz-not-hex 100644
--- a/b.txt
+++ b/b.txt
@@ -1 +1 @@
-a
+b
diff --git a/c.txt b/c.txt
index 3b18e51..
--- a/c.txt
+++ b/c.txt
@@ -1 +1 @@
-a
+b
";
    let files = parse(text);
    assert_eq!(files.len(), 3);
    assert!(files.iter().all(|f| f.new_blob.is_none()));
    assert!(files.iter().all(|f| f.additions == 1 && f.deletions == 1));
}

fn numbered(count: usize) -> String {
    (1..=count).map(|n| format!("l{n}\n")).collect()
}

#[test]
fn a_first_arming_shows_the_whole_file_as_added() {
    let file = line_diff("a/SKILL.md", None, Some("one\ntwo\n")).unwrap();

    assert_eq!(file.path, "a/SKILL.md");
    assert_eq!(file.old_path, None);
    assert_eq!(file.status, FileStatus::Added);
    assert!(!file.binary);
    assert_eq!((file.additions, file.deletions), (2, 0));
    assert_eq!(file.patch, "@@ -0,0 +1,2 @@\n+one\n+two\n");
}

#[test]
fn a_file_that_is_gone_shows_every_line_as_deleted() {
    let file = line_diff("a/SKILL.md", Some("one\ntwo\n"), None).unwrap();

    assert_eq!(file.status, FileStatus::Deleted);
    assert_eq!((file.additions, file.deletions), (0, 2));
    assert_eq!(file.patch, "@@ -1,2 +0,0 @@\n-one\n-two\n");
}

#[test]
fn equal_texts_and_two_missing_files_have_no_diff() {
    assert_eq!(line_diff("a", Some("same\n"), Some("same\n")), None);
    assert_eq!(line_diff("a", Some(""), Some("")), None);
    assert_eq!(line_diff("a", None, None), None);
}

#[test]
fn a_changed_line_is_shown_with_three_lines_of_context() {
    let old = numbered(10);
    let new = old.replace("l5\n", "L5\n");

    let file = line_diff("t.yaml", Some(&old), Some(&new)).unwrap();

    assert_eq!(file.status, FileStatus::Modified);
    assert_eq!((file.additions, file.deletions), (1, 1));
    assert_eq!(
        file.patch,
        "@@ -2,7 +2,7 @@\n l2\n l3\n l4\n-l5\n+L5\n l6\n l7\n l8\n"
    );
}

#[test]
fn changes_far_apart_are_two_hunks_and_close_ones_are_one() {
    let old = numbered(20);
    let far = old.replace("l2\n", "L2\n").replace("l19\n", "L19\n");
    let close = old.replace("l5\n", "L5\n").replace("l12\n", "L12\n");

    let far = line_diff("t", Some(&old), Some(&far)).unwrap();
    let close = line_diff("t", Some(&old), Some(&close)).unwrap();

    assert_eq!(
        far.patch,
        "@@ -1,5 +1,5 @@\n l1\n-l2\n+L2\n l3\n l4\n l5\n\
         @@ -16,5 +16,5 @@\n l16\n l17\n l18\n-l19\n+L19\n l20\n"
    );
    assert_eq!(close.patch.matches("@@ -").count(), 1, "{}", close.patch);
    assert!(
        close.patch.starts_with("@@ -2,14 +2,14 @@\n"),
        "{}",
        close.patch
    );
}

#[test]
fn an_inserted_line_leaves_the_others_untouched() {
    let file = line_diff("t", Some("a\nb\n"), Some("a\nx\nb\n")).unwrap();

    assert_eq!((file.additions, file.deletions), (1, 0));
    assert_eq!(file.patch, "@@ -1,2 +1,3 @@\n a\n+x\n b\n");
}

#[test]
fn a_file_that_became_empty_or_stopped_being_empty_is_modified() {
    let filled = line_diff("t", Some(""), Some("x\n")).unwrap();
    let emptied = line_diff("t", Some("x\n"), Some("")).unwrap();

    assert_eq!(filled.status, FileStatus::Modified);
    assert_eq!(filled.patch, "@@ -0,0 +1 @@\n+x\n");
    assert_eq!(emptied.patch, "@@ -1 +0,0 @@\n-x\n");
}

#[test]
fn a_missing_final_newline_is_a_change_and_is_marked_as_git_marks_it() {
    let file = line_diff("t", Some("a"), Some("a\n")).unwrap();
    let both = line_diff("t", Some("a\nb"), Some("a\nc")).unwrap();

    assert_eq!(
        file.patch,
        "@@ -1 +1 @@\n-a\n\\ No newline at end of file\n+a\n"
    );
    assert_eq!(
        both.patch,
        "@@ -1,2 +1,2 @@\n a\n-b\n\\ No newline at end of file\n+c\n\\ No newline at end of file\n"
    );
}

#[test]
fn the_patch_reads_back_as_the_counts_it_reports() {
    let old = numbered(30);
    let new = old.replace("l3\n", "").replace("l20\n", "l20\nextra\n");
    let file = line_diff("t", Some(&old), Some(&new)).unwrap();

    let text = format!("diff --git a/t b/t\n--- a/t\n+++ b/t\n{}", file.patch);
    let parsed = parse(&text);

    assert_eq!(parsed.len(), 1);
    assert_eq!(
        (parsed[0].additions, parsed[0].deletions),
        (file.additions, file.deletions)
    );
    assert_eq!((file.additions, file.deletions), (1, 1));
}

#[test]
fn two_texts_with_nothing_in_common_are_diffed_without_an_exhaustive_search() {
    let old = (0..6000).map(|n| format!("old {n}\n")).collect::<String>();
    let new = (0..6000).map(|n| format!("new {n}\n")).collect::<String>();

    let file = line_diff("t", Some(&old), Some(&new)).unwrap();

    assert_eq!((file.additions, file.deletions), (6000, 6000));
    assert!(file.patch.starts_with("@@ -1,6000 +1,6000 @@\n-old 0\n"));
}
