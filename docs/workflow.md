# Workflow de développement

Une nouvelle feature se développe avec la skill `/feature` (`.agents/skills/feature/SKILL.md`).
Elle enchaîne les skills existantes et s'arrête à chaque étape pour validation.

```
/feature <idée>
  0. Preflight      état du repo, tests verts sur main
  1. Grill          grilling + domain-modeling → CONTEXT.md, docs/adr/     ⏸ validation
  2. Spec           to-spec → issue GitHub (enhancement, ready-for-agent)  ⏸ relecture sur GitHub
  3. Tickets        to-tickets → sous-issues, 1 concept Rust max / ticket  ⏸ validation du découpage
  4. Branche        feat/<n°spec>-<slug>
  5. Implémentation ticket par ticket, en binôme :
       annonce du concept → "je code ou tu codes ?" → test rouge → vert
       → fmt / clippy / test → commit (Refs #ticket)                       ⏸ "suivant"
  6. Review         mpck-code-review (axes Standards + Spec)               ⏸ "on ouvre la PR ?"
  7. PR             push + gh pr create (Closes #tickets, Refs #spec), CI
  8. Clôture        mise à jour des jalons dans docs/architecture.md
```

Reprendre une feature en cours : `/feature resume #<n°spec>`.

## Skills utilisées

| Skill | Source | Rôle |
|---|---|---|
| `feature` | ce repo (`.agents/skills/`, hors `skills-lock.json`) | orchestrateur |
| `anonymise-trace` | ce repo (`.agents/skills/`, hors `skills-lock.json`) | produit une fixture réelle anonymisée à partir d'une session Claude Code |
| `grill-with-docs`, `to-spec`, `to-tickets`, `implement`, `triage` | mattpocock/skills (`.agents/skills/`) | étapes |
| `grilling`, `domain-modeling`, `tdd`, `codebase-design` | mattpocock/skills | appelées par les étapes |
| `mpck-code-review` | globale (`~/.claude/skills/`) | review ; même contenu que `.agents/skills/code-review`, renommée pour ne pas masquer le `/code-review` intégré à Claude Code |

## Installation (une fois)

```bash
npx skills add mattpocock/skills
```

Choisir `grilling`, `domain-modeling`, `tdd`, `codebase-design`, et cocher Claude Code comme agent.
La configuration des skills (tracker GitHub, labels de triage, docs de domaine) est déjà faite dans `docs/agents/*.md`.
Pour la refaire (changer de tracker par exemple), réinstaller temporairement `setup-matt-pocock-skills`.

## Hors feature

- Bug ou idée à trier : `/triage`.
- Petite correction évidente : pas besoin de `/feature`, une branche + PR suffit.
