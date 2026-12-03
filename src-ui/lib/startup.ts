import { desktopInvoke } from '@/lib/desktop';

export interface StartupStatus {
  autostartEnabled: boolean;
  autostartSupported: boolean;
  silentStartRequested: boolean;
  autostartError: string | null;
}

export async function getStartupStatus(): Promise<StartupStatus> {
  return desktopInvoke<StartupStatus>('get_startup_status');
}

export async function setAutostartEnabled(enabled: boolean): Promise<boolean> {
  return desktopInvoke<boolean>('set_autostart_enabled', { enabled });
}
