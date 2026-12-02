// Sample first-parent history without selecting commits by their messages.
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { mkdtempSync, mkdirSync, rmSync } from 'node:fs';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { parseArgs } from 'node:util';

const { values } = parseArgs({ options: {
  help: { type: 'boolean', short: 'h' },
  repo: { type: 'string', default: '.' }, tip: { type: 'string', default: 'HEAD' },
  typescript: { type: 'string', default: 'typescript' },
  window: { type: 'string', default: '1200' }, sample: { type: 'string', default: '80' },
  'file-limit': { type: 'string', default: '60' },
} });
if (values.help) {
  console.log('node scripts/history.mjs --repo <checkout> --tip <commit> --typescript <absolute module directory>');
  console.log('  --window N       first-parent commits to inspect (default 1200)');
  console.log('  --sample N       maximum number of two-parent merges (default 80)');
  console.log('  --file-limit N   maximum files per side or intersection per merge (default 60)');
  process.exit(0);
}
const ts = createRequire(import.meta.url)(values.typescript);
const cap = name => {
  const n = Number(values[name]);
  if (!Number.isSafeInteger(n) || n <= 0) throw Error('Expected positive --' + name);
  return n;
};
const window = cap('window'), sample = cap('sample'), fileLimit = cap('file-limit');
const repo = path.resolve(values.repo);
const run = (args, env = process.env) => spawnSync('git', ['--no-lazy-fetch', '--no-optional-locks', '-C', repo, ...args], {
  encoding: 'utf8', maxBuffer: 128 * 1024 * 1024, env,
});
function git(...args) {
  const r = run(args);
  if (r.status !== 0) throw Error(r.stderr || String(r.error));
  return r.stdout;
}
function uniqueBase(left, right) {
  const r = run(['merge-base', '--all', left, right]);
  if (r.status === 1) return null;
  if (r.status !== 0) throw Error(r.stderr);
  const bases = r.stdout.trim().split('\n');
  return bases.length === 1 ? bases[0] : null;
}
function diff(base, parent) {
  const parts = git('diff', '--no-ext-diff', '--no-textconv', '--no-renames', '--name-status', '-z',
    base, parent, '--', '*.ts', '*.tsx', '*.cts', '*.mts').split('\0');
  const changes = new Map();
  for (let i = 0; i + 1 < parts.length; i += 2) changes.set(parts[i + 1], parts[i]);
  return changes;
}
const hash = s => createHash('sha256').update(s).digest('hex');
function select(files, merge) {
  return [...files].map(file => [hash(merge + '\0' + file), file]).sort().slice(0, fileLimit).map(v => v[1]);
}
function source(rev, file) {
  return git('show', rev + ':' + file);
}
// These diagnostics can be checked on a single source file without installed imports.
const localCodes = new Set([1117, 2300, 2392, 2393, 2440, 2451, 2484, 2528, 2687, 2717]);
function localErrors(file, text) {
  const options = { noResolve: true, noLib: true, noEmit: true, skipLibCheck: false,
    target: ts.ScriptTarget.ESNext, module: ts.ModuleKind.ESNext, jsx: ts.JsxEmit.Preserve };
  const f = '/' + file;
  const sf = ts.createSourceFile(f, text, options.target, true);
  const host = ts.createCompilerHost(options);
  host.getSourceFile = name => name === f ? sf : undefined;
  host.readFile = name => name === f ? text : undefined;
  host.fileExists = name => name === f;
  const program = ts.createProgram([f], options, host);
  const result = new Map();
  for (const d of [...program.getSyntacticDiagnostics(sf), ...program.getSemanticDiagnostics(sf)]) {
    if (!localCodes.has(d.code)) continue;
    const key = d.code + ' ' + ts.flattenDiagnosticMessageText(d.messageText, ' ');
    const lines = result.get(key) ?? [];
    lines.push(sf.getLineAndCharacterOfPosition(d.start).line + 1);
    result.set(key, lines);
  }
  return result;
}
function imports(text, file) {
  const sf = ts.createSourceFile(file, text, ts.ScriptTarget.ESNext, false);
  return new Set(sf.statements.filter(n => ts.isImportDeclaration(n) || ts.isExportDeclaration(n))
    .map(n => n.moduleSpecifier?.text).filter(s => typeof s === 'string' && s.startsWith('.')));
}
function possibleTargets(file, name) {
  const target = path.posix.normalize(path.posix.join(path.posix.dirname(file), name));
  if (/\.(js|jsx|mjs|cjs)$/.test(target)) {
    const ext = { js: ['ts', 'tsx', 'd.ts'], jsx: ['tsx', 'ts'], mjs: ['mts', 'd.mts'], cjs: ['cts', 'd.cts'] };
    return ext[target.split('.').at(-1)].map(v => target.replace(/\.[^.]+$/, '.' + v));
  }
  if (path.posix.extname(target)) return [target];
  return ['.ts', '.tsx', '.d.ts', '/index.ts', '/index.tsx', '/index.d.ts'].map(v => target + v);
}
const tip = git('rev-parse', '--verify', '--end-of-options', values.tip + '^{commit}').trim();
const rows = git('rev-list', '--parents', '--first-parent', '-n', String(window), tip).trim().split('\n');
const pairs = rows.map(r => r.split(' ')).filter(a => a.length === 3);
const count = Math.min(pairs.length, sample);
const summary = { tip, typescript: ts.version, window: rows.length, eligible: pairs.length,
  sampled: count, examined: 0, missingBase: 0, errors: [], sharedFiles: 0, checkedShared: 0,
  importFiles: 0, checkedImports: 0, candidates: [] };
const scratch = mkdtempSync(path.join(tmpdir(), 'typesmith-merge-tree-'));
mkdirSync(path.join(scratch, 'objects'));
// Git's alternate object directory list accepts C-quoted entries. Quote even
// ordinary directories so a path delimiter within the checkout stays literal.
function alternateEntry(directory) {
  return '"' + directory.replace(/[\x00-\x1f\x7f"\\]/g, char =>
    char === '"' || char === '\\' ? '\\' + char : '\\' + char.charCodeAt(0).toString(8).padStart(3, '0')) + '"';
}
const mergeEnv = { ...process.env, GIT_OBJECT_DIRECTORY: path.join(scratch, 'objects'),
  GIT_ALTERNATE_OBJECT_DIRECTORIES: alternateEntry(git('rev-parse', '--path-format=absolute', '--git-path', 'objects').replace(/\n$/, '')) };
try {
  for (let i = 0; i < count; i++) {
    const [merge, left, right] = pairs[Math.floor(i * pairs.length / count)];
    try {
      const base = uniqueBase(left, right);
      if (!base) { summary.missingBase++; continue; }
      const parents = [left, right];
      const sides = parents.map(p => diff(base, p));
      const shared = [...sides[0].keys()].filter(f => sides[1].has(f) && sides.every(m => m.get(f) !== 'D'));
      const hits = [];
      summary.sharedFiles += shared.length;
      for (const file of select(shared, merge)) {
        const mergedEntry = git('--literal-pathspecs', 'ls-tree', '-z', merge, '--', file);
        if (!mergedEntry.startsWith('100')) continue;
        const merged = localErrors(file, source(merge, file));
        summary.checkedShared++;
        if (!merged.size) continue;
        const previous = parents.map(p => localErrors(file, source(p, file)));
        for (const [message, lines] of merged) {
          if (previous.every(p => !p.has(message))) hits.push({ kind: 'file-local', file, message, lines });
        }
      }
      for (let side = 0; side < 2; side++) {
        const deleted = new Set([...sides[side]].filter(([, v]) => v === 'D').map(([k]) => k));
        if (!deleted.size) continue;
        const files = [...sides[1 - side]].filter(([, v]) => v === 'M' || v === 'A').map(([k]) => k);
        summary.importFiles += files.length;
        for (const file of select(files, merge)) {
          summary.checkedImports++;
          const current = imports(source(parents[1 - side], file), file);
          const possible = [...current].map(specifier => ({ specifier, targets: possibleTargets(file, specifier) }))
            .filter(v => v.targets.some(p => deleted.has(p)));
          if (!possible.length) continue;
          const original = sides[1 - side].get(file) === 'M' ? imports(source(base, file), file) : new Set();
          if (!git('--literal-pathspecs', 'ls-tree', '-z', merge, '--', file).startsWith('100')) continue;
          const merged = imports(source(merge, file), file);
          for (const { specifier, targets } of possible) {
            if (!original.has(specifier) && merged.has(specifier) && !git('--literal-pathspecs', 'ls-tree', '-z', merge, '--', ...targets)) {
              hits.push({ kind: 'deleted-relative-import-lead', file, specifier, targets: targets.filter(p => deleted.has(p)) });
            }
          }
        }
      }
      if (hits.length) {
        const tree = run(['merge-tree', '--write-tree', left, right], { ...mergeEnv, GIT_ATTR_SOURCE: left });
        if (tree.error) throw tree.error;
        if (tree.status !== 0 && tree.status !== 1) {
          throw Error(tree.stderr || `git merge-tree failed with status ${tree.status}, signal ${tree.signal}`);
        }
        const exactCleanTree = tree.status === 0 && tree.stdout.split('\n')[0] === git('rev-parse', merge + '^{tree}').trim();
        summary.candidates.push({ merge, left, right, base, exactCleanTree, hits });
      }
      summary.examined++;
    } catch (error) { summary.errors.push({ merge, error: error.message.slice(0, 320) }); }
  }
  process.stdout.write(JSON.stringify(summary, null, 2) + '\n');
} finally { rmSync(scratch, { recursive: true, force: true }); }
