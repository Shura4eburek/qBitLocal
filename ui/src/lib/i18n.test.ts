import { beforeEach, describe, expect, it } from 'vitest';
import { getLocale, locale, setLocale, t } from './i18n';

describe('i18n', () => {
  beforeEach(() => {
    setLocale('ru');
  });

  it('defaults to ru and switches locale via setLocale and store', () => {
    expect(getLocale()).toBe('ru');
    expect(t('nav.transfers')).toBe('Передачи');

    setLocale('en');
    expect(getLocale()).toBe('en');
    expect(t('nav.transfers')).toBe('Transfers');

    locale.set('ru');
    expect(t('nav.rooms')).toBe('Комнаты');
  });

  it('interpolates parameters and supports explicit locale override', () => {
    expect(t('transfers.peersCount', { count: 4 })).toBe('4 участн.');
    expect(t('transfers.peersCount', { count: 4 }, 'en')).toBe('4 peers');
    expect(t('transfers.eta', { eta: '2m 15s' }, 'en')).toBe('2m 15s left');
  });

  it('returns the key itself when translation is missing', () => {
    expect(t('non.existent.key')).toBe('non.existent.key');
  });
});
