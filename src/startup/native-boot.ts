declare global {
  interface Window {
    __stopLaunchReports?: () => void;
    __bootHandoff?: {
      pending?: Promise<void>;
      takeLaunchNewTask(): number;
      syncNativeBootPreferences(): void;
      watchNativeBootPreferences(): void;
    };
  }
}

// Entry is also the launcher and tray dispatcher. Share the handoff without importing those windows.
export const nativeBootReady: Promise<void> = window.__bootHandoff?.pending ?? Promise.resolve();
export const takeLaunchNewTask = (): number => window.__bootHandoff?.takeLaunchNewTask() ?? 0;
export const syncNativeBootPreferences = (): void => window.__bootHandoff?.syncNativeBootPreferences();
export const watchNativeBootPreferences = (): void => window.__bootHandoff?.watchNativeBootPreferences();
