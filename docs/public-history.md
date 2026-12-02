# Type errors in recorded public merges

Four merges in Microsoft's TypeScript repository combined without a text conflict, passed their respective component type checks on both parents, and introduced type errors in the merged component. Each subsequent upstream fix restored a clean check. None of the four failures involves an import. These cases illustrate when a repair tool needs more evidence than a diagnostic and a type-correct replacement.

## Historical results

Each count is the number of diagnostics from the component's own historical compiler. The targets were the full compiler project or the full language services target at that revision. This replay did not run the upstream runtime or conformance suites.

| Merge | Target and compiler | Parent 1 | Parent 2 | Merge | Fix | Change needed |
| --- | --- | ---: | ---: | ---: | ---: | --- |
| [1667894, Aug 2014](https://github.com/microsoft/TypeScript/commit/1667894ec6f095ab7282c7bbee12b5248c726788) | Language services, 1.1.0.0 | 0 | 0 | 7 | 0 | Three calls used the removed `getDocument` function. Four subsequent errors involved properties inferred on `{}`. The fix switched to the new `SourceFile` access path. [Upstream fix](https://github.com/microsoft/TypeScript/commit/5c350e4d3d160463b18925364d5b3034c248ea10) |
| [1349a19, Mar 2015](https://github.com/microsoft/TypeScript/commit/1349a196a0c4ffca082969341e260deb6c902261) | Compiler, 1.5.0.0 | 0 | 0 | 12 | 0 | TS2304 at twelve calls to `emitNode`. The fix selected the emitter that skips source maps. A separate function named `emitNode` remained in the same file. [Upstream fix](https://github.com/microsoft/TypeScript/commit/f389aefc478de9d867e56ef56da6e66309c8a187) |
| [48bd560, May 2016](https://github.com/microsoft/TypeScript/commit/48bd560dd189d851779b576faad56c6f57564610) | Compiler, 1.9.0 | 0 | 0 | 2 | 0 | TS2339 on both sides of `updated.wasReferenced = node.wasReferenced`. A parent removed the property while the other introduced the copy. The fix deleted the assignment. [Upstream fix](https://github.com/microsoft/TypeScript/commit/2ea6331ab151ddc5a1a76eac241f45db7b800f52) |
| [cf72ceb, Feb 2017](https://github.com/microsoft/TypeScript/commit/cf72ceb0933e0297ed9546cad3ae9def9916a114) | Compiler, 2.2.0 on parent 1 and 2.3.0 on the other trees | 0 | 0 | 2 | 0 | TS2346 for a missing argument and TS2304 for a removed Promise helper. The fix passed `reportErrors=true` to one call and `false` to the other. Rechecking all four trees with the merge's 2.3.0 compiler gave the same counts. [Upstream fix](https://github.com/microsoft/TypeScript/commit/11f58ea2f0c193780a660602bb040514c46f5fba) |

The 2014 migration changed the lookup implementation, return type and callers. The 2015 replacement was a variable that selected between two emitter implementations according to compiler options. Neither history demonstrates a declaration-only rename. The 2017 fix illustrates why type checking cannot decide which boolean to supply.

## Selection and verification

We searched public commit messages in `microsoft/TypeScript` for `"after merge"` and inspected six fixes from a 35-result page whose edits touched compiler or services source. Five directly followed two-parent merges. For each, we used the recorded parents and GitHub's merge base to run Git's ordinary three-way merge. Four returned status 0 and the exact recorded **whole-repository tree ID**. The fifth returned five textual conflicts. The remaining candidate directly followed a single-parent squash. This deliberately failure-enriched sample measures reproducibility of selected failures. It provides no estimate of their frequency across all merges. [Conflicting candidate](https://github.com/microsoft/TypeScript/commit/83b4cbb2d852c19665a33fcd3c8e3ca1389df1e6) · [Squash candidate](https://github.com/microsoft/TypeScript/commit/343343414216c290cd68534ff50e39ee9beecb10)

We restored the tracked component sources, bundled compiler, declarations and diagnostic generator from each recorded revision in temporary directories. For 2015–2017 we compiled the checked-in `src/compiler/tsconfig.json`. The 2014 services target predates tsconfig. We rebuilt its compiler and services using the source lists and release flags in the repository's `Jakefile`, including its assembled `lib.d.ts`. We counted emitted diagnostics as well as checking exit codes. The 2015 compiler returned status 0 even for its twelve errors. [2014 build inputs](https://github.com/microsoft/TypeScript/blob/1667894ec6f095ab7282c7bbee12b5248c726788/Jakefile) · [2015 project](https://github.com/microsoft/TypeScript/blob/1349a196a0c4ffca082969341e260deb6c902261/src/compiler/tsconfig.json)

### Reproduce the property-copy regression

This example checks the merge tree, both parents, the merge, and its recorded fix. It uses Git with `merge-tree --write-tree` support, Node.js and a temporary directory. The original compiler emits files there. We ran it with Git 2.54.0 and Node 26.13.1.

```sh
set -eu
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
git init -q "$scratch/ts"
cd "$scratch/ts"
git remote add origin https://github.com/microsoft/TypeScript.git
m=48bd560dd189d851779b576faad56c6f57564610
p1=dd8ed656e7d0537a4740fcc77ba598b8e50486fb
p2=ee39c4e8d4f6555fc6516f728570cb1a763b7a3c
base=4db144811da4b1149024709b32e73b56c3b18be8
fix=2ea6331ab151ddc5a1a76eac241f45db7b800f52
git fetch --filter=blob:none --depth=1 origin "$m" "$p1" "$p2" "$base" "$fix"
tree=$(git merge-tree --write-tree --merge-base="$base" "$p1" "$p2")
test "$tree" = "$(git rev-parse "$m^{tree}")"
git sparse-checkout set src/compiler scripts lib
for rev in "$p1" "$p2" "$m" "$fix"; do
    git checkout -q --detach "$rev"
    # Transpile this revision's diagnostic generator and run it with its own host.
    node -e 'const fs = require("fs"); const ts = require("./lib/typescript.js");
      ts.sys.args = ["src/compiler/diagnosticMessages.json"];
      eval(ts.transpile(fs.readFileSync("scripts/processDiagnosticMessages.ts", "utf8")));'
    status=0
    node lib/tsc.js -p src/compiler > "$scratch/check.log" 2>&1 || status=$?
    if [ "$rev" = "$m" ]; then
        test "$status" -eq 2
        test "$(grep -c 'error TS' "$scratch/check.log")" -eq 2
        test "$(grep -c "TS2339: Property 'wasReferenced'" "$scratch/check.log")" -eq 2
    else
        test "$status" -eq 0
        test ! -s "$scratch/check.log"
    fi
    echo "$rev: compiler exit $status"
done
```

## Current TSRS on recorded trees

We ran `typesmith repair --project src/compiler/tsconfig.json --check --json` on each available historical compiler project using TSRS 7.1.0-beta.tsrs8, with the required generated diagnostic maps present. Typesmith’s prototype returned `unresolved` on all twelve revisions. After compiler-option failures were assigned a distinct exit status, all twelve returned `error` on stderr and exit 2. The underlying TSRS diagnostic counts were identical between the two runs.

| Historical project | Parent 1 | Parent 2 | Merge | Fixed tree | Interpretation |
| --- | ---: | ---: | ---: | ---: | --- |
| 2015 | 1,482 | 1,476 | 1,488 | 1,476 | TS5023 rejects the old `out` option. The twelve merged `emitNode` errors reappear against a large modern-checker baseline. |
| 2016 | 3,188 | 3,076 | 3,187 | 3,185 | TS5023 rejects `out` here too. Both `wasReferenced` errors appear only in the merge. Total counts obscure the regression. |
| 2017 | 2 | 2 | 2 | 2 | TS5108 and TS5102 reject `target=ES5` and `outFile` before the original errors appear. |

The fourth historical target has no project file for the current CLI. These runs leave all checked-in configuration and TypeScript source intact. They establish how the current command responds to those projects. The historical compiler runs above establish which diagnostics the merges actually introduced.

As a contemporary negative control, we checked the complete `packages/system/tsconfig.json` project of xyflow at both parents of `867023d` and at its merge. This PR changed graph traversal in `packages/system/src/utils/graph.ts`. Git reproduced the exact recorded tree. Official TypeScript 6.0.3 reported zero errors in all three trees, and Typesmith with the same TSRS version returned `clean` three times. We used the same installed dependency tree for these checks. Its lockfile matches the merge and first parent, while the second parent records an older lockfile. [xyflow merge and parents](https://github.com/xyflow/xyflow/commit/867023dd8a1f6b130281f7c5ce7e58b189394f1e)
