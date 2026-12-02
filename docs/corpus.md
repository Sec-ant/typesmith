# Sampling real merge history

## Default-branch sample

We reused the pinned revision of twelve public TypeScript repositories from the Locksmith replay catalog. The projects span compilers, UI libraries, package managers and workspace tooling. Their archived **repository heads** define the sample. Individual lockfile incidents are not selection criteria.

For each head, the scanner walks the indicated number of first-parent commits in reverse chronological order. It keeps two-parent merges, then selects at most 64 evenly spaced entries. When there are `M` eligible merges and `N = min(M, 64)`, the selected zero-based indices are `floor(i × M / N)` for `0 ≤ i < N`. Each comparison needs one merge base. A repository with squash-only history contributes zero two-parent merges in its window.

| Repository and pinned head | Mainline commits | Two-parent merges | Selected | Compared | Jointly edited TS files checked | Relative-import source versions checked |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| [TanStack/router](https://github.com/TanStack/router/commit/7d3d3cac8c8d89a117a2c9eb879593e0b73c3fbe) | 1200 | 7 | 7 | 7 | 0 | 0 |
| [changesets/changesets](https://github.com/changesets/changesets/commit/c0b1d4c53775b77500559ee21ee11cd26dc014a6) | 827 | 8 | 8 | 8 | 0 | 0 |
| [cloudflare/workers-sdk](https://github.com/cloudflare/workers-sdk/commit/222f8368ccaff74dcc6e830def7a7c33f04748f8) | 600 | 1 | 1 | 1 | 0 | 0 |
| [directus/directus](https://github.com/directus/directus/commit/2bfe38f2e18ccf4210227d7b01d6e87be96230ff) | 1200 | 7 | 7 | 7 | 2 | 0 |
| [mermaid-js/mermaid](https://github.com/mermaid-js/mermaid/commit/b6a4f927fbbe154c9ef039d664b39a3572586121) | 1200 | 756 | 64 | 63 | 12 | 61 |
| [microsoft/rushstack](https://github.com/microsoft/rushstack/commit/fa0eae45d388bf7cbe139007edbbec420b1cab7f) | 1200 | 5 | 5 | 5 | 0 | 0 |
| [pnpm/pnpm](https://github.com/pnpm/pnpm/commit/29a18915c97fb3e6e1e5511e6e69e66383c41242) | 600 | 0 | 0 | 0 | 0 | 0 |
| [remix-run/react-router](https://github.com/remix-run/react-router/commit/2b87b3182acd12fb94dd48f8aba21941f83bfc8f) | 1200 | 79 | 64 | 64 | 0 | 6 |
| [vitejs/vite](https://github.com/vitejs/vite/commit/b0fee6802283b2d06e700103f41d68635ec2a29a) | 1200 | 0 | 0 | 0 | 0 | 0 |
| [vitest-dev/vitest](https://github.com/vitest-dev/vitest/commit/849c733e69e045aa50790528e1098b889ff5c813) | 1200 | 0 | 0 | 0 | 0 | 0 |
| [vuejs/core](https://github.com/vuejs/core/commit/6a04291c82f6e4f82864d5ac3b13970862d8bf91) | 600 | 0 | 0 | 0 | 0 | 0 |
| [withastro/astro](https://github.com/withastro/astro/commit/399c94cb40a11011c351dd79a266c76f93b85c79) | 600 | 2 | 2 | 2 | 0 | 0 |
| **Total** | **11,627** | **865** | **158** | **157** | **14** | **67** |

The scanner applies two tests to each selected merge.

1. For TypeScript files changed on both sides, compile each merged file independently with official TypeScript 5.9.3. If a duplicate declaration, object property, export or overload diagnostic appears, compare its code and message against both parent files. This check is insensitive to line shifts and intentionally misses a new occurrence when either parent already has the same diagnostic in that file.
2. Where one side deleted a TypeScript file, inspect new or modified source files on the other side for newly introduced relative static imports or re-exports targeting that path. A surviving reference with no ordinary TS replacement becomes a lead for a project-level resolution check. Bare package specifiers, many-to-one remappings, generated declarations and path aliases need other tests.

Each test caps the files examined per merge and side at 48, ordered by a SHA-256 hash of the merge and file path. The first test read all 14 eligible file versions. The second read 67 of 88 eligible file versions. One Mermaid merge had no unique available base. The remaining 157 comparisons completed without execution errors. Neither filter found a new candidate. These counts describe this search's reach. They cannot estimate the prevalence of all TypeScript merge regressions.

Run the same query against a full checkout with Git 2.45 or later, Node.js and TypeScript 5.9.3. Set the window to the number in the table. Output includes the selected head, measured denominators, unavailable comparisons and candidate paths.

```sh
node scripts/history.mjs --repo /path/to/mermaid \
  --tip b6a4f927fbbe154c9ef039d664b39a3572586121 \
  --typescript /path/to/node_modules/typescript \
  --window 1200 --sample 64 --file-limit 48
```

## Following human repair commits

A separate GitHub commit-message search used five phrases: `fix type errors after merge`, `type errors after merging main`, `typecheck after merge`, `fix tsc errors after merge` and `types after merging main`. The queries returned 312 results and 191 unique commit IDs. Of 107 messages matching the repair-word and type filter, we inspected the first 75. In 51, the preceding commit had two parents and the fix touched TypeScript. The table presents five cases with a specific source diagnosis and human change.

A candidate needed a follow-up TypeScript change, a two-parent predecessor, source changes on both sides and a successful `git merge-tree --write-tree LEFT RIGHT` whose tree ID equalled the recorded merge tree. We then checked the affected source file and its local imports across both parents, the merge and the human repair. The checker versions were TSRS 7.1.0-beta.tsrs8 and TypeScript 5.9.3.

The focused checks use the historical project's compiler options, restrict roots to the affected files, and suppress automatic external types via `types: []`. Local workspace packages resolve to their historical sources. External package and generated type diagnostics can remain, so counts below apply to the stated file and diagnostic only. Missing files in a parent are distinguished from successful compilation there.

| Source and human remedy | P1 / P2 / merge / fix | Finding |
| --- | --- | --- |
| [Tovu merge](https://github.com/AINSEP/Tovu/commit/34fb142bf688129ba49f2091df0e1d522167555b) · [wrapped argument](https://github.com/AINSEP/Tovu/commit/d0af16d6b0d3345261b33d0ce7349a27d08e1457) | TS2345 at the analytics test call: 0 / 0 / 1 / 0 | One parent accepted either a string or an object and added a string call. The other narrowed the signature to an object and migrated its existing calls. The merge left one string argument in this test. The human fix wrapped that argument in an object with a `filePath` property. |
| [roundup merge](https://github.com/roundup-app/roundup/commit/188aeb77bc4bf2aae60333286cf02a1f9478d42d) · [corrected call](https://github.com/roundup-app/roundup/commit/c6e008f04777cfd9d188fc2e055d0e802cf9b4a4) | TS2345 at the summary call: 0 / 0 / 1 / 0 | A string argument reached a numeric parameter. The fix switched the call to the new argument order and supplied the offset. This requires choosing argument meaning. In the same repair the author removed a duplicate property; TS1117 for that property was already present in P2. |
| [pith merge](https://github.com/JKershaw/pith/commit/af724cbaebe2db78842fce117686d2f2c280a597) · [type update](https://github.com/JKershaw/pith/commit/34e7b3531bcad225642ea85b9950d3685aeaa43d) | TS2339 for `configFiles`: 0 / 2 / 2 / 0 | The second parent already lacked the relevant member in the consumer's type. |
| [project-water-management merge](https://github.com/jaredhoward-dev/project-water-management/commit/f30385928027e940ee33f61ff610aa4f980f98ab) · [fixture update](https://github.com/jaredhoward-dev/project-water-management/commit/4978c35c27d796e7868298a0a08ec253b3972894) | TS2741 for `kgeLowHigh`: 3 / 0 / 3 / 0 | The first parent's test fixture already omitted the required metric. |
| [aplos-mail merge](https://github.com/notkainoa/aplos-mail/commit/90f289b62fe233e63e6fad3df136f0146e6ca61d) · [fixture update](https://github.com/notkainoa/aplos-mail/commit/92a6eac0f9c8d85c71d96e11a576dbb2a495c327) | TS2345 for the failure fixture's optional delay: 1 / file absent / 1 / 0 | The first parent already had a caller with a wider argument type. The fix supplied a default delay. |

The repair examples were selected by symptom. Their parent counts describe the target diagnostic. Complete-project pass rates require replaying each historical dependency installation and build. The isolated import migrations and duplicate-property experiments are described in [the experiment report](experiments.md).

### Why the Tovu argument has a mechanical repair

The analytics test imports the same named function from the same module at the base, both parents, the merge and the fix. The migrating parent wrapped three pre-existing calls in this file, one with `":memory:"` and two with `dbPath`. The other parent added a fourth call using `":memory:"`. The old implementation extracted the path from a string or from an object's `filePath` property. The new implementation destructures that property in its first parameter. Its second parameter and the rest of the function are unchanged. For this string literal, putting it in the observed property delivers the same value to the downstream database operation. [Provider and caller migration](https://github.com/AINSEP/Tovu/commit/6645044d0f6faed2c48ea166ac4ed57b4d8929ee)

Across the donor diff, 324 removed direct `openContentDb` call arguments in 180 files each matched an added call in the same file with the same argument tokens inside the wrapper. The later human fix made 31 such replacements in 25 files. One additional call in the donor accepts a value that may already be an object. It checks `typeof`, wraps strings, and passes existing objects through. Wrapping every value would change what that caller passes to the database. [Union-typed caller](https://github.com/AINSEP/Tovu/blob/6645044d0f6faed2c48ea166ac4ed57b4d8929ee/apps/website/src/features/site-backup/share-database/repo.sqlite.ts) · [Human repairs](https://github.com/AINSEP/Tovu/commit/d0af16d6b0d3345261b33d0ce7349a27d08e1457)

A CLI replay retained the full `openContentDb` implementation from each snapshot, its named import and the four historical call statements. It used the original source paths, NodeNext mode, and the historical package mapping `#src/*` to `./apps/website/src/*.ts`. Node’s `import.meta.resolve` selected the same provider as TSRS. Minimal declarations supplied the surrounding database, schema and migration dependencies. Both TSRS and TypeScript accepted each parent, and the clean Git merge produced the expected projected source. Both compilers then reported one TS2345. Typesmith's `repair --write` matched the subsequent human edit byte for byte in the projected caller, and both compilers passed. The experiment covers these calls and their provider. It does not run the database integration suite. [Historical package imports](https://github.com/AINSEP/Tovu/blob/34fb142bf688129ba49f2091df0e1d522167555b/package.json)

## Larger workspace

In a separate workspace we scanned 4,000 consecutive first-parent commits. They included 3,834 two-parent merges of which 3,833 had a unique merge base. The same file-local comparison covered all 901 jointly edited TypeScript file versions. The relative-import filter checked 20,114 out of 224,284 eligible file versions, capped at 12 per side per merge. The scanner returned one candidate merge with three TS1117 diagnostics. Reconstructing its parents yielded exactly the recorded tree. This is the same duplicate-property incident used in the repair experiments and counts once. The two independently confirmed package migrations used bare imports outside this relative-path filter.

For the TS1117 incident we extracted the three complete historical object literals at the merge base, each parent, the merge and the subsequent human repair. All five snapshots used the same enclosing array and compiler options. Each parent introduced the same empty-object property once per literal. Git reproduced the merged projection byte for byte. Both compilers passed both parents and reported three TS1117 diagnostics in the merge. Typesmith's `--check --json` returned `repaired` with exit 1. After `--write`, both compilers passed. Node produced identical JSON bytes before and after Typesmith's repair, including key order. The human repair preserved the same values but changed key order by deleting the earlier occurrences.
