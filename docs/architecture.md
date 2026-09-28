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
| Stockage | rusqlite (feature `bundled`), mode WAL, busy timeout. Jalon 1 (`vibetrace index`) : écriture séquentielle, une transaction par session. Depuis le jalon 2b (`vibetrace serve`), un thread écrivain unique + channels (`std::sync::mpsc`) est l'unique chemin d'écriture vers l'Archive, partagé par `index`, `index --watch` et `serve` ; chaque requête de l'API lit par sa propre connexion lecture seule, dans une transaction de lecture (un snapshot cohérent, WAL). Lignes brutes conservées pour pouvoir re-parser | 1 |
| Async / HTTP / SSE | tokio + axum (`axum::response::sse`) | 2b |
| Surveillance des fichiers | notify + notify-debouncer-full | 2a |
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
Liste et avancement dans `docs/roadmap.md` (les numéros de la colonne « Arrive au jalon » y renvoient).
