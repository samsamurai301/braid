# Security

## Reporting a vulnerability

Report it privately through [GitHub security advisories](https://github.com/samsamurai301/braid/security/advisories/new). Don't open a public issue. You'll get a reply within seven days.

## What Braid trusts

Braid runs a local daemon, `braidd`, that can read every repo in your workspace. It is built to trust nothing that hasn't proven it's local and authorised:

| Threat | Defence |
| --- | --- |
| A web page calls the daemon (DNS rebinding, cross-site requests) | Binds 127.0.0.1 only, checks the `Host` header, requires a per-install token on every API and WebSocket call, and limits CORS to Braid's own origins |
| Another local process reads the token | `~/.braid/token` is readable only by you (mode 0600) |
| A malicious payload | Strict schemas and size limits; payloads are parsed, never executed |
| Data leaving the machine | No network calls you didn't configure; telemetry is off and counts only |
| Braid acting for an agent | Never: Braid doesn't approve or answer an agent's permission prompt |

## Supported versions

Braid has no release yet. Fixes go to `main`.
