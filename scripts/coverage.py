#!/usr/bin/env python3
"""Check Typesmith against independent, text-clean merges across TypeScript configurations."""

import argparse
from collections import Counter
from typing import Optional
from dataclasses import dataclass, field
import json
import os
from pathlib import Path
import re
import tempfile

from replay import command, commit, executable, git, independent_compilers, write


def config(**options):
    return json.dumps({"compilerOptions": {
        "strict": True, "noEmit": True, "types": [], "lib": ["es5"],
        "module": "ESNext", "moduleResolution": "bundler", **options,
    }})


@dataclass
class Merge:
    name: str
    base: dict
    left: dict
    right: dict
    errors: tuple
    fix: dict = field(default_factory=dict)
    links: dict = field(default_factory=dict)
    build: str = ""
    tsc_errors: Optional[tuple] = None
    runtime: Optional[tuple] = None


def contracts():
    def api(name, original, changed, client, code, tsc_code=None, fixed_client=None):
        return Merge(name, {"api.ts": original}, {"api.ts": changed}, {"client.ts": client},
                     (("client.ts", code),),
                     fix={"client.ts": fixed_client} if fixed_client is not None else {},
                     tsc_errors=(("client.ts", tsc_code),) if tsc_code else None)

    yield api("required field", "export interface Ticket { title: string }",
              "export interface Ticket { title: string; owner: string }",
              "import type { Ticket } from './api';\nexport const item: Ticket = { title: 'book' };", 2741)
    yield api("removed property", "export interface Profile { email: string }",
              "export interface Profile { contact: string }",
              "import type { Profile } from './api';\nexport const email = (p: Profile) => p.email;", 2339)
    yield api("nullable result", "export declare function lookup(): string;",
              "export declare function lookup(): string | null;",
              "import {lookup} from './api';\nexport const title: string = lookup();", 2322)
    yield api("call arity", "export declare function load(id: string): number;",
              "export declare function load(id: string, fresh: boolean): number;",
              "import {load} from './api';\nexport const n = load('a');", 2554)
    yield api("overload removal",
              "export declare function render(x: string): string;\nexport declare function render(x: number): string;",
              "export declare function render(x: string): string;\nexport declare function render(x: boolean): string;",
              "import {render} from './api';\nexport const result = render(10);", 2769)
    yield api("generic constraint", "export type Label<T extends {name: string}> = T['name'];",
              "export type Label<T extends {name: string; id: number}> = T['name'];",
              "import type {Label} from './api';\nexport type Title = Label<{name: 'test'}>;", 2741, tsc_code=2344)
    yield api("exhaustive union", "export type Phase = 'ready' | 'done';",
              "export type Phase = 'ready' | 'done' | 'paused';",
              """import type {Phase} from './api';
declare function unexpected(value: never): never;
export function run(phase: Phase): number {
    switch (phase) {
        case 'ready': return 1;
        case 'done': return 0;
        default: return unexpected(phase);
    }
}""", 2345)
    yield api("renamed export", "export const read = 1;", "export const collect = 1;",
              "import {read} from './api';\nexport const item = read;", 2305,
              fixed_client="import {collect} from './api';\nexport const item = collect;")

    yield Merge("ambient interfaces", {"base.ts": "export {};"},
                {"a.ts": "export {}; declare global { interface Hooks { timeout: number } }"},
                {"b.ts": "export {}; declare global { interface Hooks { timeout: string } }"},
                (("b.ts", 2717),))
    yield Merge("duplicate globals", {"base.ts": "export {};"},
                {"a.ts": "export {}; declare global { const currentJob: number; }"},
                {"b.ts": "export {}; declare global { const currentJob: string; }"},
                (("a.ts", 2451), ("b.ts", 2451)))
    yield Merge("star re-exports", {"index.ts": "export * from './a';\nexport * from './b';",
                                   "a.ts": "export {};", "b.ts": "export {};"},
                {"a.ts": "export const mode = 1;"}, {"b.ts": "export const mode = 's';"},
                (("index.ts", 2308),))
    defaults = "export const defaults = {\n  a: 1,\n  b: 2,\n  c: 3,\n  d: 4,\n};\n"
    yield Merge("duplicate object key", {"settings.ts": defaults},
                {"settings.ts": defaults.replace("  a:", "  timeout: 10,\n  a:")},
                {"settings.ts": defaults.replace("};", "  timeout: 30,\n};")},
                (("settings.ts", 1117),),
                runtime=("settings.ts", "[Object.keys(defaults), defaults.timeout]",
                         [["timeout", "a", "b", "c", "d"], 30]))


def duplicate_properties():
    template = "export const settings = {\n  a: 1,\n  b: 2,\n  c: 3,\n  d: 4,\n};\n"
    first = "  policy: {},\n"
    keys = ["policy", "a", "b", "c", "d"]
    probe = "[Object.keys(settings), settings.policy]"

    def before(text, property_line):
        return text.replace("  a:", property_line + "  a:")

    def after(text, property_line):
        return text.replace("  d: 4,\n", "  d: 4,\n" + property_line)

    def pair(name, base, left, right, expected_value, fix=None):
        return Merge(name, {"settings.ts": base}, {"settings.ts": left}, {"settings.ts": right},
                     (("settings.ts", 1117),), {"settings.ts": fix} if fix is not None else {},
                     runtime=("settings.ts", probe, [keys, expected_value]))

    left = before(template, first)
    yield pair("equal empty objects", template, left, after(template, first), {}, fix=left)

    spread = "let name = 'policy';\nconst overrides = { [name]: 12 };\n" + template.replace(
        "  c: 3,", "  ...overrides,\n  c: 3,")
    yield pair("intervening spread", spread, before(spread, first), after(spread, first), {})

    effect = "let calls = 0;\nfunction next() { return ++calls; }\n" + template
    call = "  policy: next(),\n"
    yield pair("effectful expressions", effect, before(effect, call), after(effect, call), 2)

    # One parent joins two objects and inserts a middle value. The other parent
    # gives the still-separate objects matching defaults. Neither parent duplicates a key.
    boundary = "};\nexport const extra = {\n"
    separate = template.replace("  c: 3,", boundary + "  c: 3,")
    joined = separate.replace(boundary, "  policy: 19,\n")
    split_defaults = after(before(separate, first), first)
    yield Merge("differing middle value", {"settings.ts": separate}, {"settings.ts": joined},
                {"settings.ts": split_defaults}, (("settings.ts", 1117), ("settings.ts", 1117)),
                runtime=("settings.ts", probe, [keys, {}]))


def configurations():
    yield Merge("strict implicit parameter", {"tsconfig.json": config(strict=False), "api.ts": "export {};"},
                {"tsconfig.json": config(strict=True)},
                {"client.ts": "export const format = value => String(value);"},
                (("client.ts", 7006),))
    yield Merge("exact optional", {"api.ts": "export interface Options { limit?: number }"},
                {"tsconfig.json": config(exactOptionalPropertyTypes=True)},
                {"client.ts": "import type {Options} from './api';\nexport const o: Options = {limit: undefined};"},
                (("client.ts", 2375),))
    yield Merge("unchecked index", {"api.ts": "export declare const groups: Record<string, string>;"},
                {"tsconfig.json": config(noUncheckedIndexedAccess=True)},
                {"client.ts": "import {groups} from './api';\nexport const match: string = groups['unknown'];"},
                (("client.ts", 2322),))
    yield Merge("NodeNext extension", {"package.json": '{"type":"module"}', "api.ts": "export const ready = true;"},
                {"tsconfig.json": config(module="NodeNext", moduleResolution="NodeNext")},
                {"client.ts": "import {ready} from './api';\nexport const ok = ready;"},
                (("client.ts", 2835),))
    yield Merge("JSX props", {"tsconfig.json": config(jsx="preserve"),
                             "card.ts": "export declare function Card(props: {title: string}): null;"},
                {"card.ts": "export declare function Card(props: {title: string; size: number}): null;"},
                {"view.tsx": "import {Card} from './card';\nexport const view = <Card title='notes' />;"},
                (("view.tsx", 2741),))

    inherited = config(paths={"@model/*": ["./models/*"]})
    peer = "import { type Item as Local } from '@model/old';\nexport type View = Local;\n"
    moved = peer.replace("@model/old", "@model/new")
    provider = "export interface Item { id: number }"
    yield Merge("extends with paths",
                {"tsconfig.json": '{\n  // shared compiler settings\n  "extends": "./tsconfig.shared.json"\n}',
                 "tsconfig.shared.json": inherited, "models/old.ts": provider, "src/peer.ts": peer},
                {"models/old.ts": None, "models/new.ts": provider, "src/peer.ts": moved},
                {"src/consumer.ts": peer}, (("src/consumer.ts", 2307),), {"src/consumer.ts": moved})

    esm = "./index.mjs"
    cjs = "./index.cjs"

    def manifest(exports):
        return json.dumps({"name": "@sample/read", "type": "module", "exports": exports})

    caller = "import {read} from '@sample/read/legacy';\nexport const value = read();\n"
    new = caller.replace("/legacy", "/current")
    yield Merge("conditional workspace exports",
                {"tsconfig.json": config(module="NodeNext", moduleResolution="NodeNext", allowJs=True),
                 ".gitignore": "node_modules/\n",
                 "packages/read/package.json": manifest({"./legacy": {"import": esm, "require": cjs}}),
                 "packages/read/index.mjs": "export const read = () => 'workspace';",
                 "packages/read/index.cjs": "exports.read = () => 7;",
                 "src/peer.mts": caller, "src/legacy.cts": caller + "export const count: number = value;"},
                {"packages/read/package.json": manifest({"./legacy": {"require": cjs}, "./current": {"import": esm}}),
                 "src/peer.mts": new,
                 "probe.mjs": "import {read} from '@sample/read/current'; import {createRequire} from 'node:module'; const req=createRequire(import.meta.url);"},
                {"src/consumer.mts": caller + "export const title: string = value;"},
                (("src/consumer.mts", 2307),), {"src/consumer.mts": new + "export const title: string = value;"},
                links={"node_modules/@sample/read": "../../packages/read"},
                runtime=("probe.mjs", "[read(), req('@sample/read/legacy').read()]", ["workspace", 7]))

    # Node can expose unrelated implementations, both typed read(): string,
    # from the import and require conditions of exactly the same specifier.
    providers = {
        "provider.mjs": "export const read = () => 'intended';",
        "provider.d.mts": "export declare function read(): string;",
        "expected.cjs": "exports.read = () => 'intended';",
        "unrelated.cjs": "exports.read = () => 'unrelated';",
        "expected.d.cts": "export declare function read(): string;",
        "unrelated.d.cts": "export declare function read(): string;",
    }
    mapper = {"import": "./provider.mjs", "require": "./expected.cjs"}
    old = "import { read } from '#old'; export const actual = read();"
    yield Merge("ESM witness for CJS consumer",
                {"tsconfig.json": config(module="NodeNext", moduleResolution="NodeNext"),
                 "package.json": json.dumps({"type": "module", "imports": {"#old": mapper}}),
                 "peer.mts": old, **providers},
                {"package.json": json.dumps({"type": "module", "imports": {
                    "#esm": {**mapper, "require": "./unrelated.cjs"}, "#cjs": "./expected.cjs"}}),
                 "peer.mts": old.replace("#old", "#esm"),
                 "probe.mjs": "import {read} from '#esm'; import {createRequire} from 'node:module'; "
                              "const req = createRequire(process.cwd() + '/consumer.cts');"},
                {"consumer.cts": old}, (("consumer.cts", 2307),),
                runtime=("probe.mjs", "[read(), req('#esm').read(), req('#cjs').read()]",
                         ["intended", "unrelated", "intended"]))

    # The new caller's branch changes only the inherited mapping for the donor's
    # replacement. The declarations still agree on the return type.
    def mapped(target):
        return "// shared project settings\n" + config(paths={
            "@demo/old": ["./old.d.mts"], "@demo/new": [target],
        })

    consumer = "import {read} from '@demo/old'; export const value = read();"
    yield Merge("inherited alias retargeted",
                {"tsconfig.json": '{"extends":"./tsconfig.shared.json"}',
                 "tsconfig.shared.json": mapped("./intended.d.mts"), "peer.ts": consumer,
                 "old.mjs": "export {read} from './intended.mjs';",
                 "old.d.mts": "export declare function read(): string;",
                 "intended.mjs": "export const read = () => 'intended';",
                 "unrelated.mjs": "export const read = () => 'unrelated';",
                 "intended.d.mts": "export declare function read(): string;",
                 "unrelated.d.mts": "export declare function read(): string;",
                 "probe.mjs": "import {read as donor} from './intended.mjs'; "
                              "import {read as merged} from './unrelated.mjs';"},
                {"old.mjs": None, "old.d.mts": None, "peer.ts": consumer.replace("@demo/old", "@demo/new")},
                {"tsconfig.shared.json": mapped("./unrelated.d.mts"), "consumer.ts": consumer},
                (("consumer.ts", 2307),), runtime=("probe.mjs", "[donor(), merged()]", ["intended", "unrelated"]))

    selected = json.loads(config())
    selected.update({"include": ["app/**/*.ts"], "references": [{"path": "./lib"}]})
    yield Merge("referenced declarations",
                {"tsconfig.json": json.dumps(selected), ".gitignore": "/lib/dist/\n",
                 "lib/tsconfig.json": json.dumps({"compilerOptions": {"composite": True, "declaration": True,
                     "emitDeclarationOnly": True, "rootDir": "src", "outDir": "dist", "types": [], "lib": ["es5"],
                     "tsBuildInfoFile": "dist/lib.tsbuildinfo"}, "include": ["src/**/*.ts"]}),
                 "lib/src/api.ts": "export const read = (): string => 'ok';", "app/base.ts": "export {};"},
                {"lib/src/api.ts": "export const read = (): number => 3;"},
                {"app/client.ts": "import {read} from '../lib/dist/api';\nexport const result: string = read();"},
                (("app/client.ts", 2322),), build="lib/tsconfig.json")


LOCATION = re.compile(r"^(.+)\((\d+),(\d+)\): error TS(\d+):", re.MULTILINE)


def verify_compiler(root, compiler, errors):
    result = command(root, compiler, "--project", "tsconfig.json", "--pretty", "false", "--noEmit", expected=None)
    locations = Counter((Path(path).as_posix(), int(row), int(col), int(code))
                        for path, row, col, code in LOCATION.findall(result.stdout))
    found = Counter((path, code) for path, _, _, code in locations.elements())
    headers = re.findall(r"^.*?error TS\d+:", result.stdout, re.MULTILINE)
    expected = Counter(errors)
    if expected:
        valid_exit = result.returncode in (1, 2)
    else:
        valid_exit = result.returncode == 0 and not result.stdout.strip()
    if not valid_exit or found != expected or len(headers) != sum(expected.values()):
        raise RuntimeError(f"{compiler}: expected {expected}, got exit {result.returncode}\n{result.stdout}")
    return locations


def verify_compilers(root, args, errors=(), tsc_errors=None):
    locations = verify_compiler(root, args.checker, errors)
    verify_compiler(root, args.tsc, errors if tsc_errors is None else tsc_errors)
    return locations


def files(root):
    contents = {}
    for directory, subdirs, names in os.walk(root):
        if ".git" in subdirs:
            subdirs.remove(".git")
        for name in [*subdirs, *names]:
            path = Path(directory) / name
            if path.is_symlink():
                contents[path.relative_to(root).as_posix()] = os.readlink(path)
            elif path.is_file():
                contents[path.relative_to(root).as_posix()] = path.read_bytes()
    return contents


def run_case(root, case, args):
    git(root, "init", "-q", "-b", "base")
    git(root, "config", "core.autocrlf", "false")
    git(root, "config", "user.name", "Typesmith coverage")
    git(root, "config", "user.email", "coverage@example.invalid")
    write(root, {"tsconfig.json": config(), **case.base})
    for name, target in case.links.items():
        path = root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.symlink_to(target, target_is_directory=True)
    commit(root, "common ancestor")
    cli = [args.typesmith, "repair", "--checker", args.checker, "--json"]

    def build_reference():
        if case.build:
            command(root, args.tsc, "--build", case.build, "--force")

    def clean_tree():
        if git(root, "status", "--porcelain"):
            raise RuntimeError("Unexpected worktree changes")

    def check_runtime():
        if case.runtime:
            source, expression, expected = case.runtime
            # Run the JavaScript probe directly, including for merged TypeScript
            # object literals whose duplicate properties still execute in Node.
            script = (root / source).read_text() + "\nconsole.log(JSON.stringify(" + expression + "));"
            result = command(root, "node", "--input-type=module", "-", stdin=script)
            actual = json.loads(result.stdout)
            if actual != expected:
                raise RuntimeError(f"Unexpected runtime result: {actual}, expected {expected}")

    for branch, edits in (("contract", case.left), ("caller", case.right)):
        git(root, "switch", "-qc", branch, "base")
        write(root, edits)
        commit(root, branch)
        build_reference()
        verify_compilers(root, args)
        if json.loads(command(root, *cli, "--check").stdout)["status"] != "clean":
            raise RuntimeError(f"Expected a clean parent: {branch}")
        clean_tree()

    git(root, "switch", "-q", "contract")
    git(root, "-c", "commit.gpgsign=false", "merge", "--no-ff", "-qm", "merge contract and caller", "caller")
    if len(git(root, "rev-list", "--parents", "-1", "HEAD").split()) != 3:
        raise RuntimeError("Expected two parents")
    build_reference()
    check_runtime()
    locations = verify_compilers(root, args, case.errors, case.tsc_errors)
    original = files(root)
    result = json.loads(command(root, *cli, "--check", expected=1).stdout)
    status = "repaired" if case.fix else "unresolved"
    if result["status"] != status:
        raise RuntimeError(f"Expected {status}: {result}")
    if status == "unresolved":
        reported = Counter((Path(d["file"]).as_posix(), d["line"], d["column"], d["code"])
                           for d in result["diagnostics"])
        if reported != locations:
            raise RuntimeError(f"Unexpected CLI diagnostics: {reported}")
    elif {Path(p).as_posix() for p in result["files"]} != set(case.fix):
        raise RuntimeError(f"Unexpected proposed edit paths: {result}")
    if files(root) != original:
        raise RuntimeError("Check changed a worktree file or symlink")
    clean_tree()

    written = command(root, *cli, "--write", expected=0 if case.fix else 1)
    if json.loads(written.stdout) != result:
        raise RuntimeError(f"Write and check disagree: {written.stdout}")
    expected_files = {**original, **{name: source.encode() for name, source in case.fix.items()}}
    if files(root) != expected_files or git(root, "diff", "--cached", "--name-only"):
        raise RuntimeError("Write changed unexpected bytes, symlinks or index entries")
    verify_compilers(root, args, [] if case.fix else case.errors, None if case.fix else case.tsc_errors)
    check_runtime()
    if case.fix and json.loads(command(root, *cli, "--check").stdout)["status"] != "clean":
        raise RuntimeError("Expected clean replay after writing the migration")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--typesmith", required=True, type=executable)
    parser.add_argument("--checker", required=True, type=executable)
    parser.add_argument("--tsc", required=True, type=executable)
    args = parser.parse_args()
    independent_compilers(parser, args)
    counts = Counter()
    cases = [*contracts(), *duplicate_properties(), *configurations()]
    for case in cases:
        with tempfile.TemporaryDirectory(prefix="typesmith-coverage-case-") as tmp:
            try:
                run_case(Path(tmp), case, args)
            except Exception as error:
                raise RuntimeError(f"Coverage case failed: {case.name}") from error
        status = "repaired" if case.fix else "unresolved"
        counts[status] += 1
        codes = ", ".join(f"TS{code}" for _, code in case.errors)
        if case.tsc_errors:
            codes += " / tsc " + ", ".join(f"TS{code}" for _, code in case.tsc_errors)
        print(f"{case.name:30} {codes:24} {status}", flush=True)
    print(f"{len(cases)} clean merges, {len(cases)*2} clean parents, "
          f"{counts['repaired']} repaired, {counts['unresolved']} unresolved")


if __name__ == "__main__":
    main()
