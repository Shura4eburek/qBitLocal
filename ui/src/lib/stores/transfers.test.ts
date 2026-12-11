import { describe, expect, it } from 'vitest';
import type { DownloadDto, ShareDto, TransferProgressItem } from '$lib/api';
import {
  downloadDtoToItem,
  mergeProgressBatch,
  mergeStateEvent,
  mergeTransferLists,
  shareDtoToItem,
  transferKey,
  upsertTransferItem,
  type TransferItem,
} from './transfers';
import { buildFileTree, flattenFileTree } from '$lib/fileTree';
import { formatAppError } from '$lib/errors';

function makeShare(overrides: Partial<ShareDto> = {}): ShareDto {
  return {
    id: 'hash-share-1',
    name: 'Archive.tar',
    totalSize: 1000,
    fileCount: 1,
    state: 'Active',
    createdAt: 2000,
    uploadedBytes: 250,
    connType: 'Direct',
    ...overrides,
  };
}

function makeDownload(overrides: Partial<DownloadDto> = {}): DownloadDto {
  return {
    id: 'hash-dl-1',
    name: 'Movie.mkv',
    totalBytes: 2000,
    downloadedBytes: 500,
    targetDir: 'C:\\Downloads\\qBitLocal',
    state: 'Downloading',
    connType: 'Relay',
    createdAt: 1000,
    ...overrides,
  };
}

describe('transfers store reducers', () => {
  it('merges share and download lists in stable createdAt descending order', () => {
    const items = mergeTransferLists(
      [],
      [makeShare({ id: 's1', createdAt: 100 }), makeShare({ id: 's2', createdAt: 300 })],
      [makeDownload({ id: 'd1', createdAt: 200 })],
    );

    expect(items.map((i) => i.key)).toEqual([
      transferKey('share', 's2'),
      transferKey('download', 'd1'),
      transferKey('share', 's1'),
    ]);
  });

  it('merges transfer://progress batch without reordering items', () => {
    const initial: TransferItem[] = [
      shareDtoToItem(makeShare({ id: 's1', createdAt: 300 })),
      downloadDtoToItem(makeDownload({ id: 'd1', createdAt: 200 })),
    ];

    const batch: TransferProgressItem[] = [
      {
        id: 'd1',
        kind: 'download',
        state: 'Downloading',
        done: 1200,
        total: 2000,
        down_rate: 45_000,
        up_rate: 5_000,
        eta_s: 18,
        peers: 3,
      },
      {
        id: 's1',
        kind: 'share',
        state: 'Active',
        done: 1000,
        total: 1000,
        down_rate: 0,
        up_rate: 80_000,
        eta_s: null,
        peers: 2,
      },
    ];

    const merged = mergeProgressBatch(initial, batch);

    expect(merged.map((i) => i.key)).toEqual([initial[0].key, initial[1].key]);
    expect(merged[0].upRate).toBe(80_000);
    expect(merged[0].peers).toBe(2);
    // Share progress carries the uploaded bytes in `done`.
    expect(merged[0].uploadedBytes).toBe(1000);
    expect(merged[1].uploadedBytes).toBe(initial[1].uploadedBytes);
    expect(merged[1].doneBytes).toBe(1200);
    expect(merged[1].downRate).toBe(45_000);
    expect(merged[1].upRate).toBe(5_000);
    expect(merged[1].etaS).toBe(18);
    expect(merged[1].peers).toBe(3);
  });

  it('keeps share and download distinct when both have the same root_hash ID', () => {
    const sameId = 'blake3-same-root';
    const initial: TransferItem[] = [
      shareDtoToItem(makeShare({ id: sameId, state: 'Active', createdAt: 200 })),
      downloadDtoToItem(makeDownload({ id: sameId, state: 'Downloading', createdAt: 100 })),
    ];

    const afterProgress = mergeProgressBatch(initial, [
      {
        id: sameId,
        kind: 'download',
        state: 'Downloading',
        done: 1500,
        total: 2000,
        down_rate: 12_000,
        up_rate: 0,
        eta_s: 42,
        peers: 1,
      },
    ]);

    expect(afterProgress[0].kind).toBe('share');
    expect(afterProgress[0].downRate).toBe(0);
    expect(afterProgress[1].kind).toBe('download');
    expect(afterProgress[1].doneBytes).toBe(1500);
    expect(afterProgress[1].downRate).toBe(12_000);

    // Download-only state event should not alter the Share with the same ID
    const afterState = mergeStateEvent(afterProgress, {
      id: sameId,
      state: 'Completed',
    });

    expect(afterState[0].state).toBe('Active');
    expect(afterState[1].state).toBe('Completed');
    expect(afterState[1].doneBytes).toBe(2000);
    expect(afterState[1].downRate).toBe(0);
    expect(afterState[1].etaS).toBeNull();
    expect(afterState[1].peers).toBe(0);
  });

  it('merges transfer://state transitions, sets and clears errors, and zeroes rates on idle states', () => {
    const initial: TransferItem[] = [
      {
        ...downloadDtoToItem(makeDownload({ id: 'd1', state: 'Downloading' })),
        downRate: 90_000,
        upRate: 10_000,
        etaS: 15,
        peers: 4,
      },
    ];

    const paused = mergeStateEvent(initial, { id: 'd1', state: 'Paused' });
    expect(paused[0].state).toBe('Paused');
    expect(paused[0].downRate).toBe(0);
    expect(paused[0].upRate).toBe(0);
    expect(paused[0].etaS).toBeNull();
    expect(paused[0].peers).toBe(0);

    const errored = mergeStateEvent(paused, {
      id: 'd1',
      state: 'Error',
      error: 'Disk full',
    });
    expect(errored[0].state).toBe('Error');
    expect(errored[0].error).toBe('Disk full');

    const resumed = mergeStateEvent(errored, { id: 'd1', state: 'Connecting' });
    expect(resumed[0].state).toBe('Connecting');
    expect(resumed[0].error).toBeNull();
  });

  it('returns the exact same array reference when an event matches no known transfer', () => {
    const initial: TransferItem[] = [shareDtoToItem(makeShare({ id: 's1' }))];

    const afterProgress = mergeProgressBatch(initial, [
      {
        id: 'unknown',
        kind: 'download',
        state: 'Downloading',
        done: 10,
        total: 100,
        down_rate: 10,
        up_rate: 0,
        eta_s: 9,
        peers: 1,
      },
    ]);
    expect(afterProgress).toBe(initial);

    const afterState = mergeStateEvent(initial, { id: 'unknown', state: 'Paused' });
    expect(afterState).toBe(initial);
  });

  it('preserves live rates when full snapshot refreshes via mergeTransferLists', () => {
    const live: TransferItem[] = [
      {
        ...downloadDtoToItem(makeDownload({ id: 'd1', state: 'Downloading', downloadedBytes: 800 })),
        downRate: 64_000,
        etaS: 20,
        peers: 2,
      },
    ];

    const refreshed = mergeTransferLists(
      live,
      [],
      [makeDownload({ id: 'd1', state: 'Downloading', downloadedBytes: 900 })],
    );

    expect(refreshed[0].doneBytes).toBe(900);
    expect(refreshed[0].downRate).toBe(64_000);
    expect(refreshed[0].etaS).toBe(20);
    expect(refreshed[0].peers).toBe(2);
  });

  it('upserts new and existing items cleanly', () => {
    const s1 = shareDtoToItem(makeShare({ id: 's1', createdAt: 100 }));
    const s2 = shareDtoToItem(makeShare({ id: 's2', createdAt: 200 }));
    const list = upsertTransferItem([s1], s2);
    expect(list.map((i) => i.id)).toEqual(['s2', 's1']);

    const updated = upsertTransferItem(list, { ...s1, state: 'Paused' });
    expect(updated.find((i) => i.id === 's1')?.state).toBe('Paused');
  });

  it('preserves download queuePos while Queued and clears it on state transition', () => {
    const queued = downloadDtoToItem(
      makeDownload({ id: 'd-q', state: 'Queued', downloadedBytes: 0, queuePos: 3 }),
    );
    expect(queued.state).toBe('Queued');
    expect(queued.queuePos).toBe(3);

    const refreshed = mergeTransferLists(
      [queued],
      [],
      [makeDownload({ id: 'd-q', state: 'Queued', downloadedBytes: 0, queuePos: 2 })],
    );
    expect(refreshed[0].queuePos).toBe(2);

    const started = mergeStateEvent(refreshed, { id: 'd-q', state: 'Downloading' });
    expect(started[0].state).toBe('Downloading');
    expect(started[0].queuePos).toBeNull();
  });
});

describe('fileTree & errors helpers', () => {
  it('builds and flattens nested file tree preserving original indices', () => {
    const tree = buildFileTree([
      { path: 'README.md', size: 100 },
      { path: 'clips/a.mov', size: 500 },
      { path: 'clips/sub/b.mov', size: 700 },
    ]);

    const flat = flattenFileTree(tree, new Set());
    expect(flat.map((n) => `${n.isDir ? 'D' : 'F'}:${n.name}:${n.depth}`)).toEqual([
      'D:clips:0',
      'D:sub:1',
      'F:b.mov:2',
      'F:a.mov:1',
      'F:README.md:0',
    ]);
    expect(flat[0].size).toBe(1200);
    expect(flat[0].leafIndices).toEqual([2, 1]);

    const collapsed = flattenFileTree(tree, new Set(['dir:clips']));
    expect(collapsed.map((n) => n.name)).toEqual(['clips', 'README.md']);
  });

  it('maps AppError codes to localized messages', () => {
    expect(formatAppError({ code: 'InvalidInvite', message: 'bad' }, 'ru')).toBe(
      'Некорректное приглашение',
    );
    expect(formatAppError({ code: 'DiskFull', message: 'full' }, 'en')).toBe(
      'Not enough free disk space',
    );
  });
});
