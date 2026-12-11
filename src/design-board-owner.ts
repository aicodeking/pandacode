/* Lightweight board naming and transcript-owner metadata shared by main.ts, tool-trace-pandacode-catalog.ts and
 * design-board-embed.ts, so startup does not pull in the full board embed renderer or design-tokens. */

export const BOARD_NAME = /^[A-Za-z0-9._-]{1,64}\.html$/;
export const OPEN_BOARD_EVENT = 'pandacode-open-design-board';
/** Owner tags a transcript container carries (`data-design-project-id`, `data-design-session-id`, `data-design-checkout`). */
export const OWNER_ATTRIBUTES = { project: 'data-design-project-id', session: 'data-design-session-id', checkout: 'data-design-checkout' } as const;
/** Registered by the desktop transcript owner. A gallery can await its checkout token before reading an image. */
export const galleryCheckoutReaders = new WeakMap<Element, () => Promise<string | undefined>>();

const WINDOWS_RESERVED_DEVICE = /^(?:con|prn|aux|nul|com[1-9]|lpt[1-9])$/i;

/** `home`, `home.html` or `.pandacode/design/home.html` → `home.html`; anything else (paths,
 * traversal, hidden, reserved Windows device or over-long names) → null. Mirrors the native `artboard_name` rules. */
export function normalizeBoardName(raw: unknown): string | null {
  if (typeof raw !== 'string') return null;
  let name = raw.trim().replace(/^\.pandacode\/design\//, '');
  if (!name.endsWith('.html')) name += '.html';
  const stem = name.slice(0, -5);
  if (!BOARD_NAME.test(name) || stem.startsWith('.') || stem.endsWith('.') || stem.includes('..')) return null;
  const firstSegment = stem.split('.', 1)[0];
  if (WINDOWS_RESERVED_DEVICE.test(firstSegment)) return null;
  return name;
}

/** True when `a` and `b` name the same board (case-insensitively, as `findByBoardName` falls back to). */
export const sameBoardName = (a: string | null | undefined, b: string | null | undefined): boolean => !!a && !!b && a.toLowerCase() === b.toLowerCase();
