// Native code runs a web-allowed checkout command (web_server/gate.rs `WEB_CHECKOUT_COMMANDS`,
// `WEB_READ_COMMANDS`, which include the Codex, slash command and model catalog commands), a terminal command (`WEB_TERMINAL_COMMANDS`) and an approval or answer
// (`FAIL_CLOSED_TURN_COMMANDS`) unattended unless its caller sent `attended: true` (fail closed). Only the
// window calls these over IPC, so every src/ invoke of one passes that literal, or goes through a
// listed local wrapper whose own invoke passes it.
import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import test from 'node:test';

/** `file:function` → a wrapper taking the command name as an argument; its body must pass `attended: true`. */
const WRAPPERS = new Set(['src/jj.ts:act', 'src/github-hub.ts:fetch']);

/** `WEB_TURN_COMMANDS` whose handler reads a missing flag as unattended (`lib.rs` `reply_commands`). */
const FAIL_CLOSED_TURN_COMMANDS = ['respond_approval', 'respond_user_input'];

export function commands(rust) {
  return ['WEB_CHECKOUT_COMMANDS', 'WEB_READ_COMMANDS', 'WEB_TERMINAL_COMMANDS', 'WEB_TURN_COMMANDS'].flatMap(list => {
    const body = rust.match(new RegExp(`const ${list}: &\\[&str\\] = &\\[([^\\]]*)\\];`))?.[1];
    assert.ok(body, `${list} is in web_server/gate.rs`);
    const names = [...body.matchAll(/"(\w+)"/g)].map(match => match[1]);
    return list === 'WEB_TURN_COMMANDS' ? names.filter(name => FAIL_CLOSED_TURN_COMMANDS.includes(name)) : names;
  });
}

function files(dir) {
  return readdirSync(dir, { withFileTypes: true }).flatMap(entry => {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) return files(path);
    // Preview mocks stand in for native code; they are not callers.
    return entry.name.endsWith('.ts') && !entry.name.startsWith('preview') ? [path] : [];
  });
}

/** The text from `open` (just inside a bracket) to its matching close. */
function inside(source, open, pair = '()') {
  let depth = 1;
  for (let i = open; i < source.length; i++) {
    if (source[i] === pair[0]) depth++;
    else if (source[i] === pair[1] && --depth === 0) return source.slice(open, i);
  }
  return source.slice(open);
}

/** The call whose parenthesis is open at `at`: its callee name and argument text. */
function enclosingCall(source, at) {
  let depth = 0;
  for (let i = at; i >= 0; i--) {
    if (source[i] === ')') depth++;
    else if (source[i] === '(' && depth-- === 0) {
      const callee = source.slice(0, i).replace(/<[^<>()]*>$/, '').match(/(\w+)$/)?.[1] ?? '';
      return { callee, args: inside(source, i + 1) };
    }
  }
  return { callee: '', args: '' };
}

/** Why each invoke of a listed command in `sources` (path → text) may run unattended. */
export function problems(sources, names, wrappers = WRAPPERS) {
  const found = [];
  const literal = new RegExp(`['"\`](${names.join('|')})['"\`]`, 'g');
  for (const [path, source] of Object.entries(sources)) {
    for (const match of source.matchAll(literal)) {
      const line = source.slice(source.lastIndexOf('\n', match.index) + 1, match.index);
      if (/\/\/|^\s*\/?\*/.test(line)) continue; // A comment names a command without calling it.
      const end = match.index + match[0].length;
      if (/\|\s*$/.test(source.slice(0, match.index)) || /^\s*\|/.test(source.slice(end))) continue; // A union type.
      if (/[!=]==?\s*$/.test(source.slice(0, match.index))) continue; // A comparison (a preview mock), not an invoke.
      const { callee, args } = enclosingCall(source, match.index);
      if (/\battended:\s*true\b/.test(args)) continue;
      if (wrappers.has(`${path}:${callee}`)) {
        const head = source.search(new RegExp(`(?:const|function)\\s+${callee}\\b[^{]*\\{`));
        const body = head < 0 ? '' : inside(source, source.indexOf('{', head) + 1, '{}');
        if (/\battended:\s*true\b/.test(body)) continue;
      }
      found.push(`${path}: ${match[1]} via ${callee || '<none>'}`);
    }
  }
  return found;
}

test('every window invoke of a web checkout, read, terminal or reply command sends `attended: true`', () => {
  const names = commands(readFileSync('src-tauri/src/web_server/gate.rs', 'utf8'));
  assert.ok(names.includes('jj_log') && names.includes('git_status'), 'both lists are read');
  const sources = Object.fromEntries(files('src').map(path => [path, readFileSync(path, 'utf8')]));
  assert.deepEqual(problems(sources, names), []);
  const used = Object.values(sources).join('\n');
  for (const name of FAIL_CLOSED_TURN_COMMANDS) assert.ok(names.includes(name), `${name} is a web turn command`);
  for (const name of ['start_terminal', 'start_harness_terminal', 'write_terminal']) assert.ok(names.includes(name), `${name} is read`);
  for (const name of ['git_branches', 'worktree_status', 'jj_log', 'github_repo_pulls', 'jj_commit', 'write_terminal', 'respond_approval', 'respond_user_input', 'codex_command', 'fork_codex_task', 'archive_codex_task', 'list_slash_commands', 'resolve_slash_command', 'list_provider_models', 'provider_check_connection', 'stop_session', 'delete_session', 'update_session', 'architect_get']) assert.ok(used.includes(`'${name}'`), `${name} is scanned`);
});

test('the scan catches a missing flag, an unlisted wrapper and a wrapper that drops it', () => {
  const names = ['git_branches', 'jj_new'];
  const check = (body, wrappers = new Set()) => problems({ 'src/x.ts': body }, names, wrappers);
  assert.deepEqual(check(`void host.call<BranchList>('git_branches', { sessionId });`), ['src/x.ts: git_branches via call']);
  assert.deepEqual(check(`void host.call<BranchList>('git_branches', { sessionId, attended: false });`), ['src/x.ts: git_branches via call']);
  assert.deepEqual(check(`void host.call<BranchList>('git_branches', {\n  sessionId,\n  attended: true,\n});`), []);
  assert.deepEqual(check(`// 'git_branches' lists branches\ntype C = 'jj_new' | 'other';`), []);
  assert.deepEqual(check(`if (command === 'git_branches') return [];`), [], 'a comparison is not an invoke');
  const wrapper = `const act = async (command: string) => { await call(command, { ...context, attended: true }); };\nvoid act('jj_new');`;
  assert.deepEqual(check(wrapper), ['src/x.ts: jj_new via act'], 'an unlisted wrapper fails');
  assert.deepEqual(check(wrapper, new Set(['src/x.ts:act'])), []);
  assert.deepEqual(check(wrapper.replace(', attended: true', ''), new Set(['src/x.ts:act'])), ['src/x.ts: jj_new via act']);
});
