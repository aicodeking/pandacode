// LMRS v1. Keep the wire indices so repeated strings, including turn metadata,
// need only be decoded once. Native message IDs must survive the full u64 range.
const tags = [
  'p', 'strong', 'em', 'code', 'pre', 'ul', 'ol', 'li', 'blockquote',
  'h1', 'h2', 'h3', 'h4', 'hr', 'br', 'table', 'thead', 'tbody', 'tr', 'th', 'td', 'del', 'span',
] as const;
const MAGIC = 0x53524d4c, HEADER = 16, MAX_STRING = 1_048_576, MAX_DEPTH = 64;
/** All strings together, in UTF-8 bytes, as render_ir.rs MAX_STRING_TABLE_BYTES caps them. */
const MAX_STRING_TABLE_BYTES = 1024 * 1024;
const MAX_STRINGS = 65_536, MAX_OPS = 100_000, MAX_EXPANDED_CHARS = 16_777_216;

export type RenderOp =
  | { op: 'OpenAllowedTag'; tagId: number }
  | { op: 'Text'; strIdx: number }
  | { op: 'Close' }
  | { op: 'CodeTokens'; langIdx: number; codeIdx: number }
  | { op: 'LinkCandidate'; labelIdx: number; hrefIdx: number; kind: 0 | 1 }
  | { op: 'ToolSummary'; toolNameIdx: number; statusIdx: number; summaryIdx: number; outputBytes: number; messageId: bigint }
  | { op: 'MathPlaceholder'; texIdx: number; display: 0 | 1 }
  | { op: 'DeferredBody'; messageId: bigint; byteLen: number; previewIdx: number }
  | { op: 'TurnBoundary'; turnIdIdx: number; roleIdx: number };

export interface DecodedRenderSegment {
  strings: readonly string[];
  ops: readonly RenderOp[];
}

function check(ok: boolean, reason: string): asserts ok {
  if (!ok) throw new Error(`Invalid LMRS segment: ${reason}`);
}

function checkLink(href: string, kind: number) {
  const controls = /[\u0000-\u001f\u007f-\u009f]/;
  check(href.length > 0 && href === href.trim() && !controls.test(href), 'unsafe link');
  if (kind === 0) {
    check(/^(?:https?:\/\/|mailto:)/i.test(href) && !/%(?:0[0-9a-f]|1[0-9a-f]|7f)/i.test(href), 'unsafe URL');
    const url = new URL(href);
    check(['http:', 'https:', 'mailto:'].includes(url.protocol), 'unsafe URL');
    return;
  }
  check(kind === 1, 'link kind');
  // Only a path may reach the file hook. Check both separators after decoding,
  // including attempts to hide another escape behind an encoded percent.
  const path = decodeURIComponent(href);
  check(path === path.trim() && !controls.test(path) && !/%[0-9a-f]{2}/i.test(path)
    && !path.includes(':') && !/^[/\\]{2}/.test(path)
    && !path.split(/[/\\]/).some(part => part.trim() === '..'), 'unsafe file path');
}

/** Validate at both trust boundaries. A caller can also construct a segment
 * directly or mutate a decoded one before handing it to the DOM builder. */
function validate({ strings, ops }: DecodedRenderSegment, forDom = false): number {
  check(strings.length <= MAX_STRINGS, 'string count');
  check(ops.length <= MAX_OPS, 'op count');
  let depth = 0, size = 0, expanded = 0;
  const links = new Set<number>();
  const index = (i: number) => {
    check(Number.isInteger(i) && i >= 0 && i < strings.length && typeof strings[i] === 'string', 'string index');
    // Charge every use, including attributes and hook inputs, before the
    // first DOM allocation. A small wire table can expand thousands of times.
    if (forDom) check((expanded += strings[i].length) <= MAX_EXPANDED_CHARS, 'expanded text');
    return strings[i];
  };
  const u32 = (n: number) => check(Number.isInteger(n) && n >= 0 && n <= 0xffffffff, 'u32');
  const id = (n: bigint) => check(typeof n === 'bigint' && n >= 0n && n <= 0xffffffffffffffffn, 'message ID');
  for (const op of ops) {
    switch (op.op) {
      case 'OpenAllowedTag':
        check(Number.isInteger(op.tagId) && op.tagId >= 0 && op.tagId < tags.length, 'tag ID');
        check(++depth <= MAX_DEPTH, 'nesting depth');
        size += 2; break;
      case 'Text': index(op.strIdx); size += 5; break;
      case 'Close': check(--depth >= 0, 'unbalanced close'); size++; break;
      case 'CodeTokens': index(op.langIdx); index(op.codeIdx); size += 9; break;
      case 'LinkCandidate': {
        index(op.labelIdx);
        const href = index(op.hrefIdx);
        check(op.kind === 0 || op.kind === 1, 'link kind');
        const key = op.hrefIdx * 2 + op.kind;
        if (!links.has(key)) { checkLink(href, op.kind); links.add(key); }
        size += 10; break;
      }
      case 'ToolSummary':
        index(op.toolNameIdx); index(op.statusIdx); index(op.summaryIdx); u32(op.outputBytes); id(op.messageId);
        size += 25; break;
      case 'MathPlaceholder':
        index(op.texIdx); check(op.display === 0 || op.display === 1, 'math display'); size += 6; break;
      case 'DeferredBody': id(op.messageId); u32(op.byteLen); index(op.previewIdx); size += 17; break;
      case 'TurnBoundary': index(op.turnIdIdx); index(op.roleIdx); size += 9; break;
      default: throw new Error('Invalid LMRS opcode');
    }
  }
  check(depth === 0, 'unclosed tag');
  return size;
}

export function decodeRenderSegment(bytes: Uint8Array): DecodedRenderSegment {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  let offset = 0;
  // DataView rejects any truncated scalar, including a partial final u64.
  const u8 = () => view.getUint8(offset++);
  const u32 = () => { const n = view.getUint32(offset, true); offset += 4; return n; };
  const u64 = () => { const n = view.getBigUint64(offset, true); offset += 8; return n; };
  check(bytes.length >= HEADER && u32() === MAGIC, 'header');
  check(view.getUint16(4, true) === 1 && view.getUint16(6, true) === 0, 'version or flags');
  offset = 8;
  const stringCount = u32(), opCount = u32();
  check(stringCount <= MAX_STRINGS, 'string count');
  check(opCount <= MAX_OPS, 'op count');
  check(stringCount * 4 + opCount <= bytes.length - HEADER, 'truncated frame');
  const decoder = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true });
  const strings: string[] = [], ops: RenderOp[] = [];
  let tableBytes = 0;
  for (let i = 0; i < stringCount; i++) {
    const length = u32();
    check(length <= MAX_STRING && length <= bytes.length - offset, 'string length');
    check((tableBytes += length) <= MAX_STRING_TABLE_BYTES, 'string table size');
    strings.push(decoder.decode(bytes.subarray(offset, offset + length)));
    offset += length;
  }
  for (let i = 0; i < opCount; i++) {
    switch (u8()) {
      case 1: ops.push({ op: 'OpenAllowedTag', tagId: u8() }); break;
      case 2: ops.push({ op: 'Text', strIdx: u32() }); break;
      case 3: ops.push({ op: 'Close' }); break;
      case 4: ops.push({ op: 'CodeTokens', langIdx: u32(), codeIdx: u32() }); break;
      case 5: ops.push({ op: 'LinkCandidate', labelIdx: u32(), hrefIdx: u32(), kind: u8() as 0 | 1 }); break;
      case 6: ops.push({ op: 'ToolSummary', toolNameIdx: u32(), statusIdx: u32(), summaryIdx: u32(), outputBytes: u32(), messageId: u64() }); break;
      case 7: ops.push({ op: 'MathPlaceholder', texIdx: u32(), display: u8() as 0 | 1 }); break;
      case 8: ops.push({ op: 'DeferredBody', messageId: u64(), byteLen: u32(), previewIdx: u32() }); break;
      case 9: ops.push({ op: 'TurnBoundary', turnIdIdx: u32(), roleIdx: u32() }); break;
      default: throw new Error('Invalid LMRS opcode');
    }
  }
  check(offset === bytes.length, 'trailing bytes');
  validate({ strings, ops });
  return { strings, ops };
}

/** Deterministic fixture writer using the same little-endian layout as render_ir.rs. */
export function encodeRenderSegment(segment: DecodedRenderSegment): Uint8Array {
  let size = HEADER + validate(segment);
  const encoder = new TextEncoder();
  let tableBytes = 0;
  const strings = segment.strings.map(text => {
    const data = encoder.encode(text);
    check(data.length <= MAX_STRING, 'string length');
    check((tableBytes += data.length) <= MAX_STRING_TABLE_BYTES, 'string table size');
    size += 4 + data.length;
    return data;
  });
  const bytes = new Uint8Array(size), view = new DataView(bytes.buffer);
  let offset = 0;
  const u8 = (n: number) => { bytes[offset++] = n; };
  const u32 = (n: number) => { view.setUint32(offset, n, true); offset += 4; };
  const u64 = (n: bigint) => { view.setBigUint64(offset, n, true); offset += 8; };
  u32(MAGIC); u32(1); // version 1, flags 0
  u32(strings.length); u32(segment.ops.length);
  for (const data of strings) { u32(data.length); bytes.set(data, offset); offset += data.length; }
  for (const op of segment.ops) {
    switch (op.op) {
      case 'OpenAllowedTag': u8(1); u8(op.tagId); break;
      case 'Text': u8(2); u32(op.strIdx); break;
      case 'Close': u8(3); break;
      case 'CodeTokens': u8(4); u32(op.langIdx); u32(op.codeIdx); break;
      case 'LinkCandidate': u8(5); u32(op.labelIdx); u32(op.hrefIdx); u8(op.kind); break;
      case 'ToolSummary': u8(6); u32(op.toolNameIdx); u32(op.statusIdx); u32(op.summaryIdx); u32(op.outputBytes); u64(op.messageId); break;
      case 'MathPlaceholder': u8(7); u32(op.texIdx); u8(op.display); break;
      case 'DeferredBody': u8(8); u64(op.messageId); u32(op.byteLen); u32(op.previewIdx); break;
      case 'TurnBoundary': u8(9); u32(op.turnIdIdx); u32(op.roleIdx); break;
    }
  }
  return bytes;
}

export interface RenderHooks {
  code?(node: HTMLElement, language: string, code: string): void;
  file?(node: HTMLElement, path: string): void;
  tool?(node: HTMLElement, name: string, status: string, messageId: bigint, outputBytes: number): void;
  math?(node: HTMLElement, tex: string, display: boolean): void;
  deferred?(node: HTMLElement, messageId: bigint, byteLen: number): void;
  turn?(node: HTMLElement, turnId: string, role: string): void;
}

export function renderSegmentToFragment(segment: DecodedRenderSegment, doc: Document = document, hooks: RenderHooks = {}): DocumentFragment {
  validate(segment, true);
  const { strings, ops } = segment;
  const root = doc.createDocumentFragment();
  const stack: (DocumentFragment | HTMLElement)[] = [root];
  for (const op of ops) {
    const parent = stack[stack.length - 1];
    switch (op.op) {
      case 'OpenAllowedTag': {
        const node = doc.createElement(tags[op.tagId]);
        parent.appendChild(node);
        stack.push(node);
        break;
      }
      case 'Text': parent.appendChild(doc.createTextNode(strings[op.strIdx])); break;
      case 'Close': stack.pop(); break;
      case 'CodeTokens': {
        const pre = doc.createElement('pre'), code = doc.createElement('code');
        code.appendChild(doc.createTextNode(strings[op.codeIdx]));
        pre.appendChild(code);
        parent.appendChild(pre);
        hooks.code?.(code, strings[op.langIdx], strings[op.codeIdx]);
        break;
      }
      case 'LinkCandidate': {
        // File paths are inert until the host resolves them in the current workspace.
        const href = strings[op.hrefIdx];
        const link = doc.createElement(op.kind === 0 ? 'a' : 'span');
        if (op.kind === 0) link.setAttribute('href', href);
        link.appendChild(doc.createTextNode(strings[op.labelIdx]));
        parent.appendChild(link);
        if (op.kind === 1) hooks.file?.(link, href);
        break;
      }
      case 'ToolSummary': {
        const node = doc.createElement('span');
        node.appendChild(doc.createTextNode(strings[op.summaryIdx]));
        parent.appendChild(node);
        hooks.tool?.(node, strings[op.toolNameIdx], strings[op.statusIdx], op.messageId, op.outputBytes);
        break;
      }
      case 'MathPlaceholder': {
        const node = doc.createElement(op.display ? 'div' : 'span');
        node.appendChild(doc.createTextNode(strings[op.texIdx]));
        parent.appendChild(node);
        hooks.math?.(node, strings[op.texIdx], Boolean(op.display));
        break;
      }
      case 'DeferredBody': {
        const node = doc.createElement('span');
        node.appendChild(doc.createTextNode(strings[op.previewIdx]));
        parent.appendChild(node);
        hooks.deferred?.(node, op.messageId, op.byteLen);
        break;
      }
      case 'TurnBoundary': {
        const node = doc.createElement('span');
        parent.appendChild(node);
        hooks.turn?.(node, strings[op.turnIdIdx], strings[op.roleIdx]);
        break;
      }
    }
  }
  return root;
}

/** lineOffsets indexes runs, with a final sentinel. Ends are exclusive UTF-16
 * columns within a line, including its LF if present. Palette 0 is plain. */
export interface PackedHighlights {
  lineOffsets: Uint32Array;
  runEnds: Uint32Array;
  palette: Uint8Array;
}

let crcTable: Uint32Array | undefined;
function crc32c(bytes: Uint8Array): number {
  crcTable ??= Uint32Array.from({ length: 256 }, (_, n) => {
    for (let bit = 0; bit < 8; ++bit) n = (n >>> 1) ^ (n & 1 ? 0x82f63b78 : 0);
    return n;
  });
  let crc = 0xffffffff;
  for (const byte of bytes) crc = crcTable[(crc ^ byte) & 255] ^ (crc >>> 8);
  return ~crc >>> 0;
}

/** native_render.rs LGP1 v1: UTF-8 followed by (absolute UTF-16 start,
 * length, token id) records. Validate the envelope before allocating runs. */
export function decodeLgpFrame(bytes: Uint8Array): PackedHighlights & { text: string } {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const u32 = (at: number) => view.getUint32(at, true);
  if (bytes.length < HEADER + 4 || u32(0) !== 0x3150474c || u32(4) !== 1) throw new Error('Invalid LGP1 header');
  const size = u32(8), count = u32(12);
  if (size > MAX_STRING || count > Math.min(MAX_OPS, 65_536) || HEADER + size + 9 * count + 4 !== bytes.length) {
    throw new Error('Invalid LGP1 length or run count');
  }
  if (crc32c(bytes.subarray(0, -4)) !== u32(bytes.length - 4)) throw new Error('Invalid LGP1 CRC32C');
  const text = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true }).decode(bytes.subarray(HEADER, HEADER + size));
  const runEnds = new Uint32Array(count), palette = new Uint8Array(count);
  const offsets = [0];
  let start = 0, lineStart = 0, newline = text.indexOf('\n');
  for (let i = 0, at = HEADER + size; i < count; i++, at += 9) {
    const end = start + u32(at + 4), token = bytes[at + 8];
    if (u32(at) !== start || end <= start || end > text.length || token > 11 ||
        text.codePointAt(end - 1)! > 0xffff || (newline >= 0 && end > newline + 1)) {
      throw new Error('Invalid LGP1 run');
    }
    runEnds[i] = end - lineStart;
    palette[i] = token;
    if (end === newline + 1) {
      offsets.push(i + 1);
      lineStart = end;
      newline = text.indexOf('\n', end);
    }
    start = end;
  }
  if (start !== text.length) throw new Error('Incomplete LGP1 coverage');
  offsets.push(count);
  return { text, lineOffsets: Uint32Array.from(offsets), runEnds, palette };
}
