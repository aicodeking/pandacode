import type { ComputerTraceHelpers } from './tool-trace-pandacode-catalog.ts';
import type { Fields } from './tool-trace.ts';
import type { Out, Row, Spec } from './tool-trace-pandacode-parts.ts';
import type { ComputerOutcome, ComputerRules } from './tool-trace-errors.ts';

/* Rows and cards for host computer use (pandacode_computer_*), kept off the startup bundle: main.ts and the launcher load
   this module and hand `computerTrace` to the catalog (useComputerTrace), which until then reads a call by its catalog
   verbs only. It imports nothing at run time, so loading it never splits the shared trace modules into another chunk:
   the catalog passes in the helpers it needs. Pure and escaped. */
/** macOS's answer when an isolated agent reaches a protected folder. Native reports `isolationActive` (macOS only,
 *  Isolate agents on) and `forcedIsolation` (macOS only, computer use on: work not started at this Mac launches isolated)
 *  in `computer_status`; computer-busy.ts keeps these flags in step with it, so the hint never shows on Linux, in a VM
 *  or with both off. */
const NOT_PERMITTED = /Operation not permitted/;
/** A protected folder named in the output; a folder name must end its path segment (`Documents-old` misses). */
const PROTECTED_PATH = /(?:~|\$HOME|\$\{HOME\}|\/Users\/[^/\s]+)\/(?:Documents|Desktop|Downloads)(?=[/\s'"`:]|$)/;
/** A process that can't read its own working directory (`getcwd: …`, git's `Unable to read current working directory`):
 *  how a run whose project lives in a protected folder fails when the render doesn't know the run's project path. */
const CWD_FAILURE = /getcwd|current working directory/i;
/** The run's project or worktree path inside a protected folder. */
const PROTECTED_ROOT = /^(?:~|\/Users\/[^/]+)\/(?:Documents|Desktop|Downloads)(?:\/|$)/;
export const ISOLATION_HINT = 'Isolate agents is on, so macOS blocks agents from ~/Documents, ~/Desktop and ~/Downloads. Move the project out of them, or turn it off in Settings → Computer use → Isolate agents.';
export const FORCED_ISOLATION_HINT = 'If this run came from a schedule, bot, Connect, web tab, agent or board Start, computer use runs it isolated, and macOS blocks it from ~/Documents, ~/Desktop and ~/Downloads. Move the project out of them.';
let isolationActive = false, forcedIsolation = false;
export function setIsolationActive(on: boolean, forced = false): void { isolationActive = on; forcedIsolation = forced; }
/** Either hint shows only when the failure is about a protected folder, so a SIP or TCC refusal elsewhere at this
 *  Mac stays quiet: the output names one or can't read its working directory, or the run's project (`projectPath`)
 *  lives in one. A known path only adds cases: a worker's or subagent's row may come from another worktree. */
function isolationNote(output: string, projectPath?: string): string {
  const head = output.slice(0, 4000);
  const protectedRun = PROTECTED_PATH.test(head) || CWD_FAILURE.test(head) || (!!projectPath && PROTECTED_ROOT.test(projectPath));
  const hint = !protectedRun ? '' : isolationActive ? ISOLATION_HINT : forcedIsolation ? FORCED_ISOLATION_HINT : '';
  return hint && NOT_PERMITTED.test(head) ? `<p class="tool-trace-note tool-trace-isolation-hint">${hint}</p>` : '';
}

/** The `pandacode_computer_*` tool under any harness's name (`mcp__pandacode__pandacode_computer_act`). */
const COMPUTER_TOOL = /pandacode_computer_/;
const OUTCOME_LEAD = /^\s*(?:<tool_use_error>\s*)?(?:Error:\s*)?(Refused|Denied|Not done): /;
const OUTCOME_PREFIX = /^(?:Error:\s*)?(?:Refused|Denied|Not done):\s*/;
/** Computer use's trace rules (tool-trace-errors.ts `computer`, registered by useComputerTrace): the outcome a failed
 *  computer call leads with, its prefix stripped from a reason, the Isolate agents hint under a failed call's error, and
 *  which calls return an image. */
export const computerRules: ComputerRules = {
  outcome: (status, output, name) => status === 'failed' && name !== undefined && COMPUTER_TOOL.test(name)
    ? OUTCOME_LEAD.exec(output)?.[1] as ComputerOutcome | undefined : undefined,
  strip: (text, name) => name === undefined || COMPUTER_TOOL.test(name) ? text.replace(OUTCOME_PREFIX, '') : text,
  isolationHint: isolationNote,
  screenshot: computerScreenshot,
};

/** Its catalog entries (tool-trace-pandacode-catalog.ts), built over the catalog's helpers. */
export function computerTrace(helpers: ComputerTraceHelpers): Record<string, Spec> {
  const { escape, clip, excerptCard, field, ROW_TEXT, firstSentence, refusalReason, count, isObj, objects, point } = helpers;
  /** The app a computer call targets: the input's app, else the name the result reports. */
  function computerApp(f: Fields, o: Out): string {
    const asked = field(f, 'app', 'appName', 'name', 'bundleId');
    if (asked) return asked;
    const app = o.obj.app;
    return typeof app === 'string' ? app : isObj(app) ? field(app, 'name', 'bundleId') : '';
  }
  const COMPUTER_VERBS: Record<string, [string, string]> = {
    click: ['Clicking', 'Clicked'], press: ['Pressing', 'Pressed'], double_click: ['Double-clicking', 'Double-clicked'], right_click: ['Right-clicking', 'Right-clicked'],
    back_click: ['Clicking Back', 'Clicked Back'], forward_click: ['Clicking Forward', 'Clicked Forward'],
    type: ['Typing', 'Typed'], paste: ['Pasting', 'Pasted'], select: ['Selecting', 'Selected'], select_text: ['Selecting text', 'Selected text'],
    set_value: ['Setting', 'Set'], focus: ['Focusing', 'Focused'], perform: ['Performing', 'Performed'], wait: ['Waiting', 'Waited'],
    key: ['Pressing', 'Pressed'], hotkey: ['Pressing', 'Pressed'], scroll: ['Scrolling', 'Scrolled'], drag: ['Dragging', 'Dragged'], hover: ['Hovering over', 'Hovered over'],
    menu: ['Choosing', 'Chose'], hold: ['Holding', 'Held'], mouse_down: ['Pressing the mouse', 'Pressed the mouse'],
    mouse_up: ['Releasing the mouse', 'Released the mouse'],
  };
  /** `down 5`, `up 3, right 2`: native scroll is in lines, positive dy toward the end. */
  function scrollAmount(step: Fields): string {
    const part = (value: unknown, plus: string, minus: string) => {
      const n = Number(value);
      return Number.isFinite(n) && n !== 0 ? `${n > 0 ? plus : minus} ${Math.abs(n)}` : '';
    };
    return [part(step.dy, 'down', 'up'), part(step.dx, 'right', 'left')].filter(Boolean).join(', ') || field(step, 'direction');
  }
  /** An element's label, else its ref (`element e12`), else window points. */
  function computerTarget(step: Fields): string {
    const named = clip(field(step, 'label', 'title', 'element', 'ref', 'target'), ROW_TEXT);
    return /^e\d+$/.test(named) ? `element ${named}` : named || point(step);
  }
  /** Clicks name their button and count: a `count: 2` right click reads as a double click, like the pointer would.
   *  The back and forward mouse buttons always name themselves (`Clicked Back at …`). */
  function clickKind(step: Fields): string {
    const button = field(step, 'button');
    if (button === 'back' || button === 'forward') return `${button}_click`;
    if (Number(step.count) === 2) return 'double_click';
    return button === 'right' ? 'right_click' : 'click';
  }
  /** A value the harness or agent masked: a `redacted`/`secret` flag, or text that is only a mask (`[redacted]`, `••••`, `****`). */
  const redacted = (step: Fields) => step.redacted === true || step.secret === true || /^(\[redacted\]|<redacted>|[•*●]+)$/i.test(field(step, 'text', 'value').trim());
  /** One step's verbs and object: `Clicked Save`, `Typed “hello”`, `Pressed cmd+s`. */
  function computerStep(step: Fields): Row {
    const raw = field(step, 'type').toLowerCase();
    const act = raw === 'click' ? clickKind(step) : raw;
    const verbs = COMPUTER_VERBS[act] ?? (act ? [`Running ${act}`, `Ran ${act}`] as [string, string] : undefined);
    const typed = clip(field(step, 'text', 'value'), ROW_TEXT);
    const target = computerTarget(step);
    // Typed, pasted and set text reads as itself, except a redacted one (a secret the harness masked), which names only the field.
    if (act === 'type' || act === 'paste') return { verbs, object: typed && !redacted(step) ? `“${typed}”` : target };
    if (act === 'set_value') return { verbs, object: typed && !redacted(step) ? [target, `to “${typed}”`].filter(Boolean).join(' ') : target };
    if (act === 'key' || act === 'hotkey') return { verbs, object: field(step, 'keys', 'key', 'combo'), mono: true };
    if (act === 'scroll') return { verbs, object: [scrollAmount(step), target && `at ${target}`].filter(Boolean).join(' ') };
    if (act === 'menu') return { verbs, object: clip((Array.isArray(step.path) ? step.path : []).map(String).join(' › '), ROW_TEXT) };
    if (act === 'select' && typed) return { verbs, object: `“${typed}”` };
    if (act === 'select_text') return { verbs, object: target && `at ${target}` };
    if (act === 'perform') return { verbs, object: [field(step, 'name'), target && `on ${target}`].filter(Boolean).join(' '), mono: true };
    if (act === 'wait') return { verbs, object: Number(step.ms) > 0 ? `${Number(step.ms)} ms` : '' };
    if (act === 'hold') return { verbs, object: [field(step, 'key', 'keys'), Number(step.ms) > 0 ? `for ${Number(step.ms)} ms` : ''].filter(Boolean).join(' ') };
    if ((act === 'mouse_down' || act === 'mouse_up' || act === 'back_click' || act === 'forward_click') && target) return { verbs, object: `at ${target}` };
    if (act === 'drag' && Array.isArray(step.path)) return { verbs, object: `${step.path.length} points` };
    if (act === 'drag') return { verbs, object: [isObj(step.from) ? computerTarget(step.from) : '', isObj(step.to) ? computerTarget(step.to) : ''].filter(Boolean).join(' → ') };
    return { verbs, object: target };
  }
  /** The batch a computer_act call carries. */
  const computerSteps = (f: Fields): Fields[] => objects(f.actions);
  /** Snapshot and act text (tree, diff, step log); an image result shows as an image, not text. */
  const computerCard = (_: Fields, o: Out): string => o.json ? '' : excerptCard(o.text);
  /** Native's handoff result when the user did not finish or stopped (contract: the `Not done: ` prefix); '' otherwise. */
  const NOT_DONE = /^\s*Not done:\s*/;
  /** Its first sentence only: the rest (`Call pandacode_computer_handoff again…`) is for the agent. */
  const handoffNotDone = (o: Out): string => NOT_DONE.test(o.text) ? firstSentence(o.text.replace(NOT_DONE, '')) || 'Not done.' : '';
  /** Native's handoff results (src-tauri/src/computer/handoff.rs `result`) are written for the agent; the row says what
   *  happened in the person's words, and the card keeps native's text. */
  const HANDOFF_OUTCOMES: [RegExp, string][] = [
    [/^\s*User finished\b/i, 'You handed back'],
    [/^\s*Not done:\s*User did not finish\b/i, 'You couldn’t finish'],
    [/^\s*Not done:\s*User has not finished yet\b/i, 'Timed out'],
    [/^\s*Not done:\s*User stopped\b/i, 'Stopped'],
  ];
  /** `You couldn’t finish: Sign in` (what was asked after the outcome); any other not-done result (cancelled, taken
   *  over) reads `Not done: <why>`, with what was asked as its note; still waiting, `Asking you to take over: Sign in`. */
  function computerHandoffRow(f: Fields, o: Out): Row {
    const asked = clip(field(f, 'reason'), ROW_TEXT);
    const outcome = HANDOFF_OUTCOMES.find(([pattern]) => pattern.test(o.text))?.[1];
    if (outcome) return asked ? { verbs: [`${outcome}:`, `${outcome}:`], object: asked } : { verbs: [outcome, outcome] };
    const notDone = handoffNotDone(o);
    if (notDone) return { verbs: ['Not done:', 'Not done:'], object: clip(notDone, ROW_TEXT), ...(asked ? { note: asked } : {}) };
    return asked ? { verbs: ['Asking you to take over:', 'Asked you to take over:'], object: asked } : {};
  }
  /** The handoff's answer; a not-done one is a quiet note without its prefix, never an error. */
  const computerHandoffCard = (_: Fields, o: Out): string => {
    const notDone = handoffNotDone(o);
    return notDone ? `<p class="tool-trace-note is-blocked">${escape(clip(notDone, 400))}</p>` : excerptCard(o.text);
  };
  /** A refusal in a result the harness still called completed: a leading prefix (contract-r12 errors lead with it), or
   *  defensively a step line of the log (`Action 1 failed: Refused: …`). A failed one is classified by tool-trace-errors.
   *  Any other prefixed line (`Refused: … so no screenshot.` after a successful batch) is only a note. */
  const ACT_REFUSED_LEAD = /^\s*(?:<tool_use_error>\s*)?(?:Error:\s*)?((Refused|Denied|Not done): [^\n]*)/;
  const ACT_REFUSED_STEP = /^Action \d+ failed: ((Refused|Denied|Not done): .*)$/m;
  /** A collapsed row shows the reason's first sentence, clipped to about a line. */
  const ACT_REASON = 120;
  const ACT_NOTE = /^(?:Refused|Denied|Not done): .*$/m;
  /** `Refused: <why> (in Safari)`: both tenses lead with the outcome; a failed row is described in the present tense and
   *  keeps this verb (tool-trace.ts). `steps` also reads a refused step line of an act log. */
  function computerRefusedRow(o: Out, where: string, tool: string, steps = false): Row | undefined {
    const refused = ACT_REFUSED_LEAD.exec(o.text) ?? (steps ? ACT_REFUSED_STEP.exec(o.text) : null);
    if (!refused) return undefined;
    return { verbs: [`${refused[2]}:`, `${refused[2]}:`], object: [clip(refusalReason(refused[1], tool), ACT_REASON), where && `(${where})`].filter(Boolean).join(' ') };
  }
  /** `Read Safari`; a refused read reads `Refused: <why> (in Keychain Access)`. */
  function computerSnapshotRow(f: Fields, o: Out): Row {
    const app = clip(computerApp(f, o), 40);
    return computerRefusedRow(o, app && `in ${app}`, 'pandacode_computer_snapshot') ?? { object: app || 'an app' };
  }
  /** `Clicked Save in TextEdit`; a batch reads `Ran 3 actions in TextEdit`; a refused one reads `Refused: <why> (in Safari)`,
   *  never what it meant to do. */
  function computerActRow(f: Fields, o: Out): Row {
    const steps = computerSteps(f), app = computerApp(f, o);
    const where = app ? `in ${clip(app, 40)}` : '';
    const refused = computerRefusedRow(o, where, 'pandacode_computer_act', true);
    if (refused) return refused;
    const trailing = ACT_NOTE.exec(o.text)?.[0];
    const note = trailing ? { note: trailing } : {};
    if (steps.length === 1) {
      const step = computerStep(steps[0]);
      return { ...step, object: [step.object, where].filter(Boolean).join(' '), mono: step.mono && !where, ...note };
    }
    return { verbs: ['Running', 'Ran'], object: [steps.length ? count(steps.length, 'action') : 'actions', where].filter(Boolean).join(' '), ...note };
  }
  const COMPUTER_APP_VERBS: Record<string, [string, string]> = {
    launch: ['Opening', 'Opened'], open: ['Opening', 'Opened'], activate: ['Bringing forward', 'Brought forward'], quit: ['Quitting', 'Quit'], hide: ['Hiding', 'Hid'],
  };
  /** `Listed apps · 12 apps`, `Opened TextEdit`, `Quit Notes`. */
  function computerAppRow(f: Fields, o: Out): Row {
    const act = field(f, 'action').toLowerCase();
    if (!act || act === 'list') {
      // Native returns a bare array of apps.
      const apps = objects(Array.isArray(o.json) ? o.json : o.obj.apps).length;
      return { verbs: ['Listing apps', 'Listed apps'], object: apps ? `· ${count(apps, 'app')}` : '' };
    }
    const app = clip(computerApp(f, o), 40);
    const refused = computerRefusedRow(o, app && `in ${app}`, 'pandacode_computer_app');
    if (refused) return refused;
    return { verbs: COMPUTER_APP_VERBS[act], object: clip(computerApp(f, o), 40) || 'an app' };
  }

  return {
    computer_status: { family: 'computer', icon: 'monitor', verbs: ['Checking computer use', 'Checked computer use'] },
    computer_snapshot: { family: 'computer', icon: 'monitor', verbs: ['Reading', 'Read'], row: computerSnapshotRow, card: computerCard },
    computer_act: { family: 'computer', icon: 'monitor', verbs: ['Acting', 'Acted'], row: computerActRow, card: computerCard },
    computer_app: { family: 'computer', icon: 'monitor', verbs: ['Managing', 'Managed'], row: computerAppRow },
    computer_handoff: { family: 'computer', icon: 'monitor', verbs: ['Asking you to take over', 'Asked you to take over'], row: computerHandoffRow, card: computerHandoffCard },
  };
}

/** Group summaries (tool-trace-summary.ts): the family's noun, the handoff's own, and the family as a repeat. */
export const computerNouns = {
  family: ['Using', 'Used', 'the computer', 'the computer'] as [string, string, string, string],
  handoff: ['Asking', 'Asked', '', 'you to take over'] as [string, string, string, string],
  repeated: 'the computer',
};
/** A computer snapshot is a text tree unless it asked for a screenshot; an act batch is an image only with `screenshot: true`. */
function computerScreenshot(own: string, input: Fields): boolean {
  if (own === 'computer_act') return input.screenshot === true;
  return own === 'computer_snapshot' && /^(?:screenshot|both)$/.test(String(input.mode ?? ''));
}
