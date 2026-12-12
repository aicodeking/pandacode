import { expect, test, type Locator, type Page } from '@playwright/test';
import { openComposer } from './helpers';

type Counted = Window & { __heightWrites?: number; __layoutReads?: number };

/** Counts every write of the prompt's inline height (an 'auto' and back is two), and scrollHeight reads on it. */
async function count(field: Locator): Promise<void> {
  await field.evaluate(el => {
    const w = window as Counted;
    w.__heightWrites = 0; w.__layoutReads = 0;
    // CSS properties are not plain accessors in every engine, so the box's style object is wrapped instead.
    const style = (el as HTMLElement).style;
    const counted = new Proxy(style, {
      get: (target, key) => { const value = Reflect.get(target, key, target); return typeof value === 'function' ? value.bind(target) : value; },
      set: (target, key, value) => { if (key === 'height') w.__heightWrites!++; return Reflect.set(target, key, value, target); },
    });
    Object.defineProperty(el, 'style', { configurable: true, get: () => counted });
    const own = Object.getOwnPropertyDescriptor(Element.prototype, 'scrollHeight')!;
    Object.defineProperty(el, 'scrollHeight', { configurable: true, get() { w.__layoutReads!++; return own.get!.call(this); } });
  });
}
const counters = (page: Page) => page.evaluate(() => ({ writes: (window as Counted).__heightWrites ?? 0, reads: (window as Counted).__layoutReads ?? 0 }));
const resetCounters = (page: Page) => page.evaluate(() => { (window as Counted).__heightWrites = 0; (window as Counted).__layoutReads = 0; });

/** The prompt's height and the height a full measurement (box released) gives, capped like the app's. */
function heights(field: Locator): Promise<{ shown: number; exact: number }> {
  return field.evaluate(el => {
    const box = el as HTMLTextAreaElement, kept = box.style.height;
    const read = Object.getOwnPropertyDescriptor(Element.prototype, 'scrollHeight')!.get!;
    box.style.height = 'auto';
    const natural = read.call(box) as number;
    box.style.height = kept;
    return { shown: parseFloat(kept), exact: Math.min(natural, 180) };
  });
}
async function expectExact(field: Locator): Promise<number> {
  let settledHeight = NaN;
  await expect(async () => {
    const { shown, exact } = await heights(field);
    expect(shown).toBe(exact);
    settledHeight = shown;
  }).toPass({ timeout: 5_000 });
  return settledHeight;
}

test('single-line typing writes the height no more after the first keystroke, and reads no layout', async ({ page }) => {
  const field = await openComposer(page);
  await count(field);
  const empty = await expectExact(field);
  await resetCounters(page);
  await field.press('h');
  expect(await counters(page), 'the first keystroke can reuse the empty prompt fit').toEqual({ writes: 0, reads: 0 });
  await field.pressSequentially('ello world, one plain line');
  await expect(field).toHaveValue('hello world, one plain line');
  expect(await counters(page)).toEqual({ writes: 0, reads: 0 });
  // Deleting within the line is still one line: nothing written, nothing laid out.
  await field.press('Backspace'); await field.press('Backspace');
  expect(await counters(page)).toEqual({ writes: 0, reads: 0 });
  expect(await expectExact(field)).toBe(empty);
  await expect(field).toHaveValue('hello world, one plain li');
  // The counters do see a change: a paste of several lines releases the box and writes its new height.
  await field.fill('a\nb\nc\nd\ne');
  await expect.poll(async () => (await counters(page)).writes).toBeGreaterThan(0);
  await expectExact(field);
});

test('blurring the prompt flushes the latest draft before the write timer', async ({ page }) => {
  const field = await openComposer(page);
  const stored = await field.evaluate(node => {
    const box = node as HTMLTextAreaElement;
    const key = 'pandacode.draft:' + box.dataset.sessionId;
    const edit = (value: string) => { box.value = value; box.dispatchEvent(new Event('input', { bubbles: true })); };
    edit('First version');
    edit('Latest unsent draft');
    const before = localStorage.getItem(key);
    box.blur();
    return { before: before && JSON.parse(before).text, after: JSON.parse(localStorage.getItem(key) ?? '{}').text };
  });
  expect(stored.before).not.toBe('Latest unsent draft');
  expect(stored.after).toBe('Latest unsent draft');
});

test('multi-line text grows and shrinks the box exactly, typed or pasted', async ({ page }) => {
  const field = await openComposer(page);
  const oneLine = await expectExact(field);
  await field.fill('one\ntwo\nthree\nfour');
  const four = await expectExact(field);
  expect(four).toBeGreaterThan(oneLine);
  // Typed at the end: the box grows line by line, never past the cap, and stays exact.
  await field.press('End');
  for (let line = 0; line < 6; line++) {
    await field.press('Shift+Enter');
    await field.pressSequentially('more');
  }
  const tall = await expectExact(field);
  expect(tall).toBeGreaterThan(four);
  expect(tall).toBeLessThanOrEqual(180);
  // A long line typed at the end wraps and grows the box like a measurement does.
  await field.fill('x');
  await field.press('End');
  // Long enough to wrap past the box's two-row floor at any desktop width.
  await field.pressSequentially('word '.repeat(90));
  await expect(async () => {
    expect(await expectExact(field)).toBeGreaterThan(oneLine);
  }).toPass();
  // Deleting back to one line shrinks it to the one-line height.
  await field.fill('back to one');
  expect(await expectExact(field)).toBe(oneLine);
  await field.fill('');
  expect(await expectExact(field)).toBe(oneLine);
});

test('appending to multi-line text writes the height only when it changes', async ({ page }) => {
  const field = await openComposer(page);
  await field.fill('first\nsecond');
  await expectExact(field);
  await field.press('End');
  await count(field);
  await field.pressSequentially(' and a few more words');
  expect((await counters(page)).writes).toBe(0);
  await expectExact(field);
});

test('a window resize and the interface scale keep the height exact', async ({ page }) => {
  const field = await openComposer(page);
  await field.fill('word '.repeat(30));
  await expectExact(field);
  await page.setViewportSize({ width: 900, height: 800 });
  await expect.poll(async () => { const { shown, exact } = await heights(field); return shown === exact; }).toBe(true);
  await field.press('End');
  await field.pressSequentially(' tail');
  await expectExact(field);
  await page.evaluate(() => { document.documentElement.style.fontSize = '20px'; window.dispatchEvent(new Event('pandacode-ui-scale-change')); });
  await expectExact(field);
  await field.pressSequentially(' more');
  await expectExact(field);
});

test('IME composition still types, commits and keeps the height exact', async ({ page, browserName }) => {
  test.skip(browserName !== 'chromium', 'IME is driven through the Chrome DevTools protocol');
  const field = await openComposer(page);
  await field.pressSequentially('abc ');
  const cdp = await page.context().newCDPSession(page);
  await cdp.send('Input.imeSetComposition', { text: 'に', selectionStart: 1, selectionEnd: 1 });
  await cdp.send('Input.imeSetComposition', { text: 'にほん', selectionStart: 3, selectionEnd: 3 });
  await cdp.send('Input.insertText', { text: '日本' });
  await expect(field).toHaveValue('abc 日本');
  await expectExact(field);
  // Text no canvas measures (CJK) still grows exactly once it wraps.
  await cdp.send('Input.insertText', { text: '語'.repeat(120) });
  await expectExact(field);
  // Nothing was sent.
  await expect(field).toHaveValue(`abc 日本${'語'.repeat(120)}`);
});

test('typing resolves the prompt\'s styles once, not on every keystroke', async ({ page }) => {
  const field = await openComposer(page);
  await field.fill('first\nsecond');
  await field.press('End');
  await field.evaluate(el => {
    const w = window as Window & { __styleReads?: number };
    w.__styleReads = 0;
    const own = window.getComputedStyle.bind(window);
    window.getComputedStyle = ((target: Element, pseudo?: string | null) => { if (target === el) w.__styleReads!++; return own(target, pseudo); }) as typeof window.getComputedStyle;
  });
  const reads = () => page.evaluate(() => (window as Window & { __styleReads?: number }).__styleReads ?? 0);
  // Multi-line text typed at the end, then one plain line: each keystroke fits the box without resolving its styles.
  await field.pressSequentially(' and a few more words');
  await field.fill('');
  await field.pressSequentially('one plain line of text');
  const typed = await reads();
  expect(typed, 'style reads while typing 43 characters').toBeLessThanOrEqual(2);
  await expectExact(field);
  // A resize still re-reads them, and the height stays exact.
  await page.setViewportSize({ width: 900, height: 800 });
  await field.pressSequentially(' and more');
  await expectExact(field);
});

/* The running (non-team) composer hides the steer bar's Edit and Clear while the draft is empty and shows them on the
 * first key. The bar keeps its height for the whole run, so that toggle must not move the real prompt (the native
 * overlay sits over it) or Stop, at a true 420px form and a wide one. Runs are held open as in tests/steering.spec.ts. */
for (const formWidth of [420, 804]) test(`a running ${formWidth}px composer keeps the prompt and Stop still from empty to the first key and back`, async ({ page }) => {
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch(), source = await response.text();
    const marker = /switch\s*\(command\)\s*\{/;
    expect(source).toMatch(marker);
    await route.fulfill({ response, body: source.replace(marker, `(window.__steerCalls ??= []).push({ command, args: structuredClone(args) });
      if (command === 'send_message') { session(args.sessionId).status = 'running'; return; }
      switch (command) {`) });
  });
  const field = await openComposer(page);
  await field.fill('Build the feature');
  await field.press('Enter');
  const stop = page.getByRole('button', { name: 'Stop task', exact: true });
  await expect(stop).toBeVisible();
  await expect(field).toHaveValue('');
  // #composer-area carries 30px of side padding around the form.
  await page.locator('#composer-area').evaluate((el, width) => { el.style.width = `${width}px`; el.style.maxWidth = `${width}px`; }, formWidth + 60);
  const form = page.locator('#composer');
  await expect.poll(() => form.evaluate(el => el.getBoundingClientRect().width)).toBe(formWidth);
  await field.focus();
  const edit = page.getByRole('button', { name: 'Edit draft', exact: true }), clear = page.getByRole('button', { name: 'Clear draft', exact: true });
  const steer = page.getByRole('button', { name: 'Steer the running turn' });

  const snapshot = () => page.evaluate(() => {
    const box = (el: Element | null) => { const r = el!.getBoundingClientRect(); return { x: r.x, y: r.y, width: r.width, height: r.height }; };
    const formEl = document.querySelector<HTMLElement>('#composer')!, prompt = document.querySelector<HTMLTextAreaElement>('#prompt')!;
    const edge = formEl.getBoundingClientRect();
    const controls = [...document.querySelectorAll<HTMLElement>('#composer .composer-steer-bar > button, #composer [data-action="stop"]')];
    return {
      prompt: box(prompt), stop: box(document.querySelector('#composer [data-action="stop"]')), bar: box(document.querySelector('#composer .composer-steer-bar')),
      overflow: { form: formEl.scrollWidth - formEl.clientWidth, area: document.querySelector('#composer-area')!.scrollWidth - document.querySelector('#composer-area')!.clientWidth },
      outside: controls.filter(c => { const r = c.getBoundingClientRect(); return r.left < edge.left - 0.5 || r.right > edge.right + 0.5 || r.top < edge.top - 0.5 || r.bottom > edge.bottom + 0.5; }).map(c => c.dataset.action),
      focused: document.activeElement === prompt, caret: [prompt.selectionStart, prompt.selectionEnd], length: prompt.value.length,
    };
  });
  const expectSettled = async (draft: string) => {
    const shot = await snapshot();
    expect(shot.focused, `prompt keeps focus with "${draft}"`).toBe(true);
    expect(shot.caret, 'caret at the end of the draft').toEqual([draft.length, draft.length]);
    expect(shot.overflow, 'no horizontal overflow').toEqual({ form: 0, area: 0 });
    expect(shot.outside, 'steer controls and Stop stay inside the form').toEqual([]);
    return shot;
  };

  await expect(edit).toBeHidden(); await expect(clear).toBeHidden();
  await expect(steer).toHaveAttribute('aria-disabled', 'true');
  const empty = await expectSettled('');
  await page.keyboard.press('K');
  await expect(field).toHaveValue('K');
  await expect(edit).toBeVisible(); await expect(clear).toBeVisible();
  await expect(steer).toHaveAttribute('aria-disabled', 'false');
  const typed = await expectSettled('K');
  await page.keyboard.press('Backspace');
  await expect(field).toHaveValue('');
  await expect(edit).toBeHidden(); await expect(clear).toBeHidden();
  await expect(steer).toHaveAttribute('aria-disabled', 'true');
  const cleared = await expectSettled('');
  for (const [label, shot] of [['first key', typed], ['cleared again', cleared]] as const) {
    expect(shot.prompt, `prompt bounds unchanged on ${label}`).toEqual(empty.prompt);
    expect(shot.stop, `Stop bounds unchanged on ${label}`).toEqual(empty.stop);
    expect(shot.bar, `steer bar bounds unchanged on ${label}`).toEqual(empty.bar);
  }
  // Nothing was steered or stopped.
  expect(await page.evaluate(() => ((window as any).__steerCalls ?? []).filter((c: any) => c.command === 'steer_task' || c.command === 'stop_session').length)).toBe(0);
});
