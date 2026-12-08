// Comment pin colours on the phone's Design preview, matching desktop Design: an open pin is an accent
// (tint) disc with contrasting digits; the draft '+' pin is hollow (page fill, accent ring and glyph) so it never reads as
// a saved comment. The preview draws only open comments' pins (geometry.ts `pinnedComments`), as desktop does; the
// faint grey resolved look stays for any caller that shows a resolved comment's number on its own.
import { contrast, type Palette } from '../ds/palette.ts';

export type PinKind = 'open' | 'resolved' | 'draft';
export type PinLook = { fill: string; ring: string; text: string };
type PinColors = Pick<Palette, 'tint' | 'onTint' | 'faint' | 'page' | 'text'>;

/** Of the theme's on-accent, page and text tones, the one that reads best on `fill`. */
function readableOn(colors: PinColors, fill: string): string {
  return [colors.onTint, colors.page, colors.text].reduce((best, c) => (contrast(c, fill) > contrast(best, fill) ? c : best));
}

/** The fill, ring and digit colours for a pin. A selected pin's ring stands out from its own fill. */
export function pinLook(colors: PinColors, kind: PinKind, selected = false): PinLook {
  if (kind === 'draft') return { fill: colors.page, ring: colors.tint, text: colors.tint };
  if (kind === 'resolved') return { fill: colors.faint, ring: selected ? colors.tint : colors.page, text: readableOn(colors, colors.faint) };
  return { fill: colors.tint, ring: selected ? colors.text : colors.page, text: readableOn(colors, colors.tint) };
}
