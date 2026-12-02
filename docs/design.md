# TypeScript merge diagnosis and repair

A developer can check a prospective merge before updating a branch, or repair the commit already checked out by CI. Both paths need the selected project, the compiler options actually in effect and its installed declarations. The same checker also serves a developer running a standalone validation.

## Diagnosis

| Severity | Evidence | Design consequence |
| --- | --- | --- |
| High | Two historical clean merges moved a named import on one side while the other side added a caller. Their focused projects reproduced TS2307 and the later human edit cleared it. [Incident replays](experiments.md) | Use the common ancestor and both parents to attribute the stale import and identify an observed migration. |
| High | Two identically typed providers can return different values. The ESM/CommonJS and inherited-alias controls point to different implementations at runtime. [Module resolution controls](coverage.md) | Require one migration in a compatible resolution context. Check its survival in the merged source and verify all edits together. |
| High | An actual merge introduced three duplicate empty-object defaults. Keeping the last insertion instead of the first changes the order observed by `Object.keys`. A different-value control requires a product decision. [Historical object replay](corpus.md) · [Runtime controls](coverage.md) | Remove later equivalent, inert definitions only from supported ordinary objects. Retain the first key, its value and its position. |
| High | In a Tovu merge, one parent added a string argument and the other narrowed the same function to a record. Its former implementation showed exactly which property held the string. A separate caller could already supply an object. [Tovu evidence](corpus.md) | Require the provider's removed normalization, an independently migrated peer call, and a proven scalar at the failing argument. |
| High | A local variable with the new name can capture a renamed reference while preserving its type. [Symbol controls](experiments.md) | Require TSRS to reproduce the donor's edit and then reverse the proposed rename on the other parent. |
| High | Four historical compiler and services merges had clean parent builds and type errors in the exact Git merge tree. Their fixes restored omitted behavior, adapted calls or chose application-specific values. [Original projects and fixes](public-history.md) | Return diagnostics for API and behavioral changes that the available rules cannot resolve. A green type check alone cannot select the intended fix. |
| Medium | An empty solution project can appear green. A mirror can select different files, omit generated inputs or resolve a workspace link into the caller. [Configuration and dependency cases](coverage.md) | Require a checkable project and reproduce its root set and diagnostics in the repair mirror. Reject repairs against external roots and detect untracked sources and inherited configuration inputs. |

## How a proposed repair is verified

1. **Select the input.** `validate` checks the given project without Git. Its explicit `--build` mode starts the native solution builder at the chosen config, traverses references, respects each project's `noCheck` and writes configured outputs and incremental state. `repair` checks the selected revision in its installed worktree. `merge` resolves both revisions, uses Git to form a candidate in a disposable local clone and reports textual conflicts before invoking TSRS. It checks compatibility before reusing installed dependencies and reports a candidate with Git submodules as incompatible.
2. **Identify the error.** The checker expands the real configuration, requires root sources and captures diagnostics without normal compiler output files. Oxc parses the TypeScript source. Diagnostic positions in UTF-16 map to byte ranges in the original text, including a leading BOM and ECMAScript line endings.
3. **Produce one edit set.** A repair requires two parents and a unique merge base. For a named import, exactly one parent introduced the stale declaration. The other must show a matching migration of explicit named bindings in a peer selected among the configured project roots. A relative import requires a peer in the same directory. Package imports require compatible package, tsconfig, module mode and dependency contexts. Config or package changes that invalidate the donor’s resolution policy prevent the edit. Typesmith checks TSRS’s resolution trace in the patched project and a separate checkout of the migrating parent. The imports must resolve to the same repository-relative physical source or declaration path. Explicit type-only imports can use declarations. For a value import both the historical witness and final caller must select the physical executable provider. The named bindings must have concrete function, class or variable declarations in both provider snapshots. A local export alias may refer to one of those declarations. A change to the package boundary or its module mode prevents accepting the witness. When composing a module edit with an argument edit, Typesmith resolves the final call binding and compares it to the implementation that supplied the argument conversion.
4. **Check duplicates locally.** For TS1117 the containing object must match uniquely in the merge and both parents by its enclosing binding or default export, its position, and its other members. When several keys are duplicated in one object, Typesmith matches the object once with those keys excluded. Each parent must supply each key exactly once with the same inert value. Every merged occurrence must use the same source text for a supported inert expression, such as a literal or empty object. The edit keeps the first definition. Computed keys, spreads, getters, methods, `__proto__`, differing values and calls prevent this rewrite.
5. **Replay a symbol rename.** One parent must have changed existing TypeScript files solely by renaming one symbol. TSRS's language server must reproduce the exact Git changes on the common ancestor. On the other parent it opens the affected documents, queries their actual project and checks the declaration at each edit. A referenced custom leaf is eligible when TSRS selects it and the other projects in the enclosing graph do not share the edited files. Value imports need a matching runtime implementation. An object-member read needs a traceable object whose corresponding key also moves. Applying the inverse rename must restore every affected file byte for byte. This detects a type-correct use that would bind to an unrelated declaration after renaming.
6. **Trace an argument conversion.** Oxc checks the old exported function's first statement for an explicit `typeof` test that extracts a scalar or reads a specific property. The replacement parameter must destructure the same property at the same position. The remaining declaration and function body must match. Uses of the original argument, writes to the normalized binding or dependencies in parameter defaults can invalidate the proof. A real peer in the migrating parent must wrap the same argument while preserving the other arguments. TSRS resolves the imported provider across revisions. The peer shares the caller’s module spelling and resolution scope. For each revision, Typesmith compares the traced TypeScript provider to the relative path or package runtime entry from the importer’s directory. An explicit type condition, a divergent runtime target, a compiler-only alias or competing source files prevent this inference. The new caller must use an independently recognized scalar literal at the TS2345 diagnostic.
7. **Verify and publish.** Disjoint import, property and argument edits use byte offsets from the same original file. Overlapping proposals are rejected. A worktree repair reproduces the roots and original diagnostics in a mirror before checking all edits. A prospective merge checks its already isolated Git candidate. Remaining diagnostics reject the whole edit set. A worktree write rechecks the revision and tracked inputs, stages replacements with the original permissions and rolls back earlier replacements on ordinary publication failures. A tree export stores a verified Git object. Pause other editors or fixers that write these targets during `--write`. A process outside Typesmith can change a file between its final check and rename. Failed rollback reports the path of the retained original backup. Process termination between individual renames can leave a partial write.

When untracked files exist and the project may use `extends`, Typesmith asks TSRS or native TypeScript 7 for the files read by its configuration parser. For classic npm `tsc` it uses the config parser shipped alongside the selected executable. The check intersects these reads, including symlink path components, with Git's untracked files. This covers the selected package config and absolute paths back into the checkout. Ignored installed dependencies retain their normal resolution semantics.

A CLI-only checker without configuration-read reporting can verify an unambiguous chain of relative configs inside a disposable copy. Typesmith expands the project before and after removing untracked files and checks config diagnostics there. This fallback reuses an edit's verification copy and creates one copy for an otherwise clean check. Absolute, package or otherwise untraceable inheritance in this fallback produces an unresolved result when untracked files are present.


The checker validates the selected project. Referenced projects can supply existing declaration files, and a modern checker may reject legacy compiler options. Reproducing an old regression can require its original compiler. Standalone validation, prospective tree verification and the application’s runtime tests each answer a different question.

## Functional requirements and design parameters

The functional requirements (FRs) describe observable responsibilities. The design parameters (DPs) give each responsibility one owner.

| ID | Functional requirement | Design parameter |
| --- | --- | --- |
| 1 | Report diagnostics and complete repair outcomes | `model.rs` defines shared diagnostic and repair result types. |
| 2 | Read history and build or export exact Git trees | `git/` owns repository access, candidate construction and object transfer. |
| 3 | Observe compiler inputs, diagnostics, symbol bindings and build results | `checker/` drives TSRS project checks, solution builds, resolution traces and language-server renames. |
| 4 | Identify supported source edits at compiler locations | `rewrite/` maps coordinates to syntax, locates imports and redundant properties, and checks call bindings and provider argument normalization. |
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
