import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';

const DOC = 'docs/db-benchmarks.md';
// The one release whose measured src-tauri pin this file checks. CI's main-push gate (.github/workflows/ci.yml)
// reads this line and runs only while package.json's version equals it and tag v<PINNED_VERSION> does not exist.
const PINNED_VERSION = '0.3.172';
const version = PINNED_VERSION;
const NOTES = `releases/${version}.md`;
const doc = readFileSync(DOC, 'utf8');
const record = readFileSync('docs/db-benchmarks-data/delta-d15b6726/final.txt', 'utf8');
const field = (name) => record.match(new RegExp(`^${name}=(.+)$`, 'm'))?.[1];
const pin = doc.match(/\*\*Candidate pin for v([\d.]+)\.\*\* The local release commit must reproduce src-tauri subtree `([0-9a-f]{40})` \(`git rev-parse HEAD:src-tauri`\)/);

test('the database benchmark report pins the measured source and host', () => {
  assert.ok(pin, `${DOC} must state its release pin`);
  assert.equal(pin[1], version);
  assert.equal(pin[2], field('TO_SUBTREE'));
  assert.equal(doc.match(/\*\*Candidate pin for v/g)?.length, 1);
  const historical = readFileSync('docs/db-benchmarks-data/delta-d15b6726/historical-final.txt', 'utf8');
  const tree = historical.match(/^TO_TREE=(.+)$/m)[1];
  const subtree = historical.match(/^TO_SUBTREE=(.+)$/m)[1];
  assert.ok(doc.includes(`**Historical probe tree after this check.** Git tree \`${tree}\` has src-tauri subtree \`${subtree}\``));
  for (const key of ['AFTER_COMMIT', 'TO_TREE', 'MEASURED_BASE', 'HOST']) {
    assert.ok(field(key) && doc.includes(field(key)), `${DOC} must include the measured ${key}`);
  }
  assert.match(doc, /Release evidence from InstaBox/);
});

test(`${NOTES} cites the measured src-tauri subtree`, () => {
  const notes = readFileSync(NOTES, 'utf8');
  const cited = [...notes.matchAll(/\bsrc-tauri`? subtree `([0-9a-f]+)`/g)];
  assert.ok(cited.length && cited.every(([, hash]) => hash === pin[2]), `${NOTES} must cite the exact measured subtree`);
  assert.ok(notes.includes(field('AFTER_COMMIT')), `${NOTES} must cite the measured commit`);
  assert.ok(notes.includes(field('HOST')), `${NOTES} must cite the measurement host`);
});

const gitMissing = spawnSync('git', ['--version']).status !== 0;
test('the embedded file pin detects changed include targets without the measured commit', { skip: gitMissing }, () => {
  const work = mkdtempSync(join(tmpdir(), 'db-bench-embedded-'));
  try {
    const repo = join(work, 'checkout');
    mkdirSync(join(repo, 'src-tauri/src'), { recursive: true });
    writeFileSync(join(repo, 'src-tauri/src/lib.rs'),
      'const JS: &str = include_str!("../../external.js");\nconst DATA: &[u8] = include_bytes!("../../fixture.bin");\n');
    writeFileSync(join(repo, 'external.js'), 'export default 1;\n');
    writeFileSync(join(repo, 'fixture.bin'), Buffer.from([0xff, 0x00, 0x80]));
    const git = (...args) => {
      const run = spawnSync('git', ['-C', repo, ...args], { encoding: 'utf8' });
      assert.equal(run.status, 0, run.stderr);
      return run.stdout.trim();
    };
    git('init', '-q');
    git('add', '.');
    const tree = git('write-tree');
    const pins = spawnSync('python3', ['-I', 'scripts/db_bench/embedded.py', repo, tree], { encoding: 'utf8' });
    assert.equal(pins.status, 0, pins.stderr);
    const manifest = join(work, 'embedded-blobs.json');
    writeFileSync(manifest, pins.stdout);
    assert.deepEqual(Object.keys(JSON.parse(pins.stdout).blobs), ['external.js', 'fixture.bin']);
    const verify = () => spawnSync('python3', ['-I', '-B', '-c', [
      'import sys; sys.path.insert(0, "scripts")',
      'from pathlib import Path',
      'from db_bench.embedded import check_embedded, embedded_blobs',
      'check_embedded(Path(sys.argv[2]), sys.argv[3], embedded_blobs(Path(sys.argv[1])))',
    ].join('\n'), repo, manifest, tree], { encoding: 'utf8' });
    const original = verify();
    assert.equal(original.status, 0, original.stderr);
    writeFileSync(join(repo, 'external.js'), 'export default 2;\n');
    const changed = verify();
    assert.equal(changed.status, 1, changed.stdout);
    assert.match(changed.stderr, /Rust-embedded files differ from the measured pin: external\.js/);
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
});

test('the working tree reproduces the measured candidate src-tauri subtree and its embedded files', {
  skip: process.env.PANDACODE_CHECK_PINS !== '1' ? 'set PANDACODE_CHECK_PINS=1 to compare the pin' : gitMissing && 'needs git',
}, () => {
  const command = doc.match(/Regenerate it from the archived text logs with:\n\n```sh\n(python3 scripts\/db-bench-compare\.py [^\n]+)\n```/);
  assert.ok(command, `${DOC} must document its replay command`);
  const args = command[1].split(' ').slice(1);
  const work = mkdtempSync(join(tmpdir(), 'db-bench-pin-'));
  try {
    args[args.indexOf('--write-doc') + 1] = join(work, 'db-benchmarks.md');
    const run = spawnSync('python3', ['-I', ...args, '--check-src-tauri'], { encoding: 'utf8', timeout: 120_000 });
    assert.equal(run.status, 0, `--check-src-tauri failed:\n${run.stderr}`);
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
});

function tableRows(text) {
  return text.split('\n').filter((line) => line.startsWith('| '))
    .map((line) => line.slice(2, -2).split(' | ').map((cell) => cell.replaceAll('`', '')));
}

function comparison(baseline) {
  const title = `**${baseline} → v${pin[1]} candidate**`;
  const start = doc.indexOf(title);
  assert.ok(start >= 0, `${DOC} is missing ${title}`);
  const end = doc.indexOf('**v0.3.', start + title.length);
  return doc.slice(start, end < 0 ? undefined : end);
}

function checkComparisonNotes(notes) {
  const rows = tableRows(notes);
  const pairedCounts = [...notes.matchAll(/\b(\d+) of 54 cases against `(v[\d.]+)`/g)];
  const names = ['startup_open_reopen', 'startup_open_recovery', 'sidebar_sessions_and_reconcile',
    'agents_dock_snapshot', 'thread_open_message_page', 'prompt_activity_calendar',
    'turn_end_finish_tools_and_subagents', 'turn_changes_persist_merged_team'];
  const legacy = tableRows(comparison('v0.3.129'));
  for (const name of names) {
    const measured = legacy.find((row) => row[0] === name);
    assert.ok(measured, `missing measured case ${name}`);
    assert.deepEqual(rows.find((row) => row[0] === name), measured.slice(0, 4));
  }
  for (const baseline of ['v0.3.129', 'v0.3.165', 'v0.3.171']) {
    const compared = comparison(baseline);
    const wins = compared.match(/\*\*Wins\*\* — (\d+) \((\d+) clear/).slice(1);
    const slow = compared.match(/\*\*Slowdowns\*\* — (\d+)/)[1];
    const neutral = compared.match(/\*\*Neutral\*\* — (\d+)/)[1];
    const load = compared.match(/1-minute load across these starts and ends was (\d+\.\d+–\d+\.\d+)/)[1];
    assert.deepEqual(rows.find((row) => row[0] === baseline), [baseline, ...wins, slow, neutral, load]);
    const fullTable = compared.split('<details><summary>All 54 cases</summary>')[1].split('</details>')[0];
    const cases = tableRows(fullTable).filter((row) => row.length === 9 && Number.isFinite(Number(row[7])));
    assert.equal(cases.length, 54);
    const count = cases.filter((row) => Number(row[7]) <= 0.05).length;
    const quoted = pairedCounts.filter(([, , tag]) => tag === baseline).map(([, value]) => Number(value));
    assert.deepEqual(quoted, [count], `paired count for ${baseline}`);
    const slowdowns = tableRows(compared).filter((row) => ['trade-off', 'small slowdown'].includes(row.at(-1)));
    assert.equal(new Set(slowdowns.map((row) => row[0])).size, Number(slow));
    for (const cells of slowdowns) {
      assert.ok(notes.includes(`\`${cells[0]}\` (${cells[3]}, q ${cells[6]})`),
        `${NOTES} must cite the ${baseline} slowdown in ${cells[0]}`);
    }
  }
}

test(`${NOTES} quotes the InstaBox per-call medians, case counts and load`, () => {
  checkComparisonNotes(readFileSync(NOTES, 'utf8'));
});

test('an incorrect paired case count against v0.3.129 is rejected', () => {
  const notes = readFileSync(NOTES, 'utf8');
  const changed = notes.replace(/\b(\d+) of 54 cases against `v0\.3\.129`/,
    (_, count) => `${count === '0' ? 1 : 0} of 54 cases against \`v0.3.129\``);
  assert.notEqual(changed, notes);
  assert.throws(() => checkComparisonNotes(changed), /paired count for v0\.3\.129/);
});

test(`${NOTES} quotes the InstaBox first-open and rollback results`, () => {
  const notes = readFileSync(NOTES, 'utf8');
  const rows = tableRows(notes);
  const timings = tableRows(doc);
  for (const mode of ['cold', 'warm']) {
    const expected = ['v0.3.165', 'v0.3.171', 'AFTER'].map((build) => {
      const row = timings.find((cells) => cells[0] === mode && cells[1] === build);
      assert.ok(row, `missing first-open result for ${mode} ${build}`);
      return row[4];
    });
    assert.deepEqual(rows.find((row) => row[0] === mode), [mode, ...expected]);
  }
  const count = doc.match(/InstaBox macOS [^\n]+: (\d+) archived probe steps validated/)[1];
  assert.match(notes, new RegExp(`\\b${count}-step rollback matrix\\b`));
  assert.match(doc, /Elapsed times are informational/);
});
