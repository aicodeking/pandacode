// PandaCode bridge for Codebuff. The Codebuff CLI has no headless mode, so this
// drives the published @codebuff/sdk as one long-lived process:
//   stdin  : one JSON line per turn, {"type":"run","prompt":...,"agent":...};
//            other lines (PandaCode's {"type":"stop"} no-op) are ignored.
//   stdout : one PrintModeEvent per JSON line; a fatal failure is
//            {"type":"error","message":"<actionable>"} followed by a nonzero exit.
//   stderr : diagnostics only.
// The RunState of each turn is kept as `previousRun`, so follow-up turns in the
// same process continue the conversation.
import { spawnSync } from 'node:child_process';
import { createInterface } from 'node:readline';
import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';

const emit = (event) => process.stdout.write(JSON.stringify(event) + '\n');
const fail = (message) => {
  emit({ type: 'error', message });
  process.exit(1);
};

// The SDK is optional and location-dependent: plain resolution first, then the
// CODEBUFF_SDK_PATH override (a package folder or an entry file), then npm's
// global root. Every miss is reported so the final error stays actionable.
async function importCandidate(candidate, attempts) {
  try {
    return await import(candidate);
  } catch (error) {
    attempts.push(`${candidate}: ${error?.message ?? error}`);
    return null;
  }
}

async function loadSdk() {
  const attempts = [];
  const fromModule = await importCandidate('@codebuff/sdk', attempts);
  if (fromModule) return fromModule;
  const override = process.env.CODEBUFF_SDK_PATH;
  if (override) {
    const candidates = [];
    if (/\.(mjs|cjs|js)$/.test(override)) {
      candidates.push(pathToFileURL(override).href);
    } else {
      for (const entry of ['dist/index.mjs', 'index.mjs', 'index.js']) {
        const file = path.join(override, entry);
        if (existsSync(file)) candidates.push(pathToFileURL(file).href);
      }
      const manifest = path.join(override, 'package.json');
      if (candidates.length === 0 && existsSync(manifest)) {
        try {
          const main = JSON.parse(readFileSync(manifest, 'utf8'))?.main;
          if (typeof main === 'string' && main) candidates.push(pathToFileURL(path.join(override, main)).href);
        } catch {}
      }
      candidates.push(pathToFileURL(override).href);
    }
    for (const candidate of candidates) {
      const loaded = await importCandidate(candidate, attempts);
      if (loaded) return loaded;
    }
  }
  const root = spawnSync('npm', ['root', '-g'], { encoding: 'utf8' });
  if (root.status === 0 && root.stdout.trim()) {
    const global = pathToFileURL(path.join(root.stdout.trim(), '@codebuff', 'sdk')).href;
    const loaded = await importCandidate(global, attempts);
    if (loaded) return loaded;
  } else {
    attempts.push(`npm root -g failed: ${(root.stderr || '').trim()}`);
  }
  fail(
    `Could not load the Codebuff SDK. Install it once with \`npm install -g @codebuff/sdk\`, ` +
      `or point CODEBUFF_SDK_PATH at the package folder, then try again. (${attempts.join(' | ')})`,
  );
}

// The SDK's own logging must never touch stdout: the JSON event stream is the protocol.
const stderrText = (data, msg) => {
  const line = msg ? `${msg} ${typeof data === 'string' ? data : JSON.stringify(data)}` : typeof data === 'string' ? data : JSON.stringify(data);
  process.stderr.write(`${line}\n`);
};

const sdk = await loadSdk();
const apiKey = process.env.CODEBUFF_API_KEY;
if (!apiKey?.trim()) {
  fail('Codebuff needs an API key. Save one in Settings → Agents or set CODEBUFF_API_KEY, then try again.');
}

const client = new sdk.CodebuffClient({
  apiKey: apiKey.trim(),
  cwd: process.cwd(),
  logger: { debug: stderrText, info: stderrText, warn: stderrText, error: stderrText },
  handleEvent: (event) => emit(event),
});

const turns = [];
let draining = false;
let stdinClosed = false;
// The first turn has no state yet; later turns continue this conversation.
let previousRun;

async function drain() {
  if (draining) return;
  draining = true;
  while (turns.length > 0) {
    const line = turns.shift();
    let request;
    try {
      request = JSON.parse(line);
    } catch (error) {
      fail(`PandaCode sent an invalid turn: ${error?.message ?? error}`);
    }
    // A control line ({"type":"stop"}) cannot interrupt an in-flight SDK run;
    // stopping closes the process instead. Only run lines start a turn.
    if (request?.type !== 'run' || typeof request.prompt !== 'string') continue;
    const agent = typeof request.agent === 'string' && request.agent.trim() ? request.agent.trim() : 'base3';
    try {
      previousRun = await client.run({ agent, prompt: request.prompt, previousRun });
    } catch (error) {
      fail(`Codebuff run failed: ${error?.message ?? error}`);
    }
  }
  draining = false;
  if (stdinClosed) process.exit(0);
}

process.stdin.on('error', (error) => {
  process.stderr.write(`stdin error: ${error?.message ?? error}\n`);
});
createInterface({ input: process.stdin })
  .on('line', (line) => {
    const text = line.trim();
    if (text) turns.push(text);
    void drain();
  })
  .on('close', () => {
    stdinClosed = true;
    if (!draining) process.exit(0);
  });
