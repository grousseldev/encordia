## What and why

<!-- What changes, and the need behind it. Link the issue: Closes #123 -->

## Checklist

- [ ] `cargo fmt --all --check` and `cargo clippy --all-targets -- -D warnings` pass
- [ ] `cargo test --all` passes (ts-rs bindings in `web/src/bindings/` committed if they changed)
- [ ] `npm run lint`, `npm test` and `npm run build` pass in `web/` (if the web changed)
- [ ] Tests added or updated
- [ ] `docs/guide.md` and `docs/agents/commands-reference.md` updated if behaviour changed
- [ ] Fixtures are synthetic or anonymized (no real paths, prompts, code or secrets)
