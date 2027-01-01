"""Regression tests for the Linux and Windows dependency cache."""
import sys
import unittest
from pathlib import Path

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
from cargo_cache import dependency_digest  # noqa: E402

MANIFEST = """
[package]
name = "airarco"
version = "0.3.0"
[dependencies]
audio = { version = "1", features = ["playback"] }
"""
LOCK = """
version = 4
[[package]]
name = "airarco"
version = "0.3.0"
dependencies = ["audio"]
[[package]]
name = "audio"
version = "1.0.0"
checksum = "abc"
"""


class CacheTests(unittest.TestCase):
    def setUp(self):
        self.digest = dependency_digest(MANIFEST, LOCK, "stable")

    def test_release_bump_reuses_dependencies(self):
        manifest = MANIFEST.replace("0.3.0", "0.4.0")
        lock = LOCK.replace("0.3.0", "0.4.0")
        self.assertEqual(self.digest, dependency_digest(manifest, lock, "stable"))

    def test_changed_inputs_invalidate_the_cache(self):
        for manifest, lock, compiler in [
            (MANIFEST.replace("playback", "capture"), LOCK, "stable"),
            (MANIFEST, LOCK.replace("1.0.0", "1.0.1"), "stable"),
            (MANIFEST, LOCK.replace("abc", "def"), "stable"),
            (MANIFEST, LOCK, "beta"),
        ]:
            with self.subTest(manifest=manifest, lock=lock, compiler=compiler):
                self.assertNotEqual(self.digest, dependency_digest(manifest, lock, compiler))

    def test_invalid_local_package_is_rejected(self):
        for lock in [
            LOCK.replace("0.3.0", "0.4.0"),
            LOCK.replace("airarco", "other"),
            LOCK.replace("audio", "airarco"),
        ]:
            with self.subTest(lock=lock), self.assertRaises(ValueError):
                dependency_digest(MANIFEST, lock, "stable")


if __name__ == "__main__":
    unittest.main()
