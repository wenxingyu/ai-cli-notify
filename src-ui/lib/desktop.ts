import { invoke } from '@tauri-apps/api/core';
import type { AppConfig, EnvSetupStatus, HookActionResult, HookStatus, HookTarget, WatchPayload } from './types';
import type { NativeNotificationPayload } from './native-notification';

export class DesktopError extends Error {
  constructor(message: string, readonly code: string, readonly retryable: boolean) {
    super(message);
  }
}

export async function desktopInvoke<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  try {
    return await invoke<T>(command, args);
  } catch (error) {
    if (error && typeof error === 'object' && 'message' in error && typeof error.message === 'string') {
      throw new DesktopError(error.message, 'code' in error ? String(error.code) : 'RUNTIME_ERROR', 'retryable' in error && error.retryable === true);
    }
    throw new DesktopError(String(error), 'RUNTIME_ERROR', true);
  }
}

export interface ConfigSnapshot { revision: string; config: AppConfig }
interface ConfigWrite extends ConfigSnapshot { status: 'saved' | 'conflict' }
export interface WatchUpdate { running: boolean; daemonReachable: boolean; lines: string[] }
interface TestResult { output: string; nativeDesktop: NativeNotificationPayload | null }
type OpenTarget =
  | { kind: 'data_dir' }
  | { kind: 'watch_log' }
  | { kind: 'hook_settings'; source: HookTarget }
  | { kind: 'project_link'; url: string };

export const readConfig = () => desktopInvoke<ConfigSnapshot>('desktop_config_read');
export const patchConfig = (revision: string, patch: Record<string, unknown>) =>
  desktopInvoke<ConfigWrite>('desktop_config_patch', { request: { revision, patch } });
export const envStatus = () => desktopInvoke<EnvSetupStatus>('desktop_env_status', { createExample: true });
export const openTarget = (target: OpenTarget) => desktopInvoke<{ logReady: boolean }>('desktop_open', { target });
export const openProjectLink = (url: string) => openTarget({ kind: 'project_link', url });
export const hookStatus = () => desktopInvoke<HookStatus>('desktop_hook_status');
export const herdrStatus = <T>() => desktopInvoke<{ herdr: T }>('desktop_hook_status', { source: 'herdr' });
export const hookAction = (action: 'install' | 'uninstall' | 'mount', source: HookTarget | 'herdr') =>
  desktopInvoke<HookActionResult>('desktop_hook_action', { action, source });
export const hookPreview = (source: HookTarget) => desktopInvoke<string>('desktop_hook_preview', { source });
export const startWatch = (options: WatchPayload) => desktopInvoke<WatchUpdate>('desktop_watch_start', { options });
export const stopWatch = () => desktopInvoke<WatchUpdate>('desktop_watch_stop');
export const notifyTest = (source: string, title: string, durationMinutes: number) =>
  desktopInvoke<TestResult>('desktop_notification_test', { request: { source, title, durationMinutes } });
export const checkTelegram = () => desktopInvoke<unknown>('desktop_telegram_check');
export const summaryTest = <T>() => desktopInvoke<[T, NativeNotificationPayload | null]>('desktop_summary_test', { notify: true });
