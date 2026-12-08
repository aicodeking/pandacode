import { expect, type Page } from '@playwright/test';
import { readdirSync, readFileSync } from 'node:fs';
import { sceneIndex } from '../../src/scenes/pick';

/** The thread is a window onto a live scene (src/sky-window.ts, src/scenes/) while Wallpapers is off, which is the
 * default. Host behaviour is checked on the sky; readability runs for every registered scene (`?scene=<id>`). */
const sceneDir = new URL('../../src/scenes/', import.meta.url);
export const SCENE_IDS = readdirSync(sceneDir).filter(name => name.endsWith('.ts'))
  .map(name => readFileSync(new URL(name, sceneDir), 'utf8')).filter(source => /export const scene\b/.test(source))
  .map(source => source.match(/\bid:\s*'([^']+)'/)![1]).sort();
export const sky = (page: Page) => page.locator('.thread-sky');
export const frames = (page: Page) => page.evaluate(() => (window as any).__sky.frames as number);
export const previewScene = (id: string) => SCENE_IDS[sceneIndex(id, SCENE_IDS.length)];
export const sceneCanvas = (page: Page) => sky(page).locator('canvas:not(.thread-sky-fade)');

export async function openLiveSwitch(page: Page): Promise<void> {
  await page.goto('/?sky=12:00', { waitUntil: 'commit' });
  // Keep the first WebGL frame live before the startup gate can park it and cache a JPEG.
  await page.waitForFunction(() => {
    const state = (window as any).__sky;
    if (!state) return false;
    state.parkAfterMs = 1e9;
    return true;
  });
  await expect(page.locator('#prompt')).toBeEnabled({ timeout: 12_000 });
  await expect(page.locator('#navigation .task-item.selected')).toHaveAttribute('data-id', 'session-1');
  await expect(sky(page)).toHaveAttribute('data-thread-scene', previewScene('session-1'));
  await wakeSky(page);
  await expect(sceneCanvas(page)).toBeVisible({ timeout: 12_000 });
}

/** Prime the outgoing JPEG from an observed WebGL frame, then wait for capture, decode and release. */
export async function parkForSwitch(page: Page): Promise<string> {
  // A thread opened at rest has not opened the gate: the activity's settle is what parks it.
  if (!(await page.evaluate(() => Boolean((window as any).__sky?.booted)))) await wakeSky(page);
  await page.evaluate(() => { (window as any).__sky.parkAfterMs = 0; });
  const layer = sky(page);
  await expect(layer).toHaveAttribute('data-sky-state', 'parked');
  await expect(layer).toHaveCSS('background-image', /^url\("data:image\/jpeg/, { timeout: 12_000 });
  await expect(sceneCanvas(page)).toBeHidden();
  return layer.evaluate(node => (node as HTMLElement).style.backgroundImage);
}

/** Opens a thread with the sky's live loop kept running: these specs exercise the animating sky (rates, holds, the
 * governor), so parking (`settle`, covered by tests/sky-idle/) is pushed out of reach with `__sky.parkAfterMs`,
 * and the spec waits for the startup gate to open so the loop is live. */
export async function open(page: Page, time = '12:00', theme: 'light' | 'dark' = 'light', scene = 'sky'): Promise<void> {
  await page.addInitScript(value => localStorage.setItem('pandacode.theme', value), theme);
  await page.goto(`/?sky=${time}&scene=${scene}`, { waitUntil: 'commit' });
  await page.waitForFunction(() => {
    const state = (window as any).__sky;
    if (!state) return false;
    state.parkAfterMs = 1e9;
    return true;
  });
  await expect(page.locator('#prompt')).toBeEnabled({ timeout: 12_000 });
  await expect(page.locator('#transcript .message').first()).toBeVisible();
  await wakeSky(page);
}
/** The startup gate opens only on real activity (src/sky-window.ts `wake`; a still sky on its startup timer): a pointer
 * move on the pane, off any readable surface, repeated until it has opened; then the parting it started settles. */
export async function wakeSky(page: Page): Promise<void> {
  await expect.poll(() => page.evaluate(() => {
    const pane = document.querySelector<HTMLElement>('.main-pane'), state = (window as any).__sky;
    if (!pane || !state) return false;
    if (!state.booted) {
      const rect = pane.getBoundingClientRect();
      pane.dispatchEvent(new PointerEvent('pointermove', { clientX: rect.left + rect.width / 2, clientY: rect.top + rect.height / 2, pointerType: 'mouse', bubbles: true }));
    }
    return state.booted as boolean;
  }), { timeout: 10_000 }).toBe(true);
  await expect.poll(() => page.evaluate(() => { const state = (window as any).__sky; return state.ptrTarget === 0 && state.ptrAmt === 0; }), { timeout: 10_000 }).toBe(true);
}

/** Measured, not assumed: text colours against the darkest and lightest pixel behind each element, with the text hidden. */
export async function worstContrast(page: Page, selectors: string[], inset = 0): Promise<{ selector: string; ratio: number }[]> {
  const targets = await page.evaluate(([list, inset]) => list.flatMap(selector => [...document.querySelectorAll<HTMLElement>(selector)]
    .filter(node => node.checkVisibility({ contentVisibilityAuto: true, visibilityProperty: true }) && node.getBoundingClientRect().height > 0).slice(0, 3)
    .map(node => {
      // Only the part on screen: text in the transcript is clipped above the composer.
      const box = node.getBoundingClientRect(), clip = node.closest('#transcript')?.getBoundingClientRect();
      const composer = document.querySelector('#composer-area')!.getBoundingClientRect();
      const top = Math.max(box.top, clip?.top ?? 0), bottom = Math.min(box.bottom, clip ? Math.min(clip.bottom, composer.top) : box.bottom);
      // `inset` keeps a pill's own rounded corners (sky behind no text) out of the sample.
      return { selector, color: getComputedStyle(node).color, box: { x: box.x + inset, y: top + inset, width: box.width - 2 * inset, height: Math.max(0, bottom - top - 2 * inset) } };
    }).filter(item => item.box.height > 4)), [selectors, inset] as const);
  const style = await page.addStyleTag({ content: '*,*::placeholder{color:transparent !important;-webkit-text-fill-color:transparent !important;caret-color:transparent !important} svg{visibility:hidden}' });
  await page.waitForTimeout(300);
  const shot = (await page.screenshot()).toString('base64');
  await style.evaluate(node => node.remove());
  return page.evaluate(async ([data, items]) => {
    const image = new Image(); image.src = `data:image/png;base64,${data}`; await image.decode();
    const canvas = document.createElement('canvas'); canvas.width = image.width; canvas.height = image.height;
    const context = canvas.getContext('2d')!; context.drawImage(image, 0, 0);
    const scale = image.width / innerWidth;
    const lin = (c: number) => { c /= 255; return c <= .04045 ? c / 12.92 : ((c + .055) / 1.055) ** 2.4; };
    const lum = (r: number, g: number, b: number) => .2126 * lin(r) + .7152 * lin(g) + .0722 * lin(b);
    const probe = document.createElement('canvas').getContext('2d')!;
    return items.map(({ selector, color, box }) => {
      probe.fillStyle = '#000'; probe.fillStyle = color; probe.fillRect(0, 0, 1, 1);
      const [r, g, b] = probe.getImageData(0, 0, 1, 1).data;
      const text = lum(r, g, b);
      const pixels = context.getImageData(Math.round(box.x * scale), Math.round(box.y * scale), Math.max(1, Math.round(box.width * scale)), Math.max(1, Math.round(box.height * scale))).data;
      let worst = Infinity;
      for (let i = 0; i < pixels.length; i += 4) {
        const y = lum(pixels[i], pixels[i + 1], pixels[i + 2]);
        worst = Math.min(worst, (Math.max(y, text) + .05) / (Math.min(y, text) + .05));
      }
      return { selector, ratio: Math.round(worst * 100) / 100 };
    });
  }, [shot, targets] as const);
}

/** Samples the full composited CSS fallback gradient (`--sky-top` -> `--sky-mid` -> `--sky-horizon` under
 * `.thread-sky::after`) against the pane's actual computed `--text`, `--muted`, `--faint` and `.message-meta time`. */
export async function fallbackGradientContrast(page: Page): Promise<{ ink: string; ratio: number }[]> {
  return page.evaluate(() => {
    const layer = document.querySelector<HTMLElement>('.thread-sky')!;
    const pane = document.querySelector<HTMLElement>('.main-pane')!;
    const layerStyle = getComputedStyle(layer), afterStyle = getComputedStyle(layer, '::after'), paneStyle = getComputedStyle(pane);
    const probe = document.createElement('canvas').getContext('2d')!;
    const rgba = (color: string): [number, number, number, number] => {
      probe.clearRect(0, 0, 1, 1);
      probe.fillStyle = color;
      probe.fillRect(0, 0, 1, 1);
      const [r, g, b, a] = probe.getImageData(0, 0, 1, 1).data;
      return [r / 255, g / 255, b / 255, a / 255];
    };
    const lin = (c: number) => c <= .04045 ? c / 12.92 : ((c + .055) / 1.055) ** 2.4;
    const lum = (r: number, g: number, b: number) => .2126 * lin(r) + .7152 * lin(g) + .0722 * lin(b);
    const stops = ['--sky-top', '--sky-mid', '--sky-horizon'].map(name => rgba(layerStyle.getPropertyValue(name).trim()));
    const veil = rgba(afterStyle.backgroundColor);
    const metaNode = document.querySelector<HTMLElement>('#transcript .agent-message .message-meta time') ?? document.querySelector<HTMLElement>('.message-meta time');
    const inks: [string, string][] = [
      ['--text', paneStyle.getPropertyValue('--text').trim()],
      ['--muted', paneStyle.getPropertyValue('--muted').trim()],
      ['--faint', paneStyle.getPropertyValue('--faint').trim()],
      ...(metaNode ? [['meta', getComputedStyle(metaNode).color] as [string, string]] : []),
    ];
    return inks.map(([ink, color]) => {
      const [ir, ig, ib] = rgba(color);
      const iy = lum(ir, ig, ib);
      let worst = Infinity;
      for (const [a, b] of [[stops[0], stops[1]], [stops[1], stops[2]]] as const) {
        for (let i = 0; i <= 40; i++) {
          const t = i / 40;
          const r = (a[0] + (b[0] - a[0]) * t) * (1 - veil[3]) + veil[0] * veil[3];
          const g = (a[1] + (b[1] - a[1]) * t) * (1 - veil[3]) + veil[1] * veil[3];
          const bl = (a[2] + (b[2] - a[2]) * t) * (1 - veil[3]) + veil[2] * veil[3];
          const by = lum(r, g, bl);
          worst = Math.min(worst, (Math.max(by, iy) + .05) / (Math.min(by, iy) + .05));
        }
      }
      return { ink, ratio: Math.round(worst * 100) / 100 };
    });
  });
}

export const HOLD_MS = 150;
