# Releasing AetherMaps

The version lives only in `Cargo.toml` (`[workspace.package] version`). Release notes come from `CHANGELOG.md`.

## Steps

1. Merge everything into `main`, with changes listed under `[Unreleased]` in `CHANGELOG.md`.
2. Do a dry run, which runs CI and builds every installer without publishing:
   ```sh
   gh workflow run release.yml --ref main
   ```
   Always do this after changing packaging, dependencies, or the workflow itself.
3. Download the installers from the workflow run page **with a browser** and try them. macOS applies its first-launch checks only to files marked as downloaded, which `gh` does not normally do.
4. Prepare the release. This bumps the version, rolls the changelog, commits, and tags locally:
   ```sh
   just release X.Y.Z
   ```
5. Review the commit, then publish:
   ```sh
   git push origin main vX.Y.Z
   ```

The [release workflow](../.github/workflows/release.yml) publishes only if CI and every build pass and all six installer formats exist.

## If a release fails

- **Temporary failure:** re-run the failed jobs.
- **Real bug, nothing published yet:** fix it on `main`, then move the tag to the fixed commit and push it again.
- **Already published:** leave that release alone and ship a new patch version. People may already have the old files.

## Signing

macOS builds use a free ad-hoc signature (`"signingIdentity": "-"` in `src-tauri/tauri.conf.json`), so users must allow the app once. Removing that step requires a paid Apple Developer ID certificate and notarization. Windows installers are unsigned.
