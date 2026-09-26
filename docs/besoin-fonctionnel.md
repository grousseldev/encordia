# vibetrace : besoin fonctionnel

_Affiné le 25/09/2026 par questions-réponses._

## Vision
Une web app locale, open source, qui affiche en direct (et en replay) le graph des agents et sous-agents d'une session de dev IA, avec pour chaque agent ses stats (tokens, durée, coût) et le détail de ce qu'il a fait.

## Périmètre MVP
- **Sources** : Claude Code (y compris Agent SDK) et oh-my-pi (fork de l'agent pi / pi-mono). Copilot hors périmètre pour l'instant.
- **Collecte zéro config** : lecture et suivi (watch) des transcripts/sessions déjà écrits sur disque par les outils, sans modifier le code ni la config de l'utilisateur.
- **Temporalité** : live (le graph se construit pendant l'exécution) + replay des sessions passées.
- **Graph** : un nœud = un agent ou un sous-agent. Le détail s'affiche dans un panneau latéral quand on sélectionne un nœud.
- **Détail par agent** : prompts et réponses, appels d'outils (arguments, résultats, erreurs), fichiers modifiés (diffs).
- **Stats par agent** : tokens (input, output, cache read/write), durée, coût.
- **Coût** : afficher les deux — l'équivalent au tarif API et la consommation du quota d'abonnement.
- **Analyse** : dashboard multi-sessions (par projet, jour, modèle, outil) + chemin critique (timeline ou flame graph de ce qui a le plus ralenti ou coûté).
- **Format** : commande qui lance un serveur localhost, interface dans le navigateur.
- **Stockage** : tout est conservé localement (SQLite), sans limite ni masquage.
- **Public** : projet open source, donc packaging, doc et architecture par adaptateurs à soigner.

## V2
- Pilotage : rejouer un sous-agent (prompt éventuellement modifié) dans un nouveau run isolé et le comparer à l'original.
- Contrôle du run en cours : pause, stop, réorientation (hooks nécessaires).
- Autres sources : Copilot, Codex CLI, Cursor…

## Hors besoin exprimé
Alertes/budgets, recherche plein texte, comparaison de runs (sauf via le replay de la V2).

## Points à vérifier / risques
1. **Quota d'abonnement en zéro config** : les transcripts contiennent les tokens mais pas forcément l'état des limites du plan. Il faudra trouver une source fiable ou une estimation.
2. ~~**Format des sessions oh-my-pi**~~ : résolu (voir #7) — JSONL dans `~/.omp/agent/sessions/<cwd-encodé>/`, arbre `id`/`parentId`, `usage` et coût par message ; sous-agents (outil `task`) identifiés par leurs noms de fichiers, adaptateur `OmpAdapter` livré et sélectionnable via `--source omp` (défaut).
3. **Sous-agents Claude Code** : transcripts dans `<sessionId>/subagents/agent-<id>.jsonl`, à relier à l'appel d'outil parent pour construire les arêtes du graph.
4. **Diffs** : à reconstruire à partir des appels d'outils Edit/Write (pas de snapshot git), avec les limites que ça implique pour les modifications faites via Bash.
5. **Tarifs des modèles** : table de prix LiteLLM (cache compris) pour le coût équivalent API.
6. **Stockage illimité et open source** : les prompts peuvent contenir des secrets. Au minimum, le documenter clairement, même si le masquage n'est pas au MVP.
