import test from 'node:test';
import assert from 'node:assert/strict';
import { dupModelNames, installedCatalog, limitTeamModels, setTeamModelOn, setTeamRecency, TEAM_LIMIT, toggleTeamModel } from '../src/team-catalog.ts';

const models = n => [{ id: 'default' }, ...Array.from({ length: n }, (_, i) => ({ id: `m${i}` }))];
const ids = result => result.models.map(m => m.id);

test('installed team catalogs discover every installed harness, zcode included', async () => {
  const fallback = [{ id: 'default', name: 'Default' }];
  const providers = [
    { id: 'codex', name: 'Codex', installed: true, models: fallback },
    { id: 'zcode', name: 'ZCode', installed: true, models: fallback },
    { id: 'kimi', name: 'Kimi Code', installed: true, models: fallback },
    { id: 'claude', name: 'Claude Code', installed: false, models: fallback },
  ];
  const discovered = [];
  const result = await installedCatalog(providers, async id => {
    discovered.push(id);
    if (id === 'kimi') throw new Error('Discovery unavailable');
    return [{ id: 'gpt-6-luna', name: 'GPT-6-Luna' }];
  });
  const expected = [['codex', 'gpt-6-luna'], ['zcode', 'gpt-6-luna'], ['kimi', 'default']];
  assert.deepEqual(result.catalog.map(p => [p.provider, p.model]), expected);
  assert.deepEqual(result.roster.map(p => [p.provider, p.model]), expected);
  assert.deepEqual(discovered, ['codex', 'zcode', 'kimi']);
});

test('team discovery keeps advertised Devin Medium within the cap without recent usage', async t => {
  const medium = 'swe-2-1-medium';
  const providers = [{ id: 'devin', name: 'Devin', installed: true, models: [{ id: 'default', name: 'Default' }] }];
  const advertised = [...models(12), { id: medium }, { id: 'swe-2-1-medium-lightning' }]
    .map(({ id }) => ({ id, name: id }));
  const recent = Array.from({ length: 12 }, (_, i) => `m${i}`);
  setTeamRecency({ used: () => recent, unlimited: () => false });
  t.after(() => setTeamRecency({ used: () => [], unlimited: () => false }));
  const pool = async catalog => (await installedCatalog(providers, async () => catalog)).catalog.map(p => p.model);
  assert.deepEqual(await pool(advertised), ['default', ...recent.slice(0, TEAM_LIMIT - 1), medium]);
  assert.deepEqual(await pool(advertised.filter(m => m.id !== medium)), ['default', ...recent.slice(0, TEAM_LIMIT)]);
  assert.deepEqual((await installedCatalog(providers, async () => { throw new Error('discovery unavailable'); })).catalog.map(p => p.model), ['default']);
});

test('discovered Codex GPT-6.3 Astra stays in a long automatic pool and can be turned off and back on', async t => {
  const astra = 'gpt-6.3-astra';
  const providers = [{ id: 'codex', name: 'Codex', installed: true, models: [{ id: 'default', name: 'Default' }] }];
  const recent = Array.from({ length: 12 }, (_, i) => `m${i}`);
  const store = new Map();
  globalThis.localStorage = { getItem: k => store.get(k) ?? null, setItem: (k, v) => store.set(k, String(v)) };
  globalThis.window = new EventTarget();
  setTeamRecency({ used: () => recent, unlimited: () => false });
  t.after(() => { setTeamRecency({ used: () => [], unlimited: () => false }); delete globalThis.localStorage; delete globalThis.window; });
  const long = [...models(12), { id: astra }].map(({ id }) => ({ id, name: id }));
  const short = [{ id: 'default', name: 'Default' }, { id: 'm0', name: 'm0' }, { id: astra, name: astra }];
  const pool = async catalog => (await installedCatalog(providers, async () => catalog)).catalog.map(p => p.model);
  assert.deepEqual(await pool(long), ['default', ...recent.slice(0, TEAM_LIMIT - 1), astra]);
  assert.deepEqual(await pool(long.filter(m => m.id !== astra)), ['default', ...recent.slice(0, TEAM_LIMIT)]);
  for (const catalog of [long, short]) {
    setTeamModelOn('codex', catalog, astra, false);
    assert.equal((await pool(catalog)).includes(astra), false);
    assert.deepEqual(JSON.parse(store.get('pandacode.team-models.added.codex')), []);
    setTeamModelOn('codex', catalog, astra, true);
    assert.equal((await pool(catalog)).includes(astra), true);
    assert.deepEqual(JSON.parse(store.get('pandacode.team-models.excluded.codex')), []);
  }
  assert.deepEqual(await pool(short), ['default', 'm0', astra]);
});

test('the preferred team model can be turned off and restored without using an added slot', () => {
  const model = 'swe-2-1-medium';
  const catalog = [...models(12), { id: model }];
  const limit = { recent: [], added: [], preferred: model };
  const off = toggleTeamModel(catalog, limit, model, false);
  assert.deepEqual(off, { added: [], excluded: [model] });
  assert.deepEqual(ids(limitTeamModels(catalog, { ...limit, ...off })), ['default']);
  assert.deepEqual(ids(limitTeamModels([{ id: model }], { ...limit, ...off })), []);
  const on = toggleTeamModel(catalog, { ...limit, ...off }, model, true);
  assert.deepEqual(on, { added: [], excluded: [] });
  assert.deepEqual(ids(limitTeamModels(catalog, { ...limit, ...on })), ['default', model]);
});

test('a long catalog keeps default and its most recent models in the catalog', () => {
  const recent = ['gone', 'm3', 'm3', ...Array.from({ length: 15 }, (_, i) => `m${14 - i}`)];
  const result = limitTeamModels(models(20), { recent, added: [] });
  assert.equal(result.limited, true);
  assert.equal(result.total, 20);
  assert.equal(result.recent.size, TEAM_LIMIT);
  assert.deepEqual([...result.recent], ['m3', 'm14', 'm13', 'm12', 'm11', 'm10', 'm9', 'm8', 'm7', 'm6']);
  assert.deepEqual(ids(result), ['default', 'm3', 'm6', 'm7', 'm8', 'm9', 'm10', 'm11', 'm12', 'm13', 'm14']);
});

test('added models join the recent ones', () => {
  const result = limitTeamModels(models(20), { recent: ['m0'], added: ['m19', 'm5'] });
  assert.deepEqual(ids(result), ['default', 'm0', 'm5', 'm19']);
  assert.deepEqual([...result.recent], ['m0']);
});

test('ten models or fewer (default not counted) pass through', () => {
  const result = limitTeamModels(models(10), { recent: [], added: [] });
  assert.equal(result.limited, false);
  assert.deepEqual(ids(result), ids({ models: models(10) }));
});

test('an unlimited catalog (OpenCode with a saved selection) passes through', () => {
  const result = limitTeamModels(models(300), { recent: ['m1'], added: [], unlimited: true });
  assert.equal(result.limited, false);
  assert.equal(result.models.length, 301);
});

test('an excluded recent model leaves the catalog and the next recent one takes its place (issue #315)', () => {
  const recent = Array.from({ length: 15 }, (_, i) => `m${i}`);
  const result = limitTeamModels(models(20), { recent, added: [], excluded: ['m0'] });
  assert.equal(result.limited, true);
  assert.deepEqual([...result.recent], ['m1', 'm2', 'm3', 'm4', 'm5', 'm6', 'm7', 'm8', 'm9', 'm10']);
  assert.deepEqual(ids(result), ['default', 'm1', 'm2', 'm3', 'm4', 'm5', 'm6', 'm7', 'm8', 'm9', 'm10']);
});

test('an exclusion hides a model entirely until it is added again', () => {
  const dropped = limitTeamModels(models(20), { recent: ['m19'], added: ['m19'], excluded: ['m19'] });
  assert.deepEqual(ids(dropped), ['default']);
  const back = limitTeamModels(models(20), { recent: ['m19'], added: [], excluded: [] });
  assert.deepEqual(ids(back), ['default', 'm19']);
});

test('exclusions never apply to short or unlimited catalogs', () => {
  assert.deepEqual(ids(limitTeamModels(models(10), { recent: ['m3'], added: [], excluded: ['m3'] })), ids(limitTeamModels(models(10), { recent: [], added: [] })));
  assert.equal(limitTeamModels(models(300), { recent: [], added: [], excluded: ['m1'], unlimited: true }).models.length, 301);
});

test('toggling uses the exclusion list only for a model recency would keep', () => {
  const recent = Array.from({ length: 12 }, (_, i) => `m${i}`);
  const limit = { recent, added: [], excluded: [] };
  // In the recent slots: off excludes it, on clears that.
  const off = toggleTeamModel(models(20), limit, 'm0', false);
  assert.deepEqual(off, { added: [], excluded: ['m0'] });
  assert.deepEqual(toggleTeamModel(models(20), { ...limit, ...off }, 'm0', true), { added: [], excluded: [] });
  // A recent model past the slots is really off, so on must add it, and off then just un-adds it.
  const on = toggleTeamModel(models(20), limit, 'm11', true);
  assert.deepEqual(on, { added: ['m11'], excluded: [] });
  assert.deepEqual(toggleTeamModel(models(20), { ...limit, ...on }, 'm11', false), { added: [], excluded: [] });
  // Never recent: only the added list moves.
  assert.deepEqual(toggleTeamModel(models(20), limit, 'm15', true), { added: ['m15'], excluded: [] });
});

test('dupModelNames finds only the names a catalog uses more than once', () => {
  const dupes = dupModelNames([
    { id: 'deepseek/deepseek-flash', name: 'DeepSeek V4.1 Flash' },
    { id: 'default', name: 'Default model' },
    { id: 'opencode-go/deepseek-v4.1-flash', name: 'DeepSeek V4.1 Flash' },
    { id: 'anthropic/claude-sonnet-4', name: 'Claude Sonnet 4' },
  ]);
  assert.deepEqual([...dupes], ['DeepSeek V4.1 Flash']);
});
