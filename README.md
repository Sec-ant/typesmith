# TypeSmith

TypeSmith repairs stale TypeScript imports after a text-clean Git merge. One branch moves an API and updates its consumers. A second branch adds a consumer at the old path. Git combines both changes successfully, then the merged project fails type checking.

`typesmith repair` reads the merge parents for evidence of the intended module, edits only the import string, and runs TSRS on the candidate. When the history leaves a choice or the project still has errors, the command returns the original diagnostics for a developer to resolve.

## Run it

Install the Rust CLI from this checkout with `just install` (Rust 1.89 or later). Check out the merge commit with both parents and their merge base available. Install the project's usual dependencies and make the TSRS executable available on PATH. The replay suite uses TSRS `7.1.0-beta.tsrs8`. To install that checker on PATH, run `npm install --global tsrs@7.1.0-beta.tsrs8`. [TSRS upstream](https://github.com/oxc-project/tsrs)

```sh
typesmith repair --project packages/editor/tsconfig.json --diff
typesmith repair --project packages/editor/tsconfig.json --write
typesmith repair --project packages/editor/tsconfig.json --check --json
```

The default project is `tsconfig.json` in the current directory. Pick the package tsconfig that selects the affected source files. A solution-only config has no roots to check. If the package has project references, prepare their declarations as you would for a normal single-project check. An explicit checker path works with a project-local installation, for example `--checker ./node_modules/.bin/tsrs`. The optional positional Git ref defaults to `HEAD` and must resolve to the checked-out commit. This keeps the checker on the project's actual configuration and installed dependencies.

| Mode | Output | Exit |
| --- | --- | --- |
| Default or `--diff` | Unified patch on stdout. A healthy project produces empty output. | 0 for healthy or verified |
| `--check` | Silent in text mode when a verified patch is available or the project is healthy | 1 for a needed patch, 0 for healthy |
| `--write` | Apply the verified patch to working-tree files, leaving the index alone | 0 on success |
| Any mode with unresolved types | Original diagnostics on stderr, or a structured outcome with `--json` | 1 |
| Checker, configuration, Git or filesystem failure | Error on stderr | 2 |

`--json` returns the workflow outcome (`clean`, `repaired` or `unresolved`). A repaired outcome includes the unified diff and touched paths. Operational errors have status `error` on stderr.

## Which repairs qualify?

TypeSmith supports static named imports reported by TS2307 (missing module) or TS2305 (missing export). It checks the common ancestor, both parents, and the merged source. A peer consumer must demonstrate a matching move, and all matching evidence must lead to one destination. The replacement preserves aliases, formatting and surrounding code. The project must type-check with all proposed edits applied together.

Conflicting property values (TS1117), API signature changes, missing declarations and ambiguous destinations require human decisions. A diagnostic in an unrelated file also blocks a partial write. TypeScript checks the selected project's types. Runtime behavior and downstream consumers outside that project still need their own tests.

## Development

`just` lists the recipes. `just check` runs the Rust, architecture and packaging checks. `just replay` rebuilds actual two-parent Git histories and compares TSRS with the official TypeScript compiler. `just bench` repeats the public replay. Replay installs the pinned compilers in a temporary directory when `TSRS_BIN` and `TSC_BIN` are absent.

The workspace follows Locksmith's library and CLI layout. Cargo's package name is `es-typesmith` because `typesmith` already belongs to a different crate. The Rust library and the executable are both named `typesmith`.

Read the [design and layer contracts](docs/design.md) and the [replay results](docs/experiments.md).
