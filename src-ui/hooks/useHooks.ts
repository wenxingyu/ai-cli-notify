import { useState, useCallback } from 'react';
import { hookAction, hookPreview, hookStatus } from '@/lib/desktop';
import type { HookActionResult, HookStatus, HookTarget } from '@/lib/types';

export function useHooks() {
  const [status, setStatus] = useState<HookStatus | null>(null);
  const [preview, setPreview] = useState('');

  const refreshStatus = useCallback(async () => {
    try {
      const result = await hookStatus();
      setStatus(result);
      return result;
    } catch {
      return null;
    }
  }, []);

  const run = useCallback(async (action: 'install' | 'uninstall' | 'mount', target: HookTarget): Promise<HookActionResult> => {
    try {
      const result = await hookAction(action, target);
      await refreshStatus();
      return result;
    } catch (error) {
      return { ok: false, output: String(error) };
    }
  }, [refreshStatus]);

  const install = useCallback((target: HookTarget) => run('install', target), [run]);
  const uninstall = useCallback((target: HookTarget) => run('uninstall', target), [run]);
  const mount = useCallback((target: HookTarget) => run('mount', target), [run]);
  const refreshPreview = useCallback(async (target: HookTarget) => {
    try {
      setPreview(await hookPreview(target));
    } catch {
      setPreview('');
    }
  }, []);

  return { status, preview, refreshStatus, install, uninstall, mount, refreshPreview };
}
