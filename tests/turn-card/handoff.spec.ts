import { expect, test, type Page } from '@playwright/test';
import { cards, liveEvent, open, transcript } from './helpers';

type HandoffFrame = { at: number; cards: number; live: number; liveHeight: number | null; lastHeight: number | null; text: boolean; done: boolean; folded: boolean; bubble: number | null; height: number };
type HandoffWindow = Window & { __frames: HandoffFrame[] };

test('the live card hands off to the saved card in one frame, eases once at the end, and the prompt does not jump', async ({ page }) => {
  await holdRun(page);
  const errors = await open(page);
  await expect(page.locator('html')).toHaveAttribute('data-ready', '');
  // Sampled every frame from the send until well after the saved card took over.
  await page.evaluate(() => {
    const frames: HandoffFrame[] = [];
    (window as HandoffWindow).__frames = frames;
    const loop = (at: number) => {
      const shown = [...document.querySelectorAll<HTMLElement>('#transcript .turn-card')].filter(card => card.getClientRects().length);
      const live = document.querySelector<HTMLElement>('#stream-region .turn-card.is-live');
      const bubble = [...document.querySelectorAll<HTMLElement>('#transcript .user-message')].at(-1);
      frames.push({ at, cards: shown.length, live: shown.filter(card => card.classList.contains('is-live')).length, liveHeight: live?.getClientRects().length ? live.getBoundingClientRect().height : null, lastHeight: shown.at(-1)?.getBoundingClientRect().height ?? null,
        text: Boolean(live?.querySelector('.live-message:not([hidden])')), done: Boolean(live?.hasAttribute('data-done')), folded: Boolean(live?.querySelector('.turn-activity[data-folded]')), bubble: bubble ? bubble.getBoundingClientRect().top : null, height: document.querySelector('#transcript')!.scrollHeight });
    };
    // Read after the transcript's resize observer has settled the scroll. Keep requesting frames from the rAF callback
    // itself, so a delayed message task cannot leave the next render with no callback queued.
    const channel = new MessageChannel();
    channel.port1.onmessage = ({ data }) => loop(data);
    const sampleFrame = (at: number) => {
      if (frames.length >= 900) { channel.port1.close(); channel.port2.close(); return; }
      channel.port2.postMessage(at);
      requestAnimationFrame(sampleFrame);
    };
    loop(performance.now());
    requestAnimationFrame(sampleFrame);
  });
  await page.locator('#prompt').fill('Explain the preview');
  await page.locator('#prompt').press('Enter');
  const liveCard = page.locator('#stream-region .turn-card');
  await expect(liveCard).toBeVisible();
  const tool = { id: 'handoff-test', name: 'Bash', input: 'npm test', status: 'completed', output: 'All tests passed.' };
  await liveEvent(page, { kind: 'tool', tool: { ...tool, status: 'running', output: '' } });
  const opening = 'The preview shows the saved conversation and streams a reply.';
  await liveEvent(page, { kind: 'text', text: opening });
  await expect(liveCard.locator('.live-text')).toContainText(opening);
  await liveEvent(page, { kind: 'tool', tool });
  // Let the trace fold around the opening before streaming the rest. Each delta can settle on a slow frame clock.
  await expect(liveCard.locator('.turn-activity-body')).toBeHidden();
  const rest = ['\n\nOpen the native PandaCode app to work with your files', ' using Claude Code, Codex, or Kimi Code.', ' The desktop app connects to the CLI tools installed on your machine.'];
  for (const delta of rest) {
    await liveEvent(page, { kind: 'text', text: delta });
    await expect(liveCard.locator('.live-text')).toContainText(delta.trim());
    await expect.poll(() => liveReplyAnimationCount(page)).toBe(0);
  }
  await page.evaluate(({ reply, tool }) => {
    const sessionId = document.querySelector<HTMLElement>('.task-item.selected')!.dataset.id!;
    (window as unknown as { __finishTurnCardRun: (id: string, text: string, step: typeof tool) => void }).__finishTurnCardRun(sessionId, reply, tool);
  }, { reply: opening + rest.join(''), tool });
  await expect(page.locator('#stream-region .turn-card')).toHaveCount(0, { timeout: 10000 });
  await expect(cards(page)).toHaveCount(3);
  // A busy browser can paint fewer than 41 frames in a second. Require both time and samples from the saved card.
  await page.waitForFunction(() => {
    const frames = (window as HandoffWindow).__frames;
    const swap = frames.findLastIndex(frame => frame.live) + 1;
    return swap > 0 && frames.length - swap > 40 && frames.at(-1)!.at - frames[swap].at >= 1000;
  });
  const frames = await page.evaluate(() => (window as HandoffWindow).__frames);
  const liveFrames = frames.map((frame, index) => ({ ...frame, index })).filter(frame => frame.live);
  expect(liveFrames.length).toBeGreaterThan(5);
  // Never two cards for one turn: two saved turns plus either the live card or the new saved one.
  expect(Math.max(...frames.map(frame => frame.cards))).toBe(3);
  const folded = liveFrames.findIndex(frame => frame.folded);
  expect(folded, 'the trace folds while the reply streams').toBeGreaterThan(-1);
  expect(liveFrames[folded].done, 'the trace folded before the run ended').toBe(false);
  // From the first token on, the prompt above the card moves only with the follow (the reply growing; a result card
  // unfolding is followed at most FOLLOW_MAX_LAG behind), never down while the trace folds (blank room takes its
  // height), and not at all from the handoff on: the live card is at its saved shape and nothing moves by itself.
  const from = liveFrames.find(frame => frame.text)!.index, swap = liveFrames.at(-1)!.index + 1;
  for (let i = from + 1; i < frames.length; i++) {
    const step = frames[i].bubble! - frames[i - 1].bubble!;
    expect(Math.abs(step), `prompt moved ${step}px at frame ${i}`).toBeLessThanOrEqual(i >= swap ? 1 : 40);
    if (i < swap) expect(step, `prompt slid down ${step}px at frame ${i}`).toBeLessThanOrEqual(1);
  }
  expect(frames.length - swap, 'sampled a second after the run').toBeGreaterThan(40);
  // The handoff is one ease (the footer): one direction, gently.
  const after = frames.slice(swap - 1).map(frame => frame.lastHeight!), direction = Math.sign(after.at(-1)! - after[0]);
  for (let i = 1; i < after.length; i++) {
    const step = after[i] - after[i - 1];
    expect(Math.abs(step), `the saved card moved ${step}px in a frame`).toBeLessThanOrEqual(16);
    expect(step * direction, `the saved card reversed at frame ${swap - 1 + i}`).toBeGreaterThanOrEqual(-0.5);
  }
  // Each redraw is one layout: a saved reply is clamped in the task it is drawn, so no frame sees it at full height (a spike).
  for (let i = 1; i < frames.length - 1; i++) expect(frames[i].height - Math.max(frames[i - 1].height, frames[i + 1].height), `scroll height spiked at frame ${i}`).toBeLessThan(40);
  expect(errors).toEqual([]);
});

test('the handoff keeps focus on the same control: the header, then Copy', async ({ page }) => {
  await open(page);
  for (const [control, live] of [['header', '.turn-activity-summary'], ['Copy', '.turn-card-reply [data-message-action="copy"]']] as const) {
    await page.locator('#prompt').fill('Explain the preview');
    await page.locator('#prompt').press('Enter');
    const card = page.locator('#stream-region .turn-card.is-live');
    if (control === 'Copy') await expect(card.locator('.live-message')).toBeVisible();
    await card.locator(live).focus();
    await expect(page.locator('#stream-region .turn-card')).toHaveCount(0, { timeout: 10000 });
    const saved = cards(page).last();
    await expect(saved.locator(control === 'header' ? ':scope > details.turn-activity > .turn-activity-summary' : '.turn-card-reply-row [data-message-action="copy"]'), `${control} keeps focus`).toBeFocused();
  }
});

test('a reader focused on a trace step keeps the trace open and the step focused at the handoff', async ({ page }) => {
  await page.goto('/?trace');
  await page.locator('.task-item', { hasText: 'Morning brief' }).click();
  await page.locator('#prompt').fill('Give me my morning brief');
  await page.locator('#prompt').press('Enter');
  const live = page.locator('#stream-region .turn-card.is-live');
  const step = live.locator('details.tool-trace:not([data-mirrored]) > summary').first();
  await expect(step).toBeVisible({ timeout: 10000 });
  const key = await step.evaluate(node => (node.parentElement as HTMLElement).dataset.toolKey!);
  await step.focus();
  // The reply starts and the run ends without folding the trace under the reader.
  await expect(page.locator('#stream-region .turn-card')).toHaveCount(0, { timeout: 20000 });
  const saved = transcript(page).locator('.turn-card:not(.is-live)').last();
  await expect(saved.locator(':scope > details.turn-activity')).toHaveAttribute('open', '');
  await expect(saved.locator(`[data-tool-key="${key}"] > summary`)).toBeFocused();
});

test('a send jumps the thread to the new turn, with no eased scroll', async ({ page }) => {
  await open(page);
  const text = 'Explain the preview';
  // Each frame: is the sent bubble drawn, and is it inside the transcript's box.
  await page.evaluate(sent => {
    const frames: { drawn: boolean; inView: boolean }[] = [];
    (window as unknown as { __sendFrames: typeof frames }).__sendFrames = frames;
    const loop = () => {
      const scroller = document.querySelector<HTMLElement>('#transcript')!, box = scroller.getBoundingClientRect();
      const bubble = [...scroller.querySelectorAll<HTMLElement>('.user-prose')].find(node => node.textContent === sent);
      const rect = bubble?.getBoundingClientRect();
      frames.push({ drawn: Boolean(bubble), inView: Boolean(rect && rect.top >= box.top - 1 && rect.bottom <= box.bottom + 1) });
      if (frames.length < 40) requestAnimationFrame(loop);
    };
    // Start at the send keystroke so automation between fill and Enter cannot use up the observation window.
    document.querySelector('#prompt')!.addEventListener('keydown', () => requestAnimationFrame(loop), { once: true });
  }, text);
  await page.locator('#prompt').fill(text);
  await page.locator('#prompt').press('Enter');
  await expect.poll(() => page.evaluate(() => (window as unknown as { __sendFrames: unknown[] }).__sendFrames.length), { timeout: 10_000 }).toBe(40);
  const frames = await page.evaluate(() => (window as unknown as { __sendFrames: { drawn: boolean; inView: boolean }[] }).__sendFrames);
  const first = frames.findIndex(frame => frame.drawn);
  expect(first, 'the sent bubble is drawn').toBeGreaterThanOrEqual(0);
  // The first painted frame with the bubble already shows it: the scroll jumped there, it did not ease in over 260 ms.
  expect(frames[first].inView).toBe(true);
  expect(frames.slice(first).every(frame => frame.inView), 'the sent turn stays in view').toBe(true);
  await expect(page.locator('#transcript .user-prose', { hasText: text }).last()).toBeInViewport();
});

async function liveScrollGap(page: Page): Promise<number> {
  return page.evaluate(() => {
    const scroller = document.querySelector<HTMLElement>('#transcript');
    const card = document.querySelector<HTMLElement>('#stream-region .turn-card.is-live');
    if (!scroller?.isConnected || !card?.isConnected) return Number.POSITIVE_INFINITY;
    return scroller.scrollHeight - scroller.clientHeight - scroller.scrollTop;
  });
}

async function liveReplyAnimationCount(page: Page): Promise<number> {
  return page.evaluate(() => {
    const body = document.querySelector<HTMLElement>('#stream-region .turn-card .turn-card-reply-body');
    return body?.isConnected ? body.getAnimations().length : Number.POSITIVE_INFINITY;
  });
}

async function liveFiniteAnimationCount(page: Page): Promise<number> {
  return page.evaluate(() => {
    const card = document.querySelector<HTMLElement>('#stream-region .turn-card.is-live');
    if (!card?.isConnected) return Number.POSITIVE_INFINITY;
    return card.getAnimations({ subtree: true }).filter(a => a.effect?.getComputedTiming().iterations !== Infinity).length;
  });
}

async function holdRun(page: Page): Promise<void> {
  // A wake-up strip arriving from the preview scheduler changes the viewport during the spacer measurements.
  await page.addInitScript(() => { Object.assign(window, { __schedules: [] }); });
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch(), source = await response.text();
    const marker = /switch\s*\(command\)\s*\{/;
    expect(source).toMatch(marker);
    const body = source.replace(marker, `
      if (command === 'send_message' && window.__holdTurnCardRun) {
        session(args.sessionId).status = 'running';
        (messages[args.sessionId] ??= []).push({ id: ++id, sessionId: args.sessionId, role: 'user', content: args.text, createdAt: Date.now() });
        return;
      }
      switch (command) {`);
    await route.fulfill({
      response,
      body: body + `
        window.__holdTurnCardRun = true;
        window.__finishTurnCardRun = (sessionId, text, tool) => {
          if (tool) {
            for (const step of [tool].flat()) {
              messages[sessionId].push({ id: ++id, sessionId, role: 'tool', content: encodeTool(step), createdAt: Date.now() });
            }
            finish(sessionId, text);
            return;
          }
          const task = session(sessionId);
          task.status = 'idle';
          messages[sessionId].push({ id: ++id, sessionId, role: 'assistant', content: text, createdAt: Date.now() });
          emit('agent-event', { sessionId, kind: 'done', text: '' });
        };
      `,
    });
  });
}

test('a tall live trace folds at the reading line with the final reply in view', async ({ page }) => {
  await holdRun(page);
  await page.setViewportSize({ width: 1440, height: 700 });
  const errors = await open(page);
  await expect(page.locator('html')).toHaveAttribute('data-ready', '');
  await page.locator('#prompt').fill('Run a long trace');
  await page.locator('#prompt').press('Enter');

  const live = page.locator('#stream-region .turn-card.is-live');
  await expect(live).toBeVisible();
  await expect(transcript(page).locator('.user-prose', { hasText: 'Run a long trace' })).toBeVisible();
  const tools = Array.from({ length: 30 }, (_, i) => ({
    id: `step-${i}`, name: 'Bash', status: 'completed', input: `echo step-${i}`, output: `step-${i}`,
  }));
  await page.evaluate(tools => {
    const sessionId = document.querySelector<HTMLElement>('.task-item.selected')!.dataset.id;
    for (const tool of tools) (window as any).__previewEmit('agent-event', { sessionId, kind: 'tool', text: '', tool });
  }, tools);
  await expect(live.locator('details.turn-activity[open] [data-tool-key]')).toHaveCount(tools.length);
  await expect.poll(() => liveScrollGap(page)).toBeLessThanOrEqual(1);
  const before = await page.evaluate(() => {
    const scroller = document.querySelector<HTMLElement>('#transcript');
    const card = document.querySelector<HTMLElement>('#stream-region .turn-card.is-live');
    if (!scroller?.isConnected || !card?.isConnected) throw new Error('Expected live card inside #transcript');
    const box = card.getBoundingClientRect();
    return { height: box.height, top: box.top, viewportHeight: scroller.clientHeight, viewportTop: scroller.getBoundingClientRect().top };
  });
  expect(before.height).toBeGreaterThan(2 * before.viewportHeight);
  expect(before.top).toBeLessThan(before.viewportTop);

  const marker = 'Final marker after the tall trace.';
  await page.evaluate(({ marker, tools }) => {
    const sessionId = document.querySelector<HTMLElement>('.task-item.selected')!.dataset.id!;
    (window as any).__finishTurnCardRun(sessionId, marker, tools);
  }, { marker, tools });
  const saved = cards(page).last();
  const reply = saved.locator('.turn-card-reply').getByText(marker, { exact: true });
  await expect(live).toHaveCount(0);
  await expect(reply).toBeVisible();
  await expect(saved.locator('details.turn-activity')).toHaveJSProperty('open', false);
  await expect.poll(() => page.evaluate(() => {
    const scroller = document.querySelector<HTMLElement>('#transcript');
    const card = scroller ? [...scroller.querySelectorAll<HTMLElement>('.turn-card:not(.is-live)')].at(-1) : null;
    const spacer = scroller?.querySelector<HTMLElement>('.transcript-tail-spacer');
    if (!scroller?.isConnected || !card?.isConnected || !spacer?.isConnected) return Number.POSITIVE_INFINITY;
    return card.getAnimations().length + spacer.getAnimations().length;
  })).toBe(0);
  const after = await page.evaluate(() => {
    const scroller = document.querySelector<HTMLElement>('#transcript');
    const card = scroller ? [...scroller.querySelectorAll<HTMLElement>('.turn-card:not(.is-live)')].at(-1) : null;
    const spacer = scroller?.querySelector<HTMLElement>('.transcript-tail-spacer');
    if (!scroller?.isConnected || !card?.isConnected || !spacer?.isConnected) throw new Error('Expected saved card and tail spacer inside #transcript');
    const top = scroller.getBoundingClientRect().top;
    return {
      cardTop: card.getBoundingClientRect().top - top,
      readingLine: parseFloat(getComputedStyle(scroller).scrollPaddingTop) || 0,
      spacerHeight: spacer.getBoundingClientRect().height,
      viewportHeight: scroller.clientHeight,
    };
  });
  expect(after.spacerHeight).toBeLessThanOrEqual(after.viewportHeight);
  expect(after.cardTop).toBeGreaterThanOrEqual(0);
  expect(Math.abs(after.cardTop - after.readingLine)).toBeLessThanOrEqual(2);
  await expect(reply).toBeInViewport();
  expect(errors).toEqual([]);
});

test('shorter saved card handoff keeps tail spacer room and releases its animation timeline', async ({ page }) => {
  await holdRun(page);
  // Tall enough that the shorter saved turn sits just under the viewport height while the live turn overflows it,
  // hitting handOffCard's start = max(0, room + delta) = 0, end = room > 0 path.
  await page.setViewportSize({ width: 1440, height: 1240 });
  const errors = await open(page);
  await expect(page.locator('html')).toHaveAttribute('data-ready', '');
  await page.locator('#prompt').fill('Stream long then save short');
  await page.locator('#prompt').press('Enter');
  const live = page.locator('#stream-region .turn-card.is-live');
  await expect(live).toBeVisible();
  // Fold the live trace first, then grow the reply past any fold tail room so spacerBefore starts cleanly at 0px.
  await liveEvent(page, { kind: 'text', text: 'Starting…\n\n' });
  await expect(live.locator('.turn-card-reply .live-text')).toContainText('Starting…');
  await expect.poll(() => liveFiniteAnimationCount(page)).toBe(0);
  const longText = Array.from({ length: 12 }, (_, i) => `Paragraph ${i + 1}: detailed live output that makes the live card much taller than the saved summary.`).join('\n\n');
  await liveEvent(page, { kind: 'text', text: longText });
  await expect(live.locator('.turn-card-reply .live-text')).toContainText('Paragraph 12:');
  await expect.poll(() => liveFiniteAnimationCount(page)).toBe(0);
  const before = await page.evaluate(() => {
    const scroller = document.querySelector<HTMLElement>('#transcript')!;
    scroller.scrollTop = scroller.scrollHeight;
    const card = document.querySelector<HTMLElement>('#stream-region .turn-card.is-live')!;
    const spacer = scroller.querySelector<HTMLElement>('.transcript-tail-spacer')!;
    const box = card.getBoundingClientRect();
    const captured: { animation: Animation; frames: Keyframe[] }[] = [];
    const origAnimate = spacer.animate.bind(spacer);
    spacer.animate = ((keyframes: Keyframe[] | PropertyIndexedKeyframes | null, options?: number | KeyframeAnimationOptions) => {
      const animation = origAnimate(keyframes, options);
      captured.push({ animation, frames: Array.isArray(keyframes) ? keyframes : [] });
      return animation;
    }) as typeof spacer.animate;
    (window as unknown as { __tailAnims: typeof captured }).__tailAnims = captured;
    return {
      sessionId: document.querySelector<HTMLElement>('.task-item.selected')!.dataset.id!,
      liveHeight: box.height,
      spacerBefore: parseFloat(getComputedStyle(spacer).height),
    };
  });
  expect(before.liveHeight).toBeGreaterThan(220);
  expect(before.spacerBefore).toBe(0);

  await page.evaluate(id => (window as unknown as { __finishTurnCardRun: (id: string, text: string) => void }).__finishTurnCardRun(id, 'Short final reply.'), before.sessionId);
  await expect(page.locator('#stream-region .turn-card')).toHaveCount(0);
  await expect(cards(page)).toHaveCount(3);
  await expect.poll(() => page.evaluate(() => document.querySelector<HTMLElement>('#transcript .transcript-tail-spacer')!.getAnimations().length)).toBe(0);

  const after = await page.evaluate(() => {
    const scroller = document.querySelector<HTMLElement>('#transcript')!;
    const spacer = scroller.querySelector<HTMLElement>('.transcript-tail-spacer')!;
    const saved = [...scroller.querySelectorAll<HTMLElement>('.turn-card:not(.is-live)')].at(-1)!;
    const box = saved.getBoundingClientRect();
    const captured = (window as unknown as { __tailAnims: { animation: Animation; frames: Keyframe[] }[] }).__tailAnims;
    return {
      savedHeight: box.height,
      spacerHeight: parseFloat(getComputedStyle(spacer).height),
      spacerInline: parseFloat(spacer.style.height || '0'),
      animCount: captured.length,
      timelinesNull: captured.every(entry => entry.animation.timeline === null),
      firstFrom: parseFloat(String(captured[0]?.frames[0]?.height ?? '-1')),
      lastTarget: parseFloat(String(captured.at(-1)?.frames.at(-1)?.height ?? '0')),
    };
  });
  expect(after.savedHeight).toBeLessThan(before.liveHeight - 100);
  expect(after.animCount).toBeGreaterThanOrEqual(1);
  // Exercises the exact start = 0, end = room > 0 path where the old falsy tailRoom guard snapped back to 0px.
  expect(after.firstFrom).toBe(0);
  expect(after.lastTarget).toBeGreaterThan(100);
  // Spacer keeps the expected room after the animation finishes instead of snapping back to 0px.
  expect(Math.abs(after.spacerHeight - after.lastTarget)).toBeLessThanOrEqual(2);
  expect(Math.abs(after.spacerInline - after.spacerHeight)).toBeLessThanOrEqual(1);
  // releaseOnEnd clears the timeline reference on every tail spacer animation once finished.
  expect(after.timelinesNull).toBe(true);
  expect(errors).toEqual([]);
});

test('mid-animation notice clearance retargets the tail spacer animation', async ({ page }) => {
  await holdRun(page);
  await page.setViewportSize({ width: 1440, height: 900 });
  const errors = await open(page);
  await expect(page.locator('html')).toHaveAttribute('data-ready', '');
  const longText = Array.from({ length: 10 }, (_, i) => `Paragraph ${i + 1}: live stream body tall enough to create tail room on handoff.`).join('\n\n');

  // Show a dismissible notice mid-animation: the running tail animation must retarget upward immediately.
  await page.locator('#prompt').fill('First shorter handoff');
  await page.locator('#prompt').press('Enter');
  const live = page.locator('#stream-region .turn-card.is-live');
  await expect(live).toBeVisible();
  await liveEvent(page, { kind: 'text', text: longText });
  await expect(live.locator('.turn-card-reply .live-text')).toContainText('Paragraph 10:');
  await expect.poll(() => liveReplyAnimationCount(page)).toBe(0);

  const showResult = await page.evaluate(async () => {
    const scroller = document.querySelector<HTMLElement>('#transcript')!;
    scroller.scrollTop = scroller.scrollHeight;
    const spacer = scroller.querySelector<HTMLElement>('.transcript-tail-spacer')!;
    const toast = document.querySelector<HTMLElement>('#toast')!;
    const sessionId = document.querySelector<HTMLElement>('.task-item.selected')!.dataset.id!;
    const captured: { animation: Animation; frames: Keyframe[] }[] = [];
    const origAnimate = spacer.animate.bind(spacer);
    spacer.animate = ((keyframes: Keyframe[] | PropertyIndexedKeyframes | null, options?: number | KeyframeAnimationOptions) => {
      const animation = origAnimate(keyframes, options);
      captured.push({ animation, frames: Array.isArray(keyframes) ? keyframes : [] });
      return animation;
    }) as typeof spacer.animate;

    (window as unknown as { __finishTurnCardRun: (id: string, text: string) => void }).__finishTurnCardRun(sessionId, 'Short saved reply 1.');
    // Wait for handOffCard to start the tail spacer animation.
    const startedAt = performance.now();
    while (captured.length === 0 && performance.now() - startedAt < 2000) await new Promise(r => requestAnimationFrame(r));
    const initial = captured[0];
    const baseTarget = parseFloat(String(initial.frames.at(-1)?.height ?? '0'));
    // Show a dismissible notice while the animation is still running.
    const runningBeforeNotice = initial.animation.playState === 'running';
    toast.textContent = 'Crash notice shown mid-animation to test clearance retargeting.';
    toast.classList.add('toast-dismissible');
    toast.hidden = false;
    // Let keepToastClear's MutationObserver run.
    await new Promise(r => requestAnimationFrame(r));
    const retargeted = captured[captured.length - 1];
    const retargetedTarget = parseFloat(String(retargeted.frames.at(-1)?.height ?? '0'));
    const initialReleasedMidFlight = initial.animation.playState === 'idle' && initial.animation.timeline === null;
    // Wait for animations to finish.
    const waitAt = performance.now();
    while (spacer.getAnimations().length > 0 && performance.now() - waitAt < 2000) await new Promise(r => requestAnimationFrame(r));
    const finalHeight = parseFloat(getComputedStyle(spacer).height);
    const noticeHeight = toast.getBoundingClientRect().height;
    return {
      runningBeforeNotice,
      capturedCount: captured.length,
      baseTarget,
      retargetedTarget,
      initialReleasedMidFlight,
      allReleased: captured.every(entry => entry.animation.timeline === null),
      finalHeight,
      noticeHeight,
    };
  });
  expect(showResult.runningBeforeNotice).toBe(true);
  expect(showResult.capturedCount).toBeGreaterThanOrEqual(2);
  expect(showResult.initialReleasedMidFlight).toBe(true);
  expect(showResult.noticeHeight).toBeGreaterThan(20);
  expect(showResult.retargetedTarget).toBeGreaterThan(showResult.baseTarget + 20);
  expect(Math.abs(showResult.finalHeight - showResult.retargetedTarget)).toBeLessThanOrEqual(2);
  expect(showResult.allReleased).toBe(true);

  // Dismiss the notice mid-animation: the running tail animation must retarget back down without masking dismissal.
  await page.locator('#prompt').fill('Second shorter handoff');
  await page.locator('#prompt').press('Enter');
  await expect(live).toBeVisible();
  await liveEvent(page, { kind: 'text', text: longText });
  await expect(live.locator('.turn-card-reply .live-text')).toContainText('Paragraph 10:');
  await expect.poll(() => liveReplyAnimationCount(page)).toBe(0);

  const dismissResult = await page.evaluate(async () => {
    const scroller = document.querySelector<HTMLElement>('#transcript')!;
    scroller.scrollTop = scroller.scrollHeight;
    const spacer = scroller.querySelector<HTMLElement>('.transcript-tail-spacer')!;
    const toast = document.querySelector<HTMLElement>('#toast')!;
    const sessionId = document.querySelector<HTMLElement>('.task-item.selected')!.dataset.id!;
    const captured: { animation: Animation; frames: Keyframe[] }[] = [];
    const origAnimate = spacer.animate.bind(spacer);
    spacer.animate = ((keyframes: Keyframe[] | PropertyIndexedKeyframes | null, options?: number | KeyframeAnimationOptions) => {
      const animation = origAnimate(keyframes, options);
      captured.push({ animation, frames: Array.isArray(keyframes) ? keyframes : [] });
      return animation;
    }) as typeof spacer.animate;

    (window as unknown as { __finishTurnCardRun: (id: string, text: string) => void }).__finishTurnCardRun(sessionId, 'Short saved reply 2.');
    const startedAt = performance.now();
    while (captured.length === 0 && performance.now() - startedAt < 2000) await new Promise(r => requestAnimationFrame(r));
    const initial = captured[0];
    const withNoticeTarget = parseFloat(String(initial.frames.at(-1)?.height ?? '0'));
    const runningBeforeDismiss = initial.animation.playState === 'running';
    toast.hidden = true;
    toast.classList.remove('toast-dismissible');
    await new Promise(r => requestAnimationFrame(r));
    const retargeted = captured[captured.length - 1];
    const afterDismissTarget = parseFloat(String(retargeted.frames.at(-1)?.height ?? '0'));
    const initialReleasedMidFlight = initial.animation.playState === 'idle' && initial.animation.timeline === null;
    const waitAt = performance.now();
    while (spacer.getAnimations().length > 0 && performance.now() - waitAt < 2000) await new Promise(r => requestAnimationFrame(r));
    const finalHeight = parseFloat(getComputedStyle(spacer).height);
    return {
      runningBeforeDismiss,
      capturedCount: captured.length,
      withNoticeTarget,
      afterDismissTarget,
      initialReleasedMidFlight,
      allReleased: captured.every(entry => entry.animation.timeline === null),
      finalHeight,
    };
  });
  expect(dismissResult.runningBeforeDismiss).toBe(true);
  expect(dismissResult.capturedCount).toBeGreaterThanOrEqual(2);
  expect(dismissResult.initialReleasedMidFlight).toBe(true);
  expect(dismissResult.afterDismissTarget).toBeLessThan(dismissResult.withNoticeTarget - 20);
  expect(Math.abs(dismissResult.finalHeight - dismissResult.afterDismissTarget)).toBeLessThanOrEqual(2);
  expect(dismissResult.allReleased).toBe(true);
  expect(errors).toEqual([]);
});

test('reduced motion holds the reading line when the saved reply grows past the live card', async ({ page }) => {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await holdRun(page);
  await page.setViewportSize({ width: 1440, height: 700 });
  const errors = await open(page);
  await expect(page.locator('html')).toHaveAttribute('data-ready', '');
  await page.locator('#prompt').fill('Show the final report');
  await page.locator('#prompt').press('Enter');

  const live = page.locator('#stream-region .turn-card.is-live');
  await expect(live).toBeVisible();
  await expect(transcript(page).locator('.user-prose', { hasText: 'Show the final report' })).toBeVisible();
  const draft = Array.from({ length: 40 }, (_, i) => `Draft paragraph ${i + 1}.`).join('\n\n');
  await liveEvent(page, { kind: 'text', text: draft });
  await expect(live.locator('.live-text')).toContainText('Draft paragraph 38.');
  await expect(live.locator('.live-text')).toContainText('Draft paragraph 40.');
  await expect.poll(() => liveScrollGap(page)).toBeLessThanOrEqual(1);
  const before = await page.evaluate(() => {
    const scroller = document.querySelector<HTMLElement>('#transcript');
    const card = document.querySelector<HTMLElement>('#stream-region .turn-card.is-live');
    if (!scroller?.isConnected || !card?.isConnected) throw new Error('Expected live card inside #transcript');
    const line = scroller.getBoundingClientRect().top + parseFloat(getComputedStyle(scroller).scrollPaddingTop);
    const box = card.getBoundingClientRect();
    return { top: box.top, height: box.height, line };
  });
  expect(before.top).toBeLessThan(before.line);

  await page.evaluate(() => {
    const id = document.querySelector<HTMLElement>('.task-item.selected')!.dataset.id;
    const report = Array.from({ length: 64 }, (_, i) => `Report paragraph ${i + 1}.`).join('\n\n');
    (window as any).__finishTurnCardRun(id, report);
  });
  await expect(live).toHaveCount(0);
  const saved = cards(page).last();
  await expect(saved.locator('.turn-card-reply')).toContainText('Report paragraph 64.');
  await expect(saved.locator('details.turn-activity')).toHaveCount(0);
  const after = await page.evaluate(async () => {
    await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    const scroller = document.querySelector<HTMLElement>('#transcript');
    const card = scroller ? [...scroller.querySelectorAll<HTMLElement>('.turn-card:not(.is-live)')].at(-1) : null;
    if (!scroller?.isConnected || !card?.isConnected) throw new Error('Expected saved card inside #transcript');
    return {
      offset: card.getBoundingClientRect().top - scroller.getBoundingClientRect().top - parseFloat(getComputedStyle(scroller).scrollPaddingTop),
      height: card.getBoundingClientRect().height,
      viewportHeight: scroller.clientHeight,
      gap: scroller.scrollHeight - scroller.clientHeight - scroller.scrollTop,
    };
  });
  expect(after.height).toBeGreaterThan(Math.max(before.height, after.viewportHeight));
  expect(Math.abs(after.offset)).toBeLessThanOrEqual(2);
  expect(after.gap).toBeGreaterThan(after.height - after.viewportHeight);
  expect(errors).toEqual([]);
});

test('reduced motion applies tail room and notice clearance changes immediately without animating', async ({ page }) => {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await holdRun(page);
  await page.setViewportSize({ width: 1440, height: 900 });
  const errors = await open(page);
  await expect(page.locator('html')).toHaveAttribute('data-ready', '');
  await page.locator('#prompt').fill('Reduced motion shorter handoff');
  await page.locator('#prompt').press('Enter');
  const live = page.locator('#stream-region .turn-card.is-live');
  await expect(live).toBeVisible();
  const longText = Array.from({ length: 10 }, (_, i) => `Paragraph ${i + 1}: live stream body for reduced-motion tail spacer test.`).join('\n\n');
  await liveEvent(page, { kind: 'text', text: longText });
  await expect(live.locator('.turn-card-reply .live-text')).toContainText('Paragraph 10:');
  const sessionId = await page.evaluate(() => {
    const scroller = document.querySelector<HTMLElement>('#transcript')!;
    scroller.scrollTop = scroller.scrollHeight;
    return document.querySelector<HTMLElement>('.task-item.selected')!.dataset.id!;
  });
  await page.evaluate(id => (window as unknown as { __finishTurnCardRun: (id: string, text: string) => void }).__finishTurnCardRun(id, 'Short reply.'), sessionId);
  await expect(page.locator('#stream-region .turn-card')).toHaveCount(0);
  await expect(cards(page)).toHaveCount(3);
  const result = await page.evaluate(async () => {
    const spacer = document.querySelector<HTMLElement>('#transcript .transcript-tail-spacer')!;
    const toast = document.querySelector<HTMLElement>('#toast')!;
    const animsAfterHandoff = spacer.getAnimations().length;
    const baseHeight = parseFloat(getComputedStyle(spacer).height);
    toast.textContent = 'Reduced motion notice';
    toast.classList.add('toast-dismissible');
    toast.hidden = false;
    await new Promise(r => requestAnimationFrame(r));
    const animsWithNotice = spacer.getAnimations().length;
    const withNoticeHeight = parseFloat(getComputedStyle(spacer).height);
    toast.hidden = true;
    toast.classList.remove('toast-dismissible');
    await new Promise(r => requestAnimationFrame(r));
    const animsAfterDismiss = spacer.getAnimations().length;
    const afterDismissHeight = parseFloat(getComputedStyle(spacer).height);
    return { animsAfterHandoff, baseHeight, animsWithNotice, withNoticeHeight, animsAfterDismiss, afterDismissHeight };
  });
  expect(result.animsAfterHandoff).toBe(0);
  expect(result.baseHeight).toBeGreaterThan(100);
  expect(result.animsWithNotice).toBe(0);
  expect(result.withNoticeHeight).toBeGreaterThan(result.baseHeight + 20);
  expect(result.animsAfterDismiss).toBe(0);
  expect(Math.abs(result.afterDismissHeight - result.baseHeight)).toBeLessThanOrEqual(2);
  expect(errors).toEqual([]);
});
