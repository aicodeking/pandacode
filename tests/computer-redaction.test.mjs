import test from 'node:test';
import assert from 'node:assert/strict';
globalThis.document ??= { documentElement: { dataset: {} } };
// Computer use's rows load lazily in the app (computer-ui.ts); register them as main.ts does.
const { useComputerTrace } = await import('../src/tool-trace-summary.ts');
useComputerTrace(await import('../src/tool-trace-computer.ts'));
const { pandacodeTrace } = await import('../src/tool-trace-pandacode.ts');

const act = step => { const trace = pandacodeTrace('computer_act', { app: 'Safari', actions: [step] }, '', false); return `${trace.verb} ${trace.object}`.trim(); };

test('redacted typed, pasted and set text names only the field', () => {
  for (const type of ['type', 'paste', 'set_value']) {
    for (const step of [{ type, ref: 'e4', text: 'hunter2', redacted: true }, { type, ref: 'e4', text: 'hunter2', secret: true }, { type, ref: 'e4', text: '••••' }]) {
      const line = act(step);
      assert.doesNotMatch(line, /hunter2|•/, `${type}: ${line}`);
      assert.match(line, /element e4 in Safari$/, `${type}: ${line}`);
    }
  }
  assert.equal(act({ type: 'type', ref: 'e4', text: 'hello' }), 'Typed “hello” in Safari', 'plain text still shows');
});
