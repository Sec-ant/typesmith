# Repair after a clean merge

A developer checks out the merge candidate that CI will test. With the dependencies installed, they can preview a local patch, apply it, or use the same decision as a CI gate. The first rule addresses an API migration with evidence in Git history.

## Diagnosis and scope

| Severity | Observation | Consequence for repair |
| --- | --- | --- |
| High | Two individually healthy parents can merge without text conflicts while leaving a new consumer pointing to a missing module. Public replay checks both parents, the resulting merge and the replacement with two compilers. | Diagnose the checked-out result. Read the other consumers changed on the migration branch to recover a destination. |
| High | Two branches can add the same object key with different values. Removing either definition can make the compiler green and change behavior. | Report TS1117 with its original location. The developer selects the intended behavior. |
| High | Two consumers can demonstrate different destinations for the same imported names. Both choices may type-check. | Require one destination and verify the entire proposed edit set before offering a patch. |
| Medium | Repository roots can contain solution configs with zero root files. A successful single-project invocation can skip the project the developer meant to check. | Expand the selected tsconfig with TSRS and require root files. Existing referenced projects supply their built declarations. |
| Medium | A temporary checkout can see a different set of generated files, symlinks and installed workspace packages. | Mirror the working tree and reproduce the original diagnostic set before checking the edited copy. |

## Evidence for a single edit

Suppose a package already contains `import { read } from '@demo/old'`. One branch changes that existing import to `@demo/new`. Independently, the other branch adds a consumer using `@demo/old`. The common ancestor and the migrating parent lack the new consumer's stale declaration. Exactly one parent contains it.

1. Locate the TS2307 module literal or the TS2305 imported binding using TSRS's one-based UTF-16 location and the TypeScript syntax tree. Capture only explicit, static named imports from an ordinary source file. Quote style, alias spelling and local code stay intact.
2. In the migration parent, find an existing peer file that lost the old import and gained the new one. Across those two declarations, the imported names, local bindings and type/value kinds must match. The peer must supply every name in the broken import. The merged tree must retain this migration.
3. For package imports, the consumer and peer must share the nearest package.json, nearest tsconfig.json and sequence of ancestor node_modules directories. A relative specifier on either side requires a peer in the same directory. Reject multiple destinations, a missing merge base, an edited target, or any diagnostic the rule cannot attribute.
4. Type-check the working tree. For a repairable case, mirror it into a temporary directory with generated inputs and dependency links, reproduce the baseline errors, then check the combined edit set. A healthy candidate produces a unified patch. The write path checks the revision and edited files again and asks Git to apply the patch without staging.
5. Treat unresolved cases and operational failures separately. The original diagnostics let a developer find the error on disk. CI can distinguish a required change (1) from an incomplete check (2).

Clean projects take a single project check. Unsupported diagnostics return before history search or snapshot creation. For repairable cases, the cost includes three checks, Git object reads and a traversal of the installed working tree. The replay records wall time for the whole command.

Two green programs can have different runtime behavior. The rule uses migration evidence to select imports; the final type check covers the selected project's roots under its installed configuration. It does not rebuild all project references or certify downstream/runtime behavior. Files outside the repository and concurrently changing dependencies can also affect a check. Use a stable candidate checkout and run its ordinary project tests.

## Functional requirements and design parameters

| ID | Functional requirement | Design parameter |
| --- | --- | --- |
| 1 | Represent compiler errors for all consumers | `model` defines the diagnostic with its file, code and source location |
| 2 | Read the checked-out revision, parentage and file contents | `git` reads Git objects and applies patches to the worktree |
| 3 | Observe a project's actual type errors without generated output | `checker` invokes TSRS and decodes its diagnostics |
| 4 | Identify editable TypeScript literals at compiler locations | `rewrite` parses named imports and maps UTF-16 positions to UTF-8 spans |
| 5 | Recover a unique destination from the two histories | `recovery` compares the base, both parents and merged peer imports |
| 6 | Offer only a complete, verified edit set | `ops` composes checks, isolated preview and conditional application |
| 7 | Expose repair to developers and CI | `typesmith-cli` maps options and outcomes to text, JSON and exit status |

A row depends on the design parameters marked in that row. Diagonal cells identify the owner. Crosses below the diagonal are direct implementation dependencies.

| FR / DP | 1 model | 2 git | 3 checker | 4 rewrite | 5 recovery | 6 ops | 7 cli |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 1 Diagnostics | ● | | | | | | |
| 2 Git access | | ● | | | | | |
| 3 Type checking | × | | ● | | | | |
| 4 Source spans | × | | | ● | | | |
| 5 History attribution | | × | | × | ● | | |
| 6 Verified repair | × | × | × | × | × | ● | |
| 7 Command | | | | | | × | ● |

![Actual Rust dependencies. Arrows point from a caller to a lower layer.](diagrams/typesmith-architecture.svg)

The scanner reports ten cross-layer edges and zero violations. Its regression test exercises nested imports, renamed root exports and macro paths.

The implementation lives in `crates/typesmith/src/`; `ops/mod.rs` owns the public workflow and its preview helpers are private to that directory. `lib.rs` declares modules and re-exports the public contract. The binary lives in `crates/typesmith-cli/src/main.rs`.

`just architecture` parses the product's Rust sources with syn, resolves nested imports and root re-exports to defining layers, and checks that every cross-layer edge descends. The Git, checker and syntax layers have equal rank and may not depend on one another. The verifier also reports file sizes, repeated filenames and single-file module directories. The public replay and CLI tests exercise the contract independently of this structural check.

## Correspondence with Locksmith

| Locksmith | TypeSmith |
| --- | --- |
| `repair [REF]` recovers the already-merged lockfile using Git evidence | `repair [REF]` checks the selected project in the checked-out revision and recovers import migrations |
| Healthy input stays byte-for-byte intact | A green project returns immediately; preview and checks leave source bytes untouched |
| `--diff`, `--check`, `--write`; unresolved evidence blocks output | Same modes and exit classes; the default output is a patch because a repair can span files |
| Library workflow, separate Rust CLI, Just recipes and package checks | Core Rust API, separate CLI, Just recipes, crate and native binary verification |
| pnpm merge driver, registry resolution, convergence and Node bindings | The prototype ships the Rust library and the repair CLI. The Git merge driver operates on single-file conflicts; TypeScript checking needs the assembled project and its dependencies. |

See [public and historical replay measurements](experiments.md) for coverage and limits.
