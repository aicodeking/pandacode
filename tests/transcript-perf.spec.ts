import { expect, test, type Page } from '@playwright/test';
import { agentTurns, exposePreviewMessages, settled, type FixtureMessage } from './transcript-fixtures';

/* Budgets for a long agent thread. Timing is taken in the page, after a warm-up open has loaded every module, so a cold
 * dev server cannot fail it. Each budget is about three times what the windowed transcript measured (Apple silicon,
 * Chromium: open and send ~50 ms with no long task over ~65 ms; one step up at 4x CPU ~190 ms, every later one up to
 * ~330 ms), so a loaded machine passes while drawing whole pages (an open of seconds) does not. Steps deep in history
 * stay flat only because far cards skip layout; with that off they grow toward a second, too noisy for timing alone, so
 * that test also checks exactly that the far cards are set aside. The window check is exact. Chromium only (long tasks,
 * CPU throttling). */

// A benchmark: run with PERF=1 or by naming this file (playwright.config.ts perfSpecs). The window and far-row
// structure it relies on is checked without timing in tests/transcript-window/windowing.spec.ts.
// Keep the cases in this file from competing for the same frame deadlines.
test.describe.configure({ mode: 'default' });
// The trace recorder snapshots the growing transcript at each action and competes with its paints.
test.use({ trace: 'off' });
test.skip(({ browserName }) => browserName !== 'chromium', 'long tasks and CPU throttling are Chromium only');

/** The most a cold dev server may take to serve the app and the warm-up thread. */
const WARM_MS = 180_000;
const OPEN_MS = 200, LONG_TASK_MS = 200, SCROLL_TASK_MS = 200, SEND_MS = 200, STEP_TASK_MS = 500;
const STEP_PAINT_MS = 700, LATE_STEP_PAINT_MS = 850;
/** Steps taken deep into history, and the budget for the last of them. */
const STEPS = 16, LATE_STEP_MS = 1000;
/** A first page holds 100 messages, 17 six-message turns; the 40-message window draws about seven. */
const WINDOW_CARDS = 10;
/** The measured thread is long enough for every step below to draw more; the warm-up one is a page. */
const SESSION = 'session-2', SESSION_TURNS = 420, WARM = 'session-1', LAST = `Result ${SESSION_TURNS - 1}`, WARM_LAST = 'Result 099';

const reply = (label: string) => `## Result ${label}\n\n${'Some **formatted** text with `code` in it. '.repeat(30)}\n\n- one\n- two\n\n\`\`\`ts\nconst value = ${Number(label)};\n\`\`\``;

const watchLongTasks = (page: Page) => page.addInitScript(() => {
  (window as any).__longest = 0;
  new PerformanceObserver(list => { for (const entry of list.getEntries()) (window as any).__longest = Math.max((window as any).__longest, entry.duration); }).observe({ entryTypes: ['longtask'] });
});
const takeLongest = (page: Page) => page.evaluate(() => { const longest = (window as any).__longest as number; (window as any).__longest = 0; return longest; });
const cards = (page: Page) => page.locator('#transcript .turn-card');

/** Measure from the first scroll through the frame that paints a prepended turn in the viewport. */
const scrollStepMs = (page: Page) => page.locator('#transcript').evaluate(node => new Promise<number>((resolve, reject) => {
  const selector = '.turn-card[data-turn-card]';
  const before = new Set([...node.querySelectorAll(selector)].map(card => card.getAttribute('data-turn-card')));
  const added = new Set<Element>();
  const scroll = () => { node.scrollTop = 0; node.dispatchEvent(new Event('scroll')); };
  let frame = 0, intersected = false;
  const waitForPaint = () => {
    frame = 0;
    const view = node.getBoundingClientRect();
    const visible = [...added].some(card => {
      if (!node.contains(card)) return false;
      const rect = card.getBoundingClientRect();
      return rect.bottom > view.top && rect.top < view.bottom;
    });
    if (visible && intersected) {
      seen.disconnect();
      clearTimeout(timeout);
      resolve(performance.now() - start);
      return;
    }
    intersected = visible;
    // A prepend can preserve the reader below the inserted turns. Continue up to the new content.
    if (!visible && node.scrollTop > 0) scroll();
    frame = requestAnimationFrame(waitForPaint);
  };
  const seen = new MutationObserver(records => {
    for (const record of records) for (const row of record.addedNodes) {
      if (!(row instanceof Element)) continue;
      const card = row.matches(selector) ? row : row.querySelector(selector);
      if (card && !before.has(card.getAttribute('data-turn-card'))) added.add(card);
    }
    if (added.size) frame ||= requestAnimationFrame(waitForPaint);
    else if (!node.hasAttribute('aria-busy') && records.some(record => record.type === 'attributes')) {
      // A fetch can join a page without drawing it. Ask again once it has joined, on the same clock.
      requestAnimationFrame(() => { if (!added.size) scroll(); });
    }
  });
  seen.observe(node, { childList: true, attributes: true, attributeFilter: ['aria-busy'] });
  const timeout = setTimeout(() => {
    seen.disconnect();
    cancelAnimationFrame(frame);
    reject(new Error('No new turn painted in the viewport within 5 seconds of scrolling'));
  }, 5000);
  const start = performance.now();
  scroll();
}));

/** Clicks a thread's row in the page and times it until `heading` is drawn. */
const openMs = (page: Page, id: string, heading: string) => page.evaluate(([session, wanted]) => new Promise<number>(resolve => {
  const start = performance.now();
  (document.querySelector(`#navigation .task-item[data-id="${session}"]`) as HTMLElement).click();
  const check = () => [...document.querySelectorAll('#transcript h2')].some(node => node.textContent === wanted) ? resolve(performance.now() - start) : requestAnimationFrame(check);
  check();
}), [id, heading] as const);

async function seedPreview(page: Page, threads: Record<string, FixtureMessage[]>): Promise<void> {
  if (!process.env.PW_PROD) return exposePreviewMessages(page, threads);
  await page.addInitScript(seeded => { Object.assign(window, { __previewSeed: seeded }); }, threads);
  await page.route(/\/assets\/preview-[\w-]{8}\.js$/, async route => {
    const response = await route.fetch(), source = await response.text();
    // Locate the history table through the get_messages case, whose command name survives minification.
    const history = /\bcase\s*["']get_messages["']\s*:\s*\{[^{}]*?\(\s*([\w$]+)\s*\[\s*[\w$]+\.sessionId\s*\]\s*\?\?\s*\[\s*\]/.exec(source)?.[1];
    if (!history) throw new Error('Preview bundle fixture changed: no get_messages history table');
    await route.fulfill({ response, body: `${source}\nObject.assign(${history}, window.__previewSeed);\n` });
  });
}

/** Warmed up on another long thread, then settled on it with the measured thread never opened. */
async function warmed(page: Page): Promise<void> {
  await watchLongTasks(page);
  await seedPreview(page, { [SESSION]: agentTurns(SESSION_TURNS, SESSION, reply), [WARM]: agentTurns(100, WARM, reply) });
  // A cold dev server transforms every module on first request, which can take minutes on a loaded machine: the
  // warm-up waits as long as the test allows, and only the timed steps after it have budgets.
  await page.goto('/', { timeout: WARM_MS });
  await page.locator(`#navigation .task-item[data-id="${WARM}"]`).waitFor({ timeout: WARM_MS });
  await expect(page.locator('#transcript').getByRole('heading', { name: WARM_LAST })).toBeVisible({ timeout: WARM_MS });
  await settled(page);
  await takeLongest(page);
}

test('a long agent thread opens, switches, scrolls back and sends within budget', async ({ page }) => {
  test.setTimeout(WARM_MS + 120_000);
  await warmed(page);
  const transcript = page.locator('#transcript');

  const measured: Record<string, number> = {};
  const within = (name: string, value: number, budget: number) => { measured[name] = Math.round(value); expect(value, name).toBeLessThan(budget); };
  within('first open', await openMs(page, SESSION, LAST), OPEN_MS);
  // Past the trim's settle: a window, not the page, and it stays one.
  await page.waitForTimeout(800);
  expect(await cards(page).count()).toBeLessThanOrEqual(WINDOW_CARDS);
  within('longest task opening', await takeLongest(page), LONG_TASK_MS);

  await page.locator(`#navigation .task-item[data-id="${WARM}"]`).click();
  await expect(transcript.locator('.turn-card').first()).toBeVisible();
  await settled(page);
  await takeLongest(page);
  within('switching back', await openMs(page, SESSION, LAST), OPEN_MS);
  within('longest task switching', await takeLongest(page), LONG_TASK_MS);

  // Up through the loaded page and into a fetched one.
  const start = await cards(page).count();
  await expect(async () => {
    await transcript.evaluate(node => { node.scrollTop = 0; node.dispatchEvent(new Event('scroll')); });
    expect(await cards(page).count()).toBeGreaterThan(start + 12);
  }).toPass({ timeout: 45_000 });
  within('longest task scrolling back', await takeLongest(page), SCROLL_TASK_MS);

  await transcript.evaluate(node => { node.scrollTop = node.scrollHeight; });
  const prompt = page.locator('#prompt');
  await prompt.fill('One more thing');
  const sent = page.evaluate(text => new Promise<number>(resolve => {
    const host = document.querySelector('#transcript')!;
    let pressed = 0;
    document.querySelector('#prompt')!.addEventListener('keydown', () => { pressed = performance.now(); }, { once: true, capture: true });
    const seen = new MutationObserver(() => { if (pressed && host.textContent?.includes(text)) { seen.disconnect(); resolve(performance.now() - pressed); } });
    seen.observe(host, { childList: true, subtree: true, characterData: true });
  }), 'One more thing');
  await prompt.press('Enter');
  within('sending', await sent, SEND_MS);
  within('longest task sending', await takeLongest(page), LONG_TASK_MS);
  test.info().annotations.push({ type: 'measured (ms)', description: JSON.stringify(measured) });
  console.info(`measured (ms): ${JSON.stringify(measured)}`);
});

test('one step up stays short with the CPU slowed four times', async ({ page }) => {
  test.setTimeout(WARM_MS + 120_000);
  await warmed(page);
  await openMs(page, SESSION, LAST);
  await settled(page);
  const client = await page.context().newCDPSession(page);
  await client.send('Emulation.setCPUThrottlingRate', { rate: 4 });
  await takeLongest(page);
  const painted = await scrollStepMs(page);
  await settled(page);
  const longest = await takeLongest(page);
  await client.send('Emulation.setCPUThrottlingRate', { rate: 1 });
  test.info().annotations.push({ type: 'longest step task (ms)', description: String(Math.round(longest)) });
  test.info().annotations.push({ type: 'scroll to painted turn at 4x (ms)', description: String(Math.round(painted)) });
  console.info(`one step at 4x: ${Math.round(painted)} ms to paint, longest task ${Math.round(longest)} ms`);
  expect(longest, 'longest task in one step').toBeLessThan(STEP_TASK_MS);
  expect(painted, 'scroll to first painted turn in one step').toBeLessThan(STEP_PAINT_MS);
});

test('the last of many steps up stays short with the CPU slowed four times', async ({ page }) => {
  test.setTimeout(WARM_MS + 240_000);
  await warmed(page);
  await openMs(page, SESSION, LAST);
  await settled(page);
  const transcript = page.locator('#transcript');
  const client = await page.context().newCDPSession(page);
  await client.send('Emulation.setCPUThrottlingRate', { rate: 4 });
  const steps: number[] = [], paints: number[] = [];
  for (let step = 0; step < STEPS; step++) {
    await takeLongest(page);
    paints.push(await scrollStepMs(page));
    await settled(page);
    steps.push(await takeLongest(page));
  }
  await client.send('Emulation.setCPUThrottlingRate', { rate: 1 });
  const nodes = await transcript.evaluate(node => node.querySelectorAll('*').length);
  // Timing alone is noisy: the cards far above the reader must also be out of layout, which is what keeps a step flat.
  const asideCards = await transcript.evaluate(node => [...node.querySelectorAll<HTMLElement>(':scope > *')].filter(row => row.style.contentVisibility === 'auto' && (row.matches('.turn-card') || row.querySelector('.turn-card'))).length);
  test.info().annotations.push({ type: 'step tasks at 4x (ms)', description: steps.map(Math.round).join(', ') });
  test.info().annotations.push({ type: 'scroll to painted turn at 4x (ms)', description: paints.map(Math.round).join(', ') });
  console.info(`step tasks at 4x: ${steps.map(Math.round).join(', ')} ms; ${await cards(page).count()} cards, ${nodes} nodes`);
  console.info(`scroll to painted turn at 4x: ${paints.map(Math.round).join(', ')} ms`);
  expect(asideCards, 'cards far from the reader skip layout').toBeGreaterThan((await cards(page).count()) / 2);
  // The median of the last three steps: one noisy frame on a loaded machine does not decide it.
  const late = steps.slice(-3).sort((a, b) => a - b)[1];
  expect(late, 'longest task in the last steps up').toBeLessThan(LATE_STEP_MS);
  const painted = paints.slice(-3).sort((a, b) => a - b)[1];
  expect(painted, 'scroll to first painted turn in the last steps up').toBeLessThan(LATE_STEP_PAINT_MS);
});

test('scrolling near 100 deferred transcript rows uses a bounded number of geometry reads', async ({ page }) => {
  test.skip(Boolean(process.env.PW_PROD), 'Dev-only module harness for /src/transcript-window.ts; covered end-to-end by full-app transcript tests in PW_PROD.');
  await page.goto('/');
  const measured = await page.evaluate(async modulePath => {
    const { skipFarRows } = await import(modulePath) as typeof import('../src/transcript-window');
    const scroller = document.createElement('div');
    scroller.style.cssText = 'position:fixed;inset:0 auto auto 0;width:200px;height:600px;overflow:auto;overflow-anchor:none';
    const seen = new Set<HTMLElement>();
    let reads = 0;
    const rows = Array.from({ length: 100 }, () => {
      const row = document.createElement('div');
      row.style.height = '18px';
      const rect = row.getBoundingClientRect.bind(row);
      row.getBoundingClientRect = () => { reads++; seen.add(row); return rect(); };
      return row;
    });
    const spacer = document.createElement('div');
    spacer.style.height = '4000px';
    scroller.append(...rows, spacer);
    document.body.append(scroller);

    const until = async (ready: () => boolean): Promise<void> => {
      for (let frame = 0; frame < 120; frame++) {
        if (ready()) return;
        await new Promise(requestAnimationFrame);
      }
      throw new Error('Deferred row fixture did not settle');
    };
    scroller.scrollTop = 5000;
    const far = skipFarRows(scroller, () => {}, () => true);
    far.sync(rows);
    await until(() => rows.every(far.isAside));
    // All rows enter the IntersectionObserver margin above the viewport, with the last at the 400px cutoff.
    scroller.scrollTop = 2200;
    await until(() => seen.size === rows.length);

    const scroll = (top: number) => {
      scroller.scrollTop = top;
      scroller.dispatchEvent(new Event('scroll'));
    };
    const measure = (start: number, step: number) => {
      reads = 0;
      for (let event = 1; event <= 60; event++) scroll(start + step * event);
      return reads;
    };
    const down = measure(2200, 1);
    const up = measure(2260, -1);
    const heldBeforeEntry = rows.filter(far.isAside).length;
    reads = 0;
    scroll(1799);
    const result = { down, up, heldBeforeEntry, entryReads: reads, revealedInScroll: !far.isAside(rows[99]) };
    far.sync([]);
    scroller.remove();
    return result;
  }, '/src/transcript-window.ts');
  console.info(`deferred row geometry reads: ${JSON.stringify(measured)}`);
  expect(measured.heldBeforeEntry).toBe(100);
  expect(measured.down).toBeLessThanOrEqual(60);
  expect(measured.up).toBeLessThanOrEqual(60);
  expect(measured.entryReads).toBeLessThanOrEqual(4);
  expect(measured.revealedInScroll).toBe(true);
});
