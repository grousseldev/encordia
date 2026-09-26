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
  vibetrace/        binaire CLI (clap) ; plus tard serveur axum + front embarqué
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
| Stockage | rusqlite (feature `bundled`), mode WAL, un thread écrivain unique qui reçoit les événements par channel. Lignes brutes conservées pour pouvoir re-parser | 1 |
| Async / HTTP / SSE | tokio + axum (`axum::response::sse`) | 2 |
| Surveillance des fichiers | notify + notify-debouncer-full | 2 |
| Types partagés avec le front | ts-rs | 3 |
| Front embarqué | rust-embed | 3 |
| Distribution | cargo-dist (Homebrew, installateur shell) | release |

## Interface (TypeScript)
React + Vite, Tailwind + shadcn/ui, TanStack Query, React Flow (`@xyflow/react`) + ELK.js pour le graph, SVG maison pour la timeline / le chemin critique, ECharts ou Recharts pour le tableau de bord.

## Règles pour débuter en Rust
- Structures qui possèdent leurs données (`String`, `Vec`), cloner sans complexe, pas de lifetimes dans les structs.
- Threads + channels plutôt qu'état partagé (`Arc<Mutex<…>>` seulement si nécessaire).
- Un seul trait, `SourceAdapter`, pour les sources (claude-code, omp). Pas de généricité avancée au début.
- `RUST_BACKTRACE=1`, `RUST_LOG=debug`, rust-analyzer + CodeLLDB dans l'éditeur.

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
