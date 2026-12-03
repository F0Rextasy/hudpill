# Contributing to hudpill

Thank you for your interest in improving `hudpill`.

## Development Prerequisites

- Rust `1.87+` (`rustup update stable`)
- `rustfmt` and `clippy` components

## Local Verification Gate

Before opening a pull request, run the full check suite:

```bash
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
cargo build --release
```

## Guidelines

- Keep external dependencies minimal so the release binary stays under 1 MB.
- Never hold the `HudState` mutex across OS windowing or process-termination calls.
- Any new IPC or hook behavior must include unit and/or integration tests.
- Follow the security invariants documented in `SECURITY.md`.
