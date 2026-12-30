# Git Flow and releases

The default branch `main` contains releases. Integrate changes on `develop`. Start `feature/<name>` from `develop`, then open a pull request back to `develop`. Use `release/<version>` for stabilization and `hotfix/<version>` for urgent fixes based on `main`. Keep the merge commits so the release history remains visible.

## Prepare a version

1. Branch from `develop` for a release or from `main` for a hotfix. Update the package version in Cargo.toml and refresh Cargo.lock using `cargo check`.
2. Run the checks in README.md. Review the installer plan and the generated archive. The release workflow runs on stabilization branches and pull requests.
3. Merge into `main` with a merge commit and merge the release back into `develop`. Push both branches before tagging.
4. Tag the tested commit on `main` with an annotated tag that matches Cargo.toml. Push that tag to publish a GitHub release.

```sh
git switch main
git pull --ff-only origin main
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)
git tag -a "v$version" -m "AirArco $version"
git push origin "v$version"
```

The Linux workflow checks the tag against the manifest and the history of `main`. It builds on Ubuntu 22.04, verifies the application and desktop entry in a temporary home, then tests the same archive with private PipeWire and PulseAudio servers on Ubuntu 24.04. Only the publish job can create a release. A manual workflow dispatch tests the build without publishing.

To inspect an archive locally, run `cargo build --locked --release`, `./scripts/package.sh` and `./tests/install.sh`. The package script needs Python 3 and GNU tar. The installer tests need desktop-file-utils. Release assets are the x86-64 archive, standalone Bash installer and SHA256SUMS.

## Compatibility with in-app updates

Use stable tags of the form `vX.Y.Z`. The updater reads the public GitHub latest release and expects one `airarco-linux-x86_64.tar.gz` asset with a SHA-256 digest, up to 64 MiB compressed and 192 MiB unpacked. Keep the executable as a regular file at `AirArco/bin/airarco` with `--version` printing `AirArco X.Y.Z` and `--tray` starting the agent. The updater replaces only this file. Keep it compatible with the dependencies, launcher and icons from older installations.
