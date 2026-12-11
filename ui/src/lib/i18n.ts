import { get, writable } from 'svelte/store';
import { createSubscriber } from 'svelte/reactivity';
import ru from '../locales/ru.json';
import en from '../locales/en.json';

export type Locale = 'ru' | 'en';

export type TranslationParams = Record<string, string | number>;

type NestedRecord = { [key: string]: string | NestedRecord };

type FlattenKeys<T, Prefix extends string = ''> = {
  [K in keyof T & string]: T[K] extends string
    ? `${Prefix}${K}`
    : FlattenKeys<T[K], `${Prefix}${K}.`>;
}[keyof T & string];

export type TranslationKey = FlattenKeys<typeof ru>;

const dictionaries: Record<Locale, NestedRecord> = { ru, en };

const rawLocale = writable<Locale>('ru');

const subscribeLocaleSignal = createSubscriber((update) => {
  return rawLocale.subscribe(() => {
    update();
  });
});

export const locale = {
  subscribe: rawLocale.subscribe,
  set(next: Locale) {
    rawLocale.set(next);
  },
  update: rawLocale.update,
};

export function setLocale(next: Locale): void {
  rawLocale.set(next);
}

export function getLocale(): Locale {
  subscribeLocaleSignal();
  return get(rawLocale);
}

function resolvePath(dict: NestedRecord, key: string): string | undefined {
  const parts = key.split('.');
  let current: string | NestedRecord | undefined = dict;
  for (const part of parts) {
    if (current == null || typeof current === 'string') {
      return undefined;
    }
    current = current[part];
  }
  return typeof current === 'string' ? current : undefined;
}

function interpolate(template: string, params?: TranslationParams): string {
  if (!params) return template;
  return template.replace(/\{(\w+)\}/g, (match, token: string) => {
    const val = params[token];
    return val !== undefined ? String(val) : match;
  });
}

/**
 * Translates a dot-separated key for the active locale (or an explicit locale).
 * Automatically reactive inside Svelte 5 templates and `$derived` expressions.
 */
export function t(
  key: TranslationKey | (string & {}),
  params?: TranslationParams,
  explicitLocale?: Locale,
): string {
  const activeLocale = explicitLocale ?? getLocale();
  const template =
    resolvePath(dictionaries[activeLocale], key) ??
    resolvePath(dictionaries.en, key) ??
    resolvePath(dictionaries.ru, key) ??
    key;
  return interpolate(template, params);
}
