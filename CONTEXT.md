# vibetrace

Local observability for AI-assisted dev workflows: reads the session files
written by coding agents and shows agents/subagents with tokens, duration and cost.

## Language

### Fixtures

**Real fixture**:
A session actually produced by a coding agent, anonymized before being stored in `fixtures/`: same lines, structure, ids, timestamps and token usage as the original, with every free text and path replaced.
_Avoid_: real session (for the stored copy), sample, recording

**Synthetic fixture**:
A session file written by hand to mimic a source's on-disk format and exercise one scenario.
_Avoid_: fake session, mock

**Anonymization**:
Turning a real session into a real fixture by keeping only an allowlist of structural fields and replacing every other string with a placeholder that records only its length.
_Avoid_: redaction (for the whole process), scrubbing
