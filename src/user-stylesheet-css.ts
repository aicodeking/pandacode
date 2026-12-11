/** The text-only half of the custom stylesheet, so tests can exercise it without a document. */

/** A stylesheet past this size is cut; a user stylesheet is a handful of rules, not a theme bundle. */
export const MAX_BYTES = 256 * 1024;

/** Strip what must not run from a local stylesheet: `@import` (a network fetch), remote `url()`
 * (another one), and a `</style>` that would close the element the text is injected into. Data and
 * relative URLs stay, and the result is cut at the same byte limit the desktop app uses. */
export function sanitizeUserCss(css: string): string {
  const stripped = css
    .replace(/@import[^;{}]*;?/gis, '')
    .replace(/url\(\s*['"]?\s*(?:https?:|\/\/)[^)]*\)/gi, 'none')
    .replace(/<\/style/gi, '<\\/style');
  if (stripped.length <= MAX_BYTES) return stripped;
  const cut = stripped.slice(0, MAX_BYTES);
  // Never leave half of a surrogate pair behind.
  return /[\uD800-\uDBFF]$/.test(cut) ? cut.slice(0, -1) : cut;
}
