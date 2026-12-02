import { expect, type Locator, type Page } from '@playwright/test';
import {
  BOAT_KEY, continueTo, walkTo, card, cardDiscard, configureRemote, connectSeed, connectThenRetarget, dialog, emitPresence, errorFor, expectSingleDiscardQuestion, fill, gateSaves, guideStep, hero, holdSaves, launchQuestion, mockPandaOs, panel, pickLaunch, settle,
  openPandaOs, signInFromHero, stageTitle, start, watchLive, wizard,
} from './pandaos-test-helpers';
const LONG_FAILURE = 'The target store refused this change. '.repeat(47) + 'End of failure.';
const wizardControls = (page: Page) => rects(page, '.pandaos-wizard-footer, .pandaos-stage :is(button, input, select, summary):not([inert] *)', '.pandaos-wizard');
async function expectInFlowError(page: Page, before: Rect[], text: string) {
  const error = wizard(page).locator('.pandaos-wizard-footer + .pandaos-wizard-error');
  await expect(error.getByRole('alert')).toHaveText(text);
  const [region] = await rects(page, '.pandaos-wizard-error', '.pandaos-wizard');
  const after = (await wizardControls(page)).filter(box => !box.key.endsWith(':dismiss-wizard-error'));
  expectNoShift(before, after, 'wizard footer and controls above the error', 0);
  expect(region.y, 'error clears the footer, prompt disclosure and buttons').toBeGreaterThanOrEqual(Math.max(...before.map(box => box.y + box.h)));
  return error;
}
export async function expectLongConfigureError(page: Page) {
  await mockPandaOs(page, 'pandaos_save_target', 'throw new Error(' + JSON.stringify(LONG_FAILURE) + ');');
  await start(page, { width: 540, height: 900, scale: 1.6 });
  await walkTo(page, 'connect', 'Configure');
  const save = wizard(page).getByRole('button', { name: 'Save configuration' });
  await save.scrollIntoViewIfNeeded();
  const before = await wizardControls(page);
  await save.click();
  const error = await expectInFlowError(page, before, 'Couldn’t save: ' + LONG_FAILURE);
  expect(await expectFullText(error.getByRole('alert'), 'Couldn’t save: ' + LONG_FAILURE, 'Configure save error')).toBeGreaterThan(2);
  await expect(error).toHaveCSS('overflow-y', 'auto');
  await tabTo(page, save, error);
  await expect.poll(() => error.evaluate(el => el.scrollHeight - el.clientHeight)).toBeGreaterThan(0);
  await error.press('End');
  await expect.poll(() => error.evaluate(el => Math.abs(el.scrollHeight - el.clientHeight - el.scrollTop))).toBeLessThanOrEqual(1);
  await error.getByRole('button', { name: 'Dismiss' }).click();
  await expect(error).toHaveCount(0);
  await expect(save).toBeFocused();
}
export async function expectLaunchSizeStability(page: Page) {
  await holdSaves(page);
  await mockPandaOs(page, 'chat_create', 'throw new Error(' + JSON.stringify(LONG_FAILURE) + ');', 'preview');
  await start(page, { width: 540, height: 900, scale: 1.6 });
  await walkTo(page, 'connect', 'Launch agent');
  const footer = wizard(page).locator('.pandaos-launch-footer'), launch = footer.locator('[data-action="launch"]');
  const review = footer.locator('.pandaos-launch-main [data-action="review-in-chat"]');
  await pickLaunch(page, 'claude', 'auto');
  await launch.scrollIntoViewIfNeeded();
  const idle = await wizardControls(page), release = await gateSaves(page);
  await launch.click();
  const confirmReview = footer.getByRole('group', { name: launchQuestion('Claude Code', 'connect') }).getByRole('button', { name: 'Review in chat' });
  const focusLog = await recordFocus(page);
  await confirmReview.press('Enter');
  await expect(review).toHaveAttribute('aria-busy', 'true');
  await expect(launch).toHaveAccessibleName('Starting…');
  expectNoShift(idle, await wizardControls(page), 'busy Launch footer and controls', 0);
  await release('Review save rejected.');
  const rejected = await expectInFlowError(page, idle, 'Couldn’t save: Review save rejected.');
  await expect(review).toBeFocused();
  expect(await focusLog()).not.toContain('BODY');
  await rejected.getByRole('button', { name: 'Dismiss' }).click();
  await pickLaunch(page, 'claude', 'ask');
  const ready = await wizardControls(page);
  await launch.press('Enter');
  const error = await expectInFlowError(page, ready, 'Couldn’t start the agent: ' + LONG_FAILURE);
  await error.getByRole('button', { name: 'Dismiss' }).click();
  await expect(error).toHaveCount(0);
  expectNoShift(ready, await wizardControls(page), 'dismissed Launch error', 0);
}
export async function expect320Reflow(page: Page) {
  await start(page, { width: 320, height: 800 });
  await configureRemote(page, 'Launch agent');
  await expect(wizard(page).locator('.pandaos-step-badge')).toBeVisible();
  const rail = await wizard(page).locator('.pandaos-step').evaluateAll(buttons => buttons.map(button => {
    const box = button.getBoundingClientRect(), row = button.parentElement!.getBoundingClientRect(), range = document.createRange();
    const parts = [...button.querySelectorAll('.pandaos-step-label, .pandaos-step-badge')].flatMap(part => {
      range.selectNodeContents(part);
      return [part.getBoundingClientRect(), ...range.getClientRects()];
    });
    return Math.max(0, row.left - box.left, box.right - row.right, ...parts.map(part =>
      Math.max(box.left - part.left, part.right - box.right, box.top - part.top, part.bottom - box.bottom)));
  }));
  await expectNoOverflow(page);
  expect(rail).toEqual([0, 0, 0, 0]);
}
export const footerLayout = (page: Page) => rects(page, '.pandaos-wizard .pandaos-summary, .pandaos-wizard .pandaos-prompt, .pandaos-launch-footer, .pandaos-launch-footer > *', '.pandaos-wizard');
export async function expectPrimaryAction(page: Page, name: string) {
  const primary = page.locator('.pandaos .primary-button:visible');
  await expect(primary).toHaveCount(1);
  await expect(primary).toHaveAccessibleName(name);
  await expect(hero(page).locator('.pandaos-hero-cta [data-focus-key="new-wizard"]')).toHaveClass(/\bsecondary-button\b/);
}
export async function expectUnclipped(node: Locator) {
  await expect(node).toBeVisible();
  await expect(node).toBeInViewport({ ratio: 1 });
  expect(await node.evaluate(el => {
    const text = document.createRange();
    text.selectNodeContents(el);
    return [...text.getClientRects()].filter(rect => rect.width > 0).every(rect => {
      const hit = document.elementFromPoint(rect.x + rect.width / 2, rect.y + rect.height / 2);
      return el.contains(hit);
    });
  })).toBe(true);
}
export type Rect = { key: string; x: number; y: number; w: number; h: number };
/** `origin` (a selector) measures from that element's corner instead, so a scroll of the pane is not a shift. */
export const rects = (page: Page, selector: string, origin?: string): Promise<Rect[]> => page.locator(selector).evaluateAll((nodes, origin) => {
  const zero = origin ? document.querySelector(origin)!.getBoundingClientRect() : { x: 0, y: 0 };
  return nodes.map((node, index) => {
    const el = node as HTMLElement, box = el.getBoundingClientRect();
    return { key: `${index}:${el.tagName}:${el.id || el.dataset.focusKey || el.dataset.action || el.dataset.cli || el.getAttribute('for') || ''}`,
      x: box.x - zero.x, y: box.y - zero.y, w: box.width, h: box.height };
  });
}, origin);
export function expectNoShift(before: Rect[], after: Rect[], label: string, tolerance = 1, soft = false) {
  const check = soft ? expect.soft : expect, sides = ['x', 'y', 'w', 'h'] as const;
  check(after.map(row => row.key), `${label}: same elements`).toEqual(before.map(row => row.key));
  const moved = before.flatMap((was, index) => {
    const now = after[index];
    if (!now) return [];
    const drift = Math.max(...sides.map(side => Math.abs(now[side] - was[side])));
    return drift > tolerance ? [{ drift, text: `${was.key} ${sides.filter(side => now[side] !== was[side]).map(side => `${side} ${was[side].toFixed(2)}→${now[side].toFixed(2)}`).join(' ')}` }] : [];
  });
  check(Math.max(0, ...moved.map(row => row.drift)), `${label}: ${moved.length} moved: ${moved.map(row => row.text).join('; ')}`).toBeLessThanOrEqual(tolerance);
}
export async function expectNoOverflow(page: Page) {
  for (const selector of ['html', '.settings-content', '.pandaos', '.pandaos-hero', '.pandaos-wizard']) {
    const sizes = await page.locator(selector).first().evaluate(node => ({ scroll: node.scrollWidth, client: node.clientWidth }));
    expect(Math.max(0, sizes.scroll - sizes.client), selector + ' horizontal overflow in px').toBe(0);
  }
}
export async function expectSettingsNav(page: Page, stacked: boolean) {
  const nav = dialog(page).getByRole('navigation', { name: 'Settings sections' });
  const [sidebar, content] = await Promise.all([nav.boundingBox(), dialog(page).locator('.settings-content').boundingBox()]);
  if (stacked) {
    expect(content!.y).toBeGreaterThanOrEqual(sidebar!.y + sidebar!.height);
    expect(content!.x).toBe(sidebar!.x);
  } else {
    expect(content!.x).toBeGreaterThanOrEqual(sidebar!.x + sidebar!.width);
    expect(content!.y).toBeLessThan(sidebar!.y + sidebar!.height);
  }
  if (stacked) for (const label of ['Recommended', 'Connections']) {
    await expectFullText(nav.getByRole('tab', { name: label, exact: true }).locator('span'), label, `Settings nav: ${label}`);
  }
  for (const selector of ['html', '.settings-page-root', '.settings-nav', '.settings-nav-list']) {
    const overflow = await page.locator(selector).evaluate(el => Math.max(0, el.scrollWidth - el.clientWidth));
    expect(overflow, `${selector} horizontal overflow in px`).toBe(0);
  }
}
export async function expectBoatConfirmLayout(page: Page) {
  await start(page, { width: 1440, height: 900 });
  const suffix = '.international-infrastructure-services.production-network.example.com';
  const previous = `primary-${'w'.repeat(45)}${suffix}`, next = `replacement-${'m'.repeat(45)}${suffix}`;
  await connectThenRetarget(page, `https://${next}/api/v1`, previous);
  const setup = wizard(page);
  const actions = () => rects(page, '.pandaos-wizard .pandaos-actions :is([data-action="back"], [data-action="next"])', '.pandaos-wizard');
  const beforeReplace = await actions();
  await setup.getByRole('button', { name: 'Connect boat server' }).click();
  const replace = setup.locator('#pandaos-boat-replace-question');
  const question = `Replace connection to ${previous} with ${next}?`;
  expect(await expectFullText(replace, question, 'Replace question')).toBeGreaterThan(1);
  expect(await replace.evaluate(el => Number(getComputedStyle(el).fontWeight))).toBeGreaterThanOrEqual(500);
  expectNoShift(beforeReplace, await actions(), 'Replace Back and Continue', 0);
  await setup.getByRole('button', { name: 'Replace connection' }).click();
  await expect(setup.getByText('boat is connected')).toBeVisible();
  const beforeDisconnect = await actions();
  await setup.locator('[data-action="boat-disconnect"]').click();
  const disconnect = setup.getByRole('group', { name: 'Disconnect boat for all tasks?' }).locator('#pandaos-boat-disconnect-question');
  await expect(disconnect).toBeVisible();
  expect(await disconnect.evaluate(el => Number(getComputedStyle(el).fontWeight))).toBeGreaterThanOrEqual(500);
  expectNoShift(beforeDisconnect, await actions(), 'Disconnect Back and Continue', 0);
}
/** Composites the selected color against the painted card background for WCAG contrast. */
export function contrastAgainstCard(page: Page, selector: string, pick: 'border' | 'shadow' | 'background' | 'text') {
  return page.locator(selector).first().evaluate((el, pick) => {
    const ctx = document.createElement('canvas').getContext('2d', { willReadFrequently: true })!;
    const rgba = (color: string): number[] => {
      const alpha = (text?: string) => text === undefined ? 1 : text.endsWith('%') ? parseFloat(text) / 100 : Number(text);
      const srgb = color.match(/^color\(srgb ([-\d.e]+) ([-\d.e]+) ([-\d.e]+)(?: \/ ([\d.]+%?))?\)$/);
      if (srgb) return [...srgb.slice(1, 4).map(v => Math.round(Math.min(1, Math.max(0, Number(v))) * 255)), alpha(srgb[4])];
      const rgb = color.match(/^rgba?\(([\d.]+),? ([\d.]+),? ([\d.]+)(?:[,/] ?([\d.]+%?))?\)$/);
      if (rgb) return [...rgb.slice(1, 4).map(Number), alpha(rgb[4])];
      if (color === 'transparent') return [0, 0, 0, 0];
      ctx.clearRect(0, 0, 1, 1); ctx.fillStyle = '#010203'; ctx.fillStyle = color;
      if (ctx.fillStyle === '#010203') throw new Error(`unparsed colour ${color}`);
      ctx.fillRect(0, 0, 1, 1);
      const [r, g, b, a] = ctx.getImageData(0, 0, 1, 1).data;
      return [r, g, b, a / 255];
    };
    const over = (top: number[], under: number[]) => [0, 1, 2].map(i => top[i] * top[3] + under[i] * (1 - top[3])).concat(1);
    /** Every background from `node` up to the first opaque one, composited down. */
    const backdrop = (node: Element | null): number[] => {
      const layers: number[][] = [];
      for (let at = node; at; at = at.parentElement) {
        const layer = rgba(getComputedStyle(at).backgroundColor);
        if (layer[3] > 0) layers.push(layer);
        if (layer[3] >= 1) break;
      }
      const base = layers.at(-1)?.[3] === 1 ? layers.pop()! : [255, 255, 255, 1];
      return layers.reverse().reduce((under, top) => over(top, under), base);
    };
    const luminance = (c: number[]) => {
      const [r, g, b] = c.slice(0, 3).map(v => { const s = v / 255; return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4; });
      return 0.2126 * r + 0.7152 * g + 0.0722 * b;
    };
    const style = getComputedStyle(el);
    const raw = pick === 'border' ? style.borderTopColor : pick === 'background' ? style.backgroundColor : pick === 'text' ? style.color
      : style.boxShadow.match(/(?:rgba?|color|oklab|oklch|lab|lch)\([^)]*\)/)?.[0] ?? style.boxShadow;
    // Text sits on its own background (a hovered button's fill included); edges and fills on their parent's.
    const behind = backdrop(pick === 'text' ? el : el.parentElement), fore = over(rgba(raw), behind);
    const [a, b] = [luminance(fore), luminance(behind)].sort((x, y) => y - x);
    return { ratio: (a + 0.05) / (b + 0.05), color: raw, luminance: luminance(fore), rgb: fore.slice(0, 3) };
  }, pick);
}
/** A device name at NAME_MAX (60 characters), the longest a card, question or note must lay out without moving. */
export const LONG_NAME = 'workbench-with-a-really-long-device-name-for-layout-tests-01';
export const R9_VIEWPORTS = [{ width: 1440, height: 940, scale: 1 }, { width: 900, height: 800, scale: 1.25 }, { width: 540, height: 900, scale: 1.6 }];
export const R9_LAYOUT = '.pandaos-hero, .pandaos-target, .pandaos-card-footer, .pandaos-wizard, .pandaos-wizard .pandaos-actions, '
  + '.pandaos-launch-footer, .pandaos-boat-form';
export const r9Layout = (page: Page) => rects(page, R9_LAYOUT, '.pandaos');
/** Only the designated box grows, and the boxes below it move down by that growth. */
export function expectGrowOnly(before: Rect[], after: Rect[], grower: number, label: string) {
  const was = before[grower], now = after[grower], grow = now.h - was.h;
  expect.soft(after.map(row => row.key), `${label}: same elements`).toEqual(before.map(row => row.key));
  expect.soft(grow, `${label}: ${was.key} only grows`).toBeGreaterThanOrEqual(-1);
  const off = before.flatMap((box, index) => {
    const at = after[index], below = box.y >= was.y + was.h - 1, dy = index === grower ? 0 : below ? grow : 0;
    const drift = Math.max(Math.abs(at.y - box.y - dy), Math.abs(at.x - box.x), index === grower ? 0 : Math.abs(at.h - box.h));
    return drift > 1 ? [`${box.key} y ${box.y.toFixed(1)}→${at.y.toFixed(1)} (want +${dy.toFixed(1)})`] : [];
  });
  expect.soft(off, `${label}: grew ${grow.toFixed(1)}px in flow`).toEqual([]);
}
/** Open and close an inline question while checking each box for movement in the pane. */
export async function expectSteady(page: Page, label: string, trigger: Locator, question: Locator,
  { answer = 'Cancel', whileOpen, grows }: { answer?: string; whileOpen?: () => Promise<unknown>; grows?: Locator } = {}) {
  const before = await r9Layout(page);
  const grower = grows ? await grows.evaluate((node, selector) => [...document.querySelectorAll(selector)].indexOf(node), R9_LAYOUT) : -1;
  await trigger.click();
  await expect(question).toBeVisible();
  await whileOpen?.();
  if (grower >= 0) expectGrowOnly(before, await r9Layout(page), grower, `${label} open`);
  else expectNoShift(before, await r9Layout(page), `${label} open`, 1, true);
  await question.getByRole('button', { name: answer, exact: true }).click();
  await expect(question).toBeHidden();
  expectNoShift(before, await r9Layout(page), `${label} closed`, 1, true);
}
export async function r9ShiftTour(page: Page) {
  const long = card(page, 'long-1'), connect = wizard(page).getByRole('button', { name: 'Connect boat server' });
  await connectThenRetarget(page, 'https://api.myboat.example.com/api/v1');
  const replace = wizard(page).getByRole('group', { name: 'Replace connection to boat.dev with api.myboat.example.com?' });
  await expectSteady(page, 'boat Replace', connect, replace);
  await wizard(page).locator('#pandaos-boat-key').fill(BOAT_KEY);
  await connect.click();
  await replace.getByRole('button', { name: 'Replace connection' }).click();
  await expect(wizard(page).getByText('boat is connected')).toBeVisible();
  await expectSteady(page, 'boat Disconnect', wizard(page).locator('[data-action="boat-disconnect"]'), wizard(page).getByRole('group', { name: 'Disconnect boat for all tasks?' }));
  await expectSteady(page, 'Remove (60 chars)', long.getByRole('button', { name: `Remove ${LONG_NAME}`, exact: true }), long.getByRole('group', { name: `Remove ${LONG_NAME}?` }));
  const launchLong = long.getByRole('button', { name: `Launch agent: ${LONG_NAME}` }), discard = cardDiscard(long, 'launch', LONG_NAME);
  // Two 60-character names may wrap past the card's details on a narrow pane: the card grows in flow, never overlaps.
  const grows = (page.viewportSize()?.width ?? 1440) < 900 ? long : undefined;
  await expectSteady(page, 'card Discard (60 chars)', launchLong, discard, { answer: 'Keep editing', grows, whileOpen: async () => {
    await expectSingleDiscardQuestion(long);
    await expect(discard.getByRole('button', { name: 'Discard & launch' })).toBeVisible();
  } });
  await expectSteady(page, 'hero Discard', hero(page).getByRole('button', { name: 'New setup wizard' }),
    hero(page).getByRole('group', { name: /^Discard unsaved changes to .+ and start a new setup\?$/ }), { answer: 'Keep editing' });
  await launchLong.click();
  await discard.getByRole('button', { name: 'Discard & launch' }).click();
  await expect(stageTitle(page)).toHaveText('Launch agent');
  await wizard(page).locator('[data-launch-mode="full"]').click();
  await expectSteady(page, 'Launch confirm', wizard(page).getByRole('button', { name: 'Launch setup agent' }),
    wizard(page).getByRole('group', { name: launchQuestion('Claude Code', 'full'), exact: true }));
  await wizard(page).locator('.pandaos-step[data-step="1"]').click();
  await expect(stageTitle(page)).toHaveText('Configure');
  await fill(page, '#pandaos-device', 'box 1');
  const footer = () => rects(page, '.pandaos-wizard-footer, .pandaos-wizard-footer button', '.pandaos-wizard');
  const before = await footer();
  await wizard(page).locator('.pandaos-actions [data-action="next"]').click();
  await expect(wizard(page).locator('.pandaos-wizard-footer + .pandaos-wizard-error').getByRole('alert')).toHaveText('Fix the highlighted fields to continue.');
  expectNoShift(before, await footer(), 'Configure validation footer', 0, true);
}
export const edge = (page: Page, selector: string, side: 'Top' | 'Left' = 'Top') => page.locator(selector).first().evaluate((node, side) => {
  const style = getComputedStyle(node) as unknown as Record<string, string>;
  return { style: style[`border${side}Style`], width: parseFloat(style[`border${side}Width`]), color: style[`border${side}Color`] };
}, side);
export const mediaRule = (page: Page, media: string, selector: string) => page.evaluate(([media, selector]) => {
  const norm = (text: string) => text.replace(/\s*>\s*/g, '>').replace(/\s+/g, ' ').trim();
  for (const sheet of [...document.styleSheets]) {
    let rules: CSSRule[] = [];
    try { rules = [...sheet.cssRules]; } catch { continue; }
    for (const rule of rules) {
      if (!(rule instanceof CSSMediaRule) || !rule.conditionText.replace(/\s/g, '').includes(media)) continue;
      const found = [...rule.cssRules].find(inner => inner instanceof CSSStyleRule && inner.selectorText.split(',').map(norm).includes(norm(selector))) as CSSStyleRule | undefined;
      if (found) {
        const get = (name: string) => found.style.getPropertyValue(name).toLowerCase();
        return { top: `${get('border-top-width')} ${get('border-top-style')} ${get('border-top-color')}`, left: `${get('border-left-width')} ${get('border-left-style')} ${get('border-left-color')}`,
          background: get('background-color'), color: get('color') };
      }
    }
  }
  return null;
}, [media, selector]);
export const instant = (value: string) => value.split(',').every(part => (part.trim().endsWith('ms') ? parseFloat(part) : parseFloat(part) * 1000) <= 0.01);
export async function expectConfirm(page: Page, question: string, news: () => Promise<string[]>, announced = question) {
  const group = panel(page).getByRole('group', { name: question, exact: true });
  await expect(group).toBeVisible();
  const label = await group.evaluate(node => document.getElementById(node.getAttribute('aria-labelledby') ?? '')?.textContent);
  expect(label).toBe(question);
  await expect.poll(async () => (await news()).join(' | ')).toContain(announced);
  return group;
}
/** Records where focus is: once now, on every focusin, and every animation frame. Headless WebKit on Linux may run no
 * frames during a short check, so the frame samples alone can come back empty. */
export async function recordFocus(page: Page) {
  await page.evaluate(() => {
    const w = window as any, log: string[] = [];
    const sample = () => {
      const active = document.activeElement as HTMLElement | null;
      log.push(active?.dataset?.focusKey ?? active?.tagName ?? 'NONE');
    };
    const tick = () => {
      if (!w.__focusRecording) return;
      sample();
      requestAnimationFrame(tick);
    };
    w.__focusLog = log; w.__focusRecording = true; w.__focusSample = sample;
    document.addEventListener('focusin', sample, true);
    sample();
    requestAnimationFrame(tick);
  });
  return () => page.evaluate(() => {
    const w = window as any;
    w.__focusRecording = false;
    document.removeEventListener('focusin', w.__focusSample, true);
    return w.__focusLog as string[];
  });
}
/** Escape with an inline question open cancels only that question: Settings stays open and focus returns to `trigger`. */
export async function escapeCancels(page: Page, question: Locator, trigger: Locator) {
  await expect(question).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(question).toBeHidden();
  await expect(dialog(page)).toBeVisible();
  await expect(panel(page)).toBeVisible();
  await expect(trigger).toBeFocused();
}
/** Check unclipped text (WCAG 1.4.4/1.4.10) and return its rendered line count. */
export async function expectFullText(node: Locator, text: string | RegExp, label: string) {
  await expect(node, label).toBeVisible();
  await expect(node, label).toHaveText(text);
  const box = await node.evaluate(el => {
    const style = getComputedStyle(el), range = document.createRange();
    range.selectNodeContents(el);
    return { overflow: style.textOverflow, clamp: style.webkitLineClamp, sw: el.scrollWidth, cw: el.clientWidth, sh: el.scrollHeight,
      ch: el.clientHeight, lines: new Set([...range.getClientRects()].filter(r => r.width > 0).map(r => Math.round(r.bottom))).size };
  });
  expect.soft(box.overflow, `${label}: no ellipsis`).not.toBe('ellipsis');
  expect.soft(box.clamp, `${label}: no line clamp`).not.toMatch(/^\d+$/);
  expect.soft(box.sw, `${label}: scrollWidth <= clientWidth`).toBeLessThanOrEqual(box.cw);
  expect.soft(box.sh, `${label}: scrollHeight <= clientHeight`).toBeLessThanOrEqual(box.ch + 1);
  return box.lines;
}
export const launchFooterGap = (page: Page) => page.locator('.pandaos-wizard').evaluate(root => {
  const prompt = root.querySelector('.pandaos-prompt')!.getBoundingClientRect();
  const layer = root.querySelector('.pandaos-launch-footer > .pandaos-layer:not([inert])') ?? root.querySelector('.pandaos-launch-footer')!;
  const first = layer.querySelector('.pandaos-safety, .pandaos-confirm-question') ?? layer;
  return first.getBoundingClientRect().top - prompt.bottom;
});
/** Fill in 20-character chunks to exercise deferred rendering and check geometry on blur. */
export async function expectSteadyTyping(page: Page, input: Locator, text: string) {
  const before = await r9Layout(page);
  await input.fill('');
  let typed = '';
  for (const chunk of text.match(/.{1,20}/g)!) {
    typed += chunk;
    await input.fill(typed);
    await expect(input).toHaveValue(typed);
    expectNoShift(before, await r9Layout(page), `typing to ${typed.length} characters`, 1, true);
  }
  await input.blur();
  await settle(page);
  expectNoShift(before, await r9Layout(page), `after typing ${text.length} characters`, 1, true);
}
export const badgeDots = (page: Page) => page.locator('.pandaos-hero .pandaos-badge-lead').evaluateAll(leads => leads.map(lead => {
  const dot = lead.querySelector('.ds-dot')!.getBoundingClientRect(), text = lead.querySelector('.pandaos-badge-text')!;
  const range = document.createRange();
  range.selectNodeContents(text);
  const lines = [...range.getClientRects()].filter(r => r.width > 0), mid = dot.top + dot.height / 2;
  const top = Math.min(...lines.map(r => r.top)), bottom = Math.max(...lines.map(r => r.bottom));
  return { text: text.textContent ?? '', sameLine: mid >= top - 1 && mid <= bottom + 1, beside: dot.right <= Math.min(...lines.map(r => r.left)) + 1 };
}));
export async function expectSegmentContrast(page: Page, label: string) {
  const { ratio, color } = await contrastAgainstCard(page, '.pandaos-seg > button[aria-pressed="true"]', 'background');
  expect(ratio, `${label} selected segment (${color}) ${ratio.toFixed(2)}:1`).toBeGreaterThanOrEqual(3);
}
export async function expectDangerInk(page: Page, selector: string, label: string) {
  const button = page.locator(selector).first(), ink = await button.evaluate(node => {
    const probe = document.createElement('span'); probe.style.color = 'var(--pandaos-danger-ink)'; node.append(probe);
    const color = getComputedStyle(probe).color; probe.remove(); return color;
  });
  for (const state of ['rest', 'hover'] as const) {
    if (state === 'hover') await button.hover();
    await expect.poll(async () => button.evaluate(node => getComputedStyle(node).color), `${label} ${state}: danger ink`).toBe(ink);
    await expect.poll(async () => (await contrastAgainstCard(page, selector, 'text')).ratio, `${label} ${state}: >= 4.5:1`).toBeGreaterThanOrEqual(4.5);
    const [r, g, b] = (await contrastAgainstCard(page, selector, 'text')).rgb;
    expect(r, `${label} ${state} reads red (rgb ${r} ${g} ${b})`).toBeGreaterThan(Math.max(g, b) + 40);
  }
  await page.mouse.move(0, 0);
}
export const cardConfirmLook = (box: Locator) => box.evaluate(li => {
  const head = li.querySelector('.pandaos-target-head')!, stage = li.querySelector('.pandaos-target-stage')!;
  const layers = li.querySelectorAll('.pandaos-card-confirm'), layer = layers[0] as HTMLElement, style = getComputedStyle(layer);
  // The note's painted text, not its box (a flexed note box can hide a blank band under its last line).
  const range = document.createRange();
  range.selectNodeContents(layer.querySelector('.pandaos-target-note')!);
  const noteBottom = Math.max(...[...range.getClientRects()].filter(r => r.width > 0).map(r => r.bottom));
  const row = layer.querySelector('.pandaos-card-confirm-row')!.getBoundingClientRect(), s = stage.getBoundingClientRect();
  const c = layer.getBoundingClientRect(), h = head.getBoundingClientRect(), card = li.getBoundingClientRect();
  const hit = document.elementFromPoint(h.left + 8, h.top + h.height / 2);
  let headOpacity = 1;
  for (let at: Element | null = head; at; at = at.parentElement) headOpacity *= Number(getComputedStyle(at).opacity);
  const next = [...li.parentElement!.children].map(el => el.getBoundingClientRect())
    .find(r => r.top >= card.top + 1 && r.left < card.right - 1 && r.right > card.left + 1);
  return { layers: layers.length, spacers: li.querySelectorAll('.pandaos-card-confirm[inert], .pandaos-card-confirm[aria-hidden="true"]').length,
    inStage: layer.parentElement === stage, background: style.backgroundColor, border: parseFloat(style.borderTopWidth),
    headOpacity, headCovered: !(hit && head.contains(hit)), noteToButtons: row.top - noteBottom, above: layer.firstElementChild!.getBoundingClientRect().top - s.top, below: s.bottom - row.bottom,
    inside: c.bottom <= s.bottom + 1 && row.bottom <= s.bottom + 1 && s.bottom <= card.bottom + 1, cardBottom: card.bottom, nextTop: next?.top ?? null };
});
export async function expectTightCardConfirm(box: Locator, label: string) {
  await expect(box.locator('.pandaos-target-head'), `${label}: head visible`).toBeVisible();
  // Painted opacity once any entrance fade of the Settings pane has finished (WebKit can still be mid-fade).
  await expect.poll(async () => (await cardConfirmLook(box)).headOpacity, `${label}: head opacity`).toBeGreaterThan(0.9);
  const look = await cardConfirmLook(box), text = `${label} ${JSON.stringify(look)}`;
  expect.soft([look.layers, look.spacers, look.inStage], `${text}: one layer inside the stage, no spacers`).toEqual([1, 0, true]);
  expect.soft([look.background, look.border], `${text}: transparent, borderless`).toEqual(['rgba(0, 0, 0, 0)', 0]);
  expect.soft(look.headOpacity, `${text}: head opacity`).toBeGreaterThan(0.9);
  expect.soft(look.headCovered, `${text}: head uncovered`).toBe(false);
  expect.soft(look.noteToButtons, `${text}: note → buttons >= -1`).toBeGreaterThanOrEqual(-1);
  expect.soft(look.noteToButtons, `${text}: note → buttons <= 16`).toBeLessThanOrEqual(16);
  expect.soft(Math.abs(look.above - look.below), `${text}: vertically centred`).toBeLessThanOrEqual(3);
  expect.soft(look.inside, `${text}: inside its stage and card`).toBe(true);
  if (look.nextTop !== null) expect.soft(look.cardBottom, `${text}: no overlap onto the next card`).toBeLessThanOrEqual(look.nextTop);
  return look;
}
export const shellPin = (page: Page) => page.evaluate(() => {
  const back = document.querySelector('.settings-back')!.getBoundingClientRect();
  return { shell: document.querySelector('.workspace.settings-open')!.scrollTop, doc: document.scrollingElement!.scrollTop,
    top: back.top, bottom: back.bottom, viewport: innerHeight };
});
export async function expectShellPinned(page: Page, first: { top: number }, label: string) {
  await settle(page, 2);
  const now = await shellPin(page), text = `${label} ${JSON.stringify(now)}`;
  expect.soft([now.shell, now.doc], `${text}: shell and document scrollTop`).toEqual([0, 0]);
  expect.soft(Math.abs(now.top - first.top), `${text}: Back drift from ${first.top}`).toBeLessThanOrEqual(1);
  expect.soft(now.top >= 0 && now.bottom <= now.viewport, `${text}: Back in view`).toBe(true);
}
export const progressInsets = (page: Page) => page.locator('.pandaos-fleet .pandaos-progress').evaluateAll(rows => rows.map(row => ({
  text: row.querySelector('small')?.textContent ?? '',
  inset: row.closest('.pandaos-target')!.getBoundingClientRect().right - row.querySelector('.pandaos-progress-track')!.getBoundingClientRect().right,
})));
export const sshLayout = (page: Page) => rects(page, '.pandaos-ssh-grid label, .pandaos-ssh-grid input, .pandaos-ssh-grid + .pandaos-seg-row, [data-action="probe-ssh"]');
export async function expectNarrowSshLayout(page: Page) {
  const ssh = wizard(page).locator('.pandaos-ssh-grid');
  const [hostGap, userGap] = await ssh.locator('label, input').evaluateAll(([, host, userLabel, user, portLabel]) => [
    userLabel.getBoundingClientRect().top - host.getBoundingClientRect().bottom,
    portLabel.getBoundingClientRect().top - user.getBoundingClientRect().bottom,
  ]);
  expect(hostGap).toBeGreaterThan(0);
  expect(Math.abs(hostGap - userGap)).toBeLessThanOrEqual(1);
  const rows = () => rects(page, '.pandaos-stage :is(label, input, .pandaos-seg-row, .pandaos-probe, .pandaos-actions)', '.pandaos-stage');
  for (const [id, key, message, valid] of [
    ['#pandaos-ssh-host', 'sshHost', 'Enter a host name or IP.', '203.0.113.10'],
    ['#pandaos-ssh-user', 'sshUser', 'Enter an SSH user.', 'root'],
  ]) {
    const input = ssh.locator(id), error = errorFor(page, key);
    await input.fill('');
    await expect(error).toBeEmpty();
    const before = await rows();
    await input.blur();
    await expect(error).toHaveText(message);
    expectNoShift(before, await rows(), key + ' blur', 0);
    await fill(page, id, valid);
  }
}
export async function expectDangerGate(group: Locator, label: string, viewportHeight: number) {
  const boxes = await group.getByRole('button').evaluateAll(nodes => nodes.map(node => node.getBoundingClientRect()).map(box => ({ y: box.y, bottom: box.bottom })));
  expect(Math.max(...boxes.map(box => box.y)) - Math.min(...boxes.map(box => box.y)), `${label}: one row of buttons`).toBeLessThanOrEqual(2);
  expect(Math.max(...boxes.map(box => box.bottom)), `${label}: inside the ${viewportHeight}px viewport`).toBeLessThanOrEqual(viewportHeight);
  const look = await group.evaluate(node => {
    const resolve = (value: string) => { const probe = document.createElement('span'); probe.style.color = value; node.append(probe); const color = getComputedStyle(probe).color; probe.remove(); return color; };
    const box = getComputedStyle(node), question = getComputedStyle(node.querySelector('#pandaos-launch-confirm-q')!);
    return { edge: `${box.borderTopWidth} ${box.borderTopStyle}`, border: box.borderTopColor, danger: resolve('var(--ds-danger)'), ink: resolve('var(--text)'), text: question.color, opacity: question.opacity };
  });
  expect(look.edge, label).toBe('1px solid');
  expect(look.border, label).toBe(look.danger);
  expect([look.text, look.opacity], label).toEqual([look.ink, '1']);
}
export const scrollPastStickyBar = (page: Page) => wizard(page).locator('.pandaos-guide-bar').evaluate(node => {
  let el: HTMLElement | null = node.parentElement;
  while (el && !(el.scrollHeight > el.clientHeight + 1 && /auto|scroll/.test(getComputedStyle(el).overflowY))) el = el.parentElement;
  const scroller = el ?? document.scrollingElement as HTMLElement;
  scroller.scrollTop = 0;
  const top = scroller.getBoundingClientRect().top, start = node.getBoundingClientRect().top - top;
  scroller.scrollTop = start + 240;
  const first = document.querySelector('.pandaos-guide-step')!.getBoundingClientRect().top - top;
  return { barTop: node.getBoundingClientRect().top - top, height: node.getBoundingClientRect().height, first };
});
export const noteLook = (note: Locator) => note.evaluate(node => {
  const box = node.getBoundingClientRect(), style = getComputedStyle(node);
  let opacity = 1;
  for (let at: Element | null = node; at; at = at.parentElement) opacity *= Number(getComputedStyle(at).opacity);
  return { w: box.width, h: box.height, opacity, visibility: style.visibility, srOnly: Boolean(node.closest('.sr-only')), clip: style.clipPath };
});
export const forcedStepRules = (page: Page) => page.evaluate(() => [...document.styleSheets].flatMap(sheet => { try { return [...sheet.cssRules]; } catch { return []; } })
  .filter(rule => rule instanceof CSSMediaRule && rule.conditionText.replace(/\s/g, '').includes('(forced-colors:active)'))
  .flatMap(rule => [...(rule as CSSMediaRule).cssRules]).filter(rule => rule instanceof CSSStyleRule && /^\.pandaos-step:is\(/.test(rule.selectorText))
  .map(rule => (rule as CSSStyleRule).style.cssText.toLowerCase()));
export const harnessLabels = (page: Page) => wizard(page).locator('.pandaos-harness > span').evaluateAll(nodes => nodes.map(node => {
  const el = node as HTMLElement, style = getComputedStyle(el);
  return { text: el.textContent ?? '', ellipsis: style.textOverflow === 'ellipsis' && el.scrollWidth > el.clientWidth,
    clipped: el.scrollWidth > el.clientWidth + 1 || el.scrollHeight > el.clientHeight + 1 };
}));
export const focusedStep = (page: Page) => page.evaluate(() => {
  const el = document.activeElement as HTMLElement | null;
  return { tag: el?.tagName, key: el?.dataset.focusKey ?? el?.id ?? '', wrap: el?.hasAttribute('data-wrap') ?? false,
    step: (el?.closest('.pandaos-guide-step') as HTMLElement | null)?.dataset.stepId ?? '' };
});
export const knobLook = (toggle: Locator) => toggle.evaluate(node => {
  const track = getComputedStyle(node), before = getComputedStyle(node, '::before');
  return { track: track.backgroundColor, edge: track.borderTopStyle, knob: before.backgroundColor, w: parseFloat(before.width), h: parseFloat(before.height), content: before.content };
});
export const paintsOnTop = (scope: Locator) => scope.evaluate(node => {
  const box = node.getBoundingClientRect(), hit = document.elementFromPoint(box.left + 4, box.top + box.height / 2);
  return Boolean(hit && node.contains(hit));
});
export const grayTextLook = (scope: Locator) => scope.evaluate(node => {
  const probe = document.createElement('span');
  probe.style.color = 'GrayText'; document.body.append(probe);
  const gray = getComputedStyle(probe).color; probe.remove();
  const style = getComputedStyle(node);
  return { gray, color: style.color, border: `${style.borderTopStyle} ${style.borderTopColor}` };
});
/** Press Tab from one control to another. Use Option+Tab for WebKit on macOS. */
export async function tabTo(page: Page, from: Locator, to: Locator) {
  const key = page.context().browser()?.browserType().name() === 'webkit' ? 'Alt+Tab' : 'Tab';
  await from.focus();
  for (let presses = 0; presses < 20 && !await to.evaluate(node => node === document.activeElement); presses++) await page.keyboard.press(key);
  await expect(to, 'reached with Tab').toBeFocused();
}
export async function expectCodeInsideWizard(page: Page) {
  const wizardBox = (await wizard(page).boundingBox())!;
  for (const code of await wizard(page).locator('.pandaos-code').all()) {
    const box = (await code.boundingBox())!;
    expect(box.x + box.width).toBeLessThanOrEqual(wizardBox.x + wizardBox.width + 1);
  }
}
export const codeBlockAudit = (page: Page) => wizard(page).locator('.pandaos-code pre').evaluateAll(nodes => nodes.map(node => {
  const pre = node as HTMLElement;
  const scrolls = (!pre.closest('[data-wrapped]') && pre.scrollWidth > pre.clientWidth + 1) || pre.scrollHeight > pre.clientHeight + 1;
  return { key: pre.dataset.scrollKey ?? '', scrolls, tabindex: pre.getAttribute('tabindex'), label: pre.getAttribute('aria-label') ?? '' };
}));
export async function expectCodeTabStops(page: Page) {
  const rows = await codeBlockAudit(page);
  for (const row of rows) {
    if (row.scrolls) { expect(row.tabindex, `${row.key} scrolls`).toBe('0'); expect(row.label.trim(), `${row.key} label`).not.toBe(''); }
    else { expect(row.tabindex, `${row.key} fits`).toBeNull(); expect(row.label, `${row.key} label`).toBe(''); }
  }
  return rows;
}
export async function expectOnlineNews(page: Page) {
  const liveRegion = panel(page).locator('[data-region="live"]');
  await expect(liveRegion).toHaveAttribute('aria-live', 'polite');
  await expect(liveRegion).toHaveAttribute('role', 'status');
  const news = await watchLive(page);
  await card(page, 'seed-1').getByRole('button', { name: 'Open in wizard: workbench' }).click();
  await expect(wizard(page).locator('#pandaos-device')).toHaveValue('workbench');
  await signInFromHero(page);
  await continueTo(page, 'Walkthrough');
  const step = guideStep(page, 'panda-connect'), done = step.locator('.pandaos-check');
  await done.focus();
  await expect(done).toBeFocused();
  await expect(done).not.toBeChecked();
  const stop = await recordFocus(page);
  await emitPresence(page, [['dev-panda', 'workbench', 'PandaOS (Linux)']]);
  await expect(done).toBeChecked();
  await expect(done).toBeDisabled();
  await expect(step.locator('[data-copy]')).toBeFocused();
  expect(await stop()).not.toContain('BODY');
  await expect.poll(async () => (await news()).join(' | ')).toContain('workbench is online');
}
export async function escapeFleetAndHero(page: Page) {
  const box = card(page, 'seed-1'), remove = box.getByRole('button', { name: 'Remove workbench' });
  await remove.click();
  await escapeCancels(page, box.getByRole('group', { name: 'Remove workbench?' }), remove);
  await expect(box).not.toHaveAttribute('data-confirming', /.*/);
  // The unsaved boat setup asks before a saved card replaces it (inline in the card), or before a fresh start (hero).
  const open = box.getByRole('button', { name: 'Open in wizard: workbench' });
  await open.click();
  await escapeCancels(page, cardDiscard(box, 'open', 'workbench'), open);
  const fresh = hero(page).getByRole('button', { name: 'New setup wizard' });
  await fresh.click();
  await escapeCancels(page, hero(page).getByRole('group', { name: /^Discard unsaved changes to .+ and start a new setup\?$/ }), fresh);
}
export async function expectGuideBarBorder(bar: Locator) {
  const border = await bar.evaluate(node => {
    const style = getComputedStyle(node);
    return {
      width: style.borderBottomWidth, style: style.borderBottomStyle, color: style.borderBottomColor,
      pseudoTop: parseFloat(getComputedStyle(node, '::after').top), clientHeight: node.clientHeight,
    };
  });
  expect(border).toMatchObject({ width: '1px', style: 'solid' });
  expect(border.color).not.toMatch(/^(transparent|rgba\([^)]*, 0\))$/);
  expect(border.pseudoTop).toBeGreaterThan(border.clientHeight);
}
export async function expectForcedColorsSettings(page: Page) {
  const nav = page.locator('.settings-nav-list');
  const appearance = (button: Locator) => button.evaluate(node => {
    const { outlineStyle, backgroundColor, color } = getComputedStyle(node);
    return { outlineStyle, backgroundColor, color };
  });
  const selected = nav.locator('button[aria-selected="true"]');
  await expect(selected).toHaveText(/Connections/);
  expect(await appearance(selected)).not.toEqual(await appearance(nav.locator('button[aria-selected="false"]').first()));
  const summary = wizard(page).locator('.pandaos-prompt > summary');
  await expect(summary).toBeVisible();
  const canvasText = await summary.evaluate(node => {
    const sample = document.createElement('span');
    sample.style.color = 'CanvasText';
    node.append(sample);
    const color = getComputedStyle(sample).color;
    sample.remove();
    return color;
  });
  await expect(summary).toHaveCSS('color', canvasText);
}
export async function expectTitleLineHeight(scope: Locator, label: string) {
  const look = await scope.locator('.pandaos-target-head strong').evaluate(node => {
    const style = getComputedStyle(node);
    return { lineHeight: parseFloat(style.lineHeight), fontSize: parseFloat(style.fontSize), height: node.getBoundingClientRect().height };
  });
  const lines = Math.round(look.height / look.lineHeight);
  expect(look.lineHeight, `${label}: line-height ${look.lineHeight}px vs font ${look.fontSize}px`).toBeGreaterThanOrEqual(look.fontSize * 1.2);
  expect(lines, `${label}: ${look.height}px tall title`).toBeGreaterThanOrEqual(2);
  return lines;
}
export async function expectBoatKeyRow(page: Page, label: string) {
  const connect = wizard(page).getByRole('button', { name: 'Connect boat server' });
  const input = (await wizard(page).locator('#pandaos-boat-key').boundingBox())!, button = (await connect.boundingBox())!;
  const overlap = `${label}: button ${button.y.toFixed(1)}–${(button.y + button.height).toFixed(1)}, input `
    + `${input.y.toFixed(1)}–${(input.y + input.height).toFixed(1)}`;
  expect(button.y < input.y + input.height && button.y + button.height > input.y, overlap).toBe(true);
  await expect(connect).toHaveClass(/\bsecondary-button\b/);
  await expect(connect).not.toHaveClass(/\bprimary-button\b/);
  await expect(wizard(page).locator('.primary-button')).toHaveCount(1);
  await expect(wizard(page).locator('.primary-button')).toHaveText('Continue');
}
export const sshToMethodGap = (page: Page) => wizard(page).evaluate(root => {
  const inputs = [...root.querySelectorAll('.pandaos-ssh-grid input')].map(node => node.getBoundingClientRect().bottom);
  const method = root.querySelector('.pandaos-seg-row:has([data-seg="installMethod"])')!.getBoundingClientRect().top;
  return method - Math.max(...inputs);
});
export async function expectStep1Gate(page: Page) {
  const next = wizard(page).locator('.pandaos-actions [data-action="next"]'), news = await watchLive(page);
  const hint = wizard(page).locator('#pandaos-step1-hint');
  await expect(next).toHaveAttribute('aria-disabled', 'true');
  await expect(next).not.toHaveAttribute('disabled', /.*/);
  await expect(next).toHaveAccessibleDescription('Pick a setup type first to continue.');
  await expect(hint).toHaveClass(/\bsr-only\b/);
  await tabTo(page, wizard(page).locator('[data-mode]').first(), next);
  await page.keyboard.press('Enter');
  await expect.poll(async () => (await news()).join(' | ')).toContain('Pick a setup type first to continue.');
  await expect(wizard(page).locator('[data-mode]').first()).toBeFocused();
  await expect(stageTitle(page)).toHaveText('Choose setup');
  await expect(hint).toHaveClass(/\bpandaos-note\b/);
  await expect(hint).toHaveAttribute('data-tone', 'warn');
}
export async function backTour(page: Page, pinned: (label: string) => Promise<void>) {
  for (const title of ['Walkthrough', 'Configure', 'Choose setup']) {
    await wizard(page).locator('.pandaos-actions [data-action="back"]').click();
    await expect(stageTitle(page)).toHaveText(title);
    await pinned(`Back to ${title}`);
  }
}
export async function expectBoatErrorPosition(page: Page, width: number, height: number, scale: number) {
  await start(page, { width, height, scale });
  await walkTo(page, 'boat-server', 'Configure');
  const url = wizard(page).locator('#pandaos-boat-url');
  const key = () => rects(page, '#pandaos-boat-key', '.pandaos');
  await url.fill('https:/boat.example.com');
  const before = await key();
  await url.press('Tab');
  await expect(wizard(page).locator('#pandaos-boat-url-error')).toContainText('Enter a full URL');
  expect((await key())[0].y).toBe(before[0].y);
}
export async function expectPhaseLabelFits(select: Locator) {
  const { available, label, text } = await select.evaluate((el: HTMLSelectElement) => {
    const style = getComputedStyle(el);
    const context = document.createElement('canvas').getContext('2d')!;
    context.font = `${style.fontWeight} ${style.fontSize} ${style.fontFamily}`;
    const label = el.selectedOptions[0].textContent!;
    // Reserve room for the native select arrow in addition to CSS padding.
    const available = el.clientWidth - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight) - 20;
    return { available, label, text: context.measureText(label).width };
  });
  expect(label).toBe('Configure server');
  expect(available).toBeGreaterThanOrEqual(text);
}
export async function expectForcedColorFocus(page: Page) {
  await page.emulateMedia({ forcedColors: 'active' });
  await start(page, { width: 900, height: 760, scale: 1.25 });
  expect(await page.evaluate(() => matchMedia('(forced-colors: active)').matches)).toBe(true);
  await walkTo(page, 'connect', 'Launch agent');
  const selected = dialog(page).getByRole('tab', { name: 'PandaOS', exact: true });
  await selected.focus();
  await expect(selected).toBeFocused();
  await stageTitle(page).focus();
  await expect(stageTitle(page)).toBeFocused();
  await expect(selected).toHaveAttribute('aria-selected', 'true');
  const highlight = await selected.evaluate(el => {
    const sample = document.createElement('span');
    sample.style.cssText = 'forced-color-adjust:none;background:Highlight;color:HighlightText';
    el.append(sample);
    const { backgroundColor, color } = getComputedStyle(sample);
    sample.remove();
    return { backgroundColor, color };
  });
  await expect(selected).toHaveCSS('background-color', highlight.backgroundColor);
  await expect(selected).toHaveCSS('color', highlight.color);
  const harness = wizard(page).locator('.pandaos-harness[aria-checked="true"]');
  const unselected = wizard(page).locator('.pandaos-harness[aria-checked="false"]').first();
  const visual = (item: Locator) => item.evaluate(el => {
    const style = getComputedStyle(el);
    return { border: style.borderTopWidth, offset: style.outlineOffset, outline: style.outlineStyle, focus: el.matches(':focus-visible') };
  });
  await page.keyboard.press('Tab');
  await stageTitle(page).focus();
  const before = await visual(harness);
  expect(before).toMatchObject({ border: '2px', outline: 'none', focus: false });
  expect(await visual(unselected)).toMatchObject({ outline: 'none', focus: false });
  await harness.focus();
  expect(await visual(harness)).toEqual({ border: before.border, offset: '3px', outline: 'solid', focus: true });
}
export async function expectDesktopDiscardAndPrimary(page: Page) {
  await start(page, { width: 1440, height: 900 }, [connectSeed('long-1', LONG_NAME)]);
  await wizard(page).locator('[data-mode="connect"]').click();
  await expectPrimaryAction(page, 'Continue');
  await expect(wizard(page).locator('.primary-button:visible')).toBeEnabled();
  await continueTo(page, 'Configure');
  await wizard(page).locator('#pandaos-device').fill(LONG_NAME);
  const controls = () => rects(page, '.pandaos-actions button, #pandaos-device', '.pandaos');
  const before = await controls();
  const trigger = hero(page).getByRole('button', { name: 'New setup wizard' });
  await trigger.click();
  const question = hero(page).locator('#pandaos-discard-question');
  expect(await expectFullText(question, `Discard unsaved changes to ${LONG_NAME} and start a new setup?`, 'desktop hero Discard')).toBeGreaterThanOrEqual(2);
  expectNoShift(before, await controls(), 'desktop hero Discard controls', 0);
}
export async function expectNarrowGuideBar(bar: Locator, select: Locator) {
  const next = bar.getByRole('button', { name: 'Continue to step 4: Launch agent' }), count = bar.getByText('0/26 steps', { exact: true });
  await expect(count).toBeVisible();
  const [phase, button, progress] = await Promise.all([select.boundingBox(), next.boundingBox(), count.boundingBox()]);
  expect(phase!.y + phase!.height).toBeLessThanOrEqual(button!.y);
  const overlapX = Math.min(button!.x + button!.width, progress!.x + progress!.width) - Math.max(button!.x, progress!.x);
  const overlapY = Math.min(button!.y + button!.height, progress!.y + progress!.height) - Math.max(button!.y, progress!.y);
  expect(Math.max(0, Math.min(overlapX, overlapY)), 'Continue and progress text overlap in px').toBe(0);
}
export async function expectCodeScrollMask(page: Page) {
  await start(page, { width: 540, height: 900, scale: 1.6 });
  await configureRemote(page, 'Walkthrough');
  const block = guideStep(page, 'preflight').locator('.pandaos-code'), pre = block.locator('pre');
  await expect(pre).toHaveCSS('white-space', 'pre');
  await expect(block).toHaveAttribute('data-scrollable', 'true');
  await expect(pre).toHaveCSS('mask-image', /linear-gradient/);
  await pre.evaluate(el => { el.scrollLeft = el.scrollWidth; });
  await expect(block).toHaveAttribute('data-scroll-end', 'true');
  await expect(pre).toHaveCSS('mask-image', 'none');
  await pre.evaluate(el => { el.scrollLeft = 0; });
  await expect(pre).toHaveCSS('mask-image', /linear-gradient/);
  await page.emulateMedia({ forcedColors: 'active', colorScheme: 'dark' });
  await expect(block).toHaveAttribute('data-scroll-end', 'false');
  await expect(pre).toHaveCSS('mask-image', 'none');
}
export async function expectBoatTabRefresh(page: Page) {
  const server = 'api.boat.example.com', endpoint = 'https://' + server + '/api/v1';
  await start(page);
  await walkTo(page, 'boat-server', 'Walkthrough', () => fill(page, '#pandaos-boat-url', endpoint));
  const cloud = dialog(page).getByRole('tabpanel', { name: 'Cloud sandboxes' });
  const cloudBoat = cloud.locator('[data-provider="boat"]');
  const tab = (name: string) => dialog(page).getByRole('tab', { name, exact: true });
  const step = guideStep(page, 'boat-connect'), done = step.locator('.pandaos-check');
  const progress = wizard(page).locator('.pandaos-guide-bar .pandaos-progress small');
  await expect(progress).toHaveText('0/5 steps');
  await tab('Cloud sandboxes').click();
  await cloud.getByText('More cloud machines', { exact: true }).click();
  await cloudBoat.getByRole('button', { name: 'Connect boat', exact: true }).click();
  await cloudBoat.getByLabel('boat API URL').fill(endpoint);
  await cloudBoat.getByLabel('boat API key').fill(BOAT_KEY);
  await cloudBoat.getByRole('form', { name: 'Connect boat' }).getByRole('button', { name: 'Connect', exact: true }).click();
  const disconnect = cloudBoat.getByRole('button', { name: 'Disconnect boat', exact: true });
  await expect(disconnect).toBeEnabled();
  await tab('PandaOS').click();
  await expect(hero(page)).toContainText('boat server · Connected to ' + server);
  await expect(step.getByText('boat is connected', { exact: true })).toBeVisible();
  await expect(done).toBeChecked();
  await expect(done).toBeDisabled();
  await expect(progress).toHaveText('1/5 steps');
  await tab('Cloud sandboxes').click();
  await disconnect.click();
  await expect(disconnect).toHaveCount(0);
  await tab('PandaOS').click();
  await expect(hero(page)).toContainText('boat server · Not configured');
  await expect(step.getByRole('button', { name: 'Connect boat server' })).toBeVisible();
  await expect(done).not.toBeChecked();
  await expect(done).toBeEnabled();
  await expect(progress).toHaveText('0/5 steps');
}
