import { t } from './i18n.ts';
/** Usage limits hit by a task's run: the composer banner and when a limit counts as current. */
import { escape, icon } from './dom';
import type { Session } from './types';

const time = new Intl.DateTimeFormat(undefined, { hour: 'numeric', minute: '2-digit' });
const day = new Intl.DateTimeFormat(undefined, { weekday: 'short', hour: 'numeric', minute: '2-digit' });

/** A limit is current until its reset passes; one with an unknown reset stays until resolved. */
export function limitActive(task: Pick<Session, 'limitedAt' | 'limitedUntil'>, now = Date.now()): boolean {
  return Boolean(task.limitedAt) && (task.limitedUntil == null || task.limitedUntil > now);
}

export function resetTime(until: number, now = Date.now()): string {
  const sameDay = new Date(until).toDateString() === new Date(now).toDateString();
  return (sameDay ? time : day).format(until);
}

export function resetLabel(until: number | null | undefined, now = Date.now()): string {
  return until ? t`Resets ${resetTime(until, now)}` : t('Reset time not reported');
}

/** Banner above the composer for a limited task that is not running. `alternatives` are the
 *  harness's other named connections, offered as Continue on <name> (never automatic). A `held`
 *  team retries at the reset by itself, so it offers no Resume at reset. */
export function limitBanner(task: Session, now = Date.now(), alternatives: { id: string; name: string }[] = [], held = false): string {
  if (!task.limitedAt) return '';
  const passed = task.limitedUntil != null && task.limitedUntil <= now;
  const status = passed ? t('The usage limit has reset') : t`Usage limit reached · ${resetLabel(task.limitedUntil, now)}`;
  const toggle = task.limitedUntil && !passed && !held
    ? `<label class="limit-resume"><input type="checkbox" class="limit-resume-switch" ${task.resumeAtReset ? 'checked' : ''}><span>${t("Resume at reset")}</span></label>` : '';
  return `<section class="limit-banner" aria-label="${t("Usage limit")}" data-passed="${passed}"><span class="limit-icon" data-state-tone="${passed ? 'ready' : 'limited'}">${icon(passed ? 'check' : 'alert')}</span><span class="limit-status" role="status">${escape(status)}</span>${toggle}
    <button type="button" class="limit-continue ds-btn" data-action="limit-continue">${t("Continue now")}</button>${passed ? '' : alternatives.map(c => `<button type="button" class="limit-continue limit-alt ds-btn" data-action="limit-switch" data-connection="${escape(c.id)}">Continue on ${escape(c.name)}</button>`).join('')}<button type="button" class="icon-button" data-action="limit-dismiss" aria-label="${t("Dismiss usage limit")}" title="${t("Dismiss")}">${icon('close')}</button></section>`;
}
