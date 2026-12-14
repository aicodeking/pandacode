import { expect, test, type Page } from '@playwright/test';

/** Renders Markdown through the app's own pipeline into a probe beside the open task. */
async function render(page: Page, markdown: string): Promise<void> {
  await page.evaluate(async source => {
    const { markdownHtml } = await import('/src/dom.ts');
    let host = document.querySelector<HTMLElement>('#ui-probe');
    if (!host) {
      host = document.createElement('div');
      host.id = 'ui-probe';
      host.className = 'markdown';
      host.style.cssText = 'position:fixed;inset:40px auto auto 40px;width:640px;max-height:80vh;overflow:auto;z-index:999;padding:20px;background:var(--bg)';
      document.body.append(host);
    }
    host.innerHTML = await markdownHtml(source);
  }, markdown);
}
const view = (page: Page, index = 0) => page.locator('#ui-probe pandacode-ui').nth(index);
const fence = (spec: unknown) => `\`\`\`ui\n${JSON.stringify(spec)}\n\`\`\``;

const errors = new WeakMap<Page, string[]>();
test.describe.configure({ timeout: 45_000 });
test.beforeEach(async ({ page }, info) => {
  const list: string[] = []; errors.set(page, list);
  page.on('pageerror', error => list.push(error.message));
  // Install before navigation: reloading during startup can cancel module imports in WebKit.
  await page.addInitScript(() => Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText: async (text: string) => { (window as any).__copied = text; } } }));
  if (info.tags.includes('@workspace-gallery')) {
    await watchGalleryReads(page, info.tags.includes('@cloud-gallery'));
    return;
  }
  await page.goto('/');
  await expect(page.locator('#prompt[data-session-id]:not([data-session-id=""])')).toBeVisible({ timeout: 30_000 });
});
test.afterEach(async ({ page }) => { expect(errors.get(page)).toEqual([]); });

async function watchGalleryReads(page: Page, cloud = false): Promise<void> {
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    const source = await response.text();
    const marker = /case ['"]workspace_image['"]: \{/;
    expect(source).toMatch(marker);
    const body = source.replace(marker, `$&
      (window.__galleryReads ??= []).push({ sessionId: args.sessionId, path: args.path, expectedCheckout: args.expectedCheckout });
      if (args.path === 'shots/delayed.png') await new Promise(resolve => { window.__releaseGalleryRead = resolve; });`)
      .replace(/case ['"]get_messages['"]: \{/, `$&
        if (args.sessionId === window.__holdGalleryHistory) {
          await new Promise(resolve => { window.__releaseGalleryHistory = resolve; });
        }`);
    const cloudFixture = /(let sessions = \[)([\s\S]*?id: "session-1",)/;
    if (cloud) expect(body).toMatch(cloudFixture);
    await route.fulfill({ response, body: cloud ? body.replace(
      cloudFixture,
      '$1$2 cloud: { provider: "daytona", label: "Cloud preview", machine: null, stage: "ready", detail: null },',
    ) : body });
  });
  await page.goto(cloud ? '/' : '/?cards');
  await expect(page.locator('#prompt[data-session-id]:not([data-session-id=""])')).toBeVisible({ timeout: 20_000 });
}

const galleryReads = (page: Page) => page.evaluate(() =>
  (window as Window & { __galleryReads?: { sessionId: string; path: string; expectedCheckout: string }[] }).__galleryReads ?? []);

const gallery = (path: string) => fence({ type: 'gallery', images: [{ path, caption: 'Workspace preview' }] });

test('galleries load images from the owning tile and focused transcript', { tag: '@workspace-gallery' }, async ({ page }) => {
  const prompt = page.locator('#prompt');
  const backgroundId = await prompt.getAttribute('data-session-id');
  const other = page.locator(`#navigation .task-item[data-id]:not([data-id="${backgroundId}"])`).first();
  const focusedId = await other.getAttribute('data-id');
  await other.click({ modifiers: ['ControlOrMeta'] });
  await expect(prompt).toHaveAttribute('data-session-id', focusedId!);

  const tile = page.locator(`.thread-tile[data-tile="${backgroundId}"] .thread-mirror-rows`);
  const transcript = page.locator('#transcript');
  await expect(tile).toHaveAttribute('data-design-session-id', backgroundId!);
  await expect(transcript).toHaveAttribute('data-design-session-id', focusedId!);

  for (const [container, path] of [[tile, 'shots/tile.png'], [transcript, 'shots/focused.png']] as const) {
    await container.evaluate(async (element, source) => {
      const { markdownHtml } = await import('/src/dom.ts');
      const probe = document.createElement('div');
      probe.className = 'gallery-probe';
      probe.innerHTML = await markdownHtml(source);
      element.append(probe);
    }, gallery(path));
    await expect(container.locator('.gallery-probe .gu-gallery img')).toHaveAttribute('src', /^data:image\//);
  }

  expect(await galleryReads(page)).toEqual([
    { sessionId: backgroundId, path: 'shots/tile.png', expectedCheckout: await tile.getAttribute('data-checkout-id') },
    { sessionId: focusedId, path: 'shots/focused.png', expectedCheckout: await transcript.getAttribute('data-checkout-id') },
  ]);
  for (const read of await galleryReads(page)) expect(read.expectedCheckout).toMatch(/^preview:/);
});

test('a gallery without a session owner fails closed without reading the workspace', { tag: '@workspace-gallery' }, async ({ page }) => {
  await render(page, gallery('shots/ownerless.png'));
  await expect(view(page).locator('.gu-gallery .rich-image')).toContainText('Workspace preview');
  expect(await galleryReads(page)).toEqual([]);
  await expect(view(page).locator('.gu-gallery .rich-missing')).toContainText('Image not found: shots/ownerless.png');
});

async function renderGalleryInTranscript(page: Page, path: string): Promise<void> {
  await page.locator('#transcript').evaluate(async (element, source) => {
    const { markdownHtml } = await import('/src/dom.ts');
    const probe = document.createElement('div');
    probe.className = 'gallery-probe';
    probe.innerHTML = await markdownHtml(source);
    element.append(probe);
  }, gallery(path));
}

test('a cloud gallery retains its task owner but never reads the desktop checkout', { tag: ['@workspace-gallery', '@cloud-gallery'] }, async ({ page }) => {
  const transcript = page.locator('#transcript');
  await expect(transcript).not.toHaveAttribute('data-checkout-id');
  await expect(transcript).toHaveAttribute('data-design-session-id', 'session-1');
  await expect(transcript).toHaveAttribute('data-design-project-id', '');
  await renderGalleryInTranscript(page, 'shots/cloud.png');
  await expect(transcript.locator('.gallery-probe .rich-missing')).toContainText('Image not found: shots/cloud.png');
  expect(await galleryReads(page)).toEqual([]);
});

test('R49 a delayed cloud gallery keeps its owner while the local thread loads', { tag: ['@workspace-gallery', '@cloud-gallery'] }, async ({ page }) => {
  await page.emulateMedia({ reducedMotion: 'no-preference' });
  const transcript = page.locator('#transcript');
  const message = transcript.locator('[data-markdown="4"]');
  await expect(message).toContainText('The changes are ready to review');
  const local = page.locator('#navigation .task-item[data-id="session-4"]');
  await expect(local).toBeVisible();
  await message.evaluate(async (element, source) => {
    const { markdownHtml } = await import('/src/dom.ts');
    const fragment = document.createElement('template');
    fragment.innerHTML = await markdownHtml(source);
    fragment.content.querySelector('pandacode-ui')!.classList.add('pending');
    element.append(fragment.content);
    (window as any).__holdGalleryHistory = 'session-4';
  }, gallery('shots/held-cloud.png'));
  await page.clock.install();
  await page.clock.pauseAt(new Date(Date.now() + 1000));
  await local.dispatchEvent('click');
  await expect(transcript).toHaveAttribute('inert', '');
  const delayed = message.locator('pandacode-ui');
  await delayed.evaluate(element => element.classList.remove('pending'));
  await expect(delayed.locator('.rich-missing')).toContainText('Image not found: shots/held-cloud.png');
  expect(await galleryReads(page)).toEqual([]);
  await expect(transcript).toHaveAttribute('data-design-session-id', 'session-1');
  expect(await delayed.evaluate(element => element.parentElement!.closest('[data-design-session-id]')?.id)).not.toBe('transcript');
  await expect.poll(() => page.evaluate(() => typeof (window as any).__releaseGalleryHistory)).toBe('function');
  await page.evaluate(() => (window as any).__releaseGalleryHistory());
  await expect(transcript).not.toHaveAttribute('inert');
  await expect(transcript).toHaveAttribute('data-design-session-id', 'session-4');
  await expect(message).toHaveCount(0);
});

test('a gallery discards an asynchronous image when its owner checkout changes', { tag: '@workspace-gallery' }, async ({ page }) => {
  await renderGalleryInTranscript(page, 'shots/delayed.png');
  await expect.poll(() => galleryReads(page)).toHaveLength(1);
  const transcript = page.locator('#transcript');
  await transcript.evaluate(element => {
    element.setAttribute('data-checkout-id', 'preview:different-checkout');
    (window as Window & { __releaseGalleryRead: () => void }).__releaseGalleryRead();
  });
  await expect(transcript.locator('.gallery-probe .rich-missing')).toContainText('Image not found: shots/delayed.png');
  await expect(transcript.locator('.gallery-probe img')).toHaveCount(0);
});

test('a gallery image read rejects a replacement checkout at the same path', { tag: '@workspace-gallery' }, async ({ page }) => {
  await renderGalleryInTranscript(page, 'shots/delayed.png');
  await expect.poll(() => galleryReads(page)).toHaveLength(1);
  const [read] = await galleryReads(page);
  await page.locator('#transcript').evaluate((element, expectedCheckout) => {
    const w = window as unknown as {
      __previewReplaceDesignCheckout: (route: { projectId: string | null; sessionId: string | null }) => void;
      __releaseGalleryRead: () => void;
    };
    if (element.getAttribute('data-checkout-id') !== expectedCheckout) throw new Error('Expected the original checkout token');
    w.__previewReplaceDesignCheckout({
      projectId: element.getAttribute('data-design-project-id'),
      sessionId: element.getAttribute('data-design-session-id'),
    });
    w.__releaseGalleryRead();
  }, read.expectedCheckout);
  const probe = page.locator('#transcript .gallery-probe');
  await expect(probe.locator('.rich-missing')).toContainText('Image not found: shots/delayed.png');
  await expect(probe.locator('img')).toHaveCount(0);
});

test('R48 custom views strip native top-layer elements and controls', async ({ page }) => {
  await render(page, fence({
    type: 'custom',
    html: '<button popovertarget="p" popovertargetaction="show" command="show-modal" commandfor="d">Open</button><div id="p" popover>Top</div><dialog id="d" open>Modal</dialog>',
  }));
  const custom = view(page).locator('.gu-custom');
  const button = custom.getByRole('button', { name: 'Open' });
  await expect(button).toBeVisible();
  await expect(custom.locator('dialog, [popover], [popovertarget], [popovertargetaction], [command], [commandfor]')).toHaveCount(0);
  await button.click();
  await expect(custom.locator(':popover-open')).toHaveCount(0);
});

test('custom and rich Markdown host CSS stays contained after a malformed multiline string', { tag: '@Design canvas' }, async ({ page }) => {
  const css = '.invalid { content: "unterminated\n} :host { display: none !important; contain: none !important; }';
  await render(page, `${fence({
    type: 'custom', html: '<p>Custom content</p>',
    css: css + ' :host { position: fixed !important; inset: 0 !important; z-index: 9999 !important; }',
  })}\n\n\`\`\`html\n<p>Rich content</p><style>${css}</style>\n\`\`\`\n\nAdjacent text`);
  const host = view(page).locator('.gu-custom');
  await expect(host.getByText('Custom content')).toBeVisible();
  await expect(host).toHaveCSS('position', 'relative');
  await expect(host).toHaveCSS('z-index', 'auto');
  await expect(host).toHaveCSS('contain', /^(?:content|layout (?:paint style|style paint))$/);
  const rich = view(page, 1).locator('.rich-block');
  await expect(rich.getByText('Rich content')).toBeVisible();
  await expect(rich).toHaveCSS('contain', /^(?:content|layout (?:paint style|style paint))$/);
  for (const outer of [host, rich]) {
    expect(await outer.evaluate(el => ({ outerShadow: !!el.shadowRoot, innerShadow: !!el.firstElementChild?.shadowRoot }))).toEqual({
      outerShadow: false, innerShadow: true,
    });
  }
  const own = await rich.boundingBox(), next = await page.getByText('Adjacent text', { exact: true }).boundingBox();
  expect(own!.y + own!.height).toBeLessThanOrEqual(next!.y);
});

test('a table sorts, a chart draws and tabs switch with the keyboard', async ({ page }) => {
  await render(page, `Here are the results.\n\n${fence({ type: 'table', title: 'Bundles', columns: ['Name', { label: 'KB', align: 'right' }], rows: [['main', 80], ['vendor', 9], ['lazy', 120]] })}\n\n${fence({ type: 'chart', chart: 'area', title: 'Weekly', labels: ['M', 'T', 'W'], series: [{ name: 'Runs', values: [3, 5, 4] }] })}\n\n${fence({ type: 'tabs', tabs: [{ label: 'Summary', body: 'First **tab**' }, { label: 'Details', children: [{ type: 'callout', tone: 'warning', body: 'Second tab' }] }] })}`);
  const table = view(page, 0);
  await expect(table.locator('caption, figcaption')).toHaveText('Bundles');
  await expect(table.locator('tbody tr').first()).toContainText('main');
  for (const header of await table.locator('th, .gu-sort').all()) {
    const size = await header.evaluate(el => [parseFloat(getComputedStyle(el).fontSize), parseFloat(getComputedStyle(el).lineHeight)]);
    expect(size[0]).toBeCloseTo(11, 2);
    expect(size[1]).toBeCloseTo(14.3, 2);
    await expect(header).toHaveCSS('font-weight', '500');
    await expect(header).toHaveCSS('letter-spacing', 'normal');
  }
  await expect(table.locator('th').nth(1)).toHaveAttribute('scope', 'col');
  await table.getByRole('button', { name: 'KB' }).click();
  await expect(table.locator('tbody tr').first()).toContainText('vendor');
  await expect(table.locator('th').nth(1)).toHaveAttribute('aria-sort', 'ascending');
  await table.getByRole('button', { name: 'KB' }).click();
  await expect(table.locator('tbody tr').first()).toContainText('lazy');

  const chart = view(page, 1);
  await expect(chart.getByRole('img', { name: 'Weekly' })).toBeVisible();
  await expect(chart.locator('polygon')).toHaveCount(1);

  const tabs = view(page, 2);
  await expect(tabs.getByRole('tab')).toHaveCount(2);
  await expect(tabs.getByRole('tabpanel', { name: 'Summary' })).toContainText('First tab');
  await tabs.getByRole('tab', { name: 'Summary' }).focus();
  await page.keyboard.press('ArrowRight');
  await expect(tabs.getByRole('tab', { name: 'Details' })).toHaveAttribute('aria-selected', 'true');
  await expect(tabs.getByRole('alert')).toHaveText('Second tab');
});

test('generated cards use role-specific leading and keep relative Markdown headings', async ({ page }) => {
  const text = [
    ...Array.from({ length: 6 }, (_, index) => `${'#'.repeat(index + 1)} Heading ${index + 1}`),
    '**Strong emphasis** and __Bold emphasis__.',
    '| Name | KB |\n| --- | ---: |\n| main | 80 |',
    '```ts\nconst answer = 42;\n```',
  ].join('\n\n');
  await render(page, fence({
    type: 'card', body: text,
    children: [{ type: 'stats', items: [{ label: 'Tests', value: 412, hint: 'Last run' }] }],
    actions: [{ label: 'Run tests' }],
  }));
  const card = view(page);
  const md = card.locator('.gu-md');
  await expect(md.locator('h6')).toHaveText('Heading 6');
  for (const compact of [false, true]) {
    await page.locator('#ui-probe').evaluate((el, small) => (el as HTMLElement).style.setProperty('--thread-font', small ? 'var(--type-meta)' : 'var(--type-prose)'), compact);
    const base = compact ? 12 : 16;
    const prose = await md.locator('p').evaluate(el => {
      const style = getComputedStyle(el);
      return [parseFloat(style.fontSize), parseFloat(style.lineHeight)];
    });
    expect(prose[0]).toBeCloseTo(base, 2);
    expect(prose[1]).toBeCloseTo(base * 1.6, 2);
    for (let level = 1; level <= 6; level++) {
      const heading = md.getByRole('heading', { level });
      const size = base * (level <= 2 ? 1.19 : 1);
      const style = await heading.evaluate(el => {
        const cs = getComputedStyle(el);
        return [parseFloat(cs.fontSize), parseFloat(cs.lineHeight)];
      });
      expect(style[0]).toBeCloseTo(size, 2);
      expect(style[1]).toBeCloseTo(size * 1.25, 2);
      await expect(heading).toHaveCSS('font-weight', '600');
      await expect(heading).toHaveCSS('letter-spacing', 'normal');
    }
    const preStyle = await md.locator('pre').evaluate(el => {
      const cs = getComputedStyle(el);
      return [parseFloat(cs.fontSize), parseFloat(cs.lineHeight)];
    });
    expect(preStyle[0]).toBeCloseTo(12, 2);
    expect(preStyle[1]).toBeCloseTo(12 * 1.55, 2);
    const preCodeSize = await md.locator('pre > code').evaluate(el => parseFloat(getComputedStyle(el).fontSize));
    expect(preCodeSize).toBeCloseTo(12, 2);
  }
  for (const [selector, expected] of Object.entries({ '.gu-button': 19.6, '.gu-hint': 16.8, '.gu-stat-label': 14.3 })) {
    const leading = await card.locator(selector).evaluate(el => parseFloat(getComputedStyle(el).lineHeight));
    expect(leading, selector).toBeCloseTo(expected, 2);
  }
  for (const strong of await md.locator('strong').all()) await expect(strong).toHaveCSS('font-weight', '600');
  for (const header of await md.getByRole('columnheader').all()) {
    const size = await header.evaluate(el => [parseFloat(getComputedStyle(el).fontSize), parseFloat(getComputedStyle(el).lineHeight)]);
    expect(size[0]).toBeCloseTo(11, 2);
    expect(size[1]).toBeCloseTo(14.3, 2);
    await expect(header).toHaveCSS('font-weight', '500');
    await expect(header).toHaveCSS('letter-spacing', 'normal');
  }
  await expect(md.locator('td').last()).toHaveText('80');
});

test('buttons and forms fill the composer for the user to send', async ({ page }) => {
  await render(page, `${fence({ type: 'plan', title: 'Plan', items: [{ title: 'Read code', status: 'done' }, { title: 'Fix', status: 'active' }], actions: [{ label: 'Implement plan', prompt: 'Implement the plan.', tone: 'primary' }] })}\n\n${fence({ type: 'form', fields: [{ name: 'env', label: 'Environment', options: ['staging', 'prod'] }, { name: 'dry', label: 'Dry run', type: 'checkbox' }], submit: 'Prepare', prompt: 'Deploy to {env}, dry run {dry}.' })}`);
  await view(page, 0).getByRole('button', { name: 'Implement plan' }).click();
  await expect(page.locator('#prompt')).toHaveValue('Implement the plan.');
  await expect(page.locator('#prompt')).toBeFocused();
  await page.locator('#prompt').fill('');
  const form = view(page, 1);
  await form.getByLabel('Environment').selectOption('prod');
  await form.getByLabel('Dry run').check();
  await form.getByRole('button', { name: 'Prepare' }).click();
  await expect(page.locator('#prompt')).toHaveValue('Deploy to prod, dry run yes.');
});

test('custom views are sanitized, scoped and only fill the composer', async ({ page }) => {
  await render(page, 'Outside\n\n' + fence({
    type: 'custom', state: { picked: 'none' },
    css: 'p{color:red} .x{background:url(https://evil.test/a.png)}',
    html: '<p class="x" onclick="window.__pwned=1">Pick</p><script>window.__pwned=1</script><img src="https://evil.test/i.png"><iframe src="https://evil.test"></iframe>'
      + '<button data-ui-set="picked=blue">Blue</button><span data-ui-bind="picked"></span><button data-ui-toggle="#more">More</button><div id="more" hidden>Hidden</div>'
      + '<button data-ui-prompt="Use {picked}">Use it</button>',
  }));
  const custom = view(page).locator('.gu-custom');
  await expect(custom.getByText('Pick')).toBeVisible();
  const leftovers = await custom.locator('.gu-custom-host').evaluate(host => {
    const root = host.shadowRoot!;
    return { script: root.querySelectorAll('script').length, iframe: root.querySelectorAll('iframe').length, onclick: root.querySelectorAll('[onclick]').length, remote: root.querySelectorAll('img[src]').length, css: root.innerHTML.includes('evil.test') };
  });
  expect(leftovers).toEqual({ script: 0, iframe: 0, onclick: 0, remote: 0, css: false });
  // Scoped: the custom red paragraph rule does not reach the app.
  await expect(page.locator('#ui-probe > p')).not.toHaveCSS('color', 'rgb(255, 0, 0)');
  await expect(custom.getByText('Pick')).toHaveCSS('color', 'rgb(255, 0, 0)');
  await custom.getByRole('button', { name: 'Blue' }).click();
  await expect(custom.locator('[data-ui-bind]')).toHaveText('blue');
  await expect(custom.getByText('Hidden')).toBeHidden();
  await custom.getByRole('button', { name: 'More' }).click();
  await expect(custom.getByText('Hidden')).toBeVisible();
  await custom.getByRole('button', { name: 'Use it' }).click();
  await expect(page.locator('#prompt')).toHaveValue('Use blue');
  expect(await page.evaluate(() => (window as any).__pwned)).toBeUndefined();
});

test('custom views are sanitized and preserve authored pre semantics when code stops scrolling', async ({ page }) => {
  await render(page, fence({ type: 'custom', html: `
    <pre role="log" aria-label="Build output">${'x'.repeat(60)}</pre>
    <pre tabindex="-1" role="status" aria-label="Build status">${'x'.repeat(60)}</pre>
  ` }));
  const blocks = view(page).locator('.gu-custom pre');
  const output = blocks.nth(0), status = blocks.nth(1);
  const expectAuthoredAttributes = async () => {
    await expect(output).toHaveAttribute('role', 'log');
    await expect(output).toHaveAttribute('aria-label', 'Build output');
    await expect(status).toHaveAttribute('tabindex', '-1');
    await expect(status).toHaveAttribute('role', 'status');
    await expect(status).toHaveAttribute('aria-label', 'Build status');
  };
  await expect.poll(() => output.evaluate(async el => (await import('/src/dom.ts')).isCodeScrollObserved(el))).toBe(true);
  await expect(output).not.toHaveAttribute('tabindex');
  await expectAuthoredAttributes();
  const resize = (width: string) => page.locator('#ui-probe').evaluate((el, width) => { el.style.width = width; }, width);
  await resize('220px');
  await expect(output).toHaveAttribute('tabindex', '0');
  await expectAuthoredAttributes();
  await resize('640px');
  await expect(output).not.toHaveAttribute('tabindex');
  await expectAuthoredAttributes();
});

test('custom views are sanitized and keep the keyboard focus ring inside an overflow-hidden wrapper', async ({ page }) => {
  await render(page, fence({
    type: 'custom',
    css: '.clip{overflow:hidden}pre{margin:0;background:var(--bg);padding:8px}',
    html: '<button>Before code</button><div class="clip"><pre>' + 'x'.repeat(220) + '</pre></div>',
  }));
  const custom = view(page).locator('.gu-custom');
  const wrapper = custom.locator('.clip'), pre = wrapper.locator('pre');
  await expect(wrapper).toHaveCSS('overflow', 'hidden');
  await expect(pre).toHaveAttribute('tabindex', '0');
  await expect(pre.boundingBox()).resolves.toEqual(await wrapper.boundingBox());
  await custom.getByRole('button', { name: 'Before code' }).focus();
  await page.keyboard.press('Tab');
  await expect(pre).toBeFocused();
  await expect(pre).toHaveCSS('outline-style', 'solid');
  await expect(pre).toHaveCSS('outline-width', '2px');
  await expect(pre).toHaveCSS('outline-offset', '-2px');

  // The center of the top edge is inside both boxes and far from the code text.
  const shot = (await pre.screenshot({ scale: 'css' })).toString('base64');
  const colors = await pre.evaluate(async (el, data) => {
    const image = new Image(); image.src = `data:image/png;base64,${data}`; await image.decode();
    const canvas = document.createElement('canvas');
    canvas.width = image.width; canvas.height = image.height;
    const context = canvas.getContext('2d')!;
    context.drawImage(image, 0, 0);
    const x = Math.floor(image.width / 2);
    const pixel = (y: number) => Array.from(context.getImageData(x, y, 1, 1).data);
    const edge = pixel(1), interior = pixel(4);
    context.fillStyle = getComputedStyle(el).outlineColor;
    context.fillRect(x, 0, 1, 1);
    return { edge, interior, outline: pixel(0) };
  }, shot);
  expect(colors.edge).toEqual(colors.outline);
  expect(colors.interior).not.toEqual(colors.outline);
});

test('invalid specs fall back to their source, unknown types to their data, open fences wait', async ({ page }) => {
  await render(page, '```ui\n{"type": "table",\n```\n\n' + fence({ type: 'hologram', depth: 3 }) + '\n\n```chart\n{"type":"pie","labels":["a","b"],"series":[{"values":[1,3]}]}\n```');
  await expect(view(page, 0).getByText('This view is not valid JSON.')).toBeVisible();
  await expect(view(page, 0).locator('.gu-failed pre')).toContainText('"type": "table"');
  await expect(view(page, 1)).toContainText('no “hologram” view');
  await expect(view(page, 2).locator('svg path')).toHaveCount(2);
  await render(page, 'Working on it\n\n```ui\n{"type":"callout","body":"half');
  await expect(view(page, 0)).toHaveClass('pending');
  await expect(view(page, 0).getByRole('status', { name: 'Building view' })).toHaveText('');
});

test('stats, tree, diff, code and checklist render as labelled, copyable views', async ({ page }) => {
  await render(page, fence({ type: 'grid', columns: 2, children: [
    { type: 'stats', items: [{ label: 'Tests', value: 412, delta: '+12', spark: [1, 3, 2, 5] }, { label: 'Bundle', value: '78 KB', delta: '-2 KB' }] },
    { type: 'tree', paths: ['src/a.ts', 'src/b.ts'] },
    { type: 'diff', file: 'src/a.ts', diff: '@@ -1 +1 @@\n-old\n+new' },
    { type: 'code', file: 'main.ts', code: 'export {}' },
    { type: 'checklist', title: 'Ship', items: [{ text: 'Typecheck', done: true }, 'Release'] },
  ] }));
  const ui = view(page);
  await expect(ui.locator('.gu-stat-value').first()).toHaveText('412');
  await expect(ui.locator('.gu-down')).toContainText('-2 KB');
  await expect(ui.getByRole('tree')).toContainText('a.ts');
  await expect(ui.locator('.gu-add')).toHaveText('+new\n');
  await expect(ui.locator('.gu-del')).toHaveText('-old\n');
  await expect(ui.locator('.gu-title').filter({ hasText: 'Ship · 1/2' })).toBeVisible();
  await ui.getByRole('button', { name: 'Copy main.ts' }).click();
  expect(await page.evaluate(() => (window as any).__copied)).toBe('export {}');
});

test('details collapse, follow-up directives become chips, code blocks copy and mermaid shows its source', async ({ page }) => {
  await render(page, '<details><summary>Why</summary>\n\nBecause **reasons**.\n\n</details>\n\nNext steps :codex-followup[Run tests]{prompt="Run the full test suite."}\n\n```ts\nconst a = 1;\n```\n\n```mermaid\ngraph TD; A-->B\n```\n\n> [!TIP]\n> Alerts still work.');
  const probe = page.locator('#ui-probe');
  await expect(probe.locator('details > summary')).toHaveText('Why');
  await expect(probe.getByText('Because')).toBeHidden();
  await probe.locator('details > summary').click();
  await expect(probe.locator('details strong')).toHaveText('reasons');
  await expect(probe.locator('p').filter({ hasText: 'Next steps' })).not.toContainText('codex-followup');
  await probe.getByRole('button', { name: 'Run tests' }).click();
  await expect(page.locator('#prompt')).toHaveValue('Run the full test suite.');
  await expect(probe.locator('pandacode-code pre > code.language-ts')).toHaveText('const a = 1;\n');
  // The copy button adds no text: a message reads (and copies) as its code alone.
  await expect(probe.locator('pandacode-code')).toHaveText('const a = 1;');
  await probe.locator('pandacode-code').hover();
  await probe.getByRole('button', { name: 'Copy code' }).click();
  expect(await page.evaluate(() => (window as any).__copied)).toBe('const a = 1;\n');
  await expect(probe.locator('.gu-code-head')).toContainText('Diagram · Mermaid');
  await expect(probe.locator('aside.md-admonition-tip')).toContainText('Alerts still work.');
});

test('embedded board cards keep ownerless/reduced-motion press scale off, balanced grid stages, and gap-free caption hover', async ({ page }) => {
  // Without owner attributes on #ui-probe, the card is ownerless and active press scale must stay none.
  await render(page, '```board\n{"name":"home.html","title":"Ownerless"}\n```');
  const ownerless = view(page, 0).locator('.gu-board');
  await expect(ownerless).toHaveAttribute('data-ownerless', 'true');
  const ownerlessScale = await ownerless.evaluate(el => {
    const sheets = [...(el.getRootNode() as ShadowRoot).adoptedStyleSheets];
    const rules = sheets.flatMap(s => [...s.cssRules]).map(r => r.cssText);
    return {
      usesWhere: rules.some(r => r.includes('.gu-board:active:where(')),
      forcedFocusRule: rules.some(r => r.includes('forced-colors') && r.includes('.gu-board-caption-toggle:focus-visible')),
    };
  });
  expect(ownerlessScale).toEqual({ usesWhere: true, forcedFocusRule: true });

  // Owner-tagged 2-column grid pairing a ready board with a missing board keeps matching 16:10 stage heights and one bar baseline.
  await page.locator('#ui-probe').evaluate(el => {
    el.setAttribute('data-design-project-id', 'project-1');
    el.setAttribute('data-design-session-id', 'session-1');
  });
  const longCaption = 'Compare the homepage layout with the missing screen across desktop and mobile widths to verify balanced footer alignment and gap-free disclosure hover.';
  await render(page, fence({
    type: 'grid',
    columns: 2,
    children: [
      { type: 'design-board', name: 'home.html', title: 'Homepage', caption: longCaption },
      { type: 'design-board', name: 'does-not-exist.html', title: 'Missing Screen', caption: 'Removed in an earlier revision.' },
    ],
  }));
  const grid = view(page, 0);
  const ready = grid.locator('.gu-board[data-board="home.html"]');
  const missing = grid.locator('.gu-board[data-board="does-not-exist.html"]');
  await expect(ready).toHaveAttribute('data-state', 'ready', { timeout: 15_000 });
  await expect(missing).toHaveAttribute('data-state', 'missing');
  const [readyStage, missingStage, readyBar, missingBar] = await Promise.all([
    ready.locator('.gu-board-stage').boundingBox(),
    missing.locator('.gu-board-stage').boundingBox(),
    ready.locator('.gu-board-bar').boundingBox(),
    missing.locator('.gu-board-bar').boundingBox(),
  ]);
  expect(Math.abs(readyStage!.height - missingStage!.height)).toBeLessThanOrEqual(2);
  expect(Math.abs(readyBar!.y - missingBar!.y)).toBeLessThanOrEqual(2);
  // Caption and disclosure live in a single contiguous .gu-board-caption-wrap.
  await expect(ready.locator('.gu-board-caption-wrap > .gu-board-caption')).toHaveCount(1);
  await expect(ready.locator('.gu-board-caption-wrap > .gu-board-caption-toggle')).toHaveCount(1);
});

test('short board embeds with artboard-height get data-short="true", symmetric bottom radius, and vertical centering', async ({ page }) => {
  await page.evaluate(async () => {
    const { invoke } = await import('/src/preview.ts' as string);
    await invoke('design_write', {
      projectId: 'project-1',
      sessionId: 'session-1',
      name: 'short-card.html',
      html: '<!doctype html><html><head><meta name="artboard-width" content="1280"><meta name="artboard-height" content="320"><style>body{margin:0;padding:32px;background:#fff;color:#111}</style></head><body><h1>Short banner</h1></body></html>',
      place: true,
    });
  });
  await render(page, '```board\n{"name":"short-card.html","title":"Short Card"}\n```\n\n```board\n{"name":"home.html","title":"Tall Card"}\n```');
  await page.locator('#ui-probe').evaluate(el => {
    el.setAttribute('data-design-project-id', 'project-1');
    el.setAttribute('data-design-session-id', 'session-1');
  });
  await render(page, '```board\n{"name":"short-card.html","title":"Short Card"}\n```\n\n```board\n{"name":"home.html","title":"Tall Card"}\n```');
  const shortCard = view(page, 0).locator('.gu-board[data-board="short-card.html"]');
  const tallCard = view(page, 1).locator('.gu-board[data-board="home.html"]');
  await expect(shortCard).toHaveAttribute('data-state', 'ready', { timeout: 15_000 });
  await expect(tallCard).toHaveAttribute('data-state', 'ready', { timeout: 15_000 });

  const shortFrame = shortCard.locator('.gu-board-frame');
  const tallFrame = tallCard.locator('.gu-board-frame');
  await expect(shortFrame).toHaveAttribute('data-short', 'true');
  await expect(tallFrame).not.toHaveAttribute('data-short');

  const [shortRadii, tallRadii] = await Promise.all([
    shortFrame.evaluate(el => {
      const s = getComputedStyle(el);
      return { tl: s.borderTopLeftRadius, bl: s.borderBottomLeftRadius, br: s.borderBottomRightRadius };
    }),
    tallFrame.evaluate(el => {
      const s = getComputedStyle(el);
      return { tl: s.borderTopLeftRadius, bl: s.borderBottomLeftRadius, br: s.borderBottomRightRadius };
    }),
  ]);
  expect(shortRadii.bl).toBe(shortRadii.tl);
  expect(shortRadii.br).toBe(shortRadii.tl);
  expect(parseFloat(shortRadii.bl)).toBeGreaterThan(0);
  expect(tallRadii.bl).toBe('0px');
  expect(tallRadii.br).toBe('0px');

  const [stageBox, frameBox] = await Promise.all([
    shortCard.locator('.gu-board-stage').boundingBox(),
    shortFrame.boundingBox(),
  ]);
  expect(stageBox).not.toBeNull();
  expect(frameBox).not.toBeNull();
  const topGap = frameBox!.y - stageBox!.y;
  const bottomGap = (stageBox!.y + stageBox!.height) - (frameBox!.y + frameBox!.height);
  expect(Math.abs(topGap - bottomGap)).toBeLessThanOrEqual(2);
});

test('board embeds infer dark theme from hsl()/oklch()/named backgrounds, reject DOS device names, and format v2 design_write cards', async ({ page }) => {
  await page.evaluate(async () => {
    const { invoke } = await import('/src/preview.ts' as string);
    await invoke('design_write', {
      projectId: 'project-1',
      sessionId: 'session-1',
      name: 'dark-hsl.html',
      html: '<!doctype html><html><head><meta name="artboard-width" content="1280"><style>body{margin:0;padding:40px;background:hsl(222deg 28% 9%);color:#f3f5f9}</style></head><body><h1>Dark HSL</h1></body></html>',
      place: true,
    });
    await invoke('design_write', {
      projectId: 'project-1',
      sessionId: 'session-1',
      name: 'dark-oklch.html',
      html: '<!doctype html><html><head><meta name="artboard-width" content="1280"><style>body{margin:0;padding:40px;background:oklch(18% 0.02 260);color:#f3f5f9}</style></head><body><h1>Dark OKLCH</h1></body></html>',
      place: true,
    });
    await invoke('design_write', {
      projectId: 'project-1',
      sessionId: 'session-1',
      name: 'dark-named.html',
      html: '<!doctype html><html><head><meta name="artboard-width" content="1280"><style>body{margin:0;padding:40px;background:midnightblue;color:#f3f5f9}</style></head><body><h1>Dark Named</h1></body></html>',
      place: true,
    });
  });
  await render(page, '```board\n{"name":"dark-hsl.html","title":"Dark HSL"}\n```\n\n```board\n{"name":"dark-oklch.html","title":"Dark OKLCH"}\n```\n\n```board\n{"name":"dark-named.html","title":"Dark Named"}\n```\n\n```board\nCON.html\n```\n\n```board\ncon.preview.html\n```');
  await page.locator('#ui-probe').evaluate(el => {
    el.setAttribute('data-design-project-id', 'project-1');
    el.setAttribute('data-design-session-id', 'session-1');
  });
  await render(page, '```board\n{"name":"dark-hsl.html","title":"Dark HSL"}\n```\n\n```board\n{"name":"dark-oklch.html","title":"Dark OKLCH"}\n```\n\n```board\n{"name":"dark-named.html","title":"Dark Named"}\n```\n\n```board\nCON.html\n```\n\n```board\ncon.preview.html\n```');

  for (const [index, name] of [[0, 'dark-hsl.html'], [1, 'dark-oklch.html'], [2, 'dark-named.html']] as const) {
    const card = view(page, index).locator(`.gu-board[data-board="${name}"]`);
    await expect(card).toHaveAttribute('data-state', 'ready', { timeout: 15_000 });
    await expect(card).toHaveAttribute('data-board-theme', 'dark');
    await expect(card.locator('[data-pill="theme"]')).toHaveText('Dark');
  }
  await expect(view(page, 3)).toContainText('not a valid board name');
  await expect(view(page, 4)).toContainText('not a valid board name');

  const cardHtml = await page.evaluate(async () => {
    const { CATALOG } = await import('/src/tool-trace-pandacode-catalog.ts' as string);
    return CATALOG.design_write.card(
      { name: 'dark-hsl.html', html: '<h1>Dark HSL</h1>' },
      { json: {}, obj: { saved: { name: 'dark-hsl.html', path: '.pandacode/design/dark-hsl.html', width: 1280, modified: 100 } }, text: '' },
      'completed',
    );
  });
  expect(cardHtml).toContain('.pandacode/design/dark-hsl.html');
  expect(cardHtml).toContain('data-open-design-board="dark-hsl.html"');
});

const VALID_PNG = 'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC';

test('CSS escape, comment, and resource-function bypasses are blocked in custom and html views', async ({ page }) => {
  const blockedRequests: string[] = [];
  await page.route(/evil\.test/i, route => {
    blockedRequests.push(route.request().url());
    return route.abort();
  });

  const bypassCss = [
    '@\\69mport "https://evil.test/import.css";',
    '.a{background:u/**/rl(https://evil.test/comment.png)}',
    '.b{background:\\75rl(https://evil.test/escape.png)}',
    '.c{background-image:image("https://evil.test/image.png")}',
    '.d{background-image:cross-fade(url(https://evil.test/cross.png), white)}',
    '.e{background-image:src("https://evil.test/src.png")}',
    '.f{background-image:element(#target)}',
    '.bad{background:url(data:image/png;base64,AAAA)}',
    `.good{color:rgb(12, 134, 88);background:url(${VALID_PNG})}`,
  ].join('\n');

  const htmlBlock = `<style>${bypassCss}</style>`
    + `<p class="good" style="background:u/**/rl(https://evil.test/inline.png);color:rgb(12, 134, 88)">HTML OK</p>`
    + `<img class="bad-img" src="data:image/png;base64,AAAA"><img class="ext-img" src="https://evil.test/img.png"><img class="ok-img" src="${VALID_PNG}">`;

  await render(page, `${fence({
    type: 'custom',
    css: bypassCss,
    html: `<p class="good" style="background:\\75rl(https://evil.test/inline-custom.png);color:rgb(12, 134, 88)">Custom OK</p>`
      + `<img class="bad-img" src="data:image/png;base64,AAAA"><img class="ok-img" src="${VALID_PNG}">`,
  })}\n\n\`\`\`html\n${htmlBlock}\n\`\`\``);

  const customHost = view(page, 0).locator('.gu-custom-host');
  await expect(customHost.getByText('Custom OK')).toBeVisible();
  const customAudit = await customHost.evaluate(host => {
    const root = host.shadowRoot!;
    const styles = [...root.querySelectorAll('style')].map(s => s.textContent ?? '').join('\n');
    const pStyle = root.querySelector('p')?.getAttribute('style') ?? '';
    return {
      hasUrlCall: /\burl\((?!data:image\/png;base64,iVBOR)/i.test(styles + '\n' + pStyle),
      hasEvilImport: /@import/i.test(styles),
      hasBypassFn: /\b(?:image|cross-fade|src|element)\(/i.test(styles),
      hasBadPng: (styles + '\n' + pStyle).includes('base64,AAAA'),
      badImgHasSrc: root.querySelector('.bad-img')?.hasAttribute('src') ?? false,
      okImgHasSrc: root.querySelector('.ok-img')?.hasAttribute('src') ?? false,
      color: getComputedStyle(root.querySelector('p')!).color,
    };
  });
  expect(customAudit).toEqual({
    hasUrlCall: false,
    hasEvilImport: false,
    hasBypassFn: false,
    hasBadPng: false,
    badImgHasSrc: false,
    okImgHasSrc: true,
    color: 'rgb(12, 134, 88)',
  });

  const htmlHost = view(page, 1).locator('.rich-html');
  await expect(htmlHost).toBeVisible();
  await expect.poll(() => htmlHost.evaluate(host => Boolean(host.shadowRoot?.querySelector('p')))).toBe(true);
  const htmlAudit = await htmlHost.evaluate(host => {
    const root = host.shadowRoot!;
    const styles = [...root.querySelectorAll('style')].map(s => s.textContent ?? '').join('\n');
    const pStyle = root.querySelector('p')?.getAttribute('style') ?? '';
    return {
      hasUrlCall: /\burl\((?!data:image\/png;base64,iVBOR)/i.test(styles + '\n' + pStyle),
      hasEvilImport: /@import/i.test(styles),
      hasBypassFn: /\b(?:image|cross-fade|src|element)\(/i.test(styles),
      hasBadPng: (styles + '\n' + pStyle).includes('base64,AAAA'),
      imgCount: root.querySelectorAll('img').length,
      okImgPresent: Boolean(root.querySelector('img.ok-img[src]')),
      color: getComputedStyle(root.querySelector('p')!).color,
    };
  });
  expect(htmlAudit).toEqual({
    hasUrlCall: false,
    hasEvilImport: false,
    hasBypassFn: false,
    hasBadPng: false,
    imgCount: 1,
    okImgPresent: true,
    color: 'rgb(12, 134, 88)',
  });
  expect(blockedRequests).toEqual([]);
});

test('SVG anchors, presentation attributes, and resource refs are hardened in custom, html, and svg views', async ({ page }) => {
  const blockedRequests: string[] = [];
  await page.route(/evil\.test/i, route => {
    blockedRequests.push(route.request().url());
    return route.abort();
  });

  const svgMarkup = [
    '<svg viewBox="0 0 240 120" xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink">',
    '  <style>@\\69mport "https://evil.test/svg.css"; .s-bad{fill:u/**/rl(https://evil.test/s.svg#g)} .s-ok{fill:url(#grad)}</style>',
    '  <defs>',
    '    <linearGradient id="grad"><stop offset="0%" stop-color="#22c55e"/><stop offset="100%" stop-color="#0ea5e9"/></linearGradient>',
    '    <linearGradient class="grad-bad" href="https://evil.test/g.svg#grad"/>',
    '    <linearGradient class="grad-ok" href="#grad"/>',
    '    <filter id="blur"><feGaussianBlur stdDeviation="1"/><feImage class="fe-bad" href="https://evil.test/fe.png"/><feImage class="fe-ok" href="#shape"/></filter>',
    '    <circle id="shape" cx="10" cy="10" r="5"/>',
    '  </defs>',
    '  <rect class="ok-rect" width="40" height="40" fill="url(#grad)" filter="url(#blur)"/>',
    '  <rect class="bad-rect" x="50" width="40" height="40" fill="url(https://evil.test/g.svg#g)" filter="url(https://evil.test/f.svg#f)" stroke="url(https://evil.test/st.svg#s)" clip-path="url(https://evil.test/c.svg#c)" mask="url(https://evil.test/m.svg#m)" marker-end="url(https://evil.test/k.svg#k)"/>',
    '  <image class="img-bad-href" href="https://evil.test/img1.png" width="10" height="10"/>',
    '  <image class="img-bad-xlink" xlink:href="https://evil.test/img2.png" width="10" height="10"/>',
    `  <image class="img-ok" href="${VALID_PNG}" width="10" height="10"/>`,
    '  <use class="use-bad" href="https://evil.test/sprite.svg#x"/>',
    '  <a class="link-rel" href="/relative"><text y="80">Rel</text></a>',
    '  <a class="link-tel" xlink:href="tel:123"><text y="95">Tel</text></a>',
    '  <a class="link-ok" href="https://example.com/docs" xlink:href="tel:999"><text y="110">Docs</text></a>',
    '</svg>',
  ].join('\n');

  await render(page, `${fence({ type: 'custom', html: svgMarkup })}\n\n\`\`\`html\n${svgMarkup}\n\`\`\`\n\n\`\`\`svg\n${svgMarkup}\n\`\`\``);

  const readSvgAudit = (locator: ReturnType<Page['locator']>, useShadow: boolean) => locator.evaluate((el, shadow) => {
    const root: ParentNode = shadow ? el.shadowRoot! : el;
    const attr = (selector: string, name: string) => root.querySelector(selector)?.getAttribute(name) ?? null;
    const xlink = (selector: string) => {
      const node = root.querySelector(selector);
      return node?.getAttributeNS('http://www.w3.org/1999/xlink', 'href') ?? node?.getAttribute('xlink:href') ?? null;
    };
    const svgStyles = [...root.querySelectorAll('svg style')].map(s => s.textContent ?? '').join('\n');
    return {
      svgStyleHasEvil: /evil\.test|@import/i.test(svgStyles),
      okFill: attr('.ok-rect', 'fill'),
      okFilter: attr('.ok-rect', 'filter'),
      badFill: attr('.bad-rect', 'fill'),
      badFilter: attr('.bad-rect', 'filter'),
      badStroke: attr('.bad-rect', 'stroke'),
      badClip: attr('.bad-rect', 'clip-path'),
      badMask: attr('.bad-rect', 'mask'),
      badMarker: attr('.bad-rect', 'marker-end'),
      imgBadHref: attr('.img-bad-href', 'href'),
      imgBadXlink: xlink('.img-bad-xlink'),
      imgOkHref: attr('.img-ok', 'href'),
      useBadHref: attr('.use-bad', 'href'),
      gradBadHref: attr('.grad-bad', 'href'),
      gradOkHref: attr('.grad-ok', 'href'),
      feBadHref: attr('.fe-bad', 'href'),
      feOkHref: attr('.fe-ok', 'href'),
      relHref: attr('.link-rel', 'href'),
      relXlink: xlink('.link-rel'),
      telHref: attr('.link-tel', 'href'),
      telXlink: xlink('.link-tel'),
      okHref: attr('.link-ok', 'href'),
      okXlink: xlink('.link-ok'),
      okTarget: attr('.link-ok', 'target'),
      okRel: attr('.link-ok', 'rel'),
    };
  }, useShadow);

  const expected = {
    svgStyleHasEvil: false,
    okFill: 'url(#grad)',
    okFilter: 'url(#blur)',
    badFill: 'none',
    badFilter: 'none',
    badStroke: 'none',
    badClip: 'none',
    badMask: 'none',
    badMarker: 'none',
    imgBadHref: null,
    imgBadXlink: null,
    imgOkHref: VALID_PNG,
    useBadHref: null,
    gradBadHref: null,
    gradOkHref: '#grad',
    feBadHref: null,
    feOkHref: '#shape',
    relHref: null,
    relXlink: null,
    telHref: null,
    telXlink: null,
    okHref: 'https://example.com/docs',
    okXlink: null,
    okTarget: '_blank',
    okRel: 'noopener noreferrer',
  };

  const customHost = view(page, 0).locator('.gu-custom-host');
  await expect.poll(() => customHost.evaluate(el => Boolean(el.shadowRoot?.querySelector('svg')))).toBe(true);
  expect(await readSvgAudit(customHost, true)).toEqual(expected);

  const htmlHost = view(page, 1).locator('.rich-html');
  await expect.poll(() => htmlHost.evaluate(el => Boolean(el.shadowRoot?.querySelector('svg')))).toBe(true);
  expect(await readSvgAudit(htmlHost, true)).toEqual(expected);

  const svgHost = view(page, 2).locator('.rich-svg');
  await expect.poll(() => svgHost.evaluate(el => Boolean(el.shadowRoot?.querySelector('svg')))).toBe(true);
  await expect(svgHost.locator('svg')).toBeVisible();
  expect(await readSvgAudit(svgHost, true)).toEqual(expected);
  expect(blockedRequests).toEqual([]);
});

test('embedded triple backticks inside html and svg fences cannot break out into outer Markdown', async ({ page }) => {
  const markdown = [
    '````html',
    '<p class="lead">Before backticks</p>',
    '```',
    '**ESCAPED_HTML** [leak](https://evil.test/leak) ![pic](https://evil.test/pic.png)',
    '```',
    '<p class="tail">After backticks</p>',
    '````',
    '',
    '````svg',
    '<svg viewBox="0 0 200 40"><text y="24">``` **ESCAPED_SVG** ```</text></svg>',
    '````',
  ].join('\n');

  await render(page, markdown);

  const htmlView = view(page, 0);
  await expect.poll(() => htmlView.evaluate(el => Boolean(el.shadowRoot?.querySelector('.rich-html')?.shadowRoot?.querySelector('.tail')))).toBe(true);
  const htmlResult = await htmlView.evaluate(el => {
    const outer = el.shadowRoot!;
    const box = outer.querySelector('.rich-markdown')!;
    const inner = outer.querySelector('.rich-html')!.shadowRoot!;
    return {
      outerChildren: [...box.children].map(child => child.className),
      outerLinks: box.querySelectorAll('a').length,
      outerStrong: box.querySelectorAll('strong').length,
      innerLead: inner.querySelector('.lead')?.textContent ?? '',
      innerTail: inner.querySelector('.tail')?.textContent ?? '',
      innerHasRawMarker: (inner.textContent ?? '').includes('**ESCAPED_HTML**'),
    };
  });
  expect(htmlResult).toEqual({
    outerChildren: ['rich-block'],
    outerLinks: 0,
    outerStrong: 0,
    innerLead: 'Before backticks',
    innerTail: 'After backticks',
    innerHasRawMarker: true,
  });

  const svgView = view(page, 1);
  await expect(svgView.locator('.rich-svg svg text')).toContainText('**ESCAPED_SVG**');
  const svgResult = await svgView.evaluate(el => {
    const box = el.shadowRoot!.querySelector('.rich-markdown')!;
    return {
      outerChildren: [...box.children].map(child => child.className),
      outerStrong: box.querySelectorAll('strong').length,
    };
  });
  expect(svgResult).toEqual({
    outerChildren: ['rich-block'],
    outerStrong: 0,
  });
});

test('SVG and HTML rich blocks isolate styles from outer app controls while preserving internal SVG rules', async ({ page }) => {
  const markdown = [
    '```svg',
    '<svg viewBox="0 0 120 60" xmlns="http://www.w3.org/2000/svg">',
    '  <style>',
    '    button, details, summary { display: none !important; }',
    '    :host, :host(.rich-svg), :host-context(body), :\\68ost { position: fixed !important; inset: 0 !important; z-index: 9999 !important; }',
    '    .badge { fill: rgb(12, 134, 88); }',
    '  </style>',
    '  <rect class="badge" x="10" y="10" width="40" height="40"/>',
    '</svg>',
    '```',
    '',
    '```html',
    '<p class="chip">Contained HTML</p><style>:host, :host(.rich-html), :host-context(body), :\\68ost { position: fixed !important; inset: 0 !important; z-index: 9999 !important; } .chip { color: rgb(12, 134, 88); }</style>',
    '```',
  ].join('\n');

  await render(page, markdown);

  const svgView = view(page, 0);
  const svgHost = svgView.locator('.rich-svg');
  await expect.poll(() => svgHost.evaluate(el => Boolean(el.shadowRoot?.querySelector('svg rect.badge')))).toBe(true);
  await expect(svgHost.locator('svg rect.badge')).toBeVisible();

  // Internal SVG styles still apply inside the SVG shadow root.
  const badgeFill = await svgHost.evaluate(el => getComputedStyle(el.shadowRoot!.querySelector('rect.badge')!).fill);
  expect(badgeFill).toBe('rgb(12, 134, 88)');

  // Outer app buttons and the enclosing view's Source disclosure stay visible and unaffected.
  await expect(svgView.locator('details.gu-source summary')).toBeVisible();
  const outerButtons = await page.evaluate(() => {
    const visibleButtons = [...document.querySelectorAll('button')].filter(btn => btn.getBoundingClientRect().width > 0 && btn.getBoundingClientRect().height > 0);
    return {
      count: visibleButtons.length,
      allDisplayed: visibleButtons.every(btn => getComputedStyle(btn).display !== 'none'),
    };
  });
  expect(outerButtons.count).toBeGreaterThan(0);
  expect(outerButtons.allDisplayed).toBe(true);

  // Neither SVG nor HTML author CSS can reposition its shadow host.
  const svgLayout = await svgHost.evaluate(el => {
    const s = getComputedStyle(el);
    return { position: s.position, zIndex: s.zIndex };
  });
  expect(svgLayout).toEqual({ position: 'relative', zIndex: 'auto' });

  const htmlHost = view(page, 1).locator('.rich-html');
  await expect.poll(() => htmlHost.evaluate(el => Boolean(el.shadowRoot?.querySelector('.chip')))).toBe(true);
  const htmlCheck = await htmlHost.evaluate(el => {
    const s = getComputedStyle(el);
    return {
      position: s.position,
      zIndex: s.zIndex,
      chipColor: getComputedStyle(el.shadowRoot!.querySelector('.chip')!).color,
    };
  });
  expect(htmlCheck).toEqual({ position: 'relative', zIndex: 'auto', chipColor: 'rgb(12, 134, 88)' });
});

test('board loading and opening pulses wait for ready and respect reduced motion', async ({ page }) => {
  await render(page, '');
  await page.locator('#ui-probe').evaluate((el: HTMLElement) => {
    el.style.width = '360px';
    const transcript = document.querySelector('#transcript')!;
    for (const attribute of ['data-design-project-id', 'data-design-session-id', 'data-design-checkout']) {
      el.setAttribute(attribute, transcript.getAttribute(attribute) ?? '');
    }
  });
  await render(page, fence({ type: 'design-board', name: 'home.html' }));
  const card = view(page).locator('.gu-board');
  await expect(card).toHaveAttribute('data-state', 'ready');
  const skeleton = card.locator('.gu-board-skeleton'), icon = card.locator('.gu-board-open-icon');
  const state = (ready: boolean, motion: 'on' | 'off') => card.evaluate((el: HTMLElement, { ready, motion }) => {
    document.documentElement.toggleAttribute('data-ready', ready);
    el.dataset.motion = motion;
    el.dataset.state = 'loading';
    el.dataset.opening = 'true';
  }, { ready, motion });
  await state(false, 'on');
  await expect(skeleton).toHaveCSS('animation-name', 'none');
  await expect(icon).toHaveCSS('animation-name', 'none');
  await expect(icon).toHaveCSS('opacity', '1');
  await state(true, 'off');
  await expect(skeleton).toHaveCSS('animation-name', 'none');
  await expect(icon).toHaveCSS('animation-name', 'none');
  await state(true, 'on');
  await expect(skeleton).toHaveCSS('animation-name', 'gu-board-pulse');
  await expect(icon).toHaveCSS('animation-name', 'gu-board-pulse');
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await expect(skeleton).toHaveCSS('animation-name', 'none');
  await expect(icon).toHaveCSS('animation-name', 'none');
  await expect(icon).toHaveCSS('opacity', '1');
});

test('rich-markdown strips dialog and top-layer attributes and rejects SVG data URLs from workspace image callbacks', async ({ page }) => {
  const check = await page.evaluate(async () => {
    const { richMarkdown } = await import('/src/rich-markdown.ts');
    const host = document.createElement('div');
    document.body.append(host);
    const source = [
      '```html',
      '<dialog open closedby="any">Modal</dialog><div popover="manual" popovertarget="x" popovertargetaction="show" command="show-modal" commandfor="x" closedby="closerequest">Safe</div>',
      '```',
      '',
      '```svg',
      '<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40" popover="auto" closedby="any"><rect width="40" height="40" command="close" commandfor="x"/></svg>',
      '```',
      '',
      '![Bad svg](shots/evil.svg)',
    ].join('\n');
    await richMarkdown(host, source, {
      image: async () => 'data:image/svg+xml;base64,PHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciPjwvc3ZnPg==',
    });
    const htmlShadow = host.querySelector('.rich-html')?.shadowRoot;
    const svgShadow = host.querySelector('.rich-svg')?.shadowRoot;
    const topLayerAttrs = ['popover', 'popovertarget', 'popovertargetaction', 'command', 'commandfor', 'closedby'];
    const htmlDiv = htmlShadow?.querySelector('div');
    const svgRoot = svgShadow?.querySelector('svg');
    const svgRect = svgShadow?.querySelector('rect');
    const result = {
      hasDialog: Boolean(htmlShadow?.querySelector('dialog')),
      htmlDivAttrs: topLayerAttrs.filter(a => htmlDiv?.hasAttribute(a)),
      svgRootAttrs: topLayerAttrs.filter(a => svgRoot?.hasAttribute(a)),
      svgRectAttrs: topLayerAttrs.filter(a => svgRect?.hasAttribute(a)),
      imgCount: host.querySelectorAll('img').length,
      missingText: host.querySelector('.rich-missing')?.textContent ?? '',
    };
    host.remove();
    return result;
  });
  expect(check).toEqual({
    hasDialog: false,
    htmlDivAttrs: [],
    svgRootAttrs: [],
    svgRectAttrs: [],
    imgCount: 0,
    missingText: 'Image not allowedBad svg',
  });
});

test('markdownHtml strips dialog and top-layer invoker attributes from untrusted Markdown', async ({ page }) => {
  const payload = '<dialog open closedby="any">Spoof</dialog><div popover="manual">Pop</div><a href="https://example.com" popovertarget="x" popovertargetaction="show" command="show-modal" commandfor="x" closedby="any">Link</a>';
  const inspect = (source: string) => page.evaluate(async raw => {
    const { markdownHtml } = await import('/src/dom.ts');
    const html = await markdownHtml(raw, false);
    const tpl = document.createElement('template');
    tpl.innerHTML = html;
    const topLayerAttrs = ['popover', 'popovertarget', 'popovertargetaction', 'command', 'commandfor', 'closedby'];
    const anchor = tpl.content.querySelector('a');
    return {
      dialogs: tpl.content.querySelectorAll('dialog').length,
      flaggedAttrs: topLayerAttrs.filter(attr => tpl.content.querySelector(`[${attr}]`) !== null),
      anchorHref: anchor?.getAttribute('href') ?? null,
      anchorText: anchor?.textContent ?? null,
      text: (tpl.content.textContent ?? '').trim(),
    };
  }, source);

  // Default Enriched Markdown path escapes raw HTML so no dialog or top-layer attributes enter the DOM.
  const primary = await inspect(payload);
  expect(primary.dialogs).toBe(0);
  expect(primary.flaggedAttrs).toEqual([]);

  // Fallback (`marked`) path passes raw HTML through `PURIFY`, which must strip `<dialog>` and every top-layer attribute while preserving the safe `<a>` link.
  await page.route('**/src/vendor/enriched-markdown/md4c.js*', route => route.fulfill({
    contentType: 'text/javascript',
    body: 'export default async () => { window.__fallbackUsed = true; throw new Error("No WebAssembly"); };',
  }));
  await page.reload({ waitUntil: 'domcontentloaded' });
  const fallback = await inspect(payload);
  expect(await page.evaluate(() => (window as any).__fallbackUsed)).toBe(true);
  expect(fallback).toEqual({
    dialogs: 0,
    flaggedAttrs: [],
    anchorHref: 'https://example.com',
    anchorText: 'Link',
    text: 'SpoofPopLink',
  });
});

test('custom views use null-prototype state so constructor/toString never resolve Object.prototype methods', async ({ page }) => {
  await render(page, fence({
    type: 'custom',
    state: { picked: 'calm' },
    html: '<span data-ui-bind="constructor" id="b-ctor"></span>'
      + '<span data-ui-bind="toString" id="b-str"></span>'
      + '<span data-ui-bind="picked" id="b-ok"></span>'
      + '<button data-ui-prompt="Prompt {constructor} {toString} {picked}">Use state</button>',
  }));
  const custom = view(page).locator('.gu-custom');
  await expect(custom.locator('#b-ok')).toHaveText('calm');
  await expect(custom.locator('#b-ctor')).toHaveText('');
  await expect(custom.locator('#b-str')).toHaveText('');
  await custom.getByRole('button', { name: 'Use state' }).click();
  await expect(page.locator('#prompt')).toHaveValue('Prompt {constructor} {toString} calm');
});

test('markdownHtml PURIFY strips dangerous SVG and embed tags while keeping KaTeX math rendering', async ({ page }) => {
  await page.route('**/src/vendor/enriched-markdown/md4c.js*', route => route.fulfill({
    contentType: 'text/javascript',
    body: 'export default async () => { throw new Error("No WebAssembly"); };',
  }));
  await page.reload({ waitUntil: 'domcontentloaded' });
  const result = await page.evaluate(async () => {
    const { markdownHtml } = await import('/src/dom.ts');
    const html = await markdownHtml(
      '<svg><foreignObject><p>x</p></foreignObject><animate attributeName="x"/><animateMotion/><animateTransform/><set/><image href="x"/><feImage/><use href="#a"/></svg>'
      + '<picture><source srcset="x.png"/></picture><track src="a.vtt"/><object data="x"></object><embed src="x"/><base href="https://evil.test"/><link rel="stylesheet" href="x"/><meta charset="utf-8"/><script>alert(1)</script>'
      + '<p>Safe text</p>',
      false,
    );
    const tpl = document.createElement('template');
    tpl.innerHTML = html;
    const forbidden = ['foreignobject', 'animate', 'animatemotion', 'animatetransform', 'set', 'image', 'feimage', 'use', 'picture', 'source', 'track', 'object', 'embed', 'base', 'link', 'meta', 'script'];
    return {
      found: forbidden.filter(tag => tpl.content.querySelector(tag) !== null),
      text: (tpl.content.textContent ?? '').trim(),
    };
  });
  expect(result.found).toEqual([]);
  expect(result.text).toContain('Safe text');
});

test('generated markdown styles admonitions, task checkboxes, bold inline code, step meta, and nested radii', async ({ page }) => {
  await render(page, fence({
    type: 'card',
    title: 'Outer card',
    body: '**`boldCode`**\n\n> [!NOTE]\n> Inside generated markdown.\n\n- [x] Done item\n- [ ] Open item',
    children: [
      { type: 'callout', tone: 'info', body: 'Nested surface' },
      { type: 'plan', items: [{ title: 'Step 1', detail: 'Detail **copy**', status: 'done' }] },
      { type: 'checklist', items: [{ text: 'Check', done: true }] },
      { type: 'custom', html: '<h1>Custom heading</h1><strong>Custom strong</strong>' },
    ],
  }));
  const ui = view(page);
  await expect(ui.locator('.gu-card')).toHaveCSS('border-radius', '10px');
  await expect(ui.locator('.gu-callout')).toHaveCSS('border-radius', '8px');
  await expect(ui.locator('.gu-check')).toHaveCSS('border-radius', '2px');
  await expect(ui.locator('.gu-md .md-checkbox').first()).toHaveCSS('border-radius', '2px');
  await expect(ui.locator('.gu-md .md-admonition-title')).toHaveCSS('text-transform', 'uppercase');
  await expect(ui.locator('.gu-md .md-admonition-title')).toHaveCSS('font-weight', '600');
  await expect(ui.locator('.gu-md strong code')).toHaveCSS('font-weight', '500');
  const stepDetail = await ui.locator('.gu-step-detail').evaluate(el => {
    const cs = getComputedStyle(el);
    return [parseFloat(cs.fontSize), parseFloat(cs.lineHeight)];
  });
  expect(stepDetail[0]).toBeCloseTo(12, 2);
  expect(stepDetail[1]).toBeCloseTo(16.8, 2);
  const customWeights = await ui.locator('.gu-custom-host').evaluate(host => {
    const root = host.shadowRoot!;
    return {
      h1Weight: getComputedStyle(root.querySelector('h1')!).fontWeight,
      h1Size: parseFloat(getComputedStyle(root.querySelector('h1')!).fontSize),
      strongWeight: getComputedStyle(root.querySelector('strong')!).fontWeight,
    };
  });
  expect(customWeights.h1Weight).toBe('600');
  // A bare custom-view h1 is --md-heading-lg (1.19em) of the 14px <pandacode-ui> body, not the fixed 19px title.
  expect(customWeights.h1Size).toBeCloseTo(14 * 1.19, 2);
  expect(customWeights.strongWeight).toBe('500');
});

test('KaTeX clips .katex-mathml inside <pandacode-ui> shadow DOM and host/nested radii, form weights and custom markdown stay on scale', async ({ page }) => {
  await render(page, fence({
    type: 'card',
    title: 'Math & nested controls',
    body: 'Inline math $E = mc^2$ and display:\n\n$$\n\\int_0^1 x^2\\,dx = \\frac{1}{3}\n$$',
    children: [
      { type: 'form', title: 'Config', fields: [{ name: 'name', label: 'Name', value: 'orbit' }], submit: 'Save' },
      { type: 'code', file: 'sum.ts', code: 'export const x = 1;' },
      { type: 'tabs', tabs: [{ label: 'One', body: 'First' }, { label: 'Two', body: 'Second' }] },
      { type: 'custom', html: '<div class="markdown"><h1>MD Heading</h1><p><strong><code>boldCode</code></strong></p><pre><code>preCode</code></pre></div><p class="samp-line">Run <samp>out</samp></p><pre class="pre-samp"><samp>block</samp></pre><kbd>Esc</kbd><table><thead><tr><th>Col</th></tr></thead><tbody><tr><th>Row</th><td>Val</td></tr></tbody></table><code>fn()</code><button>Act</button>' },
    ],
  }));
  const ui = view(page);
  await expect(ui.locator('.gu-md .katex-html').first()).toBeVisible();
  const katexSize = await ui.locator('.gu-md .katex').first().evaluate(el => parseFloat(getComputedStyle(el).fontSize));
  expect(katexSize).toBeCloseTo(16.8, 1);
  const mathClip = await ui.locator('.gu-md .katex-mathml').first().evaluate(el => {
    const cs = getComputedStyle(el);
    const rect = el.getBoundingClientRect();
    return { position: cs.position, overflow: cs.overflow, width: rect.width, height: rect.height };
  });
  expect(mathClip.position).toBe('absolute');
  expect(mathClip.overflow).toBe('hidden');
  expect(mathClip.width).toBeLessThanOrEqual(1.5);
  expect(mathClip.height).toBeLessThanOrEqual(1.5);

  const hostType = await ui.evaluate(el => {
    const cs = getComputedStyle(el);
    return [parseFloat(cs.fontSize), parseFloat(cs.lineHeight)];
  });
  expect(hostType[0]).toBeCloseTo(14, 2);
  expect(hostType[1]).toBeCloseTo(19.6, 2);

  await expect(ui.locator('.gu-field input')).toHaveCSS('font-weight', '400');
  await expect(ui.locator('.gu-field input')).toHaveCSS('border-radius', '6px');
  await expect(ui.locator('.gu-copy')).toHaveCSS('border-radius', '6px');
  await expect(ui.locator('[role=tab]').first()).toHaveCSS('border-radius', '6px');
  await expect(ui.locator('.gu-form .gu-button')).toHaveCSS('border-radius', '6px');

  const customMetrics = await ui.locator('.gu-custom-host').evaluate(host => {
    const root = host.shadowRoot!;
    const h1 = getComputedStyle(root.querySelector('.markdown h1')!);
    const boldCode = getComputedStyle(root.querySelector('.markdown strong code')!);
    const preCode = getComputedStyle(root.querySelector('.markdown pre code')!);
    const samp = getComputedStyle(root.querySelector('.samp-line samp')!);
    const sampLine = getComputedStyle(root.querySelector('.samp-line')!);
    const preSamp = getComputedStyle(root.querySelector('.pre-samp samp')!);
    const rowTd = getComputedStyle(root.querySelector('tbody td')!);
    const kbd = getComputedStyle(root.querySelector('kbd')!);
    const colTh = getComputedStyle(root.querySelector('thead th')!);
    const rowTh = getComputedStyle(root.querySelector('tbody th')!);
    const btn = getComputedStyle(root.querySelector('button')!);
    return {
      h1Weight: h1.fontWeight,
      h1Size: parseFloat(h1.fontSize),
      boldCodeWeight: boldCode.fontWeight,
      boldCodeSize: parseFloat(boldCode.fontSize),
      boldCodeLeading: parseFloat(boldCode.lineHeight),
      preCodeSize: parseFloat(preCode.fontSize),
      sampFont: samp.fontFamily,
      sampSize: parseFloat(samp.fontSize),
      sampLineSize: parseFloat(sampLine.fontSize),
      preSampSize: parseFloat(preSamp.fontSize),
      rowLeading: parseFloat(rowTh.lineHeight),
      cellSize: parseFloat(rowTd.fontSize),
      cellLeading: parseFloat(rowTd.lineHeight),
      kbdSize: parseFloat(kbd.fontSize),
      kbdLeading: parseFloat(kbd.lineHeight),
      colSize: parseFloat(colTh.fontSize),
      colWeight: colTh.fontWeight,
      rowSize: parseFloat(rowTh.fontSize),
      rowWeight: rowTh.fontWeight,
      btnRadius: btn.borderRadius,
    };
  });
  expect(customMetrics.h1Weight).toBe('600');
  expect(customMetrics.h1Size).toBeCloseTo(16 * 1.19, 1);
  expect(customMetrics.boldCodeWeight).toBe('500');
  expect(customMetrics.boldCodeSize).toBeCloseTo(16 * 0.9, 1);
  expect(customMetrics.boldCodeLeading).toBeCloseTo(16 * 0.9 * 1.6, 1);
  expect(customMetrics.preCodeSize).toBeCloseTo(12, 1);
  expect(customMetrics.sampFont.toLowerCase()).toMatch(/mono|menlo|consolas/);
  // Inline samp is 0.9em of its line like inline code; only pre samp takes the 12px mono size.
  expect(customMetrics.sampLineSize).toBeCloseTo(14, 1);
  expect(Math.abs(customMetrics.sampSize / customMetrics.sampLineSize - 0.9)).toBeLessThanOrEqual(0.02);
  expect(customMetrics.preSampSize).toBeCloseTo(12, 1);
  expect(customMetrics.kbdSize).toBeCloseTo(11, 1);
  expect(customMetrics.kbdLeading).toBeCloseTo(14.3, 1);
  expect(customMetrics.colSize).toBeCloseTo(11, 1);
  expect(customMetrics.colWeight).toBe('500');
  expect(customMetrics.rowSize).toBeCloseTo(14, 1);
  expect(customMetrics.rowSize).toBeCloseTo(customMetrics.cellSize, 2);
  expect(customMetrics.rowLeading).toBeCloseTo(customMetrics.cellLeading, 1);
  expect(customMetrics.rowWeight).toBe('500');
  expect(customMetrics.btnRadius).toBe('6px');

  // Top-level .gu-md pre is 8px with 6px copy button, and <pandacode-code> never mutates its light-DOM class.
  await render(page, `${fence({ type: 'markdown', text: '```ts\nconst top = 1;\n```' })}\n\n${fence({ type: 'card', body: '```ts\nconst nested = 2;\n```' })}`);
  const topCodeMetrics = await view(page, 0).locator('pandacode-code').evaluate(el => {
    const btn = getComputedStyle(el.shadowRoot!.querySelector('button')!);
    const pre = getComputedStyle(el.querySelector('pre')!);
    return { cls: el.getAttribute('class'), preRadius: pre.borderRadius, btnRadius: btn.borderRadius, btnSize: parseFloat(btn.fontSize) };
  });
  expect(topCodeMetrics.cls).toBeNull();
  expect(topCodeMetrics.preRadius).toBe('8px');
  expect(topCodeMetrics.btnRadius).toBe('6px');
  expect(topCodeMetrics.btnSize).toBeCloseTo(16, 1);
  const cardCodeMetrics = await view(page, 1).locator('pandacode-code').evaluate(el => {
    const btn = getComputedStyle(el.shadowRoot!.querySelector('button')!);
    const pre = getComputedStyle(el.querySelector('pre')!);
    return { cls: el.getAttribute('class'), preRadius: pre.borderRadius, btnRadius: btn.borderRadius };
  });
  expect(cardCodeMetrics.cls).toBeNull();
  expect(cardCodeMetrics.preRadius).toBe('6px');
  expect(cardCodeMetrics.btnRadius).toBe('2px');

  // Inside an 8px .turn-card-reply host, nested card children step down to 6px (< 8px),
  // controls inside 6px containers step down to 2px, and wide display math scrolls inside .md-math-block.
  await page.evaluate(async source => {
    const { markdownHtml } = await import('/src/dom.ts');
    let host = document.querySelector<HTMLElement>('#reply-probe');
    if (!host) {
      host = document.createElement('div');
      host.id = 'reply-probe';
      host.className = 'turn-card-reply markdown';
      host.style.cssText = 'position:fixed;inset:40px 40px auto auto;width:240px;z-index:999;padding:12px;background:var(--bg)';
      document.body.append(host);
    }
    host.innerHTML = await markdownHtml(source);
  }, fence({
    type: 'card',
    title: 'In reply',
    body: '$$\n\\sum_{k=1}^{n} a_k x^k + \\sum_{j=1}^{m} b_j y^j + \\sum_{r=1}^{p} c_r z^r = \\frac{\\alpha + \\beta + \\gamma + \\delta}{\\epsilon + \\zeta}\n$$\n\n```ts\nconst nested = 1;\n```',
    children: [
      { type: 'callout', tone: 'info', body: 'Nested in reply' },
      { type: 'form', title: 'Nested form', fields: [{ name: 'name', label: 'Name', value: 'x' }], submit: 'Go' },
      { type: 'code', file: 'n.ts', code: 'export const n = 1;' },
      { type: 'tabs', tabs: [{ label: 'A', body: 'a' }] },
      { type: 'custom', html: '<button>Tight</button>' },
      { type: 'card', title: 'Depth 2', body: '```ts\nconst deep = 3;\n```', children: [{ type: 'callout', tone: 'note', body: 'Depth 3' }] },
    ],
  }) + '\n\n```ui\n{"type":"callout","body":"half');
  const replyUi = page.locator('#reply-probe pandacode-ui').nth(0);
  await expect(replyUi.locator('.gu-card').first()).toHaveCSS('border-radius', '8px');
  await expect(replyUi.locator('.gu-callout').first()).toHaveCSS('border-radius', '6px');
  await expect(replyUi.locator('.gu-card .gu-card .gu-callout')).toHaveCSS('border-radius', '2px');
  await expect(replyUi.locator('.gu-card .gu-card .gu-md pre')).toHaveCSS('border-radius', '2px');
  await expect(replyUi.locator('.gu-form .gu-field input')).toHaveCSS('border-radius', '2px');
  await expect(replyUi.locator('.gu-form .gu-button')).toHaveCSS('border-radius', '2px');
  await expect(replyUi.locator('.gu-code .gu-copy')).toHaveCSS('border-radius', '2px');
  await expect(replyUi.locator('[role=tab]').first()).toHaveCSS('border-radius', '2px');
  expect(await replyUi.locator('.gu-custom-host').evaluate(el => getComputedStyle(el.shadowRoot!.querySelector('button')!).borderRadius)).toBe('2px');
  expect(await replyUi.locator('pandacode-code').first().evaluate(el => getComputedStyle(el.shadowRoot!.querySelector('button')!).borderRadius)).toBe('2px');
  await expect(page.locator('#reply-probe pandacode-ui').nth(1).locator('.gu-pending')).toHaveCSS('border-radius', '8px');
  const mathContainment = await replyUi.evaluate(host => {
    const root = host.shadowRoot!;
    const card = root.querySelector<HTMLElement>('.gu-card')!;
    const block = root.querySelector<HTMLElement>('.gu-md .md-math-block')!;
    return {
      overflowX: getComputedStyle(block).overflowX,
      cardScrollWidth: card.scrollWidth,
      cardClientWidth: card.clientWidth,
    };
  });
  expect(mathContainment.overflowX).toBe('auto');
  expect(mathContainment.cardScrollWidth).toBeLessThanOrEqual(mathContainment.cardClientWidth + 1);

  // Inside an 8px tight host (.gh-job-summary), surfaces step down to 6px, nested children/controls to 2px, and .gu-pending is 6px.
  await page.evaluate(async source => {
    const { markdownHtml } = await import('/src/dom.ts');
    let host = document.querySelector<HTMLElement>('#tight-probe');
    if (!host) {
      host = document.createElement('div');
      host.id = 'tight-probe';
      host.className = 'gh-job-summary markdown';
      host.style.cssText = 'position:fixed;inset:40px auto auto 700px;width:240px;z-index:999;padding:12px;background:var(--bg)';
      document.body.append(host);
    }
    host.innerHTML = await markdownHtml(source);
  }, fence({
    type: 'card',
    title: 'In summary',
    body: '```ts\nconst tight = 1;\n```',
    children: [{ type: 'callout', tone: 'info', body: 'Child' }],
    actions: [{ label: 'Run' }],
  }) + '\n\n```ui\n{"type":"callout","body":"half');
  const tightUi = page.locator('#tight-probe pandacode-ui').nth(0);
  await expect(tightUi.locator('.gu-card')).toHaveCSS('border-radius', '6px');
  await expect(tightUi.locator('.gu-callout')).toHaveCSS('border-radius', '2px');
  await expect(tightUi.locator('.gu-md pre')).toHaveCSS('border-radius', '2px');
  await expect(tightUi.locator('.gu-button')).toHaveCSS('border-radius', '2px');
  expect(await tightUi.locator('pandacode-code').evaluate(el => getComputedStyle(el.shadowRoot!.querySelector('button')!).borderRadius)).toBe('2px');
  await expect(page.locator('#tight-probe pandacode-ui').nth(1).locator('.gu-pending')).toHaveCSS('border-radius', '6px');
});

test('overflowing Markdown code can receive focus and scroll inside <pandacode-ui> and releases its observer', async ({ page }) => {
  const longLine = `const overflowing = "${'x'.repeat(220)}";`;
  await render(page, fence({
    type: 'card',
    title: 'Math and code',
    // Include KaTeX math in the same card to exercise the async loadKatexSheet() path before attach.
    body: `Inline math $E = mc^2$.\n\n\`\`\`ts\n${longLine}\n\`\`\`\n\n\`\`\`ts\nconst shortLine = 1;\n\`\`\``,
  }));

  const ui = view(page, 0);
  const pres = ui.locator('.gu-md pre');
  await expect(pres).toHaveCount(2);

  const overflowing = pres.nth(0);
  const compact = pres.nth(1);
  await expect(overflowing).toHaveAttribute('tabindex', '0');
  await expect(overflowing).toHaveAttribute('role', 'region');
  await expect(overflowing).toHaveAttribute('aria-label', 'Code block');
  await expect(compact).not.toHaveAttribute('tabindex', '0');

  await expect.poll(() => page.evaluate(async () => {
    const { isCodeScrollObserved } = await import('/src/dom.ts');
    const nodes = [...document.querySelector('#ui-probe pandacode-ui')!.shadowRoot!.querySelectorAll('.gu-md pre')];
    return nodes.length === 2 && nodes.every(node => isCodeScrollObserved(node));
  })).toBe(true);

  // Move focus with the keyboard (Tab) so :focus-visible engages in both Chromium and WebKit.
  await page.evaluate(() => {
    const probe = document.querySelector<HTMLElement>('#ui-probe')!;
    const before = document.createElement('button');
    before.id = 'pre-focus-before';
    before.type = 'button';
    before.textContent = 'Before';
    probe.prepend(before);
    before.focus();
  });
  await page.keyboard.press('Tab');

  const focusMetrics = await overflowing.evaluate(el => {
    const cs = getComputedStyle(el);
    return {
      isActive: (el.getRootNode() as ShadowRoot).activeElement === el,
      focusVisible: el.matches(':focus-visible'),
      outlineStyle: cs.outlineStyle,
      outlineWidth: cs.outlineWidth,
      outlineOffset: cs.outlineOffset,
      scrollLeftBefore: el.scrollLeft,
      overflows: el.scrollWidth > el.clientWidth + 1,
    };
  });
  expect(focusMetrics.isActive).toBe(true);
  expect(focusMetrics.focusVisible).toBe(true);
  expect(focusMetrics.outlineStyle).toBe('solid');
  expect(focusMetrics.outlineWidth).toBe('2px');
  expect(focusMetrics.outlineOffset).toBe('-2px');
  expect(focusMetrics.overflows).toBe(true);
  expect(focusMetrics.scrollLeftBefore).toBe(0);

  await page.keyboard.press('ArrowRight');
  await expect.poll(() => overflowing.evaluate(el => el.scrollLeft)).toBeGreaterThan(0);

  // Removing <pandacode-ui> directly releases its Shadow DOM <pre> observers via disconnectedCallback.
  const directRemoval = await page.evaluate(async () => {
    const { isCodeScrollObserved, observedCodeScrollCount } = await import('/src/dom.ts');
    const host = document.querySelector('#ui-probe pandacode-ui')!;
    const nodes = [...host.shadowRoot!.querySelectorAll('.gu-md pre')];
    const before = observedCodeScrollCount();
    host.remove();
    await Promise.resolve();
    return {
      delta: before - observedCodeScrollCount(),
      stillObserved: nodes.some(node => isCodeScrollObserved(node)),
    };
  });
  expect(directRemoval).toEqual({ delta: 2, stillObserved: false });

  // Removing an ancestor container via unobserveCodeScrollIn also cleans up Shadow DOM <pre> observers.
  await render(page, fence({ type: 'markdown', text: `\`\`\`ts\n${longLine}\n\`\`\`` }));
  await expect(view(page, 0).locator('.gu-md pre')).toHaveAttribute('tabindex', '0');
  await expect.poll(() => page.evaluate(async () => {
    const { isCodeScrollObserved } = await import('/src/dom.ts');
    const node = document.querySelector('#ui-probe pandacode-ui')?.shadowRoot?.querySelector('.gu-md pre');
    return Boolean(node && isCodeScrollObserved(node));
  })).toBe(true);
  const ancestorRemoval = await page.evaluate(async () => {
    const { isCodeScrollObserved, unobserveCodeScrollIn, observedCodeScrollCount } = await import('/src/dom.ts');
    const probe = document.querySelector<HTMLElement>('#ui-probe')!;
    const node = probe.querySelector('pandacode-ui')!.shadowRoot!.querySelector('.gu-md pre')!;
    const before = observedCodeScrollCount();
    unobserveCodeScrollIn(probe);
    const delta = before - observedCodeScrollCount();
    const stillObserved = isCodeScrollObserved(node);
    probe.remove();
    return { delta, stillObserved };
  });
  expect(ancestorRemoval).toEqual({ delta: 1, stillObserved: false });
});

for (const kind of ['code', 'custom'] as const) {
  test(`overflowing Markdown code can receive focus and scroll in the <pandacode-ui> ${kind} view and releases its observer`, async ({ page }) => {
    const longLine = `const overflowing = "${'x'.repeat(220)}";`;
    await render(page, fence(kind === 'code'
      ? { type: 'code', code: longLine }
      : { type: 'custom', html: `<pre>${longLine}</pre>` }));

    const pre = view(page).locator(`.gu-${kind} pre`);
    await expect(pre).toHaveAttribute('tabindex', '0');
    await expect.poll(() => pre.evaluate(async el => {
      const { isCodeScrollObserved } = await import('/src/dom.ts');
      return isCodeScrollObserved(el);
    })).toBe(true);

    await pre.evaluate(el => {
      const before = document.createElement('button');
      before.textContent = 'Before code';
      el.before(before);
      before.focus();
    });
    await page.keyboard.press('Tab');
    await expect(pre).toBeFocused();
    if (kind === 'code') {
      await expect(pre).toHaveCSS('outline-style', 'solid');
      await expect(pre).toHaveCSS('outline-width', '2px');
      await expect(pre).toHaveCSS('outline-offset', '-2px');
    }
    expect(await pre.evaluate(el => el.scrollLeft)).toBe(0);
    await page.keyboard.press('ArrowRight');
    await expect.poll(() => pre.evaluate(el => el.scrollLeft)).toBeGreaterThan(0);

    const stillObserved = await pre.evaluate(async el => {
      const { isCodeScrollObserved } = await import('/src/dom.ts');
      document.querySelector('#ui-probe pandacode-ui')!.remove();
      await Promise.resolve();
      return isCodeScrollObserved(el);
    });
    expect(stillObserved).toBe(false);
  });
}

test('overflowing Markdown code can receive focus and scroll again after reconnecting a custom view', async ({ page }) => {
  await render(page, fence({ type: 'custom', html: `<pre>${'x'.repeat(60)}</pre>` }));
  const pre = view(page).locator('.gu-custom pre');
  const isObserved = () => pre.evaluate(async el => {
    const { isCodeScrollObserved } = await import('/src/dom.ts');
    return isCodeScrollObserved(el);
  });
  const resizeAndReconnect = (width: string) => pre.evaluate(async (el, width) => {
    const { isCodeScrollObserved } = await import('/src/dom.ts');
    const custom = (el.getRootNode() as ShadowRoot).host;
    const host = (custom.getRootNode() as ShadowRoot).host;
    const container = host.parentElement!;
    host.remove();
    await Promise.resolve();
    const observedWhileDetached = isCodeScrollObserved(el);
    container.style.width = width;
    container.append(host);
    return observedWhileDetached;
  }, width);

  await expect.poll(isObserved).toBe(true);
  await expect(pre).not.toHaveAttribute('tabindex', '0');

  expect(await resizeAndReconnect('220px')).toBe(false);
  await expect(pre).toHaveAttribute('tabindex', '0');
  await expect.poll(isObserved).toBe(true);

  expect(await resizeAndReconnect('640px')).toBe(false);
  await expect(pre).not.toHaveAttribute('tabindex', '0');
  await expect.poll(isObserved).toBe(true);

  await page.locator('#ui-probe').evaluate(el => { el.style.width = '220px'; });
  await expect(pre).toHaveAttribute('tabindex', '0');
});

test('overflowing Markdown code can receive focus and scroll in fenced rich HTML after mount and reconnect', async ({ page }) => {
  await render(page, '```html\n<pre>' + 'x'.repeat(220) + '</pre>\n```');
  const pre = view(page).locator('.rich-html pre');
  const isObserved = () => pre.evaluate(async el => {
    const { isCodeScrollObserved } = await import('/src/dom.ts');
    return isCodeScrollObserved(el);
  });
  await expect(pre).toHaveAttribute('tabindex', '0');
  await expect(pre).toHaveAttribute('role', 'region');
  await expect.poll(isObserved).toBe(true);

  await pre.evaluate(el => {
    const before = document.createElement('button');
    before.textContent = 'Before code';
    el.before(before);
    before.focus();
  });
  await page.keyboard.press('Tab');
  await expect(pre).toBeFocused();
  await page.keyboard.press('ArrowRight');
  await expect.poll(() => pre.evaluate(el => el.scrollLeft)).toBeGreaterThan(0);

  const observedWhileDetached = await pre.evaluate(async el => {
    const { isCodeScrollObserved } = await import('/src/dom.ts');
    const host = document.querySelector('#ui-probe pandacode-ui')!;
    const container = host.parentElement!;
    host.remove();
    await Promise.resolve();
    const observed = isCodeScrollObserved(el);
    container.append(host);
    return observed;
  });
  expect(observedWhileDetached).toBe(false);
  await expect.poll(isObserved).toBe(true);
});

test('overflowing Markdown code can receive focus and scroll after a custom view updates bound text', async ({ page }) => {
  const longLine = 'x'.repeat(220);
  await render(page, fence({
    type: 'custom',
    html: `<button data-ui-set="line=${longLine}">Expand</button><button data-ui-set="line=short">Reset</button><pre data-ui-bind="line"></pre>`,
    state: { line: 'short' },
  }));
  const ui = view(page);
  const pre = ui.locator('.gu-custom pre');
  await expect.poll(() => pre.evaluate(async el => {
    const { isCodeScrollObserved } = await import('/src/dom.ts');
    return isCodeScrollObserved(el);
  })).toBe(true);
  await expect(pre).not.toHaveAttribute('tabindex');
  const size = () => pre.evaluate(el => [el.clientWidth, el.clientHeight]);
  const before = await size();

  await ui.getByRole('button', { name: 'Expand' }).click();
  await expect(pre).toHaveText(longLine);
  expect(await size()).toEqual(before);
  await expect(pre).toHaveAttribute('tabindex', '0');
  await expect(pre).toHaveAttribute('role', 'region');
  await pre.focus();
  await page.keyboard.press('ArrowRight');
  await expect.poll(() => pre.evaluate(el => el.scrollLeft)).toBeGreaterThan(0);

  await ui.getByRole('button', { name: 'Reset' }).click();
  await expect(pre).not.toHaveAttribute('tabindex');
  await expect(pre).not.toHaveAttribute('role');
});

test('overflowing Markdown code can receive focus and scroll only on scrollable axes in a custom view', async ({ page }) => {
  const line = 'x'.repeat(220);
  await render(page, fence({
    type: 'custom',
    html: `<pre class="visible">${line}</pre><pre class="hidden">${line}</pre>`,
    css: '.visible{overflow:visible}.hidden{overflow:hidden}',
  }));
  for (const overflow of ['visible', 'hidden']) {
    const pre = view(page).locator(`.gu-custom pre.${overflow}`);
    await expect.poll(() => pre.evaluate(async el => {
      const { isCodeScrollObserved } = await import('/src/dom.ts');
      return isCodeScrollObserved(el);
    })).toBe(true);
    expect(await pre.evaluate(el => el.scrollWidth > el.clientWidth + 1)).toBe(true);
    await expect(pre).not.toHaveAttribute('tabindex', '0');

    const arrowAllowed = await pre.evaluate(el => {
      el.setAttribute('tabindex', '0'); // Simulate the previously applied attribute before the next measurement.
      return el.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight', bubbles: true, composed: true, cancelable: true }));
    });
    expect(arrowAllowed).toBe(true);
    expect(await pre.evaluate(el => el.scrollLeft)).toBe(0);
  }
});
