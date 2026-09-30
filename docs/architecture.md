# vibetrace : architecture et choix techniques

_Décidé le 25/09/2026. Le mainteneur découvre Rust et l'apprend sur ce projet._

## Principe
- Un seul binaire Rust : il indexe les sessions, les stocke, sert l'API et embarque l'interface web.
- Interface en React/TypeScript.
- Inspiration fonctionnelle pour la partie lecture seule : [tracetree](https://github.com/viktoravelino/tracetree) (Bun/React, MIT).

## Organisation du dépôt
```
crates/
  vibetrace-core/   bibliothèque : modèle commun, trait SourceAdapter, adaptateurs, prix
  vibetrace/        binaire CLI (clap), API axum (REST + SSE) et front web embarqué (rust-embed)
web/                interface React + Vite + TypeScript
fixtures/           sessions synthétiques/anonymisées pour les tests
docs/               besoin fonctionnel, architecture
```

## Serveur (Rust)
| Besoin | Crate | Arrive au jalon |
|---|---|---|
| CLI | clap | 0 ✅ |
| Parsing JSONL | serde / serde_json : enums taggés + variante `#[serde(other)] Unknown` | 0 ✅ |
| Erreurs | anyhow (appli), thiserror (lib) | 0 ✅ |
| Logs / debug | tracing + tracing-subscriber | 0 ✅ |
| Tests | insta (snapshots sur les fixtures) | 0 ✅ |
| Stockage | rusqlite (feature `bundled`), mode WAL, busy timeout. Jalon 1 (`vibetrace index`) : écriture séquentielle, une transaction par session. Depuis le jalon 2b (`vibetrace serve`), un thread écrivain unique + channels (`std::sync::mpsc`) est l'unique chemin d'écriture vers l'Archive, partagé par `index`, `index --watch` et `serve` ; chaque requête de l'API lit par sa propre connexion lecture seule, dans une transaction de lecture (un snapshot cohérent, WAL). Lignes brutes conservées pour pouvoir re-parser. Depuis le jalon 3 bis (ADR 0004), le magasin contient aussi des données utilisateur qu'aucune reconstruction ne touche (projets déclarés ou masqués, puis sessions lancées) : elles passent par le même thread écrivain, sous forme de requêtes (`WriterRequest`) à réponse par channel, jamais par une connexion d'écriture de l'API | 1, 3 bis |
| Async / HTTP / SSE | tokio + axum (`axum::response::sse`) | 2b |
| Surveillance des fichiers | notify + notify-debouncer-full | 2a |
| Types partagés avec le front | ts-rs | 3 |
| Front embarqué | rust-embed | 3 |
| Distribution | cargo-dist (Homebrew, installateur shell) | release |
| Jeton d'accès de l'API | `getrandom` (32 octets aléatoires, 64 caractères hex), en-têtes `Origin`/`Host` et jeton vérifiés par un middleware axum | 3 bis |
| Terminal du navigateur | `portable-pty` (PTY côté serveur), `libc` (signaux), WebSocket d'axum (`tokio-tungstenite` seulement pour les tests) ; côté front `@xterm/xterm` et `@xterm/addon-fit` | 3 bis |

## Projets (jalon 3 bis a)
- La résolution d'un répertoire de travail en projet vit dans le binaire `vibetrace` (`project.rs`), pas dans `vibetrace-core` : elle lit le système de fichiers. Elle remonte jusqu'au premier `.git` (dossier : racine du projet ; fichier : worktree ou sous-module, lu via `gitdir` et `commondir`), sans jamais lancer `git`. Sans dépôt git, le projet est le répertoire de travail lui-même. Une session sans `cwd` n'a pas de ligne : elle appartient au projet virtuel « No project ».
- Deux tables de données utilisateur, à côté des tables dérivées de l'ADR 0003 : `projects` (`id`, `root` unique, `declared`, `hidden`) et `session_projects` (session → projet, avec le nom du worktree). Elles ne se déduisent pas des lignes brutes (le dépôt peut avoir disparu) : une réindexation n'y touche jamais, et le rattachement d'une session est figé à sa première indexation. Les ids de projet sont stables pour la vie de l'Archive.
- Migration : `PRAGMA user_version` passe de 1 à 2 en une transaction, sans perdre de ligne (un fichier neuf s'ouvre directement en v2). Au début de chaque indexation complète, le thread écrivain rattache les sessions archivées qui n'ont pas encore de projet, à partir de leur seul `cwd` dérivé, y compris celles dont le fichier a disparu.
- Requêtes d'écriture : `DeclareProject` (résout le chemin saisi, qui doit être un dossier absolu existant, en suivant d'abord ses liens symboliques comme le font les Sources pour leur `cwd`, puis crée ou retrouve le projet et l'affiche de nouveau s'il était masqué) et `SetProjectHidden`, envoyées par l'API (`POST /api/projects`, `PATCH /api/projects/{id}`) au thread écrivain avec un channel de réponse. Les lectures (`GET /api/projects`, `GET /api/projects/{id|none}`, champ `project` des lignes et du détail de session) restent en lecture seule, comme celles des sessions ; le coût d'un projet additionne les coûts enregistrés et estimés des agents (ADR 0002) et reste marqué estimé dès qu'une part l'est.

## Sécurité de l'API (jalon 3 bis a)
- Toutes les routes `/api` (lectures, flux SSE compris) passent par un middleware : `Host` doit être `127.0.0.1:<port>` ou `localhost:<port>` et `Origin`, s'il est présent, l'un des deux mêmes hôtes (sinon `403`, protection contre le DNS rebinding et les requêtes d'un autre site) ; puis un jeton, en cookie `vibetrace_token` ou en `Authorization: Bearer`, comparé en temps constant (sinon `401`). Les routes des terminaux et le WebSocket passent par la même couche (jalon 3 bis b) ; le WebSocket exige en plus un en-tête `Origin` (`403` sans lui) : un navigateur en envoie toujours un et un WebSocket n'a pas de CORS, donc seule la page de vibetrace peut s'y attacher.
- Le jeton est un fichier `0600` (`<data dir>/vibetrace/token`, indépendant de `--db`), créé au premier `serve` et réutilisé ensuite ; `vibetrace token rotate` le remplace (fichier temporaire renommé), sans effet sur un `serve` en cours qui lit le jeton une seule fois au démarrage. `AppState` porte le jeton et le port.
- Le front embarqué reste public (il ne contient aucune donnée de session). Une page demandée avec `?token=` reçoit un `303` vers la même adresse sans `token` ; si le jeton est valide, la réponse pose le cookie `HttpOnly; SameSite=Strict`. En développement, le proxy de `npm run dev` réécrit `Host` et `Origin` et ajoute le jeton (`VIBETRACE_TOKEN`).

## Terminaux (jalon 3 bis b)
- Un **Terminal** est l'interface interactive d'une Source (`claude` ou `omp`), lancée comme enfant direct d'un PTY côté serveur ; le module `terminal` du binaire `vibetrace` (`terminal.rs`, `terminal/relay.rs`, `terminal/state_files.rs`) la porte, pas `vibetrace-core` (il lance des processus et lit hors des fichiers de session). Un Terminal vit dans `serve`, jamais dans l'onglet ni dans l'Archive : à l'arrêt de `serve`, tous sont tués.
- Threads + channels, sans verrou partagé (`Terminals` est un handle clonable) : un **thread gestionnaire** possède tous les PTY et lit un unique channel `mpsc` de `Request` (demandes de l'API asynchrone : lancer, reprendre, lister, lire, fermer, attacher une vue, saisie, redimensionnement, arrêt ; rapports des threads de chaque Terminal). Chaque Terminal a un thread lecteur (sortie du PTY, ajoutée à un tampon de rejeu de 256 Kio puis envoyée aux vues), un thread d'écriture (la saisie, que le gestionnaire lui transmet par un channel : une Source qui ne lit pas son entrée bloque ce seul thread, jamais le gestionnaire) et un thread d'attente (code de sortie, puis un court délai de grâce avant de prévenir les vues même si un petit-enfant tient encore le PTY). Un thread minuteur envoie `Poll` chaque seconde. Les changements (`TerminalChange`) sortent par un `tokio::sync::broadcast` que `GET /api/events` relaie en événement SSE `terminal-change`.
- Le PTY démarre en 80x24 et prend la taille du dernier `resize` reçu d'une vue. Le processus reçoit l'environnement de `serve` plus `TERM=xterm-256color`, jamais un shell : modèle, nom et id de session sont des arguments séparés, le modèle passe une liste blanche de caractères, le répertoire de travail vient d'une liste autorisée (racine du projet, worktrees connus, répertoire enregistré de la session reprise). Le programme se cherche dans le `PATH` de `serve` à chaque lancement.
- Vues : chaque connexion WebSocket (`relay.rs`) est une vue ; elle reçoit le rejeu puis la sortie en direct (messages binaires) et un message texte JSON `exit`, et envoie des octets de saisie (binaires) et des messages texte `resize`. Le channel d'une vue est borné (512 événements) : une vue en retard est déconnectée sans jamais bloquer le gestionnaire, et le navigateur se reconnecte et retrouve la sortie par le rejeu.
- Fermeture : `DELETE /api/terminals/{id}` et l'arrêt de `serve` envoient `SIGHUP` à la Source, puis `SIGKILL` après 3 s si elle tourne encore ; l'arrêt de `serve` n'attend que la fin de toutes les Sources, pour ne laisser aucun orphelin.
- Suivi des sessions (ADR 0005) : chaque seconde, le gestionnaire lit le fichier d'état que la Source tient pour son processus, `~/.claude/sessions/<pid>.json` (champ `sessionId`) pour Claude Code, `~/.omp/agent/terminal-sessions/<tty>` (ligne 2 : fichier de session courant) pour oh-my-pi. Les fichiers d'état ne sont pas une API publique : `state_files.rs` est tolérant (fichier absent, illisible ou de format inconnu = « pas d'information »), et un fichier modifié avant le démarrage du processus est ignoré (pids et noms de tty sont réutilisés). Quand la session change, l'ancienne passe dans `previous_sessions`, la nouvelle est enregistrée et le changement annoncé. Claude Code reçoit `--session-id <uuid>` : sa première session est connue dès le lancement, sans attendre le premier sondage ; oh-my-pi n'a pas cette option, sa première session vient du fichier d'état.
- Sessions lancées : la table `launched_sessions` (`source`, `session_id`, `requested_model`, `name`, `launched_at`, clé primaire `(source, session_id)`) est une donnée utilisateur comme `projects`, qu'aucune reconstruction ne touche et qui ne dépend pas de la présence de la session dans l'Archive ni sur disque. Elle s'écrit uniquement par le thread écrivain, requête `WriterRequest::RecordLaunchedSession` : insertion, `launched_at` conservé, un modèle ou nom non vide remplace, un vide conserve. Seul le gestionnaire la demande, avec un channel de réponse : à l'ouverture d'un Terminal dont la session est connue d'avance (lancement Claude Code, reprise) et à chaque session que le fichier d'état nomme. L'ouverture ou le changement de session n'est annoncé qu'après la réponse, et `POST /api/terminals` ne répond qu'ensuite, pour qu'un client qui réagit trouve la session déjà lancée. Le modèle demandé et le nom vont à la première session du Terminal seulement ; `requested_model` est stocké mais pas exposé. L'API expose `launched` et `name` (lignes et détail de session) et `worktrees` (détail de projet, calculés depuis les sessions du projet, sans lancer `git`, en écartant les répertoires disparus).
- Migration : `PRAGMA user_version` passe de 2 à 3 en une transaction, sans perdre de ligne (un fichier neuf s'ouvre directement en v3).
- Routes : `POST/GET /api/terminals` (lancement ou reprise, liste par projet), `GET/DELETE /api/terminals/{id}`, `GET /api/terminals/{id}/ws`. Les tests d'intégration font tourner le vrai routeur sur un `TcpListener` avec un faux programme et des répertoires d'état temporaires (`TerminalConfig`).

## Interface (TypeScript)
React + Vite, Tailwind + shadcn/ui, TanStack Query, React Flow (`@xyflow/react`) + ELK.js pour le graph, SVG maison pour la timeline / le chemin critique, ECharts ou Recharts pour le tableau de bord. L'écran de pilotage (`/terminals/:terminalId`) affiche le Terminal avec xterm.js, relié au WebSocket (octets binaires, messages JSON `resize` et `exit`, reconnexion avec attente croissante et effacement de la vue avant le rejeu), à côté du graph de la session courante ; l'événement SSE `terminal-change` invalide les requêtes des Terminaux, des sessions et du projet ouverts.

## Règles pour débuter en Rust
- Structures qui possèdent leurs données (`String`, `Vec`), cloner sans complexe, pas de lifetimes dans les structs.
- Threads + channels plutôt qu'état partagé (`Arc<Mutex<…>>` seulement si nécessaire).
- Un seul trait, `SourceAdapter`, pour les sources (claude-code, omp). Pas de généricité avancée au début.
- `RUST_BACKTRACE=1`, `RUST_LOG=debug`, rust-analyzer + CodeLLDB dans l'éditeur.

## Jalons
Liste et avancement dans `docs/roadmap.md` (les numéros de la colonne « Arrive au jalon » y renvoient).
