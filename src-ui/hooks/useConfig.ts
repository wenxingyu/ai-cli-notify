import { useState, useCallback, useEffect, useRef } from 'react';
import { listen } from '@tauri-apps/api/event';
import { patchConfig, readConfig, type ConfigSnapshot } from '@/lib/desktop';
import type { AppConfig } from '@/lib/types';

type Patch = Record<string, unknown>;
const plain = (value: unknown): value is Patch => value !== null && typeof value === 'object' && !Array.isArray(value);

function merge(base: Patch, patch: Patch): Patch {
  return Object.fromEntries([
    ...Object.entries(base),
    ...Object.entries(patch).map(([key, value]) => [key,
      plain(base[key]) && plain(value) ? merge(base[key], value) : value]),
  ]);
}

function changes(before: Patch, after: Patch): Patch {
  return Object.fromEntries(Object.entries(after).flatMap(([key, value]) => {
    if (plain(before[key]) && plain(value)) {
      const nested = changes(before[key], value);
      return Object.keys(nested).length ? [[key, nested]] : [];
    }
    return JSON.stringify(before[key]) === JSON.stringify(value) ? [] : [[key, value]];
  }));
}

export function useConfig() {
  const [config, showConfig] = useState<AppConfig | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState('');
  const [saveError, setSaveError] = useState('');
  const local = useRef<AppConfig | null>(null);
  const server = useRef<ConfigSnapshot | null>(null);
  const pending = useRef<Patch>({});
  const writing = useRef<Promise<AppConfig | null> | null>(null);
  const inFlight = useRef<Patch>({});
  const saveTimer = useRef<ReturnType<typeof setTimeout> | null>(null);

  const setConfig = useCallback((value: AppConfig) => { local.current = value; showConfig(value); }, []);

  const display = useCallback((snapshot: ConfigSnapshot) => {
    server.current = snapshot;
    setConfig(merge(merge(snapshot.config as unknown as Patch, inFlight.current), pending.current) as unknown as AppConfig);
  }, [setConfig]);

  const refresh = useCallback(async () => {
    const atRequest = server.current?.revision;
    const snapshot = await readConfig();
    if (atRequest === server.current?.revision || snapshot.revision === server.current?.revision) {
      display(snapshot);
    }
    return snapshot.config;
  }, [display]);

  const load = useCallback(async () => {
    setLoading(true);
    setError('');
    try {
      return await refresh();
    } catch (error) {
      setError(error instanceof Error ? error.message : String(error));
      return null;
    } finally {
      setLoading(false);
    }
  }, [refresh]);

  const flush = useCallback(async (): Promise<AppConfig | null> => {
    if (saveTimer.current) clearTimeout(saveTimer.current);
    if (writing.current) {
      const previous = await writing.current;
      if (!previous) return null;
    }
    if (!server.current || Object.keys(pending.current).length === 0) return local.current;
    const commit = async () => {
      while (server.current && Object.keys(pending.current).length) {
        const patch = pending.current;
        pending.current = {};
        inFlight.current = patch;
        try {
          let snapshot = await patchConfig(server.current.revision, patch);
          for (let retry = 0; snapshot.status === 'conflict' && retry < 2; retry++) {
            display(snapshot);
            snapshot = await patchConfig(snapshot.revision, patch);
          }
          if (snapshot.status === 'conflict') throw new Error('Settings changed while saving. Retry to merge your edits.');
          inFlight.current = {};
          display(snapshot);
          setSaveError('');
        } catch (error) {
          inFlight.current = {};
          pending.current = merge(patch, pending.current);
          setSaveError(error instanceof Error ? error.message : String(error));
          return null;
        }
      }
      return local.current;
    };
    const work = commit();
    writing.current = work;
    try {
      return await work;
    } finally {
      if (writing.current === work) writing.current = null;
    }
  }, [display]);

  const save = useCallback(async (value: Partial<AppConfig>) => {
    if (!server.current) return null;
    const delta = changes(server.current.config as unknown as Patch, value as Patch);
    pending.current = merge(pending.current, delta);
    return flush();
  }, [flush]);

  const update = useCallback((updater: (config: AppConfig) => AppConfig) => {
    const previous = local.current;
    if (!previous) return;
    const next = updater(previous);
    pending.current = merge(pending.current, changes(previous as unknown as Patch, next as unknown as Patch));
    setConfig(next);
    if (saveTimer.current) clearTimeout(saveTimer.current);
    saveTimer.current = setTimeout(() => void flush(), 300);
  }, [flush, setConfig]);

  useEffect(() => {
    const subscription = listen<string>('desktop-config-changed', ({ payload }) => {
      if (payload !== server.current?.revision) void refresh().catch(() => {});
    });
    return () => { void subscription.then((unlisten) => unlisten()).catch(() => {}); };
  }, [refresh]);

  return { config, loading, error, saveError, load, save, update, setConfig, flush };
}
