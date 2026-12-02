# TypeScript merge diagnosis and repair

A developer can check a prospective merge before updating a branch, or repair the commit already checked out by CI. Both paths need the selected project, the compiler options actually in effect and its installed declarations. The same checker also serves a developer running a standalone validation.

## Diagnosis

| Severity | Evidence | Design consequence |
| --- | --- | --- |
| High | Two historical clean merges moved a named import on one side while the other side added a caller. Their focused projects reproduced TS2307 and the later human edit cleared it. [Incident replays](experiments.md) | Use the common ancestor and both parents to attribute the stale import and identify an observed migration. |
| High | Two identically typed providers can return different values. The ESM/CommonJS and inherited-alias controls point to different implementations at runtime. [Module resolution controls](coverage.md) | Require one migration in a compatible resolution context. Check its survival in the merged source and verify all edits together. |
| High | An actual merge introduced three duplicate empty-object defaults. Keeping the last insertion instead of the first changes the order observed by `Object.keys`. A different-value control requires a product decision. [Historical object replay](corpus.md) · [Runtime controls](coverage.md) | Remove later equivalent, inert definitions only from supported ordinary objects. Retain the first key, its value and its position. |
| High | Four historical compiler and services merges had clean parent builds and type errors in the exact Git merge tree. Their fixes restored omitted behavior, adapted calls or chose application-specific values. [Original projects and fixes](public-history.md) | Return diagnostics for API and behavioral changes that the available rules cannot resolve. A green type check alone cannot select the intended fix. |
| Medium | An empty solution project can appear green. A mirror can select different files, omit generated inputs or resolve a workspace link into the caller. [Configuration and dependency cases](coverage.md) | Require a checkable project and reproduce its root set and diagnostics in the repair mirror. Reject repairs against external roots and detect untracked source inputs consumed by the project. |

## How a proposed repair is verified

1. **Select the input.** `validate` checks the given project without Git. `repair` checks the selected revision in its installed worktree. `merge` resolves both revisions, uses Git to form a candidate in a disposable local clone and reports textual conflicts before invoking TSRS. It checks compatibility before reusing installed dependencies and reports a candidate with Git submodules as incompatible.
2. **Identify the error.** The checker expands the real configuration, requires root sources and captures diagnostics without normal compiler output files. Oxc parses the TypeScript source. Diagnostic positions in UTF-16 map to byte ranges in the original text, including a leading BOM and ECMAScript line endings.
3. **Produce one edit set.** A repair requires two parents and a unique merge base. For a named import, exactly one parent introduced the stale declaration. The other must show a matching migration of explicit named bindings in a peer selected among the configured project roots. A relative import requires a peer in the same directory. Package imports require compatible package, tsconfig, module mode and dependency contexts. Config or package changes that invalidate the donor’s resolution policy prevent the edit. Typesmith checks TSRS’s resolution trace in the patched project and a separate checkout of the migrating parent. The imports must resolve to the same repository-relative physical source or declaration path. A declaration file can still describe more than one runtime implementation.
4. **Check duplicates locally.** For TS1117 each parent’s file must contain the key without a duplicate by that name. Every merged occurrence must use the same source text for a supported inert expression, such as a literal or empty object. The edit keeps the first definition. Computed keys, spreads, getters, methods, `__proto__`, differing values and calls prevent this rewrite.
5. **Verify and publish.** A worktree repair reproduces the roots and original diagnostics in a mirror before checking all edits. A prospective merge checks its already isolated Git candidate. Remaining diagnostics reject the whole edit set. A worktree write rechecks the revision and tracked inputs, stages replacements with the original permissions and rolls back earlier replacements on ordinary publication failures. A tree export stores a verified Git object. Pause other editors or fixers that write these targets during `--write`. A process outside Typesmith can change a file between its final check and rename. Failed rollback reports the path of the retained original backup. Process termination between individual renames can leave a partial write.

The checker validates the selected project. Referenced projects can supply existing declaration files, and a modern checker may reject legacy compiler options. Reproducing an old regression can require its original compiler. Standalone validation, prospective tree verification and the application’s runtime tests each answer a different question.

## Functional requirements and design parameters

The functional requirements (FRs) describe observable responsibilities. The design parameters (DPs) give each responsibility one owner.

| ID | Functional requirement | Design parameter |
| --- | --- | --- |
| 1 | Report diagnostics and complete repair outcomes | `model.rs` defines shared diagnostic and repair result types. |
| 2 | Read history and build or export exact Git trees | `git/` owns repository access, candidate construction and object transfer. |
| 3 | Observe a configured project’s roots and type errors | `checker/` drives TSRS and interprets its configuration and diagnostic output. |
| 4 | Identify supported source edits at compiler locations | `rewrite/` maps coordinates to syntax and locates named imports or redundant properties. |
| 5 | Attribute a module migration to a branch | `recovery/` compares history and resolution policy to select a unique destination. |
| 6 | Verify all proposed edits and publish a checked result | `engine/` plans repairs, mirrors inputs, renders patches and applies verified bytes. |
| 7 | Offer standalone validation, post-merge repair and prospective merge | `ops/` supplies the three public workflows and selects their input and output targets. |
| 8 | Expose the workflows to developers and CI | `typesmith-cli` parses commands, formats outcomes and sets exit statuses. |

Each diagonal cell marks the owning DP. An × marks a direct Rust dependency on another owner. Empty cells above the diagonal mean each implementation can call only a lower layer. Git, checking and rewriting are independent peers.

| FR / DP | 1 model | 2 git | 3 checker | 4 rewrite | 5 recovery | 6 engine | 7 ops | 8 CLI |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 1 Outcomes | ● | | | | | | | |
| 2 Git trees | | ● | | | | | | |
| 3 Project checking | × | | ● | | | | | |
| 4 Source edits | × | | | ● | | | | |
| 5 Migration evidence | | × | | × | ● | | | |
| 6 Verified repair | × | × | × | × | × | ● | | |
| 7 Workflows | × | × | × | | | × | ● | |
| 8 CLI | × | | | | | | × | ● |

![Rust module dependency graph. Each arrow points from the caller to the layer it uses.](diagrams/typesmith-architecture.svg)

The library modules above live in `crates/typesmith/src`. Its `lib.rs` declares modules and re-exports the public API. The CLI in `crates/typesmith-cli/src` uses that facade. Workflow consumers call `validate`, `repair` or `merge` and receive typed outcomes. The shared engine lives below the workflow facade.

`just architecture` parses all product Rust sources with `syn`, expands grouped imports, tracks scoped aliases, scans paths inside macro arguments and resolves facade re-exports to defining layers. It compares the matrix and SVG edges to the source graph, checks each diagonal owner and rejects entries above the diagonal. The current graph has 15 cross-layer edges and zero violations. The verifier also reports repeated source filenames, single-file module directories and files above 500 lines. Its parsed-source tests exercise chained aliases, nested `super` paths in macros, grouped `self` re-exports and block and module shadowing.

Locksmith’s repair, merge, validation and packaging choices provide the family conventions. A lockfile resolver can reconstruct one pinned dependency artifact. A TypeScript interface can describe many different runtime values. The correspondence report records which safeguards transfer to source code and which capabilities belong to the lockfile format. [Locksmith correspondence](locksmith-parity.md)
