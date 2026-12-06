/* Design Studio layout: geometry constants, label truncation, the docked grid's layout and camera math, Full View's
 * framing, the docked thread strip, board headers and the docked footer. Pure except the strip, header and footer
 * helpers, which only read and write the elements they are given; design-canvas.ts owns all Studio state. */
import { escape, icon } from './dom.ts';

export type Point = { x: number; y: number };
export type View = { x: number; y: number; z: number };
/** `stacked`: the Studio is in its stacked layout (at most STACKED_STUDIO_MAX_WIDTH wide, the drawer under the stage),
 *  where the stage caption hides and the tool dock sits on the stage floor. */
export type Viewport = { width: number; height: number; stacked?: boolean; floored?: boolean };
export type Box = { x: number; y: number; width: number; height: number };
/** What the layout needs of a board: its saved position and its size. */
export type Placed = { name: string; x: number; y: number; width: number; height: number };
export type WrapRange = { maxY: number; minY: number; left: number; right: number; x: number | null };

// HEADER_SPACE: room above the artboards for a header, the quick-action strip stacked over the name row.
export const GAP = 100, HEADER_SPACE = 84, WIDTH = 1280, HEIGHT = 760, MAX_HEIGHT = 6000, MIN_ZOOM = .05, MAX_ZOOM = 4;
/** Fit (never manual zoom) may go below MIN_ZOOM so a crowded checkout never clips. */
export const FIT_MIN_ZOOM = .02;
/** The docked tab below this width wraps boards into a grid on screen only (`canvas.json` keeps the saved layout). */
export const DOCKED_WRAP_WIDTH = 420;
const DOCKED_WRAP_MAX_COLUMNS = 2, WRAP_LABEL_PX = 28;
/** A docked pane narrower than this (a laptop window's inspector, ~250px) lays its boards out in one column at its width
 *  fit, filling the pane and scrolling vertically, instead of fitting a grid of tiny thumbnails to its height. Its
 *  drawer is shorter and the thread strip steps aside (design-canvas.css and design-canvas.ts `data-docked-narrow`). */
export const DOCKED_NARROW_WIDTH = 280;
/** Four 24px buttons, three 1px gaps and a 1px border and padding on each side. */
export const DOCKED_STRIP_WIDTH = 103;
/** A cell too narrow for the whole strip beside a readable name keeps two actions there (Open in Full View and
 *  Implement; design-canvas.css hides Theme and Duplicate on `data-strip-compact`): two 24px buttons, a gap, the frame. */
const DOCKED_STRIP_COMPACT_WIDTH = 53;
/** A label-row strip starting within this many screen pixels of its board's right edge (or past it) reaches past the
 *  board: it gets a hover bridge back over the label row. */
const STRIP_BOARD_OVERLAP_PX = 12;
const DOCKED_STRIP_HEIGHT = 28, DOCKED_STRIP_INSET_PX = 4;
/** A docked name keeps at least this many screen pixels beside a strip in its label row; narrower cells float it over the
 *  thumbnail instead. */
const HEADER_STRIP_MIN_LABEL_PX = 48;
const SHORT_THUMBNAIL_PX = 64;
const SHORT_THUMBNAIL_STRIP_GAP_PX = 0;
export const MIN_ROW_HEIGHT_PX = DOCKED_STRIP_HEIGHT + DOCKED_STRIP_INSET_PX;
/** Screen pixels between a docked row's thumbnails and the next row's name. */
const WRAP_ROW_BREATH_PX = 14;
/** Screen pixels between the viewport's top edge and the name of the row resting there: the first row at rest and every
 *  row a scroll snaps to. Less than WRAP_ROW_BREATH_PX, so no sliver of the row above ever shows over a snapped row. */
const WRAP_NAME_INSET_PX = 10;
/** Screen pixels between one wrapped row's thumbnails and the next row's: that row's name and the breathing room. */
const WRAP_ROW_CLEARANCE_PX = WRAP_LABEL_PX + WRAP_ROW_BREATH_PX;
/** Screen space before the first project row for its divider (16px line plus 8px below). */
export const PROJECT_DIVIDER_PX = 24;
/** Screen space above the first row for the "This thread" heading, kept only when project boards follow this thread's
 *  own (the grid then has two groups, each under its heading, like the Project boards divider). */
export const wrapLead = (spots: readonly { projectStart?: boolean }[]): number => (spots.some(s => s.projectStart) ? PROJECT_DIVIDER_PX : 0);
/** The first row's name and its top margin. The footer sits outside the viewport. */
export const WRAP_TOP_PAD = WRAP_LABEL_PX + WRAP_NAME_INSET_PX;
const WRAP_BOTTOM_PAD = 14, WRAP_SIDE_PAD = 12;
/** The most columns the docked grid tries (three only from five boards); mixed pair packing up to this many boards. */
const WRAP_MAX_GRID_COLUMNS = 3, WRAP_PACK_MAX_BOARDS = 6;
/** A docked grid whose widest board would fit narrower than DOCKED_LEGIBLE_PX, however many boards it holds, is laid out
 *  at a legible width instead and scrolls vertically. */
const DOCKED_LEGIBLE_PX = 92;
/** A docked grid of DOCKED_FILL_MIN_BOARDS to DOCKED_FILL_MAX_BOARDS boards whose fit leaves its rows filling less than
 *  DOCKED_MIN_FILL of the pane's width on average (a height-bound column of thumbnails beside blank canvas) is laid
 *  out to fill the width instead and scrolls vertically, as a crowded grid does. */
const DOCKED_FILL_MIN_BOARDS = 4, DOCKED_FILL_MAX_BOARDS = 5, DOCKED_MIN_FILL = .75;
/** A docked grid of at most DOCKED_ROOMY_MAX_BOARDS boards laid out in columns that fill less than
 *  DOCKED_ROOMY_HEIGHT_FILL of the pane's height (two columns of 10% thumbnails over two-thirds of empty pane) takes one
 *  column instead whenever that column, fitted to the whole pane, shows the boards larger. */
const DOCKED_ROOMY_MAX_BOARDS = 4, DOCKED_ROOMY_HEIGHT_FILL = .6;
/** A docked grid thumbnail shows a board's first screen: a desktop board at most DOCKED_DESKTOP_RATIO of its width
 *  tall, a phone board (narrower than DOCKED_PHONE_WIDTH) DOCKED_PHONE_RATIO, never capped below HEIGHT. Full View and
 *  the wide canvas always show the whole board. */
const DOCKED_DESKTOP_RATIO = .85, DOCKED_PHONE_RATIO = 2.2, DOCKED_PHONE_WIDTH = 600;
/** Full View keeps a board between the header and the floating tool dock plus its caption. */
export const FULL_BOTTOM_CLEAR = 92;
/** Below this stage height (e.g. 640×560 with stacked Inspect or System open), the stage caption hides and the
 *  floating tool dock sits 6px from the stage floor (~44px tall + 8px clearance = 58px). */
export const FULL_SHORT_STAGE_HEIGHT = 280;
export const FULL_SHORT_BOTTOM_CLEAR = 58;
/** The Studio's stacked layout (design-canvas.css `@container design-studio (max-width:899px)`): the drawer sits under
 *  the stage, the caption hides at every stage height and the dock sits 6px off the floor, so Full View reserves only
 *  the dock (FULL_SHORT_BOTTOM_CLEAR) and frames a one-screen board whole above it, never under the dock or drawer. */
export const STACKED_STUDIO_MAX_WIDTH = 899;
/** Full View frames a desktop or tablet board (at least FULL_PHONE_WIDTH wide) at its width fit: whole and
 *  centred when it fits above the tool dock, else top-aligned and scrolled (a 1280×1480 page reads at the same zoom as a
 *  1280×2000 one, never shrunk to a sliver). A single-screen phone board (at most FULL_PHONE_SCREEN tall) may shrink to
 *  show all of it, down to FULL_WHOLE_MIN_RATIO of its width fit; a taller phone board scrolls at its width fit too. */
const FULL_PHONE_WIDTH = 600, FULL_PHONE_SCREEN = 900, FULL_WHOLE_MIN_RATIO = .45;
/** A one-screen desktop board (at most FULL_DESKTOP_SCREEN tall) a little taller than the room above the tool dock
 *  shrinks by at most 1 - FULL_DESKTOP_MIN_RATIO of its width fit to show whole, clear of the dock; a taller page (a
 *  multi-screen landing, a 1280×1480 page) keeps its width fit, top-aligned and scrolled. */
const FULL_DESKTOP_SCREEN = 1100, FULL_DESKTOP_MIN_RATIO = .85;
/** In the stacked stage (shorter, under its drawer) a one-screen desktop board shows whole while that keeps at least
 *  FULL_STACKED_MIN_RATIO of its width fit; below that it reads at its width fit, top-aligned and scrolled, never as a
 *  thumbnail. A one-screen phone board always shows whole there. */
const FULL_STACKED_MIN_RATIO = .75;
/** In the stacked stage a one-screen phone board shows whole only while that keeps FULL_STACKED_PHONE_MIN_RATIO of its
 *  width fit; below that it reads at its width fit, top-aligned and scrolled, never as a 66px thumbnail. */
const FULL_STACKED_PHONE_MIN_RATIO = .75;
/** The stacked Full View's stage ends above a floor strip holding the tool dock (design-canvas.css
 *  `--design-dock-floor`), so a board only keeps this breathing room above the viewport's own bottom edge. */
export const FULL_FLOOR_BOTTOM_CLEAR = 12;
/** A thread chip's name is middle-truncated (`middleTruncateLabel`) to at most THREAD_CHIP_MAX_CHARS characters, and
 *  shortened further only as far as its row needs, never below THREAD_CHIP_MIN_CHARS. */
const THREAD_CHIP_MAX_CHARS = 16, THREAD_CHIP_MIN_CHARS = 7;
/** Middle truncation keeps at least this many leading characters (`onb…welcome`, never `o…welcome`), and a head of
 *  about this share of the room, so names that share a prefix (`checkout-flow-…`) keep the same head and differ in
 *  their tails. */
export const TRUNCATE_MIN_HEAD = 3;
const TRUNCATE_HEAD_SHARE = .42;

type WrapLayout<B> = { rows: B[][]; z: number; gapPx: number; columns: number };

/** `name` (less `.html`) in at most `maxLen` characters, cut in the middle so names that share a prefix still differ:
 *  the tail keeps whole trailing words (split on `-`, `_` or spaces) when they fit beside a readable head of at least
 *  TRUNCATE_MIN_HEAD characters, else the name's last characters; no separator or space touches the ellipsis.
 *  `checkout-flow-desktop.html`, 13 → `check…desktop`; `onboarding-welcome`, 11 → `onb…welcome`. A single word has no
 *  distinguishing tail and keeps its start (`pho…`). */
export function middleTruncateLabel(name: string, maxLen: number): string {
  const label = name.replace(/\.html$/i, '').trim();
  const max = Math.max(3, Math.floor(maxLen));
  if (label.length <= max) return label;
  const room = max - 1, parts = label.split(/([-_\s]+)/);
  const clean = (head: string) => head.replace(/[-_\s]+$/, '') || label.slice(0, 1);
  // No room for a readable head and a tail, or a single word: the name's start.
  if (parts.length < 3 || room - TRUNCATE_MIN_HEAD < 1) return `${clean(label.slice(0, room))}…`;
  // parts alternate word, separator, word…: whole words from the end while they fit, never the first (the head's).
  let tail = '';
  for (let i = parts.length - 1; i >= 2; i -= 2) {
    const next = parts[i] + (tail ? parts[i + 1] + tail : '');
    if (next.length > room - TRUNCATE_MIN_HEAD) break;
    tail = next;
  }
  const headLength = Math.min(room - Math.max(1, tail.length), Math.max(TRUNCATE_MIN_HEAD, Math.round(room * TRUNCATE_HEAD_SHARE)));
  // No whole word fits beside the head: the name's last characters fill the room the head leaves.
  if (!tail) tail = label.slice(label.length - (room - headLength)).replace(/^[-_\s]+/, '');
  return `${clean(label.slice(0, Math.max(TRUNCATE_MIN_HEAD, Math.min(headLength, room - tail.length))))}…${tail}`;
}

/** A docked board's name as its label shows it: the file name less `.html`, as the thread chips show it. */
export const dockedLabel = (name: string): string => name.replace(/\.html$/i, '');
/** Screen pixels kept clear between a docked name and the next board's name in its row. */
export const LABEL_GAP_PX = 8;

/** A board's height as a docked grid thumbnail: its first screen, clipped (design-canvas.css). */
export function dockedHeight(b: { width: number; height: number }): number {
  return Math.min(b.height, Math.max(HEIGHT, Math.round(b.width * (b.width < DOCKED_PHONE_WIDTH ? DOCKED_PHONE_RATIO : DOCKED_DESKTOP_RATIO))));
}

/** Short cells keep actions below the thumbnail so the name always keeps its resting width. */
function dockedActionsBelow(height: number): boolean {
  return height < SHORT_THUMBNAIL_PX;
}
export function dockedOccupiedHeight(height: number, zoom: number): number {
  return height + (dockedActionsBelow(height * zoom) ? (DOCKED_STRIP_HEIGHT + SHORT_THUMBNAIL_STRIP_GAP_PX) / zoom : 0);
}

/** The widest each item may be so `widths` fit `budget`, sharing it fairly (items narrower than their share keep their
 *  width); null when everything already fits. */
export function shareRow(widths: number[], budget: number): number | null {
  if (widths.reduce((sum, width) => sum + width, 0) <= budget) return null;
  const sorted = [...widths].sort((a, b) => a - b);
  let left = Math.max(0, budget);
  for (let i = 0; i < sorted.length; i++) {
    const share = left / (sorted.length - i);
    if (sorted[i] > share) return share;
    left -= sorted[i];
  }
  return null;
}

/* ---------- Repack of automatically placed boards ---------- */

/** A row of automatically placed boards may leave at most this much empty canvas (canvas pixels) above the next row. */
export const REPACK_SLACK = 400;
/** A placed board as the repack check sees it: its saved spot, width and content height (header excluded), whether
 *  PandaCode placed it (canvas.json `auto`) and whether its frame has been measured. */
export type PackedBoard = Placed & { auto: boolean; measured: boolean };
/** Whether the automatically placed boards need re-flowing: a row of them (boards sharing a top), all measured, either
 *  overlaps the nearest board below it (or comes within half the usual gap of it: that board's header would touch it)
 *  or leaves more than `REPACK_SLACK` above it. Rows with an unmeasured board wait, and the last row (nothing below)
 *  never asks. */
export function repackNeeded(boards: readonly PackedBoard[]): boolean {
  const rows = new Map<number, PackedBoard[]>();
  for (const b of boards) if (b.auto) rows.set(b.y, [...rows.get(b.y) ?? [], b]);
  for (const [top, row] of rows) {
    if (!row.every(b => b.measured)) continue;
    const left = Math.min(...row.map(b => b.x)), right = Math.max(...row.map(b => b.x + b.width));
    const bottom = top + Math.max(...row.map(b => b.height)) + HEADER_SPACE;
    const below = boards.filter(b => b.y > top && b.x < right && left < b.x + b.width).map(b => b.y);
    if (!below.length) continue;
    const next = Math.min(...below);
    if (next - bottom < GAP / 2 || next - bottom > REPACK_SLACK) return true;
  }
  return false;
}

/** Saved reading order: top to bottom, then left to right. */
export const byPlace = (a: Placed, b: Placed): number => a.y - b.y || a.x - b.x;

/** The docked grid's order: this thread's boards first, each set in its saved reading order. The thread strip's chips
 *  use the same order, so its first chips are the grid's first boards. */
export function threadFirstOrder<B extends Placed>(boards: readonly B[], mine: ReadonlySet<B>): B[] {
  return [...boards.filter(b => mine.has(b)).sort(byPlace), ...boards.filter(b => !mine.has(b)).sort(byPlace)];
}

/** `order` split into its groups: this thread's boards (`order`'s first `groupStart`), then the project's. One group
 *  when either is empty. */
function orderGroups<B>(order: B[], groupStart: number): B[][] {
  return groupStart > 0 && groupStart < order.length ? [order.slice(0, groupStart), order.slice(groupStart)] : [order];
}
/** Each group of `order` in rows of `columns`: the project's boards start on a row of their own, never sharing the last
 *  row of this thread's. */
function gridRows<B>(order: B[], columns: number, groupStart: number): B[][] {
  return orderGroups(order, groupStart).flatMap(group => Array.from({ length: Math.ceil(group.length / columns) }, (_, r) => group.slice(r * columns, (r + 1) * columns)));
}
/** `order` packed into rows of at most DOCKED_WRAP_MAX_COLUMNS no wider than `limit`, each group on rows of its own. */
function packRows<B extends Placed>(order: B[], limit: number, groupStart: number): B[][] {
  return orderGroups(order, groupStart).flatMap(group => group.reduce<B[][]>((packed, b) => {
    const last = packed.at(-1), width = last ? last.reduce((sum, item) => sum + item.width + GAP, 0) + b.width : Infinity;
    return last && last.length < DOCKED_WRAP_MAX_COLUMNS && width <= limit ? [...packed.slice(0, -1), [...last, b]] : [...packed, [b]];
  }, []));
}

const rowWidth = (row: Placed[]): number => row.reduce((sum, b) => sum + b.width, 0) + GAP * (row.length - 1);

/** A narrow thumbnail's cell keeps enough room for the quick actions, including when it has a right neighbor. */
function cellWidth(b: Placed, z: number, last: boolean): number {
  const gap = last ? 0 : GAP * z;
  return Math.max(b.width * z + gap, DOCKED_STRIP_WIDTH + (last ? 0 : DOCKED_STRIP_INSET_PX));
}

const rowWidthPx = (row: Placed[], z: number): number => row.reduce((sum, b, i) => sum + cellWidth(b, z, i === row.length - 1), 0);

const wrapAvailW = (vp: Viewport): number => Math.max(DOCKED_STRIP_WIDTH, vp.width - WRAP_SIDE_PAD * 2);

function widthZoom(rows: Placed[][], availW: number): number {
  const fits = (z: number) => rows.every(row => rowWidthPx(row, z) <= availW);
  let hi = Math.min(1, availW / Math.max(1, ...rows.map(rowWidth)));
  if (fits(hi)) return Math.max(FIT_MIN_ZOOM, hi);
  if (!fits(0)) return FIT_MIN_ZOOM;
  let lo = 0;
  for (let i = 0; i < 20; i++) {
    const mid = (lo + hi) / 2;
    if (fits(mid)) lo = mid; else hi = mid;
  }
  return Math.max(FIT_MIN_ZOOM, lo);
}

function rowHeightPx(row: Placed[], z: number): number {
  const safeZ = Math.max(FIT_MIN_ZOOM, z);
  return Math.max(...row.map(b =>
    dockedOccupiedHeight(Math.max(dockedHeight(b), MIN_ROW_HEIGHT_PX / safeZ), safeZ) * safeZ,
  ));
}

function heightZoom(rows: Placed[][], budget: number, maxZ: number): number {
  const safeMaxZ = Math.max(FIT_MIN_ZOOM, maxZ);
  if (safeMaxZ <= FIT_MIN_ZOOM) return FIT_MIN_ZOOM;
  const totalPx = (z: number) => rows.reduce((sum, row) => sum + rowHeightPx(row, z), 0);
  if (totalPx(safeMaxZ) <= budget) return safeMaxZ;
  // A short thumbnail's below-thumb action strip disappears discontinuously at z = SHORT_THUMBNAIL_PX / dockedHeight(b).
  // Between consecutive drop points totalPx(z) is continuous and non-decreasing, so search intervals from highest to lowest.
  const drops = [...new Set(
    rows.flat().map(b => SHORT_THUMBNAIL_PX / dockedHeight(b))
      .filter(z => z > FIT_MIN_ZOOM && z < safeMaxZ),
  )].sort((a, b) => a - b);
  const bounds = [FIT_MIN_ZOOM, ...drops, safeMaxZ];
  for (let k = bounds.length - 1; k >= 1; k--) {
    const lo = bounds[k - 1];
    const upper = k === bounds.length - 1 ? bounds[k] : bounds[k] * (1 - 1e-12);
    const evalLo = k > 1 ? Math.min(upper, lo * (1 + 1e-12)) : lo;
    if (totalPx(evalLo) > budget) continue;
    if (totalPx(upper) <= budget) return upper;
    let a = evalLo, b = upper;
    for (let i = 0; i < 24; i++) {
      const mid = (a + b) / 2;
      if (totalPx(mid) <= budget) a = mid; else b = mid;
    }
    return Math.max(FIT_MIN_ZOOM, a);
  }
  return FIT_MIN_ZOOM;
}

/** The zoom a row layout fits between the docked grid's margins, and the screen gap kept above each row after the first
 *  (the only gap between rows: it does not scale with the zoom). */
function wrapLayout<B extends Placed>(rows: B[][], vp: Viewport, divider: boolean): WrapLayout<B> {
  const availH = Math.max(48, vp.height - WRAP_TOP_PAD - WRAP_BOTTOM_PAD), availW = wrapAvailW(vp);
  // Every row keeps the full clearance (its name and a little air): a crowded pane shrinks the zoom, never the gap.
  const gapPx = rows.length <= 1 ? 0 : WRAP_ROW_CLEARANCE_PX;
  const budget = Math.max(1, availH - (rows.length - 1) * gapPx - (divider ? 2 * PROJECT_DIVIDER_PX : 0));
  const z = heightZoom(rows, budget, widthZoom(rows, availW));
  return { rows, z, gapPx, columns: Math.max(...rows.map(row => row.length)) };
}

/** A crowded grid whose fit would shrink boards to specks scrolls instead: the most columns whose width fit keeps the
 *  widest board at least DOCKED_LEGIBLE_PX wide (one column when none does), filling the pane's width, its first row
 *  under the top margin. Null when the fit is already legible. */
function legibleLayout<B extends Placed>(order: B[], grids: B[][][], fit: WrapLayout<B>, vp: Viewport): WrapLayout<B> | null {
  const widest = Math.max(...order.map(b => b.width));
  if (fit.z * widest >= DOCKED_LEGIBLE_PX) return null;
  const availW = wrapAvailW(vp);
  const layouts = grids.map(rows => ({ rows, z: widthZoom(rows, availW) }));
  const chosen = [...layouts].reverse().find(layout => layout.z * widest >= DOCKED_LEGIBLE_PX) ?? layouts[0];
  if (chosen.z <= fit.z) return null;
  return { rows: chosen.rows, z: chosen.z,
    gapPx: chosen.rows.length > 1 ? WRAP_ROW_CLEARANCE_PX : 0, columns: Math.max(...chosen.rows.map(row => row.length)) };
}

/** How much of the pane's width a layout's rows fill on average, 0 to 1. */
function rowFill<B extends Placed>(layout: { rows: B[][]; z: number }, availW: number): number {
  // The empty part of a phone's action slot does not make its thumbnail fill more of the pane.
  return layout.rows.reduce((sum, row) => sum + Math.min(1, rowWidth(row) * layout.z / availW), 0) / layout.rows.length;
}

/** A few boards whose fit is bound by height into a narrow column (thumbnails at 10% beside half a blank pane) fill the
 *  pane's width instead: a candidate that fills it while still fitting wins, else the candidate that fills it best at
 *  its width fit, which scrolls vertically behind the footer's scroll cue. Null when the fit already fills the pane. */
function filledLayout<B extends Placed>(order: B[], candidates: WrapLayout<B>[], fit: WrapLayout<B>, vp: Viewport): WrapLayout<B> | null {
  if (order.length < DOCKED_FILL_MIN_BOARDS || order.length > DOCKED_FILL_MAX_BOARDS || fit.z >= 1) return null;
  const availW = wrapAvailW(vp);
  if (rowFill(fit, availW) >= DOCKED_MIN_FILL) return null;
  const fitting = candidates.filter(layout => rowFill(layout, availW) >= DOCKED_MIN_FILL);
  if (fitting.length) return fitting.reduce((a, b) => (b.z > a.z + 1e-6 ? b : a));
  const widthFit = candidates.map(layout => ({ ...layout, z: widthZoom(layout.rows, availW) }));
  const chosen = widthFit.reduce((a, b) => (rowFill(b, availW) > rowFill(a, availW) + 1e-6 ? b : a));
  if (chosen.z <= fit.z) return null;
  return { ...chosen, gapPx: chosen.rows.length > 1 ? WRAP_ROW_CLEARANCE_PX : 0 };
}

/** The screen height a layout's rows take at its zoom, their gaps included. */
const layoutHeightPx = <B extends Placed>(layout: WrapLayout<B>): number =>
  layout.rows.reduce((sum, row) => sum + rowHeightPx(row, layout.z), 0) + (layout.rows.length - 1) * layout.gapPx;

/** A few boards whose multi-column layout (`fit`) leaves most of the pane's height empty take one column when its fit
 *  (whole, no scrolling) is the larger zoom. Null otherwise. */
function roomyLayout<B extends Placed>(order: B[], fit: WrapLayout<B>, vp: Viewport, groupStart: number, divider: boolean): WrapLayout<B> | null {
  if (order.length > DOCKED_ROOMY_MAX_BOARDS || fit.columns <= 1) return null;
  const availH = Math.max(48, vp.height - WRAP_TOP_PAD - WRAP_BOTTOM_PAD);
  if (layoutHeightPx(fit) >= availH * DOCKED_ROOMY_HEIGHT_FILL) return null;
  const column = wrapLayout(gridRows(order, 1, groupStart), vp, divider);
  return column.z > fit.z + 1e-6 ? column : null;
}

/** A pane narrower than DOCKED_NARROW_WIDTH: one column at its width fit (boards fill the pane; the grid scrolls). Null
 *  in a wider pane. */
function narrowLayout<B extends Placed>(order: B[], vp: Viewport, groupStart: number): WrapLayout<B> | null {
  if (vp.width >= DOCKED_NARROW_WIDTH) return null;
  const rows = gridRows(order, 1, groupStart);
  return { rows, z: widthZoom(rows, wrapAvailW(vp)), gapPx: rows.length > 1 ? WRAP_ROW_CLEARANCE_PX : 0, columns: 1 };
}

/** Docked in a narrow pane, boards wrap into a grid for display only: saved x/y and canvas.json never change, and
 *  Full View or a wide pane shows the saved layout again. Candidates are strict one-, two- and (from five boards)
 *  three-column grids, plus, for a few boards, each row width (one board, or each neighbouring pair) packing the boards
 *  in reading order so a phone board can share a row with a desktop one. The layout that fits the largest zoom wins,
 *  fewer columns on a tie. Row gaps leave screen room for each row's name; the gap shrinks with a crowded pane rather
 *  than collapsing the zoom, so every board stays readable and in view. `order` is `threadFirstOrder`; `groupStart`, the
 *  number of this thread's boards leading it: the project's boards after them start on a new row. */
export function wrappedPositions<B extends Placed>(order: B[], vp: Viewport, groupStart = 0): { positions: Map<B, Point>; zoom: number; projectStart?: B } {
  const projectStart = groupStart > 0 ? order[groupStart] : undefined;
  const grids = Array.from({ length: Math.min(order.length, order.length >= 5 ? WRAP_MAX_GRID_COLUMNS : DOCKED_WRAP_MAX_COLUMNS) }, (_, i) => i + 1)
    .map(columns => gridRows(order, columns, groupStart));
  const limits = order.length > WRAP_PACK_MAX_BOARDS ? []
    : [...new Set([Math.max(...order.map(b => b.width)), ...order.slice(1).map((b, i) => order[i].width + GAP + b.width)])].sort((a, b) => a - b);
  const candidates = [...grids, ...limits.map(limit => packRows(order, limit, groupStart))].map(rows => wrapLayout(rows, vp, !!projectStart))
    .sort((a, b) => a.columns - b.columns);
  const fitted = candidates.reduce((a, b) => (b.z > a.z + 1e-6 ? b : a));
  // For a small gallery, fill the pane before falling back to the crowded grid's minimum legible width.
  const chosen = filledLayout(order, candidates, fitted, vp) ?? legibleLayout(order, grids, fitted, vp) ?? fitted;
  // A few boards left small over mostly empty pane height take one larger column instead.
  // The narrowest panes always take one width-filling column (`narrowLayout`).
  const best = narrowLayout(order, vp, groupStart) ?? roomyLayout(order, chosen, vp, groupStart, !!projectStart) ?? chosen;
  const z = Math.max(FIT_MIN_ZOOM, best.z);
  const dividerRow = best.rows.findIndex(row => row[0] === projectStart);
  const rowHeights = best.rows.map(row => rowHeightPx(row, z));
  const gaps = restingGaps(rowHeights, best.gapPx, dividerRow);
  const positions = new Map<B, Point>();
  best.rows.reduce((top, row, r) => {
    row.reduce((left, b, i) => { positions.set(b, { x: left, y: top }); return left + cellWidth(b, z, i === row.length - 1) / z; }, 0);
    return top + (rowHeights[r] + (gaps[r] ?? 0)) / z;
  }, 0);
  return { positions, zoom: z, projectStart };
}

/** The screen gap above each row after the first: the row's name and its breathing room (`gapPx`), plus the project
 *  divider above the first project row. Nothing else: the row pitch is always the tallest thumbnail in a row plus its
 *  label row (R22), so rows never drift apart to dodge the viewport's bottom edge (the scroll snaps to a row's name). */
function restingGaps(rowHeights: number[], gapPx: number, dividerRow: number): number[] {
  return rowHeights.slice(1).map((_, i) => gapPx + (i + 1 === dividerRow ? PROJECT_DIVIDER_PX : 0));
}

/** Screen pixels of air kept above a row's name when the docked grid scrolls to that row, as above the first row at
 *  rest: under the row gap's breathing room, so the row above stays out of view. */
export const ROW_SNAP_TOP_PX = WRAP_NAME_INSET_PX;
/** The docked grid's scroll end settles on a row's name line rather than leave a sliver of a row, or a name touching
 *  the edge, under the top: it stops up to ROW_SNAP_BACK_PX short (the last row keeps at least WRAP_BOTTOM_PAD less that
 *  of air above the footer) to show a name just cut off, else goes on, adding at most ROW_SNAP_END_PX of blank canvas
 *  under its last row, to the next row's name. */
const ROW_SNAP_BACK_PX = 10, ROW_SNAP_END_PX = 96;
/** A board name's height above its thumbnail (screen pixels) when the header has not been measured. */
export const WRAP_HEAD_PX = WRAP_LABEL_PX - 2;
type Spot = Box & { projectStart?: boolean };

/** The camera y that puts each docked row's name ROW_SNAP_TOP_PX under the viewport top, top row first. `head`: the
 *  rendered height of a board's name bar above its thumbnail, in screen pixels. */
function rowSnaps(spots: Spot[], z: number, head: number): number[] {
  const tops = [...new Set(spots.map(s => s.y))].sort((a, b) => a - b);
  const project = spots.find(s => s.projectStart), lead = wrapLead(spots);
  return tops.map((top, i) => ROW_SNAP_TOP_PX + head - top * z + (top === project?.y ? PROJECT_DIVIDER_PX : 0) + (i === 0 ? lead : 0));
}

/** The scroll end `end` moved onto a row's name line (`snaps`, see ROW_SNAP_BACK_PX), never above `maxY`. */
function snapEnd(end: number, maxY: number, snaps: number[]): number {
  // The row whose name sits just above the snap line: stop a little short so all of it shows.
  const back = Math.min(Infinity, ...snaps.filter(y => y > end + .5 && y - end <= ROW_SNAP_BACK_PX));
  if (Number.isFinite(back)) return Math.min(maxY, back);
  // The nearest name at or below the line: a short way on, that row leads the pane.
  const next = Math.max(-Infinity, ...snaps.filter(y => y <= end + .5));
  return end - next <= ROW_SNAP_END_PX ? Math.min(end, next) : end;
}

/** The docked grid's vertical range at zoom `z`: `maxY` shows its first row's name under the top margin, `minY` its last
 *  row clear of the tool dock, carried on a little when that would leave a sliver of a row under the top edge so a row's
 *  name rests there instead; `x` centres it while it fits the pane's width (null when it is wider). */
export function wrapRange(spots: Spot[], z: number, vp: Viewport, head = WRAP_HEAD_PX): WrapRange | null {
  if (!spots.length) return null;
  const left = Math.min(...spots.map(s => s.x)), right = Math.max(...spots.map(s => s.x + s.width));
  const top = Math.min(...spots.map(s => s.y)), bottom = Math.max(...spots.map(s => s.y + s.height));
  const width = (right - left) * z;
  const maxY = WRAP_TOP_PAD + wrapLead(spots) - top * z, end = Math.min(maxY, vp.height - WRAP_BOTTOM_PAD - bottom * z);
  const minY = end < maxY ? snapEnd(end, maxY, rowSnaps(spots, z, head)) : end;
  return { maxY, minY, left, right, x: width <= vp.width - WRAP_SIDE_PAD * 2 ? (vp.width - width) / 2 - left * z : null };
}

/** One step of the docked grid's More cue from camera `y`: about `step` screen pixels down, ending with a row's name
 *  ROW_SNAP_TOP_PX under the top edge (the furthest such row within the step, else the next one), never past the end. */
export function dockedStepY(y: number, step: number, spots: Spot[], z: number, vp: Viewport, head = WRAP_HEAD_PX): number {
  const range = wrapRange(spots, z, vp, head);
  if (!range) return y;
  const ahead = rowSnaps(spots, z, head).filter(snap => snap < y - 1);
  const within = ahead.filter(snap => snap >= y - step - .5);
  // A row taller than the step: its name is out of reach, so the plain step shows more of it.
  const target = within.length ? Math.min(...within) : y - step;
  const project = spots.find(s => s.projectStart);
  if (project) {
    const divider = ROW_SNAP_TOP_PX + head + PROJECT_DIVIDER_PX - project.y * z;
    if (divider < y - 1 && divider >= target) return Math.max(range.minY, divider);
  }
  return Math.min(range.maxY, Math.max(range.minY, target));
}

/** The camera ys the docked grid rests at: each row's name line (`rowSnaps`), the first row's top margin and the scroll
 *  end, all within its range. */
function restingYs(range: WrapRange, spots: Spot[], z: number, head: number): number[] {
  // The first row already has a stop at maxY. Its measured name can differ by a few pixels from the default inset.
  return [range.maxY, range.minY, ...rowSnaps(spots, z, head).slice(1)].map(y => Math.min(range.maxY, Math.max(range.minY, y)));
}
const nearest = (values: number[], y: number): number => values.reduce((a, b) => (Math.abs(b - y) < Math.abs(a - y) ? b : a));

/** The docked grid's rest nearest camera `y`: a row's name line, never a row cut to a nameless sliver under the top
 *  edge (Full View hands the docked grid back here). Null off the grid. */
export const ROW_ADVANCE_PX = 8;
export function restingRowY(y: number, spots: Spot[], z: number, vp: Viewport, head = WRAP_HEAD_PX, startY?: number, intent?: number): number | null {
  const range = wrapRange(spots, z, vp, head);
  if (!range) return null;
  const rests = restingYs(range, spots, z, head);
  if (startY === undefined) return nearest(rests, y);
  const delta = intent ?? y - startY;
  if (Math.abs(delta) < ROW_ADVANCE_PX) return nearest(rests, startY);
  // One intentional gesture reaches at least the next row. Longer gestures land on the closest row in their direction.
  const direction = Math.sign(delta), ahead = rests.filter(stop => (stop - startY) * direction > .5);
  return nearest(ahead.length ? ahead : rests, y);
}

/** Keyboard focus reveals the board, its name and the divider on the first project row. */
export function revealRowY(y: number, target: Spot, spots: Spot[], z: number, vp: Viewport, head = WRAP_HEAD_PX): number | null {
  const range = wrapRange(spots, z, vp, head);
  if (!range) return null;
  const firstTop = Math.min(...spots.map(s => s.y));
  const above = head + (spots.some(s => s.projectStart && s.y === target.y) ? PROJECT_DIVIDER_PX : 0) + (target.y === firstTop ? wrapLead(spots) : 0);
  const whole = (cy: number) => cy + target.y * z - above >= -.5 && cy + (target.y + target.height) * z <= vp.height - WRAP_BOTTOM_PAD + .5;
  if (whole(y)) return null;
  const rests = restingYs(range, spots, z, head), fitting = rests.filter(whole);
  const own = Math.min(range.maxY, Math.max(range.minY, ROW_SNAP_TOP_PX + above - target.y * z));
  return fitting.length ? nearest(fitting, y) : own;
}

/** The docked grid's camera kept on its boards: vertically from the first row's name under the top margin to the
 *  last row clear of the tool dock, horizontally centred while the grid fits the pane's width (else within its edges). */
export function clampToRange(next: View, range: WrapRange | null, vp: Viewport): View {
  if (!range) return next;
  const { z } = next;
  const x = range.x ?? Math.min(WRAP_SIDE_PAD - range.left * z, Math.max(vp.width - WRAP_SIDE_PAD - range.right * z, next.x));
  return { x, y: Math.min(range.maxY, Math.max(range.minY, next.y)), z };
}

/** How far down the docked grid is scrolled, 0 (first row) to 1 (last row). */
export function scrollRatio(range: WrapRange | null, y: number): number {
  if (!range || range.maxY - range.minY < 1) return 0;
  return Math.min(1, Math.max(0, (range.maxY - y) / (range.maxY - range.minY)));
}

/** The camera that fits every spot: the docked grid at exactly its layout's zoom (`wrapZoom`), its first row's name
 *  just under the top margin; the canvas below its header room and above the tool dock, centred vertically in that
 *  room when the content is shorter than it. */
export function fitView(spots: (Box & { projectStart?: boolean })[], vp: Viewport, wrapZoom: number | null): View {
  const left = Math.min(...spots.map(b => b.x)), top = Math.min(...spots.map(b => b.y));
  const width = Math.max(...spots.map(b => b.x + b.width)) - left, height = Math.max(...spots.map(b => b.y + b.height)) - top;
  if (wrapZoom !== null) return { x: (vp.width - width * wrapZoom) / 2 - left * wrapZoom, y: WRAP_TOP_PAD + wrapLead(spots) - top * wrapZoom, z: wrapZoom };
  const { topClear, bottomClear } = fullStageClearances(vp.height, vp.stacked, vp.floored);
  const z = Math.max(FIT_MIN_ZOOM, Math.min(1, (vp.width - 48) / width, (vp.height - topClear - bottomClear) / height));
  const spare = Math.max(0, vp.height - topClear - bottomClear - height * z);
  return { x: (vp.width - width * z) / 2 - left * z, y: topClear + spare / 2 - top * z, z };
}

/** Full View's top and bottom stage clearances for a stage: short stages (< 280px) and the stacked layout hide the
 *  stage caption and sit the floating tool dock 6px off the floor, so only the dock is reserved below the board; a short
 *  stage also tightens the top so tall boards scroll cleanly to the dock. */
export function fullStageClearances(vpHeight: number, stacked = false, floored = false): { shortStage: boolean; topClear: number; bottomClear: number } {
  const shortStage = vpHeight < FULL_SHORT_STAGE_HEIGHT;
  return {
    shortStage,
    topClear: shortStage ? Math.min(HEADER_SPACE, Math.max(64, Math.floor(vpHeight * .32))) : HEADER_SPACE,
    bottomClear: floored ? FULL_FLOOR_BOTTOM_CLEAR : shortStage || stacked ? FULL_SHORT_BOTTOM_CLEAR : FULL_BOTTOM_CLEAR,
  };
}

/** Full View's camera on one board (or a box inside it). A whole board frames at its legible width fit
 *  (FULL_PHONE_WIDTH): centred when all of it fits above the tool dock, else with its top under the header, its first
 *  screen read at once and a wheel or pan scrolling down the rest. Only a one-screen board (phone, or a desktop page a
 *  little taller than the room) shrinks a little to show all of it; in the short stacked stage a one-screen board
 *  frames whole above the dock only while it keeps FULL_STACKED_PHONE_MIN_RATIO (phone) or FULL_STACKED_MIN_RATIO (desktop) of its width fit. A whole board keeps a side margin narrower than the scaled gap to its
 *  neighbours, so none peeks in as a sliver. */
export function frameView(b: { width: number; height: number }, at: Point, box: Box | undefined, current: View, vp: Viewport): View {
  const target = box ?? { x: 0, y: 0, width: b.width, height: b.height };
  const sidePad = Math.min(28, Math.max(12, Math.floor(vp.width * .045)));
  const { shortStage, topClear, bottomClear } = fullStageClearances(vp.height, vp.stacked, vp.floored);
  const availH = Math.max(0, vp.height - topClear - bottomClear);
  const widthZ = Math.max(MIN_ZOOM, Math.min(.85, (vp.width - sidePad * 2) / b.width));
  const wholeZ = availH / b.height;
  // The stacked stage is short: a one-screen board shows whole there only while it keeps a readable share of its width
  // fit (FULL_STACKED_PHONE_MIN_RATIO for a phone, FULL_STACKED_MIN_RATIO for a desktop board); else it scrolls.
  const phone = b.width < FULL_PHONE_WIDTH, oneScreen = b.height <= (phone ? FULL_PHONE_SCREEN : FULL_DESKTOP_SCREEN);
  const minRatio = phone ? (vp.stacked ? FULL_STACKED_PHONE_MIN_RATIO : FULL_WHOLE_MIN_RATIO) : vp.stacked ? FULL_STACKED_MIN_RATIO : FULL_DESKTOP_MIN_RATIO;
  const shrinks = availH > 0 && oneScreen && wholeZ >= widthZ * minRatio;
  const tall = !shrinks && b.height * widthZ > availH;
  const z = box ? Math.max(current.z, Math.min(1, (vp.width - 80) / Math.max(target.width, 1))) : tall ? widthZ : Math.max(MIN_ZOOM, Math.min(widthZ, wholeZ));
  // The board itself is centred: its header row and quick actions are kept inside the viewport by placeHeaders.
  const renderedWidth = (box ? target.width : b.width) * z;
  const centerTop = shortStage || vp.stacked ? topClear + availH / 2 : vp.height / 2;
  const y = box ? Math.max(topClear - at.y * z, centerTop - (at.y + target.y + target.height / 2) * z)
    : tall ? topClear - at.y * z : Math.max(topClear - at.y * z, topClear + (availH - b.height * z) / 2 - at.y * z);
  return { x: vp.width / 2 - (at.x + target.x) * z - renderedWidth / 2, y, z };
}

/** `view` zoomed by `factor` about the screen point (px, py). A fit below MIN_ZOOM never makes zooming out jump in. */
export function zoomView(view: View, factor: number, px: number, py: number): View {
  const z = Math.min(MAX_ZOOM, Math.max(Math.min(MIN_ZOOM, view.z), view.z * factor));
  return { x: px - (px - view.x) * z / view.z, y: py - (py - view.y) * z / view.z, z };
}

let labelMeasure: CanvasRenderingContext2D | null | undefined;
/** The longest `middleTruncateLabel` length of `name` that fits `avail` pixels in `font`: its whole length when it fits,
 *  never under three characters. */
export function fittedLength(name: string, avail: number, font: string): number {
  const stemLength = name.replace(/\.html$/i, '').trim().length;
  labelMeasure ??= document.createElement('canvas').getContext('2d');
  const ctx = labelMeasure;
  if (!ctx) return name.length;
  ctx.font = font;
  const fits = (value: string) => ctx.measureText(value).width <= avail;
  if (fits(name)) return name.length;
  let lo = 3, hi = stemLength, best = 3;
  while (lo <= hi) {
    const mid = (lo + hi) >> 1;
    if (fits(middleTruncateLabel(name, mid))) { best = mid; lo = mid + 1; } else hi = mid - 1;
  }
  return best;
}
/** The longest form of `name` that fits `avail` pixels in `font`: whole, then middle-truncated down to three characters. */
export function fittedLabel(name: string, avail: number, font: string): string {
  const length = fittedLength(name, avail, font);
  return length >= name.length ? name : middleTruncateLabel(name, length);
}

/* ---------- the docked thread strip ---------- */

/** The trailing arrow shows that clicking a chip opens its board in Full View. */
const CHIP_OPEN_GLYPH = '<svg class="icon design-thread-chip-open" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M7 17 17 7M9 7h8v8"/></svg>';
function threadStripHtml(ordered: readonly { name: string }[], activeName: string | undefined, expanded: boolean): string {
  const chips = ordered.map(b => `<button type="button" class="design-thread-chip" data-design="full-view-board" data-board="${escape(b.name)}" aria-label="Open full view: ${escape(b.name)}" title="Open ${escape(b.name)} in Full View" aria-current="${activeName === b.name}">${icon('sketch')}<span class="design-thread-chip-name">${escape(middleTruncateLabel(b.name, THREAD_CHIP_MAX_CHARS))}</span>${CHIP_OPEN_GLYPH}</button>`).join('');
  return `<span class="design-thread-strip-label" aria-hidden="true" title="Boards created in this thread">This thread <span>${ordered.length}</span></span>${chips}<button type="button" class="design-thread-more" data-design="thread-strip-more" aria-expanded="${expanded}"></button>`;
}

/** Preserve focus on a chip or the toggle when an artboard or its selection changes. */
export function renderThreadStrip(strip: HTMLElement, ordered: readonly { name: string }[], activeName: string | undefined, expanded: boolean): void {
  const current = document.activeElement as HTMLElement | null;
  const focused = current && strip.contains(current) ? (current.dataset.design === 'thread-strip-more' ? '' : current.dataset.board) : undefined;
  strip.hidden = !ordered.length;
  strip.setAttribute('aria-label', `This thread, ${ordered.length} board${ordered.length === 1 ? '' : 's'}`);
  strip.dataset.expanded = String(expanded);
  strip.innerHTML = ordered.length ? threadStripHtml(ordered, activeName, expanded) : '';
  fitThreadStrip(strip);
  const target = focused === '' ? '[data-design="thread-strip-more"]' : focused ? `[data-board="${CSS.escape(focused)}"]` : null;
  if (target) {
    const next = strip.querySelector<HTMLElement>(`${target}:not([hidden])`) ?? strip.querySelector<HTMLElement>('button:not([hidden])');
    next?.focus({ preventScroll: true });
  }
}

/** Fit the maximum number of whole chips on one collapsed row, with the count of any hidden chips. */
export function fitThreadStrip(strip: HTMLElement): void {
  const chips = [...strip.querySelectorAll<HTMLElement>('.design-thread-chip')], more = strip.querySelector<HTMLButtonElement>('.design-thread-more');
  if (strip.hidden || !chips.length || !strip.clientWidth || !more) return;
  const expanded = strip.dataset.expanded === 'true', style = getComputedStyle(strip), gap = parseFloat(style.columnGap) || 0;
  const room = strip.clientWidth - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight) - 1;
  const width = (el: Element) => el.getBoundingClientRect().width;
  const labelWidth = width(strip.querySelector('.design-thread-strip-label')!);
  const focused = strip.contains(document.activeElement) ? document.activeElement as HTMLElement : null;
  more.hidden = false;
  for (const chip of chips) {
    chip.hidden = false;
    setChipLength(chip, expanded ? THREAD_CHIP_MAX_CHARS : THREAD_CHIP_MIN_CHARS);
  }
  if (expanded) {
    more.textContent = 'Show less';
    more.title = 'Show fewer of this thread’s boards';
    for (const chip of chips) shortenChip(chip, room);
    return;
  }
  const minimums = chips.map(width);
  let count = 0, used = labelWidth;
  for (const [i, minimum] of minimums.entries()) {
    used += minimum + gap;
    if (used > room) break;
    const hidden = chips.length - i - 1;
    more.textContent = `+${hidden} more`;
    if (used + (hidden ? width(more) + gap : 0) <= room) count = i + 1;
  }
  const hidden = chips.length - count;
  more.hidden = !hidden;
  more.textContent = `+${hidden} more`;
  more.title = `Show ${hidden} more of this thread’s boards`;
  const shown = chips.slice(0, count), shownMinimums = minimums.slice(0, count);
  for (const [i, chip] of chips.entries()) {
    chip.hidden = i >= count;
    if (!chip.hidden) setChipLength(chip, THREAD_CHIP_MAX_CHARS);
  }
  const budget = room - labelWidth - gap * count - (hidden ? width(more) + gap : 0);
  const extra = budget - shownMinimums.reduce((total, min) => total + min, 0);
  const cap = shareRow(shown.map((chip, i) => width(chip) - shownMinimums[i]), extra);
  if (cap !== null) for (const [i, chip] of shown.entries()) shortenChip(chip, shownMinimums[i] + cap);
  if (focused?.hidden) (more.hidden ? shown[0] : more)?.focus({ preventScroll: true });
}

/** The longest middle-truncated name (never under THREAD_CHIP_MIN_CHARS) that keeps `chip` within `cap` pixels. */
function shortenChip(chip: HTMLElement, cap: number): void {
  if (chip.getBoundingClientRect().width <= cap) return;
  let lo = THREAD_CHIP_MIN_CHARS, hi = THREAD_CHIP_MAX_CHARS - 1, best = THREAD_CHIP_MIN_CHARS;
  while (lo <= hi) {
    const mid = (lo + hi) >> 1;
    setChipLength(chip, mid);
    if (chip.getBoundingClientRect().width <= cap) { best = mid; lo = mid + 1; } else hi = mid - 1;
  }
  setChipLength(chip, best);
}

function setChipLength(chip: HTMLElement, length: number): void {
  const name = chip.querySelector<HTMLElement>('.design-thread-chip-name'), text = middleTruncateLabel(chip.dataset.board ?? '', length);
  chip.dataset.fitLength = String(length);
  if (name && name.textContent !== text) name.textContent = text;
}
/** A chip's name shown at `length` without changing the length its row fitted (`data-fit-length`): the docked grid's
 *  label for the same board may be shorter, and both then read the same (`createHeaderPlacer`). */
function showChipLength(chip: HTMLElement, length: number): void {
  const name = chip.querySelector<HTMLElement>('.design-thread-chip-name'), text = middleTruncateLabel(chip.dataset.board ?? '', length);
  if (name && name.textContent !== text) name.textContent = text;
}

/* ---------- board headers and the docked footer ---------- */

/** A board as its header needs it. */
type HeaderBoard = { name: string; width: number; height: number; el: HTMLElement };
/** The docked viewport, shown thumbnail height and thread strip. */
export type DockedHeaderContext<B> = { paneHeight: number; shown: (b: B) => number; strip?: HTMLElement | null };

/** Screen pixels a name bar keeps clear of the board above it before it hides (`data-crowded`). */
const LABEL_CLEAR_PX = 4;
/** A board name bar's rendered height (screen pixels: the bar is scaled by 1 / zoom); WRAP_HEAD_PX before one shows. */
function firstHeaderHeight(boards: readonly HeaderBoard[]): number {
  for (const b of boards) {
    const height = b.el.querySelector<HTMLElement>('.design-board-name')?.offsetHeight ?? 0;
    if (height > 0) return height;
  }
  return WRAP_HEAD_PX;
}

/** Fits board titles and keeps each quick-action strip in its viewport and docked cell. */
export function createHeaderPlacer<B extends HeaderBoard>() {
  let stripWidth = 0, stripProbeWidth = -1;
  /** Each board's docked label length as last fitted, keyed by its room and font. */
  const labelFits = new WeakMap<B, { key: string; length: number }>();
  /** No strip shows (the docked grid hides them at rest): measure one once per pane width, so a strip that appears on
   *  hover is already shifted inside the viewport. */
  function probeStripWidth(boards: readonly B[], paneWidth: number): number {
    const probe = boards[0]?.el.querySelector<HTMLElement>('.design-board-actions');
    if (!probe || stripProbeWidth === paneWidth) return stripWidth;
    stripProbeWidth = paneWidth;
    probe.style.display = 'flex';
    const width = probe.offsetWidth;
    probe.style.removeProperty('display');
    return width || stripWidth;
  }
  /** One rule for every canvas label, docked or not: the name drops `.html` (`dockedLabel`, as the thread chips do), and
   *  one too long for its room is cut in the middle (`middleTruncateLabel`), so `checkout-flow-desktop` and
   *  `checkout-flow-mobile` still differ; the title and the screen-reader text keep the full file name. Each label fits
   *  its own row's room (never capped by a thread chip's shorter fit), so two long names differing only at the end
   *  still read apart. */
  function fitLabel(b: B, header: HTMLElement, room: number, docked: boolean, font: { value: string }): number | undefined {
    const text = header.querySelector<HTMLElement>('.design-board-title-text');
    if (!text) return undefined;
    let shown = dockedLabel(b.name), fitted: number | undefined;
    if (room >= 24) {
      const score = header.querySelector<HTMLElement>('.design-board-score'), dot = header.querySelector<HTMLElement>('.design-board-thread-dot');
      const extra = (score?.offsetWidth ? score.offsetWidth + 6 : 0) + (dot?.offsetWidth ? dot.offsetWidth + 6 : 0);
      const avail = Math.floor(room - extra - 2);
      if (!font.value) { const style = getComputedStyle(text); font.value = `${style.fontStyle} ${style.fontWeight} ${style.fontSize} ${style.fontFamily}`; }
      const key = `${docked ? 1 : 0}|${shown}|${avail}|${font.value}`, cached = labelFits.get(b);
      fitted = cached?.key === key ? cached.length : fittedLength(shown, avail, font.value);
      if (cached?.key !== key) labelFits.set(b, { key, length: fitted });
      if (fitted < shown.length) shown = middleTruncateLabel(shown, fitted);
    }
    if (text.textContent !== shown) text.textContent = shown;
    return docked ? fitted : undefined;
  }
  function placeStrip(header: HTMLElement, left: number, right: number, paneWidth: number, bounds?: {
    top: number; bottom: number; next: number; above: number; below: number; paneHeight: number; titlePad: number; short: boolean;
  }): void {
    const width = bounds ? DOCKED_STRIP_WIDTH : Math.min(stripWidth, paneWidth - 16);
    if (!bounds) {
      delete header.dataset.stripPos;
      delete header.dataset.stripClipped;
      delete header.dataset.stripCompact;
      delete header.dataset.stripReach;
      const target = left + width > paneWidth - 8 && right - width >= 8 ? right - width : left;
      header.style.setProperty('--strip-shift', `${Math.max(8, Math.min(target, paneWidth - width - 8)) - left}px`);
      return;
    }
    const belowThumb = dockedActionsBelow(bounds.bottom - bounds.top);
    const minX = Math.max(8, left);
    const maxXFor = (w: number) => Math.min(paneWidth - 8, bounds.next - DOCKED_STRIP_INSET_PX) - w;
    const xFor = (w: number) => Math.max(minX, Math.min(right - w - DOCKED_STRIP_INSET_PX, maxXFor(w)));
    const maxX = maxXFor(width);
    const slotFor = (below: boolean) => {
      const top = below ? bounds.bottom + SHORT_THUMBNAIL_STRIP_GAP_PX : bounds.top - bounds.titlePad;
      const bottom = below ? bounds.below : bounds.bottom;
      return {
        minY: Math.max(1, bounds.above, top),
        maxY: Math.min(bounds.paneHeight - 1, bottom, bounds.below) - DOCKED_STRIP_HEIGHT,
      };
    };
    const x = xFor(width);
    // A short thumbnail keeps its strip in the room reserved below it (its name keeps its resting width). Otherwise the
    // strip's first choice is its board's label row, right-aligned in the cell, so the thumbnail stays whole: the name
    // gives way to it on hover (`--label-hover-room`) but keeps a readable width, and the row above stays clear. A cell
    // too narrow for the whole strip there (a 286px pane's two columns) keeps its two main actions in the label row
    // rather than covering the top of its own thumbnail.
    const below = slotFor(true);
    const headerY = bounds.top - DOCKED_STRIP_HEIGHT;
    const headerFits = !(belowThumb && below.maxY + .01 >= below.minY) && headerY >= Math.max(1, bounds.above) && bounds.top <= bounds.paneHeight - 1;
    // A narrow board's strip may reach into its cell's empty room on the right, never past its neighbour; reaching past
    // the board (`data-strip-reach`), a bridge back over its label row keeps the hover on the way (design-canvas.css).
    const headerX = (w: number) => Math.max(minX, Math.min(Math.max(xFor(w), left + LABEL_GAP_PX + HEADER_STRIP_MIN_LABEL_PX), maxXFor(w)));
    for (const [w, compact] of [[width, false], [DOCKED_STRIP_COMPACT_WIDTH, true]] as const) {
      const at = headerX(w), labelRoom = at - left - LABEL_GAP_PX;
      if (!headerFits || maxXFor(w) + .01 < minX || labelRoom + .01 < HEADER_STRIP_MIN_LABEL_PX) continue;
      header.dataset.stripPos = 'header';
      header.toggleAttribute('data-strip-compact', compact);
      header.toggleAttribute('data-strip-reach', at > right - STRIP_BOARD_OVERLAP_PX);
      header.removeAttribute('data-strip-clipped');
      header.style.setProperty('--strip-shift', `${at - left}px`);
      header.style.setProperty('--strip-top', `${-DOCKED_STRIP_HEIGHT}px`);
      header.style.setProperty('--label-hover-room', `${labelRoom.toFixed(1)}px`);
      return;
    }
    header.removeAttribute('data-strip-compact');
    header.removeAttribute('data-strip-reach');
    let useBelow = belowThumb;
    let { minY, maxY } = slotFor(useBelow);
    if (useBelow && maxY + .01 < minY) {
      const inside = slotFor(false);
      if (inside.maxY + .01 >= inside.minY) {
        useBelow = false;
        ({ minY, maxY } = inside);
      }
    }
    header.dataset.stripPos = useBelow ? 'below' : 'inside';
    // If manual panning or zooming clips the entire slot, wait until all actions fit.
    header.toggleAttribute('data-strip-clipped', maxX + .01 < minX || maxY + .01 < minY);
    const y = Math.max(minY, Math.min(bounds.top + DOCKED_STRIP_INSET_PX, maxY));
    header.style.setProperty('--strip-shift', `${x - left}px`);
    header.style.setProperty('--strip-top', `${y - bounds.top}px`);
    header.style.removeProperty('--label-hover-room');
  }
  /** `docked`: the docked grid's context (absent elsewhere). `paneHeight`: the viewport's height, so a board wholly off
   *  screen (after an undo or a pan) never leaves its strip clamped into view (`data-strip-offscreen`). */
  return function place(boards: readonly B[], at: (b: B) => Point, view: View, paneWidth: number, docked?: DockedHeaderContext<B>, paneHeight = docked?.paneHeight ?? Infinity): void {
    if (!docked) stripWidth = boards.map(b => b.el.querySelector<HTMLElement>('.design-board-actions')!.offsetWidth).find(w => w > 0) ?? probeStripWidth(boards, paneWidth);
    const font = { value: '' };
    const chips = docked?.strip && !docked.strip.hidden ? [...docked.strip.querySelectorAll<HTMLElement>('.design-thread-chip:not([hidden])')] : [];
    const chipLengths = new Map(chips.map(chip => [chip.dataset.board ?? '', Number(chip.dataset.fitLength) || THREAD_CHIP_MAX_CHARS]));
    // The name bar shares a bottom padding across all boards.
    const firstHeader = docked && boards[0]?.el.querySelector<HTMLElement>('.design-board-name');
    const titlePad = firstHeader ? parseFloat(getComputedStyle(firstHeader).paddingBottom) || 0 : 0;
    const spots = docked ? boards.map(b => ({ ...at(b), bottom: at(b).y + docked.shown(b) })) : [];
    // Off the docked grid, rows keep a fixed canvas gap: zoomed far out (Fit over many rows) it is narrower on screen
    // than a name bar, so a name that would touch the board above hides (the rail and the board's tooltip keep it).
    const headHeight = docked ? 0 : firstHeaderHeight(boards);
    const boxes = docked ? [] : boards.map(b => { const p = at(b); return { b, x: p.x, y: p.y, right: p.x + b.width, bottom: p.y + b.height }; });
    for (const b of boards) {
      const spot = at(b), header = b.el.querySelector<HTMLElement>('.design-board-name')!;
      const left = view.x + spot.x * view.z, right = left + b.width * view.z;
      // The label is capped at the board's real on-screen width, or docked at the room before its right-hand
      // neighbour, with room between their names. Hide it only when its own room is too narrow to read.
      let next = Infinity, above = -Infinity, below = Infinity;
      for (const other of spots) {
        if (other.y < spot.y) above = Math.max(above, view.y + other.bottom * view.z);
        else if (other.y > spot.y) below = Math.min(below, view.y + other.y * view.z - WRAP_LABEL_PX);
        else if (other.x > spot.x) next = Math.min(next, view.x + other.x * view.z);
      }
      const screen = b.width * view.z;
      const room = docked ? Math.max(screen, Math.min(paneWidth, next) - left - LABEL_GAP_PX) : screen;
      header.style.setProperty('--board-screen', `${Math.max(0, screen).toFixed(1)}px`);
      header.style.setProperty('--label-room', `${Math.max(0, room).toFixed(1)}px`);
      header.toggleAttribute('data-compact', screen < 170);
      // Every docked name has one font size and baseline; only a true sliver of room hides it.
      header.toggleAttribute('data-tiny', room < 24);
      fitLabel(b, header, room, !!docked, font);
      const top = view.y + spot.y * view.z;
      const height = docked ? docked.shown(b) * view.z : 0;
      const short = !!docked && height < SHORT_THUMBNAIL_PX;
      if (short) b.el.dataset.shortThumb = 'true'; else delete b.el.dataset.shortThumb;
      placeStrip(header, left, right, paneWidth, docked ? { top, bottom: top + height, next, above, below, paneHeight: docked.paneHeight, titlePad, short } : undefined);
      const shownBottom = top + (docked ? height : b.height * view.z);
      header.toggleAttribute('data-strip-offscreen', right <= 0 || left >= paneWidth || shownBottom <= 0 || top >= paneHeight);
      if (!docked) {
        let clear = Infinity;
        for (const other of boxes) {
          if (other.b === b || other.y >= spot.y || other.right <= spot.x || spot.x + b.width <= other.x) continue;
          clear = Math.min(clear, (spot.y - other.bottom) * view.z);
        }
        header.toggleAttribute('data-crowded', clear < headHeight + LABEL_CLEAR_PX);
      } else header.removeAttribute('data-crowded');
    }
    // Each chip shows its own fit (an earlier pass may have shortened it to its board's label).
    for (const chip of chips) showChipLength(chip, chipLengths.get(chip.dataset.board ?? '') ?? THREAD_CHIP_MAX_CHARS);
  };
}

/** The docked More cue's labels, longest first (design-canvas.css `data-size`). */
const DOCKED_MORE_SIZES = ['full', 'short', 'icon'] as const;
/** The docked grid's footer: the tool dock and, while rows sit below the pane, the More boards cue. A grid that never
 *  overflows has no cue at all (`data-can-scroll="false"`: the dock is dead centre); one that does starts the dock at
 *  the footer's left padding and keeps the cue's slot on the right while it is hidden (design-canvas.css), so the dock
 *  never moves sideways as it comes and goes and the cue has room for a label. The cue takes the longest label
 *  (`More boards`, `More`, its arrow alone) that fits beside the dock, measured once per footer and dock width. */
export function createDockedFooter(footer: HTMLElement, dock: HTMLElement, more: HTMLButtonElement, canvas: HTMLElement) {
  let fitKey = '';
  function fitCue(): void {
    const key = `${footer.clientWidth}|${dock.offsetWidth}`;
    if (key === fitKey || !footer.clientWidth) return;
    fitKey = key;
    const style = getComputedStyle(footer), gap = parseFloat(style.columnGap) || 0, margin = parseFloat(getComputedStyle(more).marginRight) || 0;
    const side = footer.clientWidth - (parseFloat(style.paddingLeft) || 0) - (parseFloat(style.paddingRight) || 0) - dock.offsetWidth - gap;
    for (const size of DOCKED_MORE_SIZES) {
      more.dataset.size = size;
      if (more.offsetWidth + margin <= side) return;
    }
  }
  more.tabIndex = -1; more.setAttribute('aria-hidden', 'true');
  /** `range`: the docked grid's vertical range (null off the docked grid); `y`: the camera's. */
  return function sync(range: WrapRange | null, y: number): void {
    const canScroll = !!range && range.maxY - range.minY > 2, show = canScroll && y > range!.minY + 1;
    if (footer.dataset.canScroll !== String(canScroll)) footer.dataset.canScroll = String(canScroll);
    if (canScroll) fitCue();
    if (more.hidden !== show) return;
    // Focus on the cue as it goes (the last step reached the bottom) stays in the canvas, never falls to the page.
    if (!show && more.contains(document.activeElement)) canvas.focus({ preventScroll: true });
    more.hidden = !show;
    more.tabIndex = show ? 0 : -1;
    if (show) more.removeAttribute('aria-hidden'); else more.setAttribute('aria-hidden', 'true');
  };
}
