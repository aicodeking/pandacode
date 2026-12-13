import test from 'node:test';
import assert from 'node:assert/strict';
globalThis.document ??= { documentElement: { dataset: {} } };
// Computer use's rows load lazily in the app (computer-ui.ts); register them as main.ts does.
const { useComputerTrace } = await import('../src/tool-trace-summary.ts');
useComputerTrace(await import('../src/tool-trace-computer.ts'));
const { pandacodeTrace, pandacodeFamily } = await import('../src/tool-trace-pandacode.ts');

const row = (tool, fields, output = '', running = false) => {
  const trace = pandacodeTrace(tool, fields, output, running);
  return `${trace.verb} ${trace.object}`.trim();
};

test('computer tools belong to the computer family', () => {
  for (const tool of ['status', 'snapshot', 'act', 'app']) assert.equal(pandacodeFamily(`mcp__pandacode__pandacode_computer_${tool}`), 'computer');
});

test('computer_snapshot reads the app from the input or the result', () => {
  assert.equal(row('computer_snapshot', { app: 'TextEdit' }), 'Read TextEdit');
  assert.equal(row('computer_snapshot', { app: 'TextEdit' }, '', true), 'Reading TextEdit');
  assert.equal(row('computer_snapshot', {}, '{"app":{"name":"Notes"},"tree":"…"}'), 'Read Notes');
  assert.equal(row('computer_snapshot', {}), 'Read an app');
});

test('computer_act describes one step and counts a batch', () => {
  assert.equal(row('computer_act', { app: 'TextEdit', actions: [{ type: 'click', label: 'Save' }] }), 'Clicked Save in TextEdit');
  assert.equal(row('computer_act', { app: 'TextEdit', actions: [{ type: 'type', text: 'hello' }] }, '', true), 'Typing “hello” in TextEdit');
  assert.equal(row('computer_act', { app: 'Notes', actions: [{ type: 'key', keys: 'cmd+s' }] }), 'Pressed cmd+s in Notes');
  assert.equal(row('computer_act', { app: 'Notes', actions: [{ type: 'click', ref: 'e3' }, { type: 'type', text: 'x' }, { type: 'key', keys: 'return' }] }), 'Ran 3 actions in Notes');
  assert.equal(row('computer_act', { actions: [{ type: 'key', keys: 'cmd+s' }] }), 'Pressed cmd+s');
  assert.equal(row('computer_act', { app: 'Mail', actions: [{ type: 'wiggle' }] }), 'Ran wiggle in Mail');
  assert.equal(row('computer_act', {}), 'Ran actions');
});

test('computer cards show text results and leave image results to the image row', async () => {
  const { pandacodeCard } = await import('../src/tool-trace-pandacode.ts');
  assert.match(pandacodeCard('computer_snapshot', { app: 'TextEdit' }, 'TextEdit (com.apple.TextEdit) window "Untitled"\ne1 AXButton Save', 'completed'), /AXButton Save/);
  assert.equal(pandacodeCard('computer_act', { app: 'TextEdit', actions: [] }, '{"_pandacodeImage":{"mimeType":"image/jpeg","data":"AAAA"}}', 'completed'), '');
});

test('computer_act reads the native action shapes (type tag, ref, count, button, points)', () => {
  const act = step => row('computer_act', { app: 'TextEdit', actions: [step] });
  assert.equal(act({ type: 'click', ref: 'e3' }), 'Clicked element e3 in TextEdit');
  assert.equal(act({ type: 'click', ref: 'e3', count: 2 }), 'Double-clicked element e3 in TextEdit');
  assert.equal(act({ type: 'click', x: 10, y: 20, button: 'right' }), 'Right-clicked (10, 20) in TextEdit');
  assert.equal(act({ type: 'type', text: 'hello', ref: 'e4' }), 'Typed “hello” in TextEdit');
  assert.equal(act({ type: 'paste', text: 'note' }), 'Pasted “note” in TextEdit');
  assert.equal(act({ type: 'set_value', ref: 'e2', text: 'v' }), 'Set element e2 to “v” in TextEdit');
  assert.equal(act({ type: 'select_text', ref: 'e2', start: 0, len: 3 }), 'Selected text at element e2 in TextEdit');
  assert.equal(act({ type: 'drag', from: { ref: 'e1' }, to: { x: 5, y: 6 } }), 'Dragged element e1 → (5, 6) in TextEdit');
  assert.equal(act({ type: 'perform', ref: 'e2', name: 'AXShowMenu' }), 'Performed AXShowMenu on element e2 in TextEdit');
  assert.equal(act({ type: 'wait', ms: 300 }), 'Waited 300 ms in TextEdit');
  assert.equal(act({ type: 'scroll', ref: 'e5', dy: -3 }), 'Scrolled up 3 at element e5 in TextEdit');
  assert.equal(act({ type: 'scroll', x: 5, y: 5, dy: 5 }), 'Scrolled down 5 at (5, 5) in TextEdit');
  assert.equal(act({ type: 'scroll', dy: 5 }), 'Scrolled down 5 in TextEdit');
  assert.equal(act({ type: 'scroll', dx: -2, dy: 1 }), 'Scrolled down 1, left 2 in TextEdit');
  assert.equal(act({ type: 'select_text', label: 'Body' }), 'Selected text at Body in TextEdit');
  assert.equal(act({ type: 'click', label: 'e-mail' }), 'Clicked e-mail in TextEdit');
  assert.equal(act({ type: 'hover', ref: 'e7' }), 'Hovered over element e7 in TextEdit');
  assert.equal(row('computer_act', { app: 'Notes', actions: [{ type: 'menu', path: ['File', 'New'] }] }), 'Chose File › New in Notes');
});

test('computer_app lists, opens and quits apps', () => {
  assert.equal(row('computer_app', { action: 'list' }, '[{"name":"A","bundleId":"a","pid":1},{"name":"B","bundleId":"b","pid":2}]'), 'Listed apps · 2 apps');
  assert.equal(row('computer_app', { action: 'launch', app: 'TextEdit' }), 'Opened TextEdit');
  assert.equal(row('computer_app', { action: 'quit', app: 'Notes' }, '', true), 'Quitting Notes');
  assert.equal(row('computer_app', { action: 'mystery', app: 'Notes' }), 'Managed Notes');
  assert.equal(row('computer_status', {}), 'Checked computer use');
});

test('computer_handoff names what the user is asked to do', () => {
  assert.equal(pandacodeFamily('mcp__pandacode__pandacode_computer_handoff'), 'computer');
  assert.equal(row('computer_handoff', { app: 'Safari', reason: 'Sign in to your bank' }), 'Asked you to take over: Sign in to your bank');
  assert.equal(row('computer_handoff', { reason: 'Solve the CAPTCHA' }, '', true), 'Asking you to take over: Solve the CAPTCHA');
  assert.equal(row('computer_handoff', {}), 'Asked you to take over');
});

test('turn summaries count computer snapshots as images only when they took a screenshot', async () => {
  const { summarizeTools } = await import('../src/tool-trace.ts');
  const call = (name, input) => ({ name: `mcp__pandacode__pandacode_${name}`, input: JSON.stringify(input), status: 'completed', output: '' });
  assert.equal(summarizeTools([call('computer_snapshot', { app: 'Notes' }), call('computer_snapshot', { app: 'Notes', mode: 'tree' })]), 'Used the computer twice');
  assert.equal(summarizeTools([call('computer_snapshot', { app: 'Notes', mode: 'screenshot' }), call('computer_snapshot', { app: 'Notes', mode: 'both' })]), 'Viewed 2 images');
  assert.equal(summarizeTools([call('computer_act', { app: 'Notes', actions: [], screenshot: true }), call('computer_snapshot', { app: 'Notes', mode: 'screenshot' })]), 'Viewed 2 images');
  assert.equal(summarizeTools([call('computer_act', { app: 'Notes', actions: [] })]), 'Used the computer');
  assert.equal(summarizeTools([call('computer_handoff', { reason: 'Sign in' })]), 'Asked you to take over');
});

test('computer-use outcomes are classified by their prefix, never by message text', async () => {
  const { isBlockedOutput, isDeniedOutput, refusalReason } = await import('../src/tool-trace-errors.ts');
  const wrap = text => [text, `<tool_use_error>${text}</tool_use_error>`, `Error: ${text}`, `<tool_use_error>Error: ${text}</tool_use_error>`];
  for (const text of ['Denied: the user did not allow driving Notes.', "Not done: stopped while waiting for the user's OK.", 'Not done: user did not finish the step.']) {
    for (const output of wrap(text)) {
      assert.equal(isBlockedOutput('failed', output, 'mcp__pandacode__pandacode_computer_act'), true, output);
      assert.equal(isDeniedOutput('failed', output, 'mcp__pandacode__pandacode_computer_act'), text.startsWith('Denied'), output);
    }
  }
  for (const output of wrap('Refused: Keychain Access is protected.')) {
    assert.equal(isBlockedOutput('failed', output, 'mcp__pandacode__pandacode_computer_act'), true, output);
    assert.equal(isDeniedOutput('failed', output, 'mcp__pandacode__pandacode_computer_act'), false, output);
  }
  assert.equal(refusalReason('<tool_use_error>Refused: Keychain Access is protected. Ask the user.</tool_use_error>'), 'Keychain Access is protected.');
  for (const text of [
    'Action 1 failed: no element e4', 'Element e9 not found', 'Notes did not answer in time.',
    // The old unprefixed texts are real failures now: only the prefix makes a result quiet.
    'The user did not allow driving Notes.', 'Computer use was turned off in Settings.',
    'Note: Denied: not at the start', 'Denied:no space',
  ]) {
    assert.equal(isBlockedOutput('failed', text, 'mcp__pandacode__pandacode_computer_act'), false, text);
  }
  assert.equal(isBlockedOutput('completed', 'Denied: x', 'mcp__pandacode__pandacode_computer_act'), false);
});

test('a completed handoff the user did not finish reads in the person\'s words; the card keeps native\'s text quietly', async () => {
  const { pandacodeCard } = await import('../src/tool-trace-pandacode.ts');
  const fields = { app: 'Safari', reason: 'Sign in to your bank' };
  const notDone = 'Not done: User did not finish the step. Ask them what to do next.';
  const trace = pandacodeTrace('computer_handoff', fields, notDone, false);
  assert.equal(`${trace.verb} ${trace.object}`, 'You couldn’t finish: Sign in to your bank');
  assert.equal(trace.note, undefined);
  const card = pandacodeCard('computer_handoff', fields, notDone, 'completed');
  assert.match(card, /class="tool-trace-note is-blocked">User did not finish the step\./);
  assert.doesNotMatch(card, /Not done:|is-error/);
  assert.equal(row('computer_handoff', {}, 'Not done: User stopped the task or computer use. Wait for the user\'s next turn.'), 'Stopped');
  assert.equal(row('computer_handoff', fields, 'Not done: User has not finished yet (no answer in 280 s). Call pandacode_computer_handoff again to keep waiting.'), 'No answer yet: Sign in to your bank');
  // Any other not-done result (cancelled, taken over) keeps its first sentence, with what was asked as its note.
  const other = pandacodeTrace('computer_handoff', fields, 'Not done: The tool call was cancelled before it finished.', false);
  assert.deepEqual([`${other.verb} ${other.object}`, other.note], ['Not done: The tool call was cancelled before it finished.', 'Sign in to your bank']);

  const done = 'User finished: they say the step is done. Take a new snapshot before acting.';
  const finished = pandacodeTrace('computer_handoff', fields, done, false);
  assert.equal(`${finished.verb} ${finished.object}`, 'You handed back: Sign in to your bank');
  assert.equal(finished.note, undefined);
  assert.match(pandacodeCard('computer_handoff', fields, done, 'completed'), /User finished: they say the step is done/);
  assert.equal(row('computer_handoff', fields, '', true), 'Asking you to take over: Sign in to your bank');
});

test('a Not done computer result is tallied as not done, never as denied', async () => {
  const { summarizeTools } = await import('../src/tool-trace-summary.ts');
  const failed = (output) => ({ name: 'mcp__pandacode__pandacode_computer_handoff', input: JSON.stringify({ reason: 'Sign in' }), status: 'failed', output });
  assert.equal(summarizeTools([failed('Not done: user did not finish the step.')]), "Didn't finish 1 call");
  assert.equal(summarizeTools([failed('Denied: no.'), failed('Not done: user stopped.')]), 'Denied 1 call · 1 not done');
  const ok = { name: 'mcp__pandacode__pandacode_computer_act', input: '{"app":"Notes","actions":[]}', status: 'completed', output: '' };
  assert.doesNotMatch(summarizeTools([ok, failed('Not done: user stopped.')]), /denied/);
});

test('computer prefixes classify only pandacode_computer_* tools', async () => {
  const { isBlockedOutput, isDeniedOutput } = await import('../src/tool-trace-errors.ts');
  for (const output of ['Refused: no', 'Not done: no', 'Denied: no']) {
    assert.equal(isBlockedOutput('failed', output, 'Bash'), false, output);
    assert.equal(isDeniedOutput('failed', output, 'Bash'), false, output);
    for (const name of ['mcp__pandacode__pandacode_computer_act', 'pandacode_computer_act', 'pandacode.pandacode_computer_app']) assert.equal(isBlockedOutput('failed', output, name), true, name);
  }
  assert.equal(isDeniedOutput('failed', 'Refused: no', 'pandacode_computer_act'), false);
  // No tool name: the prefixes are not the caller's contract, so the result is a real failure.
  assert.equal(isBlockedOutput('failed', 'Refused: no'), false);
  assert.equal(isDeniedOutput('failed', 'Denied: no'), false);
});

test('a refused act batch never reads as the step it meant to do', async () => {
  const { describeTool, toolBlocked } = await import('../src/tool-trace.ts');
  const fields = { app: 'Safari', actions: [{ type: 'type', text: 'x' }] };
  const tool = { name: 'mcp__pandacode__pandacode_computer_act', input: JSON.stringify(fields), status: 'failed', output: 'Refused: The field is a password field.\nAction 0 (type) did not run. No action ran before it.\n' };
  const trace = describeTool(tool);
  assert.notEqual(`${trace.verb} ${trace.object}`, 'Typed “x” in Safari');
  // Intentional (r14): a refused computer row keeps its own lead and reason, never `Blocked: …`.
  assert.equal(`${trace.verb} ${trace.object}`, 'Refused: The field is a password field. (in Safari)');
  assert.equal(toolBlocked(tool), true);
  // Native's mid-batch refusal (run.rs `reports`): the prefix, the step that did not run, then the steps that ran.
  assert.equal(row('computer_act', fields, 'Refused: The field is a password field.\nAction 1 (type) did not run. Actions before it:\n0. AXPress e1\n'), 'Refused: The field is a password field. (in Safari)');
  assert.equal(row('computer_act', fields, 'Not done: Ran out of time for this call; try again with fewer actions.\nAction 1 (click) did not run. Actions before it:\n0. AXPress e1\n'), 'Not done: Ran out of time for this call; try again with fewer actions. (in Safari)');
  // Defensive: a completed log whose step line was refused reads as that refusal.
  assert.equal(row('computer_act', fields, '0. AXPress e1\nAction 1 failed: Refused: The field is a password field.\nActions after it did not run.\n'), 'Refused: The field is a password field. (in Safari)');
  assert.equal(row('computer_act', fields, '0. AXSetValue e2'), 'Typed “x” in Safari');
});

test('a successful act with a refused screenshot reads as the act, with the refusal as its note', () => {
  const fields = { app: 'Safari', actions: [{ type: 'click', label: 'Sign in' }], screenshot: true };
  const output = '0. AXPress e4\ne1 window "Log in"\nRefused: Safari shows a password or extension page, so no screenshot.\n';
  assert.equal(row('computer_act', fields, output), 'Clicked Sign in in Safari');
  assert.equal(pandacodeTrace('computer_act', fields, output, false).note, 'Refused: Safari shows a password or extension page, so no screenshot.');
});

test('a not-done handoff row shows only the first sentence', () => {
  assert.equal(row('computer_handoff', { reason: 'Sign in' }, 'Not done: Another app took over. Call pandacode_computer_handoff again when ready.'), 'Not done: Another app took over.');
});

test('a shell failure printing a computer prefix stays failed; a computer one is blocked', async () => {
  const { describeTool, toolBlocked, toolFailed } = await import('../src/tool-trace.ts');
  const bash = { name: 'Bash', input: JSON.stringify({ command: 'refuse.sh' }), status: 'failed', output: 'Refused: nope' };
  assert.equal(toolBlocked(bash), false);
  assert.equal(toolFailed(bash), true);
  assert.doesNotMatch(describeTool(bash).verb, /^(Blocked|Denied):/);
  const act = { name: 'mcp__pandacode__pandacode_computer_act', input: JSON.stringify({ app: 'Safari', actions: [{ type: 'click', label: 'Go' }] }), status: 'failed', output: 'Refused: nope' };
  assert.equal(toolBlocked(act), true);
  assert.equal(describeTool(act).verb, 'Refused:');
});

test('a failed handoff keeps its own outcome words, never a Not done lead', async () => {
  const { describeTool } = await import('../src/tool-trace.ts');
  const handoff = output => { const t = describeTool({ name: 'mcp__pandacode__pandacode_computer_handoff', input: JSON.stringify({ app: 'Safari', reason: 'Sign in' }), status: 'failed', output }); return `${t.verb} ${t.object}`; };
  assert.equal(handoff('Not done: User did not finish the step. Ask them what to do next.'), 'You couldn’t finish: Sign in');
  assert.equal(handoff('Not done: User stopped the task or computer use. Wait for the user\'s next turn.'), 'Stopped: Sign in');
  assert.equal(handoff('Not done: User has not finished yet (no answer in 280 s). Call pandacode_computer_handoff again to keep waiting.'), 'No answer yet: Sign in');
});

test('a failed act row keeps its computer verb and shows the reason', async () => {
  const { describeTool } = await import('../src/tool-trace.ts');
  const name = 'mcp__pandacode__pandacode_computer_act';
  const input = JSON.stringify({ app: 'Safari', actions: [{ type: 'click', label: 'Go' }, { type: 'type', text: 'x' }] });
  const late = describeTool({ name, input, status: 'failed', output: 'Not done: Ran out of time for this call; try again with fewer actions.\nAction 1 (type) did not run.' });
  assert.doesNotMatch(late.verb, /^Denied/);
  assert.equal(late.verb, 'Not done:');
  assert.match(late.object, /Ran out of time/);
  const stopped = describeTool({ name, input, status: 'failed', output: 'Not done: The user stopped computer use.\nAction 0 (click) did not run.' });
  assert.equal(`${stopped.verb} ${stopped.object}`, 'Not done: The user stopped computer use. (in Safari)');
  const refused = describeTool({ name, input, status: 'failed', output: 'Refused: The field is a password field.\nAction 1 (type) did not run. Actions before it:\n0. AXPress e1\n' });
  assert.equal(refused.verb, 'Refused:');
  assert.match(refused.object, /password field/);
  // A long reason is clipped in the row.
  const long = describeTool({ name, input, status: 'failed', output: `Refused: ${'word '.repeat(80)}.` });
  assert.ok(long.object.length < 200, long.object);
  // Another computer tool keeps its own words after its own lead: never `Denied` for not done.
  const snap = describeTool({ name: 'mcp__pandacode__pandacode_computer_snapshot', input: JSON.stringify({ app: 'Notes' }), status: 'failed', output: 'Not done: The user stopped computer use.' });
  assert.equal(`${snap.verb} ${snap.object}`, 'Not done: The user stopped computer use. (in Notes)');
  // Other tools are unchanged.
  const bash = describeTool({ name: 'Bash', input: JSON.stringify({ command: 'refuse.sh' }), status: 'failed', output: 'Refused: nope' });
  assert.doesNotMatch(bash.verb, /^(Refused|Blocked|Denied|Not done):/);
});

test('refusalReason strips computer prefixes only for computer tools', async () => {
  const { refusalReason } = await import('../src/tool-trace-errors.ts');
  assert.equal(refusalReason('Refused: Keychain is protected.', 'mcp__pandacode__pandacode_computer_act'), 'Keychain is protected.');
  assert.equal(refusalReason('Refused: nope.', 'Bash'), 'Refused: nope.');
  assert.equal(refusalReason('Blocked: sleep 60. Use a monitor.', 'Bash'), 'Sleep 60.');
  // A hook's own `Denied:` after its lead is the hook's words.
  assert.equal(refusalReason('PreToolUse:Bash hook error: [g.sh]: Denied: no rm.'), 'Denied: no rm.');
});

test('r15: a failed handoff, and refused snapshot and app rows, lead with the outcome and the reason', async () => {
  const { describeTool } = await import('../src/tool-trace.ts');
  const d = (tool, fields, output) => { const t = describeTool({ name: `mcp__pandacode__pandacode_computer_${tool}`, input: JSON.stringify(fields), status: 'failed', output }); return `${t.verb} ${t.object}`; };
  assert.equal(d('handoff', { reason: 'Sign in' }, 'Not done: Computer use was turned off in Settings.'), 'Not done: Computer use was turned off in Settings.');
  // The catalog's computer_snapshot entry (tool-trace-computer.ts) uses its refused row:
  const { pandacodeTrace: trace } = await import('../src/tool-trace-pandacode.ts');
  const snap = trace('computer_snapshot', { app: 'Keychain Access' }, 'Refused: Keychain Access is protected.', false);
  assert.equal(`${snap.verb} ${snap.object}`, 'Refused: Keychain Access is protected. (in Keychain Access)');
  assert.equal(d('app', { action: 'launch', app: 'Keychain Access' }, 'Refused: Keychain Access is protected.'), 'Refused: Keychain Access is protected. (in Keychain Access)');
  assert.equal(d('app', { action: 'quit', app: 'Mail' }, 'Denied: You denied Mail.'), 'Denied: You denied Mail. (in Mail)');
  assert.equal(d('app', { action: 'quit', app: 'Mail' }, 'Not done: The user stopped computer use.'), 'Not done: The user stopped computer use. (in Mail)');
  assert.ok(d('app', { action: 'quit', app: 'Mail' }, `Refused: ${'word '.repeat(80)}.`).length < 200);
});


test('r17: busyText counts distinct apps and names every agent in one app', async () => {
  const { busyText, busyShortText, busyTitle } = await import('../src/computer-busy-text.ts');
  const both = [{ app: 'Safari', agent: 'Codex' }, { app: 'Safari', agent: 'Claude' }];
  assert.equal(busyText(both), 'Codex and Claude are using Safari');
  // r18: the short form counts a second agent in the same app too.
  assert.equal(busyShortText(both), 'Using Safari (2 agents)');
  assert.equal(busyShortText([{ app: 'Safari', agent: 'Codex' }]), 'Using Safari');
  assert.equal(busyShortText([{ app: 'Safari', agent: 'Codex' }, { app: 'Safari', agent: 'Codex' }]), 'Using Safari');
  assert.equal(busyShortText([...both, { app: 'Notes', agent: 'Codex' }]), 'Using Safari (2 agents) +1');
  assert.doesNotMatch(busyTitle(both), /Also:/);
  // Two batches of one agent in one app are still one app.
  assert.equal(busyText([{ app: 'Safari', agent: 'Codex' }, { app: 'Safari', agent: 'Codex' }]), 'Codex is using Safari');
  assert.equal(busyText([...both, { app: 'Notes', agent: 'Codex' }]), 'Codex and Claude are using Safari and 1 more app');
  assert.equal(busyText([]), '');
});
