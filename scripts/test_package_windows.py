"""Exercise packaging failures without requiring a full Rust build."""

from pathlib import Path
import struct
import sys
import tempfile
import unittest
from unittest.mock import patch

from package_windows import main, resource, verify


class WindowsPackageTests(unittest.TestCase):
    def test_version_and_icon_resource(self):
        rc = resource("1.12.3")
        self.assertIn("FILEVERSION 1,12,3,0", rc)
        self.assertIn('VALUE "ProductVersion", "1.12.3"', rc)
        self.assertIn("AppIcon.ico", rc)
        for bad in ("v1.0.0", "1.2", "1.0.65536", "1.2.3-beta"):
            with self.subTest(version=bad), self.assertRaises(ValueError):
                resource(bad)

    def test_wrong_tag_stops_before_build(self):
        with patch.object(sys, "argv", ["package_windows.py", "--tag", "vwrong"]):
            with self.assertRaisesRegex(SystemExit, "does not match"):
                main()

    @patch("package_windows.subprocess.check_output")
    def test_pe_and_static_runtime_guards(self, dumpbin):
        with tempfile.TemporaryDirectory() as tmp:
            exe = Path(tmp) / "test.exe"
            header = bytearray(224)
            struct.pack_into("<I", header, 60, 128)
            header[128:134] = b"PE\0\0\x64\x86"
            header[220] = 2
            exe.write_bytes(header)
            dumpbin.return_value = b"KERNEL32.dll\nUSER32.dll"
            verify(exe, Path("dumpbin"))
            for dll in (b"VCRUNTIME140.dll", b"VCRUNTIME140_1.dll", b"MSVCP140.dll",
                        b"WebView2Loader.dll", b"api-ms-win-crt-heap-l1-1-0.dll"):
                dumpbin.return_value = b"KERNEL32.dll\n" + dll
                with self.subTest(dll=dll), self.assertRaises(ValueError):
                    verify(exe, Path("dumpbin"))
            header[220] = 3
            exe.write_bytes(header)
            with self.assertRaisesRegex(ValueError, "GUI executable"):
                verify(exe, Path("dumpbin"))
