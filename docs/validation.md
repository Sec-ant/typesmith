# Validate a TypeScript project

`typesmith validate` checks one installed TypeScript project with TSRS. Run it before a merge, in CI, or while editing a package. It works outside Git and checks the files on disk, including uncommitted edits and imported declarations.

```sh
typesmith validate
typesmith validate -p packages/app/tsconfig.json --json
typesmith validate -p packages/app --checker ./node_modules/.bin/tsrs
```

The default project is `tsconfig.json` in the working directory. The default checker is `tsrs` on `PATH`. Paths supplied with `--project` and `--checker` are relative to the working directory. The default validation mode checks one project's own root files and imports against declarations already on disk.

## Build a project-reference graph

If the project's normal command is `tsc --build tsconfig.tsserver.json`, select the same configuration and enable build mode.

The native builder accepts a directory or an explicit filename ending in lowercase `.json`. JSON with comments is valid inside that file. Single-project validation also accepts explicitly named files such as `settings.jsonc`.

```sh
typesmith validate --build -p tsconfig.tsserver.json
typesmith validate --build -p packages/app --json
typesmith validate --build -p tsconfig.tsserver.json --checker ./node_modules/.bin/tsc
```

This runs TSRS's native solution builder. It follows nested project references, orders shared dependencies before their dependents, and writes each project's configured JavaScript, declarations, maps and incremental build information. Changes to a dependency's declarations can trigger fresh checks of several consumers. Build outputs may change even when another package reports type errors. Each project's `noCheck` setting applies. A project configured to skip type checking can build successfully with errors that default single-project validation will report.

A solution entry point can contain only `files: []` and `references`. A project that selects neither sources nor referenced projects is a configuration error. Both modes use the following exit codes.

In the reference-graph regression, two packages depend on one shared project. One reference names a directory and the other names a config file. Both official TypeScript 5.9.3 and TSRS passed cold and warm builds. Changing the shared export from a number to a string while retaining its old declaration produced TS2322 in both consumers on the next build. Restoring the numeric export made both builders pass again.

| Exit | Without `--json` | With `--json` |
| --- | --- | --- |
| 0 | Silent success | `{"status":"valid"}` on stdout |
| 1 | Type diagnostics on stderr | `{"status":"invalid","diagnostics":[…]}` on stdout |
| 2 | Configuration, checker, or execution error on stderr | `{"status":"error","message":"…"}` on stderr |

Each type diagnostic includes the compiler code and full message. File diagnostics also carry a path and one-based line and column. For example, assigning a string to a number produces TS2322 and exit 1. An incompatible NodeNext configuration produces TS5110 and exit 2.

### Two production entry points

Two packages in an installed TypeScript monorepo run `tsc --build tsconfig.tsserver.json` in their own build scripts. Their ordinary `tsconfig.json` files select only 9 and 17 root files respectively. Both small projects passed. Each build config inherits workspace settings, uses bundler resolution, custom conditions and composite references, and disables source-of-project-reference redirects.

| Installed checkout and mode | Package A | Package B |
| --- | ---: | ---: |
| Single project, build config, macOS: roots / direct references | 213 / 76 | 2,083 / 225 |
| Single project: diagnostics from workspace tsc, TSRS and Typesmith | 16 each | 331 each |
| Solution build, second checkout, Linux: roots / direct references / projects in graph | 213 / 76 / 284 | 2,070 / 225 / 344 |
| Solution build: workspace TypeScript 7.0.2, direct and through Typesmith | 1 each | 0 each |
| Solution build: TSRS 7.1.0-beta.tsrs8, direct and through Typesmith | 191 each | 211 each |
| Independent solution build: official TypeScript 7.1.0-beta | 191 | 211 |

The single-project runs used existing declarations and fresh temporary build information. Missing reference outputs (TS6305) accounted for 3 and 108 of their errors respectively. In the solution experiment each command began with the same installed dependencies and existing build outputs, in its own writable overlay on a read-only copy of the checkout. The two environments used different revisions. For each Linux entry point the direct compiler and Typesmith agreed on every diagnostic's file, line, column, code and message. Official TypeScript 7.1.0-beta reproduced every TSRS diagnostic in both graphs. Forcing each native builder to rebuild every project also reproduced its original diagnostic set on both graphs. This isolates the installed 7.0.2 versus 7.1 beta version difference on these entries. TS5088 and TS2883 in declaration generation account for much of that difference. For a gate that needs the same answer as the repository's CI, pass both its actual build config and its pinned compiler.

## What a single-project check costs

In default mode, healthy projects and ordinary source errors take two TSRS processes. The first expands the actual project configuration, including inherited options and file globs. This catches solution configs with zero roots and rejects compiler trace and CPU profile outputs. The second type-checks the project with emit disabled and a fresh temporary build-info path, preserving existing declaration files and incremental state. If TSRS reports an error without a source location, a program listing checks whether the configuration itself failed. An invalid inherited `jsxFactory` (TS5067) exits 2. A missing global type in a `noLib` project (TS2318) exits 1.

The table reports median wall time in milliseconds. Each measurement includes process startup. The benchmark warms each tool once, rotates their order and measures nine fresh processes per tool. All three must agree on success or the expected diagnostic codes for every run. The filesystem cache is warm. Direct compiler runs also disable emit and receive a fresh build-info path. The CLI uses the same TSRS executable measured in the adjacent column.

| Project | Official TypeScript | Entry point | tsc | TSRS | Typesmith validate |
| --- | --- | --- | ---: | ---: | ---: |
| `@xyflow/system`, valid | 6.0.3 (installed in this workspace) | npm launchers | 729.1 | 70.5 | 123.4 |
| `@xyflow/system`, valid | 5.9.3 | npm launchers | 677.0 | 72.4 | 123.1 |
| `@xyflow/system`, injected TS2322 | 5.9.3 | npm launchers | 664.9 | 71.9 | 123.2 |
| `@xyflow/react`, valid | 5.9.3 | npm launchers | 1031.1 | 106.4 | 160.7 |
| Two files, valid | 5.9.3 | npm launchers | 116.0 | 47.9 | 98.9 |
| Two files, TS2322 | 5.9.3 | npm launchers | 117.3 | 47.5 | 96.0 |
| `@xyflow/system`, valid | 7.0.2 | npm launchers | 115.2 | 68.8 | 120.9 |
| `@xyflow/system`, injected TS2322 | 7.0.2 | npm launchers | 114.1 | 69.6 | 124.3 |
| `@xyflow/react`, valid | 7.0.2 | npm launchers | 218.3 | 104.5 | 162.9 |
| `@xyflow/system`, valid | 7.0.2 | native executables | 82.9 | 36.5 | 54.7 |

For the installed system package, Typesmith took about one sixth of the workspace compiler's 729 ms. TypeScript 7.0.2 has a native compiler. With npm launchers, the two commands had similar times on the healthy system package. A second nine-run series measured 135.5 ms for tsc and 134.2 ms for Typesmith, reversing the small difference in the table. On the larger React package Typesmith finished about 55 ms before tsc in both series. Using the native executables from both npm distributions removes Node launcher startup. On the system package this reduced Typesmith's median to 55 ms. Direct TSRS had the lowest median in every row.

The installed project has 53 configured roots in `@xyflow/system` and 127 in `@xyflow/react`. The system config uses strict checking, bundler module resolution and installed Node and D3 types. Its invalid case copies the package, uses the same installed dependencies and adds one string-to-number assignment to `src/index.ts`. The small fixtures import a numeric type from a second file and assign either a number or a string. Measurements used an Apple M3 Pro with 12 CPU cores and 36 GiB RAM, macOS 27.2.1, Node 26.13.1, an optimized Rust 1.100.1 binary and TSRS `7.1.0-beta.tsrs8`. [Measured React Flow revision](https://github.com/Sec-ant/react-flow/tree/c7a19b8ab289ad6fc865a657ac3e4f6ce45731aa)

Run the benchmark from the Typesmith checkout with the installed project's config and the compiler executables to compare. For a project with exactly one TS2322, add `--error 2322`. The script prints each sample as well as the median.

```sh
cargo build --release --locked -p typesmith-cli
python3 -B scripts/validate_bench.py \
  --project /path/to/react-flow/packages/system/tsconfig.json \
  --tsc /path/to/react-flow/node_modules/.bin/tsc \
  --checker /path/to/node_modules/.bin/tsrs \
  --typesmith target/release/typesmith
```

## Incremental build information

A separate experiment ran native TSRS against a temporary copy of the 53-root package. Median times across nine rounds were 43.8 ms without reuse, 47.8 ms when writing a new incremental file and 34.0 ms when reusing a warm 140,080-byte file.

To check invalidation, the experiment changed an imported transitive declaration from `number` to `string`. A warm check reported TS2322 and became clean after the change was reverted. Changing `allowUnreachableCode` from true to false then produced TS7027. Warm and fresh checks agreed on the complete diagnostics in each state. The observed warm saving was about 10 ms on this package. Typesmith currently keeps its build information temporary, so independent runs do not share cache files.
