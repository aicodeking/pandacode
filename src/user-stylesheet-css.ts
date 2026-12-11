/** The text-only half of the custom stylesheet, so tests can exercise it without a document. */

/** A stylesheet past this size is cut; a user stylesheet is a handful of rules, not a theme bundle. */
export const MAX_BYTES = 256 * 1024;

/** One character of a CSS name as the tokenizer reads it: the character itself in either case, a
 * hex escape (`\72`, `\000072 `), or for a non-hex character an identity escape (`\r`). */
function nameChar(ch: string): string {
  const forms = [...new Set([ch.toLowerCase(), ch.toUpperCase()])];
  const hex = forms.map(form => form.charCodeAt(0).toString(16)).join('|');
  const literal = forms.map(form => form.replace(/[-]/g, '\\-')).join('');
  const identity = /[0-9a-f]/i.test(ch) ? '' : `|\\\\[${literal}]`;
  return `(?:[${literal}]|\\\\0{0,4}(?:${hex})(?:\\r\\n|[ \\t\\r\\n\\f])?${identity})`;
}
const cssName = (word: string) => [...word].map(nameChar).join('');

/** A quoted CSS string; an unclosed one runs to the end of the file, as the tokenizer reads it. */
const STRING = String.raw`"(?:[^"\\]|\\[\s\S])*(?:"|$)|'(?:[^'\\]|\\[\s\S])*(?:'|$)`;
const IMPORTS = new RegExp(`@${cssName('import')}[^;{}]*;?`, 'gi');
// The argument is a quoted string or an unquoted url token; a file that ends inside one still closes it.
const URLS = new RegExp(String.raw`${cssName('url')}\(\s*(${STRING}|(?:[^)\\]|\\[\s\S])*)[^)]*(?:\)|$)`, 'gi');
// Functions whose bare strings are fetched as URLs: image-set() (and -webkit-image-set()) and src().
const STRING_URL_FUNCTIONS = new RegExp(`(?:${cssName('image-set')}|${cssName('src')})\\(`, 'gi');

/** The text a CSS string or url token stands for, with escapes and line continuations resolved. */
function decode(token: string): string {
  const quote = token[0] === '"' || token[0] === "'" ? token[0] : '';
  const body = quote ? token.slice(1, token.endsWith(quote) && token.length > 1 ? -1 : undefined) : token;
  return body.replace(/\\(?:([0-9a-f]{1,6})(?:\r\n|[ \t\r\n\f])?|(\r\n|[\s\S]))/gi, (_, hex: string | undefined, other: string) => {
    if (!hex) return /^[\r\n\f]/.test(other) ? '' : other;
    const code = parseInt(hex, 16);
    return code === 0 || code > 0x10ffff ? '�' : String.fromCodePoint(code);
  });
}

/** Whether a URL would leave the machine: any scheme but `data:`, or a network-path (`//host`, which
 * `\\host` also becomes under http origins). Tabs and newlines vanish from URLs, as the URL parser drops them. */
function isRemote(token: string): boolean {
  const url = decode(token).replace(/[\t\n\r]/g, '').replace(/^[\u0000- ]+/, '');
  return /^(?:[a-z][a-z0-9+.-]*:|[\\/]{2})/i.test(url) && !/^data:/i.test(url);
}

/** Index just past the `)` that closes a function whose arguments start at `from`, skipping strings. */
function closeParen(css: string, from: number): number {
  let depth = 1;
  for (let at = from; at < css.length; at++) {
    const ch = css[at];
    if (ch === '\\') at++;
    else if (ch === '"' || ch === "'") { const match = new RegExp(STRING, 'y'); match.lastIndex = at; match.test(css); at = match.lastIndex - 1; }
    else if (ch === '(') depth++;
    else if (ch === ')' && --depth === 0) return at + 1;
  }
  return css.length;
}

/** Remote strings inside image-set() and src() become a local empty data URL; the rest stays. */
function stripStringUrls(css: string): string {
  let out = '', last = 0;
  for (const match of css.matchAll(STRING_URL_FUNCTIONS)) {
    const open = match.index! + match[0].length;
    if (match.index! < last) continue;
    const end = closeParen(css, open);
    const args = css.slice(open, end).replace(new RegExp(STRING, 'g'), text => isRemote(text) ? '"data:,"' : text);
    out += css.slice(last, open) + args;
    last = end;
  }
  return out + css.slice(last);
}

/** Strip what must not run from a local stylesheet: `@import` (a network fetch), remote `url()`,
 * `image-set()` and `src()` URLs (another one), and a `</style>` that would close the element the text
 * is injected into. Names and URLs are matched through CSS escapes (`u\72l(`, `@\69mport`,
 * `url(\68ttps://…)`) and through a file that ends inside `url(`. Data and relative URLs stay, and the
 * result is cut at the same byte limit the desktop app uses. */
export function sanitizeUserCss(css: string): string {
  const stripped = stripStringUrls(
    css
      .replace(IMPORTS, '')
      .replace(URLS, (text, arg: string) => isRemote(arg) ? 'none' : text),
  ).replace(/<\/style/gi, '<\\/style');
  if (stripped.length <= MAX_BYTES) return stripped;
  const cut = stripped.slice(0, MAX_BYTES);
  // Never leave half of a surrogate pair behind.
  return /[\uD800-\uDBFF]$/.test(cut) ? cut.slice(0, -1) : cut;
}
