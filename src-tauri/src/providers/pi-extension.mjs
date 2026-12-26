import fs from 'node:fs';
import os from 'node:os';

// PandaCode app tools that only read state or coordinate within the caller's own team
// stay available in Plan mode (matching mcp_host::is_plan_safe_host_tool); Design tools
// pass through to mcp_host where plan_design_tool_policy and live agent checks gate them.
// Every other app tool is blocked in Plan mode.
const PLAN_APP_TOOLS = new Set([
  'pandacode_title',
  // Team coordination tools (TEAM_TOOLS in architect.rs — architect enforces team/role policy).
  'pandacode_dispatch_workers', 'pandacode_route_models', 'pandacode_list_workers', 'pandacode_read_worker',
  'pandacode_followup_worker', 'pandacode_cancel_worker', 'pandacode_finish_team',
  'pandacode_team_directory', 'pandacode_send_team_message', 'pandacode_read_team_mailbox',
  'pandacode_checkpoint_worker', 'pandacode_team_notes', 'pandacode_sub_workers',
  // Read-only host tools.
  'pandacode_list_tasks', 'pandacode_read_task', 'pandacode_search_tasks', 'pandacode_list_projects',
  'pandacode_list_subagents', 'pandacode_list_queue',
  'pandacode_list_local_servers', 'pandacode_list_moodboards', 'pandacode_read_moodboard', 'pandacode_read_moodboard_image',
  'pandacode_code_search', 'pandacode_list_schedules',
  'pandacode_vm_list', 'pandacode_vm_screenshot', 'pandacode_simulator_devices', 'pandacode_simulator_describe',
  'pandacode_simulator_screenshot', 'pandacode_jev_read', 'pandacode_jev_wait', 'pandacode_jev_list', 'pandacode_jev_screenshot',
  'pandacode_jev_assessments', 'pandacode_bot_recall', 'pandacode_bot_list_schedules',
  'pandacode_machine_list', 'pandacode_machine_capabilities', 'pandacode_machine_wait', 'pandacode_machine_read',
  // computer::tools::READ_ONLY: status and snapshot only read; handoff only asks the user.
  'pandacode_computer_status', 'pandacode_computer_snapshot', 'pandacode_computer_handoff',
]);
const DESIGN_APP_TOOLS = new Set([
  'pandacode_design_list', 'pandacode_design_system', 'pandacode_design_write', 'pandacode_design_generate', 'pandacode_design_patch',
  'pandacode_design_inspect', 'pandacode_design_screenshot', 'pandacode_design_comments', 'pandacode_design_resolve',
]);
const READ_TOOLS = new Set(['read', 'grep', 'find', 'ls']);

const PLAIN_DOT_NAMES = new Set(['.github', '.gitignore', '.gitattributes', '.editorconfig']);
const SYSTEM_ROOTS = new Set(['proc', 'sys', 'dev', 'root', 'etc', 'var', 'library', 'private']);
const HOME_PRIVATE = new Set(['library', 'appdata']);
const SENSITIVE_NAMES = new Set([
  'auth.json', 'hosts.yml', 'hosts.yaml', 'kubeconfig', 'login data',
  'cookies', 'cookies.sqlite', 'key4.db', 'logins.json',
]);
const SENSITIVE_PREFIXES = ['id_rsa', 'id_dsa', 'id_ecdsa', 'id_ed25519', 'ai.pandacode'];
const SENSITIVE_CONTAINS = ['credential', 'secret', 'keychain', 'password'];
const SENSITIVE_EXTENSIONS = [
  '.pem', '.key', '.p12', '.pfx', '.keystore', '.jks', '.kdbx', '.gpg', '.asc', '.env', '.ovpn',
];

const PATH_KEYS = new Set([
  'path', 'file_path', 'filePath', 'file', 'dir', 'directory', 'root', 'cwd',
  'workdir', 'working_directory', 'target', 'uri', 'search_path', 'base_dir',
]);
const PATH_ARRAY_KEYS = new Set([
  'paths', 'files', 'file_paths', 'filePaths', 'targets', 'directories',
]);
const GLOB_ARRAY_KEYS = new Set(['include', 'globs']);
const GLOB_KEYS = new Set(['glob', 'file_pattern', 'include_pattern']);
const EVASIVE_GLOB_RE = /[\[\]{}?]/;
const RESTRICTED_FLAG_KEYS = new Set([
  'hidden', 'include_hidden', 'includeHidden', 'no_ignore', 'noIgnore',
  'unrestricted', 'follow', 'follow_symlinks', 'followSymlinks',
]);
const SAFE_NON_PATH_KEYS = new Set([
  'offset', 'limit', 'start_line', 'end_line', 'startLine', 'endLine', 'line_start', 'line_end',
  'context', 'before', 'after', 'case_sensitive', 'caseSensitive', 'ignore_case', 'ignoreCase',
  'literal', 'fixed_strings', 'fixedStrings', 'multiline', 'whole_word', 'wholeWord',
  'max_results', 'maxResults', 'head_limit', 'headLimit', 'max_depth', 'maxDepth', 'depth',
  'recursive', 'type', 'file_type', 'fileType', 'output_mode', 'outputMode',
  'line_numbers', 'show_line_numbers', 'count', 'files_with_matches', 'encoding',
  'max_bytes', 'maxBytes', 'pages', 'view_range', 'viewRange', 'regex', 'query', 'sel', 'range',
]);
const MAX_PATHS = 200;
const MAX_PATH_LEN = 4096;

function splitDrive(normalized) {
  if (normalized.length >= 2 && normalized[1] === ':') {
    const ch = normalized[0];
    if (!/[A-Za-z]/.test(ch)) return { error: true };
    if (normalized.length > 2 && normalized[2] !== '/') return { error: true };
    return { drive: `${ch.toUpperCase()}:`, rest: normalized.slice(2) };
  }
  return null;
}

function buildFsPath(drive, parts) {
  if (drive) {
    return parts.length === 0 ? `${drive}\\` : `${drive}\\${parts.join('\\')}`;
  }
  return `/${parts.join('/')}`;
}

function parseAbsoluteRaw(fsPath) {
  if (typeof fsPath !== 'string' || fsPath.length === 0) return null;
  const stripped = fsPath.startsWith('\\\\?\\') ? fsPath.slice(4) : fsPath;
  const normalized = stripped.replace(/\\/g, '/');
  if (normalized.includes('\0') || normalized.startsWith('//')) return null;
  const parsed = splitDrive(normalized);
  let drive = null;
  let rest = normalized;
  if (parsed) {
    if (parsed.error) return null;
    drive = parsed.drive;
    rest = parsed.rest;
  } else if (!normalized.startsWith('/')) {
    return null;
  }
  const parts = [];
  for (const part of rest.split('/')) {
    if (part === '' || part === '.') continue;
    if (part === '..') parts.pop();
    else parts.push(part);
  }
  return { drive, parts };
}

function normalizeMacPrivateTmp(parts) {
  if (parts.length >= 2 && parts[0].toLowerCase() === 'private' && parts[1].toLowerCase() === 'tmp') {
    return parts.slice(1);
  }
  return parts;
}

function isSensitiveSegment(segment) {
  const name = segment.toLowerCase();
  if (name.startsWith('.') && !PLAIN_DOT_NAMES.has(name)) return true;
  if (SENSITIVE_NAMES.has(name)) return true;
  if (SENSITIVE_PREFIXES.some(prefix => name.startsWith(prefix))) return true;
  if (SENSITIVE_CONTAINS.some(needle => name.includes(needle))) return true;
  if (SENSITIVE_EXTENSIONS.some(ext => name.endsWith(ext))) return true;
  return false;
}

function startsWithParts(haystack, prefix) {
  if (prefix.length > haystack.length) return false;
  for (let i = 0; i < prefix.length; i += 1) {
    if (haystack[i].toLowerCase() !== prefix[i].toLowerCase()) return false;
  }
  return true;
}

function isSafeResolved(resolved, homeParts) {
  const parts = resolved.drive ? resolved.parts : normalizeMacPrivateTmp(resolved.parts);
  if (parts.length > 0 && SYSTEM_ROOTS.has(parts[0].toLowerCase())) return false;
  if (
    homeParts.length > 0
    && startsWithParts(parts, homeParts)
    && parts.length > homeParts.length
    && HOME_PRIVATE.has(parts[homeParts.length].toLowerCase())
  ) {
    return false;
  }
  return !parts.some(isSensitiveSegment);
}

function isWithinCwd(resolved, cwdResolved) {
  if (resolved.drive !== cwdResolved.drive) return false;
  return startsWithParts(resolved.parts, cwdResolved.parts);
}

function canonicalizePath(target, platform, fsOps) {
  if (platform === 'win32' && typeof fsOps.realpathSync.native === 'function') {
    return fsOps.realpathSync.native(target);
  }
  return fsOps.realpathSync(target);
}

function resolveComponentWise(raw, baseResolved, homeDir, { platform = process.platform, fsOps = fs } = {}) {
  if (typeof raw !== 'string' || raw.length === 0 || raw.length > MAX_PATH_LEN) return null;
  const lowered = raw.toLowerCase();
  if (lowered.includes('file://') || lowered.includes('file:/')) return null;
  const normalized = raw.replace(/\\/g, '/');
  if (/[\0$%]/.test(normalized) || normalized.startsWith('//')) return null;

  let drive = null;
  let remainder = '';
  if (normalized === '~' || normalized.startsWith('~/')) {
    if (typeof homeDir !== 'string' || homeDir.length === 0) return null;
    const homeNorm = homeDir.replace(/\\/g, '/');
    const parsedHome = splitDrive(homeNorm);
    if (parsedHome) {
      if (parsedHome.error) return null;
      drive = parsedHome.drive;
      remainder = `${parsedHome.rest}${normalized.slice(1)}`;
    } else if (homeNorm.startsWith('/')) {
      remainder = `${homeNorm}${normalized.slice(1)}`;
    } else {
      return null;
    }
  } else if (normalized.startsWith('~')) {
    return null;
  } else {
    const parsedRaw = splitDrive(normalized);
    if (parsedRaw) {
      if (parsedRaw.error) return null;
      drive = parsedRaw.drive;
      remainder = parsedRaw.rest;
    } else if (normalized.startsWith('/')) {
      remainder = normalized;
    } else {
      drive = baseResolved.drive;
      remainder = `${baseResolved.parts.length ? `/${baseResolved.parts.join('/')}` : ''}/${normalized}`;
    }
  }

  let parts = [];
  const checkDisk = platform === 'win32' || drive === null;
  for (const part of remainder.split('/')) {
    if (part === '' || part === '.') continue;
    if (part === '..') {
      // Every existing component pushed before `..` was already lstat-checked and
      // realpath-resolved on disk, so `..` applies to the real path rather than collapsing symlinks.
      parts.pop();
      continue;
    }
    parts.push(part);
    if (checkDisk) {
      const probe = buildFsPath(drive, parts);
      try {
        const stat = fsOps.lstatSync(probe);
        // On Windows, always canonicalize existing ancestors via native realpath even when
        // isSymbolicLink() is false, so 8.3 short names (`ENV~1`, `GIT~1`, `SECRET~1.JSO`)
        // and NTFS junctions expand to their real long paths before policy checks.
        if (platform === 'win32' || stat.isSymbolicLink()) {
          let real;
          try {
            real = canonicalizePath(probe, platform, fsOps);
          } catch {
            return null;
          }
          const parsed = parseAbsoluteRaw(real);
          if (!parsed) return null;
          drive = parsed.drive;
          parts = parsed.parts;
        }
      } catch (err) {
        if (err && err.code === 'ENOENT') continue;
        if (platform === 'win32' && err && err.code === 'EINVAL' && /[*?[{]/.test(part)) continue;
        return null;
      }
    }
  }
  return { drive, parts };
}

export function isSafePlanReadTool(
  toolName,
  input,
  cwd,
  homeDir = os.homedir(),
  { platform = process.platform, fsOps = fs, additionalDirs = [] } = {},
) {
  if (!READ_TOOLS.has(toolName)) return false;
  if (typeof cwd !== 'string' || cwd.length === 0) return false;
  if (typeof homeDir !== 'string' || homeDir.length === 0) return false;

  let cwdReal;
  try {
    cwdReal = canonicalizePath(cwd, platform, fsOps);
  } catch {
    return false;
  }
  const cwdResolved = parseAbsoluteRaw(cwdReal);
  if (!cwdResolved) return false;

  let homeReal = homeDir;
  try {
    homeReal = canonicalizePath(homeDir, platform, fsOps);
  } catch {}
  const homeResolved = parseAbsoluteRaw(homeReal);
  if (!homeResolved) return false;
  const homeParts = homeResolved.drive
    ? homeResolved.parts
    : normalizeMacPrivateTmp(homeResolved.parts);

  if (!isSafeResolved(cwdResolved, homeParts)) return false;
  if (toolName !== 'read') {
    const cwdNormParts = cwdResolved.drive
      ? cwdResolved.parts
      : normalizeMacPrivateTmp(cwdResolved.parts);
    if (startsWithParts(homeParts, cwdNormParts)) return false;
  }

  const allowedRoots = [cwdResolved];
  if (Array.isArray(additionalDirs)) {
    for (const dir of additionalDirs) {
      if (typeof dir !== 'string' || dir.length === 0) continue;
      let dirReal;
      try {
        dirReal = canonicalizePath(dir, platform, fsOps);
      } catch {
        continue;
      }
      const dirResolved = parseAbsoluteRaw(dirReal);
      if (!dirResolved || !isSafeResolved(dirResolved, homeParts)) continue;
      allowedRoots.push(dirResolved);
    }
  }
  const withinAnyRoot = target => allowedRoots.some(root => isWithinCwd(target, root));

  let args = input;
  if (args === undefined || args === null) {
    if (toolName === 'read') return false;
    args = {};
  }
  if (typeof args !== 'object' || Array.isArray(args)) return false;

  const rawPaths = [];
  const rawGlobs = [];
  for (const [key, val] of Object.entries(args)) {
    if (RESTRICTED_FLAG_KEYS.has(key)) {
      if (val !== null && val !== undefined && val !== false) return false;
      continue;
    }
    if (PATH_KEYS.has(key)) {
      if (val === null || val === undefined) continue;
      if (typeof val !== 'string' || val.length === 0 || val.length > MAX_PATH_LEN) return false;
      rawPaths.push(val);
      continue;
    }
    if (PATH_ARRAY_KEYS.has(key)) {
      if (val === null || val === undefined) continue;
      if (!Array.isArray(val) || val.length > MAX_PATHS) return false;
      for (const item of val) {
        if (typeof item !== 'string' || item.length === 0 || item.length > MAX_PATH_LEN) return false;
        rawPaths.push(item);
      }
      continue;
    }
    if (GLOB_ARRAY_KEYS.has(key)) {
      if (val === null || val === undefined) continue;
      if (!Array.isArray(val) || val.length > MAX_PATHS) return false;
      for (const item of val) {
        if (typeof item !== 'string' || item.length === 0 || item.length > MAX_PATH_LEN) return false;
        rawGlobs.push(item);
      }
      continue;
    }
    if (GLOB_KEYS.has(key)) {
      if (val === null || val === undefined) continue;
      if (typeof val !== 'string' || val.length > MAX_PATH_LEN) return false;
      rawGlobs.push(val);
      continue;
    }
    if (key === 'pattern') {
      if (val === null || val === undefined) continue;
      if (typeof val !== 'string' || val.length > MAX_PATH_LEN) return false;
      if (toolName === 'find' || toolName === 'ls') {
        rawGlobs.push(val);
        continue;
      }
      if (toolName === 'grep') continue;
      return false;
    }
    if (SAFE_NON_PATH_KEYS.has(key)) continue;
    return false;
  }

  if (toolName === 'read' && rawPaths.length === 0) return false;
  if (rawPaths.length > MAX_PATHS) return false;

  const env = { platform, fsOps };
  const searchRoots = [];
  for (const raw of rawPaths) {
    const resolved = resolveComponentWise(raw, cwdResolved, homeReal, env);
    if (!resolved) return false;
    if (!withinAnyRoot(resolved) || !isSafeResolved(resolved, homeParts)) return false;
    if (toolName !== 'read') {
      const resolvedNorm = resolved.drive ? resolved.parts : normalizeMacPrivateTmp(resolved.parts);
      if (startsWithParts(homeParts, resolvedNorm)) return false;
    }
    searchRoots.push(resolved);
  }

  const globRoots = searchRoots.length > 0 ? searchRoots : [cwdResolved];
  for (const pattern of rawGlobs) {
    if (EVASIVE_GLOB_RE.test(pattern)) return false;
    for (const root of globRoots) {
      const resolved = resolveComponentWise(pattern, root, homeReal, env);
      if (!resolved) return false;
      const staticParts = [];
      for (const part of resolved.parts) {
        if (/[*?[{]/.test(part)) break;
        staticParts.push(part);
      }
      const staticResolved = { drive: resolved.drive, parts: staticParts };
      if (
        !withinAnyRoot(resolved)
        || !withinAnyRoot(staticResolved)
        || !isSafeResolved(resolved, homeParts)
        || !isSafeResolved(staticResolved, homeParts)
      ) {
        return false;
      }
      const staticNorm = staticResolved.drive
        ? staticResolved.parts
        : normalizeMacPrivateTmp(staticResolved.parts);
      if (startsWithParts(homeParts, staticNorm)) return false;
    }
  }

  return true;
}

export default async function (pi) {
  // PandaCode writes the config (with the bearer token) to a 0600 file; the environment
  // carries only its path, and the commands Pi runs don't inherit even that.
  const file = process.env.PANDACODE_PI_BRIDGE_FILE;
  delete process.env.PANDACODE_PI_BRIDGE_FILE;
  const config = JSON.parse(fs.readFileSync(file, 'utf8'));
  const request = async (method, params, signal) => {
    const response = await fetch(config.url, {
      method: 'POST',
      signal,
      headers: { 'Content-Type': 'application/json', Authorization: config.authorization },
      body: JSON.stringify({ jsonrpc: '2.0', id: 1, method, params }),
    });
    if (!response.ok) throw new Error('PandaCode tools connection failed.');
    const result = await response.json();
    if (result.error) throw new Error(result.error.message);
    return result.result;
  };
  const tools = config.url ? (await request('tools/list', {})).tools : [];
  const names = new Set(tools.map(tool => tool.name));
  for (const tool of tools) {
    pi.registerTool({
      name: tool.name,
      label: tool.name,
      // omp hides extension tools behind discovery unless they are essential; Pi ignores this.
      loadMode: 'essential',
      description: tool.description,
      parameters: tool.inputSchema,
      async execute(_id, args, signal) {
        const result = await request('tools/call', { name: tool.name, arguments: args }, signal);
        if (result.isError) throw new Error(result.content.filter(item => item.type === 'text').map(item => item.text).join('\n'));
        return result;
      },
    });
  }
  pi.on('session_start', (_event, ctx) => ctx.ui.setStatus('pandacode-bridge', 'ready'));
  pi.on('tool_call', async (event, ctx) => {
    const app = names.has(event.toolName);
    if (app && (PLAN_APP_TOOLS.has(event.toolName) || DESIGN_APP_TOOLS.has(event.toolName))) return;
    if (READ_TOOLS.has(event.toolName)) {
      if (config.mode !== 'plan') return;
      const additionalDirs = Array.isArray(config.additionalDirs) ? config.additionalDirs : [];
      if (isSafePlanReadTool(event.toolName, event.input, config.cwd, undefined, { additionalDirs })) return;
      return { block: true, reason: 'This tool target is unavailable in Plan mode.' };
    }
    if (config.mode === 'plan') return { block: true, reason: 'This tool is unavailable in Plan mode.' };
    if (app) return;
    if (config.mode === 'full') return;
    if (config.mode === 'auto' && ['edit', 'write'].includes(event.toolName)) return;
    try {
      if (await ctx.ui.confirm(`Allow ${event.toolName}?`, JSON.stringify(event.input).slice(0, 4000))) return;
    } catch {}
    return { block: true, reason: 'Declined by the user.' };
  });
}
