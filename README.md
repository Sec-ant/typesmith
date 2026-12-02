# Typesmith

Typesmith finds TypeScript errors that survive a text-clean Git merge. For example, one branch moves `read` to a different module and updates its callers. Another branch adds a caller at the old path. Both parents compile. Git merges them cleanly, and the new caller reports TS2307. Typesmith can recover the module path from the migration and check the proposed edit with TSRS.

## Run it

Install the Rust CLI from the checkout with `just install` (Rust 1.89+). The Git workflows require Git 2.45+ and local access to the relevant commits and blobs. Install the project's dependencies. Put TSRS on PATH or pass `--checker ./node_modules/.bin/tsrs`. The replay suite uses `tsrs@7.1.0-beta.tsrs8`, available through npm. [TSRS upstream](https://github.com/oxc-project/tsrs)

```sh
# Check a project in the current directory, including outside a Git repository.
typesmith validate --project packages/editor/tsconfig.json

# Build the project's normal solution entry point and its references.
typesmith validate --build --project tsconfig.tsserver.json

# Check a proposed merge between HEAD and feature/api without checking it out.
typesmith merge feature/api --project packages/editor/tsconfig.json

# On the checked-out merge commit, preview or apply its verified repairs.
typesmith repair --project packages/editor/tsconfig.json --diff
typesmith repair --project packages/editor/tsconfig.json --write
```

All commands default to the current directory’s `tsconfig.json`. For `validate --build`, pass the same config file or directory your project uses with `tsc --build`. To match an existing CI gate, use its pinned compiler as well, for example `typesmith validate --build -p tsconfig.tsserver.json --checker ./node_modules/.bin/tsc`. Two production build graphs produced different diagnostics on TypeScript 7.0.2 and 7.1 beta. A solution config can consist solely of references. For a single-project check, `repair`, or `merge`, select a config whose root files cover the affected package and supply any referenced declarations it needs. Specify `--ours REF` to change the first parent for `merge`. The optional positional ref for `repair` defaults to `HEAD` and must resolve to the checked-out commit.

| Command or mode | Result |
| --- | --- |
| `validate` | Check one project's roots, including in a `noCheck` project. Preserve files and build caches. Exit 0 if valid, 1 for type errors. |
| `validate --build` | Follow project references with the native incremental builder. Each project's `noCheck` setting applies. Write its configured outputs, including declarations and build info. Exit 0 on success, 1 for type errors. |
| `repair` or `merge`, default or `--diff` | Print a verified unified diff and exit 0. A clean project prints nothing. An unresolved result exits 1. A merge diff is relative to Git’s candidate tree. |
| `repair --check` or `merge --check` | Exit 0 when the selected project is clean. A required edit, unresolved types, a Git conflict or incompatible installation inputs exit 1. |
| `repair --write` | Apply all verified edits to working-tree files and keep the index intact. |
| `merge --write-tree` | Check that Git reproduces each edited file byte for byte on checkout, then store the verified tree and print its ID. The caller’s HEAD, index and worktree stay intact. |

Use `repair --write` when you have exclusive edit access to the target files. Typesmith coordinates its own writers. An editor or formatter that saves a file between the final comparison and the atomic rename can lose that save. Use `--diff` when other programs may be writing. If a later file fails and Typesmith detects a change during rollback, it leaves the changed file in place and reports the path to the original backup.

Use `--json` for a structured outcome on stdout. A rejected candidate can include its new diagnostics alongside the original ones. A failure to execute a check, read a configuration, or access the required Git objects exits 2 and writes an error to stderr. A prospective merge reuses a compatible installed dependency tree. A candidate containing a Git submodule returns `incompatible`. Initialize submodules on the merged checkout and run `repair` there. If the installation inputs change, prepare that checkout with its own dependencies.

## Which errors can it repair?

| Diagnostic | Evidence required for an edit |
| --- | --- |
| TS2307, missing module, or TS2305, missing named export | One parent introduces the stale named import. A peer in the other parent demonstrates one surviving destination under compatible resolution settings. TSRS must resolve the proposed import to the same source or declaration path as the historical peer. For a value binding, both callers must also select the same executable provider, which must define the named export. The edit changes only the module string. |
| TS1117, duplicate object-literal key | The same object in each parent contains the key exactly once. All merged occurrences use the same supported inert value. Removing later definitions must preserve the first insertion position and value. Spreads, computed members, accessors and effectful expressions require a developer’s decision. |
| Stale names after a symbol rename | TSRS must reproduce one parent's entire change by renaming a single declaration in the common ancestor. The language server must bind every changed use to the same declaration in the selected project. Overlapping reference projects, uncertain runtime exports and untraceable object properties retain diagnostics. Renaming back must recover the original source bytes. |
| TS2345, a scalar literal passed to a record parameter | The provider used to extract the same value from either a scalar or a named property. One parent moved that extraction into the parameter and updated a real caller. Typesmith can wrap a new scalar argument when it resolves to that function in the same scope. A competing JavaScript implementation or a package mapping to a different runtime target leaves the call unresolved. |

An argument conversion can be combined with a duplicate-key repair or an import migration erased from JavaScript. If the same repair also changes a runtime import, Typesmith returns all diagnostics and leaves the files untouched. The imported code may be a dependency of the adapted function.

Typesmith checks the selected project after applying the full edit set in isolation. An ambiguous new import, conflicting property values, a missing required argument or other unsupported diagnostics leave the project unresolved. Typesmith’s evidence covers the configured project and the proposed source edits. Run the project’s runtime tests and any downstream checks required by the change.

## Development

The workspace pairs a Rust library with a native CLI, following Locksmith. Cargo’s library package is `es-typesmith`. The Rust crate and executable are named `typesmith`.

- `just check` runs formatting, Clippy, rustdoc, unit and integration tests, doctests, layer verification and packaging.
- `just replay` checks Git histories with TSRS and official TypeScript. `just bench` repeats the replay five times.
- `just coverage` exercises synthetic semantic merges, including module resolution, declaration changes and object literals. The compiler suites install pinned compilers in a temporary directory unless `TSRS_BIN` and `TSC_BIN` are supplied.

The design records the functional requirements, module dependencies and checks before a write. The evidence reports distinguish complete historical builds, focused reproductions and synthetic controls. [Architecture](docs/design.md) · [Public historical builds](docs/public-history.md) · [Repository sampling](docs/corpus.md) · [Coverage](docs/coverage.md) · [Repair experiments](docs/experiments.md) · [Validation benchmark](docs/validation.md) · [Locksmith correspondence](docs/locksmith-parity.md)
