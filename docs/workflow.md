# Workflow de développement

Une nouvelle feature se développe avec les templates Encordia, lancés depuis
`serve` :

```
feature-spec  (idée → issue de spec)                 modèle / effort
  preflight   preflight.sh                            Haiku / low
  grill       grilling, interactif                    Opus / medium
  spec        to-spec → issue GitHub                  Opus / medium   ⏸ gate
        └─ le trigger spec-to-impl lance feature-impl avec le numéro de la spec
feature-impl  (issue de spec → PR)
  preflight   preflight.sh --tests                    Haiku / low
  tickets     to-tickets, interactif                  Sonnet / medium
  branch      start-branch                            Haiku / low
  implement   implement-ticket, un item par ticket,   Sonnet / medium
              en parallèle
  review      branch-review, interactif               Opus / medium
  pr          open-pr, interactif                     Sonnet / medium
  wrap-up     cleanup-after-merge, interactif         Haiku / low
```

Les petites améliorations et les bugs ont leurs propres templates
(`improvement`, `bugfix`, voir « Hors feature »).

## Règles communes aux templates

- Chaque étape charge d'abord la skill `workflow-step` : échanges et
  livrables en français, tout ce qui va sur GitHub ou git en anglais ; un
  livrable commence par `Statut : OK | BLOQUÉ | TROP GROS — …` puis des
  sections `##` fixes ; une étape autonome ne pose jamais de question et
  liste ses choix dans `## Décisions prises seul`, relus au gate. Une étape
  autonome `BLOQUÉ` (preflight en échec, mauvaise base de branche…) répond
  sans les balises `<deliverable>` : Encordia la fait échouer
  (`no deliverable`) et le Workflow s'arrête. Lire la réponse dans la session
  de l'étape, corriger, puis Retry.
- `check.sh` relance seul, une fois, chaque test en échec (jusqu'à 5) : un
  test qui passe seul est signalé `flaky` sans bloquer. Un run qui passe
  enregistre le code exact vérifié (l'arbre git, modifications non commitées
  comprises) : relancé sur le même code, dans n'importe quel worktree, le
  script répond aussitôt (`reused`). Les étapes le relancent donc sans se
  poser de question, et les livrables donnent le SHA vérifié.
- La review (Opus) juge et trie ; les corrections acceptées sont appliquées
  par un sous-agent Sonnet, et la review relit son diff. Pilote 3 : 72 % des
  4,97 $ de la review venaient de l'agent principal qui écrivait lui-même
  ses 8 corrections.
- `cleanup.sh`, dans un Workflow worktree, ne change jamais la branche de ton
  dépôt principal : s'il est sur une autre branche que `main`, il y reste et
  `main` est mis à jour sans checkout.
- Le travail répété d'une étape à l'autre vit dans une skill d'étape, avec
  la forme de son livrable : `preflight`, `project-checks`, `start-branch`,
  `implement-ticket`, `branch-review`, `open-pr`, `cleanup-after-merge`,
  `scope-verdict`. Le prompt d'une étape ne dit que ce qui lui est propre.
- Ce qui est déterministe est un script de la skill : `preflight.sh`,
  `check.sh` (les checks de la CI, toujours les mêmes), `ci-status.sh` et
  `cleanup.sh`.
- La CI GitHub peut ne pas tourner (quota du free tier épuisé : ses jobs
  finissent aussitôt sans aucun step). L'étape `pr` lance donc toujours
  `check.sh` sur le commit poussé, et ces checks locaux font foi.
  `ci-status.sh` distingue un job qui échoue d'un job jamais démarré ; dans ce
  dernier cas la PR reçoit un commentaire qui le dit, et l'étape reste `OK`.
  Rien à changer quand la CI revient : son résultat est de nouveau lu.
- Modèle par nature d'étape : mécanique (preflight, branch, cleanup) en
  Haiku / low, exécution (tickets, implement, issue, pr) en Sonnet / medium,
  jugement (grill, spec, diagnose, review) en Opus / medium.
- Mesurer la stabilité des livrables : voir
  `docs/agents/workflow-deliverables.md`.

## /feature (legacy)

La skill `/feature` (`.agents/skills/feature/SKILL.md`) fait la même boucle
hors de Encordia, dans Claude Code ou omp. Elle est gardée mais n'est plus
mise à jour : elle diffère déjà des templates (par exemple `Refs #ticket`
au lieu de `Closes`). Ce qui suit la décrit.

Elle enchaîne les skills existantes et s'arrête à chaque étape pour validation.
Chaque tâche (une étape, ou un ticket à l'étape 5) tourne dans un nouveau sous-agent,
sauf l'étape 1 (Grill) qui reste dans la conversation principale.

```
/feature <idée>                                                            agent (effort high)
  0. Preflight      état du repo, tests verts sur main                      feature-sonnet
  1. Grill          grilling + domain-modeling → CONTEXT.md, docs/adr/      conversation principale ⏸ validation
  2. Spec           to-spec → issue GitHub (enhancement, ready-for-agent)   feature-opus   ⏸ relecture sur GitHub
  3. Tickets        to-tickets → sous-issues                                feature-sonnet ⏸ validation du découpage
  4. Branche        feat/<n°spec>-<slug>                                    feature-sonnet
  5. Implémentation un agent par ticket :                                   feature-sonnet
       test rouge → vert
       → fmt / clippy / test → commit (Refs #ticket)                                      ⏸ "suivant"
  6. Review         code-review (axes Standards + Spec), corrections        feature-opus
       → liste de tests manuels rapides (commandes + résultat attendu)                   ⏸ "on ouvre la PR ?"
  7. PR             rebase sur origin/main (aplatit les merges --no-ff),    feature-sonnet
                    push + gh pr create (Closes #tickets, Refs #spec,
                    test plan = la liste de tests manuels), CI
  8. Clôture        mise à jour des jalons dans docs/roadmap.md             feature-sonnet
```

## Un agent par tâche

La conversation principale ne fait qu'orchestrer. Pour chaque tâche sauf le
Grill, elle lance un nouveau sous-agent. Les définitions vivent dans
`.claude/agents/` ; `.omp/agents` est un lien symbolique vers ce dossier, pour
qu'omp lise les mêmes fichiers :

- `feature-opus` : `claude-opus-5-5`, effort `high` (Spec, Review) ;
- `feature-sonnet` : `claude-sonnet-5-5`, effort `high` (Preflight, Tickets, Branche, Implémentation, PR, Clôture).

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
les lances seules (`/to-spec`, `/tdd`...). Ces lignes et les autres
personnalisations des skills venues de mattpocock/skills sont versionnées dans
le repo ; voir « Installation » pour ne pas les perdre.
La copie globale `~/.claude/skills/mpck-code-review` les porte aussi.

Reprendre une feature en cours : `/feature resume #<n°spec>`.

## Skills utilisées

| Skill | Source | Rôle |
|---|---|---|
| `feature` | ce repo (`.agents/skills/`) | orchestrateur hors Encordia (legacy) |
| `anonymise-trace` | ce repo (`.agents/skills/`) | produit une fixture réelle anonymisée à partir d'une session Claude Code |
| `roadmap-idea` | ce repo (`.agents/skills/`) | affine une idée floue en besoin (via `grill-me`), la reformule et propose sa place dans `docs/roadmap.md` |
| `encordia-template` | ce repo (`.agents/skills/`) | écrit, relit ou audite (qualité des prompts, factorisation, scripts, coût en tokens) un template de workflow Encordia |
| `workflow-step` | ce repo (`.agents/skills/`) | règles communes à toutes les étapes des templates : langue (livrables en français, GitHub en anglais), forme des livrables (`Statut :` puis sections fixes), étapes autonomes (jamais de question, `## Décisions prises seul`), étapes en lecture seule |
| `preflight`, `project-checks`, `cleanup-after-merge` | ce repo (`.agents/skills/`) | étapes déterministes des templates, chacune avec son script (`preflight.sh`, `check.sh`, `cleanup.sh`) et la forme de son livrable |
| `start-branch`, `implement-ticket`, `branch-review`, `open-pr`, `scope-verdict` | ce repo (`.agents/skills/`) | étapes partagées des templates (branche, implémentation, review, PR, verdict « trop gros »), avec la forme de leur livrable ; `implement-ticket` remplace `implement` dans les templates |
| `grill-with-docs`, `to-spec`, `to-tickets`, `implement`, `triage` | mattpocock/skills (`.agents/skills/`) | étapes |
| `grill-me`, `grilling`, `domain-modeling`, `tdd`, `codebase-design` | mattpocock/skills | appelées par les étapes |
| `mpck-code-review` | globale (`~/.claude/skills/`) | review lancée à la main dans Claude Code ; même contenu que `.agents/skills/code-review`, renommée pour ne pas masquer le `/code-review` intégré. `/feature` lit directement `.agents/skills/code-review` |

## Installation

Les skills sont versionnées dans `.agents/skills/` : un clone suffit. Il n'y a
volontairement pas de `skills-lock.json`, pour que `npx skills update` et
`npx skills install` ne réécrivent pas les skills personnalisées.

Pour ajouter une skill de mattpocock/skills :

```bash
npx skills add mattpocock/skills
```

Ne cocher que la nouvelle skill (celles déjà présentes seraient écrasées), et
Claude Code comme agent. La commande recrée `skills-lock.json` (ignoré par
git) : le supprimer ensuite, puis vérifier `git diff .agents/skills/`.

La configuration des skills (tracker GitHub, labels de triage, docs de domaine) est déjà faite dans `docs/agents/*.md`.
Pour la refaire (changer de tracker par exemple), réinstaller temporairement `setup-matt-pocock-skills`.

## Hors feature

- Nouvelle idée pour plus tard : `/roadmap-idea <idée>` (ou « ajoute cette idée aux jalons »), qui propose une formulation et une place dans `docs/roadmap.md`.
- Bug ou idée à trier : `/triage`.
- Petite amélioration (nouveau template, retouche visuelle) : le template
  `improvement` (`.encordia/workflows/improvement.yaml`), lancé depuis
  encordia. Preflight, grill rapide (deux tours de questions au plus, avec
  un verdict : amélioration, ou feature à passer par `feature-spec`), spec
  courte en issue GitHub (validation), branche, implémentation en une seule
  étape (validation), review, PR, puis nettoyage après le merge (retour sur
  `main` à jour, branche supprimée).
- Bug : le template `bugfix` (`.encordia/workflows/bugfix.yaml`), lancé
  depuis Encordia avec le bug (une description ou un numéro d'issue).
  Preflight, diagnostic interactif (reproduction avec le mainteneur, cause
  racine, une courte série de questions au plus, avec un verdict : bugfix,
  ou trop gros, à passer par `feature-spec`), issue GitHub (validation :
  commentaire et labels sur l'issue existante, sinon nouvelle issue
  étiquetée `bug`), branche `fix/<numéro>-<slug>`, correction en une seule
  étape (validation) avec un test de non-régression obligatoire, écrit et
  vu en échec avant le correctif (seule exception : un bug qu'aucun test ne
  peut figer, avec une vérification manuelle à la place), review avec une
  checklist de test manuel qui rejoue la reproduction, PR, puis nettoyage
  après le merge. Les templates `improvement` et `bugfix` tournent tous les
  deux sur OpenCode : `opencode` doit être dans le `PATH` de `serve`, et
  `serve` doit indexer OpenCode (c'est le cas par défaut ; avec
  `--source omp` ou `--source claude-code`, le lancement répond `422`).
- Release : le template `release` (`.encordia/workflows/release.yaml`),
  lancé depuis Encordia avec la version (semver, sans `v`). Preflight avec
  les tests, puis `scripts/release.sh <version>` (validation) : arbre propre,
  HEAD égal à `origin/main`, tag absent en local et sur `origin`, version
  dans `Cargo.toml`, commit `chore(release): v<version>`, tag annoté, build
  du front et du binaire, `dist/encordia-v<version>-<cible>.tar.gz` et son
  `.sha256` (cible de la machine seulement). Le script ne pousse rien : l'étape
  interactive `publish` pousse `main` et le tag puis crée la GitHub Release
  avec l'archive, seulement après le feu vert explicite du mainteneur.
- Petite correction évidente : pas besoin de workflow, une branche + PR suffit.
