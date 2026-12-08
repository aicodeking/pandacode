// Demo answers for the `design` feature group (src/connect/api/design.ts): two made-up artboards
// used by every demo checkout, an SVG standing in for the computer's rendered PNG, and
// a few comments per checkout. Changes live for the demo session only. See ./index.ts.
import type { DesignComment, DesignComments, DesignList, DesignPreviewPage, PreviewElement } from '../connect/api/design.ts';
import { utf8Length } from '../store/files.ts';
import { decodeWorktree } from '../store/git.ts';
import { replyText } from '../ui/design/reply.ts';
import { handlers as demoGit } from './git.ts';
import type { DemoContext, DemoHandlers } from './index.ts';

const MIN = 60_000;
/** The host's limits on a reply (`MAX_COMMENT_BYTES`, replies per comment in `comments.rs`). */
const MAX_REPLY_BYTES = 4000;
const MAX_REPLIES = 100;
const ARTBOARD_WIDTH = 390;
const ARTBOARD_HEIGHT = 640;

const HTML: Readonly<Record<string, string>> = {
  'home.html': '<!doctype html>\n<title>Home</title>\n<header><h1>Uploads</h1><button>New upload</button></header>\n<main><ul class="files"><li>report.pdf</li><li>logo.svg</li></ul><a href="#all">View all files</a></main>\n',
  'settings.html': '<!doctype html>\n<title>Settings</title>\n<main><h1>Settings</h1><label><input type="checkbox"> Retry failed uploads</label></main>\n',
};

/** The "View all files" link under the rows, drawn by `previewSvg` and named by `previewElements`. */
const LINK = { label: 'View all files', x: 20, y: 344, width: 110, height: 22 };

const previewRows = (name: string) => (name === 'home.html' ? ['report.pdf', 'logo.svg', 'notes.md'] : ['Retry failed uploads', 'Keep originals', 'Upload on Wi-Fi only']);

/** A phone-sized mock of the artboard, as the computer's QuickLook render would show it. */
function previewSvg(name: string): string {
  const title = name === 'home.html' ? 'Uploads' : 'Settings';
  const rows = previewRows(name);
  const items = rows.map((row, i) => `<rect x="20" y="${140 + i * 64}" width="350" height="52" rx="12" fill="#ffffff" stroke="#e4ded3"/><text x="36" y="${172 + i * 64}" font-size="16" fill="#333">${row}</text>`).join('');
  return `<svg xmlns="http://www.w3.org/2000/svg" width="${ARTBOARD_WIDTH}" height="${ARTBOARD_HEIGHT}" viewBox="0 0 ${ARTBOARD_WIDTH} ${ARTBOARD_HEIGHT}">`
    + `<rect width="${ARTBOARD_WIDTH}" height="${ARTBOARD_HEIGHT}" fill="#f6f2ea"/>`
    + `<text x="20" y="70" font-size="30" font-weight="700" fill="#222">${title}</text>`
    + '<rect x="250" y="44" width="120" height="36" rx="18" fill="#3b82f6"/><text x="270" y="68" font-size="14" fill="#fff">New upload</text>'
    + `${items}${name === 'home.html' ? `<text x="${LINK.x}" y="${LINK.y + 16}" font-size="15" fill="#3b82f6" text-decoration="underline">${LINK.label}</text>` : ''}</svg>`;
}

/** The demo render's hit map, matching `previewSvg`, so a tap names what it lands on. */
function previewElements(name: string): PreviewElement[] {
  const title = name === 'home.html' ? 'Uploads' : 'Settings';
  const rows = previewRows(name);
  return [
    { tag: 'main', label: '', bbox: { x: 0, y: 0, width: ARTBOARD_WIDTH, height: ARTBOARD_HEIGHT } },
    { tag: 'h1', label: title, bbox: { x: 20, y: 40, width: 200, height: 40 } },
    ...rows.map((row, i) => ({ tag: 'li', label: row, bbox: { x: 20, y: 140 + i * 64, width: 350, height: 52 } })),
    ...(name === 'home.html' ? [
      { tag: 'button', label: 'New upload', bbox: { x: 250, y: 44, width: 120, height: 36 } },
      { tag: 'a', label: LINK.label, bbox: { x: LINK.x, y: LINK.y, width: LINK.width, height: LINK.height } },
    ] : []),
  ];
}

/** Made on first use for each checkout, and replaced on every change. */
type CommentsSnapshot = { comments: readonly DesignComment[]; commentsModified: number };
const byCheckout = new Map<string, CommentsSnapshot>();

const pin = (id: string, artboard: string, x: number, y: number, text: string, createdAt: number, status: DesignComment['status'] = 'open'): DesignComment =>
  ({ id, artboard, selector: 'body', bbox: { x: x - 8, y: y - 8, width: 16, height: 16 }, text, status, createdAt });

function seed(now: number): readonly DesignComment[] {
  return [
    pin('demo-c1', 'home.html', 310, 62, 'Make this button a bit smaller.', now - 90 * MIN),
    {
      ...pin('demo-c2', 'home.html', 120, 230, 'Show the file size on each row.', now - 60 * MIN),
      note: 'Check the units on small files.',
      noteTrusted: false,
      replies: [
        { id: 'demo-r1', author: 'agent', text: 'Added sizes in a muted column.', createdAt: now - 50 * MIN },
        { id: 'demo-r2', author: 'user', text: 'The units look right on my phone.', createdAt: now - 45 * MIN, connectAccess: 'full' },
        { id: 'demo-r3', author: 'user', text: 'Could the sizes use a little more contrast?', createdAt: now - 40 * MIN, connectAccess: 'control' },
        { id: 'demo-r4', author: 'user', text: 'Checking the compact layout too.', createdAt: now - 35 * MIN, connectAccess: 'view' },
      ],
      repliesTrusted: false,
    },
    pin('demo-c3', 'settings.html', 160, 166, 'Turn this on by default.', now - 30 * MIN, 'resolved'),
  ];
}

function commentsSnapshot(ctx: DemoContext, checkout: string): CommentsSnapshot {
  const found = byCheckout.get(checkout);
  if (found) return found;
  const snapshot = { comments: seed(ctx.host.now()), commentsModified: 0 };
  byCheckout.set(checkout, snapshot);
  return snapshot;
}

const renderRevision = (checkout: string, name: string) => `demo-render-${checkout}/${name}`;

type Target = { projectId?: string; sessionId?: string };

/** Tasks on the main checkout share their project's designs. */
function resolveTarget(ctx: DemoContext, p: Target): { checkout: string; state: { archived?: true } } {
  const list = ctx.state.tasks[ctx.deviceId];
  const task = p.sessionId ? list?.tasks.find(t => t.sessionId === p.sessionId) : undefined;
  const projectId = p.sessionId ? task?.projectId : list?.projects.find(project => project.id === p.projectId)?.id;
  if (!projectId) throw new Error(p.sessionId || p.projectId ? 'That project or task no longer exists.' : 'Choose a project or a task.');
  const worktree = task ? decodeWorktree(demoGit['worktree.status'](ctx, { sessionId: task.sessionId })) : undefined;
  const worktreeKey = task && worktree?.worktree ? [task.sessionId, worktree.branch] : null;
  const checkout = `demo-checkout-${JSON.stringify([ctx.deviceId, projectId, worktreeKey])}`;
  return { checkout, state: task?.archived === true ? { archived: true } : {} };
}

/** The checkout's comments, refusing a stale `expectedCommentsModified`. */
function checkCommentsRevision(ctx: DemoContext, checkout: string, expected: unknown): CommentsSnapshot {
  const snapshot = commentsSnapshot(ctx, checkout);
  if (expected !== undefined && expected !== snapshot.commentsModified) throw new Error('The comments changed. Refresh and try again.');
  return snapshot;
}

function checkWriteTarget(ctx: DemoContext, p: Target & { expectedCheckout?: unknown }): string {
  const { checkout, state } = resolveTarget(ctx, p);
  if (state.archived) throw new Error('This thread is archived. Restore it to edit designs.');
  if (p.expectedCheckout !== checkout) throw new Error('The checkout changed. Refresh and try again.');
  return checkout;
}

/** "home" or "home.html" → "home.html", when that artboard exists. */
function artboard(name: unknown): string {
  const text = String(name ?? '');
  const full = text.endsWith('.html') ? text : `${text}.html`;
  if (!HTML[full]) throw new Error(`No artboard named ${full}.`);
  return full;
}

export const handlers: DemoHandlers = {
  'design.list': (ctx, p) => {
    const { checkout, state } = resolveTarget(ctx, p);
    const open = commentsSnapshot(ctx, checkout).comments.filter(c => c.status === 'open').reduce<Record<string, number>>((acc, c) => ({ ...acc, [c.artboard]: (acc[c.artboard] ?? 0) + 1 }), {});
    const now = ctx.host.now();
    const artboards = Object.entries(HTML).map(([name, html], i) => {
      const editedAt = now - (i + 1) * 3 * 60 * MIN;
      return { name, size: html.length, modified: Math.floor(editedAt / 1000), editedAt };
    });
    return { artboards, open, preview: true, ...state } satisfies DesignList;
  },
  'design.read': (ctx, p) => {
    resolveTarget(ctx, p);
    const text = HTML[artboard(p.name)];
    return { text, offset: 0, total: text.length, done: true };
  },
  'design.preview': (ctx, p) => {
    const { checkout, state } = resolveTarget(ctx, p);
    const name = artboard(p.name);
    const data = btoa(previewSvg(name));
    return {
      mime: 'image/svg+xml', total: data.length, offset: 0, data, done: true, scale: 1,
      width: ARTBOARD_WIDTH, height: ARTBOARD_HEIGHT, elements: previewElements(name),
      checkoutId: checkout, renderRevision: renderRevision(checkout, name), ...state,
    } satisfies DesignPreviewPage;
  },
  'design.comments': (ctx, p) => {
    const { checkout, state } = resolveTarget(ctx, p);
    const only = p.artboard ? artboard(p.artboard) : null;
    const { comments, commentsModified } = commentsSnapshot(ctx, checkout);
    return {
      // Each with its position in the file, as the host sends it.
      comments: comments.map((c, index) => ({ ...c, index })).filter(c => !only || c.artboard === only), truncated: false,
      checkout, commentsModified, corrupt: false, ...state,
    } satisfies DesignComments;
  },
  'design.comment': (ctx, p) => {
    const checkout = checkWriteTarget(ctx, p);
    const name = artboard(p.artboard);
    if (p.expectedRenderRevision !== renderRevision(checkout, name)) throw new Error('The artboard preview changed. Refresh and place the pin again.');
    const { x, y } = p;
    if (!Number.isFinite(x) || !Number.isFinite(y) || x < 0 || y < 0 || x > ARTBOARD_WIDTH || y > ARTBOARD_HEIGHT) {
      throw new Error('The pin is outside the artboard preview.');
    }
    const text = String(p.text ?? '').trim();
    if (!text) throw new Error('Write a comment first.');
    const now = ctx.host.now();
    const { comments, commentsModified } = commentsSnapshot(ctx, checkout);
    const comment = pin(`demo-pin-${commentsModified + 1}`, name, x, y, text, now);
    byCheckout.set(checkout, { comments: [...comments, comment], commentsModified: commentsModified + 1 });
    return { comment };
  },
  'design.resolve': (ctx, p) => {
    const checkout = checkWriteTarget(ctx, p);
    const { comments, commentsModified } = checkCommentsRevision(ctx, checkout, p.expectedCommentsModified);
    const found = comments.find(c => c.id === p.commentId);
    if (!found) throw new Error('This comment no longer exists.');
    const comment: DesignComment = { ...found, status: p.status === 'open' ? 'open' : 'resolved' };
    byCheckout.set(checkout, { comments: comments.map(c => (c.id === comment.id ? comment : c)), commentsModified: commentsModified + 1 });
    return { comment };
  },
  'design.reply': (ctx, p) => {
    const checkout = checkWriteTarget(ctx, p);
    if (typeof p.expectedCommentsModified !== 'number') throw new Error('A comments revision is required.');
    const { comments, commentsModified } = checkCommentsRevision(ctx, checkout, p.expectedCommentsModified);
    const found = comments.find(c => c.id === p.commentId);
    if (!found) throw new Error('This comment no longer exists.');
    const text = replyText(String(p.text ?? ''));
    if (!text) throw new Error('Write a reply first.');
    if (utf8Length(text) > MAX_REPLY_BYTES) throw new Error(`The reply is over the ${MAX_REPLY_BYTES}-byte limit.`);
    const replies = found.replies ?? [];
    if (replies.length >= MAX_REPLIES) throw new Error('This comment has too many replies.');
    const reply = { id: `demo-reply-${commentsModified + 1}`, author: 'user' as const, text, createdAt: ctx.host.now(), connectAccess: 'full' as const };
    const comment: DesignComment = { ...found, replies: [...replies, reply] };
    byCheckout.set(checkout, { comments: comments.map(c => (c.id === comment.id ? comment : c)), commentsModified: commentsModified + 1 });
    return { comment };
  },
};
