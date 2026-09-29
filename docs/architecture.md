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

## Projets (jalon 3 bis a)
- La résolution d'un répertoire de travail en projet vit dans le binaire `vibetrace` (`project.rs`), pas dans `vibetrace-core` : elle lit le système de fichiers. Elle remonte jusqu'au premier `.git` (dossier : racine du projet ; fichier : worktree ou sous-module, lu via `gitdir` et `commondir`), sans jamais lancer `git`. Sans dépôt git, le projet est le répertoire de travail lui-même. Une session sans `cwd` n'a pas de ligne : elle appartient au projet virtuel « No project ».
- Deux tables de données utilisateur, à côté des tables dérivées de l'ADR 0003 : `projects` (`id`, `root` unique, `declared`, `hidden`) et `session_projects` (session → projet, avec le nom du worktree). Elles ne se déduisent pas des lignes brutes (le dépôt peut avoir disparu) : une réindexation n'y touche jamais, et le rattachement d'une session est figé à sa première indexation. Les ids de projet sont stables pour la vie de l'Archive.
- Migration : `PRAGMA user_version` passe de 1 à 2 en une transaction, sans perdre de ligne (un fichier neuf s'ouvre directement en v2). Au début de chaque indexation complète, le thread écrivain rattache les sessions archivées qui n'ont pas encore de projet, à partir de leur seul `cwd` dérivé, y compris celles dont le fichier a disparu.
- Requêtes d'écriture : `DeclareProject` (résout le chemin saisi, qui doit être un dossier absolu existant, en suivant d'abord ses liens symboliques comme le font les Sources pour leur `cwd`, puis crée ou retrouve le projet et l'affiche de nouveau s'il était masqué) et `SetProjectHidden`, envoyées par l'API (`POST /api/projects`, `PATCH /api/projects/{id}`) au thread écrivain avec un channel de réponse. Les lectures (`GET /api/projects`, `GET /api/projects/{id|none}`, champ `project` des lignes et du détail de session) restent en lecture seule, comme celles des sessions ; le coût d'un projet additionne les coûts enregistrés et estimés des agents (ADR 0002) et reste marqué estimé dès qu'une part l'est.

## Sécurité de l'API (jalon 3 bis a)
- Toutes les routes `/api` (lectures, flux SSE compris) passent par un middleware : `Host` doit être `127.0.0.1:<port>` ou `localhost:<port>` et `Origin`, s'il est présent, l'un des deux mêmes hôtes (sinon `403`, protection contre le DNS rebinding et les requêtes d'un autre site) ; puis un jeton, en cookie `vibetrace_token` ou en `Authorization: Bearer`, comparé en temps constant (sinon `401`). Le futur WebSocket du terminal (jalon 3 bis b) passera par la même couche.
- Le jeton est un fichier `0600` (`<data dir>/vibetrace/token`, indépendant de `--db`), créé au premier `serve` et réutilisé ensuite ; `vibetrace token rotate` le remplace (fichier temporaire renommé), sans effet sur un `serve` en cours qui lit le jeton une seule fois au démarrage. `AppState` porte le jeton et le port.
- Le front embarqué reste public (il ne contient aucune donnée de session). Une page demandée avec `?token=` reçoit un `303` vers la même adresse sans `token` ; si le jeton est valide, la réponse pose le cookie `HttpOnly; SameSite=Strict`. En développement, le proxy de `npm run dev` réécrit `Host` et `Origin` et ajoute le jeton (`VIBETRACE_TOKEN`).

## Interface (TypeScript)
React + Vite, Tailwind + shadcn/ui, TanStack Query, React Flow (`@xyflow/react`) + ELK.js pour le graph, SVG maison pour la timeline / le chemin critique, ECharts ou Recharts pour le tableau de bord.

## Règles pour débuter en Rust
- Structures qui possèdent leurs données (`String`, `Vec`), cloner sans complexe, pas de lifetimes dans les structs.
- Threads + channels plutôt qu'état partagé (`Arc<Mutex<…>>` seulement si nécessaire).
- Un seul trait, `SourceAdapter`, pour les sources (claude-code, omp). Pas de généricité avancée au début.
- `RUST_BACKTRACE=1`, `RUST_LOG=debug`, rust-analyzer + CodeLLDB dans l'éditeur.

## Jalons
Liste et avancement dans `docs/roadmap.md` (les numéros de la colonne « Arrive au jalon » y renvoient).
