# AetherMaps developer workflow recipes. Run `just` to list available commands.
# Recipes taking `*args` forward them to the underlying command, e.g. `just validate --help`.

[private]
default:
    @just --list --unsorted

# Serve the real Rust WorldState over localhost binary HTTP for browser dev & Playwright
[group('develop')]
serve-dev world="cordillera" port="41731":
    cargo run --release -p aether-cli -- serve-dev --world {{world}} --port {{port}}

# Start the Vite frontend dev server (expects `just serve-dev` for live Rust data)
[group('develop')]
ui-dev:
    pnpm --dir ui dev

# Launch the desktop app with hot-reload (add --release for optimised Rust)
[group('develop')]
desktop-dev *args:
    ./ui/node_modules/.bin/tauri dev {{args}}

# Build the release desktop binary with embedded UI (target/release/aether-desktop)
[group('develop')]
desktop-build:
    ./ui/node_modules/.bin/tauri build --no-bundle

# Regenerate the UI's *.generated.ts (run after editing colours, class names, or parameter defaults/bounds)
[group('develop')]
palette-ts:
    cargo run -p aether-cli -- palette-ts

# Run the Rust verification gate (format check + lint + test)
[group('verify')]
check: && lint test
    cargo fmt --all -- --check

# Run the UI verification gate (typecheck + lint + unit tests + production build)
[group('verify')]
ui-check:
    pnpm --dir ui typecheck
    pnpm --dir ui lint
    pnpm --dir ui test
    pnpm --dir ui build

# Run both Rust and UI verification gates
[group('verify')]
check-all: check ui-check

# Run headless Playwright visual verification against `aether-cli serve-dev`
[group('verify')]
ui-visual:
    pnpm --dir ui test:visual

# Format all Rust crates
[group('verify')]
fmt:
    cargo fmt --all

# Run Clippy across all workspace targets with warnings denied
[group('verify')]
lint:
    cargo clippy --workspace --all-targets -- -D warnings

# Run all Rust workspace tests
[group('verify')]
test:
    cargo test --workspace

# Validate Earth + 3 synthetic worlds into target/agent-reports/current (e.g. --out <dir>, --sim-width 360 --sim-height 180)
[group('physics')]
validate *args:
    cargo run --release -p aether-cli -- validate {{args}}

# Snapshot a baseline validation run before making physics or rendering changes
[group('physics')]
baseline: (validate "--out target/agent-reports/baseline")

# Compare two validation runs (timing deltas + side-by-side PNG diff heatmaps)
[group('physics')]
diff a="target/agent-reports/baseline" b="target/agent-reports/current":
    cargo run --release -p aether-cli -- diff {{a}} {{b}}

# Open generated PNG atlases for visual inspection
[group('physics')]
open dir="target/agent-reports/current":
    #!/usr/bin/env sh
    set -eu
    if [ "$(uname -s)" = "Darwin" ]; then
        open {{dir}}/*_atlas.png
    else
        xdg-open {{dir}}
    fi

# Run 2K/4K timing & peak-RSS benchmarks (e.g. --out <report.json>, --compare <baseline.json>)
[group('physics')]
bench *args:
    cargo run --release -p aether-cli -- bench {{args}}

# Prepare a release PR: bump version, update Cargo.lock, roll CHANGELOG, and commit on release/v<version>
[group('release')]
release version:
    python3 scripts/release.py prepare {{version}}

# Tag main as v<version> after the release PR is merged
[group('release')]
release-tag version:
    python3 scripts/release.py tag {{version}}
