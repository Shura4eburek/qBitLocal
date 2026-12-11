export type FormatLocale = 'ru' | 'en';

const BYTE_UNITS: Record<FormatLocale, readonly string[]> = {
  en: ['B', 'KB', 'MB', 'GB', 'TB', 'PB'],
  ru: ['Б', 'КБ', 'МБ', 'ГБ', 'ТБ', 'ПБ'],
};

const SPEED_SUFFIX: Record<FormatLocale, string> = {
  en: '/s',
  ru: '/с',
};

function formatNumber(value: number, maxDecimals: number, locale: FormatLocale): string {
  const fixed = value.toFixed(maxDecimals);
  const trimmed = maxDecimals > 0 ? fixed.replace(/\.?0+$/, '') : fixed;
  const normalized = trimmed === '-0' ? '0' : trimmed;
  return locale === 'ru' ? normalized.replace('.', ',') : normalized;
}

function pluralRu(n: number, one: string, few: string, many: string): string {
  const abs = Math.abs(n) % 100;
  const last = abs % 10;
  if (abs >= 11 && abs <= 19) return many;
  if (last === 1) return one;
  if (last >= 2 && last <= 4) return few;
  return many;
}

function pluralEn(n: number, one: string, many: string): string {
  return Math.abs(n) === 1 ? one : many;
}

/**
 * Formats byte count into human-readable IEC-base (1024) string.
 */
export function formatBytes(bytes: number, locale: FormatLocale = 'ru'): string {
  const units = BYTE_UNITS[locale];
  if (!Number.isFinite(bytes) || bytes <= 0) {
    return `0 ${units[0]}`;
  }

  let value = bytes;
  let unitIndex = 0;

  while (value >= 1024 && unitIndex < units.length - 1) {
    value /= 1024;
    unitIndex += 1;
  }

  if (unitIndex === 0) {
    return `${Math.round(value)} ${units[0]}`;
  }

  const maxDecimals = value >= 100 ? 0 : value >= 10 ? 1 : 2;
  return `${formatNumber(value, maxDecimals, locale)} ${units[unitIndex]}`;
}

/**
 * Formats transfer speed in bytes per second.
 */
export function formatSpeed(bytesPerSecond: number, locale: FormatLocale = 'ru'): string {
  return `${formatBytes(bytesPerSecond, locale)}${SPEED_SUFFIX[locale]}`;
}

/**
 * Formats remaining time (ETA) in seconds.
 * Returns "—" for unknown, negative, or non-finite values.
 */
export function formatEta(
  seconds: number | null | undefined,
  locale: FormatLocale = 'ru',
): string {
  if (seconds == null || !Number.isFinite(seconds) || seconds < 0) {
    return '—';
  }

  if (seconds === 0) {
    return locale === 'ru' ? '0 с' : '0s';
  }

  if (seconds < 1) {
    return locale === 'ru' ? '< 1 с' : '< 1s';
  }

  const total = Math.round(seconds);

  if (total < 60) {
    return locale === 'ru' ? `${total} с` : `${total}s`;
  }

  if (total < 3600) {
    const minutes = Math.floor(total / 60);
    const secs = total % 60;
    if (secs === 0) {
      return locale === 'ru' ? `${minutes} мин` : `${minutes}m`;
    }
    return locale === 'ru' ? `${minutes} мин ${secs} с` : `${minutes}m ${secs}s`;
  }

  if (total < 86400) {
    const hours = Math.floor(total / 3600);
    const minutes = Math.floor((total % 3600) / 60);
    if (minutes === 0) {
      return locale === 'ru' ? `${hours} ч` : `${hours}h`;
    }
    return locale === 'ru' ? `${hours} ч ${minutes} мин` : `${hours}h ${minutes}m`;
  }

  const days = Math.floor(total / 86400);
  const hours = Math.floor((total % 86400) / 3600);
  if (hours === 0) {
    return locale === 'ru' ? `${days} д` : `${days}d`;
  }
  return locale === 'ru' ? `${days} д ${hours} ч` : `${days}d ${hours}h`;
}

/**
 * Formats a timestamp (Date or unix ms) relative to `now`.
 */
export function formatRelativeTime(
  timestamp: Date | number,
  locale: FormatLocale = 'ru',
  now: Date | number = Date.now(),
): string {
  const targetMs = timestamp instanceof Date ? timestamp.getTime() : timestamp;
  const nowMs = now instanceof Date ? now.getTime() : now;

  if (!Number.isFinite(targetMs) || !Number.isFinite(nowMs)) {
    return '—';
  }

  const diffSec = Math.round((nowMs - targetMs) / 1000);
  const absSec = Math.abs(diffSec);

  if (absSec < 45) {
    return locale === 'ru' ? 'только что' : 'just now';
  }

  const isPast = diffSec >= 0;
  const wrap = (amountText: string): string => {
    if (locale === 'ru') {
      return isPast ? `${amountText} назад` : `через ${amountText}`;
    }
    return isPast ? `${amountText} ago` : `in ${amountText}`;
  };

  const minutes = Math.round(absSec / 60);
  if (minutes < 60) {
    const unit =
      locale === 'ru'
        ? pluralRu(minutes, 'минуту', 'минуты', 'минут')
        : pluralEn(minutes, 'minute', 'minutes');
    return wrap(`${minutes} ${unit}`);
  }

  const hours = Math.round(absSec / 3600);
  if (hours < 24) {
    const unit =
      locale === 'ru'
        ? pluralRu(hours, 'час', 'часа', 'часов')
        : pluralEn(hours, 'hour', 'hours');
    return wrap(`${hours} ${unit}`);
  }

  const days = Math.round(absSec / 86400);
  if (days < 30) {
    const unit =
      locale === 'ru'
        ? pluralRu(days, 'день', 'дня', 'дней')
        : pluralEn(days, 'day', 'days');
    return wrap(`${days} ${unit}`);
  }

  const months = Math.max(1, Math.round(days / 30));
  if (months < 12) {
    const unit =
      locale === 'ru'
        ? pluralRu(months, 'месяц', 'месяца', 'месяцев')
        : pluralEn(months, 'month', 'months');
    return wrap(`${months} ${unit}`);
  }

  const years = Math.max(1, Math.round(days / 365));
  const unit =
    locale === 'ru'
      ? pluralRu(years, 'год', 'года', 'лет')
      : pluralEn(years, 'year', 'years');
  return wrap(`${years} ${unit}`);
}
