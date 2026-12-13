/** The busy chip's wording (computer-busy.ts), kept free of DOM and IPC imports so Node tests can load it. */
/** `id` names one batch (native sends it on the event and in `computer_status().busy`); older builds leave it out. */
export type Busy = { app: string; agent: string; id?: number | string };

const appName = (entry: Busy) => entry.app.trim() || 'an app';
const agentName = (entry: Busy) => entry.agent.trim() || 'An agent';
/** Busy apps in first-seen order, each with its distinct agents. */
function byApp(busy: readonly Busy[]): { app: string; agents: string[] }[] {
  const apps = new Map<string, string[]>();
  for (const entry of busy) {
    const agents = apps.get(appName(entry)) ?? [];
    apps.set(appName(entry), agents.includes(agentName(entry)) ? agents : [...agents, agentName(entry)]);
  }
  return [...apps].map(([app, agents]) => ({ app, agents }));
}
const names = (agents: readonly string[]) => agents.length < 3 ? agents.join(' and ') : `${agents.slice(0, -1).join(', ')} and ${agents.at(-1)}`;
const using = ({ app, agents }: { app: string; agents: string[] }) => `${names(agents)} ${agents.length > 1 ? 'are' : 'is'} using ${app}`;
/** `Claude Code is using Safari`, `Codex and Claude are using Safari`, `and 1 more app` for each other busy app. Plain text. */
export function busyText(busy: readonly Busy[]): string {
  const [first, ...rest] = byApp(busy);
  if (!first) return '';
  return `${using(first)}${rest.length ? ` and ${rest.length} more ${rest.length === 1 ? 'app' : 'apps'}` : ''}`;
}
/** Said after a stop (native `STOPPED_SINCE`), in Settings and in the approval prompt. */
export const STOP_LATCH_TEXT = 'You stopped computer actions earlier, so Always allow is paused until you turn computer use off and on, or restart PandaCode.';
/** What Stop does (native `stop_all`: stops every batch and latches `STOPPED_SINCE`, which clears the task grants). */
export const STOP_HELP = 'Stops every agent’s computer actions now. Apps you set to Always allow will ask again until you turn computer use off and on, or restart PandaCode.';
/** What Take over does (native `takeover::take_over`: ends the running batches and holds their apps until Let agents back in). */
export const TAKE_OVER_HELP = 'Ends the agents’ current actions and keeps them out of the app until you let agents back in. Agents keep running and Always allow stays on.';
/** What Let agents back in does (native `takeover::hand_back`). */
export const HAND_BACK_HELP = 'Lets agents use the app again.';
/** Let agents back in's tip naming the held apps: `Lets agents use Safari again.` */
export const handBackHelp = (apps: readonly string[]) => `Lets agents use ${appList(apps)} again.`;
/** `Safari`, `Safari and Notes`, `Safari, Notes and Mail`. */
export const appList = (apps: readonly string[]) => names(apps.map(app => app.trim() || 'an app'));
/** The chip while the user holds apps after Take over: `You have control of Safari`. */
export const heldText = (apps: readonly string[]) => apps.length ? `You have control of ${appList(apps)}` : '';
/** Settings' narrow chip while the user holds apps: `Holding Safari`, `+1` for each other held app (the full line is its tip). */
export const heldShortText = (apps: readonly string[]) => apps.length ? `Holding ${apps[0].trim() || 'an app'}${apps.length > 1 ? ` +${apps.length - 1}` : ''}` : '';
/** Settings' narrow chip: `Using Safari`, `(2 agents)` when more than one uses it, `+1` for each other busy app
 *  (the full line is in Stop's name). */
export function busyShortText(busy: readonly Busy[]): string {
  const [first, ...rest] = byApp(busy);
  if (!first) return '';
  return `Using ${first.app}${first.agents.length > 1 ? ` (${first.agents.length} agents)` : ''}${rest.length ? ` +${rest.length}` : ''}`;
}
/** The Stop tooltip and description: what it does, then each extra busy app. One line, for the app tooltip. */
export function busyTitle(busy: readonly Busy[]): string {
  const rest = byApp(busy).slice(1);
  return rest.length ? `${STOP_HELP} Also: ${rest.map(using).join('; ')}.` : STOP_HELP;
}
