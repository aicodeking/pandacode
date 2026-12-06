import test from 'node:test';
import assert from 'node:assert/strict';

const memory = new Map();
globalThis.localStorage = { getItem: key => memory.get(key) ?? null, setItem: (key, value) => memory.set(key, String(value)), removeItem: key => memory.delete(key) };
/** Something saved by an earlier session: present before the first import, so the store must pick it up lazily. */
memory.set('pandacode.tool-failure-stats.v1', JSON.stringify([{ key: 'legacy-secret-token', label: 'legacy-secret-token', kind: 'shell', lastError: 'legacy-secret-output', runs: 3, failures: 1, blocked: 0, lastRunAt: 1, days: [{ day: '2020-01-01', runs: 3, failures: 1 }] }]));
const { recordTool, recordToolFromContent, resetToolStats, toolStats } = await import('../src/tool-failure-stats.ts');

const STORE_KEY = 'pandacode.tool-failure-stats.v1';
const stored = value => JSON.stringify({ type: 'tool_activity', version: 1, ...value });
const TODAY = new Date().toISOString().slice(0, 10);
/** A settled Bash call: `command` decides the key (its first token), `output` decides how it is counted. */
const bash = (id, command, status, output = '') => ({ id, name: 'Bash', status, input: JSON.stringify({ command }), output });

test('stats saved by an earlier session load on first use, and writes save back', () => {
  assert.deepEqual(toolStats().map(stat => stat.key), ['shell'], 'the seeded entry loads under a safe category');
  recordTool(bash('b1', 'git status', 'completed'));
  const saved = JSON.parse(memory.get(STORE_KEY));
  assert.ok(saved.some(stat => stat.key === 'git'), 'the new tally is written through to storage');
  assert.ok(saved.some(stat => stat.key === 'shell' && stat.runs === 3), 'earlier tallies are kept');
  assert.doesNotMatch(memory.get(STORE_KEY), /legacy-secret/);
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

test('known shell commands and tool categories use canonical identifiers', () => {
  memory.clear(); resetToolStats();
  recordTool(bash('s1', 'git status --porcelain', 'completed'));
  recordTool(bash('s2', 'npm test', 'completed'));
  recordTool({ id: 's3', name: 'Read', status: 'completed', input: '{"file_path":"/tmp/a.ts"}', output: 'ok' });
  const git = toolStats().find(stat => stat.key === 'git');
  assert.deepEqual([git.label, git.kind], ['Shell · git', 'shell']);
  const npm = toolStats().find(stat => stat.key === 'npm');
  assert.deepEqual([npm.label, npm.kind], ['Shell · npm', 'shell']);
  const read = toolStats().find(stat => stat.key === 'read');
  assert.deepEqual([read.label, read.kind], ['Read', 'read']);
  assert.equal(toolStats().length, 3);
});

test('failures and refusals count separately, retaining only normalized errors', () => {
  memory.clear(); resetToolStats();
  const long = 'Exit code 42\n' + 'token=secret-dont-save '.repeat(20);
  recordTool(bash('f1', 'npm test', 'failed', long));
  recordTool(bash('f2', 'npm install', 'failed', '<tool_use_error>Blocked: npm install left the project dir.</tool_use_error>'));
  recordTool(bash('f3', 'npm outdated', 'failed', "Permission to use Bash has been denied by the user."));
  const npm = toolStats().find(stat => stat.key === 'npm');
  assert.deepEqual([npm.runs, npm.failures, npm.blocked], [3, 1, 2], 'a refusal is not a failure');
  assert.equal(npm.lastError, 'Exit code 42');
  assert.doesNotMatch(memory.get(STORE_KEY), /secret-dont-save/);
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
  assert.deepEqual(toolStats()[0].days.map(day => day.day), [TODAY], 'reads prune aged buckets');
  recordTool(bash('d2', 'git log -1', 'completed'));
  const after = toolStats().find(entry => entry.key === 'git');
  assert.deepEqual(after.days.map(day => day.day), [TODAY], 'the stale day is pruned on write');
  assert.equal(after.days[0].runs, 2, 'both calls land in today\'s bucket');
  assert.deepEqual([after.days[0].failures, after.runs], [0, 2]);
});

test('untrusted tool names and shell tokens collapse into bounded categories', () => {
  memory.clear(); resetToolStats();
  for (let at = 0; at < 301; at++) {
    recordTool(bash(`s${at}`, `credential-${at} npm start`, 'completed'));
    recordTool({ id: `t${at}`, name: `secret-tool-${at}`, status: 'completed', input: '{}', output: '' });
  }
  assert.deepEqual(toolStats().map(stat => [stat.key, stat.runs]), [['shell', 301], ['tool', 301]]);
  assert.doesNotMatch(memory.get(STORE_KEY), /credential|secret-tool/);
});

test('tool call IDs deduplicate within a session and can repeat across sessions', () => {
  memory.clear(); resetToolStats();
  const run = bash('one', 'git status', 'failed');
  recordTool(run, 'session-a');
  recordTool({ ...run, status: 'completed' }, 'session-a');
  recordToolFromContent(stored(run), 'session-a');
  recordToolFromContent(stored(run), 'session-b');
  recordTool({ ...run, id: 'two' }, 'session-a');
  assert.equal(toolStats()[0].runs, 3);
  assert.doesNotMatch(memory.get(STORE_KEY), /session-[ab]/);
});

test('most failing tools first, then the busiest', () => {
  memory.clear(); resetToolStats();
  const run = (key, id, status) => recordTool(bash(id, `${key} ${id}`, status));
  run('git', 'a1', 'failed'); run('git', 'a2', 'failed');
  run('npm', 'b1', 'failed'); run('npm', 'b2', 'failed'); run('npm', 'b3', 'completed');
  run('cargo', 'g1', 'failed'); run('cargo', 'g2', 'completed'); run('cargo', 'g3', 'completed');
  run('brew', 'd1', 'completed'); run('brew', 'd2', 'completed');
  assert.deepEqual(toolStats().map(stat => stat.key), ['npm', 'git', 'cargo', 'brew']);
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
