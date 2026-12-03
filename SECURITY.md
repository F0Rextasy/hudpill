# Security Policy

## Supported Versions

| Version | Supported |
| --- | --- |
| `0.2.x` | Yes |
| `< 0.2.0` | No (upgrade immediately for IPC bearer token auth and Panic Kill protections) |

## Security Model

- **Bearer Token Authentication:** `hudpill` generates a 32-byte cryptographically random token in `~/.hudpill/token` (`0600` on Unix) and verifies it in constant time on every NDJSON IPC request.
- **Loopback Only by Default:** The IPC server refuses non-loopback bind addresses unless both `--allow-non-loopback` and a non-empty bearer token are explicitly provided.
- **Panic Kill Disabled by Default:** `hudpill kill` RPC requests are rejected unless the daemon is started with `--allow-kill`. Even when enabled, protected PIDs (`<= 1`, self) are rejected and local process user ownership is verified before signalling.
- **Input Sanitization & Resource Bounds:** All ANSI/VT/OSC/C0/C1 control sequences are stripped on ingress, string fields are capped at 512 bytes, IPC frames are capped at 64 KiB, concurrent workers use a bounded pool, and active sessions are capped at 64.

## Reporting a Vulnerability

Please report security issues privately using GitHub Security Advisories:
https://github.com/F0Rextasy/hudpill/security/advisories/new

Do not open public issues for undisclosed vulnerabilities. We aim to acknowledge reports within 48 hours.
