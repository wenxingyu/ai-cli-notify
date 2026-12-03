import {
  isPermissionGranted,
  requestPermission,
  sendNotification,
} from '@tauri-apps/plugin-notification';

export type NativeNotificationPayload = {
  title?: unknown;
  body?: unknown;
};

let permissionKnown: boolean | null = null;
let permissionRequest: Promise<boolean> | null = null;

async function ensureNotificationPermission() {
  if (permissionKnown !== null) return permissionKnown;
  if (permissionRequest) return permissionRequest;

  permissionRequest = (async () => {
    try {
      if (await isPermissionGranted()) {
        permissionKnown = true;
        return true;
      }

      const permission = await requestPermission();
      permissionKnown = permission === 'granted';
      return permissionKnown;
    } catch (error) {
      permissionKnown = false;
      console.error('native notification permission failed:', error);
      return false;
    } finally {
      permissionRequest = null;
    }
  })();

  return permissionRequest;
}

export async function sendNativeDesktopNotification(payload: NativeNotificationPayload) {
  const allowed = await ensureNotificationPermission();
  if (!allowed) return false;

  const title = String(payload.title || 'AI CLI Complete Notify');
  const body = String(payload.body || '');
  sendNotification({ title, body });
  return true;
}
