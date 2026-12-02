#!/usr/bin/env python3
"""Replay text-clean Git merges with a real checker and an independent tsc oracle."""

import argparse
from collections import Counter
from dataclasses import dataclass
import json
import os
import sys
from pathlib import Path
import re
import shutil
import statistics
import subprocess
import tempfile
import time


def command(root, *args, expected=0, stdin=None):
    result = subprocess.run(args, cwd=root, input=stdin, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    if expected is not None and result.returncode != expected:
        raise RuntimeError(f"{args!r} exited {result.returncode}, expected {expected}\n{result.stdout}")
    return result


def git(root, *args):
    return command(root, "git", "-c", "core.hooksPath=/dev/null", *args).stdout


def write(root, files):
    for name, content in files.items():
        path = root / name
        if content is None:
            path.unlink()
        else:
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(content)


def commit(root, name):
    git(root, "add", "-A")
    git(root, "-c", "commit.gpgsign=false", "commit", "-qm", name)


@dataclass
class Case:
    base: dict
    left: dict
    right: dict
    code: int
    fix: dict


def migrations():
    config = {"compilerOptions": {"module": "ESNext", "moduleResolution": "bundler",
                                 "strict": True, "noEmit": True, "types": [], "lib": ["es5"],
                                 "paths": {"@demo/*": ["./providers/*"]}}}
    common = {"tsconfig.json": json.dumps(config), "package.json": '{"private":true}\n'}
    provider = "export const label = 'sample';\nexport function read() { return label; }\n"

    def reference(specifier):
        return f"import {{\n  read,\n  label,\n}} from '{specifier}';\nexport const value = read() + label;\n"

    old, new = reference("@demo/old"), reference("@demo/new")
    witness = "apps/work/existing.ts"
    consumer = "apps/new/reader.ts"
    base = {**common, "providers/old.ts": provider, witness: old}
    left = {"providers/old.ts": None, "providers/new.ts": provider, witness: new}
    right = {consumer: old}
    # Git paths are bytes on Unix. An unrelated file can mention the module name.
    if sys.platform.startswith("linux"):
        note = os.fsdecode(b"notes-\xff.md")
        base[note] = "'@demo/old'\n"
        left[note] = "'@demo/new'\n"
    yield "package migration", Case(base, left, right, 2307, {consumer: new})

    large_base = dict(base)
    large_left = dict(left)
    for index in range(1, 35):
        path = f"apps/batch{index}/existing.ts"
        large_base[path] = old
        large_left[path] = new
    yield "35 package witnesses", Case(large_base, large_left, right, 2307, {consumer: new})

    yield "package boundary", Case({**base, "apps/work/package.json": '{}\n',
                                    "apps/new/package.json": '{}\n'}, left, right, 2307, {})
    yield "two destinations", Case({**base, "apps/work/second.ts": old,
                                     ".gitattributes": "apps/work/second.ts -diff\n"},
                                    {**left, "providers/alt.ts": provider,
                                     "apps/work/second.ts": reference("@demo/alt")}, right, 2307, {})

    before = "import { read } from './api';\nexport const value = read();\n"
    after = before.replace("'./api'", "'./new'")
    yield "removed export", Case(
        {**common, "api.ts": provider, "existing.ts": before},
        {"api.ts": "export const label = 'sample';\n", "new.ts": provider, "existing.ts": after},
        {"reader.ts": before}, 2305, {"reader.ts": after})

    yield "changed return type", Case(
        {**common, "api.ts": provider, "existing.ts": before},
        {"api.ts": None, "new.ts": "export function read() { return 1; }\n", "existing.ts": after},
        {"reader.ts": before.replace("const value =", "const value: string =")}, 2307, {})

    base_object = "export const state = {\n  first: 1,\n  second: 2,\n  third: 3,\n  fourth: 4,\n};\n"
    yield "duplicate key", Case(
        {**common, "state.ts": base_object},
        {"state.ts": base_object.replace("  first", "  scale: 10,\n  first")},
        {"state.ts": base_object.replace("};", "  scale: 20,\n};")}, 1117, {})


def check(root, compiler, codes):
    result = command(root, compiler, "--project", "tsconfig.json", "--pretty", "false", "--noEmit", expected=None)
    found = Counter(int(code) for code in re.findall(r"error TS([0-9]+):", result.stdout))
    if found != Counter(codes) or (result.returncode == 0) != (not codes):
        raise RuntimeError(f"{compiler}: expected {codes}, got {result.returncode}\n{result.stdout}")


def history(root, case, compilers):
    git(root, "init", "-q", "-b", "base")
    git(root, "config", "user.name", "Typesmith replay")
    git(root, "config", "user.email", "replay@example.invalid")
    write(root, case.base)
    commit(root, "common ancestor")
    for branch, edits in (("migration", case.left), ("consumer", case.right)):
        git(root, "switch", "-qc", branch, "base")
        write(root, edits)
        commit(root, branch)
        for compiler in compilers:
            check(root, compiler, [])
    git(root, "switch", "-q", "migration")
    git(root, "-c", "commit.gpgsign=false", "merge", "--no-ff", "-qm", "merge both changes", "consumer")
    for compiler in compilers:
        check(root, compiler, [case.code])


def check_changed_config(root, repair):
    config = root / "tsconfig.json"
    original = config.read_bytes()
    changed = json.loads(original)
    changed["compilerOptions"]["paths"]["@demo/new"] = ["./providers/other.ts"]
    alternative = root / "providers" / "other.ts"
    alternative.write_text("export const label = 'unrelated'; export const read = () => label;\n")
    config.write_text(json.dumps(changed))
    result = command(root, *repair, "--write", "--json", expected=1)
    if json.loads(result.stdout)["status"] != "unresolved":
        raise RuntimeError("An uncommitted resolution change was accepted")
    config.write_bytes(original)
    alternative.unlink()
    if git(root, "status", "--porcelain"):
        raise RuntimeError("Refusing a dirty config changed the consumer")


def replay(root, name, case, args):
    history(root, case, (args.checker, args.tsc))
    repair = [args.typesmith, "repair", "--project", "tsconfig.json", "--checker", args.checker]
    if name == "package migration":
        check_changed_config(root, repair)
    check_times = []
    preview_times = []
    for _ in range(args.runs):
        start = time.perf_counter()
        check(root, args.checker, [case.code])
        check_times.append(time.perf_counter() - start)
        start = time.perf_counter()
        preview = command(root, *repair, "--diff", expected=0 if case.fix else 1)
        preview_times.append(time.perf_counter() - start)
        if case.fix:
            command(root, "git", "apply", "--check", "-", stdin=preview.stdout)
        elif f"TS{case.code}" not in preview.stdout:
            raise RuntimeError("Unresolved preview lost its diagnostic")
        if git(root, "status", "--porcelain"):
            raise RuntimeError("Preview changed the checkout")
    reported = command(root, *repair, "--check", "--json", expected=1)
    expected_status = "repaired" if case.fix else "unresolved"
    if json.loads(reported.stdout)["status"] != expected_status or git(root, "status", "--porcelain"):
        raise RuntimeError(f"--check should report {expected_status} and preserve the checkout")
    command(root, *repair, "--write", expected=0 if case.fix else 1)
    changes = set(git(root, "diff", "--name-only").splitlines())
    if git(root, "diff", "--cached", "--name-only"):
        raise RuntimeError("repair --write changed the index")
    if changes != set(case.fix) or git(root, "ls-files", "--others", "--exclude-standard"):
        raise RuntimeError(f"Unexpected changed paths: {changes}")
    for path, expected in case.fix.items():
        if (root / path).read_bytes() != expected.encode():
            raise RuntimeError(f"Unexpected patch for {path}")
    for compiler in (args.checker, args.tsc):
        check(root, compiler, [] if case.fix else [case.code])
    return statistics.median(check_times), statistics.median(preview_times)


def executable(value):
    path = shutil.which(value)
    if not path:
        raise argparse.ArgumentTypeError(f"executable not found: {value}")
    return str(Path(path).absolute())


def independent_compilers(parser, args):
    if Path(args.checker).samefile(args.tsc):
        parser.error("--checker and --tsc must identify two different executables")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--typesmith", required=True, type=executable)
    parser.add_argument("--checker", required=True, type=executable)
    parser.add_argument("--tsc", required=True, type=executable)
    parser.add_argument("--runs", type=int, default=1, help="number of preview timings per case")
    args = parser.parse_args()
    independent_compilers(parser, args)
    if args.runs < 1:
        parser.error("--runs must be positive")
    for name, case in migrations():
        with tempfile.TemporaryDirectory(prefix="typesmith-replay-") as tmp:
            check_time, preview_time = replay(Path(tmp), name, case, args)
        print(f"{name:22} TS{case.code}  {'repaired' if case.fix else 'unresolved':10}  check {check_time * 1000:.1f} ms  preview {preview_time * 1000:.1f} ms",
              flush=True)


if __name__ == "__main__":
    main()
