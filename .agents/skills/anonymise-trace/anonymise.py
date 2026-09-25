#!/usr/bin/env python3
"""Turn a real Claude Code session into an anonymized real fixture.

Usage:
    anonymise.py <session.jsonl> --out <projects-dir>

Reads the main transcript given as argument plus its sibling
``<sessionId>/subagents/agent-*.jsonl`` and ``.meta.json`` files (Claude
Code's on-disk layout, see ``crates/vibetrace-core/src/claude_code/mod.rs``),
and writes an anonymized copy under
``<projects-dir>/-Users-demo-code-real-session/``, same filenames.

Anonymization is an allowlist, matched by **exact structural position**, not
by key name alone: a string is kept verbatim only at one of the specific
paths listed below (line type, `message.id`, a `tool_use` block's `name`,
`toolUseResult.agentId`, ...). Everywhere else, *every* string is replaced by
`"<redacted N chars>"` (N = its length), including inside tool inputs and
`toolUseResult`, even when it sits under a key like `name` or `id` that is
allowlisted elsewhere: the same key name means something else depending on
where it appears, so allowlisting by name alone would leak tool arguments
and tool results. The `cwd` key is the one exception kept-but-rewritten:
never verbatim, always replaced by a fixed anonymous path.

Numbers, booleans, `null` and object keys are always kept; array lengths are
always kept. `deep_redact` is the only Claude-Code-agnostic part: it walks
any JSON value and redacts every string in it, with no exceptions. Every
other function here encodes where Claude Code's format allows an exception
to that default, so a second file layout + set of exceptions (e.g. for
oh-my-pi) can be added later without touching `deep_redact`.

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


# --- Generic: redact any JSON value, no exceptions -------------------------


def deep_redact(value):
    """Replace every string anywhere in `value` by a length-only
    placeholder. Numbers/booleans/null, object keys and array lengths are
    untouched. Claude-Code-agnostic: knows nothing about field names."""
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
    """Anonymize one `.jsonl` transcript, line by line. Blank lines are kept
    as-is so the line count never changes; every other line must be a JSON
    object."""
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


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("session", type=Path, help="path to the main session .jsonl")
    parser.add_argument(
        "--out",
        type=Path,
        required=True,
        help="Claude Code projects directory to write the real fixture into "
        "(e.g. fixtures/claude-code/projects)",
    )
    args = parser.parse_args(argv)

    try:
        outputs = build_outputs(args.session)
    except NotAClaudeCodeSession as err:
        print(f"error: {err}", file=sys.stderr)
        return 1
    except OSError as err:
        print(f"error: {err}", file=sys.stderr)
        return 1

    project_dir = args.out / ANONYMOUS_PROJECT_DIR
    for rel_path, content in outputs.items():
        dest = project_dir / rel_path
        dest.parent.mkdir(parents=True, exist_ok=True)
        dest.write_text(content, encoding="utf-8")
    print(f"wrote {len(outputs)} file(s) to {project_dir}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
