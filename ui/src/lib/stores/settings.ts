import { get, writable } from 'svelte/store';
import { api, type Settings, type ThemeMode } from '$lib/api';
import { setLocale } from '$lib/i18n';

export const DEFAULT_SETTINGS: Settings = {
  autostart: false,
  start_minimized: true,
  close_to_tray: true,
  download_dir: '',
  download_limit_kbps: 0,
  upload_limit_kbps: 0,
  max_connections_total: 100,
  max_peers_per_share: 8,
  idle_disconnect_min: 5,
  relay_url: null,
  use_dht: false,
  theme: 'system',
  language: 'ru',
  notifications: true,
  keep_seeding_after_complete: true,
};

const rawSettings = writable<Settings>(DEFAULT_SETTINGS);
const rawLoaded = writable(false);

export const settings = {
  subscribe: rawSettings.subscribe,
};

export const settingsLoaded = {
  subscribe: rawLoaded.subscribe,
};

export function applyThemeToDocument(theme: ThemeMode): void {
  if (typeof document === 'undefined') return;
  const root = document.documentElement;
  if (theme === 'system') {
    root.removeAttribute('data-theme');
  } else {
    root.setAttribute('data-theme', theme);
  }
}

export function applySettingsSideEffects(next: Settings): void {
  applyThemeToDocument(next.theme);
  setLocale(next.language);
  if (typeof document !== 'undefined') {
    document.documentElement.lang = next.language;
  }
}

export async function initSettingsStore(): Promise<Settings> {
  try {
    const loaded = await api.settingsGet();
    rawSettings.set(loaded);
    applySettingsSideEffects(loaded);
    rawLoaded.set(true);
    return loaded;
  } catch {
    const fallback = get(rawSettings);
    applySettingsSideEffects(fallback);
    rawLoaded.set(true);
    return fallback;
  }
}

export async function updateSettings(patch: Partial<Settings>): Promise<Settings> {
  const current = get(rawSettings);
  const candidate: Settings = { ...current, ...patch };
  // Optimistically apply theme/language immediately for snappy UX
  rawSettings.set(candidate);
  applySettingsSideEffects(candidate);

  try {
    const saved = await api.settingsSet(candidate);
    rawSettings.set(saved);
    applySettingsSideEffects(saved);
    return saved;
  } catch (err) {
    // Revert on failure
    rawSettings.set(current);
    applySettingsSideEffects(current);
    throw err;
  }
}
