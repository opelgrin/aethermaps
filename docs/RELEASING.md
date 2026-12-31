# Releasing AetherMaps

The version lives only in `Cargo.toml` (`[workspace.package] version`). Release notes come from `CHANGELOG.md`.

`main` is protected: every change, including the release commit, needs a pull request with passing CI. Tags are not restricted.

## Steps

1. Merge everything into `main`, with changes listed under `[Unreleased]` in `CHANGELOG.md`.
2. Do a dry run, which runs CI and builds every installer without publishing:
   ```sh
   gh workflow run release.yml --ref main
   ```
   Always do this after changing packaging, dependencies, or the workflow itself.
3. Download the installers from the workflow run page **with a browser** and try them. macOS applies its first-launch checks only to files marked as downloaded, which `gh` does not normally do.
4. Prepare the release from an up-to-date `main`. This bumps the version, rolls the changelog, and commits on a new `release/vX.Y.Z` branch:
   ```sh
   just release X.Y.Z
   ```
5. Review the commit, then open a pull request:
   ```sh
   git push -u origin release/vX.Y.Z
   gh pr create --fill
   ```
6. Merge it once CI passes. Do not merge anything else until the release is tagged, because the tag goes on the latest commit of `main`.
7. Tag the merged commit. Never tag the release branch: squash and rebase merges create a new commit.
   ```sh
   git switch main
   git pull --ff-only
   just release-tag X.Y.Z
   ```
8. Publish by pushing only the tag:
   ```sh
   git push origin vX.Y.Z
   ```

The [release workflow](../.github/workflows/release.yml) publishes only if CI and every build pass and all six installer formats exist.

## If a release fails

- **Temporary failure:** re-run the failed jobs.
- **Real bug, nothing published yet:** merge a fix into `main` through a pull request, then delete the tag and repeat steps 7 and 8:
  ```sh
  git tag -d vX.Y.Z
  git push origin --delete vX.Y.Z
  ```
- **Already published:** leave that release alone and ship a new patch version. People may already have the old files.

## Changelog style

- Keep each bullet to one or two short sentences focused on user-visible changes.
- Lead with a bold topic (`**Topic:** ...`), avoid internal refactors/CI noise, and leave control walkthroughs for docs or tooltips.
- Call out breaking behavior, seed changes, or compatibility caveats plainly.

## Signing

macOS builds use a free ad-hoc signature (`"signingIdentity": "-"` in `src-tauri/tauri.conf.json`), so users must allow the app once. Removing that step requires a paid Apple Developer ID certificate and notarization. Windows installers are unsigned.
