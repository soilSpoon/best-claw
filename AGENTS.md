# best-claw Agent Guide

- Build/check: `cargo check`, `cargo build`, `cargo build --release`.
- Test: `cargo test`.
- Format/lint: `cargo fmt --all`, `cargo fmt --all -- --check`, `cargo clippy --all-targets -- -D warnings`.
- Run app: `cargo run` (default TUI screen), `cargo run -- onboard`, `cargo run -- config check`, `cargo run -- pairing list`, `cargo run -- pairing approve <code>`, `cargo run -- gateway`.

## Security release gate (for contributors)

Run before merge/release:

- [ ] `./scripts/security_gate.sh` (canonical)
- [ ] `cargo fmt --all -- --check`
- [ ] `cargo clippy --all-targets -- -D warnings`
- [ ] `cargo build --release`
- [ ] `cargo test`

Code-level checks:

- [ ] OAuth/auth changes: keep constant-time state compare and related tests.
- [ ] Pairing/DM policy changes: cover pending TTL, approval behavior, DM enforcement.
- [ ] Network/gateway changes: update SECURITY.md inventory and boundary tests.
- [ ] Sensitive file handling changes: preserve 0600 behavior on Unix and avoid secret logging.

Documentation checks:

- [ ] Update SECURITY.md when trust boundaries or network surface changes.
- [ ] Keep README.md and AGENTS.md operational examples in sync.

## Current architecture (simplified)

- Single crate entry: `src/lib.rs` + `src/main.rs`.
- Runtime center: `src/app.rs`.
  - CLI command parsing/onboarding
  - OAuth start/complete + `AuthStorage` save
  - Telegram long-polling gateway
  - `dm_policy=pairing` handling (block unapproved DM + pairing code notice)
  - real pairing list/approve behavior
- TUI: `src/tui.rs` (press `q` to stop gateway).
- Runtime state files: `~/.best-claw/config.toml`, `~/.best-claw/secrets.toml`, `~/.best-claw/telegram-pairing.toml`, `~/.best-claw/profile/*`.

## Long-term direction (philosophy)

- Minimal core + aggressive extensibility.
- Keep core focused on onboarding/auth, gateway runtime, pairing policy, and TUI shell.
- Prefer explicit control flow over deep abstraction layers.
- Add new capabilities through clear extension points, not by bloating central runtime logic.
- Make trust boundaries explicit and conservative (network, secrets, local state).

## Architecture principles

1. Runtime orchestration stays centered in `src/app.rs`.
2. TUI (`src/tui.rs`) remains a thin interaction layer, not a business-logic layer.
3. IO at boundaries, decision logic in small testable helpers.
4. Keep module responsibilities narrow and easy to reason about.
5. Prefer simple enums/match-based policies over scattered string-driven behavior.

## Extension-first development

When adding features, prefer these paths first:
- New CLI behaviors: add command surface in `app.rs`, move logic into dedicated helper functions/modules.
- New policy behavior: extend policy enums and boundary checks where decisions are made.
- New transport/gateway support: isolate provider-specific code behind small internal adapters.
- New UI behavior: add focused TUI states/views without coupling directly to network internals.

## Intentional non-features (default stance)

To keep best-claw composable and maintainable, avoid hard-baking these into core by default:
- General-purpose workflow engine or “do everything” framework behavior.
- Runtime plugin loading or dynamic code execution.
- Hidden background daemons/processes that run outside explicit user execution.
- Implicit on-disk format mutation without explicit migration handling.
- Over-generalized abstractions that obscure the onboard → gateway run → stop flow.

If needed later, these can be introduced deliberately with explicit scope, interfaces, and security review.

## Security and trust boundaries

- Validate all network-originating data at ingress boundaries.
- Enforce pairing/DM policy before messages enter core handling flow.
- Treat local config/secrets as sensitive: never log raw secrets.
- Fail safely for missing/corrupt state files; avoid panic-based behavior for recoverable states.
- Keep external service usage explicit and auditable.

## Network inventory changes (contributor checklist)

When adding/modifying listeners or outbound calls:

- [ ] Update the corresponding entry in SECURITY.md network inventory.
- [ ] Document bind/protocol/auth boundary for listeners.
- [ ] Document destination/purpose/scheme policy for outbound calls.
- [ ] Add boundary/scheme tests.
- [ ] Re-run the security release gate.

## Working style

- Keep flow explicit rather than over-abstracted.
- Prioritize user-visible flow (onboard → gateway run → stop).
- Avoid unnecessary logs/noise.
- Run `cargo check` + `cargo test` after changes.
- Prefer small incremental changes aligned with this direction.
