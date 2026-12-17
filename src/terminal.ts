import { t } from './i18n.ts';
import { paletteTerminal } from './palette';
import { call, subscribe } from './bridge';
import { Terminal } from '@xterm/xterm';
import { FitAddon } from '@xterm/addon-fit';
import { currentTheme } from './theme';
import { textScale } from './ui-size';
import { measureTokenPx } from './css-metrics';
import '@xterm/xterm/css/xterm.css';

export interface TerminalContext {
  projectId: string;
  sessionId?: string;
  harness?: { provider: import('./types').ProviderId; command?: string };
  /** Run a harness's terminal login instead of a shell command (Muse uses the task's executable/environment). */
  loginProvider?: 'muse';
  runScript?: boolean;
  runRequestId?: string;
  /** Attach to a running shell another device opened (PandaConnect) instead of starting one. */
  attachTerminalId?: string;
}

/** A page of `read_terminal_output` (terminal.rs `OutputChunk`). */
interface OutputChunk { data: string; next: number; dropped: number; exited: boolean; exitCode?: number }
type LiveEvent = { terminalId: string; data: string; exit?: boolean; offset?: number };
type LiveHandler = (event: LiveEvent) => void;
interface StartupChunk { seq: number; bytes: Uint8Array; next?: StartupChunk }
interface Startup { first?: StartupChunk; last?: StartupChunk; size: number; exitSeq: number }

/** Register before starting a PTY or reading its replay. Concurrent mounts share
 * even the in-flight subscription, and the last registration owns teardown. */
export function createTerminalDemux(listen: (name: 'terminal-event', handler: LiveHandler) => Promise<() => void>) {
  const live = new Map<string, Set<LiveHandler>>();
  const pending = new Set<() => void>();
  const early = new Map<string, Startup>();
  const encoder = new TextEncoder();
  let seq = 0;
  function buffer({ terminalId, data, exit }: LiveEvent) {
    let tail = early.get(terminalId);
    if (!tail) early.set(terminalId, tail = { size: 0, exitSeq: 0 });
    if (exit) tail.exitSeq = ++seq;
    if (!data) return;
    const chunk = { seq: ++seq, bytes: encoder.encode(data.slice(-65536)) };
    if (tail.last) tail.last.next = chunk;
    else tail.first = chunk;
    tail.last = chunk;
    tail.size += chunk.bytes.length;
    while (tail.size > 65536) {
      const first: StartupChunk = tail.first!;
      let cut = Math.min(first.bytes.length, tail.size - 65536);
      while ((first.bytes[cut] & 192) === 128) cut++;
      tail.size -= cut;
      if (cut === first.bytes.length) tail.first = first.next;
      else first.bytes = first.bytes.subarray(cut);
    }
  }
  let subscription: Promise<() => void> | undefined;
  let generation = 0;

  function ensureTerminalDemux() {
    if (subscription) return subscription;
    const current = ++generation;
    subscription = listen('terminal-event', event => {
      // A native unlisten can finish after a new mount subscribed.
      if (generation !== current) return;
      // Another window can attach before the start IPC returns its PTY ID.
      if (pending.size) buffer(event);
      const handlers = live.get(event.terminalId);
      if (handlers) for (const handle of handlers) handle(event);
    });
    return subscription;
  }

  return async function register(handle: LiveHandler, attachTerminalId?: string) {
    let id = '', disposed = false;
    const startSeq = seq;
    function finish() {
      if (pending.delete(finish) && !pending.size) early.clear();
    }
    const bind = (terminalId: string) => {
      if (disposed || id || !terminalId) throw new Error('Invalid terminal binding');
      const startup = early.get(terminalId);
      finish();
      id = terminalId;
      let handlers = live.get(id);
      if (!handlers) live.set(id, handlers = new Set());
      handlers.add(handle);
      if (startup && (startup.exitSeq > startSeq || (startup.last?.seq ?? 0) > startSeq)) {
        const decoder = new TextDecoder('utf-8', { ignoreBOM: true });
        let data = '';
        for (let chunk = startup.first; chunk; chunk = chunk.next) {
          if (chunk.seq > startSeq) data += decoder.decode(chunk.bytes);
        }
        handle({ terminalId, data, exit: startup.exitSeq > startSeq });
      }
    };
    let unlisten: (() => void) | undefined;
    const dispose = () => {
      if (disposed) return;
      disposed = true;
      finish();
      const handlers = live.get(id);
      handlers?.delete(handle);
      if (!handlers?.size) live.delete(id);
      if (!live.size && !pending.size) {
        subscription = undefined;
        unlisten?.();
      }
    };
    if (attachTerminalId) bind(attachTerminalId);
    else pending.add(finish);
    try {
      unlisten = await ensureTerminalDemux();
      return { bind, dispose };
    } catch (error) { dispose(); throw error; }
  };
}

const registerTerminal = createTerminalDemux(subscribe);
/** Pages read while attaching; the log holds 256 KiB, read in 64 KiB pages. */
const MAX_REPLAY_PAGES = 16;

export interface TerminalActivity { running: boolean; processNames: string[]; uncertain: boolean }
export interface TerminalController {
  readonly terminalId: string;
  readonly exited: boolean;
  dispose(): Promise<void>;
  activity(): Promise<TerminalActivity>;
  focus(): void;
  offerCommand(command?: string): void;
}
interface TerminalPreferences {
  source?: string;
  fontFamily?: string;
  lineHeight?: number;
  cursorStyle?: 'block' | 'bar' | 'underline';
  cursorBlink?: boolean;
  theme?: import('@xterm/xterm').ITheme;
}

function terminalTokenDefaults(host: HTMLElement) {
  const rootStyle = getComputedStyle(document.documentElement);
  const fontFamily = rootStyle.getPropertyValue('--mono').trim() || '"SF Mono", "Cascadia Code", Menlo, monospace';
  const px = measureTokenPx('--mono-size', 12 * textScale(), host);
  const fontSize = Number.isFinite(px) && px > 0 ? Math.round(px * 10) / 10 : 12 * textScale();
  const leading = parseFloat(rootStyle.getPropertyValue('--leading-code'));
  const lineHeight = Number.isFinite(leading) && leading > 0 ? leading : 1.55;
  return { fontFamily, fontSize, lineHeight };
}

export async function mountTerminal(container: HTMLElement, context: TerminalContext, reportError: (error: unknown) => void): Promise<TerminalController> {
  if (context.harness && !context.sessionId) throw new Error(t('Select a task before opening its harness console.'));
  let command = context.harness?.command;
  let commandRevision = 0;
  const validateCommand = (value?: string) => {
    if (value && (!/^\/(?:[\p{L}\p{N}_:.-]+|\?)(?:\s|$)/u.test(value) || value.length > 4096 || /[\u0000-\u001f\u007f]/.test(value))) throw new Error(t('Use a single slash command without control characters.'));
  };
  validateCommand(command);
  const frame = document.createElement('div');
  frame.style.cssText = 'height:100%;min-height:0;display:flex;flex-direction:column;gap:8px';
  const surface = document.createElement('div');
  surface.style.cssText = 'flex:1;min-height:0;overflow:hidden';
  frame.append(surface); container.append(frame);
  let insertButton: HTMLButtonElement | undefined;
  if (context.harness) {
    const controls = document.createElement('div');
    controls.className = 'terminal-harness-controls';
    controls.style.cssText = 'display:flex;align-items:center;gap:12px;flex-wrap:wrap;flex:none';
    const hint = document.createElement('span');
    hint.textContent = context.harness.provider === 'kimi'
      ? t('Uses Kimi’s saved permissions. Review them in the console before pressing Enter.')
      : command ? t('When the console is ready, insert the command and press Enter.') : t('Native harness console. Type a command to continue.');
    hint.style.cssText = 'color:var(--muted);font-size:var(--type-caption);line-height:var(--type-caption-leading);flex:1';
    controls.append(hint);
    insertButton = document.createElement('button');
    insertButton.type = 'button'; insertButton.className = 'secondary-button';
    insertButton.hidden = !command;
    insertButton.textContent = command ? t`Insert ${command.split(/\s/, 1)[0]}` : '';
    insertButton.setAttribute('aria-label', t`Insert ${command ?? ''} in the harness console`);
    insertButton.disabled = true;
    controls.append(insertButton);
    frame.prepend(controls);
  }
  const preferences = await call<TerminalPreferences>('get_terminal_preferences').catch(() => ({} as TerminalPreferences));
  if (preferences.source) container.dataset.terminalSettings = preferences.source;
  const theme = () => ({ ...terminalTheme(), ...paletteTerminal(), ...preferences.theme });
  const defaults = terminalTokenDefaults(surface);
  const terminal = new Terminal({ fontFamily: preferences.fontFamily ? `${JSON.stringify(preferences.fontFamily)}, monospace` : defaults.fontFamily, fontSize: defaults.fontSize, lineHeight: preferences.lineHeight ?? defaults.lineHeight, cursorStyle: preferences.cursorStyle ?? 'block', cursorBlink: preferences.cursorBlink ?? true, scrollback: 1500, minimumContrastRatio: 4.5, theme: theme() });
  const fit = new FitAddon(); terminal.loadAddon(fit); terminal.open(surface);
  if (surface.clientWidth && surface.clientHeight) fit.fit();
  let terminalId = '', exited = false, hasOutput = false, disposed = false, inserted = false;
  // While attaching, live events wait here until the recorded output is replayed.
  let replaying: LiveEvent[] | undefined = context.attachTerminalId ? [] : undefined;
  let replayedUntil = 0;
  const handle = (event: LiveEvent) => {
    if (disposed || exited) return;
    if (replaying) { replaying.push(event); return; }
    let { data, offset } = event;
    if (context.attachTerminalId && offset != null) {
      // Offsets count UTF-8 bytes through the end of a chunk. A page can
      // stop partway through that chunk, including for events arriving late.
      const remaining = offset - replayedUntil;
      if (remaining <= 0) data = '';
      else if (remaining < data.length * 3) {
        if (/[^\x00-\x7f]/.test(data)) {
          const bytes = new TextEncoder().encode(data);
          if (remaining < bytes.length) data = new TextDecoder('utf-8', { ignoreBOM: true }).decode(bytes.subarray(-remaining));
        } else data = data.slice(-remaining);
      }
      replayedUntil = Math.max(replayedUntil, offset);
    }
    if (data) { terminal.write(data); hasOutput = true; }
    if (event.exit) { exited = true; terminal.write(`\r\n\x1b[90m${t('Process exited. Close and reopen the terminal to start again.')}\x1b[0m\r\n`); window.dispatchEvent(new Event('pandacode:terminal-exit')); }
    if (insertButton) insertButton.disabled = !hasOutput || exited || inserted;
  };
  let registration: Awaited<ReturnType<typeof registerTerminal>> | undefined;
  try {
    const { harness, runScript, runRequestId, attachTerminalId, loginProvider, ...workspace } = context;
    registration = await registerTerminal(handle, attachTerminalId);
    if (attachTerminalId) {
      const replayed = await replayOutput(attachTerminalId);
      terminalId = attachTerminalId;
      terminal.write(replayed.data); hasOutput = replayed.data.length > 0;
      replayedUntil = replayed.next;
      const live = replaying ?? []; replaying = undefined;
      for (const event of live) handle(event);
      if (replayed.exited && !exited) handle({ terminalId, data: '', exit: true });
    } else {
      terminalId = await call<string>(runScript ? 'start_run_script_terminal' : harness ? 'start_harness_terminal' : 'start_terminal', { ...workspace, ...(runRequestId ? { requestId: runRequestId } : {}), ...(loginProvider && !harness && !runScript ? { loginProvider } : {}), cols: terminal.cols, rows: terminal.rows, attended: true });
      registration.bind(terminalId);
    }
  } catch (error) { registration?.dispose(); terminal.dispose(); frame.remove(); throw error; }
  const unlisten = registration.dispose;
  if (insertButton) insertButton.addEventListener('click', () => {
    if (exited || disposed || !hasOutput || !command) return;
    const revision = commandRevision, text = command;
    insertButton!.disabled = true; inserted = true;
    // Paste into the visible TUI composer only. Never send Enter automatically:
    // authentication, workspace trust or onboarding may still be on screen.
    void call('write_terminal', { terminalId, data: `\x1b[200~${text}\x1b[201~`, attended: true }).then(() => {
      if (!disposed && revision === commandRevision) { insertButton!.textContent = 'Inserted · press Enter'; focus(); }
    }).catch(error => {
      if (!disposed && revision === commandRevision) { inserted = false; insertButton!.disabled = exited || !hasOutput; }
      reportError(error);
    });
  });
  const refreshTheme = () => { terminal.options.theme = theme(); };
  refreshTheme();
  window.addEventListener('pandacode-theme-change', refreshTheme);
  window.addEventListener('pandacode-palette-change', refreshTheme);
  const input = terminal.onData(data => { if (!exited && !disposed) void call('write_terminal', { terminalId, data, attended: true }).catch(reportError); });
  let resizeFrame = 0;
  const resize = () => { cancelAnimationFrame(resizeFrame); resizeFrame = requestAnimationFrame(() => { if (disposed || !surface.clientWidth || !surface.clientHeight) return; fit.fit(); if (!exited) void call('resize_terminal', { terminalId, cols: terminal.cols, rows: terminal.rows }).catch(reportError); }); };
  const refreshSize = () => {
    const defaults = terminalTokenDefaults(surface);
    terminal.options.fontFamily = preferences.fontFamily ? `${JSON.stringify(preferences.fontFamily)}, monospace` : defaults.fontFamily;
    terminal.options.fontSize = defaults.fontSize;
    terminal.options.lineHeight = preferences.lineHeight ?? defaults.lineHeight;
    resize();
  };
  refreshSize();
  window.addEventListener('pandacode-ui-scale-change', refreshSize);
  const observer = new ResizeObserver(resize);
  observer.observe(surface);
  const focus = () => { if (!disposed && surface.clientWidth && surface.clientHeight) { resize(); terminal.focus(); } };
  focus();
  return { terminalId, get exited() { return exited; }, focus, offerCommand: value => {
    validateCommand(value);
    if (!insertButton || !value) return;
    ++commandRevision; command = value; inserted = false; insertButton.hidden = false;
    insertButton.textContent = t`Insert ${value.split(/\s/, 1)[0]}`;
    insertButton.setAttribute('aria-label', t`Insert ${value} in the harness console`);
    insertButton.disabled = exited || disposed || !hasOutput;
  }, activity: () => exited || disposed ? Promise.resolve({ running: false, processNames: [], uncertain: false }) : call<TerminalActivity>('get_terminal_activity', { terminalId }), dispose: async () => {
    if (disposed) return; disposed = true;
    window.removeEventListener('pandacode-theme-change', refreshTheme); window.removeEventListener('pandacode-palette-change', refreshTheme); window.removeEventListener('pandacode-ui-scale-change', refreshSize); observer.disconnect(); cancelAnimationFrame(resizeFrame); input.dispose(); unlisten(); terminal.dispose(); frame.remove(); await call('close_terminal', { terminalId });
  } };
}

/** The recorded output of a running terminal, read up to its current end. */
async function replayOutput(terminalId: string): Promise<{ data: string; next: number; exited: boolean }> {
  let data = '', next = 0, exited = false;
  for (let page = 0; page < MAX_REPLAY_PAGES; page++) {
    const chunk = await call<OutputChunk>('read_terminal_output', { terminalId, after: next });
    data += chunk.data; next = chunk.next; exited = chunk.exited;
    if (!chunk.data) break;
  }
  return { data, next, exited };
}

function terminalTheme() {
  return currentTheme() === 'dark'
    ? { background: '#191a18', foreground: '#efefeb', cursor: '#ffd43b', cursorAccent: '#191a18', selectionBackground: '#ffd43b40', black: '#32342f', red: '#f28b82', green: '#96ce9a', yellow: '#e8ca70', blue: '#8eb5f2', magenta: '#cda1dc', cyan: '#88cbd1', white: '#d5d6ce', brightBlack: '#96998f', brightRed: '#ffaba3', brightGreen: '#b0e4b3', brightYellow: '#ffe39b', brightBlue: '#accbff', brightMagenta: '#e4bceF', brightCyan: '#a6e6ec', brightWhite: '#f6f6f1' }
    : { background: '#ffffff', foreground: '#242423', cursor: '#8b6c00', cursorAccent: '#ffffff', selectionBackground: '#ffdf7080', black: '#242423', red: '#b03535', green: '#237345', yellow: '#806400', blue: '#305fa2', magenta: '#864788', cyan: '#256e78', white: '#777770', brightBlack: '#656560', brightRed: '#c43b3b', brightGreen: '#27814e', brightYellow: '#907000', brightBlue: '#376db9', brightMagenta: '#98519a', brightCyan: '#297d88', brightWhite: '#999990' };
}
