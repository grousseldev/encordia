#!/usr/bin/env python3
"""Turn a real Claude Code, oh-my-pi, OpenCode or Copilot CLI session into an anonymized real fixture.

Usage:
    anonymise.py <session.jsonl> --out <output-root>
    anonymise.py <opencode.db> --session <root ses_... id> --out fixtures/opencode

The format is auto-detected from the input itself, no mode flag: a SQLite
database (its magic header) is OpenCode's, a transcript is read for its own
header:

- Claude Code: reads the main transcript given as argument plus its sibling
  ``<sessionId>/subagents/agent-*.jsonl`` and ``.meta.json`` files (Claude
  Code's on-disk layout, see
  ``crates/encordia-core/src/claude_code/mod.rs``), and writes an
  anonymized copy under ``<output-root>/-Users-demo-code-real-session/``,
  same filenames. `<output-root>` is e.g. ``fixtures/claude-code/projects``.
- oh-my-pi: reads the main transcript given as argument plus every
  ``*.jsonl`` file found recursively under ``<stem>/`` (oh-my-pi's on-disk
  layout, see ``crates/encordia-core/src/omp/mod.rs``), and writes an
  anonymized copy under ``<output-root>/-Users-demo-code-real-omp-session/``,
  same relative paths. `<output-root>` is e.g. ``fixtures/omp/sessions``.
- OpenCode: opens ``opencode.db`` read only (``mode=ro``), reads the root
  session ``--session`` and every descendant by ``parent_id`` from the v2
  tables ``session_v2`` and ``session_message`` (see
  ``crates/encordia-core/src/opencode/``), and writes SQL text,
  ``<output-root>/real-session.sql``, that the tests load into a temporary
  database (no binary ``.db``). Run it on a copy of the database when it must
  stay byte-for-byte untouched (SQLite may update the ``-shm`` sidecar).

- Copilot CLI: reads the ``events.jsonl`` given as argument (Copilot CLI's
  on-disk layout, ``~/.copilot/session-state/<uuid>/events.jsonl``) and
  writes an anonymized copy to ``<output-root>/real-session/events.jsonl``.
  `<output-root>` is ``fixtures/copilot``.

Anonymization is an allowlist, matched by **exact structural position**, not
by key name alone: a string is kept verbatim only at one of the specific
paths listed below (line type, `message.id`, a `tool_use` block's `name`,
`toolUseResult.agentId`, ...). Everywhere else, *every* non-empty string is
replaced by `"<redacted N chars>"` (N = its length; an empty string stays
empty: it hides nothing), including inside tool inputs and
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
import sqlite3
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
# string directly under that key. `stop_reason` is the end of an Agent turn
# (ADR 0048): it keeps the fixture's `turn`.
MESSAGE_KEEP = frozenset({"id", "role", "model", "stop_reason"})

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
    """Replace every non-empty string anywhere in `value` by a length-only
    placeholder; an empty string stays empty (it hides nothing, and a
    placeholder would turn it into content the real data never had, e.g. a
    Thinking entry for an empty reasoning block). Numbers/booleans/null,
    object keys and array lengths are untouched. Format-agnostic: knows
    nothing about field names."""
    if isinstance(value, dict):
        return {k: deep_redact(v) for k, v in value.items()}
    if isinstance(value, list):
        return [deep_redact(v) for v in value]
    if isinstance(value, str):
        return f"<redacted {len(value)} chars>" if value else ""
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


# --- OpenCode ----------------------------------------------------------------
#
# The Session store of OpenCode is a SQLite database, not a directory of
# files: the input is its `opencode.db` plus the id of one root session, and
# the output is SQL text (one file, no binary `.db`) that the tests load into
# a temporary database. Only the two v2 tables encordia reads are written
# (see `crates/encordia-core/src/opencode/`).

ANONYMOUS_OPENCODE_FILE = "real-session.sql"
ANONYMOUS_OPENCODE_DIRECTORY = "/Users/demo/code/real-opencode-session"
ANONYMOUS_OPENCODE_PROJECT_ID = "prj_demo"

SQLITE_MAGIC = b"SQLite format 3\x00"

# `session_v2` columns whose string is kept verbatim: ids, the fork columns,
# the OpenCode version, the agent type and the idle outcome. `project_id`
# (a hash of the repository) and `directory` are rewritten, `model` is
# handled by `redact_opencode_model`, every other string (slug, title, path,
# JSON columns, ...) is redacted.
OPENCODE_SESSION_KEEP = frozenset(
    {"id", "parent_id", "fork_session_id", "fork_boundary", "version", "agent", "idle_outcome"}
)

# Kept verbatim directly under a message's `data`: structural or enum-like.
# See `RawAssistant` / `RawShell` / `RawCompaction` in opencode/raw.rs.
# `model`, `previous` and `content` are handled separately; `text`,
# `command`, `summary`, `output`, `snapshot`, `files` and every other key are
# content and are redacted.
OPENCODE_DATA_KEEP = frozenset(
    {"agent", "finish", "rawFinish", "outcome", "status", "shellID"}
)

# `model` / `previous` objects: the model and provider ids and the variant.
OPENCODE_MODEL_KEEP = frozenset({"id", "providerID", "variant"})

# `data.content[]` blocks tagged `tool`: its id (the provider's) and its
# tool name. `state.input` is arbitrary tool arguments and is never on any
# allowlist, except the `agent` of a `subagent` call (the Subagent's type).
OPENCODE_TOOL_BLOCK_KEEP = frozenset({"type", "id", "name"})

# `data.content[].state.metadata`: the link of a `subagent` call to the
# session it spawned, and the call's status.
OPENCODE_TOOL_METADATA_KEEP = frozenset({"sessionID", "status"})

# Every other block (`text`, `reasoning`, ...): only the tag is structural.
OPENCODE_OTHER_BLOCK_KEEP = frozenset({"type"})

# The tables as OpenCode v2 creates them, minus the foreign key of
# `session_v2` to OpenCode's `project` table (never read by encordia); the
# same text as `fixtures/opencode/session-tree.sql`.
OPENCODE_SCHEMA_SQL = """CREATE TABLE `session_v2` (
  `id` text PRIMARY KEY,
  `project_id` text NOT NULL,
  `workspace_id` text,
  `parent_id` text,
  `fork_session_id` text,
  `fork_boundary` text,
  `slug` text NOT NULL,
  `directory` text NOT NULL,
  `path` text,
  `title` text,
  `version` text NOT NULL,
  `share_url` text,
  `summary_additions` integer,
  `summary_deletions` integer,
  `summary_files` integer,
  `summary_diffs` text,
  `metadata` text,
  `cost` real DEFAULT 0 NOT NULL,
  `tokens_input` integer DEFAULT 0 NOT NULL,
  `tokens_output` integer DEFAULT 0 NOT NULL,
  `tokens_reasoning` integer DEFAULT 0 NOT NULL,
  `tokens_cache_read` integer DEFAULT 0 NOT NULL,
  `tokens_cache_write` integer DEFAULT 0 NOT NULL,
  `revert` text,
  `permission` text,
  `agent` text,
  `model` text,
  `time_created` integer NOT NULL,
  `time_updated` integer NOT NULL,
  `time_idle` integer,
  `time_viewed` integer,
  `idle_outcome` text,
  `time_compacting` integer,
  `time_archived` integer,
  `time_suspended` integer,
  `resume_attempts` integer DEFAULT 0 NOT NULL
);
CREATE INDEX `session_v2_project_idx` ON `session_v2` (`project_id`);
CREATE INDEX `session_v2_parent_idx` ON `session_v2` (`parent_id`);

CREATE TABLE `session_message` (
  `id` text PRIMARY KEY,
  `session_id` text NOT NULL,
  `type` text NOT NULL,
  `seq` integer NOT NULL,
  `time_created` integer NOT NULL,
  `time_updated` integer NOT NULL,
  `data` text NOT NULL,
  CONSTRAINT `fk_session_message_session_id_session_v2_id_fk` FOREIGN KEY (`session_id`) REFERENCES `session_v2`(`id`) ON DELETE CASCADE
);
CREATE UNIQUE INDEX `session_message_session_seq_idx` ON `session_message` (`session_id`,`seq`);
"""


class NotAnOpenCodeSession(Exception):
    pass


def looks_like_opencode_db(path: Path) -> bool:
    """A SQLite database, by its 16-byte magic header: what tells
    `opencode.db` apart from a `.jsonl` transcript."""
    try:
        with path.open("rb") as handle:
            return handle.read(len(SQLITE_MAGIC)) == SQLITE_MAGIC
    except OSError:
        return False


def redact_opencode_model(value):
    """`data.model`, `data.previous` (objects) and `session_v2.model` (the
    same object as JSON text): only the ids and the variant are kept."""
    if isinstance(value, str):
        try:
            parsed = json.loads(value)
        except json.JSONDecodeError:
            return deep_redact(value)
        return compact_json(redact_opencode_model(parsed))
    return keep_only(value, OPENCODE_MODEL_KEEP)


def compact_json(value) -> str:
    return json.dumps(value, separators=(",", ":"), ensure_ascii=False)


def redact_opencode_tool_state(state, tool_name):
    if not isinstance(state, dict):
        return deep_redact(state)
    result = {}
    for key, value in state.items():
        if key == "status" and isinstance(value, str):
            result[key] = value
        elif key == "metadata" and isinstance(value, dict):
            result[key] = keep_only(value, OPENCODE_TOOL_METADATA_KEEP)
        elif key == "input" and tool_name == "subagent" and isinstance(value, dict):
            result[key] = keep_only(value, frozenset({"agent"}))
        elif key == "content" and isinstance(value, list):
            # The result's blocks keep their tag (`text`), nothing else.
            result[key] = [keep_only(block, OPENCODE_OTHER_BLOCK_KEEP) for block in value]
        else:
            result[key] = deep_redact(value)
    return result


def redact_opencode_block(block):
    if not isinstance(block, dict):
        return deep_redact(block)
    if block.get("type") != "tool":
        return keep_only(block, OPENCODE_OTHER_BLOCK_KEEP)
    result = {}
    for key, value in block.items():
        if key in OPENCODE_TOOL_BLOCK_KEEP and isinstance(value, str):
            result[key] = value
        elif key == "state":
            result[key] = redact_opencode_tool_state(value, block.get("name"))
        else:
            result[key] = deep_redact(value)
    return result


def redact_opencode_data(text: str) -> str:
    """A message's `data` (OpenCode's own JSON text). A `data` that is not
    JSON is kept as a redacted string, so the unreadable record stays
    unreadable."""
    try:
        data = json.loads(text)
    except json.JSONDecodeError:
        return deep_redact(text)
    if not isinstance(data, dict):
        return compact_json(deep_redact(data))
    result = {}
    for key, value in data.items():
        if key in OPENCODE_DATA_KEEP and isinstance(value, str):
            result[key] = value
        elif key in ("model", "previous") and isinstance(value, dict):
            result[key] = redact_opencode_model(value)
        elif key == "content" and isinstance(value, list):
            result[key] = [redact_opencode_block(block) for block in value]
        else:
            result[key] = deep_redact(value)
    return compact_json(result)


def redact_opencode_text_column(value: str) -> str:
    """A free text column of `session_v2` (slug, title, path, JSON
    columns, ...): JSON keeps its shape, anything else is one placeholder."""
    try:
        parsed = json.loads(value)
    except json.JSONDecodeError:
        return deep_redact(value)
    if isinstance(parsed, (dict, list)):
        return compact_json(deep_redact(parsed))
    return deep_redact(value)


def redact_opencode_session_value(column: str, value):
    if not isinstance(value, str):
        return value
    if column in OPENCODE_SESSION_KEEP:
        return value
    if column == "project_id":
        return ANONYMOUS_OPENCODE_PROJECT_ID
    if column == "directory":
        return ANONYMOUS_OPENCODE_DIRECTORY
    if column == "model":
        return redact_opencode_model(value)
    return redact_opencode_text_column(value)


def sql_literal(value) -> str:
    if value is None:
        return "NULL"
    if isinstance(value, bool):
        return "1" if value else "0"
    if isinstance(value, int):
        return str(value)
    if isinstance(value, float):
        return repr(value)
    if isinstance(value, str):
        return "'" + value.replace("'", "''") + "'"
    raise NotAnOpenCodeSession(f"unexpected {type(value).__name__} value in the database")


def sql_insert(table: str, columns: list[str], rows: list[list]) -> str:
    names = ", ".join(f"`{column}`" for column in columns)
    values = ",\n".join(
        "  (" + ", ".join(sql_literal(value) for value in row) + ")" for row in rows
    )
    return f"INSERT INTO `{table}` ({names})\nVALUES\n{values};\n"


def opencode_root_ids(conn) -> list[str]:
    return [
        row[0]
        for row in conn.execute(
            "SELECT id FROM session_v2 WHERE parent_id IS NULL ORDER BY time_created"
        )
    ]


def build_opencode_output(db_path: Path, root_id: str | None) -> str:
    """Reads one root session tree (the root and every descendant by
    `parent_id`) from `db_path`, opened read only, and returns the
    anonymized SQL text. Raises `NotAnOpenCodeSession` without writing."""
    if not looks_like_opencode_db(db_path):
        raise NotAnOpenCodeSession(f"{db_path} is not a SQLite database")
    # `mode=ro`, never `immutable=1`: OpenCode's service keeps the newest rows
    # in the WAL file, which an immutable open would not see. SQLite may still
    # create or update the `-shm` sidecar, as for any reader of a WAL database.
    conn = sqlite3.connect(f"file:{db_path}?mode=ro", uri=True, timeout=1.0)
    try:
        conn.execute("PRAGMA query_only = 1")
        try:
            roots = opencode_root_ids(conn)
        except sqlite3.DatabaseError as err:
            raise NotAnOpenCodeSession(
                f"{db_path} has no OpenCode v2 `session_v2` table ({err})"
            ) from err
        if root_id is None:
            raise NotAnOpenCodeSession(
                "pass the root session with --session; root sessions: "
                + (", ".join(roots) if roots else "none")
            )
        if root_id not in roots:
            raise NotAnOpenCodeSession(
                f"{root_id} is not a root session (no such id, or it has a "
                "parent_id: pass its root); root sessions: "
                + (", ".join(roots) if roots else "none")
            )

        # The tree, root first, then each level in creation order.
        tree = [root_id]
        queue = [root_id]
        while queue:
            parent = queue.pop(0)
            children = [
                row[0]
                for row in conn.execute(
                    "SELECT id FROM session_v2 WHERE parent_id = ? ORDER BY time_created, id",
                    (parent,),
                )
            ]
            tree.extend(children)
            queue.extend(children)

        marks = ",".join("?" for _ in tree)
        cursor = conn.execute(
            f"SELECT * FROM session_v2 WHERE id IN ({marks})", tree
        )
        session_columns = [column[0] for column in cursor.description]
        by_id = {row[0]: row for row in cursor}
        session_rows = [
            [
                redact_opencode_session_value(column, value)
                for column, value in zip(session_columns, by_id[session_id])
            ]
            for session_id in tree
        ]

        cursor = conn.execute(
            "SELECT id, session_id, type, seq, time_created, time_updated, data "
            f"FROM session_message WHERE session_id IN ({marks}) ORDER BY session_id, seq",
            tree,
        )
        message_columns = [column[0] for column in cursor.description]
        by_session: dict[str, list[list]] = {session_id: [] for session_id in tree}
        for id_, session_id, type_, seq, created, updated, data in cursor:
            by_session[session_id].append(
                [id_, session_id, type_, seq, created, updated, redact_opencode_data(data)]
            )
        message_rows = [row for session_id in tree for row in by_session[session_id]]
    except sqlite3.DatabaseError as err:
        raise NotAnOpenCodeSession(f"cannot read {db_path}: {err}") from err
    finally:
        conn.close()

    header = (
        "-- Real OpenCode session, anonymized by .agents/skills/anonymise-trace:\n"
        "-- ids, structure, dates, tokens, costs, model ids, tool names and\n"
        "-- statuses are the real ones; every other string is a length\n"
        "-- placeholder and the directory is a demo path. Load this file into an\n"
        "-- empty SQLite database; no binary `.db` is committed.\n\n"
    )
    return (
        header
        + OPENCODE_SCHEMA_SQL
        + "\n"
        + sql_insert("session_v2", session_columns, session_rows)
        + "\n"
        + sql_insert("session_message", message_columns, message_rows)
    )


# --- Copilot CLI -------------------------------------------------------------
#
# One session = one `<uuid>/events.jsonl` in `~/.copilot/session-state/`. Each
# line is `{type, data, id, parentId, timestamp[, agentId]}`; the events of a
# subagent carry its `agentId` at the top level, the launching `task` tool
# call is named by `subagent.started.data.toolCallId`. Only `events.jsonl` is
# read (never `session-store.db`). The allowlist is matched by event type and
# exact path inside `data`; an array is crossed without adding to the path.

ANONYMOUS_COPILOT_DIR = "real-session"
ANONYMOUS_COPILOT_CWD = "/Users/demo/code/real-copilot-session"

COPILOT_LINE_KEEP = frozenset(
    {"type", "id", "parentId", "timestamp", "agentId", "occurredAt"}
)

_COPILOT_TURN = {("turnId",), ("interactionId",), ("agentMode",), ("parentToolCallId",)}

COPILOT_DATA_KEEP = {
    "session.start": {
        ("sessionId",),
        ("producer",),
        ("copilotVersion",),
        ("startTime",),
    },
    "session.model_change": {("newModel",), ("cause",), ("source",)},
    "session.auto_mode_resolved": {("chosenModel",)},
    "user.message": {("messageId",), ("interactionId",), ("turnId",)},
    "assistant.turn_start": _COPILOT_TURN,
    "assistant.turn_end": _COPILOT_TURN,
    "assistant.message": {
        ("messageId",),
        ("originatingMessageId",),
        ("model",),
        ("providerId",),
        ("phase",),
        ("turnId",),
        ("interactionId",),
        ("toolRequests", "toolCallId"),
        ("toolRequests", "name"),
        ("toolRequests", "type"),
    },
    "tool.execution_start": {
        ("toolCallId",),
        ("toolName",),
        ("turnId",),
        ("model",),
    },
    "tool.execution_complete": {
        ("toolCallId",),
        ("turnId",),
        ("model",),
        ("interactionId",),
    },
    "subagent.started": {
        ("toolCallId",),
        ("agentName",),
        ("agentType",),
        ("model",),
        ("executionMode",),
        ("interactionId",),
    },
    "subagent.configured": {("model",)},
    "subagent.completed": {
        ("toolCallId",),
        ("agentName",),
        ("model",),
        ("firstDispatchedModel",),
        ("interactionId",),
    },
    "session.usage_record": {
        ("model",),
        ("usage", "model"),
        ("usage", "provider", "id"),
        ("usage", "provider", "kind"),
        ("usage", "initiator"),
        ("usage", "finishReason"),
        ("usage", "aiCreditsStatus"),
        ("usage", "copilotUsage", "tokenDetails", "tokenType"),
        ("usage", "copilotUsage", "tokenDetails", "model"),
    },
    "session.shutdown": {("shutdownType",), ("currentModel",)},
}


class NotACopilotSession(Exception):
    """Raised when the input does not look like a Copilot CLI events.jsonl."""


def keep_paths(value, keep, path=()):
    """Like `deep_redact`, except a string at an exact path in `keep` (a set
    of key tuples; arrays are crossed without a path component) is kept
    verbatim."""
    if isinstance(value, dict):
        return {k: keep_paths(v, keep, path + (k,)) for k, v in value.items()}
    if isinstance(value, list):
        return [keep_paths(v, keep, path) for v in value]
    if isinstance(value, str):
        if path in keep:
            return value
        return f"<redacted {len(value)} chars>" if value else ""
    return value


def redact_copilot_line(line: dict) -> dict:
    out = {}
    for key, value in line.items():
        if key == "data":
            continue
        out[key] = value if key in COPILOT_LINE_KEEP and isinstance(value, str) else deep_redact(value)
    event_type = line.get("type")
    data = line.get("data")
    if isinstance(data, dict) and isinstance(event_type, str):
        keep = COPILOT_DATA_KEEP.get(event_type, set())
        redacted = keep_paths(data, keep)
        if event_type == "session.start":
            context = redacted.get("context")
            if isinstance(context, dict) and isinstance(context.get("cwd"), str):
                context["cwd"] = ANONYMOUS_COPILOT_CWD
        out["data"] = redacted
    elif "data" in line:
        out["data"] = deep_redact(data)
    return out


def anonymise_copilot_lines(text: str) -> str:
    out_lines = []
    for line in split_jsonl(text):
        if line.strip() == "":
            out_lines.append(line)
            continue
        obj = json.loads(line)
        if not isinstance(obj, dict):
            raise NotACopilotSession("a line is not a JSON object")
        out_lines.append(
            json.dumps(redact_copilot_line(obj), sort_keys=True, ensure_ascii=False)
        )
    return "\n".join(out_lines) + "\n"


def looks_like_copilot_session(text: str) -> bool:
    """The first non-blank line must be a `session.start` event with a
    `data` object (what the adapter requires, see `copilot/parse.rs`)."""
    for line in split_jsonl(text):
        if line.strip() == "":
            continue
        try:
            obj = json.loads(line)
        except json.JSONDecodeError:
            return False
        return (
            isinstance(obj, dict)
            and obj.get("type") == "session.start"
            and isinstance(obj.get("data"), dict)
        )
    return False


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument(
        "session",
        type=Path,
        help="path to the main session .jsonl, or to an OpenCode opencode.db",
    )
    parser.add_argument(
        "--out",
        type=Path,
        required=True,
        help="output root for the detected format: a Claude Code "
        "projects directory (e.g. fixtures/claude-code/projects), an "
        "oh-my-pi sessions directory (e.g. fixtures/omp/sessions) or the "
        "OpenCode fixtures directory (fixtures/opencode)",
    )
    parser.add_argument(
        "--session",
        dest="root_session",
        help="OpenCode only: the id (ses_...) of the root session to extract",
    )
    args = parser.parse_args(argv)

    if looks_like_opencode_db(args.session):
        try:
            sql = build_opencode_output(args.session, args.root_session)
        except (NotAnOpenCodeSession, OSError) as err:
            print(f"error: {err}", file=sys.stderr)
            return 1
        args.out.mkdir(parents=True, exist_ok=True)
        dest = args.out / ANONYMOUS_OPENCODE_FILE
        dest.write_text(sql, encoding="utf-8")
        print(f"wrote 1 file(s) to {args.out}")
        return 0

    if args.session.suffix != ".jsonl":
        print(
            f"error: {args.session} is neither a .jsonl file nor an OpenCode database",
            file=sys.stderr,
        )
        return 1

    try:
        text = args.session.read_text(encoding="utf-8")
    except OSError as err:
        print(f"error: {err}", file=sys.stderr)
        return 1

    if looks_like_copilot_session(text):
        try:
            outputs = {"events.jsonl": anonymise_copilot_lines(text)}
        except (NotACopilotSession, json.JSONDecodeError) as err:
            print(f"error: {err}", file=sys.stderr)
            return 1
        out_dir = args.out / ANONYMOUS_COPILOT_DIR
    elif looks_like_omp_session(text):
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
            "session (no line with `type` + `sessionId`), nor an oh-my-pi "
            'one (no `{"type":"session","version":<int>,...}` line), nor a '
            "Copilot CLI one (first line not a `session.start`)",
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
