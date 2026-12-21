import { t } from './i18n.ts';
import type { Project, Session, TaskStage } from './types';
import { button, escape, icon } from './dom';
import { providerLogo } from './provider-logos';
import { linkChip } from './github-links';
import { projectTitle } from './project-title';
import './task-board.css';

export { TASK_DESCRIPTION_PREVIEW_LENGTH } from './types';
export const stageNames: Record<TaskStage, string> = { pending: t('Pending'), in_progress: t('In progress'), review: t('Review'), completed: t('Settled') };
/** Archived tasks (older data, mirrors) count as settled: there is no archive any more. */
export function taskStage(task: Session): TaskStage {
  if (task.archived) return 'completed';
  return task.taskStage ?? (['running', 'waiting', 'interrupted'].includes(task.status) ? 'in_progress' : task.lastResponseAt ? 'review' : 'pending');
}
function patch(target: HTMLElement, markup: string): void {
  if (target.dataset.markup === markup) return;
  const focused = target.contains(document.activeElement) ? document.activeElement as HTMLElement : null;
  const selector = focused?.dataset.id
    ? `[data-id="${CSS.escape(focused.dataset.id)}"][data-action="${CSS.escape(focused.dataset.action ?? '')}"]`
    : focused?.dataset.action
      ? `[data-action="${CSS.escape(focused.dataset.action)}"]`
      : '';
  target.innerHTML = markup; target.dataset.markup = markup;
  if (selector) target.querySelector<HTMLElement>(selector)?.focus({ preventScroll: true });
}
/** What a card says about needing you, in the sidebar's words: approval, answer, failed, limited, or an unread dot. */
export interface BoardSignal { status: string; statusLabel: string; word: string; unread: boolean }
export function renderTaskBoard(host: HTMLElement, tasks: Session[], projects: Project[], selectedId: string, filter: string, running: (id: string) => boolean, importable = false, signal?: (task: Session) => BoardSignal): void {
  if (!host.childElementCount) host.innerHTML = `<header class="board-heading"><div class="board-project-heading"><span class="board-eyebrow">${icon('bamboo')}${t("Project board")}</span><h1><button id="board-project-filter" class="board-project-filter" data-action="filter-projects" aria-label="${t("Filter projects")}" aria-haspopup="dialog" aria-expanded="false"><span></span>${icon('down')}</button></h1></div><div class="board-heading-actions">${button('add-project', t('Open project'), 'folderPlus')}<button class="secondary-button board-import" data-action="board-import" aria-haspopup="dialog" hidden>${icon('download')}${t("Import from GitHub")}</button><button class="primary-button" data-action="board-add">${icon('plus')}${t("Add task")}</button></div></header><div class="board-columns">${Object.entries(stageNames).map(([stage, label]) => `<section class="board-column" data-stage="${stage}" aria-label="${label}"><header><span class="stage-dot"></span><h2>${label}</h2><span class="board-count"></span>${stage === 'pending' ? button('board-add', t('Add pending task'), 'plus') : ''}</header><div class="board-cards"></div></section>`).join('')}</div>`;
  const title = (projectTitle(projects.find(p => p.id === filter)) || t('All projects'));
  host.querySelector('.board-project-filter>span')!.textContent = title;
  host.querySelector('h1')!.setAttribute('aria-label', title);
  host.querySelector<HTMLElement>('.board-import')!.hidden = !importable;
  const visible = tasks.filter(s => (!filter || s.projectId === filter));
  for (const stage of Object.keys(stageNames) as TaskStage[]) {
    const column = host.querySelector<HTMLElement>(`[data-stage="${stage}"]`)!;
    const cards = visible.filter(s => taskStage(s) === stage).sort((a, b) => b.updatedAt - a.updatedAt);
    column.querySelector('.board-count')!.textContent = String(cards.length);
    patch(column.querySelector('.board-cards')!, cards.map(s => {
      const active = running(s.id);
      const project = projects.find(p => p.id === s.projectId);
      const links = [s.issue, s.pullRequest].filter(Boolean).map(link => linkChip(link!)).join('');
      const needs = signal?.(s);
      const mark = needs?.word ? `<span class="board-state" data-state="${needs.status}">${escape(needs.word)}</span>` : needs?.unread ? '<span class="board-state" data-state="unread"></span>' : '';
      const about = needs?.word ? needs.statusLabel : needs?.unread ? 'Unread' : '';
      return `<article class="board-card ${s.id === selectedId ? 'selected' : ''}" data-task-id="${escape(s.id)}"><button class="board-card-open" data-action="board-open" data-id="${escape(s.id)}" aria-label="Open task: ${escape(s.title)}"${about ? ` aria-description="${escape(about)}"` : ''} ${s.id === selectedId ? 'aria-current="true"' : ''}><strong>${escape(s.title)}</strong>${s.taskDescription ? `<span class="board-card-description">${escape(s.taskDescription.slice(0, 240))}</span>` : ''}<span class="board-card-meta">${providerLogo(s.provider)}<span>${escape(projectTitle(project) || t('Project'))}</span>${s.worktreePath ? `<span title="Worktree${s.worktreeBranch ? ` · ${escape(s.worktreeBranch)}` : ''}">${icon(t('worktree'))}</span>` : ''}${active && !needs?.word ? `<span class="board-running" title="${t("Agent working")}" aria-label="${t("Agent working")}"></span>` : ''}${mark}</span></button>${links ? `<div class="board-card-links">${links}</div>` : ''}${(stage === 'pending' || stage === 'in_progress' && !active) ? `<button class="board-card-start" data-action="board-start" data-id="${escape(s.id)}" aria-label="Start task: ${escape(s.title)}">${icon('play')}${stage === 'pending' ? t('Start') : t('Retry')}</button>` : ''}</article>`;
    }).join('') || `<div class="board-empty">${({ pending: t('Ideas waiting to begin'), in_progress: t('Work happens here'), review: t('Ready for your feedback'), completed: t('Settled and done') })[stage]}</div>`);
  }
}
export function renderTaskDetails(host: HTMLElement, task: Session | undefined, project: Project | undefined, running: boolean, loading = false, hydratingDescription = false, descriptionError = ''): void {
  if (!task) { delete host.dataset.detailTaskId; delete host.dataset.detailShell; patch(host, ''); return; }
  const stage = taskStage(task);
  const action = loading ? `<span>${t('Loading task details…')}</span>` : stage === 'completed' ? `<button class="secondary-button" data-action="board-reopen">${t('Reopen task')}</button>` : running ? `<span class="board-detail-working"><span class="board-running"></span>${t('Agent working')}</span>` : stage === 'review' ? '<button class="primary-button" data-action="board-complete">'+icon('check')+'Settle</button>' : '<button class="primary-button" data-action="board-start" aria-label="Start task">'+icon('play')+(stage === 'pending' ? t('Start task') : t('Retry task'))+'</button>';
  const links = [task.issue, task.pullRequest].filter(Boolean).map(link => linkChip(link!)).join('');
  const shell = `<header class="task-detail-toolbar"><span class="task-stage" data-stage="${stage}"><span class="stage-dot"></span>${stageNames[stage]}</span><span class="task-detail-actions">${button('board-edit', 'Edit task details', 'edit', '', running || loading ? t('disabled') : '')}${button('board-close', 'Close task details', 'close')}</span></header><div class="task-detail-summary"><h1>${escape(task.title)}</h1><div class="task-detail-project">${icon(task.worktreePath ? t('worktree') : t('folder'))}${escape(projectTitle(project) || t('Project'))}<span>·</span>${providerLogo(task.provider)}<span>${({claude:'Claude Code',codex:'Codex',kimi:'Kimi Code',opencode:'OpenCode',glm:'GLM Coding Plan',antigravity:'Antigravity',grok:'Grok Build',mimo:'MiMo Token Plan',alibaba:'Alibaba Token Plan',pi:'Pi',deepseek:'DeepSeek',commandcode:'Command Code',cline:'Cline',kilo:'Kilo Code',goose:'Goose',qwen:'Qwen Code',letta:'Letta Code',fx:'fx',omp:'Oh My Pi','github-copilot':'GitHub Copilot CLI',muse:'Muse Code',devin:'Devin CLI',zcode:'ZCode',hermes:'Hermes Agent',cursor:'Cursor CLI',vibe:'Mistral Vibe',local:'Local Models'})[task.provider]}</span>${links}</div><div class="task-detail-stage-action">${action}</div></div><div class="task-comments-label">Comments</div>`;
  if (host.dataset.detailTaskId !== task.id || host.dataset.detailShell !== shell) {
    patch(host, shell);
    host.dataset.detailTaskId = task.id;
    host.dataset.detailShell = shell;
  }
  const summary = host.querySelector<HTMLElement>('.task-detail-summary');
  const stageAction = summary?.querySelector<HTMLElement>('.task-detail-stage-action');
  if (!summary || !stageAction) return;
  let description = summary.querySelector<HTMLParagraphElement>('.task-description');
  const existingError = summary.querySelector<HTMLElement>('.task-description-error');
  if (task.taskDescription) {
    if (!description) {
      description = document.createElement('p');
      description.className = 'task-description';
      summary.insertBefore(description, existingError ?? stageAction);
    }
    if (description.textContent !== task.taskDescription) description.textContent = task.taskDescription;
    if (hydratingDescription) description.setAttribute('aria-busy', 'true');
    else description.removeAttribute('aria-busy');
  } else {
    description?.remove();
  }
  if (descriptionError) {
    const errorMarkup = `<div class="error-row-head"><span class="error-row-icon" data-state-tone="danger" aria-hidden="true">${icon('alert')}</span><span class="error-row-summary" role="alert">${escape(descriptionError)}</span><button type="button" class="secondary-button" data-action="board-description-retry">Retry</button></div>`;
    let notice = existingError;
    if (!notice) {
      notice = document.createElement('div');
      notice.className = 'task-description-error message-error error-row';
      summary.insertBefore(notice, stageAction);
    }
    patch(notice, errorMarkup);
  } else if (existingError) {
    const returnFocus = existingError.contains(document.activeElement);
    existingError.remove();
    if (returnFocus) host.querySelector<HTMLElement>('[data-action="board-close"]')?.focus({ preventScroll: true });
  }
}
