"""Regression tests for branch restrictions, titles, complete history and publication."""
import json
import sys
import unittest
from pathlib import Path
from unittest.mock import patch

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
import flow  # noqa: E402

REPO = "org/airarco"
ACTOR = "github-actions[bot]"
RELEASE = "release-please--branches--main--components--airarco"
BASE = "a" * 40
HEAD = "b" * 40
MERGE = "c" * 40


def proposal(head="feature/casting", base="develop", title="feat(video): send a local file"):
    return {
        "number": 42, "state": "open", "title": title,
        "head": {"ref": head, "sha": HEAD, "repo": {"full_name": REPO}},
        "base": {"ref": base, "sha": BASE, "repo": {"full_name": REPO}},
        "user": {"login": "contributor"},
    }


class FlowTests(unittest.TestCase):
    def setUp(self):
        self.history = HEAD + " feat(video): send video"
        self.version = "0.3.0"
        self.merge_subject = "chore(main): release 0.4.0"
        self.changed = sorted(flow.RELEASE_FILES)
        self.refs = {"HEAD^1": BASE, "HEAD^2": HEAD, "HEAD": MERGE}
        mock_git = patch.object(flow, "git", side_effect=self.git)
        mock_git.start()
        self.addCleanup(mock_git.stop)

    def git(self, *args):
        if args[0] == "rev-parse":
            return self.refs[args[1]]
        if args[0] == "log":
            if args[1] == "-1":
                return self.merge_subject
            self.assertEqual(args[-1], f"{BASE}..{HEAD}")
            return self.history
        if args[0] == "diff":
            return "\n".join(self.changed)
        self.assertEqual(args[0], "show")
        rev, path = args[1].split(":")
        value = "0.3.0" if rev == BASE else self.version
        return {
            "Cargo.toml": f'[package]\nname = "airarco"\nversion = "{value}"',
            "Cargo.lock": f'[[package]]\nname = "airarco"\nversion = "{value}"',
            ".release-please-manifest.json": json.dumps({".": value}),
        }[path]

    def release(self):
        pr = proposal(RELEASE, "main", self.merge_subject)
        pr["user"]["login"] = ACTOR
        self.version = "0.4.0"
        self.history = HEAD + " " + self.merge_subject
        return pr

    def test_topics_promotions_and_sync(self):
        for branch in ("feature/casting", "fix/pin", "hotfix/tray", "docs/help", "ci/tools"):
            self.assertEqual(flow.check_route(proposal(branch), REPO, ACTOR), "topic")
        self.assertEqual(flow.check_route(proposal("develop", "main"), REPO, ACTOR), "promotion")
        self.assertEqual(flow.check_route(proposal("main", "develop"), REPO, ACTOR), "sync")
        for pr in [proposal("random"), proposal("feature/x", "main"), proposal("develop", "dev")]:
            with self.assertRaises(ValueError):
                flow.validate(pr, REPO, ACTOR)
        fork = proposal("develop", "main")
        fork["head"]["repo"]["full_name"] = "fork/airarco"
        with self.assertRaises(ValueError):
            flow.validate(fork, REPO, ACTOR)

    def test_conventional_title_and_every_commit(self):
        flow.validate(proposal(title="fix(audio)!: change grouping"), REPO, ACTOR)
        for bad in ("Update readme", "feat:", "fix: ", "Fix: typo", "chore: a\nfix: b"):
            with self.assertRaises(ValueError):
                flow.validate(proposal(title=bad), REPO, ACTOR)
        self.history += "\n" + "f" * 40 + " Merge branch 'feature/something'"
        with self.assertRaises(ValueError):
            flow.validate(proposal(), REPO, ACTOR)

    def test_only_trusted_release_metadata(self):
        self.version = "0.4.0"
        with self.assertRaises(ValueError):
            flow.validate(proposal(), REPO, ACTOR)
        pr = self.release()
        flow.validate(pr, REPO, ACTOR)
        self.changed.append("src/main.rs")
        with self.assertRaises(ValueError):
            flow.validate(pr, REPO, ACTOR)
        pr["user"]["login"] = "someone-else"
        with self.assertRaises(ValueError):
            flow.check_route(pr, REPO, ACTOR)

    def test_publish_matches_human_merged_release_pr(self):
        pr = self.release()
        pr.update(state="closed", merged_at="2027-01-01", merge_commit_sha=MERGE, merged_by={"type": "User"})
        flow.validate(pr, REPO, ACTOR, "v0.4.0")
        for change in [{"merged_at": None}, {"merge_commit_sha": HEAD}, {"merged_by": {"type": "Bot"}}]:
            with self.assertRaises(ValueError):
                flow.validate({**pr, **change}, REPO, ACTOR, "v0.4.0")
        with self.assertRaises(ValueError):
            flow.validate(pr, REPO, ACTOR, "v0.4.1")

    def test_version_sync_can_bring_back_the_release(self):
        self.version = "0.4.0"
        self.history += "\n" + "e" * 40 + " chore(main): release 0.4.0"
        flow.validate(proposal("main", "develop", "chore(release): sync main"), REPO, ACTOR)
        with self.assertRaises(ValueError):
            flow.validate(proposal("develop", "main"), REPO, ACTOR)

    def test_publish_uses_actual_merge_parent_even_after_main_advanced(self):
        pr = self.release()
        pr.update(state="closed", merged_at="2027-01-01", merge_commit_sha=MERGE, merged_by={"type": "User"})
        pr["base"]["sha"] = "a1" * 20
        flow.validate(pr, REPO, ACTOR, "v0.4.0")
        self.merge_subject = "Merge pull request #42"
        with self.assertRaises(ValueError):
            flow.validate(pr, REPO, ACTOR, "v0.4.0")

    def test_stale_merge_is_rejected(self):
        self.refs["HEAD^2"] = "f" * 40
        with self.assertRaises(ValueError):
            flow.validate(proposal(), REPO, ACTOR)


if __name__ == "__main__":
    unittest.main()
