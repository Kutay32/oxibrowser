"""Run instrumented Rust library tests and report line coverage under src/."""

import json
import os
from pathlib import Path
import subprocess
import tempfile


ROOT = Path(__file__).resolve().parents[1]


def output(*cmd):
    return subprocess.check_output(cmd, cwd=ROOT, text=True, encoding="utf-8")


def main():
    host = next(line.split(": ", 1)[1] for line in output("rustc", "-vV").splitlines()
                if line.startswith("host: "))
    tools = Path(output("rustc", "--print", "sysroot").strip()) / "lib" / "rustlib" / host / "bin"
    suffix = ".exe" if os.name == "nt" else ""
    cov = tools / ("llvm-cov" + suffix)
    profdata = tools / ("llvm-profdata" + suffix)
    if not cov.is_file() or not profdata.is_file():
        raise SystemExit("Install matching Rust tools with rustup component add llvm-tools-preview")

    report = ROOT / "target" / "coverage"
    report.mkdir(parents=True, exist_ok=True)
    build = output("cargo", "rustc", "--locked", "--profile", "test", "--lib",
                   "--message-format=json-render-diagnostics", "--", "-C", "instrument-coverage")
    artifacts = (json.loads(line) for line in build.splitlines())
    exe, = (item["executable"] for item in artifacts
            if item.get("executable") and item["target"]["name"] == "oxibrowser_lib")

    with tempfile.TemporaryDirectory(dir=report) as tmp:
        env = dict(os.environ, LLVM_PROFILE_FILE=str(Path(tmp) / "tests-%p.profraw"))
        subprocess.run([exe], cwd=ROOT, env=env, check=True)
        merged = Path(tmp) / "tests.profdata"
        subprocess.run([profdata, "merge", "-sparse", *Path(tmp).glob("*.profraw"),
                        "-o", merged], check=True)
        data = json.loads(output(cov, "export", exe, "-summary-only", f"-instr-profile={merged}"))
        html = report / "html"
        subprocess.run([cov, "show", exe, f"-instr-profile={merged}", "-format=html",
                        f"-output-dir={html}", str(ROOT / "src")], cwd=ROOT, check=True)

    lines = {}
    for item in data["data"][0]["files"]:
        path = Path(item["filename"])
        if path.is_relative_to(ROOT / "src"):
            lines[path.relative_to(ROOT).as_posix()] = item["summary"]["lines"]
    if not lines:
        raise SystemExit("No src/ files in coverage output")
    (report / "lines.json").write_text(json.dumps(lines, indent=2), encoding="utf-8")
    covered = sum(row["covered"] for row in lines.values())
    total = sum(row["count"] for row in lines.values())
    print(f"src/ including test code: {covered}/{total} lines ({covered/total:.2%})")
    print(html / "index.html")


if __name__ == "__main__":
    main()
