"""Compute the CI cache key for Rust dependencies without editing Cargo files."""
import hashlib
import json
import subprocess
from pathlib import Path

try:
    import tomllib
except ModuleNotFoundError:  # Ubuntu 22.04 ships Python 3.10.
    import tomli as tomllib


def dependency_digest(manifest_text, lock_text, compiler):
    manifest = tomllib.loads(manifest_text)
    lock = tomllib.loads(lock_text)
    package = manifest["package"]
    local = [p for p in lock["package"] if p["name"] == "airarco" and "source" not in p]
    if package["name"] != "airarco" or len(local) != 1 or local[0]["version"] != package["version"]:
        raise ValueError("Expected one local AirArco package matching the manifest version")

    # A release bump changes only these fields. Keep dependency versions,
    # checksums, features and build settings in the cache key.
    del package["version"], local[0]["version"]
    inputs = json.dumps([compiler, manifest, lock], sort_keys=True)
    return hashlib.sha256(inputs.encode()).hexdigest()


if __name__ == "__main__":
    digest = dependency_digest(
        Path("Cargo.toml").read_text(encoding="utf-8"),
        Path("Cargo.lock").read_text(encoding="utf-8"),
        subprocess.check_output(["rustc", "-vV"], text=True),
    )
    print(f"digest={digest}")
