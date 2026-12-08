/* Bot thread markers (the failover hold card and model-switch rows), kept apart from bots.ts so a bot thread paints
 * without loading the Bots window and settings (main.ts imports bots.ts only when they open). */
import { escape, icon } from './dom';
import type { Activity, FailoverAsk, ModelNames } from './bots';
import type { ProviderId } from './types';

/** The hold card: Send to {model} / Wait for the reset (Dismiss when no reset time is known), with "Next time, switch without asking" (`data-failover-always`). */
export function failoverCardHtml(ask: FailoverAsk, names: ModelNames = {}): string {
  const harness = names.harness?.(ask.provider) ?? ask.provider;
  const target = names.model?.(ask.target.provider, ask.target.model) ?? ask.target.model;
  const limit = ask.cause === 'limit';
  // Only a known reset time resumes the message; otherwise waiting would never end.
  const waits = limit && Boolean(ask.resetsAt);
  const reset = ask.resetsAt ? new Date(ask.resetsAt).toLocaleString([], { weekday: 'short', hour: 'numeric', minute: '2-digit' }) : '';
  const title = limit ? `${harness} usage limit reached` : `${harness} provider error`;
  const body = waits ? `Your message has not started. Send it to another model now, or wait until ${reset}.` : 'Your message has not started. Send it to another model now, or dismiss this hold and retry manually.';
  return `<section class="bot-failover" role="group" aria-label="${escape(title)}" data-failover-session="${escape(ask.sessionId)}">
    <header><span class="bot-failover-icon">${icon('alert')}</span><strong>${escape(title)}</strong><small>Message on hold</small></header>
    <p>${escape(body)}</p>
    <div class="bot-failover-actions"><button type="button" class="primary-button" data-failover="send">Send to ${escape(target)}</button>
      <button type="button" class="secondary-button" data-failover="wait">${waits ? 'Wait for the reset' : 'Dismiss'}</button></div>
    <label class="bot-failover-always"><input type="checkbox" data-failover-always> Next time, switch without asking</label></section>`;
}

/** A `model-switch` activity (`bot_model_switches`, `bot-model-switch` event) as a centered compact system row. */
export function modelSwitchMarkerHtml(activity: Pick<Activity, 'summary' | 'detail' | 'at'>, names: ModelNames = {}): string {
  const detail = activity.detail as { cause?: string; back?: boolean; provider?: ProviderId; model?: string };
  const model = detail.provider && detail.model ? names.model?.(detail.provider, detail.model) ?? detail.model : '';
  const text = !model ? activity.summary
    : detail.cause === 'limit' ? (detail.back ? `Usage limit ended. Switched back to ${model}.` : `Usage limit reached. Switched to ${model}.`)
    : detail.back ? `Switched back to ${model} after the provider error.` : `Provider error. Switched to ${model}.`;
  return `<div class="model-switch-marker" role="note"><span>${escape(text)}</span><time>${new Date(activity.at).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' })}</time></div>`;
}
