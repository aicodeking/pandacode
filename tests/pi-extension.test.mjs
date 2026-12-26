import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import extension, { isSafePlanReadTool } from '../src-tauri/src/providers/pi-extension.mjs';

const folder = fs.mkdtempSync(path.join(os.tmpdir(), 'pi-bridge-test-'));
let count = 0;
function bridge(config) {
  const file = path.join(folder, `bridge-${count++}.json`);
  fs.writeFileSync(file, JSON.stringify(config));
  process.env.PANDACODE_PI_BRIDGE_FILE = file;
}

async function permission(mode, toolName, approved = false, { cwd, input } = {}) {
  bridge(cwd === undefined ? { mode } : { mode, cwd });
  let hook;
  let asked = false;
  await extension({ on: (name, handler) => { if (name === 'tool_call') hook = handler; } });
  const result = await hook(
    { toolName, input: input ?? { command: 'echo hello' } },
    { ui: { confirm: async () => { asked = true; return approved; } } },
  );
  return { result, asked };
}

test('Pi standard mode asks before writes and commands; declines block tools', async () => {
  for (const name of ['write', 'edit', 'bash', 'custom']) {
    assert.equal((await permission('ask', name)).result.block, true);
    assert.equal((await permission('ask', name, true)).asked, true);
    assert.equal((await permission('ask', name, true)).result, undefined);
  }
  assert.deepEqual(await permission('ask', 'read'), { result: undefined, asked: false });
});

// On macOS, `os.tmpdir()` lives under `/private/var/folders`, which Plan mode blocks as a
// system root (`/var`, `/private`), whereas `/tmp` (`/private/tmp`) is explicitly normalized.
const TMP_BASE = process.platform === 'darwin' ? '/tmp' : os.tmpdir();

test('Pi plan denies side effects, auto allows file edits, full allows commands', async () => {
  const root = fs.mkdtempSync(path.join(TMP_BASE, 'pandacode-pi-ext-'));
  const cwd = path.join(root, 'project');
  fs.mkdirSync(path.join(cwd, 'src'), { recursive: true });
  fs.writeFileSync(path.join(cwd, 'src', 'app.js'), 'export const ok = true;\n');
  try {
    for (const name of ['write', 'edit', 'bash', 'custom']) {
      assert.deepEqual(await permission('plan', name, false, { cwd }), { result: { block: true, reason: 'This tool is unavailable in Plan mode.' }, asked: false });
    }
    const safeReads = [
      ['read', { path: 'src/app.js' }],
      ['grep', { pattern: 'ok', path: 'src' }],
      ['find', { pattern: '*.js', path: 'src' }],
      ['ls', { path: 'src' }],
    ];
    for (const [name, input] of safeReads) {
      assert.equal((await permission('plan', name, false, { cwd, input })).result, undefined, `plan ${name} in cwd`);
    }
    assert.equal((await permission('auto', 'edit')).asked, false);
    assert.equal((await permission('auto', 'bash')).result.block, true);
    assert.equal((await permission('full', 'bash')).asked, false);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test('Pi plan blocks missing cwd, outside-cwd, symlink+.., sensitive files, evasive globs, and unknown flags', async () => {
  const root = fs.mkdtempSync(path.join(TMP_BASE, 'pandacode-pi-plan-sec-'));
  const cwd = path.join(root, 'project');
  const outside = path.join(root, 'outside');
  const outsideSub = path.join(outside, 'sub');
  fs.mkdirSync(path.join(cwd, 'src'), { recursive: true });
  fs.mkdirSync(outsideSub, { recursive: true });
  fs.writeFileSync(path.join(cwd, 'src', 'app.js'), 'ok\n');
  fs.writeFileSync(path.join(outside, 'secret.txt'), 'secret\n');
  fs.writeFileSync(path.join(outside, 'plain.txt'), 'plain\n');
  if (process.platform !== 'win32') {
    fs.symlinkSync(outsideSub, path.join(cwd, 'link'));
    fs.symlinkSync(path.join(outside, 'missing'), path.join(cwd, 'dangling'));
  }
  try {
    // 1. Missing or invalid cwd blocks every read tool in Plan mode.
    for (const [name, input] of [
      ['read', { path: 'src/app.js' }],
      ['grep', { pattern: 'ok', path: 'src' }],
      ['find', { pattern: '*.js', path: 'src' }],
      ['ls', { path: 'src' }],
    ]) {
      assert.equal((await permission('plan', name, false, { input })).result?.block, true, `missing cwd ${name}`);
      assert.equal((await permission('plan', name, false, { cwd: '', input })).result?.block, true, `empty cwd ${name}`);
    }

    // 2. Outside-cwd paths are blocked across read/grep/find/ls.
    for (const badPath of ['../outside/plain.txt', path.join(outside, 'plain.txt')]) {
      assert.equal((await permission('plan', 'read', false, { cwd, input: { path: badPath } })).result?.block, true, `outside read ${badPath}`);
      assert.equal((await permission('plan', 'grep', false, { cwd, input: { pattern: 'x', path: badPath } })).result?.block, true, `outside grep ${badPath}`);
      assert.equal((await permission('plan', 'find', false, { cwd, input: { path: badPath } })).result?.block, true, `outside find ${badPath}`);
      assert.equal((await permission('plan', 'ls', false, { cwd, input: { path: badPath } })).result?.block, true, `outside ls ${badPath}`);
    }

    // 3. Symlink + `..` traversal and dangling symlinks are blocked.
    if (process.platform !== 'win32') {
      for (const badPath of ['link/../secret.txt', 'link/../plain.txt', 'link/../nonexistent.txt', 'dangling/../app.js']) {
        assert.equal((await permission('plan', 'read', false, { cwd, input: { path: badPath } })).result?.block, true, `symlink read ${badPath}`);
        assert.equal((await permission('plan', 'grep', false, { cwd, input: { pattern: 'x', path: badPath } })).result?.block, true, `symlink grep ${badPath}`);
      }
    }

    // 4. Sensitive files (`.env`, `prod.env`, `~/.ssh/id_rsa`) are blocked.
    for (const secret of ['.env', 'src/.env', 'prod.env', '~/.ssh/id_rsa']) {
      assert.equal((await permission('plan', 'read', false, { cwd, input: { path: secret } })).result?.block, true, `secret read ${secret}`);
      assert.equal((await permission('plan', 'grep', false, { cwd, input: { pattern: 'x', path: secret } })).result?.block, true, `secret grep ${secret}`);
    }

    // 5. Evasive character-class / brace / `?` globs are blocked.
    for (const evasive of ['[.]env', '[.]git/config', '*.p[e]m', 'id_rs[a]*', '*credentia[l]*', '{.env,src}', '.?nv']) {
      assert.equal((await permission('plan', 'find', false, { cwd, input: { pattern: evasive } })).result?.block, true, `find pattern ${evasive}`);
      assert.equal((await permission('plan', 'ls', false, { cwd, input: { pattern: evasive } })).result?.block, true, `ls pattern ${evasive}`);
      assert.equal((await permission('plan', 'grep', false, { cwd, input: { pattern: 'x', glob: evasive } })).result?.block, true, `grep glob ${evasive}`);
      assert.equal((await permission('plan', 'grep', false, { cwd, input: { pattern: 'x', globs: [evasive] } })).result?.block, true, `grep globs ${evasive}`);
      assert.equal((await permission('plan', 'grep', false, { cwd, input: { pattern: 'x', include: [evasive] } })).result?.block, true, `grep include ${evasive}`);
    }

    // 6. Unknown boolean/numeric flags (e.g. `dot: true`) and restricted flags are blocked.
    for (const flag of [
      { dot: true },
      { all: true },
      { respectGitignore: false },
      { gitignore: false },
      { dereference: true },
      { followRedirects: true },
      { includeCredentials: true },
      { unknownLimit: 50 },
      { hidden: true },
      { no_ignore: true },
    ]) {
      assert.equal((await permission('plan', 'read', false, { cwd, input: { path: 'src/app.js', ...flag } })).result?.block, true, `read flag ${JSON.stringify(flag)}`);
      assert.equal((await permission('plan', 'grep', false, { cwd, input: { pattern: 'ok', path: 'src', ...flag } })).result?.block, true, `grep flag ${JSON.stringify(flag)}`);
      assert.equal((await permission('plan', 'find', false, { cwd, input: { pattern: '*.js', path: 'src', ...flag } })).result?.block, true, `find flag ${JSON.stringify(flag)}`);
    }
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test('Pi blocks tools when permission UI fails', async () => {
  bridge({ mode: 'ask' });
  let hook;
  await extension({ on: (name, handler) => { if (name === 'tool_call') hook = handler; } });
  const result = await hook({ toolName: 'bash', input: {} }, { ui: { confirm: () => { throw new Error('Disconnected'); } } });
  assert.equal(result.block, true);
});

test('Pi app tools use authenticated MCP and report tool failures', async () => {
  const { createServer } = await import('node:http');
  const requests = [];
  const server = createServer(async (req, res) => {
    let body = '';
    for await (const chunk of req) body += chunk;
    const request = JSON.parse(body);
    requests.push({ request, auth: req.headers.authorization });
    const result = request.method === 'tools/list'
      ? { tools: [{ name: 'pandacode_test', description: 'Test tool.', inputSchema: { type: 'object', properties: {} } }] }
      : { content: [{ type: 'text', text: 'Host failure' }], isError: true };
    res.setHeader('Content-Type', 'application/json');
    res.end(JSON.stringify({ jsonrpc: '2.0', id: 1, result }));
  });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  try {
    bridge({ mode: 'ask', url: `http://127.0.0.1:${server.address().port}/mcp`, authorization: 'Bearer test' });
    let tool;
    await extension({ registerTool: spec => { tool = spec; }, on: () => {} });
    assert.equal(tool.name, 'pandacode_test');
    await assert.rejects(tool.execute('id', {}), /Host failure/);
    assert.deepEqual(requests.map(item => item.request.method), ['tools/list', 'tools/call']);
    assert.ok(requests.every(item => item.auth === 'Bearer test'));
  } finally {
    server.closeAllConnections();
    await new Promise(resolve => server.close(resolve));
  }
});

test('Pi reads the bridge only from the file, never a token in the environment', async () => {
  delete process.env.PANDACODE_PI_BRIDGE_FILE;
  process.env.PANDACODE_PI_BRIDGE = JSON.stringify({ mode: 'full' });
  try {
    await assert.rejects(extension({ on: () => {} }));
  } finally {
    delete process.env.PANDACODE_PI_BRIDGE;
  }
});

test('Pi removes the bridge file path from the environment before any request', async () => {
  bridge({ mode: 'ask', url: 'http://127.0.0.1:9/mcp', authorization: 'Bearer secret' });
  let seen;
  const fetch = globalThis.fetch;
  globalThis.fetch = async () => { seen = process.env.PANDACODE_PI_BRIDGE_FILE; throw new Error('offline'); };
  try {
    await assert.rejects(extension({ registerTool: () => {}, on: () => {} }), /offline/);
  } finally {
    globalThis.fetch = fetch;
  }
  assert.equal(seen, undefined);
  assert.equal(process.env.PANDACODE_PI_BRIDGE_FILE, undefined);
});

test('Pi plan mode delegates team and design tools to mcp_host while blocking other mutating app tools', async () => {
  const TEAM_TOOLS = [
    'pandacode_dispatch_workers', 'pandacode_route_models', 'pandacode_list_workers', 'pandacode_read_worker',
    'pandacode_followup_worker', 'pandacode_cancel_worker', 'pandacode_finish_team',
    'pandacode_team_directory', 'pandacode_send_team_message', 'pandacode_read_team_mailbox',
    'pandacode_checkpoint_worker', 'pandacode_team_notes', 'pandacode_sub_workers',
  ];
  const DESIGN_TOOLS = [
    'pandacode_design_list', 'pandacode_design_system', 'pandacode_design_write', 'pandacode_design_generate', 'pandacode_design_patch',
    'pandacode_design_inspect', 'pandacode_design_screenshot', 'pandacode_design_comments', 'pandacode_design_resolve',
  ];
  const BLOCKED_IN_PLAN = [
    'pandacode_schedule_wakeup', 'pandacode_schedule_message', 'pandacode_create_task',
    'pandacode_vm_exec', 'pandacode_bot_remember', 'pandacode_run_project',
  ];
  const ALL_TOOLS = [...TEAM_TOOLS, ...DESIGN_TOOLS, ...BLOCKED_IN_PLAN, 'pandacode_list_tasks'];
  const fetch = globalThis.fetch;
  globalThis.fetch = async () => ({ ok: true, json: async () => ({ result: { tools: ALL_TOOLS.map(name => ({ name, inputSchema: {} })) } }) });
  try {
    for (const mode of ['plan', 'ask', 'auto', 'full']) {
      bridge({ mode, url: 'http://127.0.0.1:9/mcp', authorization: 'Bearer test' });
      let hook;
      await extension({ registerTool: () => {}, on: (name, handler) => { if (name === 'tool_call') hook = handler; } });
      const ui = { confirm: async () => { throw new Error('app tools must not prompt here'); } };
      for (const toolName of [...TEAM_TOOLS, ...DESIGN_TOOLS, 'pandacode_list_tasks']) {
        assert.equal(await hook({ toolName, input: {} }, { ui }), undefined, `${mode} ${toolName} should pass to mcp_host`);
      }
      for (const toolName of BLOCKED_IN_PLAN) {
        const result = await hook({ toolName, input: {} }, { ui });
        assert.equal(result?.block === true, mode === 'plan', `${mode} ${toolName}`);
      }
    }
    // Allowlisted names that PandaCode did not register (e.g. a user MCP tool) are never trusted.
    bridge({ mode: 'plan' });
    let hook;
    await extension({ on: (name, handler) => { if (name === 'tool_call') hook = handler; } });
    for (const unregistered of ['pandacode_list_tasks', 'pandacode_dispatch_workers', 'pandacode_design_write']) {
      assert.equal((await hook({ toolName: unregistered, input: {} }, {})).block, true, `unregistered ${unregistered}`);
    }
  } finally {
    globalThis.fetch = fetch;
  }
});

test('Pi plan mode allows expanded read-only PLAN_APP_TOOLS aligned with mcp_host::is_plan_safe_host_tool', async () => {
  const EXPANDED_READ_ONLY = [
    'pandacode_list_schedules',
    'pandacode_jev_wait',
    'pandacode_machine_list',
    'pandacode_machine_capabilities',
    'pandacode_machine_wait',
    'pandacode_machine_read',
    'pandacode_bot_recall',
    'pandacode_bot_list_schedules',
  ];
  const fetch = globalThis.fetch;
  globalThis.fetch = async () => ({
    ok: true,
    json: async () => ({ result: { tools: EXPANDED_READ_ONLY.map(name => ({ name, inputSchema: {} })) } }),
  });
  try {
    bridge({ mode: 'plan', url: 'http://127.0.0.1:9/mcp', authorization: 'Bearer test' });
    let hook;
    await extension({ registerTool: () => {}, on: (name, handler) => { if (name === 'tool_call') hook = handler; } });
    const ui = { confirm: async () => { throw new Error('app tools must not prompt here'); } };
    for (const toolName of EXPANDED_READ_ONLY) {
      assert.equal(await hook({ toolName, input: {} }, { ui }), undefined, `plan ${toolName} should pass to mcp_host`);
    }
  } finally {
    globalThis.fetch = fetch;
  }
});

test('Pi plan mode allows exactly the computer tools tools.rs marks read-only', async () => {
  const rust = fs.readFileSync(new URL('../src-tauri/src/computer/tools.rs', import.meta.url), 'utf8');
  const readOnly = [...rust.match(/pub const READ_ONLY: \[&str; \d+\] = \[([^\]]*)\]/)[1].matchAll(/"([^"]+)"/g)].map(m => m[1]);
  assert.ok(readOnly.includes('pandacode_computer_snapshot'), readOnly.join());
  const names = [...readOnly, 'pandacode_computer_act', 'pandacode_computer_launch'];
  const fetch = globalThis.fetch;
  globalThis.fetch = async () => ({ ok: true, json: async () => ({ result: { tools: names.map(name => ({ name, inputSchema: {} })) } }) });
  try {
    bridge({ mode: 'plan', url: 'http://127.0.0.1:9/mcp', authorization: 'Bearer test' });
    let hook;
    await extension({ registerTool: () => {}, on: (name, handler) => { if (name === 'tool_call') hook = handler; } });
    for (const toolName of names) {
      const result = await hook({ toolName, input: {} }, { ui: {} });
      assert.equal(result?.block === true, !readOnly.includes(toolName), toolName);
    }
  } finally {
    globalThis.fetch = fetch;
  }
});

test('Pi plan mode blocks Windows 8.3 short names resolving to sensitive files or outside cwd', () => {
  const realMap = new Map([
    ['c:\\users', 'C:\\Users'],
    ['c:\\users\\me', 'C:\\Users\\Me'],
    ['c:\\users\\me\\proje~1', 'C:\\Users\\Me\\project'],
    ['c:\\users\\me\\project', 'C:\\Users\\Me\\project'],
    ['c:\\users\\me\\project\\src', 'C:\\Users\\Me\\project\\src'],
    ['c:\\users\\me\\project\\src\\app.js', 'C:\\Users\\Me\\project\\src\\app.js'],
    ['c:\\users\\me\\project\\env~1', 'C:\\Users\\Me\\project\\.env'],
    ['c:\\users\\me\\project\\git~1', 'C:\\Users\\Me\\project\\.git'],
    ['c:\\users\\me\\project\\.git\\config', 'C:\\Users\\Me\\project\\.git\\config'],
    ['c:\\users\\me\\project\\secret~1.jso', 'C:\\Users\\Me\\project\\secrets.json'],
    ['c:\\users\\me\\project\\out~1', 'C:\\Users\\Me\\outside'],
    ['c:\\users\\me\\outside\\plain.txt', 'C:\\Users\\Me\\outside\\plain.txt'],
  ]);

  const realpathSync = (p) => {
    const mapped = realMap.get(p.toLowerCase());
    if (!mapped) {
      const err = new Error(`ENOENT: ${p}`);
      err.code = 'ENOENT';
      throw err;
    }
    return mapped;
  };
  let nativeCalls = 0;
  realpathSync.native = (p) => {
    nativeCalls += 1;
    return realpathSync(p);
  };
  const fsOps = {
    lstatSync: (p) => {
      if (!realMap.has(p.toLowerCase())) {
        const err = new Error(`ENOENT: ${p}`);
        err.code = 'ENOENT';
        throw err;
      }
      // Windows 8.3 short names and some reparse points report isSymbolicLink() === false.
      return { isSymbolicLink: () => false };
    },
    realpathSync,
  };

  const env = { platform: 'win32', fsOps };
  const cwdShort = 'C:\\Users\\Me\\PROJE~1';
  const home = 'C:\\Users\\Me';

  // Safe file inside short-named cwd expands cleanly and is allowed.
  assert.equal(isSafePlanReadTool('read', { path: 'src\\app.js' }, cwdShort, home, env), true);
  assert.ok(nativeCalls > 0, 'win32 must use fs.realpathSync.native when available');

  // 8.3 short names resolving to `.env`, `.git/config`, `secrets.json`, and outside cwd are blocked.
  for (const bad of ['ENV~1', 'GIT~1/config', 'GIT~1\\config', 'GIT~1/nonexistent', 'SECRET~1.JSO', 'OUT~1/plain.txt']) {
    assert.equal(isSafePlanReadTool('read', { path: bad }, cwdShort, home, env), false, `read ${bad}`);
    assert.equal(isSafePlanReadTool('grep', { pattern: 'x', path: bad }, cwdShort, home, env), false, `grep ${bad}`);
  }
  assert.equal(isSafePlanReadTool('ls', { path: 'GIT~1' }, cwdShort, home, env), false);
  assert.equal(isSafePlanReadTool('find', { pattern: '*.txt', path: 'OUT~1' }, cwdShort, home, env), false);
});

test('isSafePlanReadTool resolves relative paths strictly against primary cwd even with additionalDirs', () => {
  const base = fs.mkdtempSync(path.join('/tmp', 'pandacode-pi-dirs-'));
  try {
    const home = path.join(base, 'home');
    const primary = path.join(base, 'primary');
    const extra = path.join(base, 'extra');
    const outside = path.join(base, 'outside');
    for (const dir of [home, primary, extra, outside]) fs.mkdirSync(dir, { recursive: true });
    fs.writeFileSync(path.join(outside, 'secret.txt'), 'secret');
    fs.writeFileSync(path.join(extra, 'alias.txt'), 'benign');
    fs.writeFileSync(path.join(extra, 'ok.txt'), 'ok');
    fs.symlinkSync(path.join(outside, 'secret.txt'), path.join(primary, 'alias.txt'));

    assert.equal(
      isSafePlanReadTool('read', { path: 'alias.txt' }, primary, home, { additionalDirs: [extra] }),
      false,
    );
    assert.equal(
      isSafePlanReadTool('read', { path: path.join(extra, 'ok.txt') }, primary, home, { additionalDirs: [extra] }),
      true,
    );
    assert.equal(
      isSafePlanReadTool('grep', { pattern: 'foo' }, base, home, { additionalDirs: [extra] }),
      false,
    );
    // Additional dir at or above $HOME must be rejected for grep/find/ls even with no glob.
    for (const tool of ['grep', 'find', 'ls']) {
      assert.equal(
        isSafePlanReadTool(tool, { path: base }, primary, home, { additionalDirs: [base] }),
        false,
        `${tool} targeting ancestor of home via additionalDirs must be blocked`,
      );
    }
  } finally {
    fs.rmSync(base, { recursive: true, force: true });
  }
});
