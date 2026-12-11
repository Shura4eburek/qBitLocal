import { describe, expect, it } from 'vitest';
import { formatBytes, formatEta, formatRelativeTime, formatSpeed } from './format';

describe('formatBytes', () => {
  it('handles zero, negative, and non-finite inputs', () => {
    expect(formatBytes(0, 'en')).toBe('0 B');
    expect(formatBytes(0, 'ru')).toBe('0 Б');
    expect(formatBytes(-500, 'en')).toBe('0 B');
    expect(formatBytes(Number.NaN, 'ru')).toBe('0 Б');
    expect(formatBytes(Number.POSITIVE_INFINITY, 'en')).toBe('0 B');
  });

  it('formats bytes and IEC multiples in en and ru', () => {
    expect(formatBytes(512, 'en')).toBe('512 B');
    expect(formatBytes(512, 'ru')).toBe('512 Б');
    expect(formatBytes(1024, 'en')).toBe('1 KB');
    expect(formatBytes(1024, 'ru')).toBe('1 КБ');
    expect(formatBytes(1536, 'en')).toBe('1.5 KB');
    expect(formatBytes(1536, 'ru')).toBe('1,5 КБ');
    expect(formatBytes(12.4 * 1024 * 1024, 'en')).toBe('12.4 MB');
    expect(formatBytes(12.4 * 1024 * 1024, 'ru')).toBe('12,4 МБ');
    expect(formatBytes(256 * 1024 * 1024, 'en')).toBe('256 MB');
    expect(formatBytes(2.75 * 1024 ** 3, 'en')).toBe('2.75 GB');
    expect(formatBytes(2.75 * 1024 ** 3, 'ru')).toBe('2,75 ГБ');
    expect(formatBytes(1.5 * 1024 ** 4, 'en')).toBe('1.5 TB');
    expect(formatBytes(1.5 * 1024 ** 4, 'ru')).toBe('1,5 ТБ');
  });
});

describe('formatSpeed', () => {
  it('formats zero and active transfer speeds', () => {
    expect(formatSpeed(0, 'en')).toBe('0 B/s');
    expect(formatSpeed(0, 'ru')).toBe('0 Б/с');
    expect(formatSpeed(1024 * 1024, 'en')).toBe('1 MB/s');
    expect(formatSpeed(1024 * 1024, 'ru')).toBe('1 МБ/с');
    expect(formatSpeed(48.6 * 1024 * 1024, 'en')).toBe('48.6 MB/s');
    expect(formatSpeed(48.6 * 1024 * 1024, 'ru')).toBe('48,6 МБ/с');
  });
});

describe('formatEta', () => {
  it('handles unknown or invalid ETA', () => {
    expect(formatEta(null, 'en')).toBe('—');
    expect(formatEta(undefined, 'ru')).toBe('—');
    expect(formatEta(-5, 'en')).toBe('—');
    expect(formatEta(Number.POSITIVE_INFINITY, 'ru')).toBe('—');
  });

  it('formats sub-second, seconds, minutes, hours, and days', () => {
    expect(formatEta(0, 'en')).toBe('0s');
    expect(formatEta(0, 'ru')).toBe('0 с');
    expect(formatEta(0.4, 'en')).toBe('< 1s');
    expect(formatEta(0.4, 'ru')).toBe('< 1 с');
    expect(formatEta(42, 'en')).toBe('42s');
    expect(formatEta(42, 'ru')).toBe('42 с');
    expect(formatEta(120, 'en')).toBe('2m');
    expect(formatEta(120, 'ru')).toBe('2 мин');
    expect(formatEta(135, 'en')).toBe('2m 15s');
    expect(formatEta(135, 'ru')).toBe('2 мин 15 с');
    expect(formatEta(3600, 'en')).toBe('1h');
    expect(formatEta(3600, 'ru')).toBe('1 ч');
    expect(formatEta(5400, 'en')).toBe('1h 30m');
    expect(formatEta(5400, 'ru')).toBe('1 ч 30 мин');
    expect(formatEta(90000, 'en')).toBe('1d 1h');
    expect(formatEta(90000, 'ru')).toBe('1 д 1 ч');
    expect(formatEta(172800, 'en')).toBe('2d');
    expect(formatEta(172800, 'ru')).toBe('2 д');
  });
});

describe('formatRelativeTime', () => {
  const now = new Date('2026-12-11T12:00:00Z').getTime();

  it('formats just now', () => {
    expect(formatRelativeTime(now - 10_000, 'en', now)).toBe('just now');
    expect(formatRelativeTime(now - 10_000, 'ru', now)).toBe('только что');
    expect(formatRelativeTime(now + 20_000, 'ru', now)).toBe('только что');
  });

  it('formats Russian plurals accurately', () => {
    expect(formatRelativeTime(now - 60_000, 'ru', now)).toBe('1 минуту назад');
    expect(formatRelativeTime(now - 3 * 60_000, 'ru', now)).toBe('3 минуты назад');
    expect(formatRelativeTime(now - 5 * 60_000, 'ru', now)).toBe('5 минут назад');
    expect(formatRelativeTime(now - 11 * 60_000, 'ru', now)).toBe('11 минут назад');
    expect(formatRelativeTime(now - 21 * 60_000, 'ru', now)).toBe('21 минуту назад');
    expect(formatRelativeTime(now - 2 * 3600_000, 'ru', now)).toBe('2 часа назад');
    expect(formatRelativeTime(now - 5 * 86400_000, 'ru', now)).toBe('5 дней назад');
    expect(formatRelativeTime(now - 2 * 365 * 86400_000, 'ru', now)).toBe('2 года назад');
  });

  it('formats English past and future timestamps', () => {
    expect(formatRelativeTime(now - 60_000, 'en', now)).toBe('1 minute ago');
    expect(formatRelativeTime(now - 5 * 60_000, 'en', now)).toBe('5 minutes ago');
    expect(formatRelativeTime(now - 3600_000, 'en', now)).toBe('1 hour ago');
    expect(formatRelativeTime(now - 3 * 86400_000, 'en', now)).toBe('3 days ago');
    expect(formatRelativeTime(now - 65 * 86400_000, 'en', now)).toBe('2 months ago');
    expect(formatRelativeTime(now + 5 * 60_000, 'en', now)).toBe('in 5 minutes');
    expect(formatRelativeTime(now + 5 * 60_000, 'ru', now)).toBe('через 5 минут');
  });

  it('promotes boundary values cleanly', () => {
    expect(formatRelativeTime(now - 59 * 60_000 - 45_000, 'en', now)).toBe('1 hour ago');
    expect(formatRelativeTime(new Date(now - 23 * 3600_000 - 45 * 60_000), 'en', now)).toBe(
      '1 day ago',
    );
  });

  it('handles invalid dates', () => {
    expect(formatRelativeTime(Number.NaN, 'en', now)).toBe('—');
  });
});
