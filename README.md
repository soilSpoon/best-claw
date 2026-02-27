# best-claw

best-claw is a simple Telegram DM gateway that replies through a Codex model.

## Minimal Operations Guide

1. Onboard

```bash
cargo run -- onboard
```

2. Validate config

```bash
cargo run -- config check
```

3. Check/approve pairing requests

```bash
cargo run -- pairing list
cargo run -- pairing approve <code>
```

4. Optional: OAuth login (single command)

```bash
cargo run -- auth
```

5. Run gateway

```bash
cargo run -- gateway
```

6. Stop gateway

- Press `q` in the gateway TUI.

## Telegram DM Policy

- Default is `telegram.dm_policy = "pairing"`.
- Unapproved users receive a pairing guidance message instead of a model reply.
- Users cannot receive model responses until approved.

## Pairing Management During Gateway Runtime

Approved users (admins) can send these bot DM commands:

- `/pairing list`
- `/pairing approve <code>`
- `/auth` (runs OAuth login flow)
