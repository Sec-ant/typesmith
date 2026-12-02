# Validate a TypeScript project

`typesmith validate` checks one installed TypeScript project with TSRS. Run it before a merge, in CI, or while editing a package. It works outside Git and checks the files on disk, including uncommitted edits and imported declarations.

```sh
typesmith validate
typesmith validate -p packages/app/tsconfig.json --json
typesmith validate -p packages/app --checker ./node_modules/.bin/tsrs
```

The default project is `tsconfig.json` in the working directory. The default checker is `tsrs` on `PATH`. Paths supplied with `--project` and `--checker` are relative to the working directory. For a solution with project references, select a package that has its own root files and supply the declarations its imports require. Validation checks the selected package in a single invocation of the type checker. Use your project's build command to generate referenced declarations.

| Exit | Without `--json` | With `--json` |
| --- | --- | --- |
| 0 | Silent success | `{"status":"valid"}` on stdout |
| 1 | Type diagnostics on stderr | `{"status":"invalid","diagnostics":[…]}` on stdout |
| 2 | Configuration, checker, or execution error on stderr | `{"status":"error","message":"…"}` on stderr |

Each type diagnostic includes the compiler code and full message. File diagnostics also carry a path and one-based line and column. For example, assigning a string to a number produces TS2322 and exit 1. An incompatible NodeNext configuration produces TS5110 and exit 2.

## What the check costs

Healthy projects and ordinary source errors take two TSRS processes. The first expands the actual project configuration, including inherited options and file globs. This catches solution configs with zero roots and rejects compiler trace and CPU profile outputs. The second type-checks the project with emit disabled and a fresh temporary build-info path, preserving existing declaration files and incremental state. If TSRS reports an error without a source location, a program listing checks whether the configuration itself failed. An invalid inherited `jsxFactory` (TS5067) exits 2. A missing global type in a `noLib` project (TS2318) exits 1.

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
