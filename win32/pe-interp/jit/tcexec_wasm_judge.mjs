// tcexec_wasm.sh's verdict: the shards' totals against tcexec_wasm.known.
//   node tcexec_wasm_judge.mjs <logs> <shards> <ok|failed: the tests on the build host> <native loads> <all|some> <known file>
//   node tcexec_wasm_judge.mjs --self-test
// `all`: the dump is of every test, so the least number of runs and each named failure are owed; `some`: of a filter's
// tests, where a named failure may be absent but has its exact count if it is there.
import assert from 'node:assert/strict';
import fs from 'node:fs';

function readKnown(text) {
  const known = { runs: 0, failed: new Map() };
  for (const line of text.split('\n')) {
    const w = line.replace(/#.*/, '').trim().split(/\s+/);
    if (w[0] === '') continue;
    if (w[0] === 'runs' && w.length === 2 && +w[1] > 0) known.runs = +w[1];
    else if (w[0] === 'failed' && w.length === 4 && +w[2] > 0 && +w[3] > 0 && !known.failed.has(w[1])) known.failed.set(w[1], +w[2]);
    else throw new Error(`tcexec_wasm.known: ${line}`);
  }
  if (!known.runs) throw new Error('tcexec_wasm.known has no least number of runs');
  return known;
}

/// Why the run doesn't pass: [] if it does. `failed`: test -> failed runs.
function verdict({ total, failed, missing, tests, all }, known) {
  const why = [];
  if (missing.length) why.push(`shards that didn't finish: ${missing.join(', ')}`);
  if (tests !== 'ok') why.push('the tests failed on the build host');
  if (total.loads_broken !== 0) why.push(`${total.loads_broken} loads broken`);
  if (!(total.runs > 0)) why.push('no run was repeated');
  else if (all && total.runs < known.runs) why.push(`${total.runs} runs, at least ${known.runs} are expected`);
  let sum = 0;
  for (const [test, n] of failed) {
    sum += n;
    const named = known.failed.get(test) ?? 0;
    if (n !== named) why.push(`${test}: ${n} runs failed, ${named} named`);
  }
  if (sum !== total.failed) why.push(`${total.failed} runs failed, ${sum} of them have a test's name`);
  if (all) for (const [test, n] of known.failed) if (!failed.has(test)) why.push(`${test}: none failed, ${n} named (take the line out)`);
  return why;
}

function selfTest() {
  const known = readKnown('# a\nruns 10\nfailed a 2 7\n');
  const good = { total: { runs: 10, loads_broken: 0, failed: 2 }, failed: new Map([['a', 2]]), missing: [], tests: 'ok', all: true };
  assert.deepEqual(verdict(good, known), []);
  const bad = (change) => assert.equal(verdict({ ...good, ...change }, known).length, 1, JSON.stringify(change));
  bad({ missing: [1] });
  bad({ tests: 'failed' });
  bad({ total: { ...good.total, loads_broken: 1 } });
  bad({ total: { ...good.total, loads_broken: undefined } });
  bad({ total: { ...good.total, runs: 9 } });
  bad({ total: { ...good.total, runs: 0 } });
  bad({ total: { ...good.total, failed: 1 }, failed: new Map([['a', 1]]) });
  bad({ total: { ...good.total, failed: 3 }, failed: new Map([['a', 2], ['b', 1]]) });
  bad({ total: { ...good.total, failed: 3 } });
  bad({ total: { ...good.total, failed: 0 }, failed: new Map() });
  assert.deepEqual(verdict({ ...good, all: false, total: { runs: 1, loads_broken: 0, failed: 0 }, failed: new Map() }, known), []);
  for (const text of ['', 'failed a 2 7', 'runs 1\nfailed a 2', 'runs 1\nfailed a 2 7\nfailed a 3 7']) assert.throws(() => readKnown(text));
  console.log('tcexec_wasm_judge.mjs: self-test ok');
}

if (process.argv[2] === '--self-test') {
  selfTest();
  process.exit(0);
}
const [logs, jobs, tests, native, which, knownFile] = process.argv.slice(2);
const known = readKnown(fs.readFileSync(knownFile, 'utf8'));
const total = {};
const imports = {};
const failed = new Map();
const missing = [];
for (let k = 0; k < +jobs; k++) {
  const file = `${logs}/shard-${k}.log`;
  const line = fs.existsSync(file) && fs.readFileSync(file, 'utf8').split('\n').find((l) => l.startsWith('summary '));
  if (!line) {
    missing.push(`${k} (${file})`);
    continue;
  }
  const s = JSON.parse(line.slice(8));
  for (const [key, v] of Object.entries(s)) if (typeof v === 'number') total[key] = (total[key] ?? 0) + v;
  for (const [key, v] of Object.entries(s.imports)) imports[key] = (imports[key] ?? 0) + v;
  for (const l of fs.readFileSync(`${logs}/shard-${k}.jsonl`, 'utf8').split('\n')) {
    const r = l && JSON.parse(l);
    if (r?.failed?.length) failed.set(r.test, (failed.get(r.test) ?? 0) + r.failed.length);
  }
}
console.log(`tcexec_wasm: ${Object.entries(total).map(([k, v]) => `${k}=${v}`).join(', ')}`);
console.log(`tcexec_wasm: loads of an x86-64 variant only, not repeated: ${native}; imports the modules took: ` +
  (Object.entries(imports).sort().map(([k, v]) => `${k}=${v}`).join(', ') || 'none'));
const why = verdict({ total, failed, missing, tests, all: which === 'all' }, known);
for (const w of why) console.log(`tcexec_wasm: ${w}`);
const named = why.length ? 0 : total.failed;
console.log(`tcexec_wasm: ${why.length ? 'FAIL' : 'PASS'}${named ? ` (${named} failed runs, each named in ${knownFile.split('/').pop()})` : ''}`);
process.exit(why.length ? 1 : 0);
