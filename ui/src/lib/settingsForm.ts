import type { LanguageCode, Settings, ThemeMode } from '$lib/api';

/* ==========================================================================
   Константы диапазонов (синхронно с crates/qbl-core/src/{settings,identity}.rs)
   ========================================================================== */

export const NICKNAME_MIN_LEN = 1;
export const NICKNAME_MAX_LEN = 32;

export const MAX_CONNECTIONS_MIN = 1;
export const MAX_CONNECTIONS_MAX = 1000;

export const MAX_PEERS_PER_SHARE_MIN = 1;
export const MAX_PEERS_PER_SHARE_MAX = 64;

export const IDLE_DISCONNECT_MIN = 1;
export const IDLE_DISCONNECT_MAX = 120;

/** Значение КБ/с по умолчанию при отключении флага «Без лимита», если лимит был 0. */
export const DEFAULT_RATE_LIMIT_KBPS = 1024;

export type NicknameErrorCode = 'empty' | 'tooLong' | 'controlChars';
export type RelayUrlErrorCode = 'invalidScheme' | 'invalidUrl';
export type IntRangeErrorCode = 'empty' | 'notInteger' | 'outOfRange';
export type RateLimitErrorCode = 'empty' | 'notInteger' | 'mustBePositive';
export type DownloadDirErrorCode = 'empty';

export type ValidationResult<T, E extends string> =
  | { ok: true; value: T }
  | { ok: false; error: E };

export interface RateLimitField {
  unlimited: boolean;
  kbpsText: string;
  lastLimitKbps: number;
}

export interface SettingsFormDraft {
  nickname: string;
  language: LanguageCode;
  theme: ThemeMode;
  autostart: boolean;
  start_minimized: boolean;
  close_to_tray: boolean;
  notifications: boolean;
  download_dir: string;
  keep_seeding_after_complete: boolean;
  downloadLimit: RateLimitField;
  uploadLimit: RateLimitField;
  maxConnectionsText: string;
  maxPeersPerShareText: string;
  idleDisconnectMinText: string;
  relayUrlText: string;
  use_dht: boolean;
}

export type SettingsFieldKey =
  | 'nickname'
  | 'download_dir'
  | 'download_limit_kbps'
  | 'upload_limit_kbps'
  | 'max_connections_total'
  | 'max_peers_per_share'
  | 'idle_disconnect_min'
  | 'relay_url';

export interface SettingsFieldErrorCodes {
  nickname?: NicknameErrorCode;
  download_dir?: DownloadDirErrorCode;
  download_limit_kbps?: RateLimitErrorCode;
  upload_limit_kbps?: RateLimitErrorCode;
  max_connections_total?: IntRangeErrorCode;
  max_peers_per_share?: IntRangeErrorCode;
  idle_disconnect_min?: IntRangeErrorCode;
  relay_url?: RelayUrlErrorCode;
}

export type SettingsFormValidation =
  | { ok: true; nickname: string; settings: Settings }
  | { ok: false; errors: SettingsFieldErrorCodes };

export interface ParsedServerSettingsError {
  field?: SettingsFieldKey;
  message: string;
}

/* ==========================================================================
   Валидация отдельных полей
   ========================================================================== */

const CONTROL_CHARS_RE = /[\u0000-\u001F\u007F-\u009F]/;
const INTEGER_STRING_RE = /^-?\d+$/;

export function validateNickname(raw: string): ValidationResult<string, NicknameErrorCode> {
  const trimmed = raw.trim();
  const len = Array.from(trimmed).length;
  if (len < NICKNAME_MIN_LEN) {
    return { ok: false, error: 'empty' };
  }
  if (len > NICKNAME_MAX_LEN) {
    return { ok: false, error: 'tooLong' };
  }
  if (CONTROL_CHARS_RE.test(trimmed)) {
    return { ok: false, error: 'controlChars' };
  }
  return { ok: true, value: trimmed };
}

/**
 * Валидирует URL собственного relay-сервера:
 * пустая строка → `null` (использовать публичные relay n0),
 * непустая строка → валидный `http://` или `https://` URL с хостом.
 */
export function validateRelayUrl(raw: string): ValidationResult<string | null, RelayUrlErrorCode> {
  const trimmed = raw.trim();
  if (trimmed.length === 0) {
    return { ok: true, value: null };
  }
  if (/\s/.test(trimmed)) {
    return { ok: false, error: 'invalidUrl' };
  }

  let parsed: URL;
  try {
    parsed = new URL(trimmed);
  } catch {
    return { ok: false, error: 'invalidUrl' };
  }

  if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') {
    return { ok: false, error: 'invalidScheme' };
  }
  if (!parsed.hostname) {
    return { ok: false, error: 'invalidUrl' };
  }

  return { ok: true, value: trimmed };
}

export function validateIntRange(
  raw: string | number,
  min: number,
  max: number,
): ValidationResult<number, IntRangeErrorCode> {
  if (typeof raw === 'number') {
    if (!Number.isFinite(raw) || !Number.isInteger(raw)) {
      return { ok: false, error: 'notInteger' };
    }
    if (raw < min || raw > max) {
      return { ok: false, error: 'outOfRange' };
    }
    return { ok: true, value: raw };
  }

  const trimmed = raw.trim();
  if (trimmed.length === 0) {
    return { ok: false, error: 'empty' };
  }
  if (!INTEGER_STRING_RE.test(trimmed)) {
    return { ok: false, error: 'notInteger' };
  }

  const num = Number(trimmed);
  if (!Number.isSafeInteger(num)) {
    return { ok: false, error: 'outOfRange' };
  }
  if (num < min || num > max) {
    return { ok: false, error: 'outOfRange' };
  }
  return { ok: true, value: num };
}

export function validateRateLimitKbps(
  unlimited: boolean,
  raw: string | number,
): ValidationResult<number, RateLimitErrorCode> {
  if (unlimited) {
    return { ok: true, value: 0 };
  }

  if (typeof raw === 'number') {
    if (!Number.isFinite(raw) || !Number.isInteger(raw)) {
      return { ok: false, error: 'notInteger' };
    }
    if (raw < 1 || !Number.isSafeInteger(raw)) {
      return { ok: false, error: 'mustBePositive' };
    }
    return { ok: true, value: raw };
  }

  const trimmed = raw.trim();
  if (trimmed.length === 0) {
    return { ok: false, error: 'empty' };
  }
  if (!INTEGER_STRING_RE.test(trimmed)) {
    return { ok: false, error: 'notInteger' };
  }

  const num = Number(trimmed);
  if (!Number.isSafeInteger(num) || num < 1) {
    return { ok: false, error: 'mustBePositive' };
  }
  return { ok: true, value: num };
}

/* ==========================================================================
   Преобразование лимитов скорости «без лимита» ↔ 0 КБ/с
   ========================================================================== */

export function kbpsToRateLimitField(
  kbps: number,
  fallbackKbps: number = DEFAULT_RATE_LIMIT_KBPS,
): RateLimitField {
  const safeFallback =
    Number.isFinite(fallbackKbps) && fallbackKbps >= 1
      ? Math.round(fallbackKbps)
      : DEFAULT_RATE_LIMIT_KBPS;

  if (!Number.isFinite(kbps) || kbps <= 0) {
    return {
      unlimited: true,
      kbpsText: String(safeFallback),
      lastLimitKbps: safeFallback,
    };
  }

  const normalized = Math.round(kbps);
  return {
    unlimited: false,
    kbpsText: String(normalized),
    lastLimitKbps: normalized,
  };
}

export function rateLimitFieldToKbps(
  field: Pick<RateLimitField, 'unlimited' | 'kbpsText'>,
): number | null {
  const res = validateRateLimitKbps(field.unlimited, field.kbpsText);
  return res.ok ? res.value : null;
}

export function toggleRateLimitUnlimited(
  field: RateLimitField,
  nextUnlimited: boolean,
): RateLimitField {
  if (nextUnlimited) {
    const parsed = validateRateLimitKbps(false, field.kbpsText);
    const remembered = parsed.ok ? parsed.value : field.lastLimitKbps || DEFAULT_RATE_LIMIT_KBPS;
    return {
      unlimited: true,
      kbpsText: String(remembered),
      lastLimitKbps: remembered,
    };
  }

  const restored =
    field.lastLimitKbps >= 1 ? Math.round(field.lastLimitKbps) : DEFAULT_RATE_LIMIT_KBPS;
  return {
    unlimited: false,
    kbpsText: String(restored),
    lastLimitKbps: restored,
  };
}

/* ==========================================================================
   Черновик формы и полная валидация Settings
   ========================================================================== */

export function settingsToFormDraft(settings: Settings, nickname: string): SettingsFormDraft {
  return {
    nickname,
    language: settings.language,
    theme: settings.theme,
    autostart: settings.autostart,
    start_minimized: settings.start_minimized,
    close_to_tray: settings.close_to_tray,
    notifications: settings.notifications,
    download_dir: settings.download_dir,
    keep_seeding_after_complete: settings.keep_seeding_after_complete,
    downloadLimit: kbpsToRateLimitField(settings.download_limit_kbps),
    uploadLimit: kbpsToRateLimitField(settings.upload_limit_kbps),
    maxConnectionsText: String(settings.max_connections_total),
    maxPeersPerShareText: String(settings.max_peers_per_share),
    idleDisconnectMinText: String(settings.idle_disconnect_min),
    relayUrlText: settings.relay_url ?? '',
    use_dht: settings.use_dht,
  };
}

export function validateSettingsForm(
  draft: SettingsFormDraft,
  base: Settings,
): SettingsFormValidation {
  const errors: SettingsFieldErrorCodes = {};

  const nickRes = validateNickname(draft.nickname);
  if (!nickRes.ok) {
    errors.nickname = nickRes.error;
  }

  const trimmedDownloadDir = draft.download_dir.trim();
  if (trimmedDownloadDir.length === 0) {
    errors.download_dir = 'empty';
  }

  const dlLimitRes = validateRateLimitKbps(
    draft.downloadLimit.unlimited,
    draft.downloadLimit.kbpsText,
  );
  if (!dlLimitRes.ok) {
    errors.download_limit_kbps = dlLimitRes.error;
  }

  const ulLimitRes = validateRateLimitKbps(
    draft.uploadLimit.unlimited,
    draft.uploadLimit.kbpsText,
  );
  if (!ulLimitRes.ok) {
    errors.upload_limit_kbps = ulLimitRes.error;
  }

  const maxConnRes = validateIntRange(
    draft.maxConnectionsText,
    MAX_CONNECTIONS_MIN,
    MAX_CONNECTIONS_MAX,
  );
  if (!maxConnRes.ok) {
    errors.max_connections_total = maxConnRes.error;
  }

  const maxPeersRes = validateIntRange(
    draft.maxPeersPerShareText,
    MAX_PEERS_PER_SHARE_MIN,
    MAX_PEERS_PER_SHARE_MAX,
  );
  if (!maxPeersRes.ok) {
    errors.max_peers_per_share = maxPeersRes.error;
  }

  const idleRes = validateIntRange(
    draft.idleDisconnectMinText,
    IDLE_DISCONNECT_MIN,
    IDLE_DISCONNECT_MAX,
  );
  if (!idleRes.ok) {
    errors.idle_disconnect_min = idleRes.error;
  }

  const relayRes = validateRelayUrl(draft.relayUrlText);
  if (!relayRes.ok) {
    errors.relay_url = relayRes.error;
  }

  if (
    !nickRes.ok ||
    trimmedDownloadDir.length === 0 ||
    !dlLimitRes.ok ||
    !ulLimitRes.ok ||
    !maxConnRes.ok ||
    !maxPeersRes.ok ||
    !idleRes.ok ||
    !relayRes.ok
  ) {
    return { ok: false, errors };
  }

  const nextSettings: Settings = {
    autostart: draft.autostart,
    start_minimized: draft.start_minimized,
    close_to_tray: draft.close_to_tray,
    download_dir: trimmedDownloadDir,
    download_limit_kbps: dlLimitRes.value,
    upload_limit_kbps: ulLimitRes.value,
    max_connections_total: maxConnRes.value,
    max_peers_per_share: maxPeersRes.value,
    idle_disconnect_min: idleRes.value,
    relay_url: relayRes.value,
    use_dht: draft.use_dht,
    theme: draft.theme,
    language: draft.language,
    notifications: draft.notifications,
    keep_seeding_after_complete: draft.keep_seeding_after_complete,
    onboarded: base.onboarded,
  };

  return {
    ok: true,
    nickname: nickRes.value,
    settings: nextSettings,
  };
}

export function hasFormChanges(
  draft: SettingsFormDraft,
  savedSettings: Settings,
  savedNickname: string,
): boolean {
  if (draft.nickname.trim() !== savedNickname.trim()) return true;
  if (draft.language !== savedSettings.language) return true;
  if (draft.theme !== savedSettings.theme) return true;
  if (draft.autostart !== savedSettings.autostart) return true;
  if (draft.start_minimized !== savedSettings.start_minimized) return true;
  if (draft.close_to_tray !== savedSettings.close_to_tray) return true;
  if (draft.notifications !== savedSettings.notifications) return true;
  if (draft.download_dir.trim() !== savedSettings.download_dir.trim()) return true;
  if (draft.keep_seeding_after_complete !== savedSettings.keep_seeding_after_complete) return true;
  if (draft.use_dht !== savedSettings.use_dht) return true;

  const dlKbps = rateLimitFieldToKbps(draft.downloadLimit);
  if (dlKbps !== savedSettings.download_limit_kbps) return true;

  const ulKbps = rateLimitFieldToKbps(draft.uploadLimit);
  if (ulKbps !== savedSettings.upload_limit_kbps) return true;

  if (String(draft.maxConnectionsText ?? '').trim() !== String(savedSettings.max_connections_total))
    return true;
  if (
    String(draft.maxPeersPerShareText ?? '').trim() !== String(savedSettings.max_peers_per_share)
  )
    return true;
  if (String(draft.idleDisconnectMinText ?? '').trim() !== String(savedSettings.idle_disconnect_min))
    return true;

  const nextRelay = draft.relayUrlText.trim() || null;
  if (nextRelay !== (savedSettings.relay_url ?? null)) return true;

  return false;
}

/* ==========================================================================
   Разбор серверных ошибок «invalid settings: …» / «invalid nickname: …»
   ========================================================================== */

function extractRawErrorMessage(err: unknown): string | null {
  if (typeof err === 'string') return err;
  if (err && typeof err === 'object' && 'message' in err) {
    const msg = (err as { message?: unknown }).message;
    if (typeof msg === 'string') return msg;
  }
  return null;
}

export function parseServerSettingsError(err: unknown): ParsedServerSettingsError | null {
  const raw = extractRawErrorMessage(err)?.trim();
  if (!raw) return null;

  const lower = raw.toLowerCase();
  if (!lower.startsWith('invalid settings:') && !lower.startsWith('invalid nickname:')) {
    return null;
  }

  let field: SettingsFieldKey | undefined;
  if (lower.includes('relay_url')) {
    field = 'relay_url';
  } else if (lower.includes('max_connections_total')) {
    field = 'max_connections_total';
  } else if (lower.includes('max_peers_per_share')) {
    field = 'max_peers_per_share';
  } else if (lower.includes('idle_disconnect_min')) {
    field = 'idle_disconnect_min';
  } else if (lower.includes('download_limit_kbps')) {
    field = 'download_limit_kbps';
  } else if (lower.includes('upload_limit_kbps')) {
    field = 'upload_limit_kbps';
  } else if (lower.includes('download_dir')) {
    field = 'download_dir';
  } else if (lower.includes('nickname')) {
    field = 'nickname';
  }

  return { field, message: raw };
}
