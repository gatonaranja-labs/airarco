# Git Flow and releases

Use `develop` for integration. Create `feature/<name>` branches from `develop`, `release/<version>` for stabilization and `hotfix/<version>` from `main` for emergency changes. Preserve Conventional Commits when merging to `main`. Use `fix:` for a patch and `feat:` for the next minor release. While AirArco is below 1.0, breaking changes also advance the minor version.

## Normal release

1. Submit changes to `develop` for review. Run the checks in README.md and merge the stabilized changes to `main`. The pull request workflows build both platforms. Pushes to stabilization branches also run Linux CI.
2. [Release Please](https://github.com/googleapis/release-please-action) opens or updates a release pull request on `main`. Review the proposed version in Cargo.toml, Cargo.lock and `.release-please-manifest.json` together with CHANGELOG.md. The release pull request stays open until a human merges it.
3. After that merge, release-please creates a draft and passes its tag and exact commit to the reusable build workflow. It validates the manifest version and ancestry on `main`. Linux builds on Ubuntu 22.04 and runs package, video, PipeWire and PulseAudio tests. Windows builds and tests on Windows Server 2025. Both packages must succeed before the publisher uploads checksums, the installer and both archives, and makes the draft public.
4. Merge `main` back into `develop` to carry the version and changelog forward.

GitHub's default workflow token can stay read-only. The release preparation job requests write access to contents, issues and pull requests. Organization and repository settings must allow Actions to create pull requests. The workflow never approves or merges them. A maintainer may need to approve CI on a bot-created PR. An optional repository secret named `RELEASE_PLEASE_TOKEN` can supply an authorized token instead. Keep credentials out of the repository.

If a build fails, rerun failed jobs on the same run. For an existing unpublished draft, dispatch **Release Please** on `main` with its tag in `resume_tag`. This rebuilds the draft's commit and refuses an unrelated or already published release. A manual dispatch of **AirArco CI and release** only tests the current ref.

## Manual tags

The v0.3.0 migration uses a manually prepared draft for the tested commit and the Release Please resume workflow. Exceptional manual releases can use an annotated stable tag matching the package version. Update the release manifest and lockfile, include `[skip release-please]` in the merge commit on `main` and push the tag with the tested commit. The tag workflow publishes only after the same package checks. Do not manually tag a release already managed by a release PR.

## Package contract

Use stable tags of the form `vX.Y.Z`. The Linux updater expects a single `airarco-linux-x86_64.tar.gz` asset with a SHA-256 digest, up to 64 MiB compressed and 192 MiB unpacked. Keep the executable as a regular file at `AirArco/bin/airarco` with `--version` printing `AirArco X.Y.Z` and `--tray` starting the agent. Upgrades replace this file and keep the existing launcher, icons and system packages.

Run `cargo build --locked --release`, `./scripts/package.sh` and `./tests/install.sh` to inspect the Linux bundle locally. The package script needs Python 3 and GNU tar. The installer tests need desktop-file-utils. The Windows job packages `airarco.exe`, README.md and the dependency notices in `airarco-windows-x86_64.zip`.
