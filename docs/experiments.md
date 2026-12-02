# Merge repair experiments

The unit of evaluation is a checkout with a known merge and an expected source edit. A passing type check alone cannot establish that a patch chose the intended provider. Each positive fixture specifies the expected file contents independently of the repair engine.

## Historical evidence

Two historical changes moved a named import to a different workspace package. Another branch added a caller while the old module was still available. In each case, merging the original parents with `git merge-tree` succeeded and produced the recorded tree. The old and new imports lived in different directories of the same consuming package. In one change, 35 existing TypeScript consumers had migrated and one newly added consumer still referenced the old provider.

For each incident we extracted the actual import declarations from the ancestor, parents, merge and subsequent human fix. The isolated reproductions kept the original paths and bindings and substituted minimal providers and a leaf project. Both parents passed TSRS and official TypeScript independently. Both compilers reported one TS2307 on each merge. TypeSmith's write matched the human change to the import byte for byte, and both compilers passed afterward. This measures the import edit in isolation. Application-wide correctness and runtime behavior require a full project replay.

A third incident combined object properties introduced by different branches. Compiling the affected historical file in isolation produced zero TS1117 diagnostics in either parent and three in the merge with each compiler. Unresolved project dependencies produced other diagnostics in isolated compilation, so the comparison counts TS1117 only. The public control uses different property values to make the product decision explicit.

These incidents were selected from repair records. They establish examples of two failure modes. Estimating the fraction of all merge regressions that TypeSmith can repair requires a different sampling procedure.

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


## Git lookup cost

The original implementation opened Git processes for individual historical files at each revision. We predicted that reading files in batches would reduce preview time as the number of agreeing callers grew, while producing exactly the same patch. We compared release binaries on one checkout containing 35 migration witnesses and one stale consumer. Each binary ran five times with alternating execution order, using TSRS 7.1.0-beta.tsrs8 on an Apple M3 Pro. Timing covers the entire preview, including checking the project and verifying the candidate.

| Historical file lookup | Five wall times (ms, rounded) | Median |
| --- | --- | ---: |
| Per file, `09b8a33` | 4016, 4768, 5093, 3979, 4689 | 4689 ms |
| Batched, `81d0a32` | 1031, 625, 794, 634, 680 | 680 ms |

All ten previews emitted the same patch bytes. We kept the batched implementation. Median latency fell by 85.5% on this workload. The public “35 package witnesses” fixture generates the same source files, with fresh Git commit IDs each run.

## Timing the public replay

The baseline runs the checker once on the broken merge. The preview measures TypeSmith end to end, including Git evidence gathering and candidate verification when applicable. The measurements below use five runs per case on macOS arm64, an Apple M3 Pro, TSRS 7.1.0-beta.tsrs8 and TypeScript 5.9.3. The independent tsc validations run outside the timed interval. Fixtures contain only source and configuration. Snapshotting installed dependency trees and checking project references can change end-to-end cost considerably.

| Case | Single TSRS check | TypeSmith preview | Verified result |
| --- | ---: | ---: | --- |
| Package migration | 48 ms | 530 ms | Repaired |
| 35 package witnesses | 60 ms | 743 ms | Repaired |
| Removed export | 48 ms | 545 ms | Repaired |
| Package boundary | 47 ms | 245 ms | Unresolved |
| Two destinations | 47 ms | 324 ms | Unresolved |
| Changed return type | 48 ms | 535 ms | Unresolved |
| Duplicate key | 49 ms | 125 ms | Unresolved |
