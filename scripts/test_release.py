"""Verify that a stale release artifact fails CI independently of the others."""

from pathlib import Path
import plistlib
import shutil
import tempfile
import tomllib
import unittest

from check_release import check

ROOT = Path(__file__).resolve().parents[1]


class ReleaseMetadataTests(unittest.TestCase):
    def test_current_package(self):
        self.assertEqual(check(ROOT), [])

    def test_each_version_drift_is_reported(self):
        files = ["Cargo.toml", "Cargo.lock", "README.md", "CHANGELOG.md",
                 "assets/Info.plist", "assets/Info-iOS.plist"]
        version = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))["package"]["version"]
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "assets").mkdir()
            for name in files:
                shutil.copyfile(ROOT / name, root / name)
            for name in files[1:]:
                with self.subTest(name=name):
                    path = root / name
                    original = path.read_text(encoding="utf-8")
                    path.write_text(original.replace(version, "900.0.0"), encoding="utf-8")
                    self.assertTrue(any(name in error for error in check(root)))
                    path.write_text(original, encoding="utf-8")
            ios = root / files[-1]
            info = plistlib.loads(ios.read_bytes())
            info["CFBundleVersion"] = str(int(info["CFBundleVersion"]) + 1)
            ios.write_bytes(plistlib.dumps(info))
            self.assertTrue(any("CFBundleVersion" in error for error in check(root)))
