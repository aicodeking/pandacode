import { t } from './i18n.ts';
import type { ToolActivity } from './types';
import { escape, icon } from './dom.ts';
import { machineResult, pandacodeTool } from './tool-trace-pandacode.ts';
import {
  PARTIAL, describeTool, groupTallies, toolBlocked, toolFailed, summarizeGroup, summaryIcons, toolPreview, traceIcon, traceRowHtml,
} from './tool-trace.ts';

const MAX_CONTENT = 100_000;
const MAX_DETAIL = 20_000;
const MAX_LABEL = 256;
const MAX_ID = 512;

/** Read the versioned record without treating arbitrary JSON or older labels as a tool. */
export function decodeToolActivity(content: string): ToolActivity | undefined {
  if (content.length > MAX_CONTENT || !content.trimStart().startsWith('{')) return;
  try {
    const value: unknown = JSON.parse(content);
    if (!value || typeof value !== 'object' || Array.isArray(value)) return;
    const record = value as Record<string, unknown>;
    if (record.type !== 'tool_activity' || record.version !== 1
      || typeof record.id !== 'string' || record.id.length > MAX_ID
      || typeof record.name !== 'string' || record.name.length > MAX_LABEL
      || (record.status !== 'running' && record.status !== 'completed' && record.status !== 'failed')
      || typeof record.input !== 'string' || record.input.length > MAX_DETAIL
      || typeof record.output !== 'string' || record.output.length > MAX_DETAIL) return;
    return { id: record.id, name: record.name, status: record.status, input: record.input, output: record.output,
      ...(typeof record.outputDeferred === 'boolean' && { outputDeferred: record.outputDeferred }),
      ...(typeof record.outputBytes === 'number' && { outputBytes: record.outputBytes }) };
  } catch {
    return;
  }
}

function bounded(value: string, limit = MAX_DETAIL): string {
  if (value.length <= limit) return value;
  const last = value.charCodeAt(limit - 1);
  if (last >= 0xd800 && last <= 0xdbff) limit--;
  return value.slice(0, limit) + t('\n[Display truncated]');
}

function section(kind: 'input' | 'output', content: string, limit?: number): string {
  const label = kind === 'input' ? t('Input') : t('Output');
  return `<section class="tool-activity-section" data-tool-section="${kind}"><h4>${label}</h4><pre tabindex="0" aria-label="${t`Tool ${kind}`}">${escape(bounded(content, limit))}</pre></section>`;
}

/** The row's verb already says a call is running or done; a note appears only when nothing else would explain an empty body. */
function toolNote(tool: ToolActivity): string {
  if (tool.output.trim()) return '';
  const note = tool.status === 'running' ? tool.input.trim() ? '' : t('Waiting for tool details…')
    : tool.status === 'failed' ? t('No output was recorded.') : '';
  return note ? `<p class="tool-activity-note">${note}</p>` : '';
}

const RAW_LABEL = t('Raw input and output');
const CODE_ICON = '<svg class="icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.65" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m8 7-5 5 5 5m8-10 5 5-5 5M13.5 4l-3 16"/></svg>';

/** The recorded input/output: behind a quiet `</>` button in the card's corner only when the card leaves something out; with no card they show open. */
function rawRecord(tool: ToolActivity, preview: string, limit?: number): string {
  // A running call without a card has nothing to show yet, and a PandaCode row with no card and no output already says it all.
  if (!limit && (preview ? !preview.includes(PARTIAL) : tool.status === 'running' || pandacodeTool(tool.name) && !tool.output.trim())) return '';
  const sections = (tool.input.trim() ? section('input', tool.input) : '') + (tool.output.trim() ? section('output', tool.output, limit) : '');
  return sections ? `<details class="tool-trace-raw"${preview ? '' : ' open'}><summary aria-label="${RAW_LABEL}">${CODE_ICON}</summary><div class="tool-trace-raw-body">${sections}</div></details>` : '';
}

/** The row's status as it reads, not as recorded: a search that exited 1 having found nothing is `completed`, a command
 *  that exited nonzero is `failed`. A refusal keeps `failed` (its own `data-tool-blocked` styles draw it quiet). */
function outcomeStatus(status: ToolActivity['status'], failed: boolean, blocked: boolean): ToolActivity['status'] {
  return status === 'running' ? status : failed || blocked ? 'failed' : 'completed';
}

/** The open thread's project or worktree path (main.ts), which decides the forced isolation hint on a failed card. */
let tracePath: () => string | undefined = () => undefined;
export function setTracePath(fn: () => string | undefined): void { tracePath = fn; }

/** Caller owns the stable key and restores native details.open when replacing activity rows. `lazyBody` (the tool's
 *  message id) leaves a disclosure's body empty, marked `data-tool-body`, for the caller to fill when it opens. */
export function renderToolActivity(content: string | ToolActivity, key: string, lazyBody?: string, id = lazyBody, outputLimit?: number): string {
  const tool = typeof content === 'string' ? decodeToolActivity(content) : content;
  const message = id ? ` data-tool-msg-id="${escape(id)}"` : '';
  if (!tool) return renderLegacyTool(content as string, key, lazyBody, message);
  const named = { ...tool, name: tool.name.slice(0, MAX_LABEL) };
  const trace = describeTool(named);
  // A call the harness refused is quiet, not a failure: it keeps its own icon and reads `Blocked: …`.
  const blocked = toolBlocked(named);
  const failed = toolFailed(named) && !blocked;
  const lead = icon(failed ? 'alert' : traceIcon(trace), 'tool-trace-icon');
  const preview = toolPreview(named, tracePath());
  const visible = preview.replace(/<!--trace-[a-z]+-->/g, '');
  // The card and its raw `</>` toggle share a frame so the toggle can sit in the card's corner.
  const body = visible ? `<div class="tool-trace-frame">${visible}${rawRecord(tool, preview, outputLimit)}</div>${toolNote(tool)}` : toolNote(tool) + rawRecord(tool, preview, outputLimit);
  const family = trace.family ? ` data-tool-family="${escape(trace.family)}"` : '';
  const states = (failed ? ' data-tool-failed' : '') + (blocked ? ' data-tool-blocked' : '') + (trace.interrupted ? ' data-tool-interrupted' : '') + (trace.quiet ? ' data-tool-quiet' : '');
  const attrs = `data-tool-key="${escape(key)}" data-tool-status="${outcomeStatus(tool.status, failed, blocked)}" data-tool-kind="${trace.kind}"${family} data-tool-name="${escape(named.name)}"${states}`;
  // A launched machine thread is named on the row, so the transcript can group launches into one card.
  const thread = tool.status === 'completed' && tool.name.endsWith('machine_launch') ? machineResult(tool.output).thread : undefined;
  // The call's own description (Claude's Bash `description`) is the whole row's tooltip.
  const title = trace.title ? ` title="${escape(trace.title)}"` : '';
  // Nothing beyond the row: a plain line, not an empty disclosure.
  if (!body && !tool.outputDeferred) return `<div class="tool-activity tool-trace" ${attrs} data-static><div class="tool-trace-summary"${title}>${lead}${traceRowHtml(trace)}</div></div>`;
  return `<details class="tool-activity tool-trace" ${attrs}${message}${thread ? ` data-machine-thread="${escape(thread)}"` : ''}><summary${title}>${lead}${traceRowHtml(trace)}${icon('chevron', 'tool-trace-chevron')}</summary>${lazyBody === undefined ? `<div class="tool-activity-body">${visible ? body : `<div class="tool-trace-frame">${body}</div>`}</div>` : emptyBody(lazyBody)}</details>`;
}

const emptyBody = (id: string): string => `<div class="tool-activity-body" data-tool-body="${escape(id)}"></div>`;

function renderLegacyTool(content: string, key: string, lazyBody: string | undefined, message: string): string {
  const text = bounded(content).trim();
  const newline = text.indexOf('\n');
  const name = bounded(newline < 0 ? text : text.slice(0, newline), MAX_LABEL) || t('Tool activity');
  const remainder = newline < 0 ? '' : text.slice(newline + 1).trim();
  const body = remainder
    ? `<pre class="tool-activity-legacy-body" tabindex="0" aria-label="Recorded tool details">${escape(remainder)}</pre>`
    : '<p class="tool-activity-note">Details were not recorded for this earlier tool call.</p>';
  return `<details class="tool-activity" data-tool-key="${escape(key)}"${message}><summary>${icon('terminal')}<span class="tool-activity-name">${escape(name)}</span>${icon('chevron')}</summary>${lazyBody === undefined ? `<div class="tool-activity-body">${body}</div>` : emptyBody(lazyBody)}</details>`;
}

/** Generic status messages are plain rows, not empty expandable tool calls. */
export function renderToolStatus(content: string): string {
  return `<div class="tool-activity-status-row">${icon('terminal')}<span>${escape(bounded(content))}</span></div>`;
}

export type ToolRun<T> = { kind: 'tools'; key: string; items: T[] } | { kind: 'message'; item: T };

/** Narration/status rows are boundaries; each group keeps its first call's stable key. */
export function groupToolRuns<T>(entries: T[], toolKey: (entry: T) => string | undefined): ToolRun<T>[] {
  const runs: ToolRun<T>[] = [];
  for (const entry of entries) {
    const key = toolKey(entry);
    if (key === undefined) { runs.push({ kind: 'message', item: entry }); continue; }
    const previous = runs[runs.length - 1];
    if (previous?.kind === 'tools' && previous.items.length < 5) previous.items.push(entry);
    else runs.push({ kind: 'tools', key, items: [entry] });
  }
  return runs;
}

/** The folded header's mark stack: brand logos for MCP servers, line icons otherwise. */
export function toolStackHtml(tools: (ToolActivity | undefined)[]): string {
  return `<span class="tool-trace-stack" aria-hidden="true">${summaryIcons(tools).join('')}</span>`;
}

/** Only failures read as a failure; refusals and interruptions are quiet. */
const TALLY_TONES: Record<string, string> = { running: 'is-running', failed: 'has-failure' };

/** `lazy` draws each tool's body empty (see renderToolActivity), keyed by its entry's `id`. */
export function renderToolGroup(entries: { key: string; content: string | ToolActivity; id?: string }[], expanded = false, live = false, lazy = false): string {
  if (!entries.length) return '';
  const tools = entries.map(entry => typeof entry.content === 'string' ? decodeToolActivity(entry.content) : entry.content);
  const running = tools.some(tool => tool?.status === 'running');
  const summary = summarizeGroup(tools, { live });
  const failed = summary.failed > 0 || Boolean(summary.allFailed) || Boolean(summary.editsFailed);
  const stack = toolStackHtml(tools);
  const status = groupTallies(summary).map(([count, word]) => `<span class="tool-group-status ${TALLY_TONES[word] ?? 'is-blocked'}"> · ${count} ${word}</span>`).join('');
  const sentence = summary.sentence;
  return `<details class="tool-group" data-tool-group-key="${escape('group:' + entries[0].key)}"${running ? ' data-running' : ''}${expanded ? ' open' : ''}><summary class="tool-group-summary">${failed ? icon('alert') : ''}<span class="tool-group-label">${escape(sentence)}</span>${stack}${status}${icon('chevron')}</summary><div class="tool-group-body">${entries.map(entry => renderToolActivity(entry.content, entry.key, lazy ? entry.id ?? '' : undefined, entry.id)).join('')}</div></details>`;
}
