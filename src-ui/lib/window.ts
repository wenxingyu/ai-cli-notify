import { desktopInvoke } from '@/lib/desktop';

export function hideToTray() {
  return desktopInvoke<void>('hide_to_tray');
}

export function setDockHidden(hidden: boolean) {
  return desktopInvoke<void>('set_dock_hidden', { hidden });
}

export const revealMainWindow = () => desktopInvoke<void>('desktop_reveal');
export const quitDesktop = () => desktopInvoke<void>('desktop_quit');
