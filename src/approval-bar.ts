import { t } from './i18n.ts';
import './approval-bar.css';
import { escape, icon, morph } from './dom';

/* Pending approvals are a request panel docked in the composer (and in the By the way panel): a header, the request
 * (its full text before its actions when it has detail), and Deny / Approve. Several are grouped under one header that
 * expands to a request each, with Deny all / Approve all. */

/** A request waits on you: the needs-you (amber) tone, on the icon only. Requests carry no risk level to show. */
const MARK = icon('lock', 'approval-mark').replace('<svg ', '<svg data-state-tone="limited" ');

export type PendingApproval = { id: string; text: string };
type ViewedInterval = { start: number; end: number };
type DetailCoverage = { height: number; width: number; intervals: ViewedInterval[] };
type ReviewedRequest = { text: string; complete: boolean; coverage?: DetailCoverage };
export type ApprovalReview = Map<string, ReviewedRequest>;
const scrollTolerance = 4;

export function visualizeHiddenUnicode(text: string): string {
  return text.replace(/[\u0000-\u0008\u000B\u000C\u000E-\u001F\u007F-\u009F\u00AD\u034F\u061C\u115F\u1160\u180E\u200B-\u200F\u2028-\u202E\u2060-\u2064\u2066-\u2069\u3164\uFEFF\uFFA0\u{E0000}-\u{E007F}\u{E0100}-\u{E01EF}]/gu,
    character => `⟦U+${character.codePointAt(0)!.toString(16).toUpperCase().padStart(4, '0')}⟧`);
}

// Keep review identity lossless without putting raw controls in HTML attributes.
const approvalTextKey = (text: string) => encodeURIComponent(JSON.stringify(text));

/** The request's first meaningful line, without Markdown code ticks, for a one-line summary. */
export function approvalSummary(text: string): string {
  const line = visualizeHiddenUnicode(text).split('\n').map(part => part.replace(/`+/g, '').trim()).find(Boolean) ?? t('Approval needed');
  return line.length > 240 ? `${line.slice(0, 240)}…` : line;
}

function actions(id: string, busy: boolean, requiresReview = false): string {
  const disabled = busy ? 'disabled' : '';
  return `<span class="approval-actions"><button type="button" class="ds-btn approval-review-btn" data-action="approval-review" data-request="${escape(id)}" ${disabled}${requiresReview ? '' : ' hidden'}>Scroll to review</button><button type="button" class="ds-btn approval-deny" data-action="approval-deny" data-request="${escape(id)}" ${disabled}>${t("Deny")}</button><button type="button" class="ds-btn-primary approval-allow" data-action="approval-allow" data-request="${escape(id)}" ${busy || requiresReview ? t('disabled') : ''}>${t("Approve")}</button></span>`;
}

function needsFullText(text: string): boolean {
  return text.length > 48 || /[\r\n]/.test(text) || text.trim() !== approvalSummary(text) || /^\s*Allow\b/i.test(text);
}

export function hasReviewedApproval(review: ReviewedRequest | undefined, text: string): boolean {
  return Boolean(review?.complete && review.text === approvalTextKey(text));
}

function row(approval: PendingApproval, busy: boolean, reviewed: boolean): string {
  const id = escape(approval.id);
  const summary = approvalSummary(approval.text);
  const full = needsFullText(approval.text);
  return `<li class="approval-row" data-approval="${id}" data-request-id="${id}" data-id="${id}" data-approval-text="${escape(approvalTextKey(approval.text))}">
    <div class="approval-line"><span class="approval-summary${full ? ' approval-has-detail' : ''}" title="${escape(summary)}">${escape(summary)}</span>${full ? '' : actions(approval.id, busy)}</div>
    ${full ? `<pre class="approval-full" tabindex="0" aria-label="Full approval request"><span>${escape(visualizeHiddenUnicode(approval.text))}</span></pre>
    <div class="approval-line approval-detail-actions">${actions(approval.id, busy, !reviewed)}</div>` : ''}
  </li>`;
}

export function updateApprovalBar(host: HTMLElement, html: string): void {
  if (host.innerHTML === html) return;
  const list = host.querySelector<HTMLElement>('.approval-list');
  const scrollTop = list?.scrollTop ?? 0;
  const listTop = scrollTop ? list!.getBoundingClientRect().top : 0;
  const anchor = scrollTop ? [...list!.children].find(row => row.getBoundingClientRect().bottom > listTop) : undefined;
  const anchorId = anchor?.getAttribute('data-request-id');
  const anchorOffset = anchor ? anchor.getBoundingClientRect().top - listTop : 0;
  const active = document.activeElement;
  const focused = active instanceof HTMLElement && host.contains(active) ? active : null;
  const requestId = focused?.closest<HTMLElement>('[data-request-id]')?.dataset.requestId;
  const action = focused?.dataset.action;
  const control = action ? `[data-action="${CSS.escape(action)}"]` : focused?.matches('.approval-full') ? '.approval-full' : '.approval-list';

  morph(host, html, 7);

  const nextList = host.querySelector<HTMLElement>('.approval-list');
  const request = (id: string) => `[data-request-id="${CSS.escape(id)}"]`;
  if (focused && (document.activeElement !== focused || focused.matches(':disabled'))) {
    const restored = host.querySelector<HTMLElement>(requestId == null ? control : `${request(requestId)} ${control}`);
    const reviewed = action === 'approval-review-all'
      ? host.querySelector<HTMLElement>('.approval-footer [data-action="approval-allow-all"]:enabled') : null;
    const fallback = reviewed ?? host.querySelector<HTMLElement>('.approval-list[tabindex], [data-action="approval-group"]');
    (restored && !restored.matches(':disabled') ? restored : fallback)?.focus({ preventScroll: true });
  }
  if (nextList && list) {
    const nextAnchor = anchorId == null ? null : nextList.querySelector(request(anchorId));
    const nextTop = nextAnchor
      ? nextList.scrollTop + nextAnchor.getBoundingClientRect().top - nextList.getBoundingClientRect().top - anchorOffset
      : scrollTop;
    if (nextList.scrollTop !== nextTop) nextList.scrollTop = nextTop;
  }
}

function addViewedInterval(intervals: ViewedInterval[], start: number, end: number): void {
  let first = 0;
  while (first < intervals.length && intervals[first].end < start - scrollTolerance) first++;
  let last = first;
  while (last < intervals.length && intervals[last].start <= end + scrollTolerance) {
    start = Math.min(start, intervals[last].start);
    end = Math.max(end, intervals[last].end);
    last++;
  }
  intervals.splice(first, last - first, { start, end });
}

function viewedThrough(coverage?: DetailCoverage): number {
  const first = coverage?.intervals[0];
  return first && first.start <= scrollTolerance ? first.end : 0;
}

export function recordVisibleApprovalRows(list: Element, seen: ApprovalReview): void {
  const bounds = list.getBoundingClientRect();
  const top = Math.max(bounds.top, 0), bottom = Math.min(bounds.bottom, window.innerHeight);
  for (const row of list.querySelectorAll<HTMLElement>('[data-request-id]')) {
    const id = row.dataset.requestId!;
    const summary = row.querySelector('.approval-summary');
    const details = row.querySelector<HTMLElement>('.approval-full');
    const text = row.dataset.approvalText;
    if (text === undefined) continue;
    const previous = seen.get(id);
    const sameRequest = previous?.text === text;
    if (sameRequest && previous.complete) {
      if (details) enableReviewedApproval(row);
      continue;
    }
    const title = summary?.getBoundingClientRect();
    if (!sameRequest && !(title?.height && title.top >= top - 1 && title.bottom <= bottom + 1)) continue;
    if (!details) { seen.set(id, { text, complete: true }); continue; }
    const { scrollHeight: height, clientWidth: width, clientHeight } = details;
    const prior = sameRequest ? previous.coverage : undefined;
    const coverage = prior?.height === height && prior.width === width ? prior : { height, width, intervals: [] };
    const detailsBounds = details.getBoundingClientRect();
    if (clientHeight && detailsBounds.top >= top - 2 && detailsBounds.bottom <= bottom + 2) {
      const start = Math.max(0, details.scrollTop);
      addViewedInterval(coverage.intervals, start, Math.min(height, start + clientHeight));
    }
    const through = viewedThrough(coverage);
    const complete = through > 0 && through >= height - scrollTolerance;
    seen.set(id, { text, complete, coverage });
    if (complete) enableReviewedApproval(row);
  }
}

function enableReviewedApproval(row: HTMLElement): void {
  const approve = row.querySelector<HTMLButtonElement>('[data-action="approval-allow"]');
  const deny = row.querySelector<HTMLButtonElement>('[data-action="approval-deny"]');
  const review = row.querySelector<HTMLButtonElement>('[data-action="approval-review"]');
  if (approve && deny && approve.disabled !== deny.disabled) approve.disabled = deny.disabled;
  if (review && !review.hidden) review.hidden = true;
}

export function focusApprovalDetails(details: HTMLElement, review: ReviewedRequest): void {
  details.scrollIntoView({ block: 'nearest' });
  details.focus({ preventScroll: true });
  // A jump to the bottom leaves a gap. Resume at the first gap with a line of overlap.
  const overlap = Math.min(16, Math.floor(details.clientHeight / 2));
  details.scrollTop = Math.max(0, viewedThrough(review.coverage) - overlap);
}

export function approvalBarHtml(approvals: PendingApproval[], options: {
  busy: (id: string) => boolean; expanded: boolean; reviewed: boolean; individualReview?: ApprovalReview;
}): string {
  if (!approvals.length) return '';
  const group = approvals.length > 1;
  const expanded = group && options.expanded;
  const busy = approvals.some(approval => options.busy(approval.id));
  const label = group ? t`${approvals.length} approvals needed` : t('Approval needed');
  const batch = escape(JSON.stringify(approvals.map(approval => approval.id)));
  const review = expanded && !options.reviewed
    ? `<button type="button" class="ds-btn approval-review-btn" data-id="review" data-action="approval-review-all"${busy ? ' disabled' : ''}>Mark ${approvals.length} requests reviewed</button>` : '';
  const bulkActions = `<span class="approval-actions approval-bulk-actions">${review}<button type="button" class="ds-btn approval-deny" data-id="deny-all" data-action="approval-deny-all" ${busy ? t('disabled') : ''}>${t("Deny all")}</button><button type="button" class="ds-btn-primary approval-allow" data-id="allow-all" data-action="approval-allow-all" ${busy || !expanded || !options.reviewed ? t('disabled') : ''}>${t("Approve all")}</button></span>`;
  // Keep the header slot in single mode so expanding a group can keep the focused request node.
  return `<section class="approval-bar${group ? ' is-group' : ''}${expanded ? ' is-expanded' : ''}" role="region" aria-label="${label}" data-approval-ids="${batch}">
    ${group ? `<div class="approval-line approval-group">${MARK}<button type="button" class="approval-summary" data-action="approval-group" aria-expanded="${expanded}"><strong>${label}</strong><span>${escape(approvalSummary(approvals[0].text))}${t` and ${approvals.length - 1} more`}</span>${icon('chevron', 'approval-chevron')}</button>${expanded ? '' : bulkActions}</div>` : `<div class="approval-head">${MARK}<strong>Approval needed</strong></div>`}
    ${!group || expanded ? `<ul class="approval-list"${expanded ? ' tabindex="0" aria-label="Pending approval requests"' : ''}>${approvals.map(approval =>
      row(approval, options.busy(approval.id), hasReviewedApproval(options.individualReview?.get(approval.id), approval.text))).join('')}</ul>` : ''}
    ${expanded ? `<footer class="approval-line approval-footer">${bulkActions}</footer>` : ''}
  </section>`;
}
