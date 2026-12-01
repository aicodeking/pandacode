import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

/* Connect to PandaOS: every `remote_relay_*` command the browser preview (src/preview-relay.ts) answers must be
 * registered in the main window's Tauri invoke handler (src-tauri/src/lib.rs), and every one registered there must be
 * mocked, so the preview and the Playwright specs never drift from the real IPC surface. */
const read = path => readFileSync(new URL(`../${path}`, import.meta.url), 'utf8');
const RELAY = /^remote_relay_[a-z0-9_]+$/;
const sorted = values => [...new Set(values)].sort();

/** Drops `//` line comments (and `/* … *\/` blocks), so a commented-out registration never counts. */
const stripComments = source => source.replace(/\/\*[\s\S]*?\*\//g, '').replace(/\/\/[^\n]*/g, '');

/** Each `tauri::generate_handler![ … ]`: where it starts and its body, bracket-matched. */
function handlerBlocks(source) {
  const blocks = [];
  const marker = 'generate_handler![';
  for (let at = source.indexOf(marker); at !== -1; at = source.indexOf(marker, at + 1)) {
    let depth = 0, end = at + marker.length - 1;
    for (; end < source.length; end++) {
      if (source[end] === '[') depth++;
      else if (source[end] === ']' && --depth === 0) break;
    }
    assert.ok(depth === 0, 'every generate_handler! block is closed');
    // Comments are dropped inside the block only: elsewhere in lib.rs a string such as "src/**/*.rs" would look like one.
    blocks.push({ at, body: stripComments(source.slice(at + marker.length, end)) });
  }
  return blocks;
}

/** The last segment of each registered path (`remote::relay_connect::remote_relay_reset` → `remote_relay_reset`). */
const commandNames = block => block.split(',').map(entry => entry.trim().split('::').pop()?.trim() ?? '').filter(Boolean);

function nativeRelayCommands() {
  const source = read('src-tauri/src/lib.rs');
  const blocks = handlerBlocks(source);
  assert.ok(blocks.length > 0, 'lib.rs has a generate_handler! block');
  // The main window's commands (where the PandaOS page runs) are the first block in `main_invoke_handler`, which the
  // web UI and `serve --port` reuse; the launcher, tray and agents-dock windows get their own handlers.
  const start = source.indexOf('fn main_invoke_handler(');
  assert.ok(start !== -1, 'lib.rs defines main_invoke_handler');
  const mainIndex = blocks.findIndex(block => block.at > start);
  assert.ok(mainIndex !== -1, 'main_invoke_handler has a generate_handler! block');
  const main = commandNames(blocks[mainIndex].body).filter(name => RELAY.test(name));
  const elsewhere = blocks.filter((_, index) => index !== mainIndex).flatMap(block => commandNames(block.body)).filter(name => RELAY.test(name));
  return { main, elsewhere };
}

/** The `case '…':` labels of `previewRelay`'s switch: what the mock actually implements. */
function mockedRelayCommands() {
  const source = stripComments(read('src/preview-relay.ts'));
  const start = source.indexOf('export function previewRelay(');
  assert.ok(start !== -1, 'preview-relay.ts exports previewRelay');
  const body = source.slice(start);
  return [...body.matchAll(/case\s+'([^']+)'\s*:/g)].map(match => match[1]);
}

test('the preview implements only remote_relay_* commands, and exports the same list it switches on', async () => {
  const cases = mockedRelayCommands();
  assert.ok(cases.length >= 4, `preview-relay.ts implements the relay commands (found ${cases.join(', ')})`);
  for (const name of cases) assert.match(name, RELAY, `${name} is a remote_relay_* command`);
  assert.equal(new Set(cases).size, cases.length, 'no command is handled twice');
  const { PREVIEW_RELAY_COMMANDS } = await import('../src/preview-relay.ts');
  assert.deepEqual(sorted(PREVIEW_RELAY_COMMANDS), sorted(cases), 'PREVIEW_RELAY_COMMANDS matches the switch');
});

test('every remote_relay_* command the preview mocks is registered in the main window invoke handler', () => {
  const { main } = nativeRelayCommands();
  const missing = mockedRelayCommands().filter(name => !main.includes(name));
  assert.deepEqual(missing, [], `register in src-tauri/src/lib.rs main_invoke_handler: ${missing.join(', ')}`);
});

test('every remote_relay_* command registered in lib.rs is mocked by the preview', () => {
  const { main, elsewhere } = nativeRelayCommands();
  assert.ok(main.length > 0, 'lib.rs registers remote_relay_* commands');
  assert.equal(new Set(main).size, main.length, 'no relay command is registered twice');
  assert.deepEqual(elsewhere, [], 'relay commands live only in the main window handler');
  const mocked = mockedRelayCommands();
  const unmocked = main.filter(name => !mocked.includes(name));
  assert.deepEqual(unmocked, [], `add to src/preview-relay.ts previewRelay: ${unmocked.join(', ')}`);
});

test('the preview IPC router sends every mocked relay command to previewRelay', () => {
  const router = stripComments(read('src/preview-remote.ts'));
  const call = router.indexOf('return previewRelay(');
  assert.ok(call !== -1, 'preview-remote.ts routes to previewRelay');
  // The `case` labels between the previous case's `return` and the call are the ones that reach it.
  const labels = router.slice(router.lastIndexOf('return', call - 1), call);
  const routed = [...labels.matchAll(/case\s+'(remote_relay_[a-z0-9_]+)'\s*:/g)].map(match => match[1]);
  assert.deepEqual(sorted(routed), sorted(mockedRelayCommands()));
});

test('the parsers catch drift: a missing or commented-out registration is reported', () => {
  const source = `tauri::generate_handler![a::x]; tauri::generate_handler![
    remote::relay_connect::remote_relay_connect_start,
    // remote::relay_connect::remote_relay_reset,
    other::thing,
  ]`;
  const blocks = handlerBlocks(source);
  assert.equal(blocks.length, 2);
  assert.deepEqual(commandNames(blocks[1].body).filter(name => RELAY.test(name)), ['remote_relay_connect_start']);
});
