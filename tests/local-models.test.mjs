import assert from 'node:assert/strict';
import test from 'node:test';
import {
  compatibilityBadge, filterAndSortLocalModels, formatBytes, formatContext, formatParams, formatSpeed, localHostStatus, ollamaDispatchNotice, remoteModelCompatibility, remoteOllamaCompatibility, validateHostUrlInput,
} from '../src/local-models-catalog.ts';

const GiB = 1024 ** 3;
const models = [
  {
    id: 'large', name: 'Atlas Large', family: 'Atlas', runtime: 'ollama', runtimeModelId: 'atlas:70b',
    hostId: 'studio', hostName: 'Studio', description: 'Tool calling for repositories', tags: ['Agentic', 'Reasoning'],
    installed: false, downloadBytes: 40 * GiB, contextWindow: 64_000, popularityRank: 1, trendingScore: 60,
    compatibility: { tier: 'incompatible', estimatedTokPerSec: 150 },
  },
  {
    id: 'code', name: 'River Code', family: 'River', runtime: 'mlx', runtimeModelId: 'community/river-code',
    hostId: 'local-mlx', hostName: 'Local MLX', description: 'Repository refactoring', tags: ['SOTA-Coding', 'Agentic'],
    installed: true, downloadBytes: 10 * GiB, contextWindow: 128_000, popularityRank: 2, trendingScore: 90,
    compatibility: { tier: 'good', estimatedTokPerSec: 50 },
  },
  {
    id: 'mini', name: 'Atlas Mini', family: 'Atlas', runtime: 'ollama', runtimeModelId: 'atlas:7b',
    hostId: 'studio', hostName: 'Studio', description: 'Quick edits', tags: ['Fast', 'SOTA-Coding'],
    installed: true, downloadBytes: 4 * GiB, contextWindow: 32_000, popularityRank: 3, trendingScore: 90,
    compatibility: { tier: 'great', estimatedTokPerSec: 90 },
  },
  {
    id: 'reason', name: 'River Reason', family: 'River', runtime: 'mlx', runtimeModelId: 'community/river-reason',
    hostId: 'local-mlx', hostName: 'Local MLX', description: 'Long-context planning', tags: ['Reasoning'],
    installed: false, downloadBytes: 20 * GiB, contextWindow: 256_000, popularityRank: 4, trendingScore: 70,
    compatibility: { tier: 'tight', estimatedTokPerSec: null },
  },
];
const defaults = { tab: 'all', sort: 'popular', compatibleOnly: false, tag: 'all', query: '' };
const ids = (overrides, input = models) => filterAndSortLocalModels(input, { ...defaults, ...overrides }).map(model => model.id);

test('host connection status distinguishes unchecked and offline without residency support', () => {
  const host = { enabled: true, reachable: false, lastCheckedAtMs: null, lastError: null, residencySupported: false };
  assert.equal(localHostStatus(host), 'Unchecked');
  assert.equal(localHostStatus({ ...host, lastCheckedAtMs: 0 }), 'Offline');
  assert.equal(localHostStatus({ ...host, lastError: 'Connection refused' }), 'Offline');
  assert.equal(localHostStatus({ ...host, reachable: true }), 'Connected');
  assert.equal(localHostStatus({ ...host, reachable: true, enabled: false }), 'Disabled');
});

test('Ollama lifecycle consent is scoped to Load and Unload on the confirmed host revision', () => {
  assert.match(ollamaDispatchNotice, /Load and Unload for this Ollama host revision only/);
  assert.match(ollamaDispatchNotice, /Conversation prompts require separate confirmation/);
});

test('local catalog filters by runtime, installation, host, and compatibility', () => {
  for (const [tab, expected] of [
    ['all', ['large', 'code', 'mini', 'reason']],
    ['mlx', ['code', 'reason']],
    ['ollama', ['large', 'mini']],
    ['installed', ['code', 'mini']],
  ]) {
    assert.deepEqual(ids({ tab }), expected, tab);
  }
  assert.deepEqual(ids({ compatibleOnly: true }), ['code', 'mini', 'reason']);
  assert.deepEqual(ids({ tab: 'ollama', compatibleOnly: true }), ['mini']);
  assert.deepEqual(ids({ tab: 'installed', hostId: 'studio' }), ['mini']);
});

test('local catalog sorts by each metric and breaks trending ties by popularity', () => {
  const input = Object.freeze(models.toReversed());
  for (const [sort, expected] of [
    ['popular', ['large', 'code', 'mini', 'reason']],
    ['trending', ['code', 'mini', 'reason', 'large']],
    ['fastest', ['mini', 'code', 'reason', 'large']],
    ['size', ['mini', 'code', 'reason', 'large']],
    ['context', ['reason', 'code', 'large', 'mini']],
  ]) {
    assert.deepEqual(ids({ sort }, input), expected, sort);
  }
});

test('local catalog popularity compares shared rank after MLX downloads reorder MLX slots', () => {
  const refreshed = models.map((model, index) => ({
    ...model, downloadsCount: [null, 100, 200, 100][index],
  }));
  assert.deepEqual(ids({ sort: 'popular' }, refreshed), ['large', 'code', 'mini', 'reason']);
  assert.deepEqual(ids({ sort: 'trending' }, refreshed), ['code', 'mini', 'reason', 'large']);

  // The overview assigns refreshed MLX models to the existing MLX rank slots.
  const updated = refreshed.map(model => {
    if (model.id === 'reason') return { ...model, popularityRank: 2, downloadsCount: 300 };
    if (model.id === 'code') return { ...model, popularityRank: 4 };
    return model;
  });
  assert.deepEqual(ids({ sort: 'popular' }, updated), ['large', 'reason', 'mini', 'code']);
  assert.deepEqual(ids({ tab: 'mlx', sort: 'popular' }, updated), ['reason', 'code']);
});

test('local catalog deduplicates uninstalled offers across LAN hosts and keeps installed copies', () => {
  const offer = models[0];
  const lanOffer = (hostId, popularityRank, installed = false) => ({
    ...offer, id: hostId, hostId, popularityRank, installed,
  });
  const input = [
    lanOffer('lan-west', 5), lanOffer('lan-east', 1), lanOffer('lan-north', 6, true),
    lanOffer('lan-south', 7, true), ...models.slice(1),
  ];
  assert.deepEqual(ids({}, input), ['lan-east', 'code', 'mini', 'reason', 'lan-north', 'lan-south']);
  assert.deepEqual(ids({ hostId: 'lan-west' }, input), ['lan-west']);
  assert.deepEqual(ids({ tab: 'installed' }, input), ['code', 'mini', 'lan-north', 'lan-south']);
});

test('the compatible filter uses the selected destination fit instead of the stored local fit', () => {
  const offer = { ...models[0], ramRequiredBytes: 50 * GiB, localCompatibility: models[0].compatibility };
  const lanOffer = { ...offer, compatibility: remoteOllamaCompatibility(offer) };
  assert.equal(lanOffer.compatibility.tier, 'unknown');
  assert.equal(lanOffer.compatibility.label, 'Unknown fit');
  assert.equal(lanOffer.compatibility.reason, 'The remote host has not reported its hardware capacity.');
  assert.equal(lanOffer.compatibility.requiredMemoryBytes, 50 * GiB);
  assert.deepEqual(ids({ compatibleOnly: true }, [offer]), []);
  assert.deepEqual(ids({ compatibleOnly: true }, [lanOffer]), []);
  assert.deepEqual(ids({}, [lanOffer]), [offer.id]);
  assert.deepEqual(ids({ compatibleOnly: true }, [{ ...lanOffer, compatibility: models[1].compatibility }]), [offer.id]);
});

test('configured LAN RAM and bandwidth produce capacity tiers and descending throughput', () => {
  const host = { scope: 'lan', hardwareRamGb: 48, hardwareBandwidthGbs: 380 };
  const model = { ...models[2], downloadBytes: 18 * GiB, paramsBillions: 30, activeParamsBillions: 3.3 };
  assert.equal(remoteOllamaCompatibility(model, { scope: 'lan' }).tier, 'unknown');
  assert.equal(remoteOllamaCompatibility(model, { ...host, hardwareBandwidthGbs: null }).estimatedTokPerSec, null);
  const offer = (id, ramGb, patch = {}) => {
    const candidate = { ...model, ...patch, id, ramRequiredBytes: ramGb * GiB };
    return { ...candidate, compatibility: remoteOllamaCompatibility(candidate, host) };
  };
  const moe = offer('moe', 25);
  const dense = offer('dense', 36, { activeParamsBillions: null });
  const tight = offer('tight', 45, { downloadBytes: 30 * GiB, activeParamsBillions: null });
  const tooLarge = offer('too-large', 49);
  assert.deepEqual([moe, dense, tight, tooLarge].map(model => model.compatibility.tier), ['great', 'good', 'tight', 'incompatible']);
  assert.ok(moe.compatibility.estimatedTokPerSec > dense.compatibility.estimatedTokPerSec);
  assert.ok(dense.compatibility.estimatedTokPerSec > tight.compatibility.estimatedTokPerSec);
  assert.equal(tooLarge.compatibility.estimatedTokPerSec, null);
  assert.deepEqual(ids({ sort: 'fastest' }, [tooLarge, tight, dense, moe]), ['moe', 'dense', 'tight', 'too-large']);
});

test('discrete LAN VRAM constrains fit and reduces throughput when most weights stay in system RAM', () => {
  const model = { ...models[0], ramRequiredBytes: 70 * GiB };
  const host = { scope: 'lan', hardwareRamGb: 128, hardwareBandwidthGbs: 1008 };
  const unified = remoteModelCompatibility(model, host);
  const discrete = remoteModelCompatibility(model, { ...host, hardwareVramGb: 24 });
  assert.equal(unified.tier, 'great');
  assert.equal(discrete.tier, 'good');
  assert.equal(discrete.fitsInGpu, false);
  assert.ok(discrete.estimatedTokPerSec > 0);
  assert.ok(discrete.estimatedTokPerSec < unified.estimatedTokPerSec / 10);
  const small = { ...model, downloadBytes: 8 * GiB, ramRequiredBytes: 12 * GiB };
  const resident = remoteModelCompatibility(small, { ...host, hardwareVramGb: 24 });
  assert.equal(resident.fitsInGpu, true);
  assert.equal(resident.estimatedTokPerSec, remoteModelCompatibility(small, host).estimatedTokPerSec);
});

test('local catalog ranks an expired trending score below live scores and retains its download rank', () => {
  const live = [
    { ...models[1], trendingScore: 95, downloadsCount: 1_000 },
    { ...models[3], trendingScore: 80, downloadsCount: 500 },
  ];
  const expired = [{ ...live[0], trendingScore: 0 }, live[1]];
  assert.deepEqual(ids({ tab: 'mlx', sort: 'trending' }, live), ['code', 'reason']);
  assert.deepEqual(ids({ tab: 'mlx', sort: 'trending' }, expired), ['reason', 'code']);
  assert.deepEqual(ids({ tab: 'mlx', sort: 'popular' }, expired), ['code', 'reason']);
});

test('local catalog matches tags case-insensitively and requires every search term', () => {
  for (const [tag, expected] of [
    ['sota-coding', ['code', 'mini']],
    ['agentic', ['large', 'code']],
    ['reasoning', ['large', 'reason']],
    ['fast', ['mini']],
  ]) {
    assert.deepEqual(ids({ tag }), expected, tag);
  }
  assert.deepEqual(ids({ query: '  STUDIO   quick  ' }), ['mini']);
  assert.deepEqual(ids({ query: 'atlas:70b repositories agentic' }), ['large']);
  assert.deepEqual(ids({ query: 'river refactoring', tab: 'installed', tag: 'agentic' }), ['code']);
  assert.deepEqual(ids({ query: 'river studio' }), []);
});

test('local model formatters cover units, MoE, and missing measurements', () => {
  assert.equal(formatBytes(0), '0 B');
  assert.equal(formatBytes(1023), `${(1023).toLocaleString()} B`);
  assert.equal(formatBytes(1536), `${(1.5).toLocaleString()} KB`);
  assert.equal(formatBytes(2 * GiB), '2 GB');
  assert.equal(formatBytes(-1), '—');
  assert.equal(formatBytes(Infinity), '—');
  assert.equal(formatSpeed(2 * 1024 ** 2), '2 MB/s');
  assert.equal(formatSpeed(null), '—');
  assert.equal(formatSpeed(NaN), '—');
  assert.equal(formatContext(512), '512');
  assert.equal(formatContext(32_768), '32K');
  assert.equal(formatContext(128_000), '128K');
  assert.equal(formatContext(1024 ** 2), '1M');
  assert.equal(formatContext(1_500_000), `${(1.5).toLocaleString()}M`);
  assert.equal(formatContext(0), '—');
  assert.equal(formatParams(7.5, null), `${(7.5).toLocaleString()}B`);
  assert.equal(formatParams(30, 3.3), '30B MoE');
  assert.equal(formatParams(7, 7), '7B');
  assert.equal(formatParams(NaN, null), '—');
});

test('local catalog searches chat-only and Ollama Cloud tags without conflating tool support', () => {
  const tagged = [
    { ...models[0], tags: ['Chat-Only', 'Reasoning'] },
    { ...models[2], tags: ['Ollama-Cloud', 'Agentic'] },
  ];
  assert.deepEqual(ids({ query: 'CHAT ONLY' }, tagged), ['large']);
  assert.deepEqual(ids({ query: 'OLLAMA CLOUD' }, tagged), ['mini']);
  assert.deepEqual(ids({ tag: 'agentic', query: 'cloud' }, tagged), ['mini']);
  assert.deepEqual(ids({ tag: 'agentic', query: 'chat only' }, tagged), []);
});

test('local compatibility badges show state, estimated speed, and memory detail', () => {
  for (const [tier, tone, label] of [
    ['great', 'success', 'Great'],
    ['good', 'info', 'Good'],
    ['tight', 'warn', 'Tight fit'],
    ['incompatible', 'danger', 'Incompatible'],
  ]) {
    const estimatedTokPerSec = tier === 'incompatible' ? null : 36.5;
    assert.deepEqual(compatibilityBadge({
      tier, label, reason: 'Memory budget assessed.', requiredMemoryBytes: 2 * GiB, estimatedTokPerSec,
    }), {
      tone,
      text: estimatedTokPerSec ? `${label} · ~${(36.5).toLocaleString()} tok/s` : label,
      detail: `Memory budget assessed. Estimated memory: 2 GB (${(2 * GiB).toLocaleString()} bytes).`,
    });
  }
  assert.deepEqual(compatibilityBadge({
    tier: 'good', label: 'Good', reason: '', requiredMemoryBytes: 0, estimatedTokPerSec: 0,
  }), { tone: 'info', text: 'Good', detail: '' });
});

test('local host validation normalizes loopback, LAN, and external endpoints', () => {
  assert.deepEqual(validateHostUrlInput(' 127.0.0.1:11434/ '), {
    ok: true, url: 'http://127.0.0.1:11434', scope: 'loopback', warning: null,
  });
  for (const host of ['192.168.1.50:11434', 'mac-studio.local:8080']) {
    assert.deepEqual(validateHostUrlInput(host), {
      ok: true, url: `http://${host}`, scope: 'lan',
      warning: 'HTTP sends requests and any API key unencrypted on your network.',
    });
  }
  assert.deepEqual(validateHostUrlInput('http://models.example.com/v1/'), {
    ok: true, url: 'http://models.example.com/v1', scope: 'external',
    warning: 'External hosts should use HTTPS. HTTP sends prompts and any API key unencrypted.',
  });
  assert.deepEqual(validateHostUrlInput('https://models.example.com/v1'), {
    ok: true, url: 'https://models.example.com/v1', scope: 'external',
    warning: 'Requests and model prompts will be sent to this external host.',
  });
});

test('local host validation rejects cloud metadata and invalid URLs', () => {
  for (const host of ['169.254.169.254', 'metadata.google.internal']) {
    assert.deepEqual(validateHostUrlInput(host), {
      ok: false, error: 'Link-local IPv4 and cloud metadata addresses cannot be used as model hosts.',
    });
  }
  for (const host of ['ftp://models.example.com', 'http://127.0.0.1:0', 'http://models.example.com/a b']) {
    assert.deepEqual(validateHostUrlInput(host), { ok: false, error: 'Enter a valid HTTP or HTTPS host URL.' });
  }
  for (const host of ['http://user@localhost', 'localhost?query=1', 'localhost#fragment']) {
    assert.deepEqual(validateHostUrlInput(host), {
      ok: false, error: 'Remove credentials, query parameters and fragments from the URL.',
    });
  }
});

test('MLX loopback normalization preserves configured ports and rejects port zero', () => {
  for (const [endpoint, expectedUrl] of [
    ['127.0.0.1', 'http://127.0.0.1:8080'],
    ['127.0.0.1:8091', 'http://127.0.0.1:8091'],
    ['http://127.0.0.1:8091/v1/', 'http://127.0.0.1:8091/v1'],
  ]) {
    assert.deepEqual(validateHostUrlInput(endpoint, 'mlx'), { ok: true, url: expectedUrl, scope: 'loopback', warning: null });
  }
  assert.equal(validateHostUrlInput('http://127.0.0.1:0', 'mlx').ok, false);
});

test('local host validation adds the runtime port to bare LAN addresses', () => {
  const lanHttp = {
    ok: true, scope: 'lan', warning: 'HTTP sends requests and any API key unencrypted on your network.',
  };
  for (const [runtime, port] of [['ollama', 11434], ['mlx', 8080], ['openai', 8000]]) {
    assert.deepEqual(validateHostUrlInput('192.168.1.50', runtime), { ...lanHttp, url: `http://192.168.1.50:${port}` });
    assert.deepEqual(validateHostUrlInput('192.168.1.50:9999', runtime), { ...lanHttp, url: 'http://192.168.1.50:9999' });
    assert.deepEqual(validateHostUrlInput('https://192.168.1.50', runtime), {
      ok: true, url: 'https://192.168.1.50', scope: 'lan', warning: null,
    });
    assert.deepEqual(validateHostUrlInput('https://192.168.1.50:9999/v1', runtime), {
      ok: true, url: 'https://192.168.1.50:9999/v1', scope: 'lan', warning: null,
    });
  }
});
