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
replay runs="1": (_compiler-suite "replay" runs)

# Exercise TypeScript contracts and configurations on independent two-parent histories.
coverage: (_compiler-suite "coverage")

[private]
[positional-arguments]
_compiler-suite suite runs="1":
    #!/bin/sh
    set -eu
    cargo build --release --locked -p typesmith-cli
    tools=$(mktemp -d)
    trap 'rm -rf "$tools"' EXIT
    if [ -z "${TSRS_BIN:-}" ] || [ -z "${TSC_BIN:-}" ]; then
        npm install --prefix "$tools" --registry=https://registry.npmjs.org --no-audit --no-fund --ignore-scripts tsrs@7.1.0-beta.tsrs8 typescript@5.9.3
    fi
    checker="${TSRS_BIN:-$tools/node_modules/.bin/tsrs}"
    oracle="${TSC_BIN:-$tools/node_modules/.bin/tsc}"
    case "$1" in
        replay|coverage|all) suite="$1" ;;
        *) echo "unknown compiler suite: $1" >&2; exit 2 ;;
    esac
    runs="$2"
    set -- --typesmith "${CARGO_TARGET_DIR:-target}/release/typesmith" --checker "$checker" --tsc "$oracle"
    if [ "$suite" = replay ] || [ "$suite" = all ]; then
        TSRS_BIN="$checker" cargo test --locked -p es-typesmith -p typesmith-cli --all-targets -- --ignored
        python3 -B scripts/replay.py "$@" --runs "$runs"
    fi
    if [ "$suite" = coverage ] || [ "$suite" = all ]; then
        python3 -B scripts/coverage.py "$@"
    fi

# Repeat the same end-to-end workload five times.
bench: (replay "5")

# Run the same checks as CI.
check: fmt-check lint doc-check architecture test package
