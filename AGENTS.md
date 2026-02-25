# best-claw Agent Guide

- Build/check: `cargo check`, `cargo build`, `cargo build --release`.
- Test: `cargo test`.
- Format/lint: `cargo fmt --all`, `cargo fmt --all -- --check`, `cargo clippy --all-targets -- -D warnings`.
- Run app: `cargo run` (default TUI screen), `cargo run -- onboard`, `cargo run -- config check`, `cargo run -- pairing list`, `cargo run -- pairing approve <code>`, `cargo run -- gateway`.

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

## Working style

- Keep flow explicit rather than over-abstracted.
- Prioritize user-visible flow (onboard → gateway run → stop).
- Avoid unnecessary logs/noise.
- Run `cargo check` + `cargo test` after changes.
