#!/usr/bin/env python3
"""Turn a real Claude Code session into an anonymized real fixture.

Usage:
    anonymise.py <session.jsonl> --out <projects-dir>

Reads the main transcript given as argument plus its sibling
``<sessionId>/subagents/agent-*.jsonl`` and ``.meta.json`` files (Claude
Code's on-disk layout, see ``crates/vibetrace-core/src/claude_code/mod.rs``),
and writes an anonymized copy under
``<projects-dir>/-Users-demo-code-real-session/``, same filenames.

Anonymization is an allowlist: every string is replaced by
``"<redacted N chars>"`` (N = its length) unless its key is on the allowlist
for the file it is found in, in which case it is kept verbatim. The ``cwd``
key is the one exception: kept but rewritten to a fixed anonymous path,
never verbatim. Numbers, booleans, ``null`` and object keys are always kept;
array lengths are always kept. Nothing here is Claude Code specific except
the constants below and the file layout in `main`: `redact` walks any JSON
value, so a second allowlist + layout (e.g. for oh-my-pi) can be added later
without touching it.

Python stdlib only (python3 >= 3.9). No automated tests: validate by running
it once on a real session and reading the output before committing it.
"""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path

# --- Claude Code specific: allowlists -------------------------------------

# Session transcript lines (main agent and subagents): kept verbatim if the
# string sits directly under one of these keys, at any depth.
SESSION_ALLOWLIST = frozenset(
    {
        "type",
        "subtype",
        "uuid",
        "parentUuid",
        "sessionId",
        "agentId",
        "isSidechain",
        "timestamp",
        "id",
        "role",
        "model",
        "name",
        "tool_use_id",
        "is_error",
    }
)

# Keys whose whole value is kept as-is, without recursing into it (so any
# string inside, e.g. usage.service_tier, is kept too).
SESSION_DEEP_KEEP = frozenset({"usage"})

# Keys whose string value is always replaced, never redacted-by-length nor
# kept verbatim: this is the real absolute path, so it gets a fixed
# placeholder instead.
SESSION_PATH_REWRITE = {"cwd": "/Users/demo/code/real-session"}

# `agent-<id>.meta.json`: written when a subagent starts, holds its type and
# the link to its parent. See `RawSubagentMeta` in raw.rs.
META_ALLOWLIST = frozenset({"agentType", "toolUseId", "parentAgentId", "spawnDepth"})

ANONYMOUS_PROJECT_DIR = "-Users-demo-code-real-session"


# --- Generic: redact any JSON value ----------------------------------------


def redact(value, allowlist, deep_keep=frozenset(), path_rewrite=None, key=None):
    """Return `value` with every string not on `allowlist` replaced by a
    length-only placeholder, keeping numbers/booleans/null/keys/array
    lengths untouched. `key` is the dict key `value` was found under, if
    any (None for list elements and the top-level value)."""
    path_rewrite = path_rewrite or {}
    if isinstance(value, dict):
        result = {}
        for k, v in value.items():
            if k in deep_keep:
                result[k] = v
            else:
                result[k] = redact(v, allowlist, deep_keep, path_rewrite, key=k)
        return result
    if isinstance(value, list):
        return [redact(v, allowlist, deep_keep, path_rewrite) for v in value]
    if isinstance(value, str):
        if key in path_rewrite:
            return path_rewrite[key]
        if key in allowlist:
            return value
        return f"<redacted {len(value)} chars>"
    return value


class NotAClaudeCodeSession(Exception):
    """Raised when the input does not look like a Claude Code transcript."""


def anonymise_jsonl_lines(text: str) -> str:
    """Anonymize one `.jsonl` transcript, line by line. Blank lines are kept
    as-is so the line count never changes; every other line must be a JSON
    object."""
    out_lines = []
    for line in text.splitlines():
        if line.strip() == "":
            out_lines.append("")
            continue
        try:
            obj = json.loads(line)
        except json.JSONDecodeError as err:
            raise NotAClaudeCodeSession(f"line is not valid JSON: {err}") from err
        if not isinstance(obj, dict):
            raise NotAClaudeCodeSession("line is not a JSON object")
        anonymised = redact(
            obj, SESSION_ALLOWLIST, SESSION_DEEP_KEEP, SESSION_PATH_REWRITE
        )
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
    anonymised = redact(obj, META_ALLOWLIST)
    return json.dumps(anonymised, sort_keys=True, ensure_ascii=False) + "\n"


def looks_like_claude_code_session(text: str) -> bool:
    """At least one non-blank line must be a JSON object with a string
    `type` and a string `sessionId`: the two fields every Claude Code line
    carries."""
    for line in text.splitlines():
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
