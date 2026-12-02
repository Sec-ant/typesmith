# Merge repair experiments

The unit of evaluation is a checkout with a known merge and an expected source edit. A passing type check alone cannot establish that a patch chose the intended provider. Each positive fixture specifies the expected file contents independently of the repair engine.

## Historical evidence

Two historical changes moved named imports to a different workspace package. Another branch added a caller while the old provider was still available. In both cases Git's built-in merge reproduced the recorded tree from the original parents. The repository also configured an external lockfile merge driver that required its prepared worktree. Running that driver from the bare repository failed in the first case. The tree comparison used a separate bare repository with the historical attributes and built-in drivers. The repair tests exercised the recorded TypeScript inputs.

For each incident we extracted the original statements from the ancestor, both parents, the merge and the human fix. The first projection included two migrated consumers from the affected package. The second included all 35 changed TypeScript consumers across the workspace and preserved their package boundaries. Sixteen of the 35 referenced the caller's module entry. The other 19 used a sibling entry from the same package. Three migrated callers in the affected package used the target entry. Each projection used minimal provider declarations and one leaf project configuration.

Both incidents use value imports. The early projections supplied compiler `paths` and minimal declarations. With the runtime check enabled, Typesmith leaves those projections unresolved. A second replay retained two peers from the first consuming package and three from the second, restored the recorded workspace package names, export entries and physical `.ts` or `.tsx` source paths, and linked each package into the installation. Node resolved each replacement to its recorded source path. TSRS and official TypeScript passed both parents, reported one TS2307 on each merged project and accepted the results after `repair --write`. The import bytes matched each human repair. A repeat with the full historical provider files preserved the same result. Their imported bindings were concrete exported functions or variables. The focused check suppressed diagnostics inside those two providers to omit their application dependencies. It still checked the consumers and the exported bindings. The complete applications and their runtime suites were outside this replay.

A third incident combined identical empty-object defaults introduced independently by both branches. Compiling the historical file in isolation produced zero TS1117 errors in either parent and three in the merge with each compiler. A separate projection reproduced all three complete object literals across five revisions. The current duplicate-property rule removed the later definitions. Both compilers accepted the result and Node produced the same JSON bytes and key order before and after the repair. The historical human edit also retained the values, but moved the keys. The public control with different property values remains unresolved. [Object snapshots and scope](corpus.md)

These three incidents were selected by symptom. The repository survey records its denominators and the filters that found each case. The Microsoft study separately rebuilds four complete historical component targets with their original compilers. [Repository sampling](corpus.md) · [Historical component builds](public-history.md)

## Replaying API changes on the other parent

**Whole-symbol rename.** The experiment asks what the migrating parent would have changed had the new caller already existed. TSRS first has to reproduce every changed byte in the migrating parent's Git diff using one language-server rename on the common ancestor. On the other parent it renames the same declaration, then reverses the rename in a fresh language-server session. The affected files must return to their original bytes. In the capture control, a local function already uses the new spelling and has a compatible return type. A forward edit alone could call that local function and still compile. The reversed edit exposes the changed binding. The suite also exercises exported functions, type-only references, member accesses, aliases and unrelated object keys. Two configuration controls pointed the same import at different implementations returning 2 and 3. The earlier rename passed the type checker but changed the bundled Node result. The current checks preserve the source in both the nested-config and overlapping-solution cases. A custom leaf exclusively owning its source is a positive control. Scope is the selected configuration and its discoverable project graph; independently invoked configurations outside that graph require their own validation.

**Scalar argument moved into a record.** The Tovu projection has a sibling call updated by the migrating parent and a new call added by the other parent. Running the provider analysis on the complete historical function identified its first parameter, the `filePath` property and the string type. On the focused history the CLI's edit matched the later human repair byte for byte. The broader diff also contains a caller whose argument can already be a record and therefore needs a runtime test. [Tovu source evidence and counts](corpus.md)

The controlled CLI cases change the function name, property name, argument position and scalar type. One wraps a string in the first argument. Another wraps a numeric literal in the second, preserving its hexadecimal spelling and the preceding label. Both merge-parent orders are exercised. A mixed regression introduces a duplicate property and an outdated argument in the same source file. Typesmith checks both edits against the original offsets and validates their combined result. A caller bound to another provider, a shadowing parameter, or an argument whose type is a union stays unresolved. These cases run against the pinned TSRS executable with `just replay`. With one or 30 newly added calls to the same function in one file, both complete `repair --write` runs used 13 Git `cat-file` processes under `GIT_TRACE2_EVENT`. Each revision batches provider sources. All callers of the same exported function reuse the inferred conversion.

## Public replay

Run `just replay` for correctness or `just bench` for five timing samples per fixture. The script creates independent Git repositories and uses ordinary two-parent merges. It checks each parent, the merged tree and the final working tree with TSRS and official TypeScript. It also checks that preview produces an applicable diff, that check mode returns structured status without writing, and that write mode changes exactly the expected bytes. For unresolved cases it verifies that the diagnostic survives and that the checkout is unchanged.

| Case | Hypothesis | Expected outcome |
| --- | --- | --- |
| Package migration | Another caller in the same package records the complete import migration | Update the module specifier and clear TS2307 |
| 35 package witnesses | Additional agreeing callers preserve the same destination | Apply the identical one-file edit |
| Removed export | A module still exists and a sibling now imports its old named export from a new module | Update the module specifier and clear TS2305 |
| Package boundary | An identical migration in another consuming package provides insufficient local evidence | Keep TS2307 and all source bytes |
| Two destinations | Different parent-side callers chose different providers for the same bindings | Keep TS2307 and all source bytes |
| Changed return type | The candidate provider returns a number and the new caller requires a string | Reject the candidate and leave the old import intact |
| Duplicate key | Both parent values type-check and their merge needs a choice | Keep TS1117 and both values |

Run `just coverage` for 26 additional Git merges with explicit parent baselines, including the positive duplicate case and negative runtime controls. [Coverage results](coverage.md)

## Historical Git lookup experiment

The original implementation opened Git processes for individual historical files at each revision. We predicted that reading files in batches would reduce preview time as the number of agreeing callers grew, while producing exactly the same patch. We compared release binaries on one checkout containing 35 migration witnesses and one stale consumer. Each binary ran five times with alternating execution order, using TSRS 7.1.0-beta.tsrs8 on an Apple M3 Pro. Timing covers the entire preview, including checking the project and verifying the candidate.

| Historical file lookup | Five wall times (ms, rounded) | Median |
| --- | --- | ---: |
| Per file, `09b8a33` | 4016, 4768, 5093, 3979, 4689 | 4689 ms |
| Batched, `81d0a32` | 1031, 625, 794, 634, 680 | 680 ms |

All ten previews emitted the same patch bytes. We kept the batched implementation. Median latency fell by 85.5% on this workload. The public “35 package witnesses” fixture generates equivalent migration evidence with fresh Git commit IDs. The 85.5% figure compares the two revisions in the table.

## Historical preview baseline

The following medians were recorded for the import-repair prototype and published in revision `aef70b5`, before the duplicate-property rule, project-root checks and prospective-merge workflow. The baseline runs the checker once on the broken merge. Preview includes Git evidence gathering and candidate verification when applicable. The measurements use five runs per case on macOS arm64, an Apple M3 Pro, TSRS 7.1.0-beta.tsrs8 and TypeScript 5.9.3. The independent tsc validations run outside the timed interval. Fixtures contain only source and configuration. Snapshotting installed dependency trees and checking project references can change end-to-end cost considerably.

| Case | Single TSRS check | Typesmith preview | Verified result |
| --- | ---: | ---: | --- |
| Package migration | 48 ms | 530 ms | Repaired |
| 35 package witnesses | 60 ms | 743 ms | Repaired |
| Removed export | 48 ms | 545 ms | Repaired |
| Package boundary | 47 ms | 245 ms | Unresolved |
| Two destinations | 47 ms | 324 ms | Unresolved |
| Changed return type | 48 ms | 535 ms | Unresolved |
| Duplicate key | 49 ms | 125 ms | Unresolved |

## Repair preview at `fdafc05`

On the same Apple M3 Pro, `just bench` measured these five-run medians at revision `fdafc05` with the npm TSRS launcher. Other review activity was running on the machine. These are end-to-end observations for this build and workload. The historical batching experiment above measured its own two builds under alternating execution order.

| Case | Single TSRS check | Typesmith preview |
| --- | ---: | ---: |
| Package migration | 51.1 ms | 732.5 ms |
| 35 package witnesses | 88.3 ms | 1161.0 ms |
| Package boundary | 47.7 ms | 353.6 ms |
| Two destinations | 49.3 ms | 475.1 ms |
| Removed export | 50.8 ms | 665.2 ms |
| Changed return type | 49.2 ms | 681.2 ms |
| Different duplicate values | 61.1 ms | 316.3 ms |

The standalone validation experiment compares one read-only project check against direct invocations of TSRS and official TypeScript. The solution-build experiment separately changes a shared project's source while leaving its old declaration on disk, then checks the resulting diagnostics in both dependents. [Validation measurements](validation.md)


## Read-only repair on an installed production merge

On the same Linux checkout as the two solution builds, the checked-out HEAD was a two-parent merge. We ran `repair --json` on each package's build config in a separate filesystem overlay using Git 2.49.0 and TSRS. Package A returned its one TS2307 because the parents did not identify a unique module migration. Package B returned twelve TS2883 and one TS5088. Neither run proposed a patch. These are observations of the current checkout. The experiment did not attribute these errors to this merge or reconstruct a human fix. The numbers differ from the full solution build because repair checks the selected project using its installed declarations. [Production reference builds](validation.md#two-production-entry-points)

## Reusing an installed local package

In a two-parent Git fixture, the root `package.json` linked to a manifest in another directory. One branch replaced the `file:vendor/api.tgz` archive and the other added a consumer of its original string export. Each parent passed TSRS after an offline npm install. A fresh install on the merge produced TS2322 because the replacement export was a number. Revision `094255b` reused the old extracted package and reported a clean, exportable tree. Resolving the manifest to a tracked file while retaining its logical directory for relative dependencies made the same command return `incompatible` before tree export. A prepared merge checkout can then be checked with its own installation.
