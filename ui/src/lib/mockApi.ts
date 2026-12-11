import type { UnlistenFn } from '@tauri-apps/api/event';
import type {
  AppError,
  DownloadDto,
  IdentityDto,
  InvitePreviewDto,
  NetStatus,
  PeerDto,
  PeersUpdateEvent,
  RoomDto,
  RoomEventDto,
  Settings,
  ShareDto,
  TransferProgressItem,
  TransferStateEvent,
} from './api';

type Listener<T = unknown> = (payload: T) => void;

const GiB = 1024 ** 3;
const MiB = 1024 ** 2;

const listeners = new Map<string, Set<Listener>>();
let tickHandle: ReturnType<typeof setInterval> | null = null;
let tickCount = 0;
let watchedPeersId: string | null = null;
let idSeq = 1;

function makeError(code: AppError['code'], message: string): AppError {
  return { code, message };
}

function nowMs(): number {
  return Date.now();
}

function basename(path: string): string {
  const cleaned = path.replace(/[\\/]+$/, '');
  const parts = cleaned.split(/[\\/]/);
  return parts[parts.length - 1] || cleaned || 'Untitled';
}

interface MockShareRecord extends ShareDto {
  preparingDone: number;
  upRate: number;
  peers: number;
  inviteText: string;
}

interface MockDownloadRecord extends DownloadDto {
  downRate: number;
  upRate: number;
  peers: number;
}

let mockSettings: Settings = {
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
};

let mockIdentity: IdentityDto = {
  endpoint_id: '7k4m2p9x3v8n2q5w1r6y0t4b8c3f9h2j5k7m1n4p6q8r2s5t7v9w',
  nickname: 'Alex',
};

const mockNetStatus: NetStatus = {
  online: true,
  relay_url: null,
  home_relay: 'https://euw1-1.relay.iroh.network.',
  direct_addrs_count: 3,
};

const shares = new Map<string, MockShareRecord>([
  [
    'share-4k-archive',
    {
      id: 'share-4k-archive',
      name: 'Studio_RAW_Footage_4K',
      totalSize: Math.round(14.8 * GiB),
      fileCount: 18,
      state: 'Active',
      createdAt: nowMs() - 42 * 60_000,
      uploadedBytes: Math.round(6.4 * GiB),
      connType: 'Direct',
      preparingDone: Math.round(14.8 * GiB),
      upRate: Math.round(28.4 * MiB),
      peers: 3,
      inviteText: 'qbl1mfxgg3dfmvzgs43fmr2xi3dfoj2g64tdmvsgg3dfmvzgs43f',
    },
  ],
  [
    'share-build-iso',
    {
      id: 'share-build-iso',
      name: 'Release_v2.4_Linux_x64.iso',
      totalSize: Math.round(4.2 * GiB),
      fileCount: 1,
      state: 'Paused',
      createdAt: nowMs() - 3 * 3600_000,
      uploadedBytes: Math.round(1.9 * GiB),
      connType: 'Relay',
      preparingDone: Math.round(4.2 * GiB),
      upRate: 0,
      peers: 0,
      inviteText: 'qbl1orugk4tfoj2g64tdmvsgg3dfmvzgs43fmr2xi3dfoj2g64td',
    },
  ],
]);

const downloads = new Map<string, MockDownloadRecord>([
  [
    'dl-game-assets',
    {
      id: 'dl-game-assets',
      name: 'Unreal_Environment_Pack_v3',
      totalBytes: Math.round(6.2 * GiB),
      downloadedBytes: Math.round(2.35 * GiB),
      targetDir: mockSettings.download_dir,
      state: 'Downloading',
      connType: 'Direct',
      createdAt: nowMs() - 6 * 60_000,
      downRate: Math.round(54.2 * MiB),
      upRate: Math.round(8.1 * MiB),
      peers: 2,
    },
  ],
  [
    'dl-podcast-master',
    {
      id: 'dl-podcast-master',
      name: 'Podcast_Ep42_Master.wav',
      totalBytes: Math.round(1.15 * GiB),
      downloadedBytes: Math.round(0.41 * GiB),
      targetDir: mockSettings.download_dir,
      state: 'Downloading',
      connType: 'Relay',
      createdAt: nowMs() - 14 * 60_000,
      downRate: Math.round(6.8 * MiB),
      upRate: 0,
      peers: 1,
    },
  ],
  [
    'dl-queued-backup',
    {
      id: 'dl-queued-backup',
      name: 'Studio_RAW_Selects_Day2.tar',
      totalBytes: Math.round(9.4 * GiB),
      downloadedBytes: 0,
      targetDir: mockSettings.download_dir,
      state: 'Queued',
      connType: 'Relay',
      createdAt: nowMs() - 2 * 60_000,
      queuePos: 2,
      downRate: 0,
      upRate: 0,
      peers: 1,
    },
  ],
  [
    'dl-design-kit',
    {
      id: 'dl-design-kit',
      name: 'Brand_Guidelines_2026.zip',
      totalBytes: Math.round(340 * MiB),
      downloadedBytes: Math.round(340 * MiB),
      targetDir: mockSettings.download_dir,
      state: 'Completed',
      connType: 'Direct',
      createdAt: nowMs() - 55 * 60_000,
      downRate: 0,
      upRate: 0,
      peers: 0,
    },
  ],
]);

function emit<T>(eventName: string, payload: T): void {
  const set = listeners.get(eventName);
  if (!set) return;
  for (const fn of set) {
    fn(payload);
  }
}

function toShareDto(s: MockShareRecord): ShareDto {
  return {
    id: s.id,
    name: s.name,
    totalSize: s.totalSize,
    fileCount: s.fileCount,
    state: s.state,
    createdAt: s.createdAt,
    uploadedBytes: s.uploadedBytes,
    error: s.error,
    connType: s.connType,
  };
}

function toDownloadDto(d: MockDownloadRecord): DownloadDto {
  return {
    id: d.id,
    name: d.name,
    totalBytes: d.totalBytes,
    downloadedBytes: d.downloadedBytes,
    targetDir: d.targetDir,
    state: d.state,
    error: d.error,
    connType: d.connType,
    createdAt: d.createdAt,
    queuePos: d.state === 'Queued' ? (d.queuePos ?? null) : null,
  };
}

const mockPeers = new Map<string, PeerDto[]>([
  [
    'share-4k-archive',
    [
      {
        endpoint_id: '4f9a2c8e1b7d0e6a3c5f9b2d8a1e4c7f0b3d6a9c2e5f8b1d4a7c0e3f6b9a',
        nickname: 'Marina',
        conn_type: 'Direct',
        rtt_ms: 14,
        down_rate: 0,
        up_rate: Math.round(19.6 * MiB),
        progress: 0.74,
        state: 'Active',
      },
      {
        endpoint_id: '8c3e7a1d5b9f2c6e0a4d8b1f5c9e3a7d1b5f9c2e6a0d4b8f1c5e9a3d7b2c',
        nickname: 'Dmitry',
        conn_type: 'Relay',
        rtt_ms: 76,
        down_rate: 0,
        up_rate: Math.round(8.8 * MiB),
        progress: 0.31,
        state: 'Active',
      },
      {
        endpoint_id: '2b6d9f3a7c1e5b8d0f4a8c2e6b9d3f7a1c5e8b2d6f0a4c8e1b5d9f3a7c0e',
        nickname: null,
        conn_type: 'Mixed',
        rtt_ms: 42,
        down_rate: 0,
        up_rate: 0,
        progress: 0.08,
        state: 'Queued',
      },
    ],
  ],
  [
    'share-build-iso',
    [
      {
        endpoint_id: '7d1f5a9c3e7b2d6f0a4c8e1b5d9f3a7c1e5b9d2f6a0c4e8b1d5f9a3c7e2b',
        nickname: 'QA-Runner',
        conn_type: 'Direct',
        rtt_ms: 19,
        down_rate: 0,
        up_rate: Math.round(14.2 * MiB),
        progress: 0.46,
        state: 'Active',
      },
      {
        endpoint_id: '0c4e8b2d6f0a4c8e1b5d9f3a7c1e5b9d2f6a0c4e8b2d6f1a5c9e3b7d1f5a',
        nickname: null,
        conn_type: 'Relay',
        rtt_ms: 89,
        down_rate: 0,
        up_rate: Math.round(3.1 * MiB),
        progress: 0.15,
        state: 'Active',
      },
    ],
  ],
  [
    'dl-game-assets',
    [
      {
        endpoint_id: '9e1b5d7f3a8c2e6b0d4f9a1c5e8b3d7f2a6c0e4b8d1f5a9c3e7b2d6f0a4c',
        nickname: 'Studio-NAS',
        conn_type: 'Direct',
        rtt_ms: 11,
        down_rate: Math.round(41.5 * MiB),
        up_rate: Math.round(4.2 * MiB),
        progress: 1,
        state: 'Active',
      },
      {
        endpoint_id: '6a0c4e8b2d5f9a3c7e1b6d0f4a8c2e5b9d3f7a1c6e0b4d8f2a5c9e3b7d1f',
        nickname: 'Elena',
        conn_type: 'Mixed',
        rtt_ms: 34,
        down_rate: Math.round(12.7 * MiB),
        up_rate: Math.round(3.9 * MiB),
        progress: 0.68,
        state: 'Active',
      },
      {
        endpoint_id: '1d5f9a3c7e2b6d0f4a8c1e5b9d3f7a2c6e0b4d8f1a5c9e3b7d2f6a0c4e8b',
        nickname: null,
        conn_type: 'Relay',
        rtt_ms: 118,
        down_rate: 0,
        up_rate: 0,
        progress: 0.45,
        state: 'Idle',
      },
    ],
  ],
  [
    'dl-podcast-master',
    [
      {
        endpoint_id: '5c8e2a6d0b4f8c1e5a9d3b7f0c4e8a2d6b9f3c7e1a5d9b2f6c0e4a8d2b5f',
        nickname: 'Igor',
        conn_type: 'Relay',
        rtt_ms: 68,
        down_rate: Math.round(6.8 * MiB),
        up_rate: 0,
        progress: 1,
        state: 'Active',
      },
    ],
  ],
  [
    'dl-queued-backup',
    [
      {
        endpoint_id: '3a7c1e5b9d2f6a0c4e8b1d5f9a3c7e0b4d8f2a6c9e3b7d1f5a0c4e8b2d6f',
        nickname: 'Render-Node-01',
        conn_type: 'Relay',
        rtt_ms: 54,
        down_rate: 0,
        up_rate: 0,
        progress: 1,
        state: 'Queued',
      },
    ],
  ],
]);

function getPeersSnapshot(id: string): PeerDto[] {
  const share = shares.get(id);
  if (share) {
    if (share.state !== 'Active') return [];
    const list = mockPeers.get(id);
    if (!list) return [];
    return list.map((p) => ({ ...p }));
  }

  const dl = downloads.get(id);
  if (dl) {
    if (dl.state === 'Paused' || dl.state === 'Completed' || dl.state === 'Error') return [];
    const list = mockPeers.get(id);
    if (!list) return [];
    return list.map((p) => ({ ...p }));
  }

  return [];
}

function tickMockPeers(id: string): void {
  const list = mockPeers.get(id);
  if (list && list.length > 0) {
    const share = shares.get(id);
    const dl = downloads.get(id);
    const isActiveTransfer =
      (share && share.state === 'Active') ||
      (dl && (dl.state === 'Downloading' || dl.state === 'Connecting'));

    if (isActiveTransfer) {
      for (const peer of list) {
        if (peer.rtt_ms !== null) {
          const delta = Math.round((Math.random() - 0.5) * 6);
          peer.rtt_ms = Math.max(4, peer.rtt_ms + delta);
        }
        if (peer.state === 'Active') {
          const jitter = 0.88 + Math.random() * 0.24;
          if (peer.up_rate > 0) {
            peer.up_rate = Math.max(128 * 1024, Math.round(peer.up_rate * jitter));
          }
          if (peer.down_rate > 0) {
            peer.down_rate = Math.max(128 * 1024, Math.round(peer.down_rate * jitter));
          }
          if (share && peer.progress !== null && peer.progress < 1) {
            peer.progress = Math.min(1, Number((peer.progress + 0.008).toFixed(3)));
          }
        }
      }
    }
  }

  emit<PeersUpdateEvent>('peers://update', {
    id,
    peers: getPeersSnapshot(id),
  });
}

function tickMockProgress(): void {
  const batch: TransferProgressItem[] = [];
  const stateChanges: TransferStateEvent[] = [];

  for (const share of shares.values()) {
    if (share.state === 'Preparing') {
      const step = Math.max(Math.round(share.totalSize * 0.28), 32 * MiB);
      share.preparingDone = Math.min(share.totalSize, share.preparingDone + step);
      if (share.preparingDone >= share.totalSize) {
        share.state = 'Active';
        share.upRate = 0;
        stateChanges.push({ id: share.id, state: 'Active' });
      }
      batch.push({
        id: share.id,
        kind: 'share',
        state: share.state,
        done: share.preparingDone,
        total: share.totalSize,
        down_rate: 0,
        up_rate: share.upRate,
        eta_s: null,
        peers: share.peers,
      });
    } else if (share.state === 'Active') {
      const jitter = 0.85 + Math.random() * 0.3;
      const baseRate = share.peers > 0 ? Math.round(24 * MiB * jitter) : 0;
      share.upRate = baseRate;
      share.uploadedBytes += Math.round(baseRate * 0.5);
      batch.push({
        id: share.id,
        kind: 'share',
        state: share.state,
        done: share.totalSize,
        total: share.totalSize,
        down_rate: 0,
        up_rate: share.upRate,
        eta_s: null,
        peers: share.peers,
      });
    }
  }

  for (const dl of downloads.values()) {
    if (dl.state === 'Connecting') {
      dl.state = 'Downloading';
      dl.peers = 1;
      dl.downRate = Math.round(38 * MiB);
      stateChanges.push({ id: dl.id, state: 'Downloading' });
    }

    if (dl.state === 'Downloading') {
      const jitter = 0.88 + Math.random() * 0.24;
      const base = dl.connType === 'Relay' ? 6.5 * MiB : 52 * MiB;
      const rate = Math.round(base * jitter);
      dl.downRate = rate;
      dl.upRate = dl.connType === 'Direct' ? Math.round(rate * 0.14) : 0;
      dl.downloadedBytes = Math.min(dl.totalBytes, dl.downloadedBytes + Math.round(rate * 0.5));

      const remaining = Math.max(0, dl.totalBytes - dl.downloadedBytes);
      const eta = rate > 0 ? Math.ceil(remaining / rate) : null;

      if (dl.downloadedBytes >= dl.totalBytes) {
        dl.state = 'Verifying';
        dl.downRate = 0;
        dl.upRate = 0;
        stateChanges.push({ id: dl.id, state: 'Verifying' });
      }

      batch.push({
        id: dl.id,
        kind: 'download',
        state: dl.state,
        done: dl.downloadedBytes,
        total: dl.totalBytes,
        down_rate: dl.downRate,
        up_rate: dl.upRate,
        eta_s: dl.state === 'Downloading' ? eta : null,
        peers: dl.peers,
      });
    } else if (dl.state === 'Verifying') {
      dl.state = 'Completed';
      dl.downRate = 0;
      dl.upRate = 0;
      dl.peers = 0;
      stateChanges.push({ id: dl.id, state: 'Completed' });
      batch.push({
        id: dl.id,
        kind: 'download',
        state: 'Completed',
        done: dl.totalBytes,
        total: dl.totalBytes,
        down_rate: 0,
        up_rate: 0,
        eta_s: 0,
        peers: 0,
      });
    }
  }

  for (const ev of stateChanges) {
    emit('transfer://state', ev);
  }
  if (batch.length > 0) {
    emit('transfer://progress', batch);
  }

  tickCount += 1;
  if (tickCount % 2 === 0 && watchedPeersId !== null) {
    tickMockPeers(watchedPeersId);
  }
}

function hasAnyListeners(): boolean {
  for (const set of listeners.values()) {
    if (set.size > 0) return true;
  }
  return false;
}

function ensureTicker(): void {
  if (tickHandle !== null) return;
  tickHandle = setInterval(tickMockProgress, 500);
}

function stopTickerIfIdle(): void {
  if (!hasAnyListeners() && tickHandle !== null) {
    clearInterval(tickHandle);
    tickHandle = null;
  }
}

function parseMockInvite(raw: string): InvitePreviewDto {
  const trimmed = raw.trim();
  if (!trimmed) {
    throw makeError('InvalidInvite', 'Invite text is empty');
  }
  if (trimmed.toLowerCase().includes('diskfull')) {
    return {
      name: 'Huge_Dataset_2TB.tar',
      size: 2048 * GiB,
      files: [{ path: 'Huge_Dataset_2TB.tar', size: 2048 * GiB }],
    };
  }
  const normalized = trimmed.replace(/^qbl:\/\/invite\//i, '');
  const looksValid =
    normalized.startsWith('qbl1') ||
    normalized.toLowerCase().endsWith('.qbl') ||
    normalized.startsWith('mock:');

  if (!looksValid || normalized.length < 10) {
    throw makeError('InvalidInvite', 'Expected qbl1... invite or qbl://invite/... URI');
  }

  // Match an existing mock share invite if pasted back
  for (const share of shares.values()) {
    if (share.inviteText === normalized) {
      return {
        name: share.name,
        size: share.totalSize,
        files:
          share.fileCount === 1
            ? [{ path: share.name, size: share.totalSize }]
            : [
                { path: 'README.md', size: 12_480 },
                { path: 'clips/A001_C004_4K.mov', size: Math.round(share.totalSize * 0.45) },
                { path: 'clips/A002_C011_4K.mov', size: Math.round(share.totalSize * 0.35) },
                { path: 'luts/Rec709_Film.cube', size: 245_760 },
                {
                  path: 'audio/Dialogue_Stem.wav',
                  size: Math.max(1024, share.totalSize - Math.round(share.totalSize * 0.8) - 258_240),
                },
              ],
      };
    }
  }

  return {
    name: 'Project_Delivery_2026',
    size: Math.round(3.45 * GiB),
    files: [
      { path: 'README.txt', size: 8_192 },
      { path: 'renders/Final_Cut_4K.mp4', size: Math.round(2.1 * GiB) },
      { path: 'renders/Preview_1080p.mp4', size: Math.round(420 * MiB) },
      { path: 'assets/textures/Wood_4K.exr', size: Math.round(512 * MiB) },
      { path: 'assets/textures/Concrete_4K.exr', size: Math.round(448 * MiB) },
      { path: 'assets/Scene_Main.blend', size: Math.round(14 * MiB) },
    ],
  };
}

export async function mockListen<T>(
  eventName: string,
  handler: (payload: T) => void,
): Promise<UnlistenFn> {
  let set = listeners.get(eventName);
  if (!set) {
    set = new Set();
    listeners.set(eventName, set);
  }
  const wrapped = handler as Listener;
  set.add(wrapped);
  ensureTicker();

  return () => {
    set?.delete(wrapped);
    stopTickerIfIdle();
  };
}

export async function mockInvoke<T>(cmd: string, args: Record<string, unknown> = {}): Promise<T> {
  // Small delay to make loading states visible and realistic
  await new Promise((resolve) => setTimeout(resolve, 60));

  switch (cmd) {
    case 'share_list':
      return Array.from(shares.values()).map(toShareDto) as T;

    case 'share_create': {
      const path = String(args.path ?? '');
      if (!path) {
        throw makeError('Io', 'No file or folder path selected');
      }
      const id = `share-mock-${++idSeq}`;
      const name = basename(path);
      const isFolder = !name.includes('.');
      const totalSize = isFolder ? Math.round(2.8 * GiB) : Math.round(1.4 * GiB);
      const record: MockShareRecord = {
        id,
        name,
        totalSize,
        fileCount: isFolder ? 12 : 1,
        state: 'Preparing',
        createdAt: nowMs(),
        uploadedBytes: 0,
        connType: 'Direct',
        preparingDone: 0,
        upRate: 0,
        peers: 0,
        inviteText: `qbl1${id.replace(/[^a-z0-9]/gi, '')}x7k4m2p9v8n2q5w1r6y0t4b8c3f`,
      };
      shares.set(id, record);
      return toShareDto(record) as T;
    }

    case 'share_pause': {
      const share = shares.get(String(args.id ?? ''));
      if (!share) throw makeError('NotFound', 'Share not found');
      share.state = 'Paused';
      share.upRate = 0;
      emit<TransferStateEvent>('transfer://state', { id: share.id, state: 'Paused' });
      return undefined as T;
    }

    case 'share_resume': {
      const share = shares.get(String(args.id ?? ''));
      if (!share) throw makeError('NotFound', 'Share not found');
      share.state = 'Active';
      emit<TransferStateEvent>('transfer://state', { id: share.id, state: 'Active' });
      return undefined as T;
    }

    case 'share_stop': {
      const id = String(args.id ?? '');
      const share = shares.get(id);
      if (!share) throw makeError('NotFound', 'Share not found');
      share.state = 'Stopped';
      share.upRate = 0;
      shares.delete(id);
      mockPeers.delete(id);
      if (watchedPeersId === id) {
        watchedPeersId = null;
      }
      emit<TransferStateEvent>('transfer://state', { id, state: 'Stopped' });
      return undefined as T;
    }

    case 'share_invite': {
      const share = shares.get(String(args.id ?? ''));
      if (!share) throw makeError('NotFound', 'Share not found');
      return { text: share.inviteText } as T;
    }

    case 'share_save_invite': {
      const share = shares.get(String(args.id ?? ''));
      if (!share) throw makeError('NotFound', 'Share not found');
      return undefined as T;
    }

    case 'invite_inspect': {
      const preview = parseMockInvite(String(args.text ?? ''));
      return preview as T;
    }

    case 'download_list':
      return Array.from(downloads.values()).map(toDownloadDto) as T;

    case 'download_start': {
      const text = String(args.text ?? '');
      if (text.toLowerCase().includes('diskfull')) {
        throw makeError('DiskFull', 'Not enough free disk space on target drive');
      }
      const preview = parseMockInvite(text);
      const selected = Array.isArray(args.selected) ? (args.selected as number[]) : undefined;
      const totalBytes = selected
        ? selected.reduce((acc, idx) => acc + (preview.files[idx]?.size ?? 0), 0)
        : preview.size;

      const id = `dl-mock-${++idSeq}`;
      const record: MockDownloadRecord = {
        id,
        name: preview.name,
        totalBytes: Math.max(totalBytes, 1024),
        downloadedBytes: 0,
        targetDir: String(args.targetDir || mockSettings.download_dir),
        state: 'Connecting',
        connType: 'Direct',
        createdAt: nowMs(),
        downRate: 0,
        upRate: 0,
        peers: 0,
      };
      downloads.set(id, record);
      return toDownloadDto(record) as T;
    }

    case 'download_pause': {
      const dl = downloads.get(String(args.id ?? ''));
      if (!dl) throw makeError('NotFound', 'Download not found');
      dl.state = 'Paused';
      dl.downRate = 0;
      dl.upRate = 0;
      emit<TransferStateEvent>('transfer://state', { id: dl.id, state: 'Paused' });
      return undefined as T;
    }

    case 'download_resume': {
      const dl = downloads.get(String(args.id ?? ''));
      if (!dl) throw makeError('NotFound', 'Download not found');
      dl.state = 'Downloading';
      dl.error = null;
      dl.queuePos = null;
      emit<TransferStateEvent>('transfer://state', { id: dl.id, state: 'Downloading' });
      return undefined as T;
    }

    case 'download_remove': {
      const id = String(args.id ?? '');
      if (!downloads.has(id)) throw makeError('NotFound', 'Download not found');
      downloads.delete(id);
      return undefined as T;
    }

    case 'download_open_folder': {
      const dl = downloads.get(String(args.id ?? ''));
      if (!dl) throw makeError('NotFound', 'Download not found');
      return undefined as T;
    }

    case 'peers_of': {
      const id = String(args.id ?? '');
      return getPeersSnapshot(id) as T;
    }

    case 'peers_watch': {
      const rawId = args.id;
      watchedPeersId = typeof rawId === 'string' && rawId.length > 0 ? rawId : null;
      return undefined as T;
    }

    case 'room_list':
      return [] as RoomDto[] as T;

    case 'room_messages':
      return [] as RoomEventDto[] as T;

    case 'settings_get':
      return { ...mockSettings } as T;

    case 'settings_set': {
      const next = (args.settings ?? args) as Partial<Settings>;
      mockSettings = { ...mockSettings, ...next };
      return { ...mockSettings } as T;
    }

    case 'identity_get':
      return { ...mockIdentity } as T;

    case 'identity_set_nickname': {
      mockIdentity = { ...mockIdentity, nickname: String(args.nickname ?? mockIdentity.nickname) };
      return { ...mockIdentity } as T;
    }

    case 'net_status':
      return { ...mockNetStatus } as T;

    case 'app_pending_invite':
      return null as T;

    default:
      throw makeError('Internal', `Mock command not implemented: ${cmd}`);
  }
}
