---
name: roadmap-idea
description: "Add a new idea to the vibetrace roadmap (docs/roadmap.md): grill it into a real need when it is still vague, rewrite it so it stays understandable months later, then propose where it goes among the existing milestones based on business value, implementation complexity and how it affects other milestones. Use when the maintainer types /roadmap-idea <idea>, or asks to add an idea, a milestone or a 'jalon' to the project plan."
---

# /roadmap-idea

Turns a raw idea into a roadmap entry and proposes its place in
`docs/roadmap.md`. It does not spec or implement anything: when the milestone
starts, it goes through `/feature`.

Talk to the maintainer in French (see `CLAUDE.md`). `docs/roadmap.md` is
written in French too.

## 1. Read the context

Before proposing anything, read:

- `docs/roadmap.md`: current milestones, their status, and the numbering
  conventions at the top of the file.
- `docs/besoin-fonctionnel.md`: vision, MVP scope, V2, "Hors besoin exprimé".
- `docs/architecture.md`: crates and the milestone each one arrives at.
- `CONTEXT.md` and the titles of `docs/adr/`: vocabulary and past decisions.
- Open issues (`gh issue list --state open`), to spot a spec already covering
  the idea.

## 2. Turn the idea into a need

Decide first whether the idea is already a **need**. It is one when you can
state, from the maintainer's words and the docs alone:

- the problem or the question the user cannot answer today;
- who hits it and when (live session, replay, several sessions...);
- what changes for the user once it exists;
- the scope boundary (sources, CLI or UI, which milestone's data it uses).

**Already a need**: skip the grill. If two readings would still land in
different places or with a different complexity, ask those questions (at
most three, batched, each with your recommended answer), then go on.

**Not yet a need** (a solution without its problem, a vague wish, an open
scope): run the `grill-me` skill. It is user-only
(`disable-model-invocation`), so read `.agents/skills/grill-me/SKILL.md` and
follow it inline: it hands over to `grilling`
(`.agents/skills/grilling/SKILL.md`). Apply these overrides:

- Grill the **need only**: the four points above, plus the business value
  and the dependencies used in step 5. Design and implementation choices
  (types, crates, schema, tests) belong to the Grill of `/feature` when the
  milestone starts: park them as open questions, do not settle them here.
- Look facts up yourself in the docs and the code, as `grilling` says; never
  ask the maintainer for them.
- The grill may conclude the idea is not worth a roadmap entry, or already
  covered: say so and stop if the maintainer agrees.
- End with a short recap of the need in French and ask whether it is right.
  Go on to step 3 only after his confirmation.

## 3. Check for overlap

If an existing milestone, item, V2 line or open issue already covers part of
the idea, say so and propose to enrich that entry instead of adding a new one.

## 4. Rewrite the idea

The entry must make sense to someone reading it in six months without this
conversation:

- A short bold title, then one to three sentences: **what** it brings to the
  user and **why** (the problem it solves, or the milestone it unblocks).
  After a grill, write the need confirmed in step 2, not the first wording.
- Use the terms of `CONTEXT.md` (Source, Archive, Main agent...). If the idea
  needs a new term, flag it; it gets defined in the Grill of `/feature`, not
  here.
- State the scope boundary when it is not obvious ("CLI only", "Claude Code
  only", "no UI").
- No implementation detail beyond what drives the placement (a new crate, a
  new storage table). Name the crate if one is clearly needed.
- Same style as the existing entries: `N. **Titre** : description.`, with
  `[ ]` sub-items only when the idea already splits into visible steps.
- Design questions parked during the grill go in one last sub-item,
  `Questions ouvertes : …`, so the `/feature` Grill starts from them.

## 5. Assess it

Rate each axis in one line, with the evidence behind it:

- **Valeur métier** (faible / moyenne / forte): how much it serves the vision
  and MVP of `docs/besoin-fonctionnel.md` (live graph, replay, tokens,
  duration, cost per agent). An idea listed under "Hors besoin exprimé" or V2
  is low value for now unless the maintainer says the need changed.
- **Complexité** (S / M / L): new crates, new Rust concepts for the
  maintainer (he is learning Rust: each new concept counts), modules touched,
  uncertainty on a session format that is not a stable API.
- **Dépendances**: which milestones it needs first, and which planned
  milestones it would simplify, de-risk or make obsolete.

## 6. Place it

Apply these rules in order; the first one that decides wins:

1. **Hard dependency**: the idea goes after every milestone it needs.
2. **Enabler**: if it simplifies or de-risks a planned milestone, it goes
   before that milestone. Precedent: `0 bis` (oh-my-pi adapter) was moved
   before the SQLite archive so the schema was not frozen on Claude Code
   assumptions alone.
3. **Fits an existing milestone**: if it is small and inside the scope of a
   milestone not yet finished, propose it as a `[ ]` item of that milestone
   instead of a new one.
4. **Value over complexity**: otherwise, high value and low complexity comes
   earlier; low value and high complexity goes to the end, or to V2.
5. **Out of MVP scope**: if it belongs to V2 or to "Hors besoin exprimé",
   propose the V2 line and the matching edit to `docs/besoin-fonctionnel.md`.

Constraints from the conventions in `docs/roadmap.md`:

- Never renumber: an inserted milestone takes the previous number plus `bis`,
  `ter`, `quater`; one added after the last takes the next number.
- Never place anything before a finished milestone. Placing it before the
  milestone in progress interrupts current work: say so explicitly.
- If a crate from `docs/architecture.md` moves to another milestone because of
  the idea, include the table edit in the proposal.

## 7. Propose, then wait (gate)

Send the proposal in French, in this shape, and stop:

```
**Formulation proposée**
<the exact line(s) that will go into docs/roadmap.md>

**Évaluation**
- Valeur métier : <niveau> — <raison>
- Complexité : <S/M/L> — <raison>
- Dépendances : <needs / simplifies>

**Position proposée** : <number>, entre <milestone X> et <milestone Y>
<the rule of step 6 that decided, in one or two sentences>

**Alternative** : <another sensible place and its trade-off, if any>

**Autres fichiers touchés** : <besoin-fonctionnel.md / architecture.md / none>
```

Ask "je l'ajoute ?". Iterate on the wording or the place until the
maintainer approves.

## 8. Apply

Once approved:

- Edit `docs/roadmap.md` (and the other files listed in the proposal) exactly
  as approved.
- Show the resulting diff.
- Do not commit unless asked. If asked: `docs(roadmap): add <short title>`.
