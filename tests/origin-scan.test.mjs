// Native code treats a webview send as unattended (no host computer tools) unless it passes
// `attended: true` or native records say otherwise (a queued entry's origin, a follow-up's run).
// So only the senders listed here, whose text a person at this Mac just typed or clicked, may
// pass `attended: true`, and they must pass that literal. Every other call site must not pass
// `attended`, and the flags it does pass are checked by value: `followUp: true`,
// `fromTask: true`, and a `queueEntryId` that is not undefined or ''.
// A function that forwards an `origin` parameter into one of these calls (like `deliverQueued`)
// is a sender too, so its own callers are checked by the same rules.
import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import test from 'node:test';

const COMMANDS = ['send_message', 'architect_start', 'queue_add', 'queue_update', 'steer_task', 'task_goal'];
/** `file:function` of senders whose text a person at this Mac just typed or clicked. */
const ATTENDED = new Set([
  'src/main.ts:dispatchDraft', // Composer send.
  'src/main.ts:deliverBtw', // Typed into the /btw panel.
  // Its callers (an editor selection, a recipe run, the composer while busy, the /btw panel, a steer of the
  // user's own that did not land) are all the person at this Mac; native re-queues unattended steers itself.
  'src/message-queue-ops.ts:addQueueEntry',
  'src/message-queue-ops.ts:steer', // Composer steer; a queued entry's steer takes the entry's native origin.
  'src/main.ts:continueOnConnection', // Banner click: continue on another connection.
  'src/main.ts:limitAction', // Banner click: continue after a limit.
  'src/main.ts:councilKeepFixing', // The asking card's Keep fixing button.
  'src/message-queue-ops.ts:saveQueueEdit', // Saving an edit of a queued entry in this window.
  'src/main.ts:updateGoal', // The goal dialog, the goal banner's Pause and Resume, and a typed /goal.
]);
const KEYWORDS = new Set(['if', 'for', 'while', 'switch', 'catch', 'function', 'return']);
const FORWARDS_ORIGIN = /(?:^|[(,{])\s*(?:\.\.\.)?origin\s*(?:[,)}]|$)/;

function files(dir) {
  return readdirSync(dir, { withFileTypes: true }).flatMap(entry => {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) return files(path);
    // Preview mocks stand in for native code; they are not senders.
    return entry.name.endsWith('.ts') && !entry.name.startsWith('preview') ? [path] : [];
  });
}

/** The name of the nearest named function or method around `at`, skipping control blocks. */
function enclosing(source, at) {
  let depth = 0;
  for (let i = at; i >= 0; i--) {
    if (source[i] === '}') depth++;
    else if (source[i] === '{' && depth-- === 0) {
      depth = 0;
      const head = source.slice(Math.max(0, i - 400), i).split(/[;{}]/).pop();
      const name = head.match(/\bfunction\s+(\w+)/)?.[1]
        ?? head.match(/(\w+)\s*[:=]\s*(?:async\s*)?(?:\w+|\([^()]*\))\s*(?::[^=]+)?=>\s*$/)?.[1]
        ?? head.match(/(\w+)\s*\([^()]*\)\s*(?::[^{]+)?$/)?.[1];
      if (name && !KEYWORDS.has(name)) return name;
    }
  }
  return '<top level>';
}

/** The argument text of the call whose parenthesis is open at `at`. */
function callText(source, at) {
  let depth = 1;
  for (let i = at; i < source.length; i++) {
    if (source[i] === '(') depth++;
    else if (source[i] === ')' && --depth === 0) return source.slice(at, i);
  }
  return source.slice(at);
}

/** Whether `at` is inside a `//` or JSDoc comment line (comments name commands without calling them). */
function comment(source, at) {
  return /\/\/|^\s*\/?\*/.test(source.slice(source.lastIndexOf('\n', at) + 1, at));
}

/** Every call that starts or feeds a turn, in `sources` (path → text): the invokes, then the calls of any function
 *  that forwards its `origin` into one, until no new forwarder turns up. */
// ponytail: a forwarder is recognised by its parameter name `origin`; one renamed would hide its callers.
export function sites(sources) {
  const found = [];
  const invoke = new RegExp(`['"\`](${COMMANDS.join('|')})['"\`]`, 'g');
  for (const [path, source] of Object.entries(sources)) {
    for (const match of source.matchAll(invoke)) if (!comment(source, match.index)) found.push({ path, at: `${path}:${enclosing(source, match.index)}`, command: match[1], text: callText(source, match.index) });
  }
  const wrappers = new Set();
  for (let next = found.filter(site => FORWARDS_ORIGIN.test(site.text)); next.length;) {
    const names = [...new Set(next.map(site => site.at.split(':').pop()))].filter(name => !wrappers.has(name));
    names.forEach(name => wrappers.add(name));
    next = [];
    for (const name of names) {
      const call = new RegExp(`(?<!function\\s+)\\b${name}\\(`, 'g');
      for (const [path, source] of Object.entries(sources)) {
        for (const match of source.matchAll(call)) {
          if (comment(source, match.index)) continue;
          const site = { path, at: `${path}:${enclosing(source, match.index)}`, command: name, text: callText(source, match.index + match[0].length) };
          found.push(site);
          if (FORWARDS_ORIGIN.test(site.text) && site.at.split(':').pop() !== name) next.push(site);
        }
      }
    }
  }
  return found;
}

/** Why a site breaks the origin rules, or undefined. */
export function problem(site, attended = ATTENDED) {
  const passes = /\battended:\s*true\b/.test(site.text);
  if (attended.has(site.at)) return passes ? undefined : 'an attended sender passes the literal `attended: true`';
  if (/\battended\b/.test(site.text)) return 'only a listed attended sender passes `attended`';
  if (/\bfollowUp\b/.test(site.text) && !/\bfollowUp:\s*true\b/.test(site.text)) return 'a follow-up passes `followUp: true`';
  if (/\bfromTask\b/.test(site.text) && !/\bfromTask:\s*true\b/.test(site.text)) return 'a task\'s own text passes `fromTask: true`';
  if (/\bqueueEntryId:\s*(?:undefined\b|''|""|[^,}]*\|\|\s*(?:undefined\b|''|""))/.test(site.text)) return 'a queueEntryId names an entry';
  return undefined;
}

function scanSources() {
  return Object.fromEntries(files('src').map(path => [path, readFileSync(path, 'utf8')]));
}

test('only listed senders pass `attended: true`, and every flag is checked by value', () => {
  const found = sites(scanSources());
  assert.ok(found.length >= 10, 'the scan finds the known senders');
  assert.deepEqual(found.map(site => ({ at: site.at, problem: problem(site) })).filter(site => site.problem), []);
  const used = new Set(found.map(site => site.at));
  assert.deepEqual([...ATTENDED].filter(at => !used.has(at)), [], 'no stale allowlist entries');
});

test('the board Start, turn-check repairs and queued deliveries pass their flags', () => {
  const found = sites(scanSources());
  assert.ok(found.some(site => site.at === 'src/main.ts:startBoardTask' && site.command === 'architect_start' && /fromTask:\s*true/.test(site.text)));
  assert.ok(found.some(site => site.at === 'src/turn-checks.ts:afterRun' && site.command === 'queue_add' && /followUp:\s*true/.test(site.text)));
  assert.ok(found.some(site => site.at === 'src/message-queue-ops.ts:deliverQueued' && /queueEntryId:\s*entry\.id/.test(site.text)));
  assert.ok(found.some(site => site.at === 'src/message-queue-ops.ts:dispatchQueue' && site.command === 'deliverQueued'), 'wrapper callers are scanned');
  assert.ok(found.some(site => site.command === 'continueAfterLimit' && /followUp:\s*true/.test(site.text)), 'the timer resume is scanned');
});

test('the scan catches a falsy flag, an empty entry id and an unlisted wrapper caller', () => {
  const fixture = (body) => sites({ 'src/x.ts': body }).map(site => problem(site)).filter(Boolean);
  assert.deepEqual(fixture(`async function auto() { await call('send_message', { sessionId, text, followUp: false }); }`), ['a follow-up passes `followUp: true`']);
  assert.deepEqual(fixture(`async function auto() { await call('send_message', { sessionId, text, queueEntryId: undefined }); }`), ['a queueEntryId names an entry']);
  assert.deepEqual(fixture(`async function auto() { await call('queue_add', { sessionId, text, queueEntryId: entry.id || undefined }); }`), ['a queueEntryId names an entry']);
  assert.deepEqual(fixture(`async function auto() { await call('queue_add', { sessionId, text, attended: true }); }`), ['only a listed attended sender passes `attended`']);
  const wrapper = `async function deliverQueued(task, entry, origin) { await call('send_message', { sessionId, ...origin }); }
    async function timer() { await deliverQueued(task, entry, { attended: true }); }
    async function resume(task, origin) { await deliverQueued(task, entry, origin); }
    async function sneaky() { await resume(task, { attended: true }); }`;
  assert.deepEqual(sites({ 'src/x.ts': wrapper }).filter(site => problem(site)).map(site => site.at), ['src/x.ts:timer', 'src/x.ts:sneaky']);
  const listed = new Set(['src/x.ts:timer', 'src/x.ts:sneaky']);
  assert.deepEqual(sites({ 'src/x.ts': wrapper }).filter(site => problem(site, listed)), []);
  assert.deepEqual(fixture(`async function auto() { await call('send_message', { sessionId, text, followUp: true, queueEntryId: entry.id }); }`), []);
  assert.deepEqual(fixture(`async function auto() {\n  await call(\n    'send_message',\n    { sessionId, text, followUp:true, queueEntryId:\n      entry.id },\n  );\n}`), [], 'formatting does not matter');
  assert.deepEqual(fixture(`async function auto() { await call('send_message', { followUp:\n false }); }`), ['a follow-up passes `followUp: true`']);
});
