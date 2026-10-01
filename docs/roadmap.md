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
   - [x] archive SQLite (ADR 0003) : lignes brutes = vérité, tables normalisées dérivées (modèle actuel, usage par agent), coût estimé jamais stocké
   - [x] `vibetrace index` : les deux sources par défaut, `--source` pour restreindre ; réindexation d'une session entière si taille ou mtime a changé (l'incrémental par offset est arrivé avec le jalon 2a)
   - [x] écritures séquentielles, une transaction par session ; le thread écrivain + channel arrive avec le jalon 2b
   - [x] base dans `dirs::data_dir()/vibetrace/vibetrace.db`, option `--db`
2. Surveillance live + API axum + SSE (`vibetrace serve`). Deux features successives, l'indexation live d'abord.
   - [x] 2a indexation live : `vibetrace index --watch` (notify + debounce), ajout incrémental des lignes brutes par offset avec vérification de la dernière ligne, Session changes affichés
   - [x] 2b `vibetrace serve` : API axum en lecture sur l'archive, SSE des Session changes, thread écrivain + channel
3. Interface : liste des sessions, graph d'agents, panneau de détail (prompts, outils). Deux features successives ; les diffs (3c) sont reportés, voir les questions ouvertes.
   - [x] 3a liste des sessions, graph d'agents (React Flow + ELK.js), panneau de détail sur les données déjà exposées (stats, appels d'outils sans arguments ni résultats), live via SSE, front embarqué dans le binaire (`rust-embed`), types partagés (`ts-rs`)
   - [x] 3b prompts, réponses et appels d'outils complets (arguments, résultats, erreurs) : `Agent.timeline` (`TimelineEntry`, `ToolResult`, `ts-rs`), adaptateurs Claude Code et oh-my-pi, endpoint `GET /api/sessions/{source}/{session_id}/agents/{agent_id}`, composant Timeline dans le panneau de détail (repliable, liens vers les sous-agents, rafraîchissement live via SSE)
   - [ ] Questions ouvertes : statut live de chaque agent dans le graph (en cours, terminé, en erreur, comme une exécution de pipeline de CI) quand une Source donne un signal fiable ; tests e2e (Playwright) quand l'interface grossira ; 3c diffs reconstruits depuis les appels d'outils Edit/Write (reporté : le jalon 3 est terminé sans) ; titres que les Sources écrivent elles-mêmes (`ai-title` de Claude Code, `title` d'oh-my-pi) affichés pour toutes les sessions
3 bis. **Projets et sessions lancées** : vibetrace passe de l'observation au pilotage (ADR 0004) : depuis un projet, on lance ou on reprend une session sur Claude Code ou oh-my-pi dans un terminal interactif du navigateur, à côté du graph d'agents en direct. Deux features successives, la vue projet d'abord.
   - [x] 3 bis a vue projet (spec #63) : résolution du projet depuis la racine git (worktrees rattachés à leur dépôt principal) figée à la première indexation, Archive en schéma v2 (tables `projects` et `session_projects`, données utilisateur que ADR 0003 ne reconstruit pas), projets déclarés et masqués, API `GET/POST /api/projects`, `GET/PATCH /api/projects/{id}`, sécurité de l'API (jeton d'accès persistant, cookie, contrôle des en-têtes `Origin` et `Host`, `vibetrace token rotate`), liste des projets (`/`) et page projet, liste plate des sessions déplacée à `/sessions`
   - [x] 3 bis b lancement et reprise de sessions dans un terminal du navigateur (spec #72) : Terminal = PTY côté serveur (macOS et Linux) relayé par WebSocket vers xterm.js, lancement et reprise (même session, jamais un fork) pour Claude Code et oh-my-pi avec choix du modèle, dans le répertoire du projet ou d'un de ses worktrees ; la session en cours dans un Terminal est suivie via les fichiers d'état runtime de chaque Source (ADR 0005), y compris après un `/clear` ; Archive en schéma v3 (table `launched_sessions`, donnée utilisateur que ADR 0003 ne reconstruit pas, badge « launched » et nom dans les listes de sessions) ; API `GET/POST /api/terminals`, `GET/DELETE /api/terminals/{terminal_id}`, `GET /api/terminals/{terminal_id}/ws`, Terminals arrêtés proprement à l'arrêt de `serve` ; worktrees sur la page projet, formulaire « New session » et section Terminals, Resume et Open terminal sur la page de session, écran de pilotage (`/terminals/{id}`) : terminal xterm.js avec reconnexion, graph d'agents en direct et sessions précédentes du Terminal
4. Tableau de bord multi-sessions + chemin critique. Repoussé après le jalon 5 (décidé le 30/09/2026) : le tableau de bord profitera des coûts par étape de workflow.
   - [ ] Questions ouvertes : durée active d'un agent : runs multiples d'un sous-agent oh-my-pi réveillé par IRC, dont le temps mort entre deux runs fausse aujourd'hui la durée et donc le chemin critique (#16)
5. **Templates de workflow** : une équipe versionne dans son repo un template YAML (`.vibetrace/workflows/<nom>.yaml`) qui décrit son workflow d'agents : les étapes avec, pour chacune, la Source, le modèle, l'effort, les skills, le prompt initial et le livrable transmis aux étapes suivantes ; leurs dépendances (le parallélisme en découle) ; les étapes interactives ou autonomes, avec ou sans validation de l'utilisateur. Chaque étape tournera dans sa propre session (ADR 0006) ; le template est validé strictement (ADR 0007). vibetrace l'affiche sous forme de graph. Premier pas vers le cap du projet : mesurer et optimiser le coût d'exécution d'un workflow d'équipe. Le template reste optionnel : une session sans template s'observe comme avant. Une seule feature : le rattachement des sessions passe au jalon 6.
   - [x] format du template et validation (spec #87) : `vibetrace template check`, avec le workflow `/feature` de ce repo comme cas de référence (`.vibetrace/workflows/feature.yaml`)
   - [x] graph du workflow prévu dans l'interface (spec #87) : page projet, API des templates
   - [ ] Questions ouvertes : prompt dans un fichier à part (`prompt_file`) si le besoin apparaît à l'usage (le format de la liste d'un livrable pour `for_each` est tranché au jalon 6)
6. **Exécution des workflows** : vibetrace lance lui-même un workflow depuis l'interface ; le moteur tourne dans `serve` (ADR 0008), pas de commande CLI d'exécution dans ce jalon (une CLI cliente de l'API pourra venir plus tard). Chaque étape tourne dans une session indépendante sur sa Source (Claude Code ou oh-my-pi), avec le modèle, l'effort, les skills et les permissions du template, dans l'ordre des dépendances et en parallèle quand c'est possible, toutes dans le même répertoire (racine du projet ou un de ses worktrees, choisi au lancement). vibetrace sait ainsi sans ambiguïté quelle session appartient à quelle étape de quel workflow, ce qui fiabilise les coûts du jalon 7. Le template `feature` remplace alors la skill `/feature` (ADR 0006). Trois features successives :
   - [x] 6a étapes autonomes (spec #97) : mode non interactif des Sources (`claude -p --output-format stream-json`, `omp -p --mode json`), fin d'étape à la fin du processus ; champs de template `permissions` (`default`, `edits`, `all`) et `deliverables_from` (par défaut les `needs` directs) ; livrable = dernière réponse de l'agent principal lue dans l'Archive, transmis dans le prompt, archivé et visible ; gates validées ou refusées avec un commentaire renvoyé à la même session ; arrêt d'un workflow ; Archive en schéma v4 (workflows et étapes, template figé au lancement) ; lancement nommé (nom saisi ou date et heure) et suivi depuis l'interface, statut des workflows d'un projet. Un template avec une étape interactive ou un `for_each` est refusé au lancement, de même (422) qu'un template dont une skill est introuvable ou dont une étape tourne sur une Source que `serve` n'indexe pas ; une gate refusée dont la reprise n'ajoute aucune Reply fait échouer l'étape
   - [ ] 6b étapes interactives : ouvertes dans un Terminal avec leur prompt initial, terminées par l'utilisateur dans vibetrace ; Takeover d'une étape autonome en échec ou en attente de sa gate
   - [ ] 6c `for_each` (liste des éléments dans un bloc ```` ```items ```` du livrable, une session par élément, en séquence), relance d'une étape en échec, reprise d'un workflow arrêté
   - [ ] Questions ouvertes : un worktree par étape parallèle
7. **Analyse des coûts par workflow** : comparer deux exécutions du même workflow étape par étape (coût, durée, tokens, modèle) pour choisir modèles et skills, et suivre l'évolution du coût d'un workflow dans le temps pour repérer vite une dérive.
   - [ ] vue comparative de deux exécutions
   - [ ] évolution du coût par workflow et par étape
   - [ ] Questions ouvertes : comparer un coût enregistré (omp) et un coût estimé (Claude Code) dans une même exécution (ADR 0002), part du quota d'abonnement
8. **Terminal de la Source dans l'interface** : jalon vidé, son contenu passe au jalon 3 bis b (terminal interactif dans le navigateur). Le numéro est conservé.

V2 : alertes et budgets (dont les dérives de coût d'un workflow), contexte et skills par étape, vue d'équipe, autres Sources.
