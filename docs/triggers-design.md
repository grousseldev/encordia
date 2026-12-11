# Déclencheurs (jalon 10) : cas d'usage, séquences et format des fichiers

_Document de relecture du jalon 10 (spec #387, ADR 0042 à 0046) : cas d'usage, séquences et format des fichiers._

## Rappel du modèle

- Un **Trigger** est un fichier versionné `.encordia/triggers/<nom>.yaml` à la racine du projet. Comme pour les templates, seule l'extension `.yaml` est lue, jamais `.yml`. Il nomme le template à lancer, les Workflow inputs et le nom du Workflow.
- Il ne fait rien sur une machine tant qu'il n'y est pas **armé**. L'**Arming** garde les textes acceptés (trigger, template, `SKILL.md` de ses étapes, script de commande) et les choix locaux (répertoire ou Workflow worktree et son Start point). Tout changement de ces textes le fait passer en **needs review**.
- Chaque **Trigger check** rend des **Occurrences** `{key, subject?, values}`. Encordia retire les clés déjà consommées, puis enregistre un **Firing** par occurrence restante :
  - `launched` : clé consommée ;
  - `deferred` : un Workflow du même trigger et du même Subject est `running` ou `waiting`, clé non consommée ;
  - `refused` : refus de la Run box, clé non consommée, enregistré une fois par raison.

```mermaid
stateDiagram-v2
    [*] --> Unarmed: fichier valide
    [*] --> Invalid: fichier invalide
    Unarmed --> Armed: Arm (choix locaux, empreinte, Baseline check)
    Armed --> NeedsReview: trigger, template, SKILL.md ou script changé
    NeedsReview --> Armed: Arm de nouveau (diff relu)
    Armed --> Unarmed: Disarm
    Armed --> Invalid: fichier devenu invalide
    Invalid --> NeedsReview: corrigé, s'il était armé
    Invalid --> Unarmed: corrigé, s'il ne l'était pas
    Armed --> Removed: fichier supprimé (historique gardé)
```

## Format commun d'un fichier de trigger

| Clé | Obligatoire | Contenu |
|---|---|---|
| `version` | oui | `1` |
| `description` | non | texte |
| `when` | oui | un objet avec **exactement une** clé, qui nomme le genre : `cron`, `workflow_end`, `command` ou `agent` (voir chaque exemple) |
| `template` | oui | nom d'un template de `.encordia/workflows/` du même dépôt |
| `name` | non | nom du Workflow, avec les marqueurs de valeurs. Absent : `<trigger> <AAAA-MM-JJ HH:MM>` |
| `inputs` | selon le template | id de chaque Workflow input du template → texte fixe ou marqueurs de valeurs. Une entrée oubliée ou un id inconnu est une erreur |

Les marqueurs suivent la règle existante (`workflow::placeholders`) : `{{nom}}`, avec un nom en `a-z`, `0-9` et `-`, jamais de point ; les `values` déclarées par une commande structurée ou un agent suivent la même règle. Toute occurrence a `{{key}}` et `{{subject}}` (vide sans Subject). Chaque genre ajoute ses propres valeurs.

Le répertoire n'apparaît jamais dans le fichier : c'est un choix local fait à l'armement. Par défaut, c'est un Workflow worktree depuis la Default branch.

## Diagramme commun : armer un trigger

```mermaid
sequenceDiagram
    autonumber
    actor U as Utilisateur
    participant W as Web
    participant API as API (serve)
    participant TM as Gestionnaire des Triggers
    participant FS as Dépôt (racine du projet)
    participant AR as Archive (thread écrivain)
    U->>W: page projet, section Triggers
    W->>API: GET /api/projects/ID/triggers
    API->>FS: lit .encordia/triggers/*.yaml
    API-->>W: triggers et leur état (unarmed, armed, needs review, invalid)
    U->>W: Arm sur un trigger
    W->>API: GET /api/projects/ID/triggers/NOM
    API->>FS: lit le trigger, son template, les SKILL.md, le script
    API-->>W: textes, diff avec la version armée, erreurs, Start points
    U->>W: choisit le répertoire (Workflow worktree depuis origin/main), confirme
    W->>API: POST /api/projects/ID/triggers/NOM/arm
    API->>TM: Arm(trigger, choix locaux, inclure les occurrences actuelles ?)
    TM->>FS: relit les textes, calcule l'empreinte
    opt commande en mode structuré ou agent, sans « inclure les occurrences actuelles »
        TM->>TM: Baseline check (comme une vérification, sans aucun lancement)
    end
    TM->>AR: RecordArming(textes, empreinte, choix, clés de référence consommées)
    AR-->>TM: ok
    TM-->>API: armed, prochaine échéance
    API-->>W: 200
    TM--)W: SSE trigger-change
```

---

## 1. Cron : mise à jour nocturne des dépendances

**Cas.** Les nuits de semaine à 03:00, mettre à jour les dépendances Rust et npm dans un Workflow worktree neuf, faire passer les tests et préparer une branche. Le matin, l'utilisateur relit le livrable, approuve la gate et la PR part.

### Fichier de trigger : `.encordia/triggers/nightly-deps.yaml`

```yaml
version: 1
description: Mettre à jour les dépendances Rust et npm chaque nuit de semaine
when:
  cron: "0 3 * * 1-5"        # 5 champs, heure locale de la machine de serve
template: deps-update
name: "deps {{scheduled-at}}" # ex. « deps 2026-11-06 03:00 »
inputs:
  scope: >-
    Cargo.lock and web/package-lock.json, within the version ranges already
    declared (no major upgrade)
```

Valeurs fournies par le genre `cron` : `{{key}}` (l'échéance), `{{scheduled-at}}` (`AAAA-MM-JJ HH:MM`, heure locale).

### Template lancé (esquisse) : `.encordia/workflows/deps-update.yaml`

```yaml
version: 1
description: Update dependencies, test, and open a PR once approved
inputs:
  - id: scope
    question: What to update
steps:
  - id: update
    source: opencode
    model: anthropic/claude-sonnet-5-5
    effort: medium
    interactive: false
    permissions: all
    gate: true
    prompt: |
      Create the branch chore/deps-<today's date> from the current HEAD.
      Update {{scope}}. Run cargo test and, in web/, npm test. Fix what the
      update breaks if it is small, otherwise revert that dependency. Commit.
      Do not push.
    deliverable: |
      The branch, the dependencies updated (from → to), the ones reverted
      and why, and the test results.
  - id: pr
    needs: [update]
    source: opencode
    model: anthropic/claude-haiku-5-5
    effort: low
    interactive: false
    permissions: all
    prompt: |
      Push the branch the update step created and open a PR with gh,
      its body being the update deliverable.
    deliverable: The PR link.
```

### Séquence

```mermaid
sequenceDiagram
    autonumber
    participant CL as Horloge
    participant TM as Gestionnaire des Triggers
    participant FS as Dépôt
    participant AR as Archive
    participant G as git
    participant WE as Moteur de Workflow
    participant S as Source (opencode run)
    actor U as Utilisateur
    CL->>TM: échéance 2026-11-06 03:00 de nightly-deps
    alt Pause all triggers active, ou serve arrêté à 03:00
        TM->>TM: aucune vérification, aucun rattrapage
    else
        TM->>FS: relit nightly-deps.yaml, deps-update.yaml, SKILL.md
        alt empreinte changée depuis l'armement
            TM->>AR: état needs review, aucune vérification
            TM--)U: SSE trigger-change (à revoir)
        else empreinte inchangée
            TM->>TM: occurrence, clé 2026-11-06 03:00, sans Subject
            TM->>AR: clé consommée ? Workflow de ce trigger running ou waiting ?
            alt le Workflow de la veille attend encore sa gate
                TM->>AR: Firing deferred : l'échéance s'éteint (lapsed), non gardée en attente
            else rien ne bloque
                TM->>G: relit les Start points (origin/main)
                alt template invalide, Source non indexée, skill disparu, Start point refusé
                    TM->>AR: Firing refused (raison, une fois), clé non consommée
                else
                    TM->>G: git worktree add --detach (Workflow worktree)
                    TM->>WE: LaunchWorkflow(deps-update, « deps 2026-11-06 03:00 », scope, cwd, lien trigger)
                    WE->>AR: CreateWorkflow + Firing launched + clé consommée (une transaction)
                    WE->>S: étape update, prompt sur stdin
                    S-->>WE: sortie 0, Réponse marquée
                    WE->>AR: étape update waiting (gate), Workflow waiting
                    WE--)U: Home : Workflows in progress
                end
            end
        end
    end
    Note over U,WE: le matin
    U->>WE: relit le livrable et le Step diff, approuve la gate
    WE->>S: étape pr (push, gh pr create)
    S-->>WE: livrable : lien de la PR
    WE->>AR: Workflow done
```

---

## 2. Fin de Workflow : `feature-spec` → `feature-impl`

**Cas.** Dès qu'un Workflow `feature-spec` est `done`, sa spec publiée et sa gate approuvée, lancer `feature-impl`. Le numéro de l'issue de spec vient du livrable de l'étape `spec`.

### Fichier de trigger : `.encordia/triggers/spec-to-impl.yaml`

```yaml
version: 1
description: Implémenter chaque spec dès que feature-spec l'a publiée
when:
  workflow_end:
    template: feature-spec    # Workflows du même projet seulement
    status: [done]            # défaut [done] ; failed possible, cancelled jamais
template: feature-impl
name: "impl — {{workflow-name}}"
inputs:
  spec-issue: "{{deliverable-spec}}"  # livrable de l'étape « spec » : numéro et lien de l'issue
```

Valeurs fournies par le genre `workflow_end` : `{{key}}` (l'id du Workflow terminé), `{{workflow-id}}`, `{{workflow-name}}`, `{{workflow-status}}` et `{{deliverable-<étape>}}` pour chaque étape du template observé (vide pour une étape sans livrable ou qui n'est pas `done` : le livrable d'une étape échouée n'est jamais transmis). La validation vérifie que `<étape>` existe dans `feature-spec`, et refuse tout cycle template → template, `feature-impl` → `feature-spec` compris.

### Séquence

```mermaid
sequenceDiagram
    autonumber
    actor U as Utilisateur
    participant WE as Moteur de Workflow
    participant AR as Archive
    participant TM as Gestionnaire des Triggers
    participant FS as Dépôt
    participant G as git
    U->>WE: lance feature-spec depuis la Run box (idea)
    Note over U,WE: preflight, grill interactif, spec autonome avec gate
    U->>WE: approuve la gate de spec
    WE->>AR: étape spec done, Workflow 57 done
    WE--)TM: workflow-change (workflow 57, projet 3)
    TM->>AR: lit le Workflow 57 : template, statut, date de fin
    alt autre template, statut hors status, fini avant l'armement, pause, needs review
        TM->>TM: aucune occurrence (pendant une pause ou un needs review, la fin est enregistrée comme manquée et ne s'enchaîne pas)
    else feature-spec done après l'armement
        TM->>FS: relit spec-to-impl.yaml, feature-impl.yaml, SKILL.md (to-tickets, implement, tdd, code-review)
        TM->>TM: occurrence, clé 57, Subject 57 (le Workflow terminé lui-même), valeurs workflow-name et deliverable-spec
        TM->>AR: clé consommée ? Workflow de ce trigger running ou waiting pour ce Subject ?
        TM->>G: relit les Start points, puis git worktree add --detach
        TM->>WE: LaunchWorkflow(feature-impl, « impl — ... », spec-issue = livrable de spec)
        WE->>AR: CreateWorkflow 58 + Firing launched + clé 57 consommée
        WE->>WE: preflight autonome
        WE->>AR: étape tickets interactive : Workflow 58 waiting
        WE--)U: Home : le Workflow 58 attend l'utilisateur
    end
    Note over U,WE: l'en-tête du Workflow 58 dit « Launched by trigger spec-to-impl » (Workflow 57)
```

---

## 3. Agent : rebaser mes PR ouvertes en retard

**Cas.** Toutes les 30 minutes, un petit modèle liste les PR ouvertes de l'utilisateur `gh` en retard sur leur base ou en conflit. Il écarte les brouillons et celles marquées `do-not-rebase`, et rend une occurrence par PR à rebaser. Chaque occurrence lance un Workflow `rebase` sur la PR.

- **Clé** : `pr-<n>@<sha de la base>`. Une PR qui reprend du retard plus tard, quand la base a bougé, redéclenche.
- **Subject** : `pr-<n>`. Une seule rebase à la fois par PR.

### Fichier de trigger : `.encordia/triggers/rebase-my-prs.yaml`

```yaml
version: 1
description: Rebaser mes PR ouvertes en retard sur leur branche de base
when:
  agent:
    every: 30m                # 1 min au moins ; optionnel (10d, sans lui : manual only)
    source: opencode
    model: anthropic/claude-haiku-5-5
    effort: low
    permissions: all          # gh passe par bash ; couvert par l'armement
    skills: []
    values: [pr, branch, base] # valeurs que chaque occurrence doit porter
    prompt: |
      List the open pull requests authored by the gh user
      (gh pr list --author @me --state open --json
      number,headRefName,baseRefName,isDraft,labels,mergeStateStatus).
      Keep those whose mergeStateStatus is BEHIND or DIRTY, that are not
      drafts and that have no "do-not-rebase" label. For each one, read the
      sha of its base branch on origin (gh api). Change nothing: no
      checkout, no push, no comment.
      Give one occurrence per pull request to rebase: key
      "pr-<number>@<base sha, 7 characters>", subject "pr-<number>", values
      pr (the number), branch (headRefName) and base (baseRefName).
template: rebase
name: "rebase PR {{pr}}"
inputs:
  pr: "{{pr}}"
  branch: "{{branch}}"
  base: "{{base}}"
```

Comme pour un bloc `items`, Encordia ajoute lui-même au prompt la consigne du livrable et le format du bloc d'occurrences (un bloc `occurrences` de lignes JSON, comme le bloc `items`) et les `values` déclarées. La Réponse marquée attendue ressemble à ceci :

````text
<deliverable>
```occurrences
{"key": "pr-42@a1b2c3d", "subject": "pr-42", "values": {"pr": "42", "branch": "feat/391-triggers", "base": "main"}}
{"key": "pr-17@a1b2c3d", "subject": "pr-17", "values": {"pr": "17", "branch": "fix/watch-wal", "base": "main"}}
```
</deliverable>
````

Un bloc vide signifie qu'il n'y a aucune occurrence. Pas de Réponse marquée, ou un bloc illisible, est un Trigger check failure.

### Template lancé (esquisse) : `.encordia/workflows/rebase.yaml`

```yaml
version: 1
description: Rebase one PR on its base branch, push it once approved
inputs:
  - id: pr
    question: The pull request number
  - id: branch
    question: Its head branch
  - id: base
    question: Its base branch
steps:
  - id: rebase
    source: opencode
    model: anthropic/claude-sonnet-5-5
    effort: medium
    interactive: false
    permissions: all
    gate: true
    prompt: |
      Run gh pr checkout {{pr}} (branch {{branch}}), git fetch origin, then
      git rebase origin/{{base}}. Resolve conflicts keeping the intent of both
      sides, run cargo test. Do not push.
    deliverable: The conflicts met and how they were resolved, and the test results.
  - id: push
    needs: [rebase]
    source: opencode
    model: anthropic/claude-haiku-5-5
    effort: low
    interactive: false
    permissions: all
    prompt: |
      git push --force-with-lease origin {{branch}}, then comment on PR {{pr}}
      that it was rebased on {{base}}, with the rebase deliverable.
    deliverable: The pushed sha and the comment link.
```

Limite : `gh pr checkout` dans le Workflow worktree échoue si la branche de la PR est déjà extraite ailleurs, par exemple à la racine. Le Workflow échoue alors à sa première étape avec le message de git.

### Séquence

```mermaid
sequenceDiagram
    autonumber
    participant CL as Horloge
    participant TM as Gestionnaire des Triggers
    participant FS as Dépôt
    participant S as Source (opencode run)
    participant GH as gh (lancé par l'agent)
    participant AR as Archive
    participant G as git
    participant WE as Moteur de Workflow
    CL->>TM: every 30m : vérification de rebase-my-prs
    TM->>TM: la vérification précédente tourne encore ? alors sautée
    TM->>FS: relit le trigger, rebase.yaml, SKILL.md (empreinte)
    TM->>S: opencode run --standalone, session choisie par Encordia, haiku variante low, --auto, prompt sur stdin, racine du projet
    S->>GH: gh pr list --author @me --state open --json ...
    GH-->>S: PR 42 BEHIND, PR 17 DIRTY, PR 9 CLEAN, PR 12 brouillon
    S->>GH: gh api (sha de main sur origin)
    S-->>TM: sortie 0
    TM->>AR: IndexNow (opencode), puis dernière Réponse marquée de l'agent principal
    alt sortie non nulle, délai, pas de Réponse marquée, bloc illisible
        TM->>AR: Trigger check failure (raison), réessai à la vérification suivante
    else bloc occurrences
        TM->>TM: pr-42@a1b2c3d (Subject pr-42), pr-17@a1b2c3d (Subject pr-17)
        TM->>AR: clés consommées ? Workflow rebase running ou waiting par Subject ?
        par PR 42 : rien ne bloque
            TM->>G: Start points, git worktree add --detach
            TM->>WE: LaunchWorkflow(rebase, « rebase PR 42 », pr, branch, base)
            WE->>AR: CreateWorkflow + Firing launched + clé consommée
        and PR 17 : un Workflow rebase de la PR 17 attend encore sa gate
            TM->>AR: Firing deferred, clé non consommée
        end
    end
    Note over TM,AR: coût de la session de vérification sur la page du trigger, badge « trigger check » sur la session, comptée hors workflow
    Note over TM,WE: à la vérification suivante, la PR 17 n'est plus signalée si le Workflow en cours l'a rebasée
```

### Variante sans tokens : la même détection en commande structurée (10b)

L'agent apporte du jugement (brouillons, labels, cas ambigus), mais un script versionné fait la même détection exacte gratuitement :

```yaml
version: 1
description: Rebaser mes PR ouvertes en retard (détection par script)
when:
  command:
    run: [scripts/prs-to-rebase.sh]   # un argument par valeur, jamais de shell lancé par Encordia
    mode: structured                  # une ligne JSON {"key","subject","values"} par occurrence
    values: [pr, branch, base]
    every: 30m
    timeout: 60s                      # 60 s par défaut, 10 min au plus
template: rebase
name: "rebase PR {{pr}}"
inputs:
  pr: "{{pr}}"
  branch: "{{branch}}"
  base: "{{base}}"
```

En mode front, le bloc devient `run: [cargo, test]` et `mode: edge` avec `on: failure`. Les valeurs fournies sont alors `{{stdout}}` et `{{exit-code}}`.

---

## Décisions

Les points que les diagrammes avaient fait apparaître sont tranchés dans la spec #387 et dans les ADR :

- **Occurrence reportée ou perdue, plusieurs occurrences d'un même Subject** : une occurrence `deferred` reste en attente et est retentée quand le Workflow qui la bloque quitte `running` et `waiting`, sauf une échéance cron, qui s'éteint ; un lancement consomme toutes les clés en attente du Subject avec les valeurs de la plus récente ; une fin de Workflow pendant une pause ou un needs review est enregistrée comme manquée et ne s'enchaîne pas ; un refus garde sa clé, avec un Firing par raison. Voir [ADR 0043](adr/0043-a-trigger-launches-workflows-through-occurrences-whose-keys-encordia-consumes.md).
- **Subject par défaut d'une fin de Workflow** : le Workflow terminé lui-même, donc deux specs donnent deux `feature-impl` en parallèle. Aucun champ `subject:` dans le fichier pour l'instant. Voir l'ADR 0043.
- **Noms des valeurs** : une seule syntaxe de marqueur, `a-z`, `0-9` et `-`, et les genres à valeurs dynamiques les déclarent dans `values`. Voir [ADR 0044](adr/0044-trigger-kinds-are-an-internal-extension-point-declared-under-one-when-key.md).
- **Nom de Workflow après substitution** : les caractères de contrôle deviennent des espaces et le nom est coupé à 100 caractères (règle de `validate_name`), jamais un refus.
- **Bloc d'occurrences d'un agent** (10c) : un bloc `occurrences` de lignes JSON dans les balises du livrable, comme le bloc `items` ; Encordia ajoute au prompt la consigne du livrable, le format du bloc et les `values` déclarées, et une ligne sans une valeur déclarée est un échec de vérification, les autres lignes passant. Voir l'ADR 0044 et la spec #387.
- **Vérification manuelle et triggers manual only** (10d) : un bouton « Check now » sur un trigger armé `cron`, `command` ou `agent` fait la vérification tout de suite (clé `manual:<RFC 3339>` pour `cron`, prochaine échéance inchangée ; pour `command` et `agent`, les règles d'une vérification due, le début devient la base de `every`, et le Baseline check en attente est celui qu'on fait). Elle est refusée hors Arming, à revoir, invalide, supprimé, pendant la Trigger pause et pendant une vérification. `every` est optionnel pour `command` et `agent` : sans lui, le trigger n'est vérifié que par ce bouton (« Manual only », ni prochaine échéance ni Baseline check). Cas de référence : un script `gh` structuré qui imprime une Occurrence par commentaire de revue à traiter, la PR comme Subject, lancé quand l'utilisateur appuie. Voir [ADR 0049](adr/0049-a-manual-check-is-a-trigger-check-the-user-asks-for-a-command-or-agent-trigger-without-every-is-checked-only-by-hand.md).
