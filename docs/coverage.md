# TypeScript merge coverage

Run `just coverage` to build Typesmith and replay the 26 cases below. Each case starts with a common commit. Two branches make independently valid changes, then Git merges them without a text conflict. This suite uses synthetic histories to exercise distinct failure modes. The historical incident replays and timing results are in [Merge repair experiments](experiments.md).

Both TSRS `7.1.0-beta.tsrs8` and official TypeScript `5.9.3` passed all 52 parents and rejected all 26 merges. Typesmith reported `clean` on each parent. On the merges it proposed three repairs and returned the original diagnostics for 23 cases. The denominator is the selected fixture set. Estimating production incidence requires sampling merges from actual repository history.

## API and declaration changes

| Concurrent changes | Merged diagnostic | Typesmith outcome |
| --- | --- | --- |
| Add a required field and construct the original object | TS2741 | Unresolved |
| Remove a property and read it from a new caller | TS2339 | Unresolved |
| Widen a return type to include null and assign the result to a string | TS2322 | Unresolved |
| Require a second parameter and add a one-argument call | TS2554 | Unresolved |
| Replace a numeric overload with a boolean overload and add a numeric call | TS2769 | Unresolved |
| Add a field to a generic constraint and instantiate the generic without that field | TS2741 in TSRS, TS2344 in tsc | Unresolved |
| Extend a string-literal union and add a caller that handles every original member | TS2345 | Unresolved |
| Rename a named export and add a caller using its old name | TS2305 | Unresolved |
| Merge incompatible property types into the same global interface | TS2717 | Unresolved |
| Declare the same block-scoped global in separate modules | Two TS2451 | Unresolved |
| Add the same exported name to both sides of a barrel's star re-exports | TS2308 | Unresolved |

The generic case produces an error at `client.ts(2,27)` in both compilers. TSRS reports the missing field directly. TypeScript 5.9 reports a constraint failure with the missing field as a nested explanation. The runner checks a separate expected code for each compiler. Official TypeScript 7.0.2 and 7.1.0-beta also reported TS2741 at the same location with the same text as TSRS. In this fixture the diagnostic changed between TypeScript versions.

## Object literals

All five merges produce TS1117. The runtime probes execute the JavaScript-compatible source with Node before and after `--write`, checking the property's value and the order returned by `Object.keys`.

| Contents of the merged object | Expected edit | Runtime observation |
| --- | --- | --- |
| Two different timeout values | Unresolved | The later timeout value is observable at runtime |
| Two identical empty-object defaults | Remove the later definition | The original insertion position and empty value survive |
| Matching defaults with a spread between them | Unresolved | The later default overrides the value supplied by the spread |
| Two calls to an incrementing function | Unresolved | The property contains the result of the second call |
| Three definitions with matching ends and a different middle value | Unresolved, two TS1117 | Removing just the last definition would expose the middle value |

The three-definition case starts with two separate objects. One branch joins them and inserts a value at the former boundary. The other branch adds the same default to each still-separate object. Both parents compile, and their combined edits produce three definitions in one object.

## Compiler and module configurations

| Configuration and concurrent change | Merged diagnostic | Typesmith outcome |
| --- | --- | --- |
| Enable `strict` while a new function introduces an implicit parameter type | TS7006 | Unresolved |
| Enable `exactOptionalPropertyTypes` while a new caller passes explicit undefined | TS2375 | Unresolved |
| Enable `noUncheckedIndexedAccess` while a caller assigns an indexed result to a string | TS2322 | Unresolved |
| Switch an ESM package from bundler resolution to NodeNext while a caller writes an extensionless relative import | TS2835 | Unresolved |
| Require a new prop while another branch adds a TSX invocation, with `jsx: preserve` | TS2741 | Unresolved |
| Migrate a named type under an inherited `paths` map while a new caller uses its old alias | TS2307 | Update the module specifier and retain the local type alias |
| Move the ESM export condition of a linked workspace package while a new ESM consumer uses the old subpath | TS2307 | Update the ESM consumer while the old CommonJS subpath still compiles |
| Observe a move in an ESM caller while a new CommonJS caller selects a different implementation of the same typed export | TS2307 | Unresolved |
| Repoint a donor’s destination in an inherited JSONC paths map on the consumer branch | TS2307 | Unresolved |
| Change the return type in a referenced project while a caller uses the old declaration | TS2322 | Unresolved |

For the cross-mode case, Node's ESM import of the donor destination returns `intended`, while requiring it from CommonJS returns `unrelated`. Both implementations have the same declared signature. The inherited-map fixture likewise supplies two implementations with identical declarations and distinct runtime results. The donor revision maps its replacement to one and the merged config maps it to the other.

The inherited-paths case uses a JSONC config and `extends`. The workspace case uses a relative `node_modules` symlink and separate `.d.mts` and `.d.cts` declarations with different return types. The project-reference case rebuilds the dependency's declarations with tsc at each revision. Both compilers check the selected consumer project against those declarations.

## Verification

The runner requires the expected exit status and exact diagnostic counts by file and code from both compilers. It verifies Typesmith's `--check --json` output and exact TSRS line and column for unresolved diagnostics. Check mode must leave all worktree bytes and symlinks intact. Write must produce exactly the expected files, bytes and symlink targets and leave the index unchanged, including in a project with ignored build outputs. Both compilers then check the result. For repaired cases, a repeated Typesmith check must also report clean.

Across the 26 merges the compilers reported 28 diagnostics apiece. The file and diagnostic-code counts agreed in 25 cases. The generic constraint accounts for the single disagreement.

TS2835 is a candidate for further investigation. Both compilers suggest the same emitted extension in this fixture. A rule would also need to distinguish `.js`, `.mjs` and `.cjs` destinations, verify the resolved implementation, and collect examples from actual migration history.
