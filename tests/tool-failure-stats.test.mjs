import test from 'node:test';
import assert from 'node:assert/strict';

const memory = new Map();
globalThis.localStorage = { getItem: key => memory.get(key) ?? null, setItem: (key, value) => memory.set(key, String(value)), removeItem: key => memory.delete(key) };
/** Something saved by an earlier session: present before the first import, so the store must pick it up lazily. */
memory.set('pandacode.tool-failure-stats.v1', JSON.stringify([{ key: 'saved-tool', label: 'saved-tool', kind: 'tool', runs: 3, failures: 1, blocked: 0, lastRunAt: 1, days: [{ day: '2020-01-01', runs: 3, failures: 1 }] }]));
const { recordTool, recordToolFromContent, resetToolStats, toolStats } = await import('../src/tool-failure-stats.ts');

const STORE_KEY = 'pandacode.tool-failure-stats.v1';
const stored = value => JSON.stringify({ type: 'tool_activity', version: 1, ...value });
const TODAY = new Date().toISOString().slice(0, 10);
/** A settled Bash call: `command` decides the key (its first token), `output` decides how it is counted. */
const bash = (id, command, status, output = '') => ({ id, name: 'Bash', status, input: JSON.stringify({ command }), output });

test('stats saved by an earlier session load on first use, and writes save back', () => {
  assert.deepEqual(toolStats().map(stat => stat.key), ['saved-tool'], 'the seeded entry loads without any recording');
  recordTool(bash('b1', 'git status', 'completed'));
  const saved = JSON.parse(memory.get(STORE_KEY));
  assert.ok(saved.some(stat => stat.key === 'git'), 'the new tally is written through to storage');
  assert.ok(saved.some(stat => stat.key === 'saved-tool'), 'earlier tallies are kept');
});

test('a call is counted once, no matter how often it is recorded', () => {
  memory.clear(); resetToolStats();
  const run = bash('same-1', 'git status', 'completed');
  recordTool(run);
  recordTool(run);
  recordToolFromContent(stored(run));
  recordTool({ name: 'Bash', status: 'completed', input: '{"command":"git status"}', output: '' });
  recordTool({ name: 'Bash', status: 'completed', input: '{"command":"git status"}', output: '' });
  const git = toolStats().find(stat => stat.key === 'git');
  assert.equal(git.runs, 2, 'one id-tagged call plus one fingerprinted lookalike');
  assert.equal(toolStats().length, 1);
});

test('running records and undecodable content are ignored', () => {
  memory.clear(); resetToolStats();
  recordToolFromContent(stored({ ...bash('r1', 'git status', 'completed'), status: 'running' }));
  recordToolFromContent('nonsense, not JSON');
  recordToolFromContent(JSON.stringify(bash('r2', 'git status', 'completed'))); // lacks the record type and version
  recordTool({ name: 'Bash', status: 'running', input: '{"command":"git status"}', output: '' });
  assert.equal(toolStats().length, 0);
  recordToolFromContent(stored(bash('r1', 'git status', 'completed')));
  assert.deepEqual(toolStats().map(stat => stat.key), ['git']);
});

test('a shell call keys on its first command token; other tools key on their name', () => {
  memory.clear(); resetToolStats();
  recordTool(bash('s1', 'git status --porcelain', 'completed'));
  recordTool(bash('s2', 'npm test', 'completed'));
  recordTool({ id: 's3', name: 'Read', status: 'completed', input: '{"file_path":"/tmp/a.ts"}', output: 'ok' });
  const git = toolStats().find(stat => stat.key === 'git');
  assert.deepEqual([git.label, git.kind], ['Bash · git', 'shell']);
  const npm = toolStats().find(stat => stat.key === 'npm');
  assert.deepEqual([npm.label, npm.kind], ['Bash · npm', 'shell']);
  const read = toolStats().find(stat => stat.key === 'Read');
  assert.deepEqual([read.label, read.kind], ['Read', 'read']);
  assert.equal(toolStats().length, 3);
});

test('failures and refusals count separately, and a failure keeps a bounded last error', () => {
  memory.clear(); resetToolStats();
  const long = 'git fatal: something went wrong. '.repeat(20);
  recordTool(bash('f1', 'npm test', 'failed', long));
  recordTool(bash('f2', 'npm install', 'failed', '<tool_use_error>Blocked: npm install left the project dir.</tool_use_error>'));
  recordTool(bash('f3', 'npm outdated', 'failed', "Permission to use Bash has been denied by the user."));
  const npm = toolStats().find(stat => stat.key === 'npm');
  assert.deepEqual([npm.runs, npm.failures, npm.blocked], [3, 1, 2], 'a refusal is not a failure');
  assert.ok(npm.lastError.length <= 200, `bounded error slice (${npm.lastError.length})`);
  assert.match(npm.lastError, /git fatal/);
  assert.equal(typeof npm.lastErrorAt, 'number');
  recordTool(bash('f4', 'git status', 'completed'));
  const clean = toolStats().find(stat => stat.key === 'git');
  assert.equal(clean.lastError, undefined, 'a completed call keeps no error');
});

test('days keep only the last 30, pruned when the tool is recorded again', () => {
  memory.clear(); resetToolStats();
  recordTool(bash('d1', 'git status', 'completed'));
  const stat = toolStats().find(entry => entry.key === 'git');
  stat.days.unshift({ day: '2020-01-01', runs: 4, failures: 4 });
  recordTool(bash('d2', 'git log -1', 'completed'));
  const after = toolStats().find(entry => entry.key === 'git');
  assert.deepEqual(after.days.map(day => day.day), [TODAY], 'the stale day is pruned on write');
  assert.equal(after.days[0].runs, 2, 'both calls land in today\'s bucket');
  assert.deepEqual([after.days[0].failures, after.runs], [0, 2]);
});

test('the store holds at most 300 tools, dropping the one that ran longest ago', () => {
  memory.clear(); resetToolStats();
  for (let at = 0; at < 301; at++) recordTool({ id: `t${at}`, name: `tool-${at}`, status: 'completed', input: '{}', output: '' });
  const keys = toolStats().map(stat => stat.key);
  assert.equal(keys.length, 300);
  assert.equal(keys.includes('tool-0'), false, 'the oldest entry is evicted');
  assert.equal(keys.includes('tool-300'), true, 'the newest entry stays');
});

test('most failing tools first, then the busiest', () => {
  memory.clear(); resetToolStats();
  const run = (key, id, status) => recordTool(bash(id, `${key} ${id}`, status));
  run('alpha', 'a1', 'failed'); run('alpha', 'a2', 'failed');
  run('beta', 'b1', 'failed'); run('beta', 'b2', 'failed'); run('beta', 'b3', 'completed');
  run('gamma', 'g1', 'failed'); run('gamma', 'g2', 'completed'); run('gamma', 'g3', 'completed');
  run('delta', 'd1', 'completed'); run('delta', 'd2', 'completed');
  assert.deepEqual(toolStats().map(stat => stat.key), ['beta', 'alpha', 'gamma', 'delta']);
  assert.deepEqual(toolStats().map(stat => stat.failures), [2, 2, 1, 0]);
});

test('resetToolStats clears the tallies and what was recorded this session', () => {
  memory.clear(); resetToolStats();
  const run = bash('z1', 'git status', 'failed', 'fatal: no repository');
  recordTool(run);
  resetToolStats();
  assert.equal(toolStats().length, 0);
  assert.equal(memory.get(STORE_KEY), '[]');
  recordTool(run);
  assert.equal(toolStats()[0].failures, 1, 'a reset call counts again from scratch');
});
