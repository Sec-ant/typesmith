# TypeScript merge coverage

Run `just coverage` to build Typesmith and replay the 26 cases below. Each case starts with a common commit. Two branches make independently valid changes, then Git merges them without a text conflict. This suite uses synthetic histories to exercise distinct failure modes. The historical incident replays and timing results are in [Merge repair experiments](experiments.md).

Both TSRS `7.1.0-beta.tsrs8` and official TypeScript `5.9.3` passed all 52 parents and rejected all 26 merges. Typesmith reported `clean` on each parent. On the merges it proposed four repairs and returned the original diagnostics for 22 cases. One repair replays an exported symbol rename that the prototype had left unresolved. The denominator is the selected fixture set. Estimating production incidence requires sampling merges from actual repository history.

## API and declaration changes

| Concurrent changes | Merged diagnostic | Typesmith outcome |
| --- | --- | --- |
| Add a required field and construct the original object | TS2741 | Unresolved |
| Rename the only `Profile` property from `email` to `contact` while a new caller reads it | TS2339 | Unresolved. The function accepts objects supplied by its caller, which may already have a different value at `contact` |
| Widen a return type to include null and assign the result to a string | TS2322 | Unresolved |
| Require a second parameter and add a one-argument call | TS2554 | Unresolved |
| Replace a numeric overload with a boolean overload and add a numeric call | TS2769 | Unresolved |
| Add a field to a generic constraint and instantiate the generic without that field | TS2741 in TSRS, TS2344 in tsc | Unresolved |
| Extend a string-literal union and add a caller that handles every original member | TS2345 | Unresolved |
| Rename a named export and add a caller using its old name | TS2305 | Update the bound import and its use from `read` to `collect` |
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

## Symbol rename controls

Typesmith asks the TSRS language server to reproduce the migrating parent's change as one symbol rename. It requests the corresponding edit in the consuming parent, while the old references still bind. Each proposed change must agree with the recorded merge, and renaming the symbol back must restore the consuming parent's edited files exactly. The selected merged project must then pass its type check.

In a separate six-file language-server probe, an exported function rename produced seven edits in five files, a type-only interface rename produced eight in four, and a member rename produced seven in four. The paths, UTF-16 ranges and replacement texts matched the expected edits. Locally aliased imports and an unrelated object's same-named property retained their original names. Both compilers accepted every result. On the already broken merge, querying the new declaration missed the stale reference entirely. [TSRS language server](https://github.com/oxc-project/tsrs/blob/main/docs/LSP.md)

The negative control renamed `read` to `load` in a caller that already had a function parameter named `load`. The raw language-server edit passed both compilers. Executing it selected the parameter instead of the imported function. Typesmith returned `unresolved` because the reverse edit missed that captured call. Other CLI controls cover type-only imports, contextual object keys, a partially migrated file, Unicode identifiers and a donor that also changes the function's return value. These controls are separate from the 26-case denominator.

A solution's `references` can make a custom configuration such as `tsconfig.app.json` the language server's default project for a source file. Typesmith opens every document affected by the rename, asks `custom/projectInfo` for its configuration and checks that each edited identifier resolves to the same declaration under the selected project. Typesmith also follows project references in both directions across the checkout, including build solutions stored beside the edited files. The native solution builder accepts configuration files ending in lowercase `.json` and directories containing `tsconfig.json`. A separate configuration checked only with `-p` is outside that build graph. A file compiled by a second project in that graph prevents the repair. An independent custom configuration that the server does not select leaves the diagnostic unresolved. The rename protocol accepts a document and position. It has no configuration parameter. [TSRS rename request](https://github.com/oxc-project/tsrs/blob/48b14f3829b3ec723f6b35cf5cb0cb5dafb53838/crates/tsrs_lsproto/src/lsp_generated.rs#L8122-L8137) [TSRS project query](https://github.com/oxc-project/tsrs/blob/48b14f3829b3ec723f6b35cf5cb0cb5dafb53838/crates/tsrs_lsp/src/server.rs#L3339-L3354)

In a nested-project control, a root and nested configuration map the same module name to different functions. Before opening the nested caller, TSRS assigned it to the root project. Opening it exposed the nested configuration and its different binding. The earlier CLI accepted a rename that made both configurations pass TSRS and TypeScript, yet the nested bundle's return value changed from 2 to 3. The current CLI leaves the caller unchanged. The custom-config and nested-config controls run through `just replay` and are separate from the 26 histories.

Two runtime controls cover renames that both the type check and the inverse edit can accept. A consumer can assign an object with distinct `run` and `execute` values to an interface that exposes only `run`. Typesmith preserves the diagnostic when the object comes from a parameter or another binding. It can migrate an explicit property in a plain object literal and reads from a local constant initialized with that literal when the affected accesses are known. A direct `eval` that can see this binding prevents the rewrite because its evaluated property reads are absent from the language server's reference list. For executable exports, a package can give TypeScript a new export while its runtime entry still exposes only the old name. A value import needs the same physical provider for the compiler and the runtime. Type-only renames do not require a runtime module.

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

The inherited-paths case uses a JSONC config and `extends`. The workspace case uses a relative `node_modules` symlink and executable `.mjs` and `.cjs` entries with different return types. Node loads both entries and checks their values. The project-reference case rebuilds the dependency's declarations with tsc at each revision. Both compilers check the selected consumer project against those declarations.

## Verification

The runner requires the expected exit status and exact diagnostic counts by file and code from both compilers. It verifies Typesmith's `--check --json` output and exact TSRS line and column for unresolved diagnostics. Check mode must leave all worktree bytes and symlinks intact. Write must produce exactly the expected files, bytes and symlink targets and leave the index unchanged, including in a project with ignored build outputs. Both compilers then check the result. For repaired cases, a repeated Typesmith check must also report clean.

Across the 26 merges the compilers reported 28 diagnostics apiece. The file and diagnostic-code counts agreed in 25 cases. The generic constraint accounts for the single disagreement.

## Audit of the 23 initially unresolved cases

The initial rules addressed module moves and identical duplicate keys. This breakdown uses their 23 unresolved inputs as a fixed baseline for evaluating further rules.

| Cases unresolved by the initial rules | Count | Decision the evidence supports |
| --- | ---: | --- |
| Required field, nullable result, required call argument, overload removal, generic constraint, exhaustive union, global interface conflict, duplicate global, star re-exports | 9 | The trees identify the incompatible declarations. They leave a choice of field value, replacement API, behavior for a new case, or public binding. For example, both `true` and `false` satisfy the added boolean parameter. |
| Renamed named export and renamed interface property | 2 | One fixture changes `export const read = 1` to `export const collect = 1`. The other changes `Profile.email` to `Profile.contact`. The export rename reproduces the donor’s edit, verifies the runtime provider and reverses the rename on the consumer's source. The interface fixture receives its object as a parameter. Its runtime property values are unknown. |
| Different duplicate values, spread, repeated effectful calls, different middle value | 4 | The merged JavaScript has a measurable value, evaluation order and key position. They do not establish which parent's timeout should be the product default. The last three each invalidate deleting later occurrences by the identical-inert-value rule. |
| Strict implicit parameter, exact optional property, unchecked index, required JSX prop, changed referenced declaration | 5 | Widening a type can make these examples green. Narrower annotations, absent versus present-with-undefined properties, missing-index behavior, prop values and downstream contracts require project-specific decisions. |
| ESM/CommonJS mismatch and inherited-path retarget | 2 | Actual runtime results disprove the obvious migration. Another destination would need its own witness in the caller’s resolution context. |
| NodeNext relative extension | 1 | The compiler gives a concrete edit. Its suitability depends on the deployed module. See the emission and runtime controls below. |

The six public failures enrich the picture. The 2014 services lookup, 2015 emitter and 2016 removed assignment changed application behavior. The 2017 fix deliberately supplies different boolean values at different call sites. Roundup changes argument order and supplies an offset. Tovu demonstrates the narrower scalar-to-record case. On a projection retaining the full historical provider function and four real call statements, Typesmith now recovers the field and argument position from the provider change, verifies the sibling calls and reproduces the human source edit. The four Microsoft counts apply to complete historical component targets. The Tovu and Roundup counts apply to the indicated diagnostics in focused historical builds. [Microsoft builds and human fixes](public-history.md) · [Tovu and Roundup source evidence](corpus.md)

An additional CLI control maps a package import’s `types` condition to a TypeScript function and its `default` condition to JavaScript that accepts a string. Passing `"new"` returns `3` in Node. Wrapping it in the record accepted by the type-side function returns `-1`. Typesmith preserves the caller both when the peer uses the same package import and when a different spelling resolves to the same TypeScript file. Three more cases reproduce the same runtime discrepancy. A plain package import and a bare package self-reference each load JavaScript while a compiler `paths` mapping selects the TypeScript function. For a relative import, `moduleSuffixes: [".native", ""]` selects `api.native.ts` while Node loads `api.js`. Argument migration verifies the physical provider from the caller in each revision, using the relative module path or the applicable package’s runtime entry. A compiler alias without a matching runtime entry supplies insufficient evidence.

Value-import controls also exercise Node’s bare built-ins, package mode, and combined repairs. A project named `fs` can map that spelling to its own source in TypeScript; Node still loads the built-in. A sibling provider whose package changes from ES modules to CommonJS also fails the historical comparison. In a combined import and argument move, two implementations accepted the same record but returned `3` and `-1`. Typesmith retained the caller when the composed edits pointed to the other function. A separate donor used an imported function only in a type expression. Its new TypeScript file contained `export declare function`, and Node exposed no such export. Typesmith declined that value migration and accepted an implemented function re-exported with a local alias. The ordinary package self-reference and independent duplicate-key plus argument edits also passed. [Node module precedence](https://nodejs.org/api/modules.html#built-in-modules)

## TS2835 and the module that runs

The following nine controlled projects used an ES module package and a client containing `import { marker } from "./api"`. We checked the extensionless import first with bundler resolution and then with NodeNext, under both TSRS 7.1.0-beta.tsrs8 and TypeScript 5.9.3. Where applicable, we applied the compilers' common suggestion, emitted to a fresh directory with official tsc and executed the emitted client with Node 26.13.1. We also executed the bundled original with esbuild 0.25.12. Each implementation returns a distinct marker when the distinction matters. These probes compare resolution environments. They are separate from the 26 two-parent histories above.

| Provider and settings | Both checker results before the edit | Written import | Original bundled value → emitted Node result |
| --- | --- | --- | --- |
| `api.ts` | Bundler clean, NodeNext TS2835 | `./api.js` | `intended` → `intended`. Executing the edited TypeScript source directly with Node instead reports a missing module. |
| Tracked `api.js` with `allowJs` | Clean, TS2835 | `./api.js` | `intended` → `intended`. Direct source execution also succeeds. |
| `api.d.ts` with a matching `api.js`, `allowJs` off | Clean, TS2835 | `./api.js` | `runtime` → `ERR_MODULE_NOT_FOUND`. tsc uses the declaration and leaves the JavaScript out of the output. |
| Both `api.js` and `api.ts`, old bundler resolves `.js` first | Clean, TS2835 | `./api.js` | `historical-js` → `other-ts`. The TypeScript implementation emits to the same output filename. |
| `api.native.ts` and `api.ts`, `moduleSuffixes: [".native", ""]`, old bundler resolves `.native.ts` first | Clean, TS2835 | `./api.js` | `native` → `generic`. Node loads the literal path in the emitted import. |
| `api.mts` only | Bundler TS2307, NodeNext TS2835 | `./api.mjs` | `mts` → `mts`. The old bundler was configured to find `.mts`; the old TypeScript check already failed. |
| `api.cts` only | TS2307, TS2835 | `./api.cjs` | `cts` → `cts`, with the same parent-check limitation. |
| `api.tsx` with `jsx: preserve` | Clean, TS2835 | `./api.jsx` | `tsx` → `ERR_UNKNOWN_FILE_EXTENSION` in the standard Node ESM loader. |
| `api/index.ts` only | Clean, TS2834, no suggestion | `./api/index.js` chosen explicitly | `directory` → `directory`. An index rewrite is a separate rule. |

All nine proposed imports passed both type checkers. TypeScript can bind an explicit JavaScript path to TypeScript implementation or declaration files. Node’s ESM loader requires explicit file extensions and loads the named runtime file. [TypeScript extension substitution](https://www.typescriptlang.org/docs/handbook/modules/reference.html#file-extension-substitution) · [Node ESM extensions](https://nodejs.org/api/esm.html#mandatory-file-extensions)

A public source repair changed `export { setZXingModuleOverrides } from "./BarcodeDetector"` to `"./BarcodeDetector.js"`. The same file already imported the same provider with the explicit path. A later commit adopted NodeNext specifically to enforce extensions. The stale re-export already existed in the second parent of the preceding merge. This is evidence of an intended spelling and a surviving witness, not a new clean-merge failure. [Human source edit](https://github.com/Sec-ant/barcode-detector/commit/9acb4a6ac533526e3727d0df211d0dd4e9d42d63) · [Compiler migration](https://github.com/Sec-ant/barcode-detector/commit/4e531cbc03c2a1a015d8e65276b8c675b3ac5f84)

A first TS2835 rule could accept a static relative import introduced by one parent when the other side has an established explicit spelling for the same provider and resolution mode. Check that the old and proposed specifiers resolve to the same tracked implementation in their respective revisions. Require an unambiguous physical or emitted JavaScript destination, retain the surrounding source, then recheck the project. Declaration-only matches, competing output stems and custom suffix selection need more evidence. The current synthetic TS2835 fixture has `noEmit: true`, one `.ts` provider and no explicit-extension witness. For that fixture, the emitted and direct-source probes above demonstrate why guessing `.js` from the diagnostic alone would overstate what the project configuration establishes.
