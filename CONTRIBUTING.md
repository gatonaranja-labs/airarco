# Contributing to AirArco

Use pull requests for both protected branches. A maintainer reviews the results and **manually merges** each PR. Choose a merge commit with the PR title as its subject so promotions and version syncs keep the same ancestry.

## Feature and fix branches

1. Start from an updated `develop` checkout. Use a lowercase branch such as `feature/airplay-video`, `fix/pairing`, `hotfix/timeout`, `docs/getting-started`, `refactor/tray` or `ci/windows`.
2. Give every commit and the PR title a [Conventional Commit](https://www.conventionalcommits.org/) subject. Examples include `feat(video): play an HTTP stream`, `fix: cancel the pairing dialog` and `chore(release): sync main into develop`. Accepted types are `feat`, `fix`, `docs`, `style`, `refactor`, `perf`, `test`, `build`, `ci`, `chore` and `revert`. A scope is optional. Add `!` before the colon to declare a breaking change.
3. Open the PR against `develop`, including for hotfixes. The checks inspect the entire proposed commit range. If you merge another branch locally, choose a conventional subject for that merge as well.
4. Run the Linux checks in README.md, `python3 tests/flow.py` and `python3 tests/cache.py` with Python 3.11 or newer. The PR workflow checks the merge result on Linux and Windows. Review and merge after both required checks pass.

## Promotion and release

1. When `develop` is ready, run **Promote or sync branches** from `main` with **promote**. It opens or reuses a PR from this repository's `develop` to `main`. A maintainer can also open this PR directly. Review and merge it manually.
2. A push to `main` runs [Release Please](https://github.com/googleapis/release-please-action). Releasable commits open or refresh the version PR. A fix increments the patch version. Features and breaking changes increment the minor version while AirArco is below 1.0. Leave Cargo.toml, Cargo.lock and `.release-please-manifest.json` at the current release version until this PR.
3. Review the bot's changelog, package and lockfile versions, and release manifest. Its PR must pass the same policy and platform checks. **Merge the release PR manually** to authorize publication. The bot is the only exception to the `develop` source requirement for `main`.
4. Release Please creates a draft. CI verifies the merged release PR, human merger, SHA, version and ancestry. Linux builds on Ubuntu 22.04 and tests the package, video, PipeWire and PulseAudio. Windows builds and tests on Windows Server 2025. The publisher verifies checksums and the draft target before uploading both packages, the installer and checksums. It then makes the draft public. Tag pushes cannot publish a release.
5. Review and manually merge the version sync PR from `main` into `develop` before promoting again. To open it again, run **Promote or sync branches** on `main` with **sync**.

## Checks and recovery

Both branches require **Git Flow and Conventional Commits** and **Linux and Windows**. The second check requires the Linux build, both audio suites and the Windows build to succeed. PR edits and new commits trigger checks. The workflows never approve or merge PRs.

**Starting checks.** Promotion, release and sync PRs use the same **AirArco CI** workflow as regular PRs. When a PR created or updated with `GITHUB_TOKEN` asks for approval, review the changes and select **Approve workflows to run**. This starts CI only. Wait for both checks on the latest merge result before merging manually. To retry a failed check, open the corresponding run in Actions and select **Re-run failed jobs**. If the PR has changed, use the new run.

Keep the default repository workflow token read-only. The preparation and promotion jobs request scoped write access. Organization and repository settings must permit PR creation by Actions. An authorized repository secret named `RELEASE_PLEASE_TOKEN` can supply a token with contents, issues and pull request write access. If that token belongs to another account, configure the `RELEASE_PLEASE_ACTOR` repository variable with its exact login. The default release actor is `github-actions[bot]`.

**Dependency cache.** Linux and Windows cache release dependencies separately by architecture, Rust toolchain, Cargo configuration, manifests and lockfile. A version bump confined to the local AirArco package keeps the same key. Changes to dependency versions, checksums or features produce a fresh key. A cache miss triggers a full build. Each release builds, tests and packages the verified commit on `main` with locked dependencies. Only packages from that release run can be published.

**Recovery.** After a failed publication, rerun the failed jobs on the same run. For an existing unpublished release draft, dispatch **Release Please** from `main` with its tag in `resume_tag`. The same merged-PR verification and platform tests apply. An arbitrary draft or an existing public release cannot be published this way.

## Package contract

Use stable tags of the form `vX.Y.Z`. The Linux updater expects a single `airarco-linux-x86_64.tar.gz` asset with a SHA-256 digest, up to 64 MiB compressed and 192 MiB unpacked. Keep the executable as a regular file at `AirArco/bin/airarco` with `--version` printing `AirArco X.Y.Z` and `--tray` starting the agent. Upgrades replace this file and keep the existing launcher, icons and system packages.

Run `cargo build --locked --release`, `./scripts/package.sh` and `./tests/install.sh` to inspect the Linux bundle locally. The package script needs Python 3 and GNU tar. The installer tests need desktop-file-utils. The Windows job packages `airarco.exe`, README.md and the dependency notices in `airarco-windows-x86_64.zip`.
