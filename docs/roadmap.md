# vibetrace : jalons

Liste ordonnée des jalons du projet et de leur avancement. Les choix techniques
sont dans `docs/architecture.md`, le besoin dans `docs/besoin-fonctionnel.md`.
Une nouvelle idée s'ajoute avec la skill `roadmap-idea`
(`.agents/skills/roadmap-idea/SKILL.md`).

## Conventions
- Un jalon garde son numéro pour toujours : le code, le README, les ADR et les issues y font référence (« milestone 2 »). On ne renumérote jamais.
- Un jalon inséré entre deux autres prend le numéro du précédent suivi de `bis`, puis `ter`, `quater` (ex. `0 bis` entre 0 et 1). Un jalon ajouté après le dernier prend le numéro suivant.
- Format : `N. **Titre** : ce que le jalon apporte et pourquoi.`, puis ses éléments : `[ ]` à faire, `[x]` fait (le jalon 0 utilise encore ✅).
- Pas de nouveau jalon avant un jalon terminé.

## Jalons
0. **Spike d'apprentissage** : CLI qui lit une session Claude Code (y compris `<sessionId>/subagents/`) et affiche l'arbre des agents avec tokens, durée et coût. Pas de serveur, pas de base.
   - ✅ `vibetrace sessions`, `vibetrace inspect [--prices] [--json]`
   - ✅ lecture tolérante, dédoublonnage des tokens par réponse API, erreurs d'outils, coût via la table LiteLLM
   - ✅ vérifié sur de vraies sessions : `toolUseResult.agentId` relie bien un sous-agent à l'appel qui l'a lancé
   - ✅ lire `agent-<id>.meta.json` (type, description, appel parent ; prioritaire sur le lien via `toolUseResult`)
   - ✅ sous-agents imbriqués : un sous-agent peut en lancer un autre. Tous les fichiers restent à plat dans `subagents/` ; seul `parentAgentId` du `.meta.json` donne le parent (le transcript d'un sous-agent n'a pas de `toolUseResult`)
   - ✅ ajouter une vraie session anonymisée aux fixtures
0 bis. **Adaptateur oh-my-pi, CLI seulement** (`~/.omp/agent/sessions/`), avancé avant l'indexation SQLite pour ne pas figer son schéma sur les seules hypothèses de Claude Code.
   - ✅ `OmpAdapter` (`SourceAdapter`) : parsing tolérant, validation de fichier (`NotASession`), coût enregistré (`recorded_cost`) prioritaire sur le coût estimé LiteLLM (ADR 0002), affichage `$`/`~$`/`$?`
   - ✅ arbre de sous-agents reconstruit à partir des noms de fichiers (spawn par lot, imbrication, tombstones)
   - ✅ `--source omp|claude-code` (défaut `omp`) sur `sessions`/`inspect`, adaptateur choisi une fois comme objet trait `&dyn SourceAdapter`
   - ✅ fixture omp réelle anonymisée (`anonymise-trace`)
1. Indexation de tout l'historique dans SQLite + téléchargement/cache de la table de prix. Deux features successives, la table de prix d'abord.
   - [x] table de prix : téléchargement automatique depuis LiteLLM (`ureq`) si le cache est absent ou a plus de 7 jours, `vibetrace prices update` pour forcer, cache dans `dirs::cache_dir()/vibetrace/`, jamais fatal hors ligne, `--prices` reste une surcharge
   - [ ] archive SQLite (ADR 0003) : lignes brutes = vérité, tables normalisées dérivées (modèle actuel, usage par agent), coût estimé jamais stocké
   - [ ] `vibetrace index` : les deux sources par défaut, `--source` pour restreindre ; réindexation d'une session entière si taille ou mtime a changé (l'incrémental par offset vient au jalon 2)
   - [ ] écritures séquentielles, une transaction par session ; le thread écrivain + channel arrive au jalon 2 avec le watcher
   - [ ] base dans `dirs::data_dir()/vibetrace/vibetrace.db`, option `--db`
2. Surveillance live + API axum + SSE (`vibetrace serve`).
3. Interface : liste des sessions, graph d'agents, panneau de détail (prompts, outils, diffs).
4. Tableau de bord multi-sessions + chemin critique.

V2 : pilotage via `claude -p --output-format stream-json` et le protocole RPC NDJSON d'oh-my-pi.
