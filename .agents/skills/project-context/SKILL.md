---
name: project-context
description: "Read and keep a repository's Project context (.encordia/context/ at the root of its main working tree, never committed): the Context entries (one file per change, decision, ADR, release or incident, with its why) and state.md (a summary regenerated from them). Use when starting work on a repository that has one, after a PR is opened or merged, after an ADR, a release or an incident, or when asked to refresh, backfill or check the Project context."
---

# project-context

A repository may keep a **Project context**: a `.encordia/context/`
directory at the root of its main working tree, excluded from git
(`.git/info/exclude`), so it is never committed, pushed or in conflict.

```
.encordia/context/
├── README.md       the entry format
├── state.md        the summary to read first, regenerated from the entries
├── skipped.md      merged PRs deliberately left without an entry, one line each
├── tools.md        the host, base URL, CLI (gh, glab or none), issue tracker, ADR directory and docs
├── refs.md         the form of each kind of ref as a Markdown link
└── entries/        one file per event: <YYYY-MM-DD>-<slug>.md
```

From a linked worktree (an Encordia Workflow worktree, a `git worktree
add`), `.encordia/context/` is not in the working directory: it is in the
main one. Find it with:

```
ctx="$(dirname "$(git rev-parse --path-format=absolute --git-common-dir)")/.encordia/context"
```

Always read and write it at that path, never create a `.encordia/context/`
in a linked worktree, never `git add` it.

The context keeps what git and the issue tracker do not say quickly: **why**
a change was made and **what to watch out for** next time. Volatile data
(open PRs, open issues, CI status) is never written down: ask the CLI named
in `tools.md`.

Scripts, next to this file, run from anywhere in the repository:

```
<this skill's dir>/context-check.sh     # format check, exit 1 on a problem
<this skill's dir>/context-pending.sh   # merged PRs with no entry (gh only), stale state.md
```

## Refs as links

`$ctx/refs.md` gives the form of each kind of ref as a Markdown link (PR or
MR, issue, commit, release, ADR). Read it before writing. In the body of an
entry and in `state.md`, write each ref found in the text as a Markdown link
built from it (`[PR#123](<base>/pull/123)`); when `refs.md` has no form for a
kind of ref (or does not exist), leave it plain text. `refs:` in the front
matter stays a plain text list (`PR#123`), the scripts read it. Link the refs
you write; never rewrite existing entries only to add links.

## Read

Before working on the repository, read `$ctx/state.md`. For the history of an
area, grep the entries rather than reading them whole:
`grep -l "areas:.*<area>" "$ctx"/entries/*.md`,
`grep -l "PR#123\|issue#45\|ADR-0007" "$ctx"/entries/*.md`.

## Write an entry

Write one as soon as the work exists (a PR opened, a decision taken, an ADR
written), not at merge time:

| Kind | When |
|---|---|
| `change` | a PR that changes behaviour, an interface, the build or the way of working |
| `decision` | a decision with no ADR (a convention, a tool choice, a dropped idea) |
| `adr` | an ADR is added or superseded |
| `release` | a version is released |
| `incident` | something broke (prod, CI, data) and was fixed or worked around |
| `milestone` | a milestone or a large goal starts or ends |

No entry for a dependency bump, a typo, formatting or a test-only change
with nothing to learn: add a line to `$ctx/skipped.md` instead
(`- PR#423 2026-11-11 layout fix of the Arm dialog`), so
`context-pending.sh` stops reporting it.

Rules:

- File `$ctx/entries/<YYYY-MM-DD>-<slug>.md`, the date of the day the work is
  done (the merge day in a backfill), the slug a few words in `a-z0-9-`.
  Never edit `state.md` when writing an entry: it is regenerated.
- Front matter: `date`, `kind`, `refs` (non-empty list: `PR#123`, `issue#45`,
  `ADR-0007`, `v1.2.0`, a commit `abc1234`), optional `areas` (a few stable
  words: module or domain names, reused from earlier entries), `milestone`
  and `author` (see below). When the PR number is not known yet, ref the issue the PR
  closes: `context-pending.sh` counts the PR as covered.
- `author`: who made the change, only when the information is available;
  omit the key otherwise, never guess. Take it from the source of the
  event: the PR or MR author (`gh pr view <n> --json author --jq .author.login`,
  `glab mr view <n>`), the issue author for a decision, the tagger or
  releaser for a release, `git log -1 --format=%an <commit>` for a commit,
  `git config user.name` for work done now on this machine. Write the
  login or name as the tracker shows it (`@login` on GitHub or GitLab,
  otherwise the git name). Several authors: a list (`author: [@alice, @bob]`).
  A bot (dependabot, a release bot) is an author too when it is the only
  one. Never put an email address.
- Body, in this order, separated by blank lines (the UI shows the first line
  as the entry's title and renders the rest as Markdown):
  1. A title line: very short (about 8 words or fewer), no final period, no
     `#`, saying what changed. It is the first non-empty line, alone on it,
     and holds no ref (no PR, issue, ADR or commit, linked or not): refs go
     in the rest of the body.
  2. A description paragraph: the change in full, for a user or a developer.
  3. `**Why**:` on its own paragraph (required for `change`, `decision`,
     `adr`, `incident`).
  4. When there is one, `**Watch out**:` on its own paragraph (a trap, a
     limit, a follow-up).

  Keep the two labels in English; the text follows the language given in
  `$ctx/README.md`. The same language applies to the prose of `state.md`
  (focus, entry titles, decisions, watch outs, open threads); its section
  headings and front matter stay in English.
- Under 40 lines, usually under 10. Link, never copy: the diff, the ADR and
  the issue hold the detail.
- Use the repository's glossary (`CONTEXT.md` when it exists).
- An entry may be corrected while it is wrong: it is a local file. Prefer a
  new entry when the situation changed since.

Then run `context-check.sh`.

## Refresh

Run when asked to refresh, catch up or backfill, or by the
`project-context-refresh` Encordia workflow.

1. Run `context-pending.sh` (`--since <date>` for a backfill). It lists the
   merged PRs with no entry (with `gh` or `glab`; with no CLI, or when the
   CLI fails, it says they are unavailable, and you read `git log` and the
   tracker by hand) and says whether `state.md` is behind.
2. For each missing PR: `gh pr view <n> --json title,body,author,mergedAt,closingIssuesReferences,files`
   (with `glab`: `glab mr view <n> --output json` and
   `glab api "projects/:id/merge_requests/<n>/closes_issues"`) and its
   linked issue when the body is thin. Write one entry (dated the
   merge day, `refs` with `PR#<n>` and its issues; `PR#<n>` for a merge
   request too; `author` from the PR's `author` field), or, when it is
   trivial, a line in `$ctx/skipped.md` (never an empty entry). Several
   small PRs of one piece of work can share one entry listing all of them.
3. Regenerate `$ctx/state.md` from the entries, the ADRs (titles and
   status) and the roadmap when the repository has one. Keep the front
   matter `generated: <now>` as an RFC 3339 UTC timestamp
   (`date -u +%Y-%m-%dT%H:%M:%SZ`), then the `# Project state` title, then
   directly these sections, in this order, with no text in between:
   - `## Focus`: the current goal or milestone, in 2 to 5 lines.
   - `## Recent changes`: the last 10 to 15 meaningful entries, one line
     each (`- 2026-12-08 [title](entries/<file>) ([PR#531](<base>/pull/531)) @alice`),
      the author at the end when the entry has one.
   - `## Decisions in force`: the decisions and ADRs that shape current work,
     one line each with their ref. Drop the superseded ones.
   - `## Watch out`: the `**Watch out**` lines still true today (check the
     code when in doubt), one line each with the entry it comes from.
   - `## Open threads`: work started and not finished, follow-ups announced
     by entries and not done since. Never a list of open PRs or issues.
   Every ref written in `state.md` is a link when the host has a form for it
   (see "Refs as links"); the `refs:` of an entry's front matter stays plain.
   Under 150 lines. A section with nothing holds `None.`
4. Run `context-check.sh` until it says `ok`. Never commit anything.
