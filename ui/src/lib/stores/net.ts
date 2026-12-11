import { writable } from 'svelte/store';
import { api, events, type NetStatus, type UnlistenFn } from '$lib/api';

const DEFAULT_NET_STATUS: NetStatus = {
  online: false,
  relay_url: null,
  home_relay: null,
  direct_addrs_count: 0,
};

const rawNetStatus = writable<NetStatus>(DEFAULT_NET_STATUS);

export const netStatus = {
  subscribe: rawNetStatus.subscribe,
};

export async function refreshNetStatus(): Promise<NetStatus> {
  const status = await api.netStatus();
  rawNetStatus.set(status);
  return status;
}

export async function initNetStore(): Promise<UnlistenFn> {
  let unlisten: UnlistenFn | null = null;
  try {
    unlisten = await events.onNetStatus((status) => {
      rawNetStatus.set(status);
    });
  } catch {
    // Ignore listener failure in restricted contexts
  }

  try {
    await refreshNetStatus();
  } catch {
    // Keep default offline status if backend is not ready yet
  }

  return () => {
    unlisten?.();
  };
}
