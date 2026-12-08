import { expect, test } from '@playwright/test';
import { readFileSync } from 'node:fs';
import { contrast, type Rgb } from '../src/color';
import { vsixTokens, type VsixTheme } from '../src/palette-core';
import { flatFadeOver, openThread, streamingAttr } from './helpers/sky-idle';

const themes: VsixTheme[] = JSON.parse(readFileSync(new URL('./fixtures/vscode-themes.json', import.meta.url), 'utf8'));

test('Increase Contrast keeps the approval-bar --text border and toast var(--bg) fill while streaming', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('pandacode.theme', 'light'));
  await page.emulateMedia({ contrast: 'more' });
  await openThread(page);
  await page.evaluate(() => {
    const bar = Object.assign(document.createElement('div'), { id: 'approval-probe', className: 'approval-bar' });
    document.querySelector('#composer-area')!.prepend(bar);
    const toast = document.querySelector<HTMLElement>('#toast')!;
    toast.hidden = false;
  });
  const readStyles = () => page.evaluate(() => {
    const probe = document.createElement('div');
    probe.style.cssText = 'position:fixed;pointer-events:none;background:var(--bg);color:var(--panel);box-shadow:inset 0 0 0 1px var(--text)';
    document.body.append(probe);
    const expected = getComputedStyle(probe);
    const bg = expected.backgroundColor;
    const panel = expected.color;
    const textBorder = expected.boxShadow;
    probe.remove();
    const approval = getComputedStyle(document.querySelector('#approval-probe')!);
    return {
      contrast: matchMedia('(prefers-contrast: more)').matches,
      streaming: document.documentElement.hasAttribute('data-streaming'),
      bg,
      panel,
      textBorder,
      approvalShadow: approval.boxShadow,
      approvalBorderColor: approval.borderTopColor,
      toastBackground: getComputedStyle(document.querySelector('#toast')!).backgroundColor,
    };
  });
  const atRest = await readStyles();
  expect(atRest.contrast).toBe(true);
  expect(atRest.streaming).toBe(false);
  expect(atRest.approvalShadow).toBe(atRest.textBorder);
  expect(atRest.approvalBorderColor).toBe('rgba(0, 0, 0, 0)');
  expect(atRest.toastBackground).toBe(atRest.bg);

  await page.locator('#transcript').evaluate(node => node.setAttribute('data-running', ''));
  await expect.poll(() => streamingAttr(page)).toBe(true);
  await flatFadeOver(page);
  const styles = await readStyles();
  expect(styles.contrast).toBe(true);
  expect(styles.streaming).toBe(true);
  expect(styles.bg).not.toBe(styles.panel);
  expect(styles.textBorder).not.toBe('none');
  expect(styles.approvalShadow).toBe(styles.textBorder);
  expect(styles.approvalBorderColor).toBe('rgba(0, 0, 0, 0)');
  expect(styles.toastBackground).toBe(styles.bg);
});

test('at 600px width the inline action dock has no background while streaming', async ({ page }) => {
  await page.setViewportSize({ width: 600, height: 800 });
  await openThread(page);
  await page.locator('#transcript').evaluate(node => node.setAttribute('data-running', ''));
  await expect.poll(() => streamingAttr(page)).toBe(true);
  await flatFadeOver(page);
  const dock = page.locator('.action-dock');
  await expect(dock).toBeVisible();
  const background = await dock.evaluate(node => {
    const style = getComputedStyle(node);
    return { color: style.backgroundColor, image: style.backgroundImage };
  });
  expect(background).toEqual({ color: 'rgba(0, 0, 0, 0)', image: 'none' });
});

test('Increase Contrast keeps all 8 glass surfaces opaque while streaming', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('pandacode.theme', 'light'));
  await page.setViewportSize({ width: 900, height: 800 });
  await page.emulateMedia({ contrast: 'more' });
  await openThread(page);
  await expect(page.locator('.sidebar .task-row > .task-actions').first()).toBeAttached();

  await page.evaluate(async () => {
    const sheets = [
      '/src/remote-pairing-prompt.css',
      '/src/vm-panel.css',
      '/src/jev-activity.css',
      '/src/jev-live.css',
      '/src/browser.css',
      '/src/skill-manager.css',
    ];
    await Promise.all(sheets.map(href => new Promise<void>((resolve, reject) => {
      if (document.querySelector(`link[href="${href}"]`)) { resolve(); return; }
      const link = Object.assign(document.createElement('link'), { rel: 'stylesheet', href });
      link.addEventListener('load', () => resolve(), { once: true });
      link.addEventListener('error', () => reject(new Error(`failed to load ${href}`)), { once: true });
      document.head.append(link);
    })));
  });

  await page.locator('#transcript').evaluate(node => node.setAttribute('data-running', ''));
  await expect.poll(() => streamingAttr(page)).toBe(true);
  await flatFadeOver(page);

  const results = await page.evaluate(() => {
    const alpha = (color: string): number => {
      const parts = color.match(/[\d.]+/g)?.map(Number) ?? [];
      if (color.startsWith('color(')) return parts.length > 3 ? parts[parts.length - 1] : 1;
      return parts.length > 3 ? parts[3] : parts.length === 3 ? 1 : 0;
    };
    const read = (el: Element) => {
      const style = getComputedStyle(el);
      return {
        alpha: alpha(style.backgroundColor),
        background: style.backgroundColor,
        backdrop: style.backdropFilter || style.getPropertyValue('-webkit-backdrop-filter') || 'none',
      };
    };
    const workspace = document.querySelector<HTMLElement>('.workspace')!;
    const inspector = workspace.querySelector<HTMLElement>(':scope > .inspector')!;
    const probes: Element[] = [];
    const mount = (parent: Element, el: Element) => { parent.append(el); probes.push(el); return el; };

    const taskActions = document.querySelector('.sidebar .task-row > .task-actions')!;
    const botCreateMenu = mount(workspace, Object.assign(document.createElement('div'), { className: 'bot-create-menu' }));
    const pairingPrompt = mount(document.body, Object.assign(document.createElement('div'), { className: 'pairing-prompt' }));
    const vmPanel = mount(workspace, Object.assign(document.createElement('div'), { className: 'vm-panel' }));
    const vmActions = vmPanel.appendChild(Object.assign(document.createElement('div'), { className: 'vm-actions' }));
    const jevActivity = mount(workspace, Object.assign(document.createElement('div'), { className: 'jev-activity' }));
    const jevActivityBtn = jevActivity.appendChild(document.createElement('button'));
    const jevLiveScreen = mount(workspace, Object.assign(document.createElement('figure'), { className: 'jev-live-screen' }));
    const jevCaption = jevLiveScreen.appendChild(document.createElement('figcaption'));
    const skillFloat = mount(workspace, Object.assign(document.createElement('div'), { className: 'skill-manager-float' }));

    const hadBrowserOpen = workspace.classList.contains('browser-open');
    workspace.classList.add('browser-open');
    mount(inspector, Object.assign(document.createElement('div'), { className: 'browser-panel' }));

    const out = {
      contrast: matchMedia('(prefers-contrast: more)').matches,
      narrow: matchMedia('(max-width: 1000px)').matches,
      streaming: document.documentElement.hasAttribute('data-streaming'),
      surfaces: {
        '.sidebar .task-actions': read(taskActions),
        '.bot-create-menu': read(botCreateMenu),
        '.pairing-prompt': read(pairingPrompt),
        '.vm-actions': read(vmActions),
        '.jev-activity button': read(jevActivityBtn),
        '.jev-live-screen figcaption': read(jevCaption),
        'narrow browser inspector': read(inspector),
        '.skill-manager-float': read(skillFloat),
      },
    };
    if (!hadBrowserOpen) workspace.classList.remove('browser-open');
    for (const el of probes) el.remove();
    return out;
  });

  expect(results.contrast).toBe(true);
  expect(results.narrow).toBe(true);
  expect(results.streaming).toBe(true);
  for (const [name, sample] of Object.entries(results.surfaces)) {
    expect(sample.alpha, `${name} background (${sample.background}) should be opaque`).toBe(1);
    expect(sample.backdrop, `${name} backdrop-filter should be none`).toBe('none');
  }
});

test('forced-colors gives the approval-bar a real CanvasText border at rest and while streaming', async ({ page, browserName }) => {
  await page.emulateMedia({ forcedColors: 'active', contrast: 'more' });
  await openThread(page);
  const supported = await page.evaluate(() => matchMedia('(forced-colors: active)').matches);
  test.skip(browserName === 'webkit' && !supported, 'WebKit does not emulate forced-colors on this platform');
  expect(supported).toBe(true);

  await page.evaluate(() => {
    const bar = Object.assign(document.createElement('div'), { id: 'approval-forced-probe', className: 'approval-bar' });
    document.querySelector('#composer-area')!.prepend(bar);
  });

  const readBorder = () => page.evaluate(() => {
    const probe = document.createElement('div');
    probe.style.cssText = 'position:fixed;pointer-events:none;border:1px solid CanvasText';
    document.body.append(probe);
    const expectedColor = getComputedStyle(probe).borderTopColor;
    probe.remove();
    const style = getComputedStyle(document.querySelector('#approval-forced-probe')!);
    return {
      forcedColors: matchMedia('(forced-colors: active)').matches,
      streaming: document.documentElement.hasAttribute('data-streaming'),
      borderStyle: style.borderTopStyle,
      borderWidth: style.borderTopWidth,
      borderColor: style.borderTopColor,
      expectedColor,
    };
  });

  const atRest = await readBorder();
  expect(atRest.forcedColors).toBe(true);
  expect(atRest.borderStyle).toBe('solid');
  expect(atRest.borderWidth).toBe('1px');
  expect(atRest.borderColor).toBe(atRest.expectedColor);
  expect(atRest.borderColor).not.toBe('rgba(0, 0, 0, 0)');

  await page.locator('#transcript').evaluate(node => node.setAttribute('data-running', ''));
  await expect.poll(() => streamingAttr(page)).toBe(true);
  await flatFadeOver(page);
  const streaming = await readBorder();
  expect(streaming.streaming).toBe(true);
  expect(streaming.borderStyle).toBe('solid');
  expect(streaming.borderWidth).toBe('1px');
  expect(streaming.borderColor).toBe(streaming.expectedColor);
  expect(streaming.borderColor).not.toBe('rgba(0, 0, 0, 0)');
});

for (const media of [null, '(prefers-reduced-transparency: reduce)', '(prefers-contrast: more)']) test(`dark imported toast keeps readable text ${media ? `with ${media} while streaming` : 'while streaming with default media'}`, async ({ page, browserName }) => {
  if (media === '(prefers-reduced-transparency: reduce)') {
    test.skip(browserName !== 'chromium', 'prefers-reduced-transparency emulation requires Chromium CDP');
    const cdp = await page.context().newCDPSession(page);
    await cdp.send('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-reduced-transparency', value: 'reduce' }] });
  } else if (media) {
    await page.emulateMedia({ contrast: 'more' });
  }
  await page.addInitScript(() => localStorage.setItem('pandacode.palette', JSON.stringify({
    vsix: { id: 'dark-contrast', name: 'Dark contrast', extension: 'test.theme', kind: 'dark',
      colors: { 'editor.background': '#000000', 'editor.foreground': '#777777', 'panel.background': '#272724' } },
  })));
  await openThread(page);
  await expect(page.locator('html')).toHaveAttribute('data-vsix', '');
  const query = media ?? '(prefers-reduced-transparency: reduce), (prefers-contrast: more), (forced-colors: active)';
  expect(await page.evaluate(query => matchMedia(query).matches, query)).toBe(Boolean(media));
  await page.evaluate(() => {
    document.querySelector<HTMLElement>('#toast')!.hidden = false;
  });
  const expectReadableToast = async () => {
    const toast = page.locator('#toast');
    // The flat-fade marker can clear before WebKit paints the last background transition frame.
    await expect.poll(() => toast.evaluate(node => getComputedStyle(node).backgroundColor)).toBe('rgb(0, 0, 0)');
    const { color, background } = await toast.evaluate(toast => {
      const style = getComputedStyle(toast);
      return { color: style.color, background: style.backgroundColor };
    });
    const rgb = (css: string): Rgb => css.match(/\d+/g)!.map(Number) as Rgb;
    const ratio = contrast(rgb(color), rgb(background));
    expect(ratio, `toast text ${color} on ${background}`).toBeGreaterThanOrEqual(4.5);
    expect(background).toBe('rgb(0, 0, 0)');
    if (!media) test.info().annotations.push({ type: 'toast contrast', description: `${ratio.toFixed(2)}:1` });
  };

  expect(await streamingAttr(page)).toBe(false);
  if (media) await expectReadableToast();
  await page.locator('#transcript').evaluate(node => node.setAttribute('data-running', ''));
  await expect.poll(() => streamingAttr(page)).toBe(true);
  await flatFadeOver(page);
  await expectReadableToast();
});

for (const state of ['streaming', 'idle-shed']) test(`Tokyo Night Light floating menu text clears 4.5:1 during ${state}`, async ({ page }) => {
  const theme = themes.find(theme => theme.name === 'Tokyo Night Light');
  expect(theme).toBeDefined();
  await page.addInitScript(vsix => localStorage.setItem('pandacode.palette', JSON.stringify({ vsix })), {
    ...theme, id: 'tokyo-night-light', extension: 'test.theme',
  });
  await page.emulateMedia({ reducedMotion: 'reduce', contrast: 'no-preference', forcedColors: 'none' });
  await openThread(page);
  await expect(page.locator('html')).toHaveAttribute('data-vsix', '');
  await page.evaluate(() => {
    const menu = document.createElement('div');
    menu.id = 'choice-contrast-probe';
    menu.className = 'floating-menu';
    menu.innerHTML = '<button class="choice-menu-option"><span class="choice-menu-label">Primary</span><span class="choice-menu-description">Description</span></button>';
    document.body.append(menu);
  });
  const { background, label, description, backdrop } = await page.locator('#choice-contrast-probe').evaluate((menu, state) => {
    // Test each CSS state independently before the app's observers can change either marker.
    document.documentElement.toggleAttribute('data-streaming', state === 'streaming');
    document.documentElement.toggleAttribute('data-idle-shed', state === 'idle-shed');
    const style = getComputedStyle(menu);
    return {
      background: style.backgroundColor,
      label: getComputedStyle(menu.querySelector('.choice-menu-label')!).color,
      description: getComputedStyle(menu.querySelector('.choice-menu-description')!).color,
      backdrop: style.backdropFilter || style.getPropertyValue('-webkit-backdrop-filter') || 'none',
    };
  }, state);
  expect(backdrop).toBe('none');
  expect(background).toMatch(/^rgb\(/);
  const rgb = (css: string): Rgb => css.match(/\d+/g)!.map(Number) as Rgb;
  for (const [role, color] of Object.entries({ label, description })) {
    expect(contrast(rgb(color), rgb(background)), `${role} ${color} on ${background}`).toBeGreaterThanOrEqual(4.5);
  }
});

test('worker metadata and thread scroll previews clear 4.5:1 in every flat state', async ({ page }) => {
  await page.emulateMedia({ reducedMotion: 'reduce', contrast: 'no-preference', forcedColors: 'none' });
  await openThread(page);
  await page.addStyleTag({ url: '/src/architect.css' });

  expect(themes).toHaveLength(23);
  const palettes = [
    { name: 'PandaCode light', kind: 'light', tokens: {} },
    { name: 'PandaCode dark', kind: 'dark', tokens: {} },
    ...themes.map(theme => ({ name: theme.name, kind: theme.kind, tokens: vsixTokens(theme).tokens })),
  ];
  const samples = await page.evaluate(palettes => {
    const root = document.documentElement;
    const pane = document.querySelector('.workspace .conversation-pane')!;
    const probes = document.createElement('div');
    probes.innerHTML = `
      <div class="architect-worker-meta"><div class="architect-worker-copy"><small>Worker status</small></div></div>
      <div class="thread-scroll-preview"><span class="thread-scroll-preview-title">Earlier message</span></div>
    `;
    pane.append(probes);
    const selectors = [
      ['.architect-worker-meta', 'small'],
      ['.thread-scroll-preview', '.thread-scroll-preview-title'],
    ];
    const states = ['data-streaming', 'data-idle-shed', 'data-costly-paint'];
    return palettes.flatMap(({ name, kind, tokens }) => {
      root.dataset.theme = kind;
      root.toggleAttribute('data-vsix', Object.keys(tokens).length > 0);
      for (const [property, value] of Object.entries(tokens)) root.style.setProperty(property, value);
      // Read each state synchronously, before the app can update the page-state markers.
      return states.flatMap(state => {
        for (const attribute of states) root.toggleAttribute(attribute, attribute === state);
        return selectors.map(([surface, text]) => {
          const plate = probes.querySelector(surface)!;
          const style = getComputedStyle(plate);
          const label = getComputedStyle(plate.querySelector(text)!);
          return {
            name, state, surface, color: label.color, background: style.backgroundColor,
            backdrop: style.backdropFilter || style.getPropertyValue('-webkit-backdrop-filter') || 'none',
          };
        });
      });
    });
  }, palettes);

  const rgb = (css: string): Rgb => css.match(/\d+/g)!.map(Number) as Rgb;
  for (const { name, state, surface, color, background, backdrop } of samples) {
    const label = `${name} ${state} ${surface}`;
    expect.soft(background, label).toMatch(/^rgb\(/);
    expect.soft(backdrop, label).toBe('none');
    expect.soft(contrast(rgb(color), rgb(background)), `${label} ${color} on ${background}`).toBeGreaterThanOrEqual(4.5);
  }
});

test('Increase Contrast keeps .council-panel solid with a --text border and no blur at rest and while streaming', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('pandacode.theme', 'light'));
  await page.emulateMedia({ contrast: 'more' });
  await openThread(page);
  await expect(page.locator('#transcript .message').first()).toBeVisible({ timeout: 20_000 });
  await page.locator('.composer-council-button').click();
  const councilPanel = page.locator('.council-panel.floating-menu');
  await expect(councilPanel).toBeVisible();

  const readPanel = () => page.evaluate(() => {
    const probe = document.createElement('div');
    probe.style.cssText = 'position:fixed;pointer-events:none;background:var(--bg);color:var(--text)';
    document.body.append(probe);
    const expected = getComputedStyle(probe);
    const bg = expected.backgroundColor;
    const text = expected.color;
    probe.remove();
    const style = getComputedStyle(document.querySelector('.council-panel.floating-menu')!);
    return {
      contrast: matchMedia('(prefers-contrast: more)').matches,
      streaming: document.documentElement.hasAttribute('data-streaming'),
      bg,
      text,
      background: style.backgroundColor,
      borderColor: style.borderTopColor,
      backdrop: style.backdropFilter || style.getPropertyValue('-webkit-backdrop-filter') || 'none',
    };
  });

  const atRest = await readPanel();
  expect(atRest.contrast).toBe(true);
  expect(atRest.streaming).toBe(false);
  expect(atRest.background).toBe(atRest.bg);
  expect(atRest.borderColor).toBe(atRest.text);
  expect(atRest.backdrop).toBe('none');

  await page.locator('#transcript').evaluate(node => node.setAttribute('data-running', ''));
  await expect.poll(() => streamingAttr(page)).toBe(true);
  await flatFadeOver(page);
  const streaming = await readPanel();
  expect(streaming.streaming).toBe(true);
  expect(streaming.background).toBe(streaming.bg);
  expect(streaming.borderColor).toBe(streaming.text);
  expect(streaming.backdrop).toBe('none');
});

test('Increase Contrast dark .pairing-prompt uses the --raised token fill and no blur at rest and while streaming', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('pandacode.theme', 'dark'));
  await page.emulateMedia({ contrast: 'more' });
  await openThread(page);
  await page.evaluate(async () => {
    const href = '/src/remote-pairing-prompt.css';
    if (!document.querySelector(`link[href="${href}"]`)) {
      await new Promise<void>((resolve, reject) => {
        const link = Object.assign(document.createElement('link'), { rel: 'stylesheet', href });
        link.addEventListener('load', () => resolve(), { once: true });
        link.addEventListener('error', () => reject(new Error(`failed to load ${href}`)), { once: true });
        document.head.append(link);
      });
    }
    const prompt = Object.assign(document.createElement('div'), { id: 'pairing-dark-probe', className: 'pairing-prompt' });
    document.body.append(prompt);
  });

  const readPrompt = () => page.evaluate(() => {
    const probe = document.createElement('div');
    probe.style.cssText = 'position:fixed;pointer-events:none;background:var(--raised);color:var(--text)';
    document.body.append(probe);
    const expected = getComputedStyle(probe);
    const raised = expected.backgroundColor;
    const text = expected.color;
    probe.remove();
    const style = getComputedStyle(document.querySelector('#pairing-dark-probe')!);
    return {
      contrast: matchMedia('(prefers-contrast: more)').matches,
      streaming: document.documentElement.hasAttribute('data-streaming'),
      raised,
      text,
      background: style.backgroundColor,
      outlineColor: style.outlineColor,
      backdrop: style.backdropFilter || style.getPropertyValue('-webkit-backdrop-filter') || 'none',
    };
  });

  const atRest = await readPrompt();
  expect(atRest.contrast).toBe(true);
  expect(atRest.streaming).toBe(false);
  expect(atRest.background).toBe(atRest.raised);
  expect(atRest.outlineColor).toBe(atRest.text);
  expect(atRest.backdrop).toBe('none');

  await page.locator('#transcript').evaluate(node => node.setAttribute('data-running', ''));
  await expect.poll(() => streamingAttr(page)).toBe(true);
  await flatFadeOver(page);
  const streaming = await readPrompt();
  expect(streaming.streaming).toBe(true);
  expect(streaming.background).toBe(streaming.raised);
  expect(streaming.outlineColor).toBe(streaming.text);
  expect(streaming.backdrop).toBe('none');
});

for (const state of ['solid-surfaces', 'streaming']) test(`Tokyo Night Light .dialog-plate, .bp-menu, and .colab-pip resolve to --bg and clear 4.5:1 during ${state}`, async ({ page }) => {
  const theme = themes.find(theme => theme.name === 'Tokyo Night Light');
  expect(theme).toBeDefined();
  await page.addInitScript(vsix => localStorage.setItem('pandacode.palette', JSON.stringify({ vsix })), {
    ...theme, id: 'tokyo-night-light', extension: 'test.theme',
  });
  await page.emulateMedia({ reducedMotion: 'reduce', contrast: 'no-preference', forcedColors: 'none' });
  await openThread(page);
  await expect(page.locator('html')).toHaveAttribute('data-vsix', '');
  await page.addStyleTag({ url: '/src/colab-pip.css' });

  const result = await page.evaluate(state => {
    const root = document.documentElement;
    root.toggleAttribute('data-solid-surfaces', state === 'solid-surfaces');
    root.toggleAttribute('data-streaming', state === 'streaming');

    const tokenProbe = document.createElement('div');
    tokenProbe.style.cssText = 'position:fixed;pointer-events:none;background:var(--bg);color:var(--muted)';
    document.body.append(tokenProbe);
    const tokenStyle = getComputedStyle(tokenProbe);
    const expectedBg = tokenStyle.backgroundColor;
    const muted = tokenStyle.color;
    tokenProbe.remove();

    const dialogPlate = Object.assign(document.createElement('div'), { className: 'dialog-plate' });
    const bpMenu = Object.assign(document.createElement('div'), { className: 'bp-menu' });
    document.body.append(dialogPlate, bpMenu);

    const pane = document.querySelector('.workspace .conversation-pane')!;
    const colabPip = Object.assign(document.createElement('div'), { className: 'colab-pip' });
    colabPip.innerHTML = '<button class="cp-pill"><span class="cp-status">Ready</span></button>';
    pane.append(colabPip);
    const cpPill = colabPip.querySelector('.cp-pill')!;
    const cpStatus = colabPip.querySelector('.cp-status')!;

    const ringProbe = document.createElement('div');
    ringProbe.style.cssText = 'position:fixed;pointer-events:none;background:var(--cp-ring)';
    colabPip.append(ringProbe);
    const cpRing = getComputedStyle(ringProbe).backgroundColor;

    const read = (el: Element) => {
      const style = getComputedStyle(el);
      return {
        background: style.backgroundColor,
        backdrop: style.backdropFilter || style.getPropertyValue('-webkit-backdrop-filter') || 'none',
      };
    };

    const out = {
      expectedBg,
      muted,
      cpRing,
      cpStatusColor: getComputedStyle(cpStatus).color,
      dialogPlate: read(dialogPlate),
      bpMenu: read(bpMenu),
      cpPill: read(cpPill),
    };

    dialogPlate.remove();
    bpMenu.remove();
    colabPip.remove();
    return out;
  }, state);

  const rgb = (css: string): Rgb => css.match(/\d+/g)!.map(Number) as Rgb;
  expect(result.expectedBg).toMatch(/^rgb\(/);
  expect(result.cpRing).toBe(result.expectedBg);
  for (const [name, sample] of Object.entries({
    '.dialog-plate': result.dialogPlate,
    '.bp-menu': result.bpMenu,
    '.colab-pip .cp-pill': result.cpPill,
  })) {
    expect(sample.backdrop, `${name} backdrop-filter`).toBe('none');
    expect(sample.background, `${name} background should resolve to --bg`).toBe(result.expectedBg);
    const textColor = name === '.colab-pip .cp-pill' ? result.cpStatusColor : result.muted;
    expect(
      contrast(rgb(textColor), rgb(sample.background)),
      `${name} muted text ${textColor} on ${sample.background}`,
    ).toBeGreaterThanOrEqual(4.5);
  }
});
