#!/usr/bin/env python3
"""Measure the linked test programs Cargo actually builds, excluding stale files."""
import argparse
import json
from pathlib import Path
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parents[1]


def measure(package, compact):
    command = ["cargo", "test", "--locked", "--no-run",
               "--timings", "--message-format=json-render-diagnostics"]
    if sys.platform == "darwin":
        command.insert(0, "tools/careful.sh")
    command += ["-p", package] if package else ["--workspace"]
    if compact:
        command += ["--config", "profile.test.debug=false",
                    "--config", "profile.test.incremental=false"]
    start = time.monotonic()
    programs = set()
    fresh = 0
    with subprocess.Popen(command, cwd=ROOT, stdout=subprocess.PIPE, text=True) as cargo:
        for line in cargo.stdout:
            event = json.loads(line)
            if (event["reason"] == "compiler-artifact" and event.get("executable")
                    and event["profile"]["test"]):
                path = Path(event["executable"])
                if path not in programs:
                    fresh += int(event["fresh"])
                    programs.add(path)
        if cargo.wait():
            sys.exit(cargo.returncode)
    if not programs:
        sys.exit("Cargo reported no test programs")
    sizes = sorted((path.stat().st_size, path.name) for path in programs)
    return {"programs": len(sizes), "reused": fresh, "bytes": sum(n for n, _ in sizes),
            "elapsed_seconds": round(time.monotonic() - start, 2),
            "largest": [{"file": name, "bytes": n} for n, name in sizes[-5:][::-1]]}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("-p", "--package", help="one crate (default: workspace)")
    parser.add_argument("--compact", action="store_true", help="disable test debug info and incremental compilation")
    args = parser.parse_args()
    print(json.dumps(measure(args.package, args.compact), indent=2))
