"""Offline policy checks. No executable, signing tool or installer runs."""

import argparse
import importlib.util
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location("release", Path(__file__).with_name("package-release.py"))
release = importlib.util.module_from_spec(spec)
spec.loader.exec_module(release)

PUBLIC = b"TwinTunnel:flavor:public:v1"
PERSONAL = b"TwinTunnel:flavor:personal:v1"


class ReleaseTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.binary = self.root / "sample"
        self.binary.write_bytes(PUBLIC)

    def test_checkout_and_requested_flavor_must_agree(self):
        with patch.object(release, "ROOT", self.root):
            release.check_checkout(False)
            with self.assertRaises(SystemExit):
                release.check_checkout(True)
            (self.root / "search/src/providers").mkdir(parents=True)
            (self.root / "search/src/providers/mod.rs").touch()
            release.check_checkout(True)
            with self.assertRaises(SystemExit):
                release.check_checkout(False)

    def test_exact_flavor_required(self):
        for data in (b"", PUBLIC, PERSONAL, PUBLIC + PERSONAL):
            self.binary.write_bytes(data)
            for personal in (False, True):
                if data == (PERSONAL if personal else PUBLIC):
                    release.check_flavor(self.binary, personal)
                else:
                    with self.assertRaises(SystemExit):
                        release.check_flavor(self.binary, personal)

    def test_signing_requires_a_distinct_file_argument(self):
        for bad in ('[]', '["{file}"]', '["sign"]', '["sign", "{file}", "{file}"]', 'sign {file}'):
            with self.assertRaises(argparse.ArgumentTypeError):
                release.parse_sign_command(bad)
        self.assertEqual(release.parse_sign_command('["sign", "{file}"]'), ["sign", "{file}"])

    def test_unsigned_release_refused_before_build(self):
        with self.assertRaises(SystemExit):
            release.package_windows(self.binary, self.root, self.root,
                                    personal=False, test_only=False, sign_command=None)

    def test_wintun_requires_digest_and_publisher(self):
        with patch.object(release, "signature_info", return_value={"name": "Other"}) as verify:
            with self.assertRaises(SystemExit):
                release.check_wintun(self.binary)
            verify.assert_not_called()
            with patch.object(release, "WINTUN_SHA256", release.sha256(self.binary).upper()):
                with self.assertRaises(SystemExit):
                    release.check_wintun(self.binary)
                verify.return_value = {"name": "WireGuard LLC"}
                release.check_wintun(self.binary)

    def test_timestamp_required(self):
        with patch.object(release.subprocess, "run") as call, \
                patch.object(release, "signature_info", return_value={"timestamped": False, "thumbprint": "example"}):
            with self.assertRaises(SystemExit):
                release.sign_and_verify(self.binary, ["sign", "{file}"])
            call.assert_called_once_with(["sign", str(self.binary)], check=True)

    def test_failed_installer_check_does_not_publish_staged_artifacts(self):
        output = self.root / "output"

        def fail(_binary, staged, _workspace, **kwargs):
            (staged / "portable.zip").write_bytes(b"sample")
            raise SystemExit("installer check failed")

        with patch.object(release, "package_windows", side_effect=fail), \
                patch("sys.argv", ["package-release.py", "windows", str(self.binary), str(output)]):
            with self.assertRaises(SystemExit):
                release.main()
        self.assertFalse(output.exists())


if __name__ == "__main__":
    unittest.main()
