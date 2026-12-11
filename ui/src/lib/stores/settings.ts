import { get, writable } from 'svelte/store';
import { api, type IdentityDto, type Settings, type ThemeMode } from '$lib/api';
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
  onboarded: false,
};

export const DEFAULT_IDENTITY: IdentityDto = {
  endpoint_id: '',
  nickname: '',
};

const rawSettings = writable<Settings>(DEFAULT_SETTINGS);
const rawLoaded = writable(false);
const rawIdentity = writable<IdentityDto>(DEFAULT_IDENTITY);
const rawIdentityLoaded = writable(false);
const rawRestartRequired = writable(false);

export const settings = {
  subscribe: rawSettings.subscribe,
};

export const settingsLoaded = {
  subscribe: rawLoaded.subscribe,
};

export const identity = {
  subscribe: rawIdentity.subscribe,
};

export const identityLoaded = {
  subscribe: rawIdentityLoaded.subscribe,
};

export const restartRequired = {
  subscribe: rawRestartRequired.subscribe,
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

export async function refreshRestartRequired(): Promise<boolean> {
  try {
    const required = await api.appRestartRequired();
    rawRestartRequired.set(Boolean(required));
    return Boolean(required);
  } catch {
    return get(rawRestartRequired);
  }
}

export async function restartApp(): Promise<void> {
  await api.appRestart();
  // В mock-режиме после виртуального перезапуска сбрасываем флаг
  await refreshRestartRequired();
}

export async function initIdentityStore(): Promise<IdentityDto> {
  try {
    const loaded = await api.identityGet();
    rawIdentity.set(loaded);
    rawIdentityLoaded.set(true);
    return loaded;
  } catch {
    const fallback = get(rawIdentity);
    rawIdentityLoaded.set(true);
    return fallback;
  }
}

export async function setNickname(nickname: string): Promise<IdentityDto> {
  const updated = await api.identitySetNickname({ nickname });
  rawIdentity.set(updated);
  rawIdentityLoaded.set(true);
  return updated;
}

export async function initSettingsStore(): Promise<Settings> {
  try {
    const loaded = await api.settingsGet();
    rawSettings.set(loaded);
    applySettingsSideEffects(loaded);
    rawLoaded.set(true);
    void refreshRestartRequired();
    return loaded;
  } catch {
    const fallback = get(rawSettings);
    applySettingsSideEffects(fallback);
    rawLoaded.set(true);
    return fallback;
  }
}

/** Сохраняет полный объект настроек, применяет тему/язык и проверяет необходимость перезапуска. */
export async function saveSettings(next: Settings): Promise<Settings> {
  const saved = await api.settingsSet(next);
  rawSettings.set(saved);
  applySettingsSideEffects(saved);
  await refreshRestartRequired();
  return saved;
}

export async function updateSettings(patch: Partial<Settings>): Promise<Settings> {
  const current = get(rawSettings);
  const candidate: Settings = { ...current, ...patch };
  // Оптимистично применяем тему/язык для мгновенного отклика
  rawSettings.set(candidate);
  applySettingsSideEffects(candidate);

  try {
    const saved = await api.settingsSet(candidate);
    rawSettings.set(saved);
    applySettingsSideEffects(saved);
    void refreshRestartRequired();
    return saved;
  } catch (err) {
    // Откатываем при ошибке сохранения
    rawSettings.set(current);
    applySettingsSideEffects(current);
    throw err;
  }
}
