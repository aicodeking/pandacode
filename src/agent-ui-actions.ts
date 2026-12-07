import { call, subscribe } from './bridge.ts';

export interface AgentUiAction { requestId: string; sessionId: string; action: string; args: Record<string, unknown>; }
export const BACKGROUND_BROWSER_ACTIONS = ['open_browser', 'read_browser', 'browser_click', 'browser_type', 'browser_action', 'capture_browser'] as const;
export const isBackgroundBrowserAction = (action: string): boolean => (BACKGROUND_BROWSER_ACTIONS as readonly string[]).includes(action);
export async function connectAgentUiActions(activeTask: () => string, perform: (request: AgentUiAction) => Promise<unknown>): Promise<() => void> {
  // Serialize visible actions: simultaneous agents cannot race the same browser.
  let queue = Promise.resolve();
  return subscribe('agent-ui-action', (request: AgentUiAction) => {
    queue = queue.catch(() => {}).then(async () => {
      try {
        if (!await call<boolean>('agent_ui_request_active', { requestId: request.requestId })) return;
        if (activeTask() !== request.sessionId && !isBackgroundBrowserAction(request.action)) throw new Error('Open this task before using its app or browser tools.');
        const result = await perform(request);
        await call('resolve_agent_ui_action', { requestId: request.requestId, result });
      } catch (error) {
        await call('resolve_agent_ui_action', { requestId: request.requestId, error: String(error) }).catch(() => {});
      }
    });
  });
}
