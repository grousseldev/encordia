# Per-commit extraction in the Include cache

Spec #651 (milestone 15a, ticket #653). The skills and scripts of a Shared repository must be readable as files by the agent, at the Include commit.

## Decision

- Each fetched commit is extracted (`git archive`, then `tar`) into `extractions/<commit>` of its cache entry, outside any Workflow directory. The extraction goes through a temporary directory renamed into place, so a reader never sees half of it, and its files lose their write bits. Directories stay writable so that the cache can still be deleted.
- Skills and scripts are read in the extraction; the later tickets of milestone 15 give the absolute path in the `# Skill` heading and `--add-dir <extraction>` to Claude Code and Copilot CLI, whatever the Permission. The agent check of an Included agent trigger gets it too, on every start, including the OpenCode restart with the fallback arguments; a check never fetches.
- An extraction is never changed after it is written: a commit is immutable. The cache has no clean-up yet.

## Considered Options

1. Copy the texts into the Workflow directory: it would show in the Step diff and in Item worktrees.
2. Read the bare clone with `git show`: the agent could not read annex files.
3. **Chosen**: one read-only extraction per commit.

## Consequences

- The Step diff and Item worktrees stay clean.
- Disk use grows with each fetched commit until a clean-up exists.
- Copilot CLI also loads `.github/skills` and `.github/agents` of an extraction passed with `--add-dir` (known limit).
