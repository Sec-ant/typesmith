set default-list

# Format the Rust workspace.
fmt:
    cargo fmt --all

# Check Rust formatting without modifying files.
fmt-check:
    cargo fmt --all --check

# Lint all Rust targets and features.
lint:
    cargo clippy --workspace --all-targets --all-features --locked -- -D warnings

# Build public API documentation and check its links.
doc-check:
    RUSTDOCFLAGS="-D warnings -D rustdoc::private_intra_doc_links" cargo doc --workspace --no-deps --locked

# Check the core layer DAG and print source metrics.
architecture:
    cargo run --quiet --locked -p typesmith-architecture

# Build the library and CLI.
build:
    cargo build --locked

# Install the CLI from this checkout.
install:
    cargo install --locked --path crates/typesmith-cli

# Run the Rust tests and documentation examples.
test:
    cargo test --workspace --all-targets --locked
    RUSTDOCFLAGS="-D warnings" cargo test --workspace --doc --locked

# Verify the library crate and build a standalone archive for this host.
package:
    #!/bin/sh
    set -eu
    cargo package --locked --allow-dirty -p es-typesmith
    cargo build --locked --release -p typesmith-cli
    out="${CARGO_TARGET_DIR:-target}"
    host=$(rustc -vV | sed -n 's/^host: //p')
    archive="$out/package/typesmith-$host.tar.gz"
    COPYFILE_DISABLE=1 tar -czf "$archive" -C "$out/release" typesmith -C "$PWD" LICENSE README.md docs
    scratch=$(mktemp -d)
    trap 'rm -rf "$scratch"' EXIT
    tar -xzf "$archive" -C "$scratch"
    "$scratch/typesmith" --version

# Replay clean Git merges against pinned TSRS and official TypeScript.
[positional-arguments]
replay runs="1":
    #!/bin/sh
    set -eu
    cargo build --release --locked -p typesmith-cli
    tools=$(mktemp -d)
    trap 'rm -rf "$tools"' EXIT
    if [ -z "${TSRS_BIN:-}" ] || [ -z "${TSC_BIN:-}" ]; then
        npm install --prefix "$tools" --registry=https://registry.npmjs.org --no-audit --no-fund --ignore-scripts tsrs@7.1.0-beta.tsrs8 typescript@5.9.3
    fi
    TSRS_BIN="${TSRS_BIN:-$tools/node_modules/.bin/tsrs}" cargo test --locked -p es-typesmith --test repair -- --ignored
    python3 scripts/replay.py --typesmith "${CARGO_TARGET_DIR:-target}/release/typesmith" --checker "${TSRS_BIN:-$tools/node_modules/.bin/tsrs}" --tsc "${TSC_BIN:-$tools/node_modules/.bin/tsc}" --runs "$1"

# Repeat the same end-to-end workload five times.
bench: (replay "5")

# Run the same checks as CI.
check: fmt-check lint doc-check architecture test package
