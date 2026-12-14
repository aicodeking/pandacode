import { expect, test, type Page } from '@playwright/test';

/* A running thread shown again (window back, pane back) reads the live text Rust held while it was hidden
 * (should_emit_to_desktop drops text for hidden threads), and a failed visible-thread report is sent again. */

const prompt = (page: Page) => page.locator('#prompt');
const live = (page: Page) => page.locator('#stream-region');

test.beforeEach(async ({ page }) => {
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch(), source = await response.text();
    const marker = /switch\s*\(command\)\s*\{/;
    expect(source).toMatch(marker);
    const body = source.replace(marker, `
      if (command === 'set_visible_session') {
        (window.__visibleCalls ??= []).push(args.sessionId ?? null);
        if (window.__failVisible && !document.hidden) { window.__failVisible = false; throw new Error('Visible report failed.'); }
      }
      if (command === 'get_messages') {
        (window.__historyReads ??= []).push(args.sessionId);
        const held = window.__live?.[args.sessionId];
        if (held) return { messages: messages[args.sessionId] ?? [], hasOlder: false, ...held };
      }
      switch (command) {`);
    await route.fulfill({ response, body: body + `
      window.__agent = event => emit('agent-event', event);
    ` });
  });
  await page.goto('/');
  await expect(prompt(page)).toBeEnabled({ timeout: 20_000 });
  await expect.poll(() => openId(page)).toBeTruthy();
});

const openId = (page: Page) => page.evaluate(() => (window as any).__previewHints.visible as string | null);
const agent = (page: Page, event: Record<string, unknown>) => page.evaluate(value => (window as any).__agent(value), event);
const setHidden = (page: Page, hidden: boolean) => page.evaluate(value => {
  Object.defineProperty(document, 'hidden', { configurable: true, value });
  document.dispatchEvent(new Event('visibilitychange'));
}, hidden);
const reads = (page: Page, id: string) => page.evaluate(sessionId => ((window as any).__historyReads ?? []).filter((read: string) => read === sessionId).length, id);
const visibleCalls = (page: Page) => page.evaluate(() => ((window as any).__visibleCalls ?? []) as (string | null)[]);

async function startLive(page: Page): Promise<string> {
  const id = (await openId(page))!;
  await agent(page, { sessionId: id, kind: 'status', text: 'Working…' });
  await agent(page, { sessionId: id, kind: 'text', text: 'Before ', liveOffset: 0, liveMsgSeq: 1 });
  await expect(live(page)).toContainText('Before');
  return id;
}

test('a running thread shown again draws the live text it missed while hidden, once', async ({ page }) => {
  const id = await startLive(page);
  await setHidden(page, true);
  // While hidden Rust sends no text; its buffer keeps growing.
  await page.evaluate(sessionId => { (window as any).__live = { [sessionId]: { liveText: 'Before hidden output', liveMsgSeq: 1 } }; }, id);
  await setHidden(page, false);
  await expect(live(page)).toContainText('Before hidden output');
  // A delta overlapping the snapshot is trimmed, not repeated.
  await agent(page, { sessionId: id, kind: 'text', text: 'hidden output and more', liveOffset: 7, liveMsgSeq: 1 });
  await expect(live(page)).toContainText('Before hidden output and more');
  await expect.poll(() => live(page).innerText().then(text => text.split('Before').length - 1)).toBe(1);
});

test('an idle thread shown again reads no history', async ({ page }) => {
  const id = (await openId(page))!;
  const before = await reads(page, id);
  await setHidden(page, true);
  await setHidden(page, false);
  await page.waitForTimeout(300);
  expect(await reads(page, id)).toBe(before);
});

test('a failed visible-thread report is sent again by the next view change', async ({ page }) => {
  const id = await startLive(page);
  await setHidden(page, true);
  await page.evaluate(() => { (window as any).__failVisible = true; });
  await setHidden(page, false);
  await expect.poll(async () => (await visibleCalls(page)).at(-1)).toBe(id);
  const sent = (await visibleCalls(page)).length;
  // Same set of threads: before the fix the stale key skipped this report, so Rust kept the thread hidden.
  await page.evaluate(() => window.dispatchEvent(new Event('resize')));
  await expect.poll(async () => (await visibleCalls(page)).length).toBeGreaterThan(sent);
  expect((await visibleCalls(page)).at(-1)).toBe(id);
});
