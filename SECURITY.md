# best-claw Security

## Trust model

- best-claw assumes a single trusted operator model.
- In `dm_policy = "pairing"`, only pairing-approved Telegram senders are treated as trusted operators for DM replies.
- Keep deployment topology aligned with this model: local-first operation, no public unauthenticated exposure.

### Trusted operator responsibilities

- Approve or reject pairing requests; only pairing-approved Telegram senders are treated as trusted operators.
- Protect local runtime state and secrets (`~/.best-claw/*`) from disclosure or unreviewed copying.
- Keep best-claw running in a topology that matches the single trusted operator model (local-first, loopback binds, controlled tunnels for remote access).
- Apply the release security gate before publishing a new release or deploying to a new environment.

## Network inventory

### Ingress listeners

| Surface | Bind | Protocol | Auth boundary | Notes |
| --- | --- | --- | --- | --- |
| OAuth callback listener | `127.0.0.1:1455` | HTTP (local loopback only) | OAuth `state` validation | Used only during OAuth login flow; intended for local browser callback |

### Egress destinations

| Destination | Purpose | Scheme policy | Notes |
| --- | --- | --- | --- |
| `auth.openai.com` | OAuth authorization/token exchange | HTTPS only | OAuth login flow |
| `api.openai.com` | Codex model API calls | HTTPS only | Model completions/tool execution |
| `api.telegram.org` | Telegram bot gateway operations | HTTPS only | Polling and reply sending |

## Operational security defaults

- Keep HTTP bind values loopback-only unless explicitly operating through a controlled tunnel.
- Prefer SSH/Tailscale tunnel for remote access instead of direct public bind.
- Treat `~/.best-claw/secrets.toml`, `~/.best-claw/oauth.token.enc`, and `~/.best-claw/telegram-pairing.toml` as secret files; they are written with private permissions on Unix.
- Run `cargo test` before release; include security-sensitive runtime paths (`oauth`, `pairing`, gateway policy checks).

## Operator runbook (pairing approvals and sensitive files)

### Pairing approvals

Use this checklist whenever you approve a pairing request:

- [ ] Confirm you recognize the user requesting access (out-of-band if needed).
- [ ] Verify that the pairing request code shown in your terminal/TUI matches the code the user provides.
- [ ] Ensure `telegram.dm_policy = "pairing"` is enabled so unapproved users do not receive model responses.
- [ ] Run pairing commands either locally on the host or over a trusted tunnel (SSH/Tailscale).
- [ ] After approval, confirm the user’s DM shows normal model replies and no unexpected errors.

### Sensitive file handling

Treat these files as secrets:

- `~/.best-claw/secrets.toml`
- `~/.best-claw/oauth.token.enc`
- `~/.best-claw/telegram-pairing.toml`
- `~/.best-claw/profile/*`

Checklist when handling/moving these files:

- [ ] Do not commit any of these files to version control.
- [ ] Store and copy them only over trusted channels.
- [ ] Keep file permissions private (0600 on Unix) when creating or restoring from backup.
- [ ] Do not paste raw secrets or tokens into logs, screenshots, issue trackers, or chats.
- [ ] If a secret may be exposed, rotate it and remove any captured copies.

## Network inventory change procedure

When adding or modifying any listener or outbound integration:

- [ ] Decide whether the change is compatible with the single trusted operator model and local-first topology.
- [ ] Update the Network inventory tables above.
- [ ] Document auth boundary, bind scope, and scheme requirements.
- [ ] Add or update tests covering the new network path (including scheme and boundary checks).
- [ ] Re-run local verification:
  - [ ] `cargo fmt --all`
  - [ ] `cargo clippy --all-targets -- -D warnings`
  - [ ] `cargo test`
- [ ] Confirm this document still matches all ingress and egress surfaces.

## Release security verification gate

Before release tagging or deployment to a new environment, run:

- [ ] `./scripts/security_gate.sh`
- [ ] `cargo fmt --all -- --check`
- [ ] `cargo clippy --all-targets -- -D warnings`
- [ ] `cargo build --release`
- [ ] `cargo test`

Release passes only if:

- [ ] all commands above succeed,
- [ ] OAuth / pairing / gateway policy-related tests are green,
- [ ] trust boundary or network surface changes are reflected in this file.

If any item fails, do not release; fix and rerun the gate.
