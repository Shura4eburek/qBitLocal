import { writable } from 'svelte/store';

export type ToastVariant = 'info' | 'success' | 'warning' | 'error';

export interface ToastItem {
  id: string;
  variant: ToastVariant;
  message: string;
  title?: string;
  duration: number;
}

export interface ToastOptions {
  variant?: ToastVariant;
  title?: string;
  duration?: number;
}

const DEFAULT_DURATION = 4200;
const MAX_TOASTS = 5;

const store = writable<ToastItem[]>([]);
const timers = new Map<string, ReturnType<typeof setTimeout>>();

let seq = 0;

function clearTimer(id: string) {
  const handle = timers.get(id);
  if (handle !== undefined) {
    clearTimeout(handle);
    timers.delete(id);
  }
}

function dismiss(id: string): void {
  clearTimer(id);
  store.update((items) => items.filter((item) => item.id !== id));
}

function clear(): void {
  for (const id of timers.keys()) {
    clearTimer(id);
  }
  store.set([]);
}

function push(message: string, options: ToastOptions = {}): string {
  const id = `toast-${++seq}`;
  const item: ToastItem = {
    id,
    variant: options.variant ?? 'info',
    title: options.title,
    message,
    duration: options.duration ?? DEFAULT_DURATION,
  };

  store.update((items) => {
    const next = [...items, item];
    if (next.length > MAX_TOASTS) {
      const removed = next.splice(0, next.length - MAX_TOASTS);
      for (const old of removed) {
        clearTimer(old.id);
      }
    }
    return next;
  });

  if (item.duration > 0) {
    const handle = setTimeout(() => {
      dismiss(id);
    }, item.duration);
    timers.set(id, handle);
  }

  return id;
}

export const toasts = {
  subscribe: store.subscribe,
};

export const toast = {
  push,
  dismiss,
  clear,
  info: (message: string, options?: Omit<ToastOptions, 'variant'>) =>
    push(message, { ...options, variant: 'info' }),
  success: (message: string, options?: Omit<ToastOptions, 'variant'>) =>
    push(message, { ...options, variant: 'success' }),
  warning: (message: string, options?: Omit<ToastOptions, 'variant'>) =>
    push(message, { ...options, variant: 'warning' }),
  error: (message: string, options?: Omit<ToastOptions, 'variant'>) =>
    push(message, { ...options, variant: 'error' }),
};
