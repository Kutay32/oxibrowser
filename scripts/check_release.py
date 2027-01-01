"""Check package metadata with the Python 3.11+ standard library."""

from pathlib import Path
import plistlib
import re
import tomllib


def check(root: Path) -> list[str]:
    def read(name: str) -> str:
        return (root / name).read_text(encoding="utf-8")

    package = tomllib.loads(read("Cargo.toml"))["package"]
    version = package["version"]
    errors = []
    locked = tomllib.loads(read("Cargo.lock"))["package"]
    local = [p["version"] for p in locked if p["name"] == package["name"] and "source" not in p]
    if local != [version]:
        errors.append(f"Cargo.lock: expected one local {package['name']} at {version}")

    builds = []
    for filename in ("assets/Info.plist", "assets/Info-iOS.plist"):
        info = plistlib.loads((root / filename).read_bytes())
        if info.get("CFBundleShortVersionString") != version:
            errors.append(f"{filename}: expected version {version}")
        builds.append(info.get("CFBundleVersion"))
    if not all(isinstance(b, str) and b.isdecimal() and int(b) > 0 for b in builds) or len(set(builds)) != 1:
        errors.append(f"CFBundleVersion: expected matching positive build numbers, found {builds}")

    readme = read("README.md")
    if f"/badge/Version-{version}-" not in readme or f"Güncel sürüm `v{version}`" not in readme:
        errors.append(f"README.md: update release badge and current version to {version}")
    releases = re.findall(r"^## \[(\d+\.\d+\.\d+)\]", read("CHANGELOG.md"), re.MULTILINE)
    if releases[:1] != [version] or releases.count(version) != 1:
        errors.append(f"CHANGELOG.md: expected {version} exactly once as latest release")
    return errors


if __name__ == "__main__":
    problems = check(Path(__file__).resolve().parents[1])
    if problems:
        raise SystemExit("\n".join(problems))
    print("Release metadata OK")
