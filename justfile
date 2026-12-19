# AetherMaps developer workflow recipes. Run `just` to list available commands.

default:
    @just --list

# Format all Rust crates
fmt:
    cargo fmt --all

# Check Rust formatting without modifying files
fmt-check:
    cargo fmt --all -- --check

# Run Clippy across all workspace targets with warnings denied
lint:
    cargo clippy --workspace --all-targets -- -D warnings

# Run all workspace unit and integration tests
test:
    cargo test --workspace

# Run the full static and test verification gate (fmt-check + lint + test)
check: fmt-check lint test

# Run release validation on Earth + 3 synthetic worlds (writes report.json + PNG atlases)
validate out="target/agent-reports/current":
    cargo run --release -p aether-cli -- validate --out {{out}}

# Run release validation at higher 360x180 sim-grid resolution
validate-hires out="target/agent-reports/hires":
    cargo run --release -p aether-cli -- validate --sim-width 360 --sim-height 180 --out {{out}}

# Snapshot a baseline validation run before making physics or rendering changes
baseline:
    @just validate target/agent-reports/baseline

# Compare two validation runs (timing deltas + side-by-side PNG diff heatmaps)
diff a="target/agent-reports/baseline" b="target/agent-reports/current":
    cargo run --release -p aether-cli -- diff {{a}} {{b}}

# Open generated PNG atlases for visual inspection
open dir="target/agent-reports/current":
    #!/usr/bin/env sh
    set -eu
    if [ "$(uname -s)" = "Darwin" ]; then
        open {{dir}}/*_atlas.png
    else
        xdg-open {{dir}}
    fi

# Remove generated validation reports and atlases without clearing Cargo build caches
clean-reports:
    rm -rf target/agent-reports
