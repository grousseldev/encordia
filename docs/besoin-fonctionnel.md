# vibetrace : besoin fonctionnel

_Affiné le 25/09/2026 par questions-réponses, complété le 27/09/2026 (cap des workflows d'agents) et le 29/09/2026 (pilotage de sessions, ADR 0004)._

## Vision
Une web app locale, open source, qui affiche en direct (et en replay) le graph des agents et sous-agents d'une session de dev IA, avec pour chaque agent ses stats (tokens, durée, coût) et le détail de ce qu'il a fait.

**Pilotage** : vibetrace n'est plus seulement un outil d'observation (ADR 0004). C'est l'endroit où l'on développe une feature : depuis un **projet** (le dépôt git dans lequel tournent les sessions, worktrees compris), l'utilisateur lance ou reprend une session sur Claude Code ou oh-my-pi, avec le modèle de son choix, dans un **terminal** de l'interface (l'interface propre de la Source, exécutée côté serveur et relayée au navigateur), à côté du graph d'agents en direct de cette session. Lancer une session n'est donc plus exclu du périmètre. Comme l'API expose des prompts et du code, et lancera un programme, chaque route exige un jeton d'accès et vérifie les en-têtes `Origin` et `Host`. Livré en deux temps (jalon 3 bis) : la vue projet et le jeton d'abord, le lancement dans un terminal ensuite.

**Cap** : vibetrace évolue d'un outil d'observation de sessions vers un outil de workflows d'agents pour une équipe. L'équipe versionne dans son repo un template YAML qui décrit les étapes de son workflow : pour chacune la Source, le modèle, l'effort et les skills, plus les dépendances, le parallélisme, le caractère interactif ou autonome et les entrées/sorties. Chaque étape tourne dans une session indépendante. vibetrace exécute ce workflow, mesure le coût, la durée et les tokens de chaque étape et de chaque exécution et suit l'évolution des coûts dans le temps. But : maîtriser les dépenses de l'équipe et avoir des données pour optimiser le workflow (modèle par tâche, skills, fenêtre de contexte). Tout reste local, et le template optionnel : une session sans template reste observable comme aujourd'hui.

## Périmètre MVP
- **Sources** : Claude Code (y compris Agent SDK) et oh-my-pi (fork de l'agent pi / pi-mono). Copilot hors périmètre pour l'instant.
- **Collecte zéro config** : lecture et suivi (watch) des transcripts/sessions déjà écrits sur disque par les outils, sans modifier le code ni la config de l'utilisateur.
- **Temporalité** : live (le graph se construit pendant l'exécution) + replay des sessions passées.
- **Graph** : un nœud = un agent ou un sous-agent. Le détail s'affiche dans un panneau latéral quand on sélectionne un nœud.
- **Détail par agent** : prompts et réponses, appels d'outils (arguments, résultats, erreurs), fichiers modifiés (diffs, reportés : jalon 3c).
- **Stats par agent** : tokens (input, output, cache read/write), durée, coût. Chaque agent montre aussi la taille de son contexte (le prompt de son dernier appel LLM) rapportée à la fenêtre du modèle selon la table LiteLLM, en direct pendant une session ou une étape (ADR 0016).
- **Coût** : afficher les deux — l'équivalent au tarif API et la consommation du quota d'abonnement.
- **Analyse** : coût de toutes les sessions d'un projet dans le temps, par modèle et par type de token, et suivi des Workflows d'un template étape par étape (jalon 7) ; tableau de bord multi-projets et chemin critique des sessions (jalon 4).
- **Projets** : les sessions sont regroupées par projet (dépôt git, worktrees rattachés à leur dépôt principal, sinon le répertoire de travail). Liste des projets avec sessions, dernière activité et coût total ; page projet ; projets déclarés à la main ou masqués. La page projet montre, pour la racine et chaque worktree, l'état du dépôt (branche, avance et retard sur l'upstream et la branche par défaut depuis le dernier fetch, fichiers non commités, opération git en cours), lu à la demande, sans jamais écrire dans le dépôt (jalon 6f, ADR 0015).
- **Pilotage de sessions** : depuis un projet, lancer ou reprendre une session Claude Code ou oh-my-pi (choix du modèle) dans un terminal interactif du navigateur, avec le graph en direct à côté. Voir ADR 0004.
- **Format** : commande qui lance un serveur localhost, interface dans le navigateur. Une commande pour installer vibetrace, une commande pour le lancer. L'accès à l'API passe par un jeton persistant (lien affiché par `serve`, puis cookie).
- **Stockage** : tout est conservé localement (SQLite), sans limite ni masquage. Le magasin contient l'archive des sessions et, à côté, des données utilisateur qu'aucune reconstruction ne touche (projets déclarés ou masqués, puis sessions lancées).
- **Public** : projet open source, donc packaging, doc et architecture par adaptateurs à soigner.

## Après le MVP : workflows d'agents
Le MVP reste le socle (archive, serveur, interface, tableau de bord). Viennent ensuite, dans `docs/roadmap.md` :
- **Templates de workflow** (jalon 5) : format YAML versionné dans le repo (`.vibetrace/workflows/`), validé strictement (ADR 0007), graph du workflow prévu. Chaque étape a son prompt initial et un livrable transmis aux étapes qui en dépendent, et tournera dans sa propre session (ADR 0006) : le template remplacera la skill `/feature`.
- **Exécution des workflows** (jalon 6) : vibetrace lance chaque étape dans une session indépendante sur Claude Code ou oh-my-pi, depuis l'interface (moteur dans `serve`, ADR 0008). Étapes autonomes (lancement non interactif) ou interactives (terminal de la Source, puis validation de l'utilisateur dans vibetrace). Livrables transmis, archivés et visibles. Une étape peut demander un texte à l'utilisateur au lancement (sa question est dans le template, ADR 0011) : il est figé avec le workflow et donné au prompt de l'étape, y compris à une relance ou une reprise. Le panneau de chaque étape (et de chaque item d'une étape répétée) a un onglet « Diff » (jalon 6e, ADR 0014) : ce que l'étape a changé dans son répertoire, lu dans git entre l'état du répertoire à son premier démarrage et son état actuel (en direct) ou celui de son arrêt (figé dans l'Archive) ; il montre aussi ce qui passe par Bash et les modifications de l'utilisateur, et prévient quand une autre étape a travaillé dans le même répertoire.
- **Remplissage du contexte en direct** (jalon 6 bis, ADR 0016) : taille du contexte de chaque agent (le prompt de son dernier appel LLM) rapportée à la fenêtre du modèle, pour suivre la fenêtre de contexte de la session en cours.
- **Analyse des coûts par workflow** (jalon 7) : coût, temps actif, temps d'attente par cause et contexte de chaque étape et de chaque Workflow, et leur évolution d'un Workflow à l'autre du même template ; pas de comparaison de deux Workflows. La première étape (7a, ADR 0017 et 0018) livre le coût de chaque appel LLM, estimé au prix en vigueur à sa date et avec son propre modèle : l'onglet Usage d'une étape ou d'un item montre son Step cost (toutes ses sessions, relances comprises), sa ventilation par modèle et par type de token et son Cache hit rate, avec la marque `+?` quand des appels d'un modèle inconnu manquent à la somme.
- **Terminal de la Source dans l'interface** (jalon 8) : jalon vidé, son contenu passe au jalon 3 bis b (terminal interactif dans le navigateur, voir « Pilotage » plus haut).

## V2
- Pilotage : rejouer un sous-agent (prompt éventuellement modifié) dans un nouveau run isolé et le comparer à l'original.
- Contrôle du run en cours : pause, stop, réorientation (hooks nécessaires).
- Alertes et budgets, dont la détection des dérives de coût d'un workflow.
- Contexte et skills par étape : compactions, skills réellement chargées et leur poids en tokens (le remplissage de la fenêtre de contexte passe au jalon 6 bis).
- Vue d'équipe : sessions et exécutions de plusieurs développeurs.
- Autres sources : Copilot, Codex CLI, Cursor…

## Hors besoin exprimé
Recherche plein texte, comparaison de sessions hors workflow.

## Points à vérifier / risques
1. **Quota d'abonnement en zéro config** : les transcripts contiennent les tokens mais pas forcément l'état des limites du plan. Il faudra trouver une source fiable ou une estimation.
2. ~~**Format des sessions oh-my-pi**~~ : résolu (voir #7) — JSONL dans `~/.omp/agent/sessions/<cwd-encodé>/`, arbre `id`/`parentId`, `usage` et coût par message ; sous-agents (outil `task`) identifiés par leurs noms de fichiers, adaptateur `OmpAdapter` livré et sélectionnable via `--source omp` (défaut).
3. **Sous-agents Claude Code** : transcripts dans `<sessionId>/subagents/agent-<id>.jsonl`, à relier à l'appel d'outil parent pour construire les arêtes du graph.
4. **Diffs** : à reconstruire à partir des appels d'outils Edit/Write (pas de snapshot git), avec les limites que ça implique pour les modifications faites via Bash. Cela reste vrai pour une session observée (jalon 3c, reporté). Pour une étape d'un workflow, le diff vient en revanche de git, de la base de son répertoire de travail à son état actuel ou à son arrêt (jalon 6e, ADR 0014) : Bash et les modifications de l'utilisateur sont comptés, les fichiers ignorés et ce qui est hors du dépôt ne le sont pas, et deux étapes qui travaillent en même temps dans le même répertoire peuvent voir leurs changements mêlés (un avertissement le signale).
5. **Tarifs des modèles** : table de prix LiteLLM (cache compris) pour le coût équivalent API. La même table donne aussi la fenêtre de contexte de chaque modèle (`max_input_tokens`) ; c'est le maximum du modèle et non la fenêtre configurée par la Source (Claude Code sans `[1m]` tourne sur 200k alors que la table peut en annoncer 1M), donc le pourcentage de remplissage peut être sous-estimé (ADR 0016). Les prix changent : vibetrace garde dans l'Archive une Price history (une ligne par modèle à chaque changement de prix ou de fenêtre) et estime chaque appel au prix en vigueur à sa date ; un appel antérieur à toute version connue prend la plus ancienne (ADR 0018).
6. **Stockage illimité et open source** : les prompts peuvent contenir des secrets. Au minimum, le documenter clairement, même si le masquage n'est pas au MVP.
