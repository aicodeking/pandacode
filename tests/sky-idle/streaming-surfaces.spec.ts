import { expect, test, type Page } from '@playwright/test';
import { sky, open, paints, costlyPaint, glass, SURFACES, surfaceAlphas, instrumentSky, park, expectParkedQuiet, expectSilent, streamingAttr, flatFadeOver, maxShadowBlur, openThread, composerLook, flip, composerTransitions, layerPromoters } from '../helpers/sky-idle';

/** Blurs the prompt and waits until its caret is no longer parked and the composer's transitions have settled, so a
 * read of the look at rest never catches the blur half-way. A focused empty prompt idle-parks after 2 s
 * (src/caret-park.ts IDLE_PARK_MS), which blurs it and keeps data-caret-park until it is focused again: a slow step
 * before this (a stream's fade under load) let that park win. Focusing first ends any park, and a blurred prompt
 * arms no idle timer, so nothing can park it afterwards. */
const blurSettled = async (page: Page) => {
  const prompt = page.locator('#prompt');
  await prompt.focus();
  await prompt.blur();
  await expect(prompt).not.toBeFocused();
  await expect(prompt).not.toHaveAttribute('data-caret-park');
  await page.locator('#composer').evaluate(el => Promise.all(el.getAnimations({ subtree: true }).map(a => a.finished.catch(() => undefined))));
};
const flipVisibleStream = (page: Page, running: boolean) => page.evaluate(async on => {
  const root = document.documentElement;
  const composer = document.querySelector('#composer')!;
  // A running tile is a stable input to page-state.ts even if the thread redraws.
  await new Promise<void>(resolve => {
    const observer = new MutationObserver(() => {
      if (root.hasAttribute('data-streaming') !== on) return;
      observer.disconnect();
      resolve();
    });
    observer.observe(root, { attributeFilter: ['data-streaming'] });
    if (on) {
      const tile = Object.assign(document.createElement('section'), { id: 'flat-look-stream', className: 'thread-tile' });
      tile.setAttribute('data-running', '');
      document.querySelector('.work-area')!.append(tile);
    } else document.querySelector('#flat-look-stream')!.remove();
  });
  // Read within the mutation delivery so the short fade cannot finish before the assertion samples it.
  return {
    fade: root.getAttribute('data-flat-fade'),
    running: composer.getAnimations().map(animation => (animation as CSSTransition).transitionProperty).sort(),
  };
}, running);


test('the streaming composer fill is opaque over the sky and fades at both edges', async ({ page }) => {
  await openThread(page);
  await page.locator('#prompt').blur();
  await expect(page.locator('.workspace')).toHaveAttribute('data-scene', 'sky');
  await expect(page.locator('html')).toHaveAttribute('data-ready', /.*/);
  await flatFadeOver(page);
  const fill = () => page.locator('#composer').evaluate(element => {
    const style = getComputedStyle(element);
    const canvas = document.createElement('canvas');
    canvas.width = canvas.height = 1;
    const context = canvas.getContext('2d')!;
    context.fillStyle = style.backgroundColor;
    context.fillRect(0, 0, 1, 1);
    return { alpha: context.getImageData(0, 0, 1, 1).data[3], image: style.backgroundImage };
  });
  const rest = await fill();
  expect(rest.alpha).toBeLessThan(255);
  expect(rest.image).toBe('none');
  const start = await flipVisibleStream(page, true);
  expect(start.running, 'the fill fades to opaque').toContain('background-color');
  await flatFadeOver(page);
  expect(await fill(), 'one opaque background color during streaming').toEqual({ alpha: 255, image: 'none' });
  const end = await flipVisibleStream(page, false);
  expect(end.running, 'the fill fades back to sky glass').toContain('background-color');
  await flatFadeOver(page);
  expect(await fill()).toEqual(rest);
});

test('a streaming run turns the glass solid, and the glass comes back once it ends', async ({ page }) => {
  await open(page);
  await page.evaluate(async () => { await import('/src/progress-pip.ts'); });
  expect(await streamingAttr(page), 'no stream at rest').toBe(false);
  const before = await glass(page);
  const seeThrough = await surfaceAlphas(page);
  expect(before.filter, 'the glass blurs at rest').toContain('blur');
  await page.locator('#transcript').evaluate(node => node.setAttribute('data-running', ''));
  await expect.poll(() => streamingAttr(page)).toBe(true);
  await flatFadeOver(page);
  const streaming = await glass(page);
  expect(streaming.filter, 'no blur while streaming').toBe('none');
  expect(streaming.background, 'the solid reduced-transparency fill').toBe(streaming.solid);
  expect(streaming.blurred, 'elements still blurring their backdrop').toBe(0);
  const opaque = await surfaceAlphas(page);
  for (const spec of SURFACES) expect(opaque[spec], `${spec} takes a solid fill while streaming`).toBe(1);
  // Streaming is not costly paint: the governor keeps its own verdict.
  expect(await costlyPaint(page)).toBe(false);
  await page.locator('#transcript').evaluate(node => node.removeAttribute('data-running'));
  await expect.poll(() => streamingAttr(page)).toBe(false);
  await flatFadeOver(page);
  const back = await glass(page);
  expect(back.filter).toContain('blur');
  expect(back.background).toBe(before.background);
  expect(await surfaceAlphas(page)).toEqual(seeThrough);
});

test('one background run keeps glass, a crowded stream or a visible running tile flattens it', async ({ page }) => {
  await open(page);
  expect(await streamingAttr(page), 'no stream at rest').toBe(false);
  const publish = (count: number) => page.evaluate(async total => {
    (await import('/src/scenes/page-state.ts')).setPageStreamCount(total);
  }, count);
  await publish(1);
  expect(await streamingAttr(page), 'a background-only stream keeps the glass').toBe(false);
  expect((await glass(page)).filter, 'the glass still blurs').toContain('blur');
  await publish(2);
  await expect.poll(() => streamingAttr(page)).toBe(true);
  await flatFadeOver(page);
  expect((await glass(page)).filter, 'two background runs flatten glass').toBe('none');
  await publish(1);
  await expect.poll(() => streamingAttr(page)).toBe(false);
  await flatFadeOver(page);
  expect((await glass(page)).filter, 'one background run restores glass').toContain('blur');
  // A running tile in the work area is on screen.
  await page.evaluate(() => {
    const tile = Object.assign(document.createElement('section'), { id: 'tile-probe', className: 'thread-tile' });
    document.querySelector('.work-area')!.append(tile);
  });
  await page.evaluate(() => new Promise(requestAnimationFrame));
  expect(await streamingAttr(page), 'an idle tile streams nothing').toBe(false);
  await page.locator('#tile-probe').evaluate(node => node.setAttribute('data-running', ''));
  await expect.poll(() => streamingAttr(page)).toBe(true);
  // Settings covers the pane: nothing streams on screen.
  await page.locator('.workspace').evaluate(node => node.classList.add('settings-open'));
  await expect.poll(() => streamingAttr(page)).toBe(false);
  await page.locator('.workspace').evaluate(node => node.classList.remove('settings-open'));
  await expect.poll(() => streamingAttr(page)).toBe(true);
  await page.locator('#tile-probe').evaluate(node => node.remove());
  await expect.poll(() => streamingAttr(page)).toBe(false);
});

test('a hidden window holds the working pulses; a blurred but visible one keeps them running', async ({ page }) => {
  await open(page);
  const state = () => page.evaluate(() => {
    let dot = document.querySelector('#pulse-probe');
    if (!dot) {
      document.querySelector('#navigation')!.insertAdjacentHTML('beforeend',
        '<div class="task-item task-oneline"><div class="task-line"><span id="pulse-probe" class="task-indicator running"></span></div></div>');
      dot = document.querySelector('#pulse-probe')!;
    }
    const style = getComputedStyle(dot, '::before');
    return { name: style.animationName, play: style.animationPlayState, inactive: document.documentElement.hasAttribute('data-window-inactive') };
  });
  expect(await state()).toEqual({ name: 'state-pulse', play: 'running', inactive: false });
  // Blurred but still visible: the spinner keeps animating.
  await page.evaluate(() => window.dispatchEvent(new Event('blur')));
  expect(await state()).toEqual({ name: 'state-pulse', play: 'running', inactive: false });
  // Hidden (minimised, another Space): it holds its frame, and showing the window again brings it back.
  const hide = (hidden: boolean) => page.evaluate(value => {
    Object.defineProperty(document, 'hidden', { configurable: true, get: () => value });
    document.dispatchEvent(new Event('visibilitychange'));
  }, hidden);
  await hide(true);
  expect(await state()).toEqual({ name: 'state-pulse', play: 'paused', inactive: true });
  await hide(false);
  expect(await state()).toEqual({ name: 'state-pulse', play: 'running', inactive: false });
  await page.evaluate(() => window.dispatchEvent(new Event('focus')));
  expect(await state()).toEqual({ name: 'state-pulse', play: 'running', inactive: false });
});

test('a running indicator keeps its pulse while streaming, and drops it under idle shed (styles.css) or reduced motion', async ({ page }) => {
  await open(page);
  // Sampled synchronously, so page-state.ts cannot rewrite the attributes in between.
  const sample = () => page.evaluate(() => {
    document.querySelector('#navigation')!.insertAdjacentHTML('beforeend',
      '<div class="task-item task-oneline"><div class="task-line"><span id="pulse-one" class="task-indicator running"></span></div></div>'
      + '<div class="task-item"><div class="task-line"><span id="pulse-two" class="task-indicator running"></span></div></div>');
    document.body.insertAdjacentHTML('beforeend', '<span id="pulse-bare" class="task-indicator running"></span>');
    const root = document.documentElement;
    // [bare dot, one-line dot, one-line ::before content, two-line ::before]
    const read = () => {
      const [one, two, bare] = ['#pulse-one', '#pulse-two', '#pulse-bare'].map(id => document.querySelector(id)!);
      return [getComputedStyle(bare).animationName, getComputedStyle(one).animationName,
        getComputedStyle(one, '::before').content, getComputedStyle(two, '::before').animationName];
    };
    const had = ['data-streaming', 'data-idle-shed'].map(name => root.getAttribute(name));
    const set = (streaming: boolean, shed: boolean) => {
      root.toggleAttribute('data-streaming', streaming);
      root.toggleAttribute('data-idle-shed', shed);
      return read();
    };
    const out = { streaming: set(true, false), shed: set(true, true) };
    ['data-streaming', 'data-idle-shed'].forEach((name, i) => had[i] === null ? root.removeAttribute(name) : root.setAttribute(name, had[i]!));
    document.querySelectorAll('#pulse-one,#pulse-two,#pulse-bare').forEach(node => (node.closest('.task-item') ?? node).remove());
    return out;
  });
  const pulse = 'state-pulse';
  const still = ['none', 'none', 'none', 'none'];
  // Streaming: every running indicator pulses; the one-line dot pulses itself with no masked ::before.
  expect(await sample()).toEqual({ streaming: [pulse, pulse, 'none', pulse], shed: still });
  await page.emulateMedia({ reducedMotion: 'reduce' });
  expect(await sample()).toEqual({ streaming: still, shed: still });
  await page.emulateMedia({ reducedMotion: 'no-preference' });
  // A hidden window pauses the streaming pulse.
  expect(await page.evaluate(() => {
    const root = document.documentElement;
    document.body.insertAdjacentHTML('beforeend', '<span id="pulse-bare" class="task-indicator running"></span>');
    root.setAttribute('data-streaming', ''); root.setAttribute('data-window-inactive', '');
    const play = getComputedStyle(document.querySelector('#pulse-bare')!).animationPlayState;
    root.removeAttribute('data-streaming'); root.removeAttribute('data-window-inactive');
    document.querySelector('#pulse-bare')!.remove();
    return play;
  })).toBe('paused');
});

test('the flat-look fade keeps button press feedback and the inspector thumb slide', async ({ page }) => {
  await open(page);
  const properties = await page.evaluate(() => {
    const button = Object.assign(document.createElement('button'), { className: 'ds-btn', textContent: 'Probe' });
    const tabs = Object.assign(document.createElement('div'), { className: 'inspector-tabs' });
    tabs.setAttribute('data-segmented', '');
    tabs.setAttribute('data-segment-ready', '');
    const thumb = Object.assign(document.createElement('span'), { className: 'segment-thumb' });
    tabs.append(thumb);
    document.body.append(button, tabs);
    document.documentElement.setAttribute('data-flat-fade', '');
    const split = (element: HTMLElement) => getComputedStyle(element).transitionProperty.split(',').map(name => name.trim());
    const value = { button: split(button), thumb: split(thumb) };
    document.documentElement.removeAttribute('data-flat-fade');
    button.remove(); tabs.remove();
    return value;
  });
  expect(properties.button).toEqual(expect.arrayContaining(['box-shadow', 'background-color', 'scale']));
  expect(properties.thumb).toEqual(expect.arrayContaining(['translate', 'box-shadow']));
});

test('an idle window paints nothing once the sky has parked', async ({ page }) => {
  test.setTimeout(30_000);
  await instrumentSky(page);
  await page.goto('/?sky=12:00&scene=sky');
  await expect(page.locator('#transcript .message').first()).toBeVisible({ timeout: 10_000 });
  await expectParkedQuiet(page);
  await expectSilent(page, 1500);
  expect(await page.evaluate(() => document.documentElement.hasAttribute('data-streaming')), 'no stream at rest').toBe(false);
});

test('a streaming run keeps only hairlines on the panels, turn cards and composer, and the soft shadows come back', async ({ page }) => {
  await openThread(page);
  // The sky's composer edge (an inset hairline) lands with the scene: read the look at rest only once it is there.
  await expect(page.locator('.workspace')).toHaveAttribute('data-scene', 'sky');
  await page.locator('#transcript').evaluate(node => {
    const card = Object.assign(document.createElement('div'), { id: 'turn-card-probe', className: 'turn-card' });
    node.append(card);
    // The reply's cards: a tool result, changed files, an approval and an agent question.
    for (const [id, className] of [['tool-card-probe', 'tool-trace-card'], ['changes-probe', 'turn-changes'], ['approval-probe', 'approval-bar'], ['agent-input-probe', 'agent-input']]) {
      node.append(Object.assign(document.createElement('div'), { id, className }));
    }
  });
  // Use a real stream marker so sidebar redraws cannot fight a pinned root attribute.
  const pinStreaming = (on: boolean) => flipVisibleStream(page, on);
  const composer = page.locator('#composer');
  const composerShadow = () => composer.evaluate(el => getComputedStyle(el).boxShadow);
  await blurSettled(page);
  await expect.poll(() => maxShadowBlur(page, '#composer'), 'the composer has its soft shadow at rest, its caret not parked').toBeGreaterThan(0);
  const restShadow = await composerShadow();
  const targets = ['.workspace>.main-pane', '#turn-card-probe', '#composer', '.composer-input', '#tool-card-probe', '#changes-probe', '#approval-probe', '#agent-input-probe', '.action-dock'];
  const rest = await Promise.all(targets.map(sel => maxShadowBlur(page, sel)));
  expect(rest[1], 'a turn card keeps its soft shadow at rest').toBeGreaterThan(0);
  for (const [i, sel] of targets.entries()) {
    if (sel === '.composer-input') expect(rest[i], 'only the outer composer casts a soft shadow at rest').toBe(0);
    else if (sel !== '.workspace>.main-pane') expect(rest[i], `${sel} has a soft shadow at rest`).toBeGreaterThan(0);
  }
  const editor = page.locator('.composer-input');
  await expect(editor).toHaveCSS('border-width', '1px');
  await expect(editor).toHaveCSS('border-style', 'solid');
  const edgeAlpha = await editor.evaluate(el => {
    const style = getComputedStyle(el);
    const context = document.createElement('canvas').getContext('2d')!;
    return [style.borderTopColor, style.borderRightColor, style.borderBottomColor, style.borderLeftColor].map((color, x) => {
      context.fillStyle = color;
      context.fillRect(x, 0, 1, 1);
      return context.getImageData(x, 0, 1, 1).data[3];
    });
  });
  expect(Math.min(...edgeAlpha), 'the editor has a visible hairline on every side at rest').toBeGreaterThan(0);
  // The CSS alone: page-state.ts sets the attribute from a run (the spec above covers that wiring).
  await pinStreaming(true);
  await flatFadeOver(page);
  for (const sel of targets) expect(await maxShadowBlur(page, sel), `${sel} carries no blurred shadow while streaming`).toBe(0);
  expect(await page.locator('.action-dock').evaluate(el => getComputedStyle(el).boxShadow), 'the dock keeps its hairline').toContain('inset');
  expect(await editor.evaluate(el => getComputedStyle(el).transitionProperty), 'the input never eases its shadow').not.toContain('box-shadow');
  // Nothing on screen in the workspace keeps a blurred shadow (a pseudo-element included) while a stream paints.
  const blurred = await page.evaluate(() => {
    const blurOf = (value: string) => value === 'none' ? 0 : Math.max(0, ...value.split(/,(?![^(]*\))/).map(layer => parseFloat((layer.replace(/[a-z-]+\([^)]*\)/gi, ' ').match(/-?[\d.]+px/g) ?? [])[2] ?? '0')));
    const found: string[] = [];
    for (const el of document.querySelectorAll<HTMLElement>('.workspace *')) {
      if (!el.checkVisibility()) continue;
      for (const pseudo of [null, '::before', '::after'] as const) {
        if (blurOf(getComputedStyle(el, pseudo).boxShadow) > 0) found.push(`${el.tagName.toLowerCase()}.${[...el.classList].join('.')}${pseudo ?? ''}`);
      }
    }
    return found;
  });
  expect(blurred, 'no blurred shadow in the workspace while streaming').toEqual([]);
  const border = await composer.evaluate(el => getComputedStyle(el).borderColor);
  const shadow = await composerShadow();
  expect(shadow.match(/\binset\b/g), 'streaming preserves the scene’s composer edge').toEqual(restShadow.match(/\binset\b/g));
  await page.locator('#prompt').focus();
  await expect(composer).toHaveCSS('border-color', border);
  await expect(composer).toHaveCSS('box-shadow', shadow);
  // Blur first: the off edge waits out page-state's hold, long enough for a focused prompt to idle-park its caret.
  await blurSettled(page);
  await pinStreaming(false);
  await flatFadeOver(page);
  await expect.poll(() => Promise.all(targets.map(sel => maxShadowBlur(page, sel))), 'the look at rest comes back').toEqual(rest);
});

for (const mode of ['sky', 'no scene', 'sky while streaming'] as const) {
  test(`a parked prompt restores the focused composer look when shown (${mode})`, async ({ page }) => {
    await openThread(page);
    // Visibility changes resync the sky, so hold the no-scene CSS state throughout this comparison.
    if (mode === 'no scene') await page.locator('.workspace').evaluate(el => {
      const clearScene = () => { if (el.hasAttribute('data-scene')) el.removeAttribute('data-scene'); };
      clearScene();
      new MutationObserver(clearScene).observe(el, { attributeFilter: ['data-scene'] });
    });
    else await expect(page.locator('.workspace')).toHaveAttribute('data-scene', 'sky');
    if (mode === 'sky while streaming') {
      await flipVisibleStream(page, true);
      await flatFadeOver(page);
    }
    // Compare the final styles without waiting for the focus transition.
    await page.addStyleTag({ content: '*,*::before,*::after{transition:none!important}' });
    const prompt = page.locator('#prompt');
    const setHidden = (hidden: boolean) => page.evaluate(value => {
      Object.defineProperty(document, 'hidden', { configurable: true, get: () => value });
      document.dispatchEvent(new Event('visibilitychange'));
    }, hidden);
    await blurSettled(page);
    const unfocused = await composerLook(page);
    await prompt.click();
    await expect(prompt).toBeFocused();
    const focused = await composerLook(page);
    await setHidden(true);
    await expect(prompt).toHaveAttribute('data-idle-ready', '1');
    await expect(prompt).not.toBeFocused();
    await expect.poll(() => composerLook(page), 'the hidden park looks unfocused').toEqual(unfocused);
    await setHidden(false);
    await expect(prompt).toBeFocused();
    await expect.poll(() => composerLook(page), 'the focused look returns').toEqual(focused);
    // Showing the window also restores the keyboard focus ring.
    await page.keyboard.press('a');
    await page.keyboard.press('Backspace');
    await page.evaluate(() => { document.documentElement.dataset.keyboardFocus = ''; });
    const ring = await composerLook(page);
    expect(ring.input.border, 'the keyboard ring shows').not.toBe(focused.input.border);
    await setHidden(true);
    await expect(prompt).toHaveAttribute('data-idle-ready', '1');
    await setHidden(false);
    await expect(prompt).toBeFocused();
    await expect(prompt).not.toHaveAttribute('data-idle-ready');
    await expect.poll(() => composerLook(page), 'the keyboard ring returns').toEqual(ring);
  });
}

test('the streaming flat look cross-fades at its edges and holds still in between', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('pandacode.sky.still', '1'));
  await openThread(page);
  await expect(page.locator('html')).toHaveAttribute('data-ready', /.*/);
  await page.locator('#prompt').blur();
  // The sky can already have disabled blur. The stream still changes the shadow on both edges.
  await page.locator('html').evaluate(root => root.setAttribute('data-costly-paint', ''));
  await flatFadeOver(page);
  expect(await costlyPaint(page)).toBe(true);
  const start = await flipVisibleStream(page, true);
  expect(start.fade, 'the glass is already flat: only the shadows fade').toBe('shadow');
  expect(start.running, 'the shadow fades out instead of snapping').toContain('box-shadow');
  await expect(page.locator('html')).not.toHaveAttribute('data-flat-fade');
  await expect.poll(() => composerTransitions(page)).toEqual([]);
  // Mid-stream changes (focus rings) swap without easing.
  await page.locator('#prompt').focus();
  expect(await composerTransitions(page), 'nothing eases a shadow mid-stream').not.toContain('box-shadow');
  await page.locator('#prompt').blur();
  const end = await flipVisibleStream(page, false);
  expect(end.fade, 'costly paint keeps the glass flat: only the shadows fade').toBe('shadow');
  expect(end.running, 'the soft shadow fades back').toContain('box-shadow');
  await expect(page.locator('html')).not.toHaveAttribute('data-flat-fade');
});

// Only a hidden window skips the fade (no frames paint). An unfocused but visible window still fades: see the flicker guards below.
for (const away of ['hidden'] as const) {
  test(`the flat-look fade skips both edges while ${away} and cancels an existing fade`, async ({ page }) => {
    await openThread(page);
    await page.locator('#prompt').blur();
    await page.evaluate(() => Object.defineProperty(document, 'hasFocus', { configurable: true, value: () => true }));
    const start = await flipVisibleStream(page, true);
    expect(start.fade).toBe('in');
    await page.evaluate(mode => {
      if (mode === 'hidden') Object.defineProperty(document, 'hidden', { configurable: true, value: true });
      document.dispatchEvent(new Event('visibilitychange'));
      window.dispatchEvent(new Event('blur'));
    }, away);
    await expect(page.locator('html')).not.toHaveAttribute('data-flat-fade');
    expect(await composerTransitions(page), 'away cancels the active shadow fade').not.toContain('box-shadow');
    const end = await flipVisibleStream(page, false);
    expect(end.fade).toBeNull();
    expect(end.running).not.toContain('box-shadow');
    const restart = await flipVisibleStream(page, true);
    expect(restart.fade).toBeNull();
    expect(restart.running).not.toContain('box-shadow');
  });
}

test('reduced motion keeps the instant flat-look swap', async ({ page }) => {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await openThread(page);
  await expect(page.locator('html')).toHaveAttribute('data-ready', /.*/);
  await page.locator('#prompt').blur();
  const start = await flip(page, true);
  expect(start.running).not.toContain('box-shadow');
  const end = await flip(page, false);
  expect(end.running).not.toContain('box-shadow');
});

test('while streaming and typing, nothing but the composer, transcript and sky asks for a compositing layer', async ({ page }) => {
  await openThread(page);
  await page.locator('#transcript').evaluate(node => node.setAttribute('data-running', ''));
  await expect.poll(() => streamingAttr(page)).toBe(true);
  // The blur holds through the fade-in (motion.css "Blur order"): read the steady streaming state.
  await flatFadeOver(page);
  await page.locator('#prompt').focus();
  await page.keyboard.type('typing while a stream paints');
  expect(await layerPromoters(page), 'will-change, backdrop filters or 3D transforms while streaming').toEqual([]);
  // The hidden voice waveform is out of the tree, so its canvas holds no layer in the composer.
  expect(await page.locator('.voice-wave-canvas').evaluate(el => getComputedStyle(el).display)).toBe('none');
});

test('outside streaming, hidden row actions and the idle voice waveform hold no layer, and come back when shown', async ({ page }) => {
  await openThread(page);
  expect(await streamingAttr(page), 'no stream at rest').toBe(false);
  // Sidebar row actions (sidebar-tree.css): no backdrop blur while hidden, the frost once the row is hovered.
  const rows = page.locator('#navigation .task-row');
  await expect(rows.first()).toBeVisible();
  await page.mouse.move(700, 470);
  const frosted = () => page.evaluate(() => [...document.querySelectorAll<HTMLElement>('#navigation .task-row>.task-actions')]
    .filter(el => (getComputedStyle(el).backdropFilter || getComputedStyle(el).getPropertyValue('-webkit-backdrop-filter') || 'none') !== 'none').length);
  expect(await page.locator('#navigation .task-row>.task-actions').count(), 'rows with actions').toBeGreaterThan(0);
  expect(await frosted(), 'hidden row actions blur nothing').toBe(0);
  const row = rows.first();
  await row.hover();
  await expect.poll(() => row.locator('>.task-actions').evaluate(el => getComputedStyle(el).backdropFilter || getComputedStyle(el).getPropertyValue('-webkit-backdrop-filter')), 'the hovered row keeps its frost').toContain('blur');
  expect(await frosted(), 'only the hovered row').toBe(1);
  await page.mouse.move(700, 470);
  await expect.poll(frosted).toBe(0);
  // The voice waveform canvas (voice-wave-canvas.ts) is out of the tree until dictation records, then shown at full opacity.
  const canvas = page.locator('.voice-wave-canvas');
  expect(await canvas.evaluate(el => getComputedStyle(el).display), 'no canvas layer while idle').toBe('none');
  await page.locator('#composer').evaluate(el => el.setAttribute('data-voice-recording', ''));
  await expect(canvas).toHaveCSS('opacity', '1');
  expect(await canvas.evaluate(el => getComputedStyle(el).display)).not.toBe('none');
  await page.locator('#composer').evaluate(el => el.removeAttribute('data-voice-recording'));
  await expect.poll(() => canvas.evaluate(el => getComputedStyle(el).display), 'it leaves once its fade ends').toBe('none');
});


/* UI flicker guards (0.3.179 report): an idle memory shed must not change the look, data-streaming must not flap as
 * stream counts cross the threshold, and the flat look's edges always cross-fade (the blur switches under an opaque fill). */

const settle = (page: Page) => page.locator('#composer').evaluate(el =>
  Promise.all(el.getAnimations({ subtree: true }).map(a => a.finished.catch(() => undefined))));

const look = (page: Page) => page.evaluate(() => {
  const read = (selector: string) => {
    const style = getComputedStyle(document.querySelector(selector)!);
    return { shadow: style.boxShadow, fill: style.backgroundColor, blur: style.backdropFilter || style.getPropertyValue('-webkit-backdrop-filter') };
  };
  return { pane: read('.workspace>.main-pane'), composer: read('#composer'), input: read('.composer-input') };
});

const frames = (page: Page, count: number) => page.evaluate(async n => {
  for (let i = 0; i < n; i++) await new Promise(requestAnimationFrame);
}, count);

test('an idle memory shed changes nothing on screen', async ({ page }) => {
  await openThread(page);
  await expect(page.locator('.workspace')).toHaveAttribute('data-scene', 'sky');
  await page.locator('#prompt').blur();
  await flatFadeOver(page);
  await settle(page);
  const before = await look(page);
  await page.evaluate(() => window.dispatchEvent(new Event('pandacode:memory-shed')));
  await expect(page.locator('html'), 'the shed ran').toHaveAttribute('data-idle-shed', '');
  await frames(page, 2);
  expect(await look(page)).toEqual(before);
});

test('data-streaming turns on at once and off only after the condition has held false', async ({ page }) => {
  await openThread(page);
  await expect(page.locator('html')).not.toHaveAttribute('data-streaming');
  const result = await page.evaluate(async () => {
    const root = document.documentElement;
    const edges: { on: boolean; at: number }[] = [];
    new MutationObserver(() => {
      const on = root.hasAttribute('data-streaming');
      if (edges.at(-1)?.on !== on) edges.push({ on, at: performance.now() });
    }).observe(root, { attributeFilter: ['data-streaming'] });
    const wait = (ms: number) => new Promise(resolve => setTimeout(resolve, ms));
    const area = document.querySelector('.work-area')!;
    let lastOff = 0;
    for (let i = 0; i < 4; i++) {
      const tile = Object.assign(document.createElement('section'), { className: 'thread-tile flap-probe' });
      tile.setAttribute('data-running', '');
      area.append(tile);
      await wait(100);
      tile.remove();
      lastOff = performance.now();
      await wait(100);
    }
    await new Promise<void>(resolve => {
      const done = () => root.hasAttribute('data-streaming') ? setTimeout(done, 50) : resolve();
      done();
    });
    return { edges: edges.map(edge => edge.on), held: edges.length > 1 ? edges[1].at - lastOff : -1 };
  });
  expect(result.edges).toEqual([true, false]);
  expect(result.held).toBeGreaterThanOrEqual(1400);
});

test('the flat look fades back even with a running sidebar task in an unfocused window, and the blur switches under an opaque fill', async ({ page }) => {
  await openThread(page);
  await page.locator('#prompt').blur();
  await page.evaluate(() => {
    document.querySelector('#navigation')!.insertAdjacentHTML('beforeend', '<span class="task-indicator running"></span>');
    document.body.insertAdjacentHTML('beforeend', '<div id="blur-probe" class="floating-menu">Probe</div>');
    Object.defineProperty(document, 'hasFocus', { configurable: true, value: () => false });
  });
  const flip = (on: boolean) => page.evaluate(async running => {
    const root = document.documentElement;
    const probe = document.querySelector('#blur-probe')!;
    const blur = () => { const s = getComputedStyle(probe); return s.backdropFilter || s.getPropertyValue('-webkit-backdrop-filter'); };
    await new Promise<void>(resolve => {
      const observer = new MutationObserver(() => {
        if (root.hasAttribute('data-streaming') !== running) return;
        observer.disconnect();
        resolve();
      });
      observer.observe(root, { attributeFilter: ['data-streaming'] });
      if (running) {
        const tile = Object.assign(document.createElement('section'), { id: 'fade-probe', className: 'thread-tile' });
        tile.setAttribute('data-running', '');
        document.querySelector('.work-area')!.append(tile);
      } else document.querySelector('#fade-probe')!.remove();
    });
    await Promise.resolve();
    return {
      fade: root.getAttribute('data-flat-fade'),
      blur: blur(),
      running: document.querySelector('#composer')!.getAnimations().map(a => (a as CSSTransition).transitionProperty).sort(),
    };
  }, on);
  const blurNow = () => page.locator('#blur-probe').evaluate(el => getComputedStyle(el).backdropFilter || getComputedStyle(el).getPropertyValue('-webkit-backdrop-filter'));
  const start = await flip(true);
  expect(start.fade).toBe('in');
  expect(start.blur, 'the blur holds while the fill fades to opaque').toContain('blur');
  await flatFadeOver(page);
  expect(await blurNow(), 'the blur drops once the fill is opaque').toBe('none');
  const end = await flip(false);
  expect(end.fade, 'the restore fades').toBe('out');
  expect(end.running).toContain('box-shadow');
  expect(end.blur, 'the blur returns under the opaque fill as it starts to fade').toContain('blur');
  await flatFadeOver(page);
});

test('a stream starting or ending under costly paint never brings the backdrop blur back', async ({ page }) => {
  await openThread(page);
  await page.locator('#prompt').blur();
  const blurs = () => page.evaluate(() => ['#costly-menu', '#costly-scrim'].map(sel => {
    const s = getComputedStyle(document.querySelector(sel)!);
    return s.backdropFilter || s.getPropertyValue('-webkit-backdrop-filter');
  }));
  await page.evaluate(() => document.body.insertAdjacentHTML('beforeend', '<div id="costly-menu" class="floating-menu">Probe</div><div id="costly-scrim" class="dialog-scrim"></div>'));
  for (const blur of await blurs()) expect(blur, 'both probes are glass at rest').toContain('blur');
  await page.locator('html').evaluate(root => root.setAttribute('data-costly-paint', ''));
  await flatFadeOver(page);
  expect(await blurs()).toEqual(['none', 'none']);
  for (const running of [true, false]) {
    // Sample in every mutation delivery for the stream and fade attributes, and on every frame until the fade is over.
    const { seen, fades } = await page.evaluate(on => {
      const root = document.documentElement;
      const probes = ['#costly-menu', '#costly-scrim'].map(sel => document.querySelector(sel)!);
      const seen: string[] = [], fades: (string | null)[] = [];
      const sample = (when: string) => {
        for (const el of probes) {
          const s = getComputedStyle(el), blur = s.backdropFilter || s.getPropertyValue('-webkit-backdrop-filter');
          if (blur && blur !== 'none') seen.push(`${when} #${el.id}: ${blur}`);
        }
      };
      const observer = new MutationObserver(records => {
        for (const record of records) if (record.attributeName === 'data-flat-fade') fades.push(root.getAttribute('data-flat-fade'));
        sample(`mutation (fade ${root.getAttribute('data-flat-fade')})`);
      });
      observer.observe(root, { attributeFilter: ['data-streaming', 'data-flat-fade'] });
      if (on) {
        const tile = Object.assign(document.createElement('section'), { id: 'costly-stream', className: 'thread-tile' });
        tile.setAttribute('data-running', '');
        document.querySelector('.work-area')!.append(tile);
      } else document.querySelector('#costly-stream')!.remove();
      return new Promise<{ seen: string[]; fades: (string | null)[] }>(resolve => {
        const frame = () => {
          sample('frame');
          if (root.hasAttribute('data-streaming') === on && fades.length && !root.hasAttribute('data-flat-fade')) {
            observer.disconnect();
            resolve({ seen, fades });
          } else requestAnimationFrame(frame);
        };
        requestAnimationFrame(frame);
      });
    }, running);
    expect(fades[0], `the ${running ? 'start' : 'end'} still fades the shadow`).not.toBeNull();
    expect(seen, `no blur at the ${running ? 'start' : 'end'} of a stream under costly paint`).toEqual([]);
  }
  expect(await blurs()).toEqual(['none', 'none']);
});

test('an idle memory shed leaves a running sidebar task looking the same', async ({ page }) => {
  await openThread(page);
  await page.addStyleTag({ content: '*,*::before,*::after{animation:none!important;transition:none!important}' });
  await page.evaluate(() => document.querySelector('.sidebar')!.insertAdjacentHTML('beforeend',
    '<div class="task-item task-oneline" id="shed-row"><div class="task-line"><span class="task-indicator running" aria-label="Running"></span></div></div>'));
  const look = () => page.evaluate(() => {
    const indicator = document.querySelector('#shed-row .task-indicator')!;
    const read = (pseudo: string | null) => {
      const s = getComputedStyle(indicator, pseudo);
      return [s.content, s.backgroundColor, s.maskImage || s.getPropertyValue('-webkit-mask-image'), s.width, s.height, s.boxShadow, s.opacity, s.visibility].join(' | ');
    };
    return { indicator: read(null), ring: read('::before') };
  });
  for (const streaming of [false, true]) {
    await page.locator('html').evaluate((root, on) => root.toggleAttribute('data-streaming', on), streaming);
    const awake = await look();
    await page.locator('html').evaluate(root => root.setAttribute('data-idle-shed', ''));
    expect(await look(), `idle shed changes nothing${streaming ? ' while streaming' : ''}`).toEqual(awake);
    await page.locator('html').evaluate(root => root.removeAttribute('data-idle-shed'));
  }
});

// A stream edge that lands while costly paint's own fade is running keeps that fade (src/flat-look-fade.ts): restarting
// it as 'shadow' would drop the blur (held only through data-flat-fade="in") while the fill is still see-through.
// Each case flips its attributes in one task, so the 200 ms fade timer cannot fire in between: no sleeps.
for (const edges of [['start'], ['start', 'end']] as const) {
  test(`a stream ${edges.join(' and ')} inside costly paint's fade keeps the fade 'in' and the blur held`, async ({ page }) => {
    await openThread(page);
    await page.locator('#prompt').blur();
    await page.evaluate(() => document.body.insertAdjacentHTML('beforeend', '<div id="fade-menu" class="floating-menu">Probe</div><div id="fade-scrim" class="dialog-scrim"></div>'));
    const { fades, samples } = await page.evaluate(async steps => {
      const root = document.documentElement;
      const probes = ['#fade-menu', '#fade-scrim'].map(sel => document.querySelector(sel)!);
      const fades: (string | null)[] = [], samples: { when: string; fade: string | null; blur: string }[] = [];
      const sample = (when: string) => {
        for (const el of probes) {
          const s = getComputedStyle(el);
          samples.push({ when: `${when} #${el.id}`, fade: root.getAttribute('data-flat-fade'), blur: s.backdropFilter || s.getPropertyValue('-webkit-backdrop-filter') });
        }
      };
      const observer = new MutationObserver(records => {
        for (const record of records) if (record.attributeName === 'data-flat-fade') fades.push(root.getAttribute('data-flat-fade'));
        sample('mutation');
      });
      observer.observe(root, { attributeFilter: ['data-streaming', 'data-costly-paint', 'data-flat-fade'] });
      root.setAttribute('data-costly-paint', '');
      await Promise.resolve();
      for (const step of steps) {
        root.toggleAttribute('data-streaming', step === 'start');
        await Promise.resolve();
      }
      return new Promise<{ fades: (string | null)[]; samples: typeof samples }>(resolve => {
        const frame = () => {
          sample('frame');
          if (root.hasAttribute('data-flat-fade')) { requestAnimationFrame(frame); return; }
          observer.disconnect();
          resolve({ fades, samples });
        };
        requestAnimationFrame(frame);
      });
    }, edges);
    expect(fades, 'one fade: in, then its end').toEqual(['in', null]);
    const faded = samples.filter(s => s.fade !== null);
    expect(faded.length).toBeGreaterThan(0);
    expect(faded.filter(s => s.fade !== 'in' || s.blur === 'none' || !s.blur), 'the blur holds until the fade ends').toEqual([]);
  });
}
