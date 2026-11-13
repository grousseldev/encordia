---
name: scope-verdict
description: "Decide whether a bug or a small improvement fits a light vibetrace workflow (bugfix, improvement) or must go through feature-spec, with fixed criteria. Used by the diagnose and grill steps of those workflows."
disable-model-invocation: true
---

# scope-verdict

Before your deliverable, decide whether the work fits this light workflow.
It is **too big** as soon as one of these holds:

1. It needs a new domain term in `CONTEXT.md` or a new ADR.
2. It changes the Archive schema (a migration).
3. It adds an `/api` route or changes the contract of one (parameters,
   response shape, status codes).
4. It changes how a Source's sessions are parsed (a `SourceAdapter`).
5. It would not fit a small series of commits: more than about 5 commits, or
   a change in several areas at once (core, binary and web).

Otherwise it fits. When in doubt between two readings of a criterion, say
which one you took and why.

## In the deliverable

- Fits: `Statut : OK — <one sentence>`, then the step's sections.
- Too big: `Statut : TROP GROS — critère <n> : <why>`, then only these two
  sections, and tell the maintainer in the conversation to stop this workflow:

  ```
  ## Raison
  <the criteria that hold, one line each, with the evidence: file, type, route>
  ## Entrée pour feature-spec
  <the text to paste as the idea of a feature-spec workflow, in English, 3 to 6
  lines: the need, what was found, the constraints already known>
  ```

The steps after this one create nothing when the status is `TROP GROS`.
