//! `diff::parse` on synthetic `git diff` outputs written as values (milestone
//! 6e, spec #177): the files changed, their statuses and counts, and the
//! patch each one keeps.
//!
//! Snapshots fix the parsed files: first run or intended change,
//! `cargo insta review` to accept them.

use vibetrace_core::diff::parse;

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
