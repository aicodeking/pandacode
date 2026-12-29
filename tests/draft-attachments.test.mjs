import test from 'node:test';
import assert from 'node:assert/strict';

// Draft attachments are copied into a plain JSON shape on the way into storage and validated,
// field by field, on the way back out: local storage is user-writable.
const { MAX_STORED_ATTACHMENTS, MAX_STORED_ATTACHMENT_BYTES, toStored, fromStored, attachmentsBytes } = await import('../src/draft-attachments.ts');

const image = (id, extra = {}) => ({ kind: 'image', id, name: `${id}.png`, width: 2, height: 3, thumbnail: `data:image/png;base64,${id}`, source: 'file', ...extra });
const documentAttachment = (id, extra = {}) => ({ kind: 'document', id, path: `/tmp/${id}.txt`, name: `${id}.txt`, size: 12, text: 'file text', truncated: false, method: 'text', ...extra });
const folderAttachment = (id, extra = {}) => ({ kind: 'folder', id, path: `/tmp/${id}`, name: id, files: 2, folders: 1, listing: 'a.txt\nb/', truncated: false, ...extra });

test('the composer’s caps are 12 attachments and 200 KB each', () => {
  assert.equal(MAX_STORED_ATTACHMENTS, 12);
  assert.equal(MAX_STORED_ATTACHMENT_BYTES, 200_000);
});

test('toStored copies only the known fields, dropping unknown ones such as missing', () => {
  const dirty = { ...image('i1'), missing: true, note: 'x' };
  const [clean] = toStored([dirty]);
  assert.deepEqual(clean, image('i1'));
  assert.notEqual(clean, dirty, 'a fresh plain object');
  const [cleanDocument] = toStored([{ ...documentAttachment('d1'), note: 'x' }]);
  assert.deepEqual(cleanDocument, documentAttachment('d1'));
  assert.deepEqual(toStored([{ ...folderAttachment('f1'), note: 'x' }]), [folderAttachment('f1')]);
});

test('toStored caps the count, keeping the first MAX_STORED_ATTACHMENTS that survive', () => {
  const many = Array.from({ length: MAX_STORED_ATTACHMENTS + 5 }, (_, index) => image(`i${index}`));
  assert.deepEqual(toStored(many).map(item => item.id), many.slice(0, MAX_STORED_ATTACHMENTS).map(item => item.id));
  assert.equal(toStored([{ kind: 'video' }, ...many]).length, MAX_STORED_ATTACHMENTS, 'invalid entries do not use up the count');
});

test('toStored skips an attachment over the per-item byte cap and keeps the ones that fit', () => {
  const prefix = 'data:image/png;base64,';
  const shape = image('fits', { thumbnail: prefix });
  const fits = image('fits', { thumbnail: prefix + 'x'.repeat(MAX_STORED_ATTACHMENT_BYTES / 2 - JSON.stringify(shape).length) });
  assert.equal(JSON.stringify(fits).length * 2, MAX_STORED_ATTACHMENT_BYTES, 'exactly at the cap is kept');
  const overShape = image('too-big', { thumbnail: prefix });
  const tooBig = image('too-big', { thumbnail: prefix + 'x'.repeat(MAX_STORED_ATTACHMENT_BYTES / 2 - JSON.stringify(overShape).length + 1) });
  assert.ok(JSON.stringify(tooBig).length * 2 > MAX_STORED_ATTACHMENT_BYTES);
  assert.deepEqual(toStored([tooBig, fits]), [fits]);
  assert.equal(toStored([tooBig]), undefined);
});

test('toStored returns undefined when nothing survives', () => {
  assert.equal(toStored([]), undefined);
  assert.equal(toStored([{ kind: 'video' }]), undefined);
  assert.equal(toStored([{ ...image('a'), width: -1 }]), undefined);
  assert.deepEqual(toStored([{ kind: 'video' }, image('i1')]), [image('i1')]);
});

test('fromStored accepts only an array', () => {
  for (const value of [null, undefined, 'text', 42, true, {}, { length: 1 }, new Map()]) assert.deepEqual(fromStored(value), []);
});

test('fromStored drops malformed kinds, fields, numbers and strings', () => {
  const broken = [
    null, 1, 'x', [], {},
    { kind: 'video', id: 'v' },
    { ...image('a'), id: '' },
    { ...image('a'), name: '' },
    { ...image('a'), thumbnail: '' },
    { ...image('a'), width: -1 },
    { ...image('a'), height: Infinity },
    { ...image('a'), width: '2' },
    { ...image('a'), source: 'clipboard' },
    { ...image('a'), path: 4 },
    { ...image('a'), sketchId: {} },
    { ...image('a'), missing: 'yes' },
    { ...documentAttachment('d'), id: 5 },
    { ...documentAttachment('d'), path: null },
    { ...documentAttachment('d'), name: '' },
    { ...documentAttachment('d'), method: null },
    { ...documentAttachment('d'), size: NaN },
    { ...documentAttachment('d'), size: -1 },
    { ...documentAttachment('d'), text: 5 },
    { ...documentAttachment('d'), truncated: 'no' },
    { ...documentAttachment('d'), missing: 'yes' },
    { ...folderAttachment('f'), id: '' },
    { ...folderAttachment('f'), path: '' },
    { ...folderAttachment('f'), name: '' },
    { ...folderAttachment('f'), files: -1 },
    { ...folderAttachment('f'), folders: Infinity },
    { ...folderAttachment('f'), listing: null },
    { ...folderAttachment('f'), truncated: 1 },
    { ...folderAttachment('f'), missing: 'yes' },
  ];
  for (const value of broken) assert.deepEqual(fromStored([value]), [], JSON.stringify(value));
  assert.deepEqual(fromStored([{ ...documentAttachment('d'), path: '' }]), [{ ...documentAttachment('d'), path: '' }], 'a browser document may have an empty path');
});

test('fromStored keeps well-formed images, documents and folders in order, as fresh copies', () => {
  const items = [
    image('i1'),
    documentAttachment('d1', { path: '' }),
    folderAttachment('f1'),
    image('i2', { source: 'sketch', path: '/tmp/s.png', sketchId: 's1' }),
  ];
  const restored = fromStored(items);
  assert.deepEqual(restored, items);
  assert.deepEqual(restored.map(item => item.kind), ['image', 'document', 'folder', 'image']);
  for (const [index, item] of restored.entries()) assert.notEqual(item, items[index], 'a fresh plain object');
  // Unknown fields are validated where they matter and never kept.
  assert.deepEqual(fromStored([{ ...image('i1'), note: 'x', missing: true }]), [image('i1')]);
  assert.deepEqual(fromStored([{ ...documentAttachment('d1'), note: 'x' }]), [documentAttachment('d1')]);
  assert.deepEqual(fromStored([{ ...folderAttachment('f1'), note: 'x' }]), [folderAttachment('f1')]);
});

test('fromStored caps the count and the per-item bytes too', () => {
  const many = Array.from({ length: MAX_STORED_ATTACHMENTS + 4 }, (_, index) => folderAttachment(`f${index}`));
  assert.deepEqual(fromStored(many).map(item => item.id), many.slice(0, MAX_STORED_ATTACHMENTS).map(item => item.id));
  const huge = documentAttachment('huge', { text: 'x'.repeat(MAX_STORED_ATTACHMENT_BYTES / 2) });
  assert.deepEqual(fromStored([huge, image('small')]), [image('small')]);
});

test('attachmentsBytes counts the UTF-16 bytes of the list, and nothing for an empty one', () => {
  assert.equal(attachmentsBytes(undefined), 0);
  assert.equal(attachmentsBytes([]), 0);
  const items = [image('i1'), documentAttachment('d1')];
  assert.equal(attachmentsBytes(items), JSON.stringify(items).length * 2);
  assert.ok(attachmentsBytes(items) > 0);
});

test('fromStored and toStored drop image thumbnails that are not data:image/ URLs', () => {
  const unsafe = [
    'https://example.com/a.png',
    'http://example.com/a.png',
    'javascript:alert(1)',
    'data:text/html,<script>alert(1)</script>',
    'data:text/plain;base64,QQ==',
    'file:///etc/passwd',
    'thumb:i1',
  ];
  for (const thumbnail of unsafe) {
    assert.deepEqual(fromStored([image('bad', { thumbnail })]), [], thumbnail);
    assert.equal(toStored([image('bad', { thumbnail })]), undefined, thumbnail);
  }
  const ok = image('ok', { thumbnail: 'data:image/jpeg;base64,/9j/4AAQ' });
  assert.deepEqual(fromStored([ok]), [ok]);
  assert.deepEqual(toStored([ok]), [ok]);
});

test('hostile values never throw and never leak unknown or prototype keys', () => {
  const nested = JSON.parse('{"kind":"folder","id":"f","path":"/p","name":"f","files":1,"folders":0,"listing":"","truncated":false,"__proto__":{"polluted":true}}');
  const hostile = [null, undefined, 'text', 42, true, [], {}, [null, 1, 'x', [], { kind: 'image' }], nested];
  assert.doesNotThrow(() => { for (const value of hostile) fromStored(value); });
  assert.deepEqual(fromStored(hostile[7]), []);
  assert.deepEqual(fromStored([nested]), [folderAttachment('f', { path: '/p', files: 1, folders: 0, listing: '' })]);
  assert.equal({}.polluted, undefined);
  const throwing = { get kind() { throw new Error('boom'); } };
  assert.doesNotThrow(() => fromStored([throwing]));
  assert.deepEqual(fromStored([throwing]), []);
  assert.doesNotThrow(() => toStored(hostile));
  assert.doesNotThrow(() => toStored([throwing]));
  assert.equal(toStored([hostile[7]]), undefined);
  assert.deepEqual(toStored([hostile[7], image('i1')]), [image('i1')]);
});

test('handlePaste attaches pasted images unless they ride along with copied text', async () => {
  const { mountPromptAttachments } = await loadPasteModule({ call: 'async () => {}' });
  const paste = (text, files = [new File([new Uint8Array(4)], 'shot.png', { type: 'image/png' })]) => {
    const calls = { prevented: 0, attached: 0 };
    const attachments = mountPromptAttachments({ taskId: () => 't1', report() {}, blocked: () => 'stop', otherImages: () => 0, rerender() {} });
    const event = {
      clipboardData: { files, types: ['Files', 'text/plain'], getData: type => type === 'text/plain' ? text : '' },
      preventDefault: () => { calls.prevented += 1; },
    };
    const handled = attachments.handlePaste(event);
    calls.attached = handled ? 1 : 0;
    return calls;
  };
  assert.deepEqual(paste('A1\tB1\nA2\tB2'), { prevented: 0, attached: 0 }, 'spreadsheet text wins');
  assert.deepEqual(paste('shot.png'), { prevented: 1, attached: 1 }, 'a Finder file name is not text');
  assert.deepEqual(paste(''), { prevented: 1, attached: 1 }, 'an image-only paste attaches');
  assert.deepEqual(paste('https://example.com/photo.png'), { prevented: 1, attached: 1 }, 'browser Copy Image URL loses to the image');
  assert.deepEqual(paste('See https://example.com/photo.png'), { prevented: 0, attached: 0 }, 'a sentence with a URL pastes as text');
  const mixed = [new File(['# hi'], 'README.md', { type: 'text/markdown' }), new File([new Uint8Array(4)], 'shot.png', { type: 'image/png' })];
  assert.deepEqual(paste('README.md\nshot.png', mixed), { prevented: 1, attached: 1 }, 'a mixed file-manager copy lists every file name');
});

test('a mixed file-manager paste with an image attaches every file, not just the image', async () => {
  const { mountPromptAttachments } = await loadPasteModule();
  const priorReader = globalThis.FileReader;
  globalThis.FileReader = class { readAsDataURL() { this.result = 'data:image/png;base64,AAAA'; queueMicrotask(() => this.onload()); } };
  try {
    const errors = [];
    const attachments = mountPromptAttachments({ taskId: () => 't1', report(error) { errors.push(error); }, blocked: () => '', otherImages: () => 0, rerender() {}, notify() {}, insertText: () => false });
    const files = [new File(['# hi'], 'README.md', { type: 'text/markdown' }), new File([new Uint8Array(4)], 'shot.png', { type: 'image/png' })];
    let prevented = 0;
    const handled = attachments.handlePaste({ clipboardData: { files, types: ['Files', 'text/plain'], getData: type => type === 'text/plain' ? 'README.md\nshot.png' : '' }, preventDefault: () => { prevented += 1; } });
    assert.equal(handled, true);
    assert.equal(prevented, 1);
    await attachments.capturePending('t1');
    assert.deepEqual(errors, []);
    assert.deepEqual(attachments.list('t1').map(a => [a.kind, a.name]).sort(), [['document', 'README.md'], ['image', 'shot.png']]);
  } finally { globalThis.FileReader = priorReader; }
});

test('macOS routes HEIC and TIFF file paths to the image importer, never read_document', async () => {
  globalThis.__macCalls = [];
  const { mountPromptAttachments } = await loadPasteModule({ isMac: true, call:
    'async (cmd, args) => { globalThis.__macCalls.push(cmd); return cmd === "import_prompt_image" ? { id: args.path, name: args.path, width: 1, height: 1, thumbnail: "" } : { name: "x", path: args.path, text: "", truncated: false }; }' });
  const attachments = mountPromptAttachments({ taskId: () => 't1', report(error) { throw error; }, blocked: () => '', otherImages: () => 0, rerender() {}, notify() {}, insertText: () => false });
  await attachments.attachPaths(['/tmp/photo.heic', '/tmp/scan.tiff'], 'files', false);
  assert.deepEqual(globalThis.__macCalls, ['import_prompt_image', 'import_prompt_image']);
});

test('a mixed Finder copy attaches images, folders and documents (folders first when the kind is unknown)', async () => {
  globalThis.__mixedCalls = [];
  const { mountPromptAttachments } = await loadPasteModule({ isMac: true, call: `async (cmd, args) => {
    globalThis.__mixedCalls.push([cmd, args.path]);
    if (cmd === "import_prompt_image") return { id: args.path, name: "shot.png", width: 1, height: 1, thumbnail: "" };
    if (cmd === "describe_folder") { if (args.path === "/tmp/src") return { name: "src", path: args.path, tree: "", truncated: false }; throw new Error("This is not a folder."); }
    if (cmd === "read_document") { if (args.path === "/tmp/src") throw new Error("This is not a document file."); return { name: "notes.md", path: args.path, text: "", truncated: false }; }
  }` });
  const attachments = mountPromptAttachments({ taskId: () => 't1', report(error) { throw error; }, blocked: () => '', otherImages: () => 0, rerender() {}, notify() {}, insertText: () => false });
  await attachments.attachPaths(['/tmp/shot.png', '/tmp/src', '/tmp/notes.md'], 'unknown', false);
  assert.deepEqual(globalThis.__mixedCalls, [
    ['import_prompt_image', '/tmp/shot.png'],
    ['describe_folder', '/tmp/src'],
    ['describe_folder', '/tmp/notes.md'],
    ['read_document', '/tmp/notes.md'],
  ]);
});

const IMPORT_CALL = 'async (cmd, args) => cmd === "import_prompt_image" ? { id: "img1", name: args.name, width: 1, height: 1, thumbnail: "" } : undefined';
/** Bundles src/attachments.ts with the app-shell imports stubbed, so only its logic runs under Node. */
async function loadPasteModule({ call = IMPORT_CALL, isMac = false } = {}) {
  const { build } = await import('esbuild');
  const { outputFiles: [bundle] } = await build({
    entryPoints: ['src/attachments.ts'], bundle: true, write: false, format: 'esm', loader: { '.css': 'empty' },
    plugins: [{ name: 'stub-shell', setup(b) {
      b.onResolve({ filter: /^\.\/(bridge|dom|platform)$/ }, args => ({ path: args.path, namespace: 'stub' }));
      b.onLoad({ filter: /.*/, namespace: 'stub' }, () => ({ loader: 'js', contents:
        `export const call = ${call}, chooseAttachmentFolder = call, chooseAttachments = call, nativeDesktop = false, preview = false, webMode = false, escape = s => s, icon = () => "", isMac = ${isMac};` }));
    } }],
  });
  return import(`data:text/javascript;base64,${Buffer.from(bundle.contents).toString('base64')}`);
}

async function withImageReader(run) {
  const priorReader = globalThis.FileReader;
  globalThis.FileReader = class { readAsDataURL() { this.result = 'data:image/png;base64,AAAA'; queueMicrotask(() => this.onload()); } };
  try { return await run(); } finally { globalThis.FileReader = priorReader; }
}

const pasteEvent = (files, text) => ({ clipboardData: { files, types: ['Files', 'text/plain'], getData: type => type === 'text/plain' ? text : '' }, preventDefault() {} });

test('a pasted binary or folder beside an image goes into the prompt by name, with no error toast', async () => {
  const { mountPromptAttachments } = await loadPasteModule();
  await withImageReader(async () => {
    const errors = [], inserted = [];
    const attachments = mountPromptAttachments({ taskId: () => 't1', report(error) { errors.push(error); }, blocked: () => '', otherImages: () => 0, rerender() {}, notify() {}, insertText: (_taskId, text) => { inserted.push(text); return true; } });
    const folder = { name: 'project', type: '', size: 0, text: () => Promise.reject(new DOMException('A requested file or directory could not be found', 'NotFoundError')), slice() { return { text: () => Promise.reject(new DOMException('A requested file or directory could not be found', 'NotFoundError')) }; } };
    const files = [new File([new Uint8Array(4)], 'shot.png', { type: 'image/png' }), new File(['%PDF\0binary'], 'report.pdf', { type: 'application/pdf' }), folder];
    assert.equal(attachments.handlePaste(pasteEvent(files, 'shot.png\nreport.pdf\nproject')), true);
    await attachments.capturePending('t1');
    assert.deepEqual(errors, []);
    assert.deepEqual(attachments.list('t1').map(a => [a.kind, a.name]), [['image', 'shot.png']]);
    assert.equal(inserted.length, 1);
    assert.equal(inserted[0], 'report.pdf (pasted file, content not attached)\nproject (pasted file, content not attached)');
  });
});

test('a pasted file that cannot go into the prompt reports a friendly message, not the raw DOMException', async () => {
  const { mountPromptAttachments } = await loadPasteModule();
  await withImageReader(async () => {
    const errors = [];
    const attachments = mountPromptAttachments({ taskId: () => 't1', report(error) { errors.push(error); }, blocked: () => '', otherImages: () => 0, rerender() {}, notify() {}, insertText: () => false });
    const folder = { name: 'project', type: '', size: 0, slice() { return { text: () => Promise.reject(new DOMException('A requested file or directory could not be found', 'NotFoundError')) }; } };
    attachments.handlePaste(pasteEvent([new File([new Uint8Array(4)], 'shot.png', { type: 'image/png' }), folder], ''));
    await attachments.capturePending('t1');
    // capturePending stands for Enter, so the held send is named too.
    assert.deepEqual(errors.map(error => error.message), ['project could not be read as text. Attach it with the picker instead. Message not sent.']);
  });
});

test('a pasted non-image file is read only through a bounded slice', async () => {
  const { mountPromptAttachments } = await loadPasteModule();
  await withImageReader(async () => {
    const errors = [], slices = [];
    const attachments = mountPromptAttachments({ taskId: () => 't1', report(error) { errors.push(error); }, blocked: () => '', otherImages: () => 0, rerender() {}, notify() {}, insertText: () => false });
    const huge = { name: 'notes.txt', type: 'text/plain', size: 2 ** 31, text() { throw new Error('read the whole file'); }, slice(start, end) { slices.push([start, end]); return { text: async () => 'x'.repeat(40000) }; } };
    attachments.handlePaste(pasteEvent([new File([new Uint8Array(4)], 'shot.png', { type: 'image/png' }), huge], ''));
    await attachments.capturePending('t1');
    assert.deepEqual(errors, []);
    assert.deepEqual(slices, [[0, (32768 + 1) * 4]]);
    const doc = attachments.list('t1').find(a => a.kind === 'document');
    assert.equal(doc.text.length, 32768);
    assert.equal(doc.truncated, true);
  });
});

test('a CR-joined file-name list counts as file names, not copied text', async () => {
  const { pasteHasNonFilenameText } = await loadPasteModule();
  const files = [new File(['a'], 'README.md'), new File(['b'], 'shot.png', { type: 'image/png' })];
  const data = text => ({ getData: () => text });
  assert.equal(pasteHasNonFilenameText(data('README.md\rshot.png'), files), false);
  assert.equal(pasteHasNonFilenameText(data('README.md\r\nshot.png'), files), false);
  assert.equal(pasteHasNonFilenameText(data('README.md\rother'), files), true);
});

const pngFile = () => new File([new Uint8Array(4)], 'shot.png', { type: 'image/png' });

test('a pasted file over the document cap reports the cap, not a by-name fallback', async () => {
  const { mountPromptAttachments } = await loadPasteModule();
  await withImageReader(async () => {
    const errors = [], inserted = [];
    const attachments = mountPromptAttachments({ taskId: () => 't1', report(error) { errors.push(error); }, blocked: () => '', otherImages: () => 0, rerender() {}, notify() {}, insertText: (_taskId, text) => { inserted.push(text); return true; } });
    const texts = Array.from({ length: 6 }, (_, index) => new File([`note ${index + 1}`], `n${index + 1}.txt`, { type: 'text/plain' }));
    attachments.handlePaste(pasteEvent([pngFile(), ...texts], ''));
    const result = await attachments.capturePending('t1');
    assert.equal(result.ok, false);
    assert.equal(errors.length, 1);
    assert.match(errors[0].message, /Attach up to 5 documents/);
    assert.deepEqual(inserted, []);
    assert.deepEqual(attachments.list('t1').filter(a => a.kind === 'document').map(a => a.name), ['n1.txt', 'n2.txt', 'n3.txt', 'n4.txt', 'n5.txt']);
  });
});

test('a blocked task reports its reason for a dropped text file instead of inserting its name', async () => {
  const { mountPromptAttachments } = await loadPasteModule();
  let blocked = '';
  const errors = [], inserted = [];
  const attachments = mountPromptAttachments({ taskId: () => 't1', report(error) { errors.push(error); }, blocked: () => blocked, otherImages: () => 0, rerender() {}, notify() {}, insertText: (_taskId, text) => { inserted.push(text); return true; } });
  const notes = new File(['hello'], 'notes.txt', { type: 'text/plain' });
  const pending = attachments.attachFiles([notes], 'drop');
  blocked = 'The task is stopping.';
  await pending;
  assert.deepEqual(errors.map(error => error.message), ['The task is stopping.']);
  assert.deepEqual(inserted, []);
});

test('Enter before a pasted binary settles still sends once its name is inserted', async () => {
  const { mountPromptAttachments } = await loadPasteModule();
  await withImageReader(async () => {
    const errors = [], inserted = [];
    const attachments = mountPromptAttachments({ taskId: () => 't1', report(error) { errors.push(error); }, blocked: () => '', otherImages: () => 0, rerender() {}, notify() {}, insertText: (_taskId, text) => { inserted.push(text); return true; } });
    attachments.handlePaste(pasteEvent([pngFile(), new File(['%PDF\0binary'], 'report.pdf', { type: 'application/pdf' })], ''));
    const captured = attachments.capturePending('t1');
    assert.ok(captured, 'the import is still pending when Enter is pressed');
    const result = await captured;
    assert.equal(result.ok, true);
    assert.deepEqual(errors, []);
    assert.deepEqual(inserted, ['report.pdf (pasted file, content not attached)']);
  });
});

test('a pasted binary that decodes to replacement characters is not attached as text', async () => {
  const { mountPromptAttachments } = await loadPasteModule();
  await withImageReader(async () => {
    const errors = [], inserted = [];
    const attachments = mountPromptAttachments({ taskId: () => 't1', report(error) { errors.push(error); }, blocked: () => '', otherImages: () => 0, rerender() {}, notify() {}, insertText: (_taskId, text) => { inserted.push(text); return true; } });
    const bytes = new Uint8Array(400).map((_, index) => [0xff, 0xfe, 0xc3, 0x28][index % 4]);
    assert.ok(!bytes.includes(0), 'no NUL byte');
    attachments.handlePaste(pasteEvent([pngFile(), new File([bytes], 'x.pdf', { type: 'application/pdf' })], ''));
    const result = await attachments.capturePending('t1');
    assert.equal(result.ok, true);
    assert.deepEqual(errors, []);
    assert.deepEqual(attachments.list('t1').map(a => a.kind), ['image']);
    assert.deepEqual(inserted, ['x.pdf (pasted file, content not attached)']);
  });
});

test('six dropped documents report the document cap instead of inserting the sixth path', async () => {
  const { mountPromptAttachments } = await loadPasteModule();
  const errors = [], inserted = [];
  const attachments = mountPromptAttachments({ taskId: () => 't1', report(error) { errors.push(error); }, blocked: () => '', otherImages: () => 0, rerender() {}, notify() {}, insertText: (_taskId, text) => { inserted.push(text); return true; } });
  const paths = Array.from({ length: 6 }, (_, index) => `/tmp/n${index + 1}.txt`);
  await attachments.attachPaths(paths, 'files', true);
  assert.deepEqual(errors.map(error => error.message), ['Attach up to 5 documents per message.']);
  assert.deepEqual(inserted, []);
  assert.equal(attachments.list('t1').filter(a => a.kind === 'document').length, 5);
});

/** read_document waits for globalThis.__releaseDocument; images import at once. */
const HELD_DOCUMENT_CALL = `async (cmd, args) => {
  if (cmd === "import_prompt_image") return { id: args.path, name: "a.png", width: 1, height: 1, thumbnail: "" };
  if (cmd === "read_document") { await new Promise(resolve => { globalThis.__releaseDocument = resolve; }); return { name: "b.md", path: args.path, size: 1, text: "b", truncated: false, method: "text" }; }
}`;
const mixedPicker = async (enter) => {
  const { mountPromptAttachments } = await loadPasteModule({ call: HELD_DOCUMENT_CALL });
  const toasts = [], insertedFlags = [];
  const attachments = mountPromptAttachments({
    taskId: () => 't1', blocked: () => '', otherImages: () => 0, rerender() {}, imagesUnsupported: () => 'No images here.',
    report(error) { toasts.push(['error', error.message]); }, notify(message) { toasts.push(['notice', message]); },
    insertText: (_taskId, _text, captured) => { insertedFlags.push(captured); return true; },
  });
  const done = attachments.attachPaths(['/tmp/a.png', '/tmp/b.md'], 'files', false);
  while (!globalThis.__releaseDocument) await new Promise(resolve => setImmediate(resolve));
  const captured = enter ? attachments.capturePending('t1') : undefined;
  globalThis.__releaseDocument(); delete globalThis.__releaseDocument;
  await done;
  return { toasts, result: await captured };
};

test('a picker import that holds a send leaves Message not sent as the last toast', async () => {
  const held = await mixedPicker(true);
  assert.equal(held.result.ok, false);
  assert.deepEqual(held.toasts, [['error', 'No images here.'], ['error', 'No images here. Message not sent.']]);
});

test('without a waiting send a refusal stays the last toast over the batch’s Attached notice', async () => {
  const { toasts } = await mixedPicker(false);
  assert.deepEqual(toasts, [['error', 'No images here.']]);
});

test('every Enter on an import that already failed says Message not sent, with the sentence punctuated', async () => {
  const { mountPromptAttachments } = await loadPasteModule({ call: `async (cmd, args) => {
    if (args.name === "bad.png") throw new Error("FileReader is not defined");
    await new Promise(resolve => { globalThis.__releaseImage = resolve; });
    return { id: "img", name: args.name, width: 1, height: 1, thumbnail: "" };
  }` });
  await withImageReader(async () => {
    const errors = [];
    const attachments = mountPromptAttachments({ taskId: () => 't1', report(error) { errors.push(error.message); }, blocked: () => '', otherImages: () => 0, rerender() {}, notify() {}, insertText: () => false });
    attachments.handlePaste(pasteEvent([new File([new Uint8Array(4)], 'bad.png', { type: 'image/png' }), new File([new Uint8Array(4)], 'good.png', { type: 'image/png' })], ''));
    while (!globalThis.__releaseImage) await new Promise(resolve => setImmediate(resolve));
    const first = attachments.capturePending('t1'), second = attachments.capturePending('t1');
    globalThis.__releaseImage(); delete globalThis.__releaseImage;
    assert.deepEqual([(await first).ok, (await second).ok], [false, false]);
    assert.deepEqual(errors, ['FileReader is not defined', 'FileReader is not defined. Message not sent.', 'FileReader is not defined. Message not sent.']);
  });
});

test('a fallback name says whether a waiting send captured its import', async () => {
  const { mountPromptAttachments } = await loadPasteModule();
  await withImageReader(async () => {
    const flags = [];
    const attachments = mountPromptAttachments({ taskId: () => 't1', report() {}, blocked: () => '', otherImages: () => 0, rerender() {}, notify() {}, insertText: (taskId, _text, captured) => { flags.push([taskId, captured]); return true; } });
    const binary = () => new File(['%PDF\0binary'], 'report.pdf', { type: 'application/pdf' });
    attachments.handlePaste(pasteEvent([pngFile(), binary()], ''));
    await attachments.capturePending('t1');
    await attachments.attachFiles([binary()], 'drop');
    assert.deepEqual(flags, [['t1', true], ['t1', false]]);
  });
});

test('a refused batch still says which file went into the draft as a path, after the refusal, in one toast', async () => {
  const { mountPromptAttachments } = await loadPasteModule({ call: `async (cmd) => { if (cmd === "read_document") throw new Error("b.bin is not a text document."); }` });
  const toasts = [], inserted = [];
  const attachments = mountPromptAttachments({
    taskId: () => 't1', blocked: () => '', otherImages: () => 0, rerender() {}, imagesUnsupported: () => 'No images here.',
    report(error) { toasts.push(['error', error.message]); }, notify(message) { toasts.push(['notice', message]); },
    insertText: (_taskId, text) => { inserted.push(text); return true; },
  });
  await attachments.attachPaths(['/tmp/a.png', '/tmp/b.bin'], 'files', true);
  assert.deepEqual(inserted, ['/tmp/b.bin']);
  assert.deepEqual(toasts, [['error', 'No images here. Inserted path for b.bin.']], 'the refusal shows once, in the inserted-path toast');
});

const refusingHost = (toasts, inserted) => ({
  taskId: () => 't1', blocked: () => '', otherImages: () => 0, rerender() {}, imagesUnsupported: () => 'No images here.',
  report(error) { toasts.push(['error', error.message]); }, notify(message) { toasts.push(['notice', message]); },
  insertText: (_taskId, text) => { inserted.push(text); return true; },
});

test('a batch with only a refusal shows it at once, before its other reads finish', async () => {
  const { mountPromptAttachments } = await loadPasteModule({ call: HELD_DOCUMENT_CALL });
  const toasts = [], inserted = [];
  const attachments = mountPromptAttachments(refusingHost(toasts, inserted));
  // A picker batch can never insert a path, so nothing holds the refusal back.
  const done = attachments.attachPaths(['/tmp/a.png', '/tmp/b.md'], 'files', false);
  while (!globalThis.__releaseDocument) await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(toasts, [['error', 'No images here.']]);
  globalThis.__releaseDocument(); delete globalThis.__releaseDocument;
  await done;
  assert.deepEqual(toasts, [['error', 'No images here.']]);
  // A dropped batch that ends in a refusal has nothing left to insert, so it shows it too.
  await attachments.attachPaths(['/tmp/c.png'], 'files', true);
  assert.deepEqual(toasts, [['error', 'No images here.'], ['error', 'No images here.']]);
  assert.deepEqual(inserted, []);
});

test('one refusal before two inserted paths shows once, and a later import does not repeat it', async () => {
  const { mountPromptAttachments } = await loadPasteModule({ call: `async (cmd, args) => { if (cmd === "read_document") throw new Error(args.path + " is not a text document."); }` });
  const toasts = [], inserted = [];
  const attachments = mountPromptAttachments(refusingHost(toasts, inserted));
  await attachments.attachPaths(['/tmp/a.png', '/tmp/b.bin', '/tmp/c.bin'], 'files', true);
  assert.deepEqual(toasts, [['error', 'No images here. Inserted paths for 2 files.']]);
  await attachments.attachPaths(['/tmp/d.bin'], 'files', true);
  assert.deepEqual(toasts, [['error', 'No images here. Inserted paths for 2 files.'], ['notice', 'Inserted path for d.bin']]);
  assert.deepEqual(inserted, ['/tmp/b.bin\n/tmp/c.bin', '/tmp/d.bin']);
});

test('a held send keeps Message not sent over a refused batch’s inserted path', async () => {
  const { mountPromptAttachments } = await loadPasteModule({ call: `async (cmd) => {
    if (cmd === "read_document") { await new Promise(resolve => { globalThis.__releaseDocument = resolve; }); throw new Error("b.bin is not a text document."); }
  }` });
  const toasts = [], inserted = [];
  const attachments = mountPromptAttachments({
    taskId: () => 't1', blocked: () => '', otherImages: () => 0, rerender() {}, imagesUnsupported: () => 'No images here.',
    report(error) { toasts.push(['error', error.message]); }, notify(message) { toasts.push(['notice', message]); },
    insertText: (_taskId, text) => { inserted.push(text); return true; },
  });
  const done = attachments.attachPaths(['/tmp/a.png', '/tmp/b.bin'], 'files', true);
  while (!globalThis.__releaseDocument) await new Promise(resolve => setImmediate(resolve));
  const captured = attachments.capturePending('t1');
  globalThis.__releaseDocument(); delete globalThis.__releaseDocument;
  await done;
  assert.equal((await captured).ok, false);
  assert.deepEqual(inserted, ['/tmp/b.bin']);
  assert.deepEqual(toasts, [['error', 'No images here. Message not sent.']], 'Message not sent stands for the held-back refusal');
});

async function projectDrafts() {
  const { PersistedDrafts } = await import('../src/launch-restore.ts');
  const { mountPromptAttachments } = await loadPasteModule({ call: '(_, args) => args.dataUrl' });
  const data = new Map(), due = new Set();
  const store = {
    get length() { return data.size; }, key: i => [...data.keys()][i],
    getItem: key => data.get(key) ?? null, setItem: (key, value) => data.set(key, value), removeItem: key => data.delete(key),
  };
  const timer = { wait(run) { due.add(run); return run; }, cancel: run => due.delete(run) };
  const tick = () => { for (const run of [...due]) { due.delete(run); run(); } };
  const drafts = new PersistedDrafts(store, () => 100, timer);
  drafts.newTaskKey = id => id === 'first' || id === 'second' ? 'new:p' : undefined;
  const attachments = mountPromptAttachments({
    blocked: () => null, otherImages: () => 0, rerender() {},
    beginImport: () => drafts.beginImport(),
    changed: (id, edited, order) => drafts.setAttachments(id, attachments.list(id), edited, order),
  });
  const saved = () => new PersistedDrafts(store, () => 100);
  return { drafts, attachments, tick, saved };
}

for (const scenario of ['stored', 'pending', 'no later edit', 'earlier pending edit', 'failed', 'replacement']) {
  test(`a slow New task image import respects edit order (${scenario})`, async () => {
    const { drafts, attachments, tick, saved } = await projectDrafts();
    drafts.set('first', 'older');
    const replace = scenario === 'replacement' ? 'original' : undefined;
    if (replace) attachments.hydrate('first', [image(replace)]);
    const earlierPending = scenario === 'earlier pending edit';
    if (earlierPending) tick();
    drafts.set('second', 'existing');
    if (!earlierPending) tick();
    // The stub bridge returns the controlled promise passed in place of the image bytes.
    const importImage = Promise.withResolvers();
    const done = attachments.addImage('first', { origin: 'paste', dataUrl: importImage.promise, replace });
    assert.equal(saved().get('new:p'), earlierPending ? 'older' : 'existing');
    if (scenario === 'failed') {
      importImage.reject(new Error('decode failed'));
      await assert.rejects(done, /decode failed/);
      tick();
      assert.equal(saved().get('new:p'), 'existing');
      return;
    }
    const newer = !earlierPending && scenario !== 'no later edit';
    if (newer) drafts.set('second', 'newer');
    if (newer && scenario !== 'pending') tick();
    importImage.resolve(image('late'));
    await done;
    tick();
    assert.deepEqual(drafts.attachments('first').map(item => item.id), ['late']);
    const restart = saved();
    assert.equal(restart.get('new:p'), newer ? 'newer' : 'older');
    assert.deepEqual(restart.attachments('new:p').map(item => item.id), newer ? [] : ['late']);
  });
}

for (const scenario of ['waiting', 'restored', 'sent', 'delete', 'clear', 'settings', 'erase', 'newer import']) {
  test(`a late image respects a New task command (${scenario})`, async () => {
    const { drafts, attachments, tick, saved } = await projectDrafts();
    drafts.set('first', 'older');
    tick();
    const slow = Promise.withResolvers();
    const done = attachments.addImage('first', { origin: 'paste', dataUrl: slow.promise });
    drafts.set('second', '/plan newer');
    const finish = drafts.beginSubmission('second');
    drafts.clearText('second');
    drafts.carry('second', '/plan newer');
    assert.equal(saved().get('new:p'), '/plan newer');
    if (scenario === 'delete') drafts.delete('second');
    if (scenario === 'clear') drafts.clear();
    if (scenario === 'settings') drafts.clearStored();
    if (scenario !== 'waiting') {
      drafts.carry('second');
      if (scenario === 'restored' || scenario === 'erase') drafts.set('second', '/plan newer', false);
      finish();
    }
    if (scenario === 'erase') drafts.set('second', '');
    if (scenario === 'newer import') await attachments.addImage('second', { origin: 'paste', dataUrl: Promise.resolve(image('recent')) });
    drafts.reclaim('second');
    drafts.reclaimAll();
    slow.resolve(image('late'));
    await done;
    tick();
    assert.deepEqual(drafts.attachments('first').map(item => item.id), ['late']);
    const restart = saved();
    if (scenario === 'waiting' || scenario === 'restored') {
      assert.equal(restart.get('new:p'), '/plan newer');
      assert.deepEqual(restart.attachments('new:p'), []);
    } else if (scenario === 'newer import') {
      assert.deepEqual(restart.attachments('new:p').map(item => item.id), ['recent']);
    } else {
      assert.equal(restart.get('new:p'), scenario === 'clear' || scenario === 'settings' ? '' : 'older');
      assert.deepEqual(restart.attachments('new:p').map(item => item.id), ['late']);
    }
  });
}

test('a rejected first send restores its order even if the older import finished while published', async () => {
  const { drafts, attachments, tick, saved } = await projectDrafts();
  const key = drafts.newTaskKey;
  drafts.set('first', 'older');
  const slow = Promise.withResolvers();
  const done = attachments.addImage('first', { origin: 'paste', dataUrl: slow.promise });
  drafts.set('second', '/plan newer');
  const finish = drafts.beginSubmission('second');
  drafts.clearText('second');
  drafts.carry('second', '/plan newer');
  drafts.carry('second');
  drafts.set('second', 'newer', false);
  const sent = drafts.beginSubmission('second');
  drafts.newTaskKey = id => id === 'second' ? undefined : key(id);
  drafts.clearText('second');
  slow.resolve(image('late'));
  await done;
  drafts.newTaskKey = key;
  drafts.reclaim('second');
  drafts.set('second', '/plan newer', false);
  sent();
  finish();
  tick();
  assert.equal(saved().get('new:p'), '/plan newer');
  assert.deepEqual(saved().attachments('new:p'), []);
});

for (const action of ['clearText', 'finish', 'erase']) {
  test(`an emptied attachment list cannot keep a finished New task's edit order (${action})`, async () => {
    const { drafts, tick, saved } = await projectDrafts();
    drafts.set('first', 'older');
    const order = drafts.beginImport();
    drafts.set('second', 'newer');
    drafts.setAttachments('second', [image('removed')]);
    // attachments() exposes the stored list, which a caller can empty in place.
    drafts.attachments('second').pop();
    const finish = action === 'finish' ? drafts.beginSubmission('second') : undefined;
    if (action === 'erase') drafts.set('second', '');
    else drafts.clearText('second');
    finish?.();
    if (action !== 'erase') assert.equal(drafts.has('second'), false);
    drafts.setAttachments('first', [image('late')], true, order);
    tick();
    assert.equal(saved().get('new:p'), 'older');
  });
}

test('binding a New task keeps the image edit order across a late import', async () => {
  const { readFileSync } = await import('node:fs');
  const { stripTypeScriptTypes } = await import('node:module');
  const main = readFileSync(new URL('../src/main.ts', import.meta.url), 'utf8');
  const source = main.slice(main.indexOf('function moveDraftAttachments('), main.indexOf('function abandonPendingDraft('));
  const bind = new Function('state', 'attachments', 'draftWaitingSends', 'deletedSessions', stripTypeScriptTypes(source) + `
    const promptField = () => null, btwDrafts = new Map(), threadPages = new Map(), teams = new Map();
    const pendingDrafts = { parkedDraftFiles: new Map() }, btwPanel = { moveUnlinkedDraft() {} }, voiceDictation = { migrateThread() {} };
    return bindPendingDraft({ id: 'pending' }, { id: 'second' });
  `);
  for (const kind of ['image', 'both', 'text', 'importing', 'command', 'send', 'older']) {
    const { drafts, attachments, tick, saved } = await projectDrafts();
    const state = { drafts, sessions: [{ id: 'pending' }], browserAttachments: new Map(), moodboardAttachments: new Map() };
    drafts.newTaskKey = id => id === 'first' || state.sessions.some(task => task.id === id) ? 'new:p' : undefined;
    const slow = Promise.withResolvers(), next = Promise.withResolvers();
    if (kind === 'older') drafts.set('pending', 'old');
    const done = attachments.addImage('first', { origin: 'paste', dataUrl: slow.promise });
    const text = ['text', 'both', 'command', 'send'].includes(kind) ? 'newer' : '';
    if (text) drafts.set('pending', text);
    const finish = ['command', 'send'].includes(kind) && drafts.beginSubmission('pending');
    if (finish) drafts.clearText('pending');
    if (kind === 'command') drafts.carry('pending', text);
    const adding = ['image', 'both', 'importing'].includes(kind)
      ? attachments.addImage('pending', { origin: 'paste', dataUrl: next.promise }) : undefined;
    next.resolve(image('new'));
    if (kind !== 'importing') await adding;
    const waiting = new Map([['pending', { sessionId: 'pending' }]]);
    assert.ok(bind(state, attachments, waiting, new Set()));
    assert.equal(waiting.get('second').sessionId, 'second');
    await adding;
    slow.resolve(image('late'));
    await done;
    if (kind === 'send') drafts.set('second', text, false);
    tick();
    const restart = saved();
    assert.deepEqual(restart.attachments('new:p').map(a => a.id), kind === 'older' ? ['late'] : adding ? ['new'] : [], kind);
    assert.equal(restart.get('new:p'), text, kind);
    if (kind === 'command') drafts.carry('second');
    if (finish) finish();
    for (const map of [drafts, drafts.latestEdit, drafts.submitting, drafts.claimed, drafts.attached, drafts.carried, drafts.pending]) {
      assert.ok(!map.has('pending'), kind);
    }
    assert.ok(!drafts.submitting.has('second'), kind);
  }
});

for (const scenario of ['image only', 'later typing', 'newer first edit', 'caption']) {
  test(`refused first send restores the latest New task image (${scenario})`, async () => {
    const { drafts, attachments, saved } = await projectDrafts();
    const key = drafts.newTaskKey;
    drafts.set('first', 'older');
    const slow = Promise.withResolvers();
    const done = attachments.addImage('first', { origin: 'paste', dataUrl: slow.promise });
    const caption = scenario === 'caption' ? 'caption' : '';
    if (caption) drafts.set('second', caption);
    await attachments.addImage('second', { origin: 'paste', dataUrl: Promise.resolve(image('recent')) });
    const items = [...attachments.list('second')];
    const finish = drafts.beginSubmission('second');
    drafts.newTaskKey = id => id === 'second' ? undefined : key(id);
    attachments.consume('second', items);
    drafts.clearText('second');
    const firstWins = scenario === 'newer first edit';
    if (firstWins) drafts.set('first', 'edited');
    slow.resolve(image('late'));
    await done;
    drafts.newTaskKey = key;
    drafts.reclaim('second');
    drafts.set('second', caption, false);
    attachments.restore('second', items);
    finish();
    if (scenario === 'later typing') drafts.set('second', 'next');
    drafts.flush();
    const restart = saved();
    assert.equal(restart.get('new:p'), firstWins ? 'edited' : scenario === 'later typing' ? 'next' : caption);
    assert.deepEqual(restart.attachments('new:p').map(item => item.id), [firstWins ? 'late' : 'recent']);
    assert.equal(restart.has('second'), false);
  });
}
