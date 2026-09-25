# Workflow de développement

Une nouvelle feature se développe avec la skill `/feature` (`.agents/skills/feature/SKILL.md`).
Elle enchaîne les skills existantes et s'arrête à chaque étape pour validation.
Chaque tâche (une étape, ou un ticket à l'étape 5) tourne dans un nouveau sous-agent,
sauf l'étape 1 (Grill) qui reste dans la conversation principale.

```
/feature <idée>                                                            agent (effort high)
  0. Preflight      état du repo, tests verts sur main                      feature-sonnet
  1. Grill          grilling + domain-modeling → CONTEXT.md, docs/adr/      conversation principale ⏸ validation
  2. Spec           to-spec → issue GitHub (enhancement, ready-for-agent)   feature-opus   ⏸ relecture sur GitHub
  3. Tickets        to-tickets → sous-issues, 1 concept Rust max / ticket   feature-sonnet ⏸ validation du découpage
  4. Branche        feat/<n°spec>-<slug>                                    feature-sonnet
  5. Implémentation un agent par ticket, en binôme :                        feature-sonnet
       annonce du concept → "je code ou tu codes ?" → test rouge → vert
       → fmt / clippy / test → commit (Refs #ticket)                                      ⏸ "suivant"
  6. Review         code-review (axes Standards + Spec)                     feature-opus   ⏸ "on ouvre la PR ?"
  7. PR             push + gh pr create (Closes #tickets, Refs #spec), CI   feature-sonnet
  8. Clôture        mise à jour des jalons dans docs/architecture.md        feature-sonnet
```

## Un agent par tâche

La conversation principale ne fait qu'orchestrer. Pour chaque tâche sauf le
Grill, elle lance un nouveau sous-agent. Les définitions vivent dans
`.claude/agents/` ; `.omp/agents` est un lien symbolique vers ce dossier, pour
qu'omp lise les mêmes fichiers :

- `feature-opus` : `claude-opus-5-5`, effort `high` (Spec, Review) ;
- `feature-sonnet` : `claude-sonnet-5`, effort `high` (Preflight, Tickets, Branche, Implémentation, PR, Clôture).

Le Grill (étape 1) tourne dans la conversation principale elle-même, sur
`claude-opus-5-5` à l'effort `high` : c'est la seule étape avec une vraie
discussion à mener, donc elle doit être sur ce modèle avant de commencer. Si
ce n'est pas déjà le cas, la conversation principale te le demande avant de
lancer le grill.

L'effort est écrit deux fois dans le frontmatter : `effort` pour Claude Code,
`thinking-level` pour omp. Chaque outil ignore la clé de l'autre.

Le lien exige `core.symlinks=true` dans le clone. Sinon git écrit `.omp/agents`
comme un simple fichier texte : omp ne trouve pas les agents et chaque tâche
tourne sur le modèle de la conversation principale. Pour réparer :
`git config core.symlinks true && rm .omp/agents && git checkout -- .omp/agents`.

Un sous-agent ne peut pas te poser de question directement : il termine son tour
avec son message, la conversation principale te l'affiche tel quel, puis lui
renvoie ta réponse (Claude Code : `SendMessage` ; omp : écriture dans
`agent://<id>`). Tu peux aussi lui écrire directement depuis sa transcription
(panneau des sous-agents dans Claude Code, Agent Hub `Alt+A` dans omp). Quand sa
tâche est validée, il rend un bloc `TASK DONE` : c'est la seule chose transmise à
la tâche suivante, avec le repo et GitHub. Le bilan du Grill doit donc contenir
toutes les décisions, car l'agent de la Spec ne voit pas la discussion.

Les agents lisent les skills directement dans `.agents/skills/<nom>/SKILL.md`,
ce qui marche dans les deux outils.

Les skills gardent aussi `model` / `effort` dans leur frontmatter, pour quand tu
les lances seules (`/to-spec`, `/tdd`...). Les skills venues de mattpocock/skills
sont écrasées par `npx skills add` : après une mise à jour, remettre ces lignes.
La copie globale `~/.claude/skills/mpck-code-review` les porte aussi.

Reprendre une feature en cours : `/feature resume #<n°spec>`.

## Skills utilisées

| Skill | Source | Rôle |
|---|---|---|
| `feature` | ce repo (`.agents/skills/`, hors `skills-lock.json`) | orchestrateur |
| `anonymise-trace` | ce repo (`.agents/skills/`, hors `skills-lock.json`) | produit une fixture réelle anonymisée à partir d'une session Claude Code |
| `grill-with-docs`, `to-spec`, `to-tickets`, `implement`, `triage` | mattpocock/skills (`.agents/skills/`) | étapes |
| `grilling`, `domain-modeling`, `tdd`, `codebase-design` | mattpocock/skills | appelées par les étapes |
| `mpck-code-review` | globale (`~/.claude/skills/`) | review lancée à la main dans Claude Code ; même contenu que `.agents/skills/code-review`, renommée pour ne pas masquer le `/code-review` intégré. `/feature` lit directement `.agents/skills/code-review` |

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
