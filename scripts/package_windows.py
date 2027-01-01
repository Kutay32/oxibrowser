"""Build a single Windows x64 executable. Run with Python 3.11+ on Windows."""

import argparse
from hashlib import sha256
import os
from pathlib import Path
import re
import shutil
import struct
import subprocess
import tempfile
import tomllib

from check_release import check

ROOT = Path(__file__).resolve().parents[1]

TARGET = "x86_64-pc-windows-msvc"


def resource(version: str) -> str:
    if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", version) or any(
        int(n) > 65535 for n in version.split(".")
    ):
        raise ValueError(f"Invalid Windows version: {version}")
    template = (ROOT / "assets/windows.rc").read_text(encoding="ascii")
    return template.replace("@VERSION@", version).replace("@NUMERIC@", version.replace(".", ",") + ",0")


def windows_tools() -> tuple[Path, Path]:
    pf = Path(os.environ["ProgramFiles(x86)"])
    sdk = pf / "Windows Kits/10/bin"
    rc = max(sdk.glob("10.*/x64/rc.exe"), key=lambda p: tuple(map(int, p.parents[1].name.split("."))))
    dumpbin = shutil.which("dumpbin.exe")
    if dumpbin:
        return rc, Path(dumpbin)
    vs = Path(os.environ["ProgramFiles"]) / "Microsoft Visual Studio"
    candidates = vs.glob("*/*/VC/Tools/MSVC/*/bin/Hostx64/x64/dumpbin.exe")
    return rc, max(candidates, key=lambda p: tuple(map(int, p.parents[3].name.split("."))))


def verify(exe: Path, dumpbin: Path) -> None:
    with exe.open("rb") as f:
        f.seek(0x3C)
        f.seek(struct.unpack("<I", f.read(4))[0])
        header = f.read(96)
    if header[:6] != b"PE\0\0\x64\x86" or header[92:94] != b"\x02\0":
        raise ValueError("Expected a Windows x64 GUI executable")
    imports = subprocess.check_output([dumpbin, "/dependents", exe]).lower()
    if b"kernel32.dll" not in imports or re.search(
        rb"(?:vcruntime\d+\w*|msvcp\d+\w*|webview2loader|ucrtbase|api-ms-win-crt-[\w-]+)\.dll", imports
    ):
        raise ValueError(f"Unexpected dynamic runtime dependency: {imports!r}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tag", help="Require the matching release tag before building")
    args = parser.parse_args()
    version = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))["package"]["version"]
    if args.tag is not None and args.tag != f"v{version}":
        raise SystemExit(f"Tag {args.tag} does not match v{version}")
    if errors := check(ROOT):
        raise SystemExit("\n".join(errors))
    rc, dumpbin = windows_tools()
    out = ROOT / "target/windows-release"
    out.mkdir(parents=True, exist_ok=True)
    env = dict(os.environ, RUSTFLAGS="-C target-feature=+crt-static", CARGO_TARGET_DIR=str(ROOT / "target"))
    env.pop("CARGO_ENCODED_RUSTFLAGS", None)
    with tempfile.TemporaryDirectory(dir=out.parent) as tmp:
        source = Path(tmp) / "windows.rc"
        res = source.with_suffix(".res")
        source.write_text(resource(version), encoding="ascii")
        subprocess.run([rc, "/nologo", "/fo", res, source], cwd=ROOT, check=True)
        subprocess.run(
            ["cargo", "rustc", "--locked", "--release", "--target", TARGET,
             "--bin", "oxibrowser", "--", "-C", f"link-arg={res}"],
            env=env, cwd=ROOT, check=True,
        )
        exe = Path(tmp) / "OxiBrowser.exe"
        shutil.copyfile(ROOT / "target" / TARGET / "release/oxibrowser.exe", exe)
        verify(exe, dumpbin)
        checksum = exe.with_suffix(".exe.sha256")
        checksum.write_text(
            f"{sha256(exe.read_bytes()).hexdigest()}  {exe.name}\n", encoding="ascii", newline="\n"
        )
        exe.replace(out / exe.name)
        checksum.replace(out / checksum.name)
    print(f"OxiBrowser v{version} -> {out}")


if __name__ == "__main__":
    main()
