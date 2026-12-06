## What and why

<!-- One paragraph. Link the issue: Closes #… -->

## Checklist

- [ ] `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`
- [ ] `cargo test --workspace --locked` (and `--test scaffold_e2e -- --ignored` if the CLI or templates changed)
- [ ] Frontend: `npm run lint && npx tsc -b && npm run build` (if `crates/caravel-admin/frontend` changed)
- [ ] `scripts/smoke.sh target/release/blog` and `e2e` Playwright tests (if the API, UI or CLI changed)
- [ ] New client-controlled input has a hostile test case; new endpoints test the 401/403/404 matrix
- [ ] New migrations have explicit, stable names and are additive
- [ ] Docs updated (`docs/`, `CHANGELOG.md` under *Unreleased*); ADR added for significant decisions
- [ ] No claims in docs or messages about behaviour that is untested
