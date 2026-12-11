import { derived, get, writable } from 'svelte/store';
import {
  api,
  events,
  type ConnType,
  type DownloadDto,
  type DownloadState,
  type ShareDto,
  type ShareState,
  type TransferKind,
  type TransferProgressItem,
  type TransferStateEvent,
  type UnlistenFn,
} from '$lib/api';

export interface TransferItem {
  key: string;
  id: string;
  kind: TransferKind;
  name: string;
  totalBytes: number;
  doneBytes: number;
  uploadedBytes: number;
  state: ShareState | DownloadState;
  downRate: number;
  upRate: number;
  etaS: number | null;
  peers: number;
  connType: ConnType;
  error: string | null;
  createdAt: number;
  fileCount?: number;
  targetDir?: string;
  queuePos?: number | null;
}

const SHARE_ONLY_STATES = new Set<string>(['Preparing', 'Active', 'Stopped']);
const DOWNLOAD_ONLY_STATES = new Set<string>([
  'Queued',
  'Connecting',
  'Downloading',
  'WaitingForPeers',
  'Verifying',
  'Exporting',
  'Completed',
]);
const IDLE_STATES = new Set<string>([
  'Paused',
  'Stopped',
  'Completed',
  'Error',
  'WaitingForPeers',
  'Queued',
]);

export function transferKey(kind: TransferKind, id: string): string {
  return `${kind}:${id}`;
}

export function shareDtoToItem(dto: ShareDto, prev?: TransferItem): TransferItem {
  const isPreparing = dto.state === 'Preparing';
  return {
    key: transferKey('share', dto.id),
    id: dto.id,
    kind: 'share',
    name: dto.name,
    totalBytes: dto.totalSize,
    doneBytes: isPreparing ? (prev?.doneBytes ?? 0) : dto.totalSize,
    uploadedBytes: dto.uploadedBytes,
    state: dto.state,
    downRate: 0,
    upRate: dto.state === 'Active' ? (prev?.upRate ?? 0) : 0,
    etaS: null,
    peers: dto.state === 'Active' ? (prev?.peers ?? 0) : 0,
    connType: dto.connType ?? prev?.connType ?? 'None',
    error: dto.state === 'Error' ? (dto.error ?? prev?.error ?? null) : null,
    createdAt: dto.createdAt,
    fileCount: dto.fileCount,
  };
}

export function downloadDtoToItem(dto: DownloadDto, prev?: TransferItem): TransferItem {
  const isIdle = IDLE_STATES.has(dto.state);
  return {
    key: transferKey('download', dto.id),
    id: dto.id,
    kind: 'download',
    name: dto.name,
    totalBytes: dto.totalBytes,
    doneBytes: dto.state === 'Completed' && dto.totalBytes > 0 ? dto.totalBytes : dto.downloadedBytes,
    uploadedBytes: prev?.uploadedBytes ?? 0,
    state: dto.state,
    downRate: isIdle ? 0 : (prev?.downRate ?? 0),
    upRate: isIdle ? 0 : (prev?.upRate ?? 0),
    etaS: isIdle ? null : (prev?.etaS ?? null),
    peers: dto.state === 'Completed' || dto.state === 'Paused' ? 0 : (prev?.peers ?? 0),
    connType: dto.connType,
    error: dto.state === 'Error' ? (dto.error ?? prev?.error ?? null) : null,
    createdAt: dto.createdAt ?? prev?.createdAt ?? Date.now(),
    targetDir: dto.targetDir,
    queuePos: dto.state === 'Queued' ? (dto.queuePos ?? prev?.queuePos ?? null) : null,
  };
}

function sortStable(items: TransferItem[]): TransferItem[] {
  return [...items].sort((a, b) => {
    if (b.createdAt !== a.createdAt) {
      return b.createdAt - a.createdAt;
    }
    return a.key.localeCompare(b.key);
  });
}

/**
 * Merges a full snapshot of shares and downloads while preserving live runtime metrics
 * (rates, ETA, peer count) from previous state where appropriate.
 */
export function mergeTransferLists(
  current: TransferItem[],
  shares: ShareDto[],
  downloads: DownloadDto[],
): TransferItem[] {
  const prevByKey = new Map(current.map((item) => [item.key, item]));
  const next: TransferItem[] = [];

  for (const s of shares) {
    next.push(shareDtoToItem(s, prevByKey.get(transferKey('share', s.id))));
  }
  for (const d of downloads) {
    next.push(downloadDtoToItem(d, prevByKey.get(transferKey('download', d.id))));
  }

  return sortStable(next);
}

/**
 * Pure reducer for `transfer://progress` batches (emitted every 500 ms).
 * Preserves item order so lists never jump on progress ticks.
 */
export function mergeProgressBatch(
  current: TransferItem[],
  batch: TransferProgressItem[],
): TransferItem[] {
  if (batch.length === 0 || current.length === 0) {
    return current;
  }

  const updates = new Map<string, TransferProgressItem>();
  for (const p of batch) {
    updates.set(transferKey(p.kind, p.id), p);
  }

  let changed = false;
  const next = current.map((item) => {
    const p = updates.get(item.key);
    if (!p) return item;

    changed = true;
    const nextState = (p.state || item.state) as ShareState | DownloadState;
    const nextTotal = p.total > 0 ? p.total : item.totalBytes;
    const nextDone =
      nextState === 'Completed' && nextTotal > 0 ? nextTotal : Math.max(0, p.done);
    const isIdle = IDLE_STATES.has(nextState);

    return {
      ...item,
      state: nextState,
      doneBytes: nextDone,
      totalBytes: nextTotal,
      // For a share the core reports the uploaded bytes in `done`.
      uploadedBytes:
        item.kind === 'share' ? Math.max(item.uploadedBytes, p.done) : item.uploadedBytes,
      downRate: isIdle ? 0 : Math.max(0, p.down_rate),
      upRate: isIdle ? 0 : Math.max(0, p.up_rate),
      etaS: isIdle ? null : (p.eta_s ?? null),
      peers: nextState === 'Stopped' || nextState === 'Completed' ? 0 : Math.max(0, p.peers),
      error: nextState === 'Error' ? item.error : null,
      queuePos: nextState === 'Queued' ? (item.queuePos ?? null) : null,
    };
  });

  return changed ? next : current;
}

/**
 * Pure reducer for `transfer://state` events.
 * Disambiguates shares vs downloads when both share the same root_hash ID.
 */
export function mergeStateEvent(
  current: TransferItem[],
  event: TransferStateEvent,
): TransferItem[] {
  if (current.length === 0) {
    return current;
  }

  let changed = false;
  const next = current.map((item) => {
    if (item.id !== event.id) return item;

    if (item.kind === 'share' && DOWNLOAD_ONLY_STATES.has(event.state)) {
      return item;
    }
    if (item.kind === 'download' && SHARE_ONLY_STATES.has(event.state)) {
      return item;
    }

    changed = true;
    const nextState = event.state as ShareState | DownloadState;
    const isIdle = IDLE_STATES.has(nextState);

    return {
      ...item,
      state: nextState,
      error: nextState === 'Error' ? (event.error ?? item.error ?? null) : null,
      downRate: isIdle ? 0 : item.downRate,
      upRate: isIdle ? 0 : item.upRate,
      etaS: isIdle ? null : item.etaS,
      peers: nextState === 'Stopped' || nextState === 'Completed' || nextState === 'Paused'
        ? 0
        : item.peers,
      doneBytes: nextState === 'Completed' && item.totalBytes > 0 ? item.totalBytes : item.doneBytes,
      queuePos: nextState === 'Queued' ? (item.queuePos ?? null) : null,
    };
  });

  return changed ? next : current;
}

export function upsertTransferItem(current: TransferItem[], incoming: TransferItem): TransferItem[] {
  const idx = current.findIndex((item) => item.key === incoming.key);
  if (idx === -1) {
    return sortStable([incoming, ...current]);
  }
  const copy = [...current];
  copy[idx] = incoming;
  return copy;
}

/* ==========================================================================
   Reactive Store
   ========================================================================== */

const rawItems = writable<TransferItem[]>([]);
const rawLoading = writable(false);

export const transfers = {
  subscribe: rawItems.subscribe,
};

export const transfersLoading = {
  subscribe: rawLoading.subscribe,
};

export const activeTransferCount = derived(rawItems, ($items) =>
  $items.filter(
    (item) =>
      item.state === 'Preparing' ||
      item.state === 'Active' ||
      item.state === 'Queued' ||
      item.state === 'Connecting' ||
      item.state === 'Downloading' ||
      item.state === 'Verifying' ||
      item.state === 'Exporting',
  ).length,
);

export function getTransferByKey(kind: TransferKind, id: string): TransferItem | undefined {
  const key = transferKey(kind, id);
  return get(rawItems).find((item) => item.key === key);
}

export function upsertShare(dto: ShareDto): void {
  rawItems.update((items) => {
    const prev = items.find((i) => i.key === transferKey('share', dto.id));
    return upsertTransferItem(items, shareDtoToItem(dto, prev));
  });
}

export function upsertDownload(dto: DownloadDto): void {
  rawItems.update((items) => {
    const prev = items.find((i) => i.key === transferKey('download', dto.id));
    return upsertTransferItem(items, downloadDtoToItem(dto, prev));
  });
}

export async function refreshTransfers(): Promise<void> {
  rawLoading.set(true);
  try {
    const [shares, downloads] = await Promise.all([api.shareList(), api.downloadList()]);
    rawItems.update((current) => mergeTransferLists(current, shares, downloads));
  } finally {
    rawLoading.set(false);
  }
}

export async function pauseTransfer(kind: TransferKind, id: string): Promise<void> {
  if (kind === 'share') {
    await api.sharePause({ id });
  } else {
    await api.downloadPause({ id });
  }
  rawItems.update((items) => mergeStateEvent(items, { id, state: 'Paused' }));
}

export async function resumeTransfer(kind: TransferKind, id: string): Promise<void> {
  if (kind === 'share') {
    await api.shareResume({ id });
    rawItems.update((items) => mergeStateEvent(items, { id, state: 'Active' }));
  } else {
    await api.downloadResume({ id });
    rawItems.update((items) => mergeStateEvent(items, { id, state: 'Connecting' }));
  }
}

export async function removeTransfer(
  kind: TransferKind,
  id: string,
  deleteFiles = false,
): Promise<void> {
  if (kind === 'share') {
    await api.shareStop({ id });
  } else {
    await api.downloadRemove({ id, deleteFiles });
  }
  const key = transferKey(kind, id);
  rawItems.update((items) => items.filter((item) => item.key !== key));
}

export async function openDownloadFolder(id: string): Promise<void> {
  await api.downloadOpenFolder({ id });
}

let refreshTimer: ReturnType<typeof setTimeout> | null = null;

/** Reloads the lists once when an event mentions a transfer the store does not know yet
 * (restored at start, started outside the UI). `pending:` ids are shares being imported. */
function refreshIfUnknown(refs: { id: string; kind?: TransferKind }[]): void {
  if (refreshTimer) return;
  const known = new Set(get(rawItems).map((i) => i.id));
  const unknown = refs.some((r) => !r.id.startsWith('pending:') && !known.has(r.id));
  if (!unknown) return;
  refreshTimer = setTimeout(() => {
    refreshTimer = null;
    void refreshTransfers().catch(() => {});
  }, 300);
}

export async function initTransfersStore(): Promise<UnlistenFn> {
  const unlisteners: UnlistenFn[] = [];

  try {
    unlisteners.push(
      await events.onTransferProgress((batch) => {
        rawItems.update((items) => mergeProgressBatch(items, batch));
        refreshIfUnknown(batch);
      }),
    );
    unlisteners.push(
      await events.onTransferState((event) => {
        rawItems.update((items) => mergeStateEvent(items, event));
        refreshIfUnknown([event]);
      }),
    );
  } catch {
    // Ignore listener setup error in non-interactive test environments
  }

  try {
    await refreshTransfers();
  } catch {
    // Keep empty list if backend is unavailable
  }

  return () => {
    for (const unlisten of unlisteners) {
      unlisten();
    }
  };
}
