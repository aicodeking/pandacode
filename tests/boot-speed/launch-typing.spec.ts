import { expect, test, type Page } from '@playwright/test';
import { previewBody, type BootstrapWindow } from './helpers';

/* Launch typing (index.html #boot-prompt, main.ts adoptBootPrompt): the composer field is in the first paint with the
 * keyboard, before any script loads, so keys typed during launch echo at once. It waits in the composer area while boot
 * reads, and the first thread's composer adopts the element itself: every key lands once, in order, and focus stays. */
type LaunchWindow = BootstrapWindow & { __bootField?: Element | null };
/** Holds main.ts and the bootstrap read. With `newTask`, the launch reopens the project's New task instead of session-1;
 *  with `noThread`, the bootstrap lists no task, so boot draws no composer. */
async function holdLaunch(page: Page, draft?: string, newTask = false, noThread = false, reopenThread = 'session-1'): Promise<() => void> {
  let releaseMain!: () => void;
  const mainHeld = new Promise<void>(resolve => { releaseMain = resolve; });
  await page.route('**/src/main.ts*', async route => { await mainHeld; await route.continue(); });
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    const source = await response.text();
    const marker = 'result = { projects: projectList, sessions: sessionList, queues,';
    expect(source).toContain(marker);
    const held = source.replace(marker, 'await new Promise(resolve => { window.__releaseBootstrap = resolve; }); ' + (noThread ? 'result = { projects: projectList, sessions: [], queues: [], activeSessionId: null, activeThread: null }; break; ' : '') + marker);
    await route.fulfill({ response, body: previewBody(held) });
  });
  await page.addInitScript(([text, reopenNewTask, threadId]) => {
    if (reopenNewTask) {
      localStorage.setItem('pandacode.project', 'project-1');
      localStorage.setItem('pandacode.openThread', 'unsent-project-draft');
      localStorage.setItem('pandacode.openNewTask', '1');
    } else localStorage.setItem('pandacode.openThread', threadId);
    if (text) localStorage.setItem('pandacode.draft:session-1', JSON.stringify({ t: Date.now(), text }));
  }, [draft ?? '', newTask, reopenThread] as const);
  // WebKit holds `load` for the held module; the static page is parsed and painted by DOMContentLoaded.
  await page.goto('/', { waitUntil: 'domcontentloaded' });
  return releaseMain;
}
async function typeThroughLaunch(page: Page, releaseMain: () => void): Promise<void> {
  // Only index.html has loaded: the static field already has the keyboard and echoes.
  const early = page.locator('#boot-prompt');
  await expect(early).toBeFocused();
  await page.keyboard.type('qz17');
  await expect(early).toHaveValue('qz17');
  await page.evaluate(() => { (window as LaunchWindow).__bootField = document.querySelector('#boot-prompt'); });
  releaseMain();
  // main.ts is up and boot is reading: the field waits in the composer area, keyboard kept.
  await page.waitForFunction(() => typeof (window as LaunchWindow).__releaseBootstrap === 'function');
  await expect(page.locator('#composer-area #boot-prompt')).toBeFocused();
  await page.keyboard.type('qz27');
  await page.evaluate(() => (window as LaunchWindow).__releaseBootstrap!());
  await expect(page.locator('#prompt')).toHaveAttribute('data-session-id', 'session-1');
  await page.keyboard.type('qz37');
}

/* The launch echo is painted as it arrives (a boot field that took the keys but painted nothing in the composer region
 * until main.ts took over showed no typed text through a cold start or relaunch). With main.ts held, each typed
 * character must be in the field and on screen: a visible, unclipped, uncovered field in the viewport, readable text,
 * and pixels that change as the characters arrive. Contrast uses the field's painted background. */
test('characters typed before main.ts loads are painted in the launch field as they arrive', async ({ page }) => {
  // main.ts is held behind a gate in the module that stands in for it, not at the network: a held request also holds
  // WebKit's `load`, and with it `document.fonts.ready`, which every screenshot waits for.
  await page.route(/\/src\/main\.ts(\?(?!w22real).*)?$/, route => route.fulfill({
    contentType: 'text/javascript',
    body: "await new Promise(resolve => { window.__releaseMain = resolve; }); await import('/src/main.ts?w22real');",
  }));
  await page.addInitScript(() => localStorage.setItem('pandacode.openThread', 'session-1'));
  await page.goto('/', { waitUntil: 'domcontentloaded' });
  await page.waitForFunction(() => typeof (window as { __releaseMain?: unknown }).__releaseMain === 'function');
  const field = page.locator('#boot-prompt');
  await expect(field).toBeFocused();
  expect(await page.evaluate(() => (window as { __bootMarks?: [string, number][] }).__bootMarks?.some(([name]) => name === 'main-eval') ?? false), 'main.ts is still held').toBe(false);
  const box = (await field.boundingBox())!;
  const view = page.viewportSize()!;
  expect(box.width).toBeGreaterThan(100);
  expect(box.height).toBeGreaterThan(20);
  expect(box.x >= 0 && box.y >= 0 && box.x + box.width <= view.width && box.y + box.height <= view.height, 'inside the viewport').toBe(true);
  // The first text line: the field's padding box start, one line down.
  const line = await field.evaluate(el => {
    const style = getComputedStyle(el), rect = el.getBoundingClientRect();
    const lineHeight = parseFloat(style.lineHeight) || parseFloat(style.fontSize) * 1.2;
    return { x: rect.left + parseFloat(style.paddingLeft), y: rect.top + parseFloat(style.paddingTop), height: lineHeight };
  });
  const clip = { x: Math.floor(line.x), y: Math.floor(line.y), width: 140, height: Math.ceil(line.height) };
  const nextPaint = () => page.evaluate(() => new Promise<void>(resolve => requestAnimationFrame(() => requestAnimationFrame(() => resolve()))));
  const shot = async () => {
    await nextPaint();
    return page.screenshot({ clip, animations: "allow", caret: "initial", timeout: 5_000 });
  };
  const before = await shot();
  const shots: Buffer[] = [];
  for (const [index, key] of [...'xkvw'].entries()) {
    await page.keyboard.type(key);
    await expect(field).toHaveValue('xkvw'.slice(0, index + 1));
    shots.push(await shot());
  }
  // Each arriving character changes the painted line: the echo is drawn key by key, not held back.
  expect(shots[0].equals(before), 'the first character is painted').toBe(false);
  for (let i = 1; i < shots.length; i++) expect(shots[i].equals(shots[i - 1]), `character ${i + 1} is painted`).toBe(false);
  // Sample the painted background in the empty padding, as in boot-launch-contrast.spec.ts.
  const pixel = await page.screenshot({ clip: { x: Math.floor(box.x + box.width - 2), y: Math.floor(box.y + 2), width: 1, height: 1 } });
  const seen = await field.evaluate(async (el, { at, png }) => {
    const style = getComputedStyle(el);
    let hidden = false;
    for (let node: Element | null = el; node; node = node.parentElement) {
      const own = getComputedStyle(node);
      if (own.visibility !== 'visible' || own.display === 'none' || Number(own.opacity) < 1 || own.contentVisibility === 'hidden') hidden = true;
    }
    const rgba = style.color.match(/[\d.]+/g)!.map(Number);
    const ctx = document.createElement('canvas').getContext('2d')!;
    ctx.font = `${style.fontWeight} ${style.fontSize} ${style.fontFamily}`;
    const lum = (r: number, g: number, b: number) => [r, g, b].map(c => c / 255).map(c => c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4).reduce((sum, c, i) => sum + c * [0.2126, 0.7152, 0.0722][i], 0);
    const sample = new Image();
    sample.src = `data:image/png;base64,${png}`;
    await sample.decode();
    ctx.drawImage(sample, 0, 0);
    const [r, g, b] = ctx.getImageData(0, 0, 1, 1).data;
    const alpha = rgba[3] ?? 1;
    const blend = (paper: number, channel: number) => paper * (1 - alpha) + channel * alpha;
    const text = lum(blend(r, rgba[0]), blend(g, rgba[1]), blend(b, rgba[2])), canvas = lum(r, g, b);
    return {
      hidden, readOnly: el.readOnly, fontSize: parseFloat(style.fontSize), alpha: rgba[3] ?? 1,
      contrast: (Math.max(text, canvas) + 0.05) / (Math.min(text, canvas) + 0.05),
      textWidth: ctx.measureText(el.value).width,
      topAtText: document.elementFromPoint(at.x + 4, at.y + at.height / 2) === el,
    };
  }, { at: line, png: pixel.toString('base64') });
  expect(seen.hidden, 'no ancestor hides it').toBe(false);
  expect(seen.readOnly, 'typing is not held').toBe(false);
  expect(seen.fontSize).toBeGreaterThanOrEqual(12);
  expect(seen.alpha).toBeGreaterThan(0.9);
  expect(seen.contrast, 'readable over the painted field').toBeGreaterThan(4.5);
  expect(seen.textWidth).toBeGreaterThan(10);
  expect(seen.topAtText, 'nothing covers the text line').toBe(true);
  await page.evaluate(() => (window as { __releaseMain?: () => void }).__releaseMain!());
  await expect(page.locator('#prompt')).toHaveValue(/xkvw$/);
});

test('keys typed before boot finishes land in the composer once, in order, with focus kept', async ({ page }) => {
  const releaseMain = await holdLaunch(page);
  await typeThroughLaunch(page, releaseMain);
  const field = page.locator('#prompt');
  await expect(field).toHaveValue('qz17qz27qz37');
  await expect(field).toBeFocused();
  await expect(page.locator('#boot-prompt, #boot-composer')).toHaveCount(0);
  await expect(page.locator('textarea#prompt')).toHaveCount(1);
  // The adopted field is the one painted first, now carrying the composer's own attributes.
  expect(await page.evaluate(() => (window as LaunchWindow).__bootField === document.querySelector('#prompt'))).toBe(true);
  await expect(field).toHaveAttribute('aria-label', 'Message your coding agent');
  await expect(field).not.toHaveAttribute('autofocus');
  expect(await field.evaluate(el => [(el as HTMLTextAreaElement).selectionStart, (el as HTMLTextAreaElement).selectionEnd])).toEqual([12, 12]);
  // The typed text is the thread's draft and sends as typed.
  await expect.poll(() => page.evaluate(() => JSON.parse(localStorage.getItem('pandacode.draft:session-1') ?? 'null')?.text)).toBe('qz17qz27qz37');
});

test('text typed during launch follows the thread\'s saved draft on a new line', async ({ page }) => {
  const releaseMain = await holdLaunch(page, 'kept draft');
  await typeThroughLaunch(page, releaseMain);
  const field = page.locator('#prompt');
  await expect(field).toHaveValue('kept draft\nqz17qz27qz37');
  await expect(field).toBeFocused();
});

test('a launch with nothing typed shows the saved draft and drops the launch field', async ({ page }) => {
  const releaseMain = await holdLaunch(page, 'kept draft');
  await expect(page.locator('#boot-prompt')).toBeFocused();
  releaseMain();
  await page.waitForFunction(() => typeof (window as LaunchWindow).__releaseBootstrap === 'function');
  await page.evaluate(() => (window as LaunchWindow).__releaseBootstrap!());
  const field = page.locator('#prompt');
  await expect(field).toHaveValue('kept draft');
  await expect(field).toBeFocused();
  await expect(page.locator('#boot-prompt, #boot-composer')).toHaveCount(0);
  await expect(page.locator('textarea#prompt')).toHaveCount(1);
});

/* The launch field is drawn in the composer's own geometry (index.html) and the inspector column is decided before the
 * first render (main.ts `inspectorShown`, entry.ts for the static field), so the text line never moves from the first
 * paint to the adopted composer. A reader (or an OCR timing tool) follows that line from launch: a field parked 22 px
 * above it, or a composer that jumps ~120 px sideways when the inspector column arrives between park and adopt, makes
 * the first read late.
 * Frames before entry.ts runs assume the default open inspector (the CSP allows no inline script to read the choice),
 * so with the inspector kept closed only frames from entry.ts on are held to the line. */
type LineBox = { x: number; y: number; width: number; closed: boolean; entered: boolean };
type LineWindow = LaunchWindow & { __lineBoxes?: LineBox[] };
for (const [inspector, collapsed] of [['open', false], ['closed', false], ['open', true]] as const) {
  test(`a launch that reopens a New task keeps the launch text on one unmoving text line (inspector ${inspector}${collapsed ? ', sidebar collapsed at 160%' : ''})`, async ({ page }) => {
    await page.addInitScript(({ closed, collapsed }) => {
      if (collapsed) {
        localStorage.setItem('pandacode.sidebarCollapsed', 'true');
        localStorage.setItem('pandacode.uiScale', '1.6');
      }
      if (closed) localStorage.setItem('pandacode.inspector.chosen', 'false');
      // Every frame from the first: the field's text box (inside its padding) and whether the inspector column is closed.
      const boxes: LineBox[] = (window as LineWindow).__lineBoxes = [];
      const sample = (): void => {
        const field = document.querySelector<HTMLTextAreaElement>('#boot-prompt, #prompt');
        if (field?.isConnected && field.offsetParent) {
          const rect = field.getBoundingClientRect(), style = getComputedStyle(field);
          const box = { x: rect.x + parseFloat(style.paddingLeft), y: rect.y + parseFloat(style.paddingTop), width: rect.width - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight), closed: document.querySelector('.workspace')?.classList.contains('inspector-closed') ?? closed, entered: Boolean((window as Window & { __bootMarks?: unknown }).__bootMarks) };
          const last = boxes.at(-1);
          if (!last || last.x !== box.x || last.y !== box.y || last.width !== box.width || last.closed !== box.closed || last.entered !== box.entered) boxes.push(box);
        }
        requestAnimationFrame(sample);
      };
      requestAnimationFrame(sample);
    }, { closed: inspector === 'closed', collapsed });
    const releaseMain = await holdLaunch(page, undefined, true);
    const textBox = (selector: string) => page.locator(selector).evaluate(el => {
      const rect = el.getBoundingClientRect(), style = getComputedStyle(el);
      return { size: parseFloat(style.fontSize), x: rect.x + parseFloat(style.paddingLeft), y: rect.y + parseFloat(style.paddingTop), width: rect.width - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight) };
    });
    // Only index.html is up: the static field has the keyboard and echoes.
    const early = page.locator('#boot-prompt');
    await expect(early).toBeFocused();
    await page.keyboard.type('qz17');
    const painted = await textBox('#boot-prompt');
    releaseMain();
    // main.ts is up and boot is reading: the field waits in the composer area, keyboard kept.
    await page.waitForFunction(() => typeof (window as LaunchWindow).__releaseBootstrap === 'function');
    await expect(page.locator('#composer-area #boot-prompt')).toBeFocused();
    await page.keyboard.type('qz27');
    const parked = await textBox('#composer-area #boot-prompt');
    await page.evaluate(() => (window as LaunchWindow).__releaseBootstrap!());
    // The New task reopens and its composer adopts the field, with everything typed so far.
    await expect(page.locator('.new-task-welcome')).toBeVisible();
    const prompt = page.locator('#prompt');
    await expect(prompt).toBeFocused();
    await page.keyboard.type('qz37');
    await expect(prompt).toHaveValue('qz17qz27qz37');
    await expect(page.locator('#boot-prompt, #boot-composer')).toHaveCount(0);
    await expect(page.locator('.workspace')).toHaveClass(inspector === 'closed' ? /\binspector-closed\b/ : /^(?!.*\binspector-closed\b)/);
    // Settled: the adopted composer, after the inspector has had its frames.
    await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
    const adopted = await textBox('#prompt');
    if (collapsed) expect(adopted.size).toBeCloseTo(25.6, 1);
    for (const [stage, box] of [['first paint', painted], ['parked', parked]] as const) {
      expect(box.size, `${stage} text size`).toBeCloseTo(adopted.size, 1);
      expect(Math.abs(box.x - adopted.x), `${stage} x ${box.x} vs adopted ${adopted.x}`).toBeLessThanOrEqual(2);
      expect(Math.abs(box.y - adopted.y), `${stage} y ${box.y} vs adopted ${adopted.y}`).toBeLessThanOrEqual(2);
      expect(Math.abs(box.width - adopted.width), `${stage} width ${box.width} vs adopted ${adopted.width}`).toBeLessThanOrEqual(2);
    }
    // No frame in between drew the line anywhere else, or with the inspector column the other way.
    const boxes = await page.evaluate(() => (window as LineWindow).__lineBoxes!);
    expect(boxes.length).toBeGreaterThan(0);
    expect(boxes.some(box => box.entered)).toBe(true);
    for (const box of boxes.filter(box => (inspector === 'open' && !collapsed) || box.entered)) {
      expect(Math.abs(box.x - adopted.x), `a frame drew the text line at x ${box.x}, adopted ${adopted.x}`).toBeLessThanOrEqual(2);
      expect(Math.abs(box.y - adopted.y), `a frame drew the text line at y ${box.y}, adopted ${adopted.y}`).toBeLessThanOrEqual(2);
      expect(box.closed, 'the inspector column never changes during launch').toBe(inspector === 'closed');
    }
  });
}

/* Resized columns (src/sidebar-resize.ts's saved pandacode.sidebarWidth / pandacode.inspectorWidth) move the launch
 * field too: entry.ts places it between the saved, clamped columns before main.ts loads, so the text does not jump
 * sideways when the app takes over. */
test('a launch with saved column widths keeps the launch text where the adopted composer draws it', async ({ page }) => {
  await page.addInitScript(() => {
    localStorage.setItem('pandacode.sidebarWidth', '320');
    localStorage.setItem('pandacode.inspectorWidth', '410');
  });
  const releaseMain = await holdLaunch(page, undefined, true);
  const textBox = (selector: string) => page.locator(selector).evaluate(el => {
    const rect = el.getBoundingClientRect(), style = getComputedStyle(el);
    return { x: rect.x + parseFloat(style.paddingLeft), y: rect.y + parseFloat(style.paddingTop), width: rect.width - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight) };
  });
  const early = page.locator('#boot-prompt');
  await expect(early).toBeFocused();
  await page.waitForFunction(() => Boolean((window as Window & { __bootMarks?: unknown }).__bootMarks));
  await page.keyboard.type('qz87');
  await expect(page.locator('#boot-composer')).toHaveCSS('left', '320px');
  await expect(page.locator('#boot-composer')).toHaveCSS('right', '410px');
  const painted = await textBox('#boot-prompt');
  releaseMain();
  await page.waitForFunction(() => typeof (window as LaunchWindow).__releaseBootstrap === 'function');
  await expect(page.locator('#composer-area #boot-prompt')).toBeFocused();
  const parked = await textBox('#composer-area #boot-prompt');
  await page.evaluate(() => (window as LaunchWindow).__releaseBootstrap!());
  await expect(page.locator('.new-task-welcome')).toBeVisible();
  const prompt = page.locator('#prompt');
  await expect(prompt).toHaveValue('qz87');
  await expect(page.locator('.workspace')).toHaveCSS('--sidebar-width', '320px');
  await expect(page.locator('.workspace')).toHaveCSS('--inspector-width', '410px');
  await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
  const adopted = await textBox('#prompt');
  for (const [stage, box] of [['first paint', painted], ['parked', parked]] as const) {
    expect(Math.abs(box.x - adopted.x), `${stage} x ${box.x} vs adopted ${adopted.x}`).toBeLessThanOrEqual(2);
    expect(Math.abs(box.y - adopted.y), `${stage} y ${box.y} vs adopted ${adopted.y}`).toBeLessThanOrEqual(2);
    expect(Math.abs(box.width - adopted.width), `${stage} width ${box.width} vs adopted ${adopted.width}`).toBeLessThanOrEqual(2);
  }
});

/* The launch field carries the composer prompt's type from the first paint (index.html spells out --sans, the prose size
 * and its 1.6 leading, since no token has loaded), so its text never swaps font or size when the app's CSS arrives. */
test('the launch field paints in the composer prompt\'s font, size and leading', async ({ page }) => {
  const releaseMain = await holdLaunch(page);
  // Sizes to a hundredth of a pixel: the prose token is 1.1429rem of 14px.
  const type = (selector: string) => page.locator(selector).evaluate(el => {
    const style = getComputedStyle(el), px = (value: string) => Math.round(parseFloat(value) * 100) / 100;
    return { family: style.fontFamily, size: px(style.fontSize), leading: px(style.lineHeight), weight: style.fontWeight };
  });
  await expect(page.locator('#boot-prompt')).toBeFocused();
  const painted = await type('#boot-prompt');
  expect(painted.leading, 'leading 1.6 before any token loads').toBeCloseTo(painted.size * 1.6, 1);
  releaseMain();
  await page.waitForFunction(() => typeof (window as LaunchWindow).__releaseBootstrap === 'function');
  const parked = await type('#composer-area #boot-prompt');
  await page.evaluate(() => (window as LaunchWindow).__releaseBootstrap!());
  await expect(page.locator('#prompt')).toHaveAttribute('data-session-id', 'session-1');
  const adopted = await type('#prompt');
  expect(painted, 'first paint matches the adopted prompt').toEqual(adopted);
  expect(parked, 'parked matches the adopted prompt').toEqual(adopted);
});

/* Enter in the launch field (src/boot-prompt.ts) queues its text: the field holds it, read-only, and the composer that
 * adopts it sends it as its own Enter would when boot reopens a fresh New task. Shift+Enter still breaks the line. */
test('Enter typed during launch queues the message and the adopted New task composer sends it', async ({ page }) => {
  const releaseMain = await holdLaunch(page, undefined, true);
  releaseMain();
  await page.waitForFunction(() => typeof (window as LaunchWindow).__releaseBootstrap === 'function');
  const field = page.locator('#composer-area #boot-prompt');
  await expect(field).toBeFocused();
  await page.keyboard.type('qz47');
  await page.keyboard.press('Shift+Enter');
  await page.keyboard.type('line two');
  await page.keyboard.press('Enter');
  await expect(field, 'Enter breaks no line: it queues').toHaveValue('qz47\nline two');
  await expect(field).toHaveJSProperty('readOnly', true);
  await page.keyboard.type('late');
  await expect(field, 'a queued message holds still').toHaveValue('qz47\nline two');
  await page.evaluate(() => (window as LaunchWindow).__releaseBootstrap!());
  // The adopted composer sends it: the thread shows it and the prompt is empty and editable again.
  await expect(page.locator('#transcript')).toContainText('line two', { timeout: 10_000 });
  const prompt = page.locator('#prompt');
  await expect(prompt).toHaveValue('');
  await expect(prompt).toHaveJSProperty('readOnly', false);
  await expect(prompt).not.toHaveAttribute('aria-busy');
  await expect(page.locator('#boot-prompt, #boot-composer')).toHaveCount(0);
});

/* Before main.ts loads (only index.html and src/entry.ts are up) Enter already queues: entry.ts's handler holds the
 * field, boot-prompt.ts takes that queued state over, and the adopted composer sends it once. */
test('Enter typed before main.ts loads queues the message instead of breaking the line', async ({ page }) => {
  const releaseMain = await holdLaunch(page, undefined, true);
  const early = page.locator('#boot-prompt');
  await expect(early).toBeFocused();
  await page.keyboard.type('qz67');
  await page.keyboard.press('Shift+Enter');
  await page.keyboard.type('early two');
  await page.keyboard.press('Enter');
  await expect(early, 'Enter breaks no line: it queues').toHaveValue('qz67\nearly two');
  await expect(early).toHaveJSProperty('readOnly', true);
  await expect(early).toHaveAttribute('aria-busy', 'true');
  await page.keyboard.type('late');
  await expect(early, 'a queued message holds still').toHaveValue('qz67\nearly two');
  releaseMain();
  await page.waitForFunction(() => typeof (window as LaunchWindow).__releaseBootstrap === 'function');
  await expect(page.locator('#composer-area #boot-prompt')).toHaveValue('qz67\nearly two');
  await page.evaluate(() => (window as LaunchWindow).__releaseBootstrap!());
  await expect(page.locator('#transcript')).toContainText('early two', { timeout: 10_000 });
  const prompt = page.locator('#prompt');
  await expect(prompt).toHaveValue('');
  await expect(prompt).toHaveJSProperty('readOnly', false);
  await expect(prompt).not.toHaveAttribute('aria-busy');
  await expect(prompt).not.toHaveAttribute('data-send-queued');
  const transcript = await page.locator('#transcript').innerText();
  expect(transcript.split('qz67').length - 1, 'sent once').toBe(1);
  await expect(page.locator('#boot-prompt, #boot-composer')).toHaveCount(0);
});

/* A queued launch Enter never sends into a thread the reader did not choose: boot restoring an older thread (with or
 * without a saved draft) keeps the launch text as its draft, after the saved one, unsent and editable. */
for (const saved of [undefined, 'kept draft']) {
  test(`Enter queued during a launch that restores an older thread keeps the text as its draft (saved draft: ${saved ?? 'none'})`, async ({ page }) => {
    const releaseMain = await holdLaunch(page, saved);
    const early = page.locator('#boot-prompt');
    await expect(early).toBeFocused();
    await page.keyboard.type('qz77 not for this thread');
    await page.keyboard.press('Enter');
    await expect(early).toHaveJSProperty('readOnly', true);
    releaseMain();
    await page.waitForFunction(() => typeof (window as LaunchWindow).__releaseBootstrap === 'function');
    await page.evaluate(() => (window as LaunchWindow).__releaseBootstrap!());
    const prompt = page.locator('#prompt');
    await expect(prompt).toHaveAttribute('data-session-id', 'session-1');
    const expected = saved ? `${saved}\nqz77 not for this thread` : 'qz77 not for this thread';
    await expect(prompt).toHaveValue(expected);
    await expect(prompt).toHaveJSProperty('readOnly', false);
    await expect(prompt).not.toHaveAttribute('aria-busy');
    await expect(prompt).not.toHaveAttribute('data-send-queued');
    await expect(prompt).toBeFocused();
    // Past boot and the prompt enabling: still unsent, and kept as the thread's draft.
    await page.waitForTimeout(500);
    await expect(page.locator('#transcript')).not.toContainText('qz77');
    await expect(prompt).toHaveValue(expected);
    await expect.poll(() => page.evaluate(() => JSON.parse(localStorage.getItem('pandacode.draft:session-1') ?? 'null')?.text)).toBe(expected);
    await expect(page.locator('#boot-prompt, #boot-composer')).toHaveCount(0);
  });
}

for (const beforeMain of [true, false]) {
  test(`early Enter queued during launch keeps text editable when reopening a named unstarted task (before main: ${beforeMain})`, async ({ page }) => {
    // session-2 is the named board task “Refine the navigation”, with no prompt or reply and no draft flag.
    const releaseMain = await holdLaunch(page, undefined, false, false, 'session-2');
    if (!beforeMain) {
      releaseMain();
      await page.waitForFunction(() => typeof (window as LaunchWindow).__releaseBootstrap === 'function');
    }
    const early = page.locator('#boot-prompt');
    await expect(early).toBeFocused();
    await page.keyboard.type('Keep this as my editable draft');
    await page.keyboard.press('Enter');
    await expect(early).toHaveJSProperty('readOnly', true);
    if (beforeMain) releaseMain();
    await page.waitForFunction(() => typeof (window as LaunchWindow).__releaseBootstrap === 'function');
    await page.evaluate(() => (window as LaunchWindow).__releaseBootstrap!());
    const prompt = page.locator('#prompt');
    await expect(prompt).toHaveAttribute('data-session-id', 'session-2');
    await expect(prompt).toBeEnabled();
    await expect(prompt).toHaveValue('Keep this as my editable draft');
    await expect(prompt).toHaveJSProperty('readOnly', false);
    await expect(prompt).not.toHaveAttribute('aria-busy');
    await expect(prompt).not.toHaveAttribute('data-send-queued');
    await expect(prompt).toBeFocused();
    // Boot has settled and the queued-send microtask has run; editing must still work.
    await page.keyboard.type('!');
    await expect(prompt).toHaveValue('Keep this as my editable draft!');
    await expect(page.locator('#transcript .user-message')).toHaveCount(0);
    await expect.poll(() => page.evaluate(() => JSON.parse(localStorage.getItem('pandacode.draft:session-2') ?? 'null')?.text))
      .toBe('Keep this as my editable draft!');
  });
}

/* A boot that draws no composer (no task to open) drops the launch field but not its text: the next composer drawn takes
 * it as its draft. */
test('text typed during a launch that draws no composer becomes the next composer\'s draft', async ({ page }) => {
  const releaseMain = await holdLaunch(page, undefined, false, true);
  await expect(page.locator('#boot-prompt')).toBeFocused();
  await page.keyboard.type('qz57 kept');
  releaseMain();
  await page.waitForFunction(() => typeof (window as LaunchWindow).__releaseBootstrap === 'function');
  await page.evaluate(() => (window as LaunchWindow).__releaseBootstrap!());
  await expect(page.locator('#boot-prompt, #boot-composer')).toHaveCount(0);
  await expect(page.locator('#prompt')).toHaveCount(0);
  await page.keyboard.press('ControlOrMeta+n');
  const prompt = page.locator('#prompt');
  await expect(prompt).toHaveValue('qz57 kept');
  await expect(prompt).toHaveAttribute('data-session-id', /^(?!pending-draft:).+/);
  await expect(page.locator('button[data-action="new-task"]:visible').first()).not.toHaveAttribute('aria-busy', 'true');
  // Handed over once: the composer drawn after it starts empty.
  await page.keyboard.press('ControlOrMeta+n');
  await expect(prompt).toHaveValue('');
});

test('adopted queued-Enter prompt stays locked until booted settles and checks current data-session-id', async ({ page }) => {
  await page.route('**/boot-prompt-test', route => route.fulfill({
    contentType: 'text/html',
    body: '<div id="composer-area"></div><div id="boot-composer"><div class="composer"><textarea id="boot-prompt"></textarea></div></div>',
  }));
  await page.goto('/boot-prompt-test');
  const result = await page.evaluate(async () => {
    const { createBootPrompt } = await import('/src/boot-prompt.ts');
    const area = document.querySelector<HTMLElement>('#composer-area')!;
    const runScenario = async (realSessionFresh: boolean) => {
      area.innerHTML = '';
      document.getElementById('boot-composer')?.remove();
      const bootWrap = document.createElement('div');
      bootWrap.id = 'boot-composer';
      bootWrap.innerHTML = '<div class="composer"><textarea id="boot-prompt"></textarea></div>';
      document.body.append(bootWrap);
      const bootEl = bootWrap.querySelector<HTMLTextAreaElement>('#boot-prompt')!;

      let releaseBoot!: () => void;
      const booted = new Promise<void>(resolve => { releaseBoot = resolve; });
      const freshCalls: string[] = [];
      let submitted = 0;
      const bootPrompt = createBootPrompt({
        composerArea: () => area,
        redraw() {},
        prompt: () => document.querySelector<HTMLTextAreaElement>('#prompt'),
        saveDraft() {},
        pending: () => undefined,
        submit: () => { submitted++; },
        fresh: id => {
          freshCalls.push(id);
          if (id === '__pending_draft_1') return true;
          return id === 'session-real' && realSessionFresh;
        },
        booted: () => booted,
      });

      bootEl.value = 'queued launch text';
      bootEl.focus();
      bootEl.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }));

      const caret = bootPrompt.readCaret();
      area.innerHTML = '<form id="composer"><textarea id="prompt" data-session-id="__pending_draft_1"></textarea></form>';
      bootPrompt.adopt(caret, '__pending_draft_1', '');
      const adopted = document.querySelector<HTMLTextAreaElement>('#prompt')!;
      const lockedWhileBooting = {
        sameElement: adopted === bootEl,
        readOnly: adopted.readOnly,
        ariaBusy: adopted.getAttribute('aria-busy'),
      };

      // Placeholder binds to the real session id before boot settles.
      adopted.dataset.sessionId = 'session-real';
      releaseBoot();
      await booted;
      await new Promise<void>(resolve => queueMicrotask(() => queueMicrotask(resolve)));
      return {
        lockedWhileBooting,
        afterBoot: {
          readOnly: adopted.readOnly,
          ariaBusy: adopted.getAttribute('aria-busy'),
          submitted,
          freshCalls,
        },
      };
    };

    const skipped = await runScenario(false);
    const sent = await runScenario(true);
    return { skipped, sent };
  });

  expect(result.skipped.lockedWhileBooting).toEqual({ sameElement: true, readOnly: true, ariaBusy: 'true' });
  expect(result.skipped.afterBoot).toEqual({
    readOnly: false,
    ariaBusy: null,
    submitted: 0,
    freshCalls: ['__pending_draft_1', 'session-real'],
  });
  expect(result.sent.lockedWhileBooting).toEqual({ sameElement: true, readOnly: true, ariaBusy: 'true' });
  expect(result.sent.afterBoot).toEqual({
    readOnly: false,
    ariaBusy: null,
    submitted: 1,
    freshCalls: ['__pending_draft_1', 'session-real'],
  });
});
