#!/usr/bin/env python3
"""Compare fresh tsc, TSRS and Typesmith checks of the same installed project."""

import argparse
from collections import Counter
import json
from pathlib import Path
import re
import statistics
import subprocess
import tempfile
import time

from replay import executable


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--project", required=True, type=Path)
    parser.add_argument("--checker", required=True, type=executable)
    parser.add_argument("--tsc", required=True, type=executable)
    parser.add_argument("--typesmith", required=True, type=executable)
    parser.add_argument("--runs", type=int, default=9)
    parser.add_argument("--error", type=int, action="append", default=[], help="one expected code per diagnostic")
    args = parser.parse_args()
    if args.runs < 1:
        parser.error("--runs must be positive")
    project = args.project.resolve(strict=True)
    expected = Counter(args.error)
    tools = {"tsc": args.tsc, "tsrs": args.checker, "typesmith": args.typesmith}
    samples = {name: [] for name in tools}

    for compiler in (args.tsc, args.checker):
        config = json.loads(subprocess.check_output(
            [compiler, "--project", project.name, "--showConfig"], cwd=project.parent, text=True))
        if not config.get("files") or any(key in config["compilerOptions"]
                                          for key in ("generateTrace", "generateCpuProfile")):
            parser.error("select a project with source files and without compiler trace/profile output")

    with tempfile.TemporaryDirectory(prefix="typesmith-validation-bench-") as tmp:
        # All programs start afresh. Rotate their order after one untimed warm-up each.
        for iteration in range(args.runs + 1):
            order = list(tools)
            offset = max(0, iteration - 1) % len(order)
            for name in order[offset:] + order[:offset]:
                if name == "typesmith":
                    cmd = [args.typesmith, "validate", "--project", project.name, "--checker", args.checker, "--json"]
                else:
                    info = Path(tmp) / f"{name}-{iteration}.tsbuildinfo"
                    cmd = [tools[name], "--project", project.name, "--pretty", "false", "--locale", "en",
                           "--noEmit", "--noCheck", "false", "--tsBuildInfoFile", str(info)]
                started = time.perf_counter()
                result = subprocess.run(cmd, cwd=project.parent, capture_output=True, text=True)
                millis = (time.perf_counter() - started) * 1000
                if name == "typesmith":
                    outcome = json.loads(result.stdout) if result.stdout else {}
                    codes = Counter(d["code"] for d in outcome.get("diagnostics", []))
                    valid_status = (outcome.get("status"), result.returncode) == (
                        ("invalid", 1) if expected else ("valid", 0))
                else:
                    codes = Counter(int(c) for c in re.findall(r"\berror TS(\d+):", result.stdout))
                    valid_status = result.returncode in (1, 2) if expected else result.returncode == 0
                if not valid_status or codes != expected or result.stderr:
                    raise RuntimeError(f"{name}: expected {expected}\n{result.stdout}{result.stderr}")
                if iteration:
                    samples[name].append(millis)

    for name, timings in samples.items():
        print(f"{name:10} median={statistics.median(timings):.1f} ms   "
              + " ".join(f"{ms:.1f}" for ms in timings))


if __name__ == "__main__":
    main()
