import { canonicalBoardPlacements, COMMENTS_CORRUPT_WARNING, COMMENTS_SKIPPED_WARNING, hasHiddenText, matchesPlacement, PLACEMENT_CONFLICT, stripHiddenText } from './design-studio-types.ts';
import type { Artboard, ArtboardSnapshot, CommentPinRevision, BoardPlacement, BoardPlacementPatch, CanvasRepackResult, CanvasSaveResult, CanvasState, CommentsSnapshot, DesignComment, DesignSystemPayload, DesignTokens } from './design-studio-types.ts';
import type { DesignDocPayload } from './architect-types.ts';
import { artboardHeight, artboardWidth, auditArtboardDocument, buildInertArtboardDocument, canonicalizeDesignTokens, compileTokensCss, DEFAULT_TOKENS, hasLoneSurrogate } from './design-tokens.ts';

/* All preview state is synthetic and stays in memory. No fonts or images are fetched. */
const BASE = `*{box-sizing:border-box}body{margin:0;font:var(--text-base)/1.6 var(--font-body);background:var(--color-bg);color:var(--color-text)}
a{color:inherit;text-decoration:none}button{font:inherit}header{display:flex;align-items:center;justify-content:space-between;padding:var(--space-6) var(--space-10);border-bottom:1px solid var(--color-border)}
.brand{font-weight:750;letter-spacing:-.04em;font-size:var(--text-lg)}.brand i{display:inline-block;width:18px;height:18px;border:5px solid var(--color-accent);border-radius:var(--radius-full);margin-right:10px}
nav{font-size:var(--text-sm);color:var(--color-text-muted)}.eyebrow{font:500 var(--text-xs) var(--font-mono);letter-spacing:.12em;text-transform:uppercase;color:var(--color-text-muted)}
h1,h2,h3,p{margin-top:0}h1{font:600 clamp(38px,5.6vw,72px)/1.08 var(--font-display);letter-spacing:-.055em;margin-bottom:var(--space-6)}h2{font-size:var(--text-lg);letter-spacing:-.03em}
.cta{display:inline-flex;align-items:center;justify-content:center;min-height:44px;padding:10px 22px;border-radius:var(--radius-sm);background:var(--color-accent);color:var(--color-on-accent);font-weight:600;font-size:var(--text-sm)}
.muted{color:var(--color-text-muted)}.pill{display:inline-flex;gap:6px;align-items:center;padding:4px 10px;border:1px solid var(--color-border);border-radius:var(--radius-full);font:var(--text-xs) var(--font-mono)}
.card{padding:var(--space-6);background:var(--color-surface);border:1px solid var(--color-border);border-radius:var(--radius-md);box-shadow:var(--shadow-card)}
.row{display:flex;align-items:center;justify-content:space-between;gap:12px;padding:var(--space-4) 0;border-bottom:1px solid var(--color-border)}.row:last-child{border:0}.dot{width:7px;height:7px;border-radius:var(--radius-full);background:var(--color-success);display:inline-block;margin-right:8px}
@media(max-width:600px){header{padding:var(--space-6)}nav{display:none}}`;
const HOME = `<!doctype html><html><head><meta name="viewport" content="width=device-width,initial-scale=1"><style>${BASE}
main{padding:var(--space-10) var(--space-10) var(--space-10);max-width:1280px;margin:auto}.hero{display:grid;grid-template-columns:1fr 1fr;gap:var(--space-10);align-items:center}.intro>p{max-width:420px}.intro .eyebrow{margin-bottom:var(--space-6)}.intro h1{max-width:550px}.intro .actions{display:flex;align-items:center;gap:var(--space-6);margin-top:32px}.release-head{display:flex;align-items:center;justify-content:space-between}.release-head h2{margin:0}.release-summary{padding:var(--space-6) 0}.release-summary strong{font-size:36px;letter-spacing:-.05em}.spark{height:68px;display:flex;align-items:end;gap:7px;margin:var(--space-6) 0}.spark span{flex:1;background:var(--color-accent);border-radius:var(--radius-sm);opacity:.7}.row small{display:block;color:var(--color-text-muted);font-size:var(--text-xs)}.row b{font-weight:500;font-size:var(--text-sm)}.proof{display:flex;justify-content:space-between;border-top:1px solid var(--color-border);margin-top:var(--space-10);padding-top:var(--space-6);font-size:var(--text-sm);color:var(--color-text-muted)}
@media(max-width:700px){main{padding:var(--space-10) var(--space-6)}.hero{grid-template-columns:1fr;gap:var(--space-10)}.proof{flex-wrap:wrap;gap:var(--space-4)}}
</style></head><body><header><a class="brand"><i></i>orbit</a><nav>Product &nbsp;&nbsp; Changelog &nbsp;&nbsp; Docs</nav><span class="pill">All systems operational</span></header>
<main><section class="hero"><div class="intro"><p class="eyebrow">A little less firefighting</p><h1 id="hero-title">Ship calmer releases</h1><p class="muted">Your code deserves a smooth landing. Orbit watches every deploy, so you can get back to building what matters.</p><div class="actions"><a class="cta">Start free &nbsp; ↗</a><span class="muted">Explore the product →</span></div></div>
<section class="card"><div class="release-head"><h2>Production overview</h2><span class="pill">Last 24 hours</span></div><div class="release-summary"><p class="eyebrow">Healthy deploys</p><strong>99.98<span class="muted">%</span></strong></div><div class="spark" aria-label="Deployment health trend"><span style="height:32%"></span><span style="height:48%"></span><span style="height:40%"></span><span style="height:65%"></span><span style="height:58%"></span><span style="height:77%"></span><span style="height:71%"></span><span style="height:92%"></span><span style="height:82%"></span><span style="height:100%"></span></div><div class="row"><div><b><i class="dot"></i>api-production</b><small>release/v2.8 · just now</small></div><span class="pill">Healthy</span></div><div class="row"><div><b><i class="dot"></i>web-production</b><small>release/v2.8 · 12 min ago</small></div><span class="pill">Healthy</span></div></section></section>
<footer class="proof"><span>Built for teams that care.</span><span>Quietly watching over 12,400 releases this week.</span><span>Less noise. More flow.</span></footer></main></body></html>`;
const PHONE = `<!doctype html><html><head><meta name="artboard-width" content="390"><meta name="viewport" content="width=device-width,initial-scale=1"><style>${BASE}
header{padding:var(--space-6)}main{padding:var(--space-6)}h1{font-size:32px;letter-spacing:-.04em;margin:8px 0 24px}.mobile-stats{display:flex;justify-content:space-between;align-items:end}.mobile-stats strong{font-size:40px;line-height:1.1;letter-spacing:-.05em}.mobile-stats p{font-size:var(--text-xs);color:var(--color-text-muted);margin:6px 0 0}.filters{display:flex;gap:8px;margin:24px 0 8px}.filters .pill:first-child{background:var(--color-text);color:var(--color-surface)}.deploy{padding:var(--space-6) 0}.deploy strong{font-size:var(--text-sm)}.deploy small{display:block;color:var(--color-text-muted);font:var(--text-xs) var(--font-mono)}footer{font-size:var(--text-xs);color:var(--color-text-muted);text-align:center;margin-top:32px}
</style></head><body><header><a class="brand"><i></i>orbit</a><span class="pill">Acme / Production</span></header><main><p class="eyebrow">Your workspace</p><h1>Deploys</h1><section class="card mobile-stats"><div><strong>24</strong><p>releases this week</p></div><span class="pill">↑ 12% this week</span></section><div class="filters"><span class="pill">All releases</span><span class="pill">Production</span><span class="pill">Preview</span></div><section><article class="row deploy"><div><strong><i class="dot"></i>api-production</strong><small>main · 8f2c9a1<br>2 min ago · by Alex</small></div><span class="pill">Ready</span></article><article class="row deploy"><div><strong><i class="dot"></i>web-production</strong><small>main · 7b3e0d2<br>1 h ago · by Jamie</small></div><span class="pill">Ready</span></article><article class="row deploy"><div><strong><i class="dot"></i>docs-preview</strong><small>docs/update · 4a9f2c3<br>2 h ago · by Alex</small></div><span class="pill">Ready</span></article></section><footer>You're all caught up. Go make something great.</footer></main></body></html>`;

/** Automatic placement (native `design/tools.rs`): the gap across a row and between rows, boards per row, and the height
 *  a board without a declared `artboard-height` reserves (a typical first screen: the Studio repacks the board once it
 *  has measured it), plus its header. A new row's top is the previous row's top plus its tallest footprint (declared
 *  height or 900, plus 84) plus the gap. Automatically placed boards carry `auto: true`. */
const PLACEMENT_GAP = 100, PLACEMENT_PER_ROW = 4, PLACEMENT_HEIGHT = 900, PLACEMENT_HEADER = 84, MAX_BOARD_HEIGHT = 6000;
/** Native `parse_canvas`'s message for unreadable JSON, verbatim. */
const CORRUPT_CANVAS = 'Invalid canvas.json (not valid JSON at line 1, col 1); using an empty canvas';
const utf8Bytes = (s: string) => new TextEncoder().encode(s).length;
const MAX_ARTBOARDS = 100;
/** As native `design::rename::RENAME_CHANGED`. */
const RENAME_CHANGED = 'Artboard conflict: it changed since this rename began. Reload before renaming.';
const MAX_CANVAS_BYTES = 256 * 1024;
const MAX_COMMENTS = 500;
const MAX_COMMENTS_BYTES = 512 * 1024;

const validCommentId = (id: unknown) => typeof id === 'string' && /^[a-z0-9-]{1,64}$/i.test(id);
const validStatus = (status: unknown) => status === 'open' || status === 'resolved';
const boundedText = (value: unknown, max: number) => typeof value === 'string' && utf8Bytes(value) <= max;

/** Multiline text a comment may carry (its text, note and replies), as native `design::comments::valid_text`: within
 *  `max` UTF-8 bytes and no hidden characters (tab and line breaks allowed). */
/** As the native comment check words a body, note or reply carrying a hidden character. */
export function assertDesignWritable(archived: boolean | undefined): void {
  if (archived) throw new Error('Archived threads are read-only.');
}

const canvasConflict = (expected: number | undefined, current: number) =>
  new Error(`Canvas changed since you last read it (expected revision ${expected ?? 'missing'}, found ${current}). Reload before saving.`);
const HIDDEN_COMMENT_TEXT = 'Comment text cannot contain hidden or control characters.';
const visibleText = (value: unknown, max: number) => boundedText(value, max) && !hasHiddenText(value as string, true);
/** A single-line field (a selector, a group label, a token name or value): within `max` bytes, no hidden character,
 *  no tab or line break. */
const visibleLine = (value: unknown, max: number) => boundedText(value, max) && !hasHiddenText(value as string, false);
const WINDOWS_RESERVED_DEVICE = /^(?:con|prn|aux|nul|com[1-9]|lpt[1-9])$/i;
const isReservedDeviceStem = (stem: string) => WINDOWS_RESERVED_DEVICE.test(stem.split('.', 1)[0]);

/** A stored artboard name exactly as native `design::artboard_name` normalizes it: `name.html`, letters, digits, `.`, `_`
 *  and `-`, no surrounding whitespace, control characters or Windows reserved device names (a name that only normalizes to a board is not that board). */
function isStoredArtboardName(value: unknown): value is string {
  if (typeof value !== 'string' || !value.endsWith('.html')) return false;
  const stem = value.slice(0, -5);
  return /^[A-Za-z0-9._-]{1,64}$/.test(stem) && !stem.startsWith('.') && !stem.endsWith('.') && !stem.includes('..') && !isReservedDeviceStem(stem);
}

/** Native `ConnectAccess` (lowercase, optional): a phone's access when it pinned a comment or last set its status. */
const validConnectAccess = (value: unknown): boolean => value == null || value === 'view' || value === 'control' || value === 'full';
/** Native `CommentOrigin` (lowercase, optional): `desktop` (the Studio) or `agent`; absent for a comment from the file. */
const validOrigin = (value: unknown): boolean => value == null || value === 'desktop' || value === 'agent';

/** One comment as native `check` takes it; throws `Invalid comment.` otherwise (also for a value of the wrong shape). */
function validateComment(comment: DesignComment): void {
  if (!boundedText(comment?.text, 4000)) throw new Error('Comment text must be 4,000 UTF-8 bytes or fewer.');
  const { bbox, replies = [] } = comment;
  const texts = [comment.text, comment.note, ...(Array.isArray(replies) ? replies.map(reply => reply?.text) : [])];
  if (texts.some(text => typeof text === 'string' && hasHiddenText(text, true))) throw new Error(HIDDEN_COMMENT_TEXT);
  if (!validCommentId(comment.id) || !isStoredArtboardName(comment.artboard) || !visibleLine(comment.selector, 1024) || !comment.selector
    || !visibleText(comment.text, 4000) || !comment.text.trim() || !validStatus(comment.status)
    || !Number.isSafeInteger(comment.createdAt) || comment.createdAt < 0
    || !validConnectAccess(comment.connectAccess) || !validConnectAccess(comment.statusConnectAccess) || !validOrigin(comment.origin)
    || !bbox || ![bbox.x, bbox.y, bbox.width, bbox.height].every(Number.isFinite)
    || (comment.note != null && !visibleText(comment.note, 4000))
    || !Array.isArray(replies) || replies.length > 100 || replies.some(reply =>
      !validCommentId(reply?.id) || (reply.author !== 'user' && reply.author !== 'agent')
      || !validConnectAccess(reply.connectAccess)
      || !visibleText(reply.text, 4000) || !reply.text.trim() || !Number.isSafeInteger(reply.createdAt) || reply.createdAt < 0)) {
    throw new Error('Invalid comment.');
  }
}

function validateComments(list: DesignComment[]): void {
  if (list.length > MAX_COMMENTS) throw new Error(`At most ${MAX_COMMENTS} comments.`);
  list.forEach(validateComment);
  if (commentFileBytes(list) > MAX_COMMENTS_BYTES) throw new Error('Comments are too large.');
}

/** Preserve serde's integer timestamp check before JSON.parse rounds a decimal or exponent to an integer. */
function parseCommentsJson(raw: string): unknown {
  // Consume strings before numbers: serde rejects an overflowing number even in an unknown field.
  const numericTokens = /"(?:[^"\\]|\\[\s\S])*"|(-?(?:0|[1-9]\d*)(?:\.\d+)?(?:[eE][+-]?\d+)?)/g;
  for (const token of raw.matchAll(numericTokens)) {
    if (token[1] !== undefined && !Number.isFinite(Number(token[1]))) throw new SyntaxError('Number is outside the JSON number range.');
  }
  // Consume whole string tokens first, so a timestamp mentioned inside comment text is never changed.
  const tokens = /("(?:[^"\\]|\\[\s\S])*")(?:(\s*:\s*)(-?(?:0|[1-9]\d*)(?:\.\d+)?(?:[eE][+-]?\d+)?)(?=\s*[,}]))?/g;
  return JSON.parse(raw.replace(tokens, (token, key: string, separator?: string, number?: string) => {
    if (number === undefined || (!/[.eE]/.test(number) && number !== '-0') || JSON.parse(key) !== 'createdAt') return token;
    if (!Number.isFinite(Number(number))) throw new SyntaxError('Timestamp is outside the JSON number range.');
    return key + separator + 'null';
  }));
}

/** Native pretty JSON omits empty replies and serializes bbox coordinates as f64, including the decimal on integers. */
function commentFileBytes(list: DesignComment[]): number {
  let extraCoordinateBytes = 0;
  const entries = list.map(({ id, artboard, selector, bbox, text, status, createdAt, note, replies, connectAccess, statusConnectAccess, origin }) => {
    for (const coordinate of [bbox.x, bbox.y, bbox.width, bbox.height]) {
      const magnitude = Math.abs(coordinate);
      const float = Object.is(coordinate, -0) ? '-0.0'
        : magnitude >= 1e16 || (magnitude > 0 && magnitude < 1e-5) ? coordinate.toExponential()
          : Number.isInteger(coordinate) ? `${coordinate}.0` : String(coordinate);
      extraCoordinateBytes += float.length - 1; // Each placeholder below is one byte.
    }
    return {
      id, artboard, selector, bbox: { x: 0, y: 0, width: 0, height: 0 }, text, status, createdAt, note: note ?? undefined,
      replies: replies?.length ? replies.map(({ id, author, text, createdAt, connectAccess }) => ({ id, author, text, createdAt, ...(connectAccess ? { connectAccess } : {}) })) : undefined,
      connectAccess, statusConnectAccess, origin,
    };
  });
  return utf8Bytes(JSON.stringify(entries, null, 2)) + 1 + extraCoordinateBytes;
}

const isValidComment = (value: unknown): value is DesignComment => {
  try { validateComment(value as DesignComment); return true; } catch { return false; }
};

function withNoteTrust({ noteTrusted: _trusted, ...comment }: DesignComment, trusted: boolean): DesignComment {
  return comment.note === undefined ? comment : { ...comment, noteTrusted: trusted };
}

function desktopComment(comment: DesignComment): DesignComment {
  const { connectAccess: _access, statusConnectAccess: _statusAccess, replies, ...rest } = comment;
  return withNoteTrust({
    ...rest, origin: 'desktop',
    ...(replies ? { replies: replies.map(({ connectAccess: _replyAccess, ...reply }) => ({
      ...reply, author: comment.repliesTrusted === false ? reply.author : 'user',
    })) } : {}),
  }, false);
}

function commentRestoreFields(comment: DesignComment) {
  const { id, artboard, selector, bbox, text, status, createdAt, note, origin, connectAccess, statusConnectAccess } = comment;
  return [id, artboard, selector, [bbox.x, bbox.y, bbox.width, bbox.height], text, status, createdAt, note, origin, connectAccess, statusConnectAccess];
}

function commentRestoreSnapshot(comment: DesignComment): string {
  const replies = comment.replies?.map(({ id, author, text, createdAt, connectAccess }) => [id, author, text, createdAt, connectAccess]) ?? [];
  return JSON.stringify([commentRestoreFields(comment), replies, comment.repliesTrusted !== false, comment.noteTrusted]);
}

function salvageComments(entries: unknown[]): { comments: DesignComment[]; warning: string } {
  const comments: DesignComment[] = [], ids = new Set<string>();
  let invalid = false, duplicates = 0, beyondLimit = false;
  for (const entry of entries) {
    if (!isValidComment(entry)) { invalid = true; continue; }
    if (ids.has(entry.id)) { duplicates++; continue; }
    ids.add(entry.id);
    if (comments.length === MAX_COMMENTS) beyondLimit = true;
    else comments.push(entry.note === null ? { ...entry, note: undefined } : entry);
  }
  const warning = [
    invalid && COMMENTS_SKIPPED_WARNING,
    duplicates > 0 && `Skipped ${duplicates} duplicate comment ID(s) in comments.json.`,
    beyondLimit && `comments.json has more than ${MAX_COMMENTS} comments; showing the first ${MAX_COMMENTS}.`,
  ].filter(Boolean).join(' ');
  return { comments, warning };
}

/** The refusal of a comment mutation over an unreadable comments.json, as native: the file stays for recovery. */
const COMMENTS_PAUSED = `${COMMENTS_CORRUPT_WARNING} comments.json was left unchanged; reset comments in Design to repair it.`;
/** As native `design::comments::COMMENTS_CORRUPT_REFUSAL`: a rename, which rewrites comments.json whole, over an unreadable file. */
const COMMENTS_CORRUPT_REFUSAL = 'comments.json is unreadable, so comments cannot be changed without losing it. Reset comments in Design Studio (it keeps the unreadable file as .pandacode/design/comments.json.corrupt) or repair the file by hand.';
/** As native `design::comments::COMMENTS_SKIPPED_REFUSAL`: a rename over a readable file whose read skipped entries. */
const COMMENTS_SKIPPED_REFUSAL = 'comments.json holds entries that could not be read (invalid, duplicate or past the first 500), and changing comments would erase them. Fix or remove those entries in .pandacode/design/comments.json, then try again.';

/** Token names a design system may carry: no hidden characters, tab or line break (the editor and prompts show them).
 *  Values are single-line too; `compileTokensCss` (`safeCssValue`) refuses a hidden one. */
function validateTokenNames(tokens: DesignTokens): void {
  const maps = [tokens?.fonts, tokens?.colors?.light, tokens?.colors?.dark, tokens?.typeScale, tokens?.space, tokens?.radius, tokens?.shadow, tokens?.extra];
  const names = [tokens?.name, ...maps.flatMap(map => (map && typeof map === 'object' ? Object.keys(map) : []))];
  if (names.some(name => typeof name === 'string' && hasHiddenText(name, false))) throw new Error('Design token names cannot contain hidden or control characters.');
}

const PHILOSOPHY_STEMS = ['philosophy', 'principle', 'aesthetic', 'direction', 'voice', 'tone', 'ethos', 'rationale'] as const;
const FOUNDATIONS_STEMS = ['color', 'palette', 'typography', 'type scale', 'font', 'spacing', 'surface', 'elevation', 'token', 'theme'] as const;
const COMPONENTS_STEMS = ['component', 'layout', 'grid', 'interaction', 'motion', 'state', 'accessibility', 'contrast', 'responsive', 'pattern'] as const;

function containsStem(haystack: string, stem: string): boolean {
  let offset = 0;
  while (offset < haystack.length) {
    const idx = haystack.indexOf(stem, offset);
    if (idx === -1) return false;
    if (idx === 0 || !/[a-z0-9]/i.test(haystack[idx - 1])) return true;
    offset = idx + 1;
  }
  return false;
}

const DOC_ATX_HEADING = /^ {0,3}#{1,6}($|[ \t][\s\S]*)/;
const DOC_FENCE = /^ {0,3}(`{3,}|~{3,})(.*)$/;
const DOC_INDENT = /^(?: {4}| {0,3}\t)/;
const DOC_RAW_HTML = /^ {0,3}<(pre|script|style|textarea)(?=[ \t>]|$)/i;

function atxHeadingBody(line: string): string | null {
  const match = DOC_ATX_HEADING.exec(line.replace(/[\r\n]+$/, ''));
  return match ? match[1] : null;
}

function isMarkdownHeading(line: string): boolean {
  const body = atxHeadingBody(line);
  return body !== null && body.trim().replace(/#+$/, '').length > 0;
}

function docFence(line: string): string | undefined {
  const match = DOC_FENCE.exec(line);
  if (match && (match[1][0] === '~' || !match[2].includes('`'))) return match[1];
}

function startsDocBlock(line: string): boolean {
  if (/^[ \t]*$/.test(line)) return true;
  if (DOC_INDENT.test(line)) return false;
  return /^(?:-{3,}|\*{3,}|_{3,})$/.test(line.replace(/[ \t]/g, ''))
    || /^ *(?:<!--|>)/.test(line) || atxHeadingBody(line) !== null || Boolean(docFence(line)) || DOC_RAW_HTML.test(line);
}

/** Keep comments inside closed code spans and escaped punctuation as literal Markdown. */
function withoutDocComments(block: string, inComment: boolean): { visible: string; inComment: boolean } {
  const markers = /`+|<!--|\\(?=[!-/:-@[-`{-~])/g;
  const backticks = /`+/g;
  let cursor = 0, visible = '';
  while (cursor < block.length) {
    if (inComment) {
      const close = block.indexOf('-->', cursor);
      if (close < 0) break;
      inComment = false;
      cursor = close + 3;
      continue;
    }
    markers.lastIndex = cursor;
    const match = markers.exec(block);
    if (!match) { visible += block.slice(cursor); break; }
    visible += block.slice(cursor, match.index);
    const marker = match[0];
    cursor = markers.lastIndex;
    if (marker === '<!--') { inComment = true; continue; }
    if (marker === '\\') cursor++;
    else {
      backticks.lastIndex = cursor;
      let close: RegExpExecArray | null;
      while ((close = backticks.exec(block))) {
        if (close[0].length === marker.length) { cursor = backticks.lastIndex; break; }
      }
    }
    visible += block.slice(match.index, cursor);
  }
  return { visible, inComment };
}

/** As native, exclude comment bytes and keep fenced, indented and raw HTML blocks out of the prose and heading checks. */
function isDesignDocValid(text: string): boolean {
  if (utf8Bytes(text.trim()) < 400) return false;
  const raw = text.match(/[^\r\n]*(?:\r\n|[\r\n])|[^\r\n]+$/g) ?? [];
  const lines = raw.map(line => line.replace(/[\r\n]+$/, ''));
  const visible: string[] = [], prose: string[] = [];
  let headings = 0, inComment = false;
  for (let start = 0; start < lines.length;) {
    const line = lines[start];
    let end = start + 1, excludeFromProse = false;
    if (!inComment) {
      const fence = docFence(line);
      const tag = DOC_RAW_HTML.exec(line)?.[1]?.toLowerCase();
      if (fence) {
        const closes = (line: string) => {
          const close = DOC_FENCE.exec(line);
          return close?.[1][0] === fence[0] && close[1].length >= fence.length && /^[ \t]*$/.test(close[2]);
        };
        while (end < lines.length) {
          if (closes(lines[end++])) break;
        }
        excludeFromProse = true;
      } else if (DOC_INDENT.test(line)) {
        while (end < lines.length && (DOC_INDENT.test(lines[end]) || /^[ \t]*$/.test(lines[end]))) end++;
        excludeFromProse = true;
      } else if (tag) {
        while (end < lines.length && !lines[end - 1].toLowerCase().includes('</' + tag + '>')) end++;
        excludeFromProse = true;
      } else if (!startsDocBlock(line)) {
        while (end < lines.length && !startsDocBlock(lines[end])) end++;
      }
    }
    const block = raw.slice(start, end).join('');
    if (excludeFromProse) {
      visible.push(block);
      prose.push('\n');
    } else {
      const heading = !inComment && isMarkdownHeading(line);
      const stripped = withoutDocComments(block, inComment);
      inComment = stripped.inComment;
      visible.push(stripped.visible);
      if (heading && isMarkdownHeading(stripped.visible)) headings++;
      prose.push(stripped.visible);
      if (!/[\r\n]$/.test(stripped.visible)) prose.push('\n');
    }
    start = end;
  }
  if (headings < 3 || utf8Bytes(visible.join('').trim()) < 400) return false;
  const lower = prose.join('').replace(/[A-Z]/g, letter => letter.toLowerCase());
  return (
    PHILOSOPHY_STEMS.some(stem => containsStem(lower, stem)) &&
    FOUNDATIONS_STEMS.some(stem => containsStem(lower, stem)) &&
    COMPONENTS_STEMS.some(stem => containsStem(lower, stem))
  );
}

/** Preserves DESIGN.md metadata fields from `source` when a save/extract does not rewrite DESIGN.md. */
function preservedDesignDoc(source: DesignSystemPayload): Pick<DesignSystemPayload, 'hasDesignDoc' | 'designDoc' | 'designDocModified' | 'designDocValid' | 'designDocUnverified' | 'designDocWarning'> {
  return {
    ...(source.hasDesignDoc !== undefined ? { hasDesignDoc: source.hasDesignDoc } : {}),
    ...(source.designDoc !== undefined ? { designDoc: source.designDoc } : {}),
    ...(source.designDocModified !== undefined ? { designDocModified: source.designDocModified } : {}),
    ...(source.designDocValid !== undefined ? { designDocValid: source.designDocValid } : {}),
    ...(source.designDocUnverified !== undefined ? { designDocUnverified: source.designDocUnverified } : {}),
    ...(source.designDocWarning !== undefined ? { designDocWarning: source.designDocWarning } : {}),
  };
}

/** Native `valid_session_id`: 1–128 printable ASCII graphic characters. */
const SESSION_ID = /^[\x21-\x7e]{1,128}$/;

function validatePlacement(placement: BoardPlacement): void {
  const { x, y, width, group, theme, sessionId, auto } = placement;
  if (!Number.isFinite(x) || !Number.isFinite(y) || (auto !== undefined && typeof auto !== 'boolean')
    || (sessionId !== undefined && (typeof sessionId !== 'string' || !SESSION_ID.test(sessionId)))
    || (width !== undefined && (!Number.isFinite(width) || width < 200 || width > 3840))
    || (group !== undefined && (typeof group !== 'string' || !visibleLine(group, 100) || hasLoneSurrogate(group)))
    || (theme !== undefined && theme !== 'light' && theme !== 'dark')) {
    throw new Error('Invalid canvas placement.');
  }
}

function checkCanvasLimits(boards: CanvasState['boards']): void {
  if (Object.keys(boards).length > MAX_ARTBOARDS) throw new Error('Too many canvas placements.');
  if (utf8Bytes(`${JSON.stringify({ boards }, null, 2)}\n`) > MAX_CANVAS_BYTES) throw new Error('Design data is too large or contains NUL.');
}

/** What the preview's board delete reports: native `design_delete`'s `{ restoreToken, comments }` (each comment flattened
 *  with its `index` and own `restoreToken`), plus the stored spelling it removed for the `design-changed` event. */
export type BoardDeleteResult = { name: string; restoreToken: string; comments: (DesignComment & { index: number; restoreToken: string })[] };
export function createPreviewDesign() {
  let checkoutId = `preview:${crypto.randomUUID()}`;
  const files = new Map<string, { html: string; modified: number; error?: string }>([['home.html', { html: HOME, modified: 1 }], ['phone.html', { html: PHONE, modified: 1 }]]);
  let comments: DesignComment[] = [{ id: 'sample-1', artboard: 'home.html', selector: '.cta', bbox: { x: 40, y: 390, width: 140, height: 44 }, text: 'Use the accent color here.', status: 'open', createdAt: Date.now() - 60_000, origin: 'desktop' }];
  let clock = 1;
  let commentsModified = clock;
  /** A simulated comments.json: corrupt files pause mutations until a full save with the file's revision. */
  let commentsCorrupt = false, commentsWarning = '';
  /** Comment ids whose replies read back unverified (`untrustReplies`). */
  let untrustedReplies = new Set<string>();
  const withReplyTrust = (comment: DesignComment): DesignComment =>
    untrustedReplies.has(comment.id) && comment.replies?.length ? { ...comment, repliesTrusted: false } : comment;
  /** Every `restore` the Studio sent (undo of a delete), as native reads it: the comment without `index`/`restoreToken`,
   *  and the index and token, siblings winning over values inside the comment. Tests read it through `restores()`. */
  let restoreLog: { comment: DesignComment; index?: number; restoreToken?: string }[] = [];
  let restoreTokens = 0;
  const commentRestores = new Map<string, {
    snapshot: string; originalArtboard: string; board: string; boardModified?: number; renamed?: boolean;
  }>();
  const statusRestores = new Map<string, {
    current: string; previousStatus: DesignComment['status']; access?: DesignComment['statusConnectAccess'];
  }>();
  function deletedComment(comment: DesignComment, index: number, bindToBoard = true) {
    const snapshot = structuredClone(withReplyTrust(comment));
    const restoreToken = `preview-restore-${++restoreTokens}`;
    commentRestores.set(restoreToken, {
      snapshot: commentRestoreSnapshot(snapshot), originalArtboard: comment.artboard, board: comment.artboard,
      boardModified: bindToBoard ? files.get(comment.artboard)?.modified : undefined,
    });
    return { ...snapshot, index, restoreToken };
  }
  function verifiesCommentRestore(comment: DesignComment, token?: string, originalArtboard?: string): boolean {
    const deleted = token ? commentRestores.get(token) : undefined;
    if (!deleted || deleted.board !== comment.artboard) return false;
    if (deleted.renamed && files.get(deleted.board)?.modified !== deleted.boardModified) return false;
    if (comment.artboard !== deleted.originalArtboard && originalArtboard !== deleted.originalArtboard) return false;
    return deleted.snapshot === commentRestoreSnapshot({ ...comment, artboard: deleted.originalArtboard });
  }
  /** Board undo tokens a delete handed out (native `design_delete`'s `restoreToken`): the board's name and the placement
   *  it had, owner included (none for a board that was unplaced). A create-only write sending a valid one puts exactly
   *  that back. Like native's signed (stateless) tokens, a token stays valid after use: recreating the same board again
   *  (after another delete outside the undo) with it restores the same placement. */
  const boardRestores = new Map<string, { name: string; placement?: BoardPlacement }>();
  let canvasModified = clock;
  let canvas: CanvasState = { boards: {} };
  /** A simulated unreadable canvas.json (`corruptCanvas`): reads say so, deltas are refused, a full save repairs it. */
  let canvasCorrupt = false;
  let system: DesignSystemPayload & { hasTokens?: boolean } = { hasSystem: true, hasTokens: true, modified: 1, checkoutId, tokens: structuredClone(DEFAULT_TOKENS), tokensCss: compileTokensCss(DEFAULT_TOKENS), rules: '# Orbit design constitution\n\nUse semantic tokens for every color, space and radius.\nDesign light and dark together.\nKeep primary actions clear and body text readable.\nUse calm, purposeful motion and respect reduced motion.' };
  function designDocRead(): DesignDocPayload {
    return {
      checkoutId,
      hasDesignDoc: system.hasDesignDoc ?? false,
      designDoc: system.designDoc === undefined ? undefined : stripHiddenText(system.designDoc, true),
      designDocModified: system.designDocModified ?? 0,
      designDocValid: system.designDocValid ?? false,
      designDocUnverified: system.designDocUnverified ?? false,
      designDocWarning: system.designDocWarning,
    };
  }
  function checkDesignDocSave(doc: string, expected?: number, repair = false, requireExpected = false): void {
    if (typeof doc !== 'string' || utf8Bytes(doc) > 256 * 1024 || doc.includes('\0')) throw new Error('DESIGN.md exceeds the size limit or contains a NUL byte.');
    if (hasHiddenText(doc, true)) throw new Error('DESIGN.md cannot contain hidden or control characters.');
    const current = system.designDocModified ?? 0;
    const conflict = 'DESIGN.md conflict: it changed since this edit began. Reload before saving.';
    if (repair) {
      if (!system.designDocUnverified || (expected !== undefined && expected !== 0)) throw new Error(conflict);
    } else if (system.designDocUnverified) {
      throw new Error('DESIGN.md conflict: existing DESIGN.md could not be verified because it is unreadable or oversized. Inspect and repair it before saving.');
    } else if (expected !== undefined ? expected !== current : requireExpected && system.hasDesignDoc) {
      throw new Error(conflict);
    }
  }
  function savedDesignDoc(designDoc: string) {
    return { hasDesignDoc: true, designDoc, designDocModified: ++clock, designDocValid: isDesignDocValid(designDoc) };
  }
  // Bytewise, as native `list_artboards` sorts (`Home.html` before `home.html`, digits before letters).
  const list = (): Artboard[] => [...files].sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)).map(([name, f]) => ({ name, path: `.pandacode/design/${name}`, size: utf8Bytes(f.html), modified: f.modified, ...(f.error ? { error: f.error } : {}) }));
  function commitComments(stored: DesignComment[]): void {
    if (commentsCorrupt) throw new Error(COMMENTS_PAUSED);
    // `repliesTrusted` is read-only (native never stores it).
    const next = stored.map(({ repliesTrusted: _trusted, ...comment }) => comment);
    validateComments(next);
    ({ comments, warning: commentsWarning } = salvageComments(next));
    commentsModified = ++clock;
  }
  /** Normalizes a board name (`home` -> `home.html`), validating characters, bounds and reserved names like native `artboard_name`. */
  function normalizeArtboardFilename(requested: string): string {
    let name = requested.trim();
    if (!name.endsWith('.html')) name += '.html';
    const stem = name.slice(0, -5);
    if (!/^[A-Za-z0-9._-]{1,64}$/.test(stem) || stem.startsWith('.') || stem.endsWith('.') || stem.includes('..') || isReservedDeviceStem(stem)) {
      throw new Error("Artboard names use letters, digits, '.', '_' and '-' (up to 64), ending in .html.");
    }
    return name;
  }
  /** The stored name `name` means, as native `canonical_board_name`: an exact match, else one ignoring ASCII case. */
  function canonical(name: string): string {
    if (files.has(name)) return name;
    const lower = name.toLowerCase();
    return [...files.keys()].sort().find(file => file.toLowerCase() === lower) ?? name;
  }
  function requireExactBoard(name: string): void {
    if (!files.has(name)) throw new Error(`Artboard ${name} no longer exists.`);
  }
  /** As native `canonicalize_canvas_keys`: migrate case-variant placement keys onto live files (preserving owned entries). */
  function canonicalStoredBoards(exclude?: (key: string) => boolean): CanvasState['boards'] {
    if (canvasCorrupt) return {};
    const filtered = Object.fromEntries(
      Object.entries(canvas.boards)
        .filter(([key]) => !exclude?.(key))
        .map(([key, placement]) => [key, { ...placement }]),
    );
    return canonicalBoardPlacements(filtered, key => {
      const resolved = canonical(key);
      return files.has(resolved) ? resolved : undefined;
    });
  }
  /** As native `prune_stale_placements`: drop placements whose board is gone (keeping `keep` when newly written). */
  function pruneStaleBoards(boards: CanvasState['boards'], keep?: string): CanvasState['boards'] {
    const live = [...files.keys()].map(name => name.toLowerCase());
    if (keep) live.push(keep.toLowerCase());
    return Object.fromEntries(Object.entries(boards).filter(([key]) => live.includes(key.toLowerCase())));
  }
  /** `self`: the board being placed, left out of the boards it must clear (a re-placed board never dodges itself).
   *  As native `next_row_slot`, new boards fill rows of at most `PLACEMENT_PER_ROW` in reading order: right of the lowest
   *  row while it has room, else at x = 0 one gap below that row's tallest board. Existing placements never move. */
  function allocatePlacement(boards: CanvasState['boards'], html: string, near?: string, self?: string): BoardPlacement {
    const footprint = (source: string) => (artboardHeight(source) ?? PLACEMENT_HEIGHT) + PLACEMENT_HEADER;
    const occupied = [...files.keys()].filter(name => name !== self).sort().map(name => {
      const saved = boards[name], source = files.get(name)!.html;
      return { name, saved, placed: !!saved, auto: !!saved?.auto, width: saved?.width ?? artboardWidth(source), height: footprint(source), x: saved?.x ?? 0, y: saved?.y ?? 0 };
    });
    // As native `allocate_placement`: the automatic flow continues from the automatic boards only (a board dragged far
    // away does not pull new boards after it); the overlap pass below still steps past boards placed by hand.
    const nextSlot = (): { x: number; y: number } => {
      const placed = occupied.filter(board => board.placed && board.auto);
      if (!placed.length) return { x: 0, y: 0 };
      const top = Math.max(...placed.map(board => board.y)), row = placed.filter(board => board.y === top);
      return row.length < PLACEMENT_PER_ROW
        ? { x: Math.max(...row.map(board => board.x + board.width)) + PLACEMENT_GAP, y: top }
        : { x: 0, y: top + Math.max(...row.map(board => board.height)) + PLACEMENT_GAP };
    };
    // Boards without a placement (made by file tools) are placed first, in the same rows.
    for (const board of occupied) {
      if (board.placed) continue;
      const slot = nextSlot();
      Object.assign(board, slot, { placed: true, auto: true });
      boards[board.name] = { ...slot, auto: true };
    }
    const source = occupied.find(board => board.name === near);
    const override = source?.saved?.width;
    const width = override ?? artboardWidth(html), height = footprint(html);
    const start = source ? { x: source.x + source.width + PLACEMENT_GAP, y: source.y } : nextSlot();
    let x = start.x;
    const y = start.y;
    const sharing = occupied.filter(board => board.y < y + height && y < board.y + board.height).sort((a, b) => a.x - b.x);
    for (const board of sharing) {
      if (x + width <= board.x) break;
      if (x < board.x + board.width) x = board.x + board.width + PLACEMENT_GAP;
    }
    // As native: a copy keeps its source's saved width, group and theme, and is fixed beside its source (a repack
    // leaves it there); only a board placed in the automatic flow is `auto`.
    const group = source?.saved?.group, theme = source?.saved?.theme;
    return { x, y, ...(override === undefined ? {} : { width: override }), ...(group === undefined ? {} : { group }), ...(theme === undefined ? {} : { theme }), ...(source ? {} : { auto: true }) };
  }
  /** As native `repack_auto_placements`: only automatically placed boards move, re-flowed in reading order (top, then
   *  left) from the origin into rows of `PLACEMENT_PER_ROW`, each row one gap below the tallest board of the row above:
   *  its measured content height (clamped to 1–6000) when the Studio sent one, else its declared height or the default,
   *  plus the header. A slot that would overlap a board placed by hand moves right past it. Returns the boards moved. */
  function deleteBoard(requested: string, expectedModified?: number): BoardDeleteResult {
    const name = normalizeArtboardFilename(requested);
    requireExactBoard(name);
    if (expectedModified !== undefined && files.get(name)?.modified !== expectedModified) {
      throw new Error('Artboard changed since confirmation opened. Reload before deleting.');
    }
    const lower = name.toLowerCase();
    // Exact keys win. An alias only belongs to this board if it does not name a live case sibling.
    const alias = canvasCorrupt || canvas.boards[name] ? undefined
      : Object.keys(canvas.boards).sort().find(key => key.toLowerCase() === lower && !files.has(key));
    const placement = canvasCorrupt ? undefined : canvas.boards[alias ?? name];
    const removed = commentsCorrupt ? [] : comments.flatMap((comment, index) => comment.artboard === name ? [deletedComment(comment, index, false)] : []);
    // As native: an unreadable comments.json stays as it is for recovery.
    if (!commentsCorrupt) commitComments(comments.filter(c => c.artboard !== name));
    files.delete(name);
    // Remove the deleted board's placement and any stale case-variant keys (surviving case siblings keep theirs).
    // An unreadable canvas.json is left as it is (and keeps its revision) for Reset layout.
    if (!canvasCorrupt) {
      canvas = {
        boards: Object.fromEntries(
          Object.entries(canvas.boards).filter(([key]) => !(key === name || (key.toLowerCase() === lower && !files.has(key)))),
        ),
      };
      canvasModified = ++clock;
    }
    const restoreToken = `preview-board-restore-${++restoreTokens}`;
    boardRestores.set(restoreToken, { name, ...(placement ? { placement: structuredClone(placement) } : {}) });
    return { name, restoreToken, comments: removed };
  }
  function repackBoards(boards: CanvasState['boards'], measuredHeights: Record<string, number>): string[] {
    const size = (name: string, placement: BoardPlacement) => {
      const source = files.get(name)?.html ?? '', measured = measuredHeights[name];
      const content = measured === undefined ? artboardHeight(source) ?? PLACEMENT_HEIGHT : Math.min(MAX_BOARD_HEIGHT, Math.max(1, measured));
      return { width: placement.width ?? artboardWidth(source), height: content + PLACEMENT_HEADER };
    };
    type Extent = { left: number; right: number; top: number; height: number };
    const fixed: Extent[] = Object.entries(boards).filter(([, placement]) => !placement.auto).map(([name, placement]) => {
      const { width, height } = size(name, placement);
      return { left: placement.x, right: placement.x + width, top: placement.y, height };
    });
    const order = Object.entries(boards).filter(([, placement]) => placement.auto).sort(([, a], [, b]) => a.y - b.y || a.x - b.x);
    const flowed: Extent[] = [], moved: string[] = [];
    for (const [name, placement] of order) {
      const { width, height } = size(name, placement);
      let x = 0, y = 0;
      if (flowed.length) {
        const top = Math.max(...flowed.map(b => b.top)), row = flowed.filter(b => b.top === top);
        if (row.length < PLACEMENT_PER_ROW) { x = Math.max(...row.map(b => b.right)) + PLACEMENT_GAP; y = top; }
        else y = top + Math.max(...row.map(b => b.height)) + PLACEMENT_GAP;
      }
      for (;;) {
        const hits = fixed.filter(b => b.left < x + width && x < b.right && b.top < y + height && y < b.top + b.height);
        if (!hits.length) break;
        x = Math.max(...hits.map(b => b.right)) + PLACEMENT_GAP;
      }
      flowed.push({ left: x, right: x + width, top: y, height });
      if (placement.x !== x || placement.y !== y) { boards[name] = { ...placement, x, y }; moved.push(name); }
    }
    return moved;
  }
  return {
    /** An unreadable file still has a metadata revision, which also changes when the file is repaired. */
    setArtboardReadError(name: string, error: string): void {
      const board = files.get(name);
      if (!board) throw new Error(`No artboard named ${name}.`);
      files.set(name, { ...board, error, modified: ++clock });
    },
    get checkoutId() { return checkoutId; },
    list,
    read(requested: string, exact = true): ArtboardSnapshot {
      const filename = normalizeArtboardFilename(requested);
      const name = exact ? filename : canonical(filename), board = files.get(name);
      if (!board) throw new Error(`No artboard named ${name}.`);
      if (board.error) throw new Error(board.error);
      return { name, html: board.html, size: utf8Bytes(board.html), modified: board.modified, checkoutId };
    },
    comments: (): CommentsSnapshot => ({
      // Native marks a comment whose replies it cannot vouch for (`repliesTrusted: false`); the mock does so for the
      // ids `untrustReplies` named, while they still have replies.
      comments: structuredClone(comments).map(withReplyTrust),
      modified: commentsModified, checkoutId,
      ...(commentsCorrupt ? { corrupt: true } : {}),
      ...(commentsWarning ? { warning: commentsWarning } : {}),
    }),
    /** Test hook: the replies on these comments read back as unverified (`repliesTrusted: false`), as native reports
     *  replies that came in with the file. */
    untrustReplies(ids: string[]): void { untrustedReplies = new Set(ids); },
    /** Test hook: comments.json now holds `raw`, read as native does: entry by entry, an entry that is not a valid comment
     *  skipped (the read warns), and anything but a JSON list unreadable (`corrupt`). */
    setCommentsFile(raw: string): void {
      const oversized = utf8Bytes(raw) > MAX_COMMENTS_BYTES;
      let parsed: unknown;
      if (!oversized) {
        try { parsed = parseCommentsJson(raw); } catch { parsed = undefined; }
      }
      commentsCorrupt = !Array.isArray(parsed);
      if (Array.isArray(parsed)) {
        ({ comments, warning: commentsWarning } = salvageComments(parsed));
        comments = comments.map(comment => withNoteTrust(comment, false));
      } else {
        comments = [];
        commentsWarning = oversized ? 'comments.json exceeds the 512 KiB limit; showing empty comments.' : COMMENTS_CORRUPT_WARNING;
      }
      commentsModified = ++clock;
    },
    /** Test hook: the restores received so far (`restoreLog`). */
    restores: () => structuredClone(restoreLog),
    saveComments(next: DesignComment[], mutation?: { kind: string; comment?: DesignComment; id?: string; status?: DesignComment['status']; index?: number; restoreToken?: string; originalArtboard?: string; statusRestoreToken?: string } & Partial<CommentPinRevision>, expectedModified?: number): DesignComment & { index?: number; restoreToken?: string } | { warning: string | null } | { previousStatus: DesignComment['status']; statusRestoreToken: string; statusConnectAccess?: DesignComment['statusConnectAccess'] } | null {
      if (mutation?.kind === 'restore' && mutation.comment) {
        // As native `Restore`: `index`/`restoreToken` may sit beside the comment or inside it; the sibling wins, and
        // neither is stored with the comment.
        const { index: innerIndex, restoreToken: innerToken, ...comment } = mutation.comment as DesignComment & { index?: number; restoreToken?: string };
        const index = mutation.index ?? innerIndex, restoreToken = mutation.restoreToken ?? innerToken;
        restoreLog = [...restoreLog, { comment: structuredClone(comment), ...(index !== undefined ? { index } : {}), ...(restoreToken !== undefined ? { restoreToken } : {}) }];
        mutation = { ...mutation, comment, index, restoreToken };
      }
      let updated = comments;
      let deleted: DesignComment | undefined, deletedIndex = -1;
      if (!mutation) {
        for (const comment of next) {
          if (files.has(comment.artboard)) continue;
          const old = comments.find(stored => stored.id === comment.id);
          // Studio round-trips unchanged comments exactly as returned by the snapshot.
          if (!old || JSON.stringify(comment) !== JSON.stringify(withReplyTrust(old))) requireExactBoard(comment.artboard);
        }
        if (expectedModified !== commentsModified) throw new Error('Comments changed or the revision is missing. Reload before replacing comments.');
        validateComments(next);
        if (new Set(next.map(comment => comment.id)).size !== next.length) throw new Error('Duplicate comment ID.');
        const warning = commentsCorrupt ? 'The unreadable file was saved to .pandacode/design/comments.json.corrupt before comments.json was replaced.' : null;
        commentsCorrupt = false;
        // As native `with_desktop_origin`: a stored comment keeps where it came from (a Studio reply or edit cannot
        // rewrite it); a new one without a phone access level is the desktop's. `repliesTrusted` is never stored.
        commitComments(structuredClone(next).map(({ repliesTrusted: _trusted, ...comment }) => {
          const old = comments.find(stored => stored.id === comment.id);
          const { origin: _origin, connectAccess: _access, ...rest } = withNoteTrust(comment, old?.noteTrusted === true && old.note === comment.note);
          if (old) return { ...rest, ...(old.origin ? { origin: old.origin } : {}), ...(old.connectAccess ? { connectAccess: old.connectAccess } : {}) };
          return comment.connectAccess ? { ...rest, connectAccess: comment.connectAccess } : { ...rest, origin: 'desktop' as const };
        }));
        return { warning };
      } else if (commentsCorrupt) {
        throw new Error(COMMENTS_PAUSED);
      } else if ((mutation.kind === 'add' || mutation.kind === 'restore') && mutation.comment) {
        validateComment(mutation.comment);
        const verified = mutation.kind === 'restore'
          && verifiesCommentRestore(mutation.comment, mutation.restoreToken, mutation.originalArtboard);
        const comment = verified ? mutation.comment : desktopComment(mutation.comment);
        if (mutation.kind === 'restore' && mutation.expectedBoardModified !== undefined && files.get(comment.artboard)?.modified !== mutation.expectedBoardModified) {
          throw new Error('Artboard changed since it was restored. Its comments could not be restored.');
        }
        requireExactBoard(comment.artboard);
        if (mutation.kind === 'add') {
          if (mutation.expectedBoardModified !== undefined && files.get(comment.artboard)?.modified !== mutation.expectedBoardModified) {
            throw new Error('Artboard changed since the pin was placed.');
          }
          if (mutation.expectedCanvasModified !== undefined && mutation.expectedCanvasModified !== canvasModified) {
            throw canvasConflict(mutation.expectedCanvasModified, canvasModified);
          }
          if (mutation.expectedSystemModified !== undefined && (system.unverified || mutation.expectedSystemModified !== (system.modified ?? 0))) {
            throw new Error('Design tokens changed since you placed this pin. Refresh and place it again.');
          }
        }
        validateComments([comment]);
        // As native: an add appends; a restore (undo of a delete) goes back at the `index` the delete reported, clamped to
        // the list, so every pin keeps its number. A restore of a comment already back is a no-op.
        if (!comments.some(c => c.id === comment.id)) {
          const at = mutation.kind === 'restore' && Number.isInteger(mutation.index) && mutation.index! >= 0 ? Math.min(mutation.index!, comments.length) : comments.length;
          updated = [...comments.slice(0, at), structuredClone(comment), ...comments.slice(at)];
          commitComments(updated);
          if (comment.repliesTrusted === false) untrustedReplies.add(comment.id);
          else untrustedReplies.delete(comment.id);
          return null;
        }
      } else if (mutation.kind === 'delete') {
        deletedIndex = comments.findIndex(c => c.id === mutation.id);
        deleted = comments[deletedIndex];
        if (!deleted) return null;
        updated = comments.filter(c => c.id !== mutation.id);
      } else if (mutation.kind === 'setStatus') {
        const current = comments.find(c => c.id === mutation.id);
        if (!current) throw new Error(`No comment with id ${mutation.id}.`);
        if (!validStatus(mutation.status)) throw new Error('Invalid comment status.');
        const status = mutation.status!;
        const undo = mutation.statusRestoreToken ? statusRestores.get(mutation.statusRestoreToken) : undefined;
        const access = undo?.previousStatus === status && undo.current === JSON.stringify(commentRestoreFields(current)) ? undo.access : undefined;
        const { statusConnectAccess: previousAccess, ...rest } = current;
        const saved = { ...rest, status, ...(access ? { statusConnectAccess: access } : {}) };
        commitComments(comments.map(c => c === current ? saved : c));
        const statusRestoreToken = `preview-status-restore-${++restoreTokens}`;
        statusRestores.set(statusRestoreToken, {
          current: JSON.stringify(commentRestoreFields(saved)), previousStatus: current.status, access: previousAccess,
        });
        return { previousStatus: current.status, statusRestoreToken, ...(access ? { statusConnectAccess: access } : {}) };
      } else throw new Error('Invalid comment mutation.');
      commitComments(updated);
      return deleted ? deletedComment(deleted, deletedIndex) : null;
    },
    /** `sessionId` stamps a newly placed board with the thread that made it, as the native write does. */
    write(name: string, html: string, expectedModified?: number, createOnly = false, place = false, placeNear?: string, sessionId?: string | null, restoreToken?: string): Artboard {
      const requested = normalizeArtboardFilename(name);
      // `Home.html` beside `home.html` rewrites the stored board when unchecked, but a revision belongs to the exact filename (as native artboards.rs:447-457).
      const stored = canonical(requested);
      if (expectedModified !== undefined && stored !== requested) {
        throw new Error('Artboard changed since it was read. Refresh before editing.');
      }
      name = stored;
      if (utf8Bytes(html) > 512 * 1024 || html.includes('\0')) throw new Error('Artboard HTML exceeds the size limit or contains a NUL byte.');
      if (createOnly && files.has(name)) throw new Error('An artboard with this name already exists. Refresh before creating it.');
      if (expectedModified !== undefined && files.get(name)?.modified !== expectedModified) throw new Error('Artboard changed since it was read. Refresh before editing.');
      if (!files.has(name) && files.size >= MAX_ARTBOARDS) throw new Error(`A checkout holds at most ${MAX_ARTBOARDS} artboards.`);
      // As native `design::artboards`: a placing write lays out a new board, or an existing one that has no placement yet; only a
      // board this write creates is attributed to the writing thread.
      const existed = files.has(name);
      // As native `plan_canvas_write`: an unreadable canvas.json is left alone while any board exists on disk (the board
      // this write rewrites included), so every owning thread stays on record.
      const keepCorrupt = canvasCorrupt && files.size > 0;
      // The undo of a board delete: a token the delete handed out for this very name puts back the placement it had, its
      // owning thread included (never the writer's). Any other token is ignored and the write places as usual.
      const restoring = !existed && restoreToken ? boardRestores.get(restoreToken) : undefined;
      const valid = restoring?.name === name, restored = valid ? restoring.placement : undefined;
      // As native (artboards.rs `(None, Some(BoardRestore { placement: None, .. }))`): a valid token for a board that had
      // no placement places it anew automatically, with no owner (never the writer's).
      const shouldPlace = !keepCorrupt && (valid || place || placeNear !== undefined);
      let nextBoards: CanvasState['boards'] | undefined;
      let placement: BoardPlacement | undefined;
      if (shouldPlace) {
        // As native `check_canvas` (`valid_session_id`): an owner that is not a valid thread id fails closed, never stored.
        if (sessionId != null && (typeof sessionId !== 'string' || !SESSION_ID.test(sessionId))) throw new Error('Invalid canvas placement.');
        const lowerName = name.toLowerCase();
        nextBoards = canonicalStoredBoards(!existed ? key => key.toLowerCase() === lowerName : undefined);
        // As native `write_ui_restoring_unlocked`: an already placed board stays exactly where it is (placing never moves
        // it or marks it automatic again, and allocates nothing); an undone delete gets its own placement and owner back,
        // or a fresh unowned automatic one; only a board this write creates is attributed to the writing thread.
        const previous = existed ? nextBoards[name] : restored;
        placement = previous ? structuredClone(previous) : allocatePlacement(nextBoards, html, placeNear && canonical(placeNear), name);
        if (!existed && !valid && sessionId) placement.sessionId = sessionId;
        nextBoards[name] = placement;
        nextBoards = pruneStaleBoards(nextBoards, name);
        // Match native `persist_placed_artboard`: past MAX_ARTBOARDS, new boards fail closed and existing boards save unplaced.
        if (Object.keys(nextBoards).length > MAX_ARTBOARDS) {
          if (!existed) throw new Error('Design folder already has 100 placed artboards; delete or archive an unused board before adding another.');
          nextBoards = undefined;
          placement = undefined;
        } else {
          Object.values(nextBoards).forEach(validatePlacement);
          checkCanvasLimits(nextBoards);
        }
      }
      const artboard = { name, path: `.pandacode/design/${name}`, size: utf8Bytes(html), modified: ++clock };
      files.set(name, { html, modified: artboard.modified });
      if (!nextBoards || !placement) return artboard;
      canvasCorrupt = false;
      canvas = { boards: nextBoards };
      canvasModified = ++clock;
      return { ...artboard, placement: { ...placement } };
    },
    /** As native `design_rename` (design/rename.rs): moves the exact board `requested` to `requestedNew`, with its canvas
     *  placement and the `artboard` of every comment on it. Refuses the same name, a case-only change, a name any board
     *  holds in any letter case, a stale `expectedModified`, an unreadable board and a comments.json it cannot rewrite
     *  whole. An unreadable canvas.json is left as it is (the renamed board is then unplaced). */
    rename(requested: string, requestedNew: string, expectedModified: number, changed?: (names: { board: string; oldName: string }) => void): Artboard {
      const name = normalizeArtboardFilename(requested), newName = normalizeArtboardFilename(requestedNew);
      const board = files.get(name);
      if (!board) throw new Error(RENAME_CHANGED);
      if (newName === name) throw new Error(`The artboard is already named ${name}.`);
      if (newName.toLowerCase() === name.toLowerCase()) throw new Error('Artboard names that differ only in letter case clash on some disks. Choose a different name.');
      if ([...files.keys()].some(key => key.toLowerCase() === newName.toLowerCase())) throw new Error(`Artboard conflict: an artboard named ${newName} already exists. Choose a new name.`);
      if (board.modified !== expectedModified) throw new Error(RENAME_CHANGED);
      if (board.error) throw new Error(board.error);
      // As native `renamed_comments`: a rename rewrites comments.json whole, so an unreadable file or one whose read
      // skipped entries refuses it, whether or not a comment sits on this board (moving the file could strand them).
      if (commentsCorrupt) throw new Error(COMMENTS_CORRUPT_REFUSAL);
      if (commentsWarning) throw new Error(COMMENTS_SKIPPED_REFUSAL);
      const moves = comments.some(c => c.artboard === name);
      files.delete(name);
      const artboard: Artboard = { name: newName, path: `.pandacode/design/${newName}`, size: utf8Bytes(board.html), modified: ++clock };
      files.set(newName, { html: board.html, modified: artboard.modified });
      for (const deleted of commentRestores.values()) {
        if (deleted.board !== name || deleted.boardModified !== board.modified) continue;
        deleted.board = newName;
        deleted.boardModified = artboard.modified;
        deleted.renamed = true;
      }
      if (moves) { comments = comments.map(c => (c.artboard === name ? { ...c, artboard: newName } : c)); commentsModified = ++clock; }
      if (!canvasCorrupt && canvas.boards[name]) {
        const { [name]: placement, ...rest } = canvas.boards;
        canvas = { boards: { ...rest, [newName]: placement } };
        canvasModified = ++clock;
        artboard.placement = { ...placement };
      }
      changed?.({ board: newName, oldName: name });
      return artboard;
    },
    /** Deletes the exact board; returns its stored spelling, which native `design::ipc` names in the `design-changed` event. */
    delete: (requested: string, expectedModified?: number): string => deleteBoard(requested, expectedModified).name,
    /** As native `design_delete`'s result: the board's undo token and each comment it removed, flattened with where it sat
     *  in comments.json (`index`) and its own undo token. */
    deleteBoard: (requested: string, expectedModified?: number): BoardDeleteResult => deleteBoard(requested, expectedModified),
    /** The system as read; rules and DESIGN.md a file smuggled hidden characters into come back without them (defense in depth). */
    systemRead: (): DesignSystemPayload & { hasTokens?: boolean } => ({
      ...structuredClone(system),
      checkoutId,
      rules: stripHiddenText(system.rules, true),
      ...(system.designDoc !== undefined ? { designDoc: stripHiddenText(system.designDoc, true) } : {}),
    }),
    designDocRead,
    designDocSave(designDoc: string, expectedDesignDocModified?: number, repairDesignDocUnverified = false): DesignDocPayload {
      checkDesignDocSave(designDoc, expectedDesignDocModified, repairDesignDocUnverified, true);
      system = { ...system, ...savedDesignDoc(designDoc), designDocUnverified: undefined, designDocWarning: undefined };
      return designDocRead();
    },
    /** Test hook: seed, update or clear DESIGN.md directly (also simulates external edits by advancing designDocModified). */
    setDesignDoc(content: string | null, options?: { valid?: boolean; unverified?: boolean; warning?: string }): void {
      if (content === null) {
        const { hasDesignDoc: _h, designDoc: _d, designDocModified: _m, designDocValid: _v, designDocUnverified: _u, designDocWarning: _w, ...rest } = system;
        system = rest;
        return;
      }
      const unverified = Boolean(options?.unverified);
      system = {
        ...system,
        hasDesignDoc: true,
        designDoc: unverified ? undefined : content,
        designDocModified: unverified ? 0 : ++clock,
        designDocValid: unverified ? false : (options?.valid ?? isDesignDocValid(content)),
        ...(unverified ? { designDocUnverified: true } : { designDocUnverified: undefined }),
        ...(options?.warning !== undefined ? { designDocWarning: options.warning } : { designDocWarning: undefined }),
      };
    },
    /** Test hook: design system files become oversized/unreadable (`unverified: true`, `modified: 0`). */
    corruptSystem(warning = 'Invalid tokens.json; using default foundations: Design system file is unreadable.', hasSystem = true): void {
      system = { hasSystem, hasTokens: false, modified: 0, unverified: true, checkoutId, tokens: structuredClone(DEFAULT_TOKENS), tokensCss: compileTokensCss(DEFAULT_TOKENS), rules: '', warning, ...preservedDesignDoc(system) };
    },
    systemSave(tokens: DesignTokens, rules: string, expectedModified?: number, repairUnverified = false, designDoc?: string, expectedDesignDocModified?: number, repairDesignDocUnverified = false): DesignSystemPayload {
      if (typeof rules !== 'string' || utf8Bytes(rules) > 256 * 1024 || rules.includes('\0')) throw new Error('Design rules exceed the size limit or contain a NUL byte.');
      if (hasHiddenText(rules, true)) throw new Error('Design rules cannot contain hidden or control characters.');
      if (designDoc !== undefined) checkDesignDocSave(designDoc, expectedDesignDocModified, repairDesignDocUnverified, true);
      if (repairUnverified) {
        if (!system.unverified || (expectedModified !== undefined && expectedModified !== 0)) throw new Error('Design system changed since it was read. Reload the latest system before saving.');
      } else if (expectedModified !== undefined && (system.unverified || system.modified !== expectedModified)) {
        throw new Error('Design system changed since it was read. Reload the latest system before saving.');
      }
      validateTokenNames(tokens);
      const canonical = structuredClone(canonicalizeDesignTokens(tokens));
      const tokensCss = compileTokensCss(canonical);
      const docFields = designDoc !== undefined
        ? savedDesignDoc(designDoc)
        : preservedDesignDoc(system);
      system = { hasSystem: true, hasTokens: true, modified: ++clock, checkoutId, tokens: canonical, tokensCss, rules, ...docFields };
      return structuredClone(system);
    },
    systemExtract(overwrite = true, expectedModified?: number, repairUnverified = false): DesignSystemPayload {
      if (overwrite || !system.hasSystem) {
        if (repairUnverified) {
          if (!system.unverified || (expectedModified !== undefined && expectedModified !== 0)) throw new Error('Design system changed since it was read. Reload the latest system before extracting.');
        } else if (expectedModified !== undefined && (system.unverified || system.modified !== expectedModified)) {
          throw new Error('Design system changed since it was read. Reload the latest system before extracting.');
        }
      }
      const extracted: DesignSystemPayload & { hasTokens?: boolean } = { hasSystem: true, hasTokens: true, checkoutId, tokens: structuredClone(DEFAULT_TOKENS), tokensCss: compileTokensCss(DEFAULT_TOKENS), rules: '# Design constitution\n\nUse semantic tokens for every color, space and radius.\nDesign light and dark together.', sources: ['src/design-system.css', 'src/styles.css'], saved: overwrite || !system.hasSystem, ...preservedDesignDoc(system) };
      if (extracted.saved) { extracted.modified = ++clock; system = structuredClone(extracted); }
      else { extracted.modified = system.modified; if (system.unverified) extracted.unverified = true; }
      return structuredClone(extracted);
    },
    canvasRead: (): CanvasState => canvasCorrupt
      ? { boards: {}, modified: canvasModified, checkoutId, corrupt: true, warning: CORRUPT_CANVAS }
      : { boards: structuredClone(canvas.boards), modified: canvasModified, checkoutId },
    /** Test hook: canvas.json becomes unreadable (as a bad merge leaves it). */
    corruptCanvas(): void { canvasCorrupt = true; canvas = { boards: {} }; canvasModified = ++clock; },
    /** Test hook: seed canvas.json placements directly (e.g. stale case-variant keys or over-cap maps). */
    setCanvasBoards(boards: CanvasState['boards']): void { canvasCorrupt = false; canvas = { boards: structuredClone(boards) }; canvasModified = ++clock; },
    /** Test hook: swap files at one path, optionally changing checkout identity or simulating a matching revision. */
    swapBranchState(next: { boards?: CanvasState['boards']; files?: Record<string, string>; newCheckout?: boolean; canvasModified?: number }): void {
      if (next.newCheckout) {
        checkoutId = `preview:${crypto.randomUUID()}`;
        commentRestores.clear();
        statusRestores.clear();
      }
      if (next.files) {
        files.clear();
        for (const [name, html] of Object.entries(next.files)) {
          files.set(normalizeArtboardFilename(name), { html, modified: ++clock });
        }
      }
      if (next.boards !== undefined) {
        canvasCorrupt = false;
        canvas = { boards: structuredClone(next.boards) };
        canvasModified = next.canvasModified ?? ++clock;
      }
    },
    /** As native `design_canvas_repack`: re-flows the automatically placed boards with the Studio's measured content
     *  heights (`repackBoards`), guarded by the canvas revision (required); nothing is written when no board moves. */
    canvasRepack(measuredHeights: Record<string, number>, expectedModified?: number): CanvasRepackResult {
      if (!measuredHeights || typeof measuredHeights !== 'object' || Array.isArray(measuredHeights)) throw new Error('Invalid measured height.');
      const entries = Object.entries(measuredHeights);
      if (entries.length > MAX_ARTBOARDS) throw new Error('Too many measured heights.');
      if (entries.some(([name, height]) => !isStoredArtboardName(name) || typeof height !== 'number' || !Number.isFinite(height) || height < 0)) throw new Error('Invalid measured height.');
      if (expectedModified !== canvasModified) throw new Error('Canvas changed since you last read it. Reload before replacing.');
      if (canvasCorrupt) throw new Error(`canvas.json is unreadable, so boards cannot be repacked (${CORRUPT_CANVAS}). Use Reset layout in Design Studio to replace it.`);
      const boards = pruneStaleBoards(canonicalStoredBoards());
      const moved = repackBoards(boards, measuredHeights);
      if (moved.length) {
        checkCanvasLimits(boards);
        canvas = { boards };
        canvasModified = ++clock;
      }
      return { modified: canvasModified, moved, boards: structuredClone(moved.length ? boards : canvas.boards) };
    },
    /** A full save (`next`, no `updates`) or a delta save (`updates`; `next` may be omitted, as the Studio does). */
    canvasSave(next: CanvasState | undefined, updates?: Record<string, (BoardPlacementPatch & { expectedAbsent?: boolean }) | null>, expectedModified?: number): CanvasSaveResult {
      // The native CanvasState refuses unknown fields; its read-only `corrupt` and `warning` are accepted and never stored.
      const unknown = Object.keys(next ?? {}).find(key => !['boards', 'modified', 'checkoutId', 'corrupt', 'warning'].includes(key));
      if (unknown) throw new Error(`invalid args \`canvas\` for command \`design_canvas_save\`: unknown field \`${unknown}\``);
      if (updates && expectedModified !== undefined && expectedModified !== canvasModified) throw canvasConflict(expectedModified, canvasModified);
      if (updates && canvasCorrupt && files.size > 0) throw new Error(`${CORRUPT_CANVAS}. canvas.json was left unchanged so existing boards keep their owning threads; save the full canvas in Design to repair it.`);
      const repaired = !updates && canvasCorrupt;
      if (!updates) {
        if (!next) throw new Error('invalid args `canvas` for command `design_canvas_save`: missing field `canvas`');
        // As native `with_stored_owners`: a client `sessionId` is ignored; stored canvas keys are canonicalized against
        // live files so each board takes its owner from the canonical stored entry, and omitted owned placements stay.
        // Every board, placement and the revision are checked before anything (stale placements included) changes.
        if (Object.keys(next.boards).length > MAX_ARTBOARDS) throw new Error('Too many canvas placements.');
        const storedBoards = canonicalStoredBoards();
        const boards: CanvasState['boards'] = Object.fromEntries(Object.entries(next.boards).map(([name, { x, y, width, group, theme, auto }]) => {
          if (!isStoredArtboardName(name)) { normalizeArtboardFilename(name); throw new Error('Invalid canvas placement.'); }
          requireExactBoard(name);
          const thread = storedBoards[name]?.sessionId;
          const placement = { x, y, ...(width !== undefined ? { width } : {}), ...(group !== undefined ? { group } : {}), ...(theme !== undefined ? { theme } : {}), ...(thread ? { sessionId: thread } : {}), ...(auto ? { auto } : {}) };
          validatePlacement(placement);
          return [name, placement];
        }));
        if (expectedModified !== canvasModified) throw canvasConflict(expectedModified, canvasModified);
        const keptOwned = Object.entries(storedBoards).filter(([name, placement]) => placement.sessionId && !(name in boards) && files.has(name));
        const mergedBoards: CanvasState['boards'] = pruneStaleBoards({ ...boards, ...Object.fromEntries(keptOwned.map(([name, placement]) => [name, { ...placement }])) });
        checkCanvasLimits(mergedBoards);
        canvas = { boards: mergedBoards };
        canvasCorrupt = false;
      } else {
        for (const requested of Object.keys(updates)) {
          if (!isStoredArtboardName(requested)) {
            normalizeArtboardFilename(requested);
            throw new Error('Invalid canvas placement.');
          }
        }
        // A delta targets the exact filename the Studio edited. A surviving sibling never inherits the edit.
        const staleCase = (name: string) => !files.has(name) && canonical(name) !== name;
        const names = Object.keys(updates);
        if (names.length && names.every(staleCase)) return { modified: canvasModified, warning: null };
        // Match native `canvas_save_delta_unlocked`: drop stale keys named by this save before canonicalizing remaining stored keys.
        const boards: CanvasState['boards'] = canonicalStoredBoards(key => Object.prototype.hasOwnProperty.call(updates, key) && staleCase(key));
        for (const [name, placement] of Object.entries(updates)) {
          if (staleCase(name)) { delete boards[name]; continue; }
          if (placement === null) {
            // As native: a null never strips the owner of a board still on disk.
            if (!(boards[name]?.sessionId && files.has(name))) delete boards[name];
            continue;
          }
          // As native: a delta never sets, clears or reassigns a board's thread (only agent writes attribute boards).
          const { defaultX = 0, defaultY = 0, expected, expectedAbsent, sessionId: _ignoredOwner, ...patch } = placement;
          if (expectedAbsent && boards[name] !== undefined) throw new Error(PLACEMENT_CONFLICT);
          if (expected && !matchesPlacement(boards[name], expected)) throw new Error(PLACEMENT_CONFLICT);
          if (!Number.isFinite(defaultX) || !Number.isFinite(defaultY)) throw new Error('Invalid canvas placement.');
          const current = boards[name] ?? { x: defaultX, y: defaultY };
          const { x, y, width, group, theme, sessionId } = { ...current, ...patch };
          // As native: a move or resize is the user's choice, so a later repack leaves the board alone.
          const auto = current.auto === true && x === current.x && y === current.y && (width ?? undefined) === current.width;
          const merged = { x, y, width: width ?? undefined, group: group ?? undefined, theme: theme ?? undefined, sessionId: sessionId ?? undefined };
          validatePlacement(merged);
          if (!files.has(name)) continue;
          boards[name] = { x, y, ...(width != null ? { width } : {}), ...(group != null ? { group } : {}), ...(theme != null ? { theme } : {}), ...(sessionId != null ? { sessionId } : {}), ...(auto ? { auto } : {}) };
        }
        const pruned = pruneStaleBoards(boards);
        checkCanvasLimits(pruned);
        canvas = { boards: pruned };
        canvasCorrupt = false;
      }
      canvasModified = ++clock;
      return {
        modified: canvasModified,
        warning: repaired ? `${CORRUPT_CANVAS}. The unreadable file was saved to .pandacode/design/canvas.json.corrupt before canvas.json was replaced.` : null,
      };
    },
    audit(requested: string, exact = true) {
      const filename = normalizeArtboardFilename(requested);
      const name = exact ? filename : canonical(filename), file = files.get(name);
      if (!file) throw new Error(`No artboard named ${name}.`);
      if (file.error) throw new Error(file.error);
      const placement = canvas.boards[name];
      if (placement) validatePlacement(placement);
      const source = buildInertArtboardDocument(file.html, system.tokensCss, placement?.theme ?? 'light');
      const doc = typeof DOMParser !== 'undefined' ? new DOMParser().parseFromString(source, 'text/html') : null;
      return { ...auditArtboardDocument(doc, file.html, system.tokens), artboard: name };
    },
    resolve(id: string, note?: string): void {
      if (!comments.some(c => c.id === id)) throw new Error(`No comment with id ${id}.`);
      commitComments(comments.map(c => c.id === id ? { ...c, status: 'resolved', ...(note != null ? { note, noteTrusted: true } : {}) } : c));
    },
  };
}
