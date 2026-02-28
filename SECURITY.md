# best-claw Security

## Trust model

- best-claw assumes a single trusted operator model.
- In `dm_policy = "pairing"`, only pairing-approved Telegram senders are treated as trusted operators for DM replies.
- Keep deployment topology aligned with this model: local-first operation, no public unauthenticated exposure.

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

## Change management for network surface

When adding a new listener or outbound integration:

1. Update this network inventory table first.
2. Document auth boundary, bind scope, and scheme requirements.
3. Add or update tests covering the new network path.
4. Re-run `cargo check` and `cargo test` before merging.
