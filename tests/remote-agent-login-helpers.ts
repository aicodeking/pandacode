import { expect, type Page } from '@playwright/test';
import { pauseClock } from './page-clock-helper';

/* Shared by the agent sign-in specs (remote-agent-login*.spec.ts). */
export const T0 = Date.parse('2026-12-09T12:00:00.000Z');

export async function openAgentLogin(page: Page, setup?: () => void) {
  await page.clock.install({ time: T0 });
  // Opened links go to `__opened` (`__openFails = true`: the open fails); clipboard writes to `__clipboardWrites`
  // (`__clipboardFails = true`: the write fails, the fallback too).
  await page.addInitScript(() => {
    const w = window as any;
    window.open = ((url: string) => { if (w.__openFails) throw new Error('blocked'); (w.__opened ??= []).push(String(url)); return null; }) as typeof window.open;
    const writes: string[] = w.__clipboardWrites = [];
    Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText: async (text: string) => { if (w.__clipboardFails) throw new Error('denied'); writes.push(text); } } });
    const exec = document.execCommand.bind(document);
    document.execCommand = ((command: string, ...rest: any[]) => command === 'copy' && w.__clipboardFails ? false : exec(command, ...rest)) as typeof document.execCommand;
  });
  if (setup) await page.addInitScript(setup);
  await page.goto('/');
  await page.locator('#navigation .task-item').first().waitFor();
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('tab', { name: 'Connections', exact: true }).click(); await page.getByRole('tab', { name: 'Remote access' }).click();
  const panel = page.getByRole('tabpanel', { name: 'Remote access' });
  await panel.getByRole('button', { name: 'Sign in with GitHub' }).click();
  await expect(panel.getByRole('heading', { name: /Agent sign-in/ })).toBeVisible();
  await expect(panel.locator('[data-agent-row], [data-agent-device]').first()).toBeVisible();
  await expect(panel.getByText('Checking its agents…')).toHaveCount(0);
  // Well past the setup's real time; no sign-in poll is pending yet.
  await pauseClock(page, T0 + 10 * 60_000);
  return panel;
}
/** Lets the next status poll run (2 s; 4 s after one failed call). */
export const poll = (page: Page, ms = 2000) => page.clock.runFor(ms);
export const read = (page: Page, name: string) => page.evaluate(key => (window as any)[key] ?? [], name);
export const calls = async (page: Page, action: string) => (await read(page, '__agentSignInCalls')).filter((c: any) => c.action === action);
/** Links opened for agent sign-in (the Connect sign-in above opens GitHub's). */
export const agentLinks = async (page: Page) => (await read(page, '__opened')).filter((url: string) => !url.startsWith('https://github.com/'));
