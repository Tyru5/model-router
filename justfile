smoke_python := "uv run --with-requirements scripts/requirements-smoke.txt python"

# List recipes.
default:
    @just --list

# Format Rust and Python sources.
fmt:
    cargo fmt
    uvx ruff format scripts examples

# Check formatting and clippy (mirrors CI).
lint:
    cargo fmt --check
    cargo clippy --all-targets --locked -- -D warnings
    uvx ruff check scripts examples

# Run Rust tests.
test:
    cargo test --locked

# Build, then run every terminal smoke test, or one: `just smoke detach`.
smoke *names: (_build)
    #!/usr/bin/env bash
    set -euo pipefail
    names="{{ names }}"
    [[ -n "$names" ]] || names="tui repos imports stages themes harness_settings startup tour detach review delegation shutdown"
    for name in $names; do
        echo "==> smoke_$name"
        {{ smoke_python }} "scripts/smoke_$name.py"
    done

# Bump, commit, tag, push, and add generated notes (`scripts/release.py prepare --help`).
[positional-arguments]
release version *args:
    python3 scripts/release.py prepare "$@"

# Write or refresh a release's What's Changed section (`--print` previews it).
[positional-arguments]
release-notes version *args:
    python3 scripts/release.py notes "$@"

# Check a published release's CLI archives and desktop DMG (Gatekeeper on macOS).
release-verify version:
    python3 scripts/release.py verify {{ version }}

# Plan a release and build this host's archive, without publishing (needs `dist`).
release-dry-run:
    dist plan
    dist build --artifacts=host

_build:
    cargo build --locked

# Lint and test desktop-core + typecheck/build desktop frontend.
desktop-test:
    cargo fmt --manifest-path desktop/Cargo.toml --all -- --check
    cargo clippy --manifest-path desktop/Cargo.toml -p desktop-core --all-targets --locked -- -D warnings
    cargo test --manifest-path desktop/Cargo.toml -p desktop-core --locked
    cd desktop && pnpm build

# Run the desktop backend (offline demo config); start Vite with `cd desktop && pnpm dev`.
desktop-dev project="." config="examples/demo.toml":
    cargo run --manifest-path desktop/Cargo.toml -p desktop-core --bin desktop-dev-server --locked -- --project "{{ project }}" --config "{{ config }}"
