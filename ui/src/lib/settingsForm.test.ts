import { describe, expect, it } from 'vitest';
import { api, type Settings } from '$lib/api';
import ru from '../locales/ru.json';
import en from '../locales/en.json';
import {
  DEFAULT_RATE_LIMIT_KBPS,
  IDLE_DISCONNECT_MAX,
  IDLE_DISCONNECT_MIN,
  MAX_CONNECTIONS_MAX,
  MAX_CONNECTIONS_MIN,
  MAX_PEERS_PER_SHARE_MAX,
  MAX_PEERS_PER_SHARE_MIN,
  hasFormChanges,
  kbpsToRateLimitField,
  parseServerSettingsError,
  rateLimitFieldToKbps,
  settingsToFormDraft,
  toggleRateLimitUnlimited,
  validateIntRange,
  validateNickname,
  validateRateLimitKbps,
  validateRelayUrl,
  validateSettingsForm,
} from './settingsForm';

function makeSettings(overrides: Partial<Settings> = {}): Settings {
  return {
    autostart: false,
    start_minimized: true,
    close_to_tray: true,
    download_dir: 'C:\\Users\\User\\Downloads\\qBitLocal',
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
    onboarded: true,
    ...overrides,
  };
}

describe('validateRelayUrl', () => {
  it('возвращает null для пустой строки и пробелов (публичные relay)', () => {
    expect(validateRelayUrl('')).toEqual({ ok: true, value: null });
    expect(validateRelayUrl('   \t  ')).toEqual({ ok: true, value: null });
  });

  it('принимает корректные http и https URL', () => {
    expect(validateRelayUrl('https://relay.example.com')).toEqual({
      ok: true,
      value: 'https://relay.example.com',
    });
    expect(validateRelayUrl('  http://192.168.1.10:3340/  ')).toEqual({
      ok: true,
      value: 'http://192.168.1.10:3340/',
    });
    expect(validateRelayUrl('https://euw1-1.relay.iroh.network.')).toEqual({
      ok: true,
      value: 'https://euw1-1.relay.iroh.network.',
    });
  });

  it('отклоняет неподдерживаемые схемы и некорректные URL', () => {
    expect(validateRelayUrl('ftp://relay.example.com')).toEqual({
      ok: false,
      error: 'invalidScheme',
    });
    expect(validateRelayUrl('ws://relay.example.com')).toEqual({
      ok: false,
      error: 'invalidScheme',
    });
    expect(validateRelayUrl('not a url')).toEqual({ ok: false, error: 'invalidUrl' });
    expect(validateRelayUrl('relay.example.com')).toEqual({ ok: false, error: 'invalidUrl' });
    expect(validateRelayUrl('https://')).toEqual({ ok: false, error: 'invalidUrl' });
    expect(validateRelayUrl('https://relay.example.com/path with space')).toEqual({
      ok: false,
      error: 'invalidUrl',
    });
  });
});

describe('преобразование лимитов скорости «без лимита» ↔ 0', () => {
  it('преобразует 0 в режим «без лимита» с запасным значением', () => {
    const field = kbpsToRateLimitField(0);
    expect(field).toEqual({
      unlimited: true,
      kbpsText: String(DEFAULT_RATE_LIMIT_KBPS),
      lastLimitKbps: DEFAULT_RATE_LIMIT_KBPS,
    });
    expect(rateLimitFieldToKbps(field)).toBe(0);
  });

  it('преобразует положительное значение КБ/с в ограниченный режим и обратно', () => {
    const field = kbpsToRateLimitField(2048);
    expect(field).toEqual({
      unlimited: false,
      kbpsText: '2048',
      lastLimitKbps: 2048,
    });
    expect(rateLimitFieldToKbps(field)).toBe(2048);
  });

  it('запоминает и восстанавливает лимит при переключении флага «без лимита»', () => {
    const limited = kbpsToRateLimitField(4096);
    const turnedOff = toggleRateLimitUnlimited(limited, true);
    expect(turnedOff.unlimited).toBe(true);
    expect(turnedOff.lastLimitKbps).toBe(4096);
    expect(rateLimitFieldToKbps(turnedOff)).toBe(0);

    const turnedOnAgain = toggleRateLimitUnlimited(turnedOff, false);
    expect(turnedOnAgain.unlimited).toBe(false);
    expect(turnedOnAgain.kbpsText).toBe('4096');
    expect(rateLimitFieldToKbps(turnedOnAgain)).toBe(4096);
  });

  it('валидирует ввод лимита в КБ/с', () => {
    expect(validateRateLimitKbps(true, 'abc')).toEqual({ ok: true, value: 0 });
    expect(validateRateLimitKbps(false, '')).toEqual({ ok: false, error: 'empty' });
    expect(validateRateLimitKbps(false, '12.5')).toEqual({ ok: false, error: 'notInteger' });
    expect(validateRateLimitKbps(false, '0')).toEqual({ ok: false, error: 'mustBePositive' });
    expect(validateRateLimitKbps(false, '-100')).toEqual({ ok: false, error: 'mustBePositive' });
    expect(validateRateLimitKbps(false, '1024')).toEqual({ ok: true, value: 1024 });
  });
});

describe('validateIntRange и диапазоны сетевых параметров', () => {
  it('проверяет границы max_connections_total (1–1000)', () => {
    expect(validateIntRange('1', MAX_CONNECTIONS_MIN, MAX_CONNECTIONS_MAX)).toEqual({
      ok: true,
      value: 1,
    });
    expect(validateIntRange('1000', MAX_CONNECTIONS_MIN, MAX_CONNECTIONS_MAX)).toEqual({
      ok: true,
      value: 1000,
    });
    expect(validateIntRange('0', MAX_CONNECTIONS_MIN, MAX_CONNECTIONS_MAX)).toEqual({
      ok: false,
      error: 'outOfRange',
    });
    expect(validateIntRange('1001', MAX_CONNECTIONS_MIN, MAX_CONNECTIONS_MAX)).toEqual({
      ok: false,
      error: 'outOfRange',
    });
  });

  it('проверяет границы max_peers_per_share (1–64) и idle_disconnect_min (1–120)', () => {
    expect(validateIntRange('64', MAX_PEERS_PER_SHARE_MIN, MAX_PEERS_PER_SHARE_MAX)).toEqual({
      ok: true,
      value: 64,
    });
    expect(validateIntRange('65', MAX_PEERS_PER_SHARE_MIN, MAX_PEERS_PER_SHARE_MAX)).toEqual({
      ok: false,
      error: 'outOfRange',
    });
    expect(validateIntRange('120', IDLE_DISCONNECT_MIN, IDLE_DISCONNECT_MAX)).toEqual({
      ok: true,
      value: 120,
    });
    expect(validateIntRange('121', IDLE_DISCONNECT_MIN, IDLE_DISCONNECT_MAX)).toEqual({
      ok: false,
      error: 'outOfRange',
    });
  });

  it('отклоняет пустые и нецелые значения', () => {
    expect(validateIntRange('', 1, 100)).toEqual({ ok: false, error: 'empty' });
    expect(validateIntRange('10.5', 1, 100)).toEqual({ ok: false, error: 'notInteger' });
    expect(validateIntRange('abc', 1, 100)).toEqual({ ok: false, error: 'notInteger' });
  });
});

describe('validateNickname', () => {
  it('принимает валидный ник с обрезкой пробелов и учётом Unicode', () => {
    expect(validateNickname('  Мамору  ')).toEqual({ ok: true, value: 'Мамору' });
    expect(validateNickname('я'.repeat(32))).toEqual({ ok: true, value: 'я'.repeat(32) });
  });

  it('отклоняет пустой, слишком длинный и содержащий управляющие символы ник', () => {
    expect(validateNickname('   ')).toEqual({ ok: false, error: 'empty' });
    expect(validateNickname('я'.repeat(33))).toEqual({ ok: false, error: 'tooLong' });
    expect(validateNickname('Alex\nBot')).toEqual({ ok: false, error: 'controlChars' });
  });
});

describe('validateSettingsForm и hasFormChanges', () => {
  it('выполняет полный цикл преобразования Settings → draft → Settings', () => {
    const base = makeSettings({
      download_limit_kbps: 0,
      upload_limit_kbps: 2048,
      relay_url: 'https://relay.example.com',
      use_dht: true,
      onboarded: true,
    });
    const draft = settingsToFormDraft(base, 'Alex');
    expect(hasFormChanges(draft, base, 'Alex')).toBe(false);

    const validated = validateSettingsForm(draft, base);
    expect(validated.ok).toBe(true);
    if (validated.ok) {
      expect(validated.nickname).toBe('Alex');
      expect(validated.settings).toEqual(base);
    }
  });

  it('собирает ошибки по всем некорректным полям и отслеживает изменения', () => {
    const base = makeSettings();
    const draft = settingsToFormDraft(base, 'Alex');
    draft.nickname = '';
    draft.download_dir = '  ';
    draft.downloadLimit = { unlimited: false, kbpsText: '0', lastLimitKbps: 1024 };
    draft.maxConnectionsText = '1500';
    draft.maxPeersPerShareText = '0';
    draft.idleDisconnectMinText = '200';
    draft.relayUrlText = 'ftp://bad.example';

    expect(hasFormChanges(draft, base, 'Alex')).toBe(true);

    const validated = validateSettingsForm(draft, base);
    expect(validated.ok).toBe(false);
    if (!validated.ok) {
      expect(validated.errors).toEqual({
        nickname: 'empty',
        download_dir: 'empty',
        download_limit_kbps: 'mustBePositive',
        max_connections_total: 'outOfRange',
        max_peers_per_share: 'outOfRange',
        idle_disconnect_min: 'outOfRange',
        relay_url: 'invalidScheme',
      });
    }
  });
});

describe('parseServerSettingsError', () => {
  it('распознаёт серверную ошибку «invalid settings: …» и сопоставляет её с полем', () => {
    expect(
      parseServerSettingsError({
        code: 'Internal',
        message: 'invalid settings: relay_url must be an http(s) URL',
      }),
    ).toEqual({
      field: 'relay_url',
      message: 'invalid settings: relay_url must be an http(s) URL',
    });

    expect(
      parseServerSettingsError({
        code: 'Internal',
        message: 'invalid settings: max_peers_per_share must be 1..=64',
      }),
    ).toEqual({
      field: 'max_peers_per_share',
      message: 'invalid settings: max_peers_per_share must be 1..=64',
    });

    expect(
      parseServerSettingsError({
        code: 'Internal',
        message: 'invalid nickname: expected 1..=32 printable characters',
      }),
    ).toEqual({
      field: 'nickname',
      message: 'invalid nickname: expected 1..=32 printable characters',
    });
  });

  it('возвращает null для несвязанных ошибок', () => {
    expect(parseServerSettingsError({ code: 'Io', message: 'disk error' })).toBeNull();
    expect(parseServerSettingsError(new Error('network failure'))).toBeNull();
  });
});

function collectKeys(obj: Record<string, unknown>, prefix = ''): string[] {
  const out: string[] = [];
  for (const [k, v] of Object.entries(obj)) {
    const path = prefix ? `${prefix}.${k}` : k;
    if (v && typeof v === 'object' && !Array.isArray(v)) {
      out.push(...collectKeys(v as Record<string, unknown>, path));
    } else {
      out.push(path);
    }
  }
  return out.sort();
}

describe('i18n ключи для settings и onboarding', () => {
  it('совпадают в ru.json и en.json', () => {
    expect(collectKeys(ru.settings)).toEqual(collectKeys(en.settings));
    expect(collectKeys(ru.onboarding)).toEqual(collectKeys(en.onboarding));
  });
});

describe('mockApi: настройки, onboarded и app_restart_required', () => {
  it('отслеживает изменения relay_url/use_dht и сбрасывает флаг после app_restart', async () => {
    const initial = await api.settingsGet();
    expect(typeof initial.onboarded).toBe('boolean');
    expect(await api.appRestartRequired()).toBe(false);

    const updated = await api.settingsSet({
      ...initial,
      relay_url: 'https://relay.example.com',
      use_dht: true,
      onboarded: true,
    });
    expect(updated.relay_url).toBe('https://relay.example.com');
    expect(updated.use_dht).toBe(true);
    expect(await api.appRestartRequired()).toBe(true);

    await api.appRestart();
    expect(await api.appRestartRequired()).toBe(false);

    // Восстанавливаем исходные мок-настройки
    await api.settingsSet(initial);
    await api.appRestart();
  });

  it('возвращает ошибку invalid settings при невалидном relay_url', async () => {
    const initial = await api.settingsGet();
    await expect(
      api.settingsSet({ ...initial, relay_url: 'ftp://invalid.example' }),
    ).rejects.toMatchObject({
      code: 'Internal',
      message: expect.stringContaining('invalid settings:'),
    });
  });
});

