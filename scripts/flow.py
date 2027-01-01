"""Check the proposed merge from GitHub metadata and the full Git history."""
import json
import os
import re
import subprocess
import sys
import tomllib
from pathlib import Path

TYPES = "feat|fix|docs|style|refactor|perf|test|build|ci|chore|revert"
SUBJECT = re.compile(rf"(?:{TYPES})(?:\([A-Za-z0-9][A-Za-z0-9_./-]*\))?!?: \S[^\r\n]*")
TOPIC = re.compile(rf"(?:feature|hotfix|bugfix|{TYPES})/[a-z0-9][a-z0-9._/-]*")
RELEASE_BRANCHES = {"release-please--branches--main", "release-please--branches--main--components--airarco"}
RELEASE_FILES = {".release-please-manifest.json", "Cargo.toml", "Cargo.lock", "CHANGELOG.md"}
# The old develop tip was a merge made before enforcement. Do not grandfather
# its descendants or any other commits introduced by a future promotion.
LEGACY_SYNC = "602dfa7545c04f8c3e16a6efb0294a1fce8a47e8"


def require(condition, why):
    if not condition:
        raise ValueError(why)


def git(*args):
    return subprocess.check_output(["git", *args], text=True).rstrip("\n")


def check_route(pr, repo, actor):
    title = pr["title"]
    head, base = pr["head"]["ref"], pr["base"]["ref"]
    local = (pr["head"].get("repo") or {}).get("full_name") == repo
    require(pr["base"]["repo"]["full_name"] == repo, "Unexpected target repository")
    require(SUBJECT.fullmatch(title), "Use a Conventional Commit PR title, e.g. feat: add display picker")
    if base == "develop":
        if head == "main" and local:
            return "sync"
        require(TOPIC.fullmatch(head), "Use a topic branch such as feature/name or fix/name targeting develop")
        return "topic"
    require(base == "main" and local, "Promote from this repository's develop branch to main")
    if head == "develop":
        return "promotion"
    require(head in RELEASE_BRANCHES and pr["user"]["login"] == actor,
            "Only develop and the configured Release Please bot may target main")
    require(re.fullmatch(r"chore\(main\): release \d+\.\d+\.\d+", title),
            "Unexpected Release Please title")
    return "release"


def check_subject(sha, subject):
    require(sha == LEGACY_SYNC or SUBJECT.fullmatch(subject),
            f"{sha[:12]} needs a Conventional Commit subject (including merges)")


def version_at(ref):
    def read(path):
        return git("show", f"{ref}:{path}")

    version = tomllib.loads(read("Cargo.toml"))["package"]["version"]
    require(re.fullmatch(r"\d+\.\d+\.\d+", version), "Use a stable X.Y.Z release version")
    packages = tomllib.loads(read("Cargo.lock"))["package"]
    versions = [p["version"] for p in packages if p["name"] == "airarco" and "source" not in p]
    require(versions == [version] and json.loads(read(".release-please-manifest.json"))["."] == version,
            "Cargo.toml, Cargo.lock and .release-please-manifest.json must agree")
    return version


def validate(pr, repo, actor, tag=None):
    route = check_route(pr, repo, actor)
    base = git("rev-parse", "HEAD^1") if tag else pr["base"]["sha"]
    head = pr["head"]["sha"]
    require(all(re.fullmatch("[0-9a-f]{40}", rev) for rev in (head, base)), "Invalid PR commit")
    # A synthetic merge tests the actual integration. A bot dispatch must also
    # match the current PR head, never a branch selected by name alone.
    require(git("rev-parse", "HEAD^1") == base and git("rev-parse", "HEAD^2") == head,
            "The PR changed or has no two-parent merge. Run CI on the latest merge.")
    for line in git("log", "--format=%H %s", f"{base}..{head}").splitlines():
        sha, _, subject = line.partition(" ")
        check_subject(sha, subject)
    version = version_at("HEAD")
    old = version_at(base)
    if route == "release":
        require(pr["title"] == "chore(main): release " + version, "Release title must match Cargo.toml")
        require(tuple(map(int, version.split("."))) > tuple(map(int, old.split("."))),
                "A release must advance the version")
        require(set(git("diff", "--name-only", base, "HEAD").splitlines()) == RELEASE_FILES,
                "A Release Please PR may only update the changelog, manifests and lockfile")
    elif route != "sync":
        require(version == old, "Only Release Please may bump versions. Sync main into develop first.")
    if tag:
        require(route == "release" and tag == "v" + version, "Only the matching release PR can publish")
        require(pr["merged_at"] and pr["merge_commit_sha"] == git("rev-parse", "HEAD"),
                "The draft must target the release PR's actual merge commit")
        require(pr["merged_by"]["type"] == "User", "The release PR requires a human merger")
        check_subject(pr["merge_commit_sha"], git("log", "-1", "--format=%s"))
    else:
        require(pr["state"] == "open", "The requested PR is no longer open")
    print(f"Checked {route} PR #{pr['number']} at {head[:12]} for AirArco {version}")


if __name__ == "__main__":
    try:
        validate(json.loads(Path(sys.argv[1]).read_text()), os.environ["GITHUB_REPOSITORY"],
                 os.environ.get("RELEASE_PLEASE_ACTOR") or "github-actions[bot]", os.environ.get("RELEASE_TAG"))
    except (ValueError, KeyError, TypeError, subprocess.CalledProcessError) as exc:
        print(f"Policy check failed: {exc}", file=sys.stderr)
        sys.exit(1)
