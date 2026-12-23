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

# Serve the real Rust WorldState over localhost binary HTTP for browser dev & Playwright
serve-dev world="cordillera" port="41731":
    cargo run --release -p aether-cli -- serve-dev --world {{world}} --port {{port}}

# Start the Vite frontend dev server (expects `just serve-dev` for live Rust data)
ui-dev:
    pnpm --dir ui dev

# Launch the native Tauri v2 desktop app with Vite hot-reload
desktop-dev:
    ./ui/node_modules/.bin/tauri dev

# Build a release native Tauri v2 desktop binary (embeds ui/dist)
desktop-build:
    ./ui/node_modules/.bin/tauri build --no-bundle

# Build cross-platform desktop installers for the current OS (bundles enabled in tauri.conf.json)
desktop-bundle:
    ./ui/node_modules/.bin/tauri build

# Prepare a release PR: bump version, update Cargo.lock, roll CHANGELOG, and commit on release/v<version>
release version:
    python3 scripts/release.py prepare {{version}}

# Tag main as v<version> after the release PR is merged
release-tag version:
    python3 scripts/release.py tag {{version}}

# Regenerate ui/src/lib/palette.generated.ts from crates/engine/src/palette.rs (run after editing a colour)
palette-ts:
    cargo run -p aether-cli -- palette-ts

# Run frontend typecheck, lint, unit tests, and production build
ui-check:
    pnpm --dir ui typecheck
    pnpm --dir ui lint
    pnpm --dir ui test
    pnpm --dir ui build

# Run headless Playwright visual verification against `aether-cli serve-dev`
ui-visual:
    pnpm --dir ui test:visual

# Run both Rust and UI static/test verification gates
check-all: check ui-check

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

# Run repeatable 2K/4K timing & isolated peak-RSS benchmarks (writes JSON report)
bench-hires out="target/agent-reports/bench.json" resolutions="2048x1024,4096x2048":
    cargo run --release -p aether-cli -- bench --resolutions {{resolutions}} --out {{out}}

# Compare a fresh 2K/4K benchmark run against a saved baseline report
bench-compare baseline="target/agent-reports/bench-baseline.json" out="target/agent-reports/bench-current.json":
    cargo run --release -p aether-cli -- bench --out {{out}} --compare {{baseline}}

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
