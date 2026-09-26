#!/usr/bin/env python3
"""Turn a real Claude Code or oh-my-pi session into an anonymized real fixture.

Usage:
    anonymise.py <session.jsonl> --out <output-root>

The format is auto-detected from the session file's own header, no flag
needed:

- Claude Code: reads the main transcript given as argument plus its sibling
  ``<sessionId>/subagents/agent-*.jsonl`` and ``.meta.json`` files (Claude
  Code's on-disk layout, see
  ``crates/vibetrace-core/src/claude_code/mod.rs``), and writes an
  anonymized copy under ``<output-root>/-Users-demo-code-real-session/``,
  same filenames. `<output-root>` is e.g. ``fixtures/claude-code/projects``.
- oh-my-pi: reads the main transcript given as argument plus every
  ``*.jsonl`` file found recursively under ``<stem>/`` (oh-my-pi's on-disk
  layout, see ``crates/vibetrace-core/src/omp/mod.rs``), and writes an
  anonymized copy under ``<output-root>/-Users-demo-code-real-omp-session/``,
  same relative paths. `<output-root>` is e.g. ``fixtures/omp/sessions``.

Anonymization is an allowlist, matched by **exact structural position**, not
by key name alone: a string is kept verbatim only at one of the specific
paths listed below (line type, `message.id`, a `tool_use` block's `name`,
`toolUseResult.agentId`, ...). Everywhere else, *every* string is replaced by
`"<redacted N chars>"` (N = its length), including inside tool inputs and
`toolUseResult`, even when it sits under a key like `name` or `id` that is
allowlisted elsewhere: the same key name means something else depending on
where it appears, so allowlisting by name alone would leak tool arguments
and tool results. `cwd` (both formats) and oh-my-pi's `parentSession` are
the exceptions kept-but-rewritten: never verbatim, always replaced by a
fixed anonymous path.

Numbers, booleans, `null` and object keys are always kept; array lengths are
always kept. `deep_redact` is the only format-agnostic part: it walks any
JSON value and redacts every string in it, with no exceptions. Every other
function here encodes where one format's allowlist allows an exception to
that default, so a second file layout + set of exceptions (oh-my-pi, added
after Claude Code) never touches `deep_redact`, just adds its own section.

Python stdlib only (python3 >= 3.9). No automated tests: validate by running
it once on a real session and reading the output before committing it.
"""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path

ANONYMOUS_PROJECT_DIR = "-Users-demo-code-real-session"
ANONYMOUS_CWD = "/Users/demo/code/real-session"

# Kept verbatim at the root of every transcript line (main or subagent).
# See `RawEntry` in raw.rs.
ROOT_KEEP = frozenset(
    {"type", "subtype", "uuid", "parentUuid", "sessionId", "agentId", "isSidechain", "timestamp"}
)

# Kept verbatim directly under `message`. See `RawMessage` in raw.rs.
# `usage` is handled separately: its whole subtree is kept, not just a
# string directly under that key.
MESSAGE_KEEP = frozenset({"id", "role", "model"})

# `message.content[]` blocks tagged `tool_use`: `input` is arbitrary tool
# arguments and is never on any allowlist. See `RawBlock` in raw.rs.
TOOL_USE_KEEP = frozenset({"type", "id", "name"})

# `message.content[]` blocks tagged `tool_result`. `is_error` is a bool,
# already kept regardless of key.
TOOL_RESULT_KEEP = frozenset({"type", "tool_use_id"})

# Every other content block (text, thinking, image, ...): only the tag
# itself is structural.
OTHER_BLOCK_KEEP = frozenset({"type"})

# `agent-<id>.meta.json`: written when a subagent starts, holds its type and
# the link to its parent. See `RawSubagentMeta` in raw.rs. Flat file, no
# nesting to worry about.
META_KEEP = frozenset({"agentType", "toolUseId", "parentAgentId", "spawnDepth"})


class NotAClaudeCodeSession(Exception):
    """Raised when the input does not look like a Claude Code transcript."""


class NotAnOmpSession(Exception):
    """Raised when the input does not look like an oh-my-pi transcript."""


# --- Generic: redact any JSON value, no exceptions -------------------------


def deep_redact(value):
    """Replace every string anywhere in `value` by a length-only
    placeholder. Numbers/booleans/null, object keys and array lengths are
    untouched. Format-agnostic: knows nothing about field names."""
    if isinstance(value, dict):
        return {k: deep_redact(v) for k, v in value.items()}
    if isinstance(value, list):
        return [deep_redact(v) for v in value]
    if isinstance(value, str):
        return f"<redacted {len(value)} chars>"
    return value


def keep_only(value, keep_keys):
    """Like `deep_redact`, except a string directly under a key in
    `keep_keys` is kept verbatim instead. Only looks at this dict's own
    keys, not deeper: callers recurse explicitly where a nested structure
    needs its own rules."""
    if not isinstance(value, dict):
        return deep_redact(value)
    result = {}
    for k, v in value.items():
        if k in keep_keys and isinstance(v, str):
            result[k] = v
        else:
            result[k] = deep_redact(v)
    return result


# --- Claude Code specific: where the allowlist applies ----------------------


def redact_content_block(block):
    if not isinstance(block, dict):
        return deep_redact(block)
    block_type = block.get("type")
    if block_type == "tool_use":
        result = keep_only(block, TOOL_USE_KEEP)
        if "input" in block:
            result["input"] = deep_redact(block["input"])
        return result
    if block_type == "tool_result":
        return keep_only(block, TOOL_RESULT_KEEP)
    return keep_only(block, OTHER_BLOCK_KEEP)


def redact_content(content):
    if isinstance(content, list):
        return [redact_content_block(block) for block in content]
    return deep_redact(content)


def redact_message(message):
    if not isinstance(message, dict):
        return deep_redact(message)
    result = {}
    for k, v in message.items():
        if k == "usage":
            result[k] = v  # whole subtree kept verbatim, incl. its strings.
        elif k == "content":
            result[k] = redact_content(v)
        elif k in MESSAGE_KEEP and isinstance(v, str):
            result[k] = v
        else:
            result[k] = deep_redact(v)
    return result


def redact_tool_use_result(tool_use_result):
    """Only `agentId` (the subagent it spawned) is kept; everything else in
    here (prompt, transcript excerpt, resolved model, ...) is real content."""
    return keep_only(tool_use_result, frozenset({"agentId"}))


def redact_line(line: dict) -> dict:
    result = {}
    for k, v in line.items():
        if k == "cwd" and isinstance(v, str):
            result[k] = ANONYMOUS_CWD
        elif k == "message":
            result[k] = redact_message(v)
        elif k == "toolUseResult":
            result[k] = redact_tool_use_result(v)
        elif k in ROOT_KEEP and isinstance(v, str):
            result[k] = v
        else:
            result[k] = deep_redact(v)
    return result


def redact_meta(meta: dict) -> dict:
    return keep_only(meta, META_KEEP)


# --- oh-my-pi specific: where the allowlist applies -------------------------

ANONYMOUS_OMP_BUCKET = "-Users-demo-code-real-omp-session"
ANONYMOUS_OMP_CWD = "/Users/demo/code/real-omp-session"
# oh-my-pi's session header carries `parentSession`, the path to the parent
# session's own file, on a subagent's header. It is a real filesystem path
# just like `cwd`, so it gets the same treatment: never verbatim, always
# this fixed placeholder.
ANONYMOUS_OMP_PARENT_SESSION = (
    "/Users/demo/.omp/agent/sessions/"
    "-Users-demo-code-real-omp-session/"
    "2000-01-01T00-00-00-000Z_00000000-0000-4000-8000-000000000000.jsonl"
)

# Kept verbatim on the session header line (`{"type":"session",...}`). See
# `RawSession` in omp/raw.rs. `cwd` and `parentSession` are handled
# separately: rewritten, never verbatim.
OMP_HEADER_KEEP = frozenset({"type", "version", "id", "timestamp"})

# Kept verbatim on every entry (`SessionEntryBase`: structural, not
# content). See `RawEntry` in omp/raw.rs.
OMP_ENTRY_BASE_KEEP = frozenset({"type", "id", "parentId", "timestamp"})

# Kept verbatim directly under a `"type":"message"` entry's `message`: all
# structural or enum-like. See `RawMessage` / `RawAssistantMessage` /
# `RawToolResultMessage` in omp/raw.rs. `usage` and `content` are handled
# separately.
OMP_MESSAGE_KEEP = frozenset(
    {"role", "provider", "model", "stopReason", "toolCallId", "toolName", "isError"}
)

# `message.content[]` blocks tagged `toolCall`: `arguments` is arbitrary
# tool arguments and is never on any allowlist. See `RawBlock` in
# omp/raw.rs.
OMP_TOOL_CALL_BLOCK_KEEP = frozenset({"type", "id", "name"})

# Every other content block (`text`, `thinking`, ...): only the tag itself
# is structural.
OMP_OTHER_BLOCK_KEEP = frozenset({"type"})

# `message.details.progress[]` entries (on a `toolName: "task"` result):
# `index` (int, always kept) and these three strings are structural ids and
# enum-like status, not content.
OMP_PROGRESS_ENTRY_KEEP = frozenset({"id", "agent", "status"})


def redact_omp_content_block(block):
    if not isinstance(block, dict):
        return deep_redact(block)
    if block.get("type") == "toolCall":
        result = keep_only(block, OMP_TOOL_CALL_BLOCK_KEEP)
        if "arguments" in block:
            result["arguments"] = deep_redact(block["arguments"])
        return result
    return keep_only(block, OMP_OTHER_BLOCK_KEEP)


def redact_omp_content(content):
    if isinstance(content, list):
        return [redact_omp_content_block(block) for block in content]
    return deep_redact(content)


def redact_omp_progress_entry(entry):
    return keep_only(entry, OMP_PROGRESS_ENTRY_KEEP)


def redact_omp_details(details):
    """`message.details` on a `toolResult` message, especially a `task`
    result: only `progress[].{index,id,agent,status}` is structural, e.g.
    free-text `recentOutput`/`resultText` is real content."""
    if not isinstance(details, dict):
        return deep_redact(details)
    result = {}
    for k, v in details.items():
        if k == "progress" and isinstance(v, list):
            result[k] = [redact_omp_progress_entry(entry) for entry in v]
        else:
            result[k] = deep_redact(v)
    return result


def redact_omp_message(message):
    if not isinstance(message, dict):
        return deep_redact(message)
    result = {}
    for k, v in message.items():
        if k == "usage":
            result[k] = v  # numbers only (see RawUsage): nothing to redact.
        elif k == "content":
            result[k] = redact_omp_content(v)
        elif k == "details":
            result[k] = redact_omp_details(v)
        elif k in OMP_MESSAGE_KEEP and isinstance(v, str):
            result[k] = v
        else:
            result[k] = deep_redact(v)
    return result


def redact_omp_header(header: dict) -> dict:
    result = {}
    for k, v in header.items():
        if k == "cwd" and isinstance(v, str):
            result[k] = ANONYMOUS_OMP_CWD
        elif k == "parentSession" and isinstance(v, str):
            result[k] = ANONYMOUS_OMP_PARENT_SESSION
        elif k in OMP_HEADER_KEEP and isinstance(v, str):
            result[k] = v
        else:
            result[k] = deep_redact(v)
    return result


def redact_omp_entry(entry: dict) -> dict:
    """Every non-header line. `"type":"message"` entries get the
    `message`-specific treatment above; every other entry type
    (`model_change`, `compaction`, `branch_summary`, `reset_boundary`,
    `custom`, `custom_message`, `label`, `title_change`, `ttsr_injection`,
    `credential_pin`, `session_init`, `mode_change`, the `title` slot, ...)
    is out of scope for the adapter (it only reads `message` entries), so no
    per-type allowlist: keep the base fields, deep-redact the rest, just so
    the file stays realistic JSONL with no real content."""
    result = {}
    for k, v in entry.items():
        if k == "message" and entry.get("type") == "message":
            result[k] = redact_omp_message(v)
        elif k in OMP_ENTRY_BASE_KEEP and isinstance(v, str):
            result[k] = v
        else:
            result[k] = deep_redact(v)
    return result


def redact_omp_line(line: dict) -> dict:
    if line.get("type") == "session":
        return redact_omp_header(line)
    return redact_omp_entry(line)


# --- File-level: JSONL lines, validation, layout ----------------------------


def split_jsonl(text: str) -> list[str]:
    """Split on literal `\\n` only (never `str.splitlines`, which also cuts
    on U+2028/U+2029/U+0085 and other unicode separators that can appear
    inside a JSON string value and would wrongly split it in two)."""
    lines = text.split("\n")
    if lines and lines[-1] == "":
        lines.pop()  # trailing newline, not an extra blank line.
    return lines


def anonymise_jsonl_lines(text: str) -> str:
    """Anonymize one Claude Code `.jsonl` transcript, line by line. Blank
    lines are kept as-is so the line count never changes; every other line
    must be a JSON object."""
    out_lines = []
    for line in split_jsonl(text):
        if line.strip() == "":
            out_lines.append("")
            continue
        try:
            obj = json.loads(line)
        except json.JSONDecodeError as err:
            raise NotAClaudeCodeSession(f"line is not valid JSON: {err}") from err
        if not isinstance(obj, dict):
            raise NotAClaudeCodeSession("line is not a JSON object")
        anonymised = redact_line(obj)
        out_lines.append(json.dumps(anonymised, sort_keys=True, ensure_ascii=False))
    return "\n".join(out_lines) + "\n"


def anonymise_meta_json(text: str) -> str:
    """Anonymize one `agent-<id>.meta.json` file (a single JSON object, not
    JSONL)."""
    try:
        obj = json.loads(text)
    except json.JSONDecodeError as err:
        raise NotAClaudeCodeSession(f"meta file is not valid JSON: {err}") from err
    if not isinstance(obj, dict):
        raise NotAClaudeCodeSession("meta file is not a JSON object")
    anonymised = redact_meta(obj)
    return json.dumps(anonymised, sort_keys=True, ensure_ascii=False) + "\n"


def anonymise_omp_jsonl_lines(text: str) -> str:
    """Anonymize one oh-my-pi `.jsonl` transcript, line by line. Blank lines
    are kept as-is so the line count never changes; every other line must
    be a JSON object."""
    out_lines = []
    for line in split_jsonl(text):
        if line.strip() == "":
            out_lines.append("")
            continue
        try:
            obj = json.loads(line)
        except json.JSONDecodeError as err:
            raise NotAnOmpSession(f"line is not valid JSON: {err}") from err
        if not isinstance(obj, dict):
            raise NotAnOmpSession("line is not a JSON object")
        anonymised = redact_omp_line(obj)
        out_lines.append(json.dumps(anonymised, sort_keys=True, ensure_ascii=False))
    return "\n".join(out_lines) + "\n"


def looks_like_claude_code_session(text: str) -> bool:
    """At least one non-blank line must be a JSON object with a string
    `type` and a string `sessionId`: the two fields every Claude Code line
    carries."""
    for line in split_jsonl(text):
        if line.strip() == "":
            continue
        try:
            obj = json.loads(line)
        except json.JSONDecodeError:
            continue
        if (
            isinstance(obj, dict)
            and isinstance(obj.get("type"), str)
            and isinstance(obj.get("sessionId"), str)
        ):
            return True
    return False


def looks_like_omp_session(text: str) -> bool:
    """At least one non-blank line must be a JSON object with
    `type == "session"` and an integer `version`: the header oh-my-pi
    writes once per file, and what tells it apart from a Claude Code
    transcript (see `session_header` in omp/mod.rs)."""
    for line in split_jsonl(text):
        if line.strip() == "":
            continue
        try:
            obj = json.loads(line)
        except json.JSONDecodeError:
            continue
        if not isinstance(obj, dict) or obj.get("type") != "session":
            continue
        version = obj.get("version")
        if isinstance(version, int) and not isinstance(version, bool):
            return True
    return False


def build_outputs(session_path: Path) -> dict[str, str]:
    """Reads `session_path` and its sibling subagents, validates and
    anonymizes everything in memory. Returns `{relative_output_path:
    content}`, or raises `NotAClaudeCodeSession` without touching disk."""
    if session_path.suffix != ".jsonl":
        raise NotAClaudeCodeSession(f"{session_path} is not a .jsonl file")

    text = session_path.read_text(encoding="utf-8")
    if not looks_like_claude_code_session(text):
        raise NotAClaudeCodeSession(
            f"{session_path} has no line with a Claude Code "
            "`type` and `sessionId`"
        )

    session_id = session_path.stem
    outputs = {f"{session_id}.jsonl": anonymise_jsonl_lines(text)}

    subagents_dir = session_path.parent / session_id / "subagents"
    if subagents_dir.is_dir():
        for jsonl_path in sorted(subagents_dir.glob("agent-*.jsonl")):
            rel = f"{session_id}/subagents/{jsonl_path.name}"
            outputs[rel] = anonymise_jsonl_lines(
                jsonl_path.read_text(encoding="utf-8")
            )
            meta_path = jsonl_path.with_suffix("").with_suffix(".meta.json")
            if meta_path.is_file():
                rel_meta = f"{session_id}/subagents/{meta_path.name}"
                outputs[rel_meta] = anonymise_meta_json(
                    meta_path.read_text(encoding="utf-8")
                )

    return outputs


def collect_omp_jsonl_files(dir_path: Path) -> list[Path]:
    """Every `*.jsonl` file found recursively under `dir_path`, at any
    depth (nested subagents live in `<stem>/<ParentId>/<ParentId>.<ChildId>
    .jsonl`), sorted. Every other file (`.md`, `.json`, `.log`,
    `.tombstone`, `.lock.os`) is skipped, never read: `Path.suffix` only
    matches a real trailing `.jsonl`. Mirrors `subagent_files` /
    `collect_jsonl_files` in `omp/mod.rs`."""
    files = []
    for entry in sorted(dir_path.iterdir()):
        if entry.is_dir():
            files.extend(collect_omp_jsonl_files(entry))
        elif entry.is_file() and entry.suffix == ".jsonl":
            files.append(entry)
    return files


def build_omp_outputs(session_path: Path) -> dict[str, str]:
    """Reads `session_path` and every subagent `.jsonl` found recursively
    under `<stem>/`, validates and anonymizes everything in memory. Returns
    `{relative_output_path: content}`, or raises `NotAnOmpSession` without
    touching disk."""
    if session_path.suffix != ".jsonl":
        raise NotAnOmpSession(f"{session_path} is not a .jsonl file")

    text = session_path.read_text(encoding="utf-8")
    if not looks_like_omp_session(text):
        raise NotAnOmpSession(
            f"{session_path} has no `{{\"type\":\"session\",\"version\":<int>,...}}` line"
        )

    stem = session_path.stem
    outputs = {f"{stem}.jsonl": anonymise_omp_jsonl_lines(text)}

    subagents_dir = session_path.parent / stem
    if subagents_dir.is_dir():
        for jsonl_path in collect_omp_jsonl_files(subagents_dir):
            rel = jsonl_path.relative_to(session_path.parent).as_posix()
            outputs[rel] = anonymise_omp_jsonl_lines(
                jsonl_path.read_text(encoding="utf-8")
            )

    return outputs


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("session", type=Path, help="path to the main session .jsonl")
    parser.add_argument(
        "--out",
        type=Path,
        required=True,
        help="output root for the detected format: a Claude Code "
        "projects directory (e.g. fixtures/claude-code/projects) or an "
        "oh-my-pi sessions directory (e.g. fixtures/omp/sessions)",
    )
    args = parser.parse_args(argv)

    if args.session.suffix != ".jsonl":
        print(f"error: {args.session} is not a .jsonl file", file=sys.stderr)
        return 1

    try:
        text = args.session.read_text(encoding="utf-8")
    except OSError as err:
        print(f"error: {err}", file=sys.stderr)
        return 1

    if looks_like_omp_session(text):
        try:
            outputs = build_omp_outputs(args.session)
        except (NotAnOmpSession, OSError) as err:
            print(f"error: {err}", file=sys.stderr)
            return 1
        out_dir = args.out / ANONYMOUS_OMP_BUCKET
    elif looks_like_claude_code_session(text):
        try:
            outputs = build_outputs(args.session)
        except (NotAClaudeCodeSession, OSError) as err:
            print(f"error: {err}", file=sys.stderr)
            return 1
        out_dir = args.out / ANONYMOUS_PROJECT_DIR
    else:
        print(
            f"error: {args.session} looks like neither a Claude Code "
            "session (no line with `type` + `sessionId`) nor an oh-my-pi "
            'one (no `{"type":"session","version":<int>,...}` line)',
            file=sys.stderr,
        )
        return 1

    for rel_path, content in outputs.items():
        dest = out_dir / rel_path
        dest.parent.mkdir(parents=True, exist_ok=True)
        dest.write_text(content, encoding="utf-8")
    print(f"wrote {len(outputs)} file(s) to {out_dir}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
