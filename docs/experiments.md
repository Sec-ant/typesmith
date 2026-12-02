# Merge repair experiments

The unit of evaluation is a checkout with a known merge and an expected source edit. A passing type check alone cannot establish that a patch chose the intended provider. Each positive fixture specifies the expected file contents independently of the repair engine.

## Historical evidence

Two historical changes moved named imports to a different workspace package. Another branch added a caller while the old provider was still available. In both cases Git's built-in merge reproduced the recorded tree from the original parents. The repository also configured an external lockfile merge driver that required its prepared worktree. Running that driver from the bare repository failed in the first case. The tree comparison used a separate bare repository with the historical attributes and built-in drivers. The repair tests exercised the recorded TypeScript inputs.

For each incident we extracted the original statements from the ancestor, both parents, the merge and the human fix. The first projection included two migrated consumers from the affected package. The second included all 35 changed TypeScript consumers across the workspace and preserved their package boundaries. Sixteen of the 35 referenced the caller's module entry. The other 19 used a sibling entry from the same package. Three migrated callers in the affected package used the target entry. Each projection used minimal provider declarations and one leaf project configuration.

Both TSRS and official TypeScript passed both parents and reported a single TS2307 at the merged caller. With parent-side module-resolution checks enabled, `repair --check --json` reported `repaired` and exited 1 for both cases. Both preview patches passed `git apply --check`. In each case `--write` produced the human fix byte for byte in the affected import, left the index untouched, and both compilers passed. These measurements cover the projected imports; application-wide checks require the historical dependency installations and generated sources.

A third incident combined identical empty-object defaults introduced independently by both branches. Compiling the historical file in isolation produced zero TS1117 errors in either parent and three in the merge with each compiler. A separate projection reproduced all three complete object literals across five revisions. The current duplicate-property rule removed the later definitions. Both compilers accepted the result and Node produced the same JSON bytes and key order before and after the repair. The historical human edit also retained the values, but moved the keys. The public control with different property values remains unresolved. [Object snapshots and scope](corpus.md)

These three incidents were selected by symptom. The repository survey records its denominators and the filters that found each case. The Microsoft study separately rebuilds four complete historical component targets with their original compilers. [Repository sampling](corpus.md) · [Historical component builds](public-history.md)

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

Standalone validation runs one project check with its configuration. The validation experiment compares it against direct invocations of TSRS and official TypeScript on the same installed project. [Validation measurements](validation.md)
