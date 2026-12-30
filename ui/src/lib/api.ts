import { invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { mockInvoke, mockListen } from './mockApi';

/* ==========================================================================
   DTOs & Contracts (mirroring specs/001-p2p-file-share/contracts/ipc.md)
   ========================================================================== */

export type AppErrorCode =
  | 'InvalidInvite'
  | 'NotFound'
  | 'DiskFull'
  | 'RoomFull'
  | 'Cancelled'
  | 'RoomNotFound'
  | 'FriendCodeInvalid'
  | 'FriendCodeOwn'
  | 'FriendCodeUsed'
  | 'FriendCodeExpired'
  | 'FriendCodeRevoked'
  | 'FriendCodeInRoomField'
  | 'RoomIdInFriendField'
  | 'InviteInFriendField'
  | 'FriendCodeInInviteField'
  | 'FriendRemoved'
  | 'Io'
  | 'Network'
  | 'Internal';

export interface AppError {
  code: AppErrorCode;
  message: string;
}

export type ShareState = 'Preparing' | 'Active' | 'Paused' | 'Stopped' | 'Error';

export type DownloadState =
  | 'Queued'
  | 'Connecting'
  | 'Downloading'
  | 'Paused'
  | 'WaitingForPeers'
  | 'Verifying'
  | 'Exporting'
  | 'Completed'
  | 'Error';

export type TransferKind = 'share' | 'download';

export type ConnType = 'Direct' | 'Relay' | 'Mixed' | 'None';

export type PeerState = 'Active' | 'Queued' | 'Idle';

export type ThemeMode = 'system' | 'light' | 'dark';

export type LanguageCode = 'ru' | 'en';

export interface ShareDto {
  id: string;
  name: string;
  totalSize: number;
  fileCount: number;
  state: ShareState;
  createdAt: number;
  uploadedBytes: number;
  error?: string | null;
  connType?: ConnType;
}

export interface DownloadDto {
  id: string;
  name: string;
  totalBytes: number;
  downloadedBytes: number;
  targetDir: string;
  state: DownloadState;
  error?: string | null;
  connType: ConnType;
  createdAt?: number;
  /** Position in a provider's queue while `state === 'Queued'`. */
  queuePos?: number | null;
}

export interface UpdateInfo {
  version: string;
  notes?: string | null;
}

export interface FileEntry {
  path: string;
  size: number;
}

export interface InvitePreviewDto {
  name: string;
  size: number;
  /** From the invite itself; known even when `files_known` is false. */
  file_count: number;
  files: FileEntry[];
  /** False when the file list did not arrive: only the whole share can be downloaded. */
  files_known: boolean;
  /** The `.qbl` file has a list, but it is damaged or belongs to another share. */
  list_rejected: boolean;
}

export interface PeerDto {
  endpoint_id: string;
  nickname: string | null;
  conn_type: ConnType;
  rtt_ms: number | null;
  down_rate: number;
  up_rate: number;
  progress: number | null;
  state: PeerState;
}

export interface OnlinePeerDto {
  endpoint_id: string;
  nickname: string;
}

export interface RoomDto {
  id: string;
  id_text: string;
  name: string;
  member_limit: number;
  unread_count: number;
  online_count: number;
}

export type RoomEventBody =
  | { type: 'Chat'; text: string }
  | { type: 'FileShared'; root_hash: string; name: string; size: number; file_count: number }
  | { type: 'FileRemoved'; root_hash: string }
  | { type: 'Meta'; name: string; member_limit: number }
  | { type: 'Join'; nickname: string }
  | { type: 'Leave' };

export interface RoomEventDto {
  /** Opaque cursor: unique, ordered; pass to `roomMessages({ before })`. */
  id: string;
  room: string;
  author: string;
  author_nickname?: string | null;
  lamport: number;
  wall_time: number;
  mine: boolean;
  body: RoomEventBody;
  dm: string | null;
  delivered: boolean | null;
}

export interface FriendCodeDto {
  token: string;
  text: string;
  created_at: number;
  expires_at: number;
}

export interface FriendDto {
  endpoint_id: string;
  short_id: string;
  nickname: string;
  alias: string | null;
  online: boolean;
  unread_count: number;
  removed_by_peer: boolean;
  added_at: number;
  dm_id: string;
}

export type FriendAddResult =
  | { status: 'added'; friend: FriendDto }
  | { status: 'pending'; creator: string; nickname: null };

export interface FriendRedeemDto {
  creator: string;
  added_at: number;
  last_error: string | null;
}

export interface RoomFileDto {
  root_hash: string;
  name: string;
  size: number;
  file_count: number;
  author: string;
  author_nickname?: string | null;
  wall_time: number;
  mine: boolean;
  /** Set when the file is already being downloaded (= DownloadDto.id). */
  download_id?: string | null;
}

/** Matches crates/qbl-core/src/settings.rs (snake_case serde). */
export interface Settings {
  autostart: boolean;
  start_minimized: boolean;
  close_to_tray: boolean;
  download_dir: string;
  download_limit_kbps: number;
  upload_limit_kbps: number;
  max_connections_total: number;
  max_peers_per_share: number;
  idle_disconnect_min: number;
  relay_url: string | null;
  use_dht: boolean;
  theme: ThemeMode;
  language: LanguageCode;
  notifications: boolean;
  keep_seeding_after_complete: boolean;
  /** First-run onboarding finished. */
  onboarded: boolean;
}

export interface IdentityDto {
  endpoint_id: string;
  nickname: string;
}

/** Matches crates/qbl-core/src/net.rs and contracts/ipc.md. */
export interface NetStatus {
  online: boolean;
  relay_url: string | null;
  home_relay: string | null;
  direct_addrs_count: number;
}

/* --- Events (Rust → UI, snake_case as serialized by Rust) --- */

export interface TransferProgressItem {
  id: string;
  kind: TransferKind;
  state: string;
  done: number;
  total: number;
  down_rate: number;
  up_rate: number;
  eta_s: number | null;
  peers: number;
}

export interface TransferStateEvent {
  id: string;
  state: string;
  error?: string | null;
}

export interface PeersUpdateEvent {
  id: string;
  peers: PeerDto[];
}

export interface RoomPresenceEvent {
  id: string;
  online: OnlinePeerDto[];
}

export interface RoomDeliveredEvent {
  id: string;
  event_ids: string[];
}

export interface FriendRemovedEvent {
  endpoint_id: string;
}

export interface OpenInviteEvent {
  text: string;
}

export type { UnlistenFn };

/* ==========================================================================
   Environment detection & core transport wrappers
   ========================================================================== */

export function isTauri(): boolean {
  return (
    typeof window !== 'undefined' &&
    '__TAURI_INTERNALS__' in (window as unknown as Record<string, unknown>)
  );
}

async function callCommand<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  if (!isTauri()) {
    return mockInvoke<T>(cmd, args);
  }
  return invoke<T>(cmd, args);
}

async function subscribeEvent<T>(
  eventName: string,
  handler: (payload: T) => void,
): Promise<UnlistenFn> {
  if (!isTauri()) {
    return mockListen<T>(eventName, handler);
  }
  return listen<T>(eventName, (event) => {
    handler(event.payload);
  });
}

/* ==========================================================================
   Typed Commands (snake_case command names)
   ========================================================================== */

export function friendCodeCreate(): Promise<FriendCodeDto> {
  return callCommand<FriendCodeDto>('friend_code_create');
}

export function friendCodeList(): Promise<FriendCodeDto[]> {
  return callCommand<FriendCodeDto[]>('friend_code_list');
}

export function friendCodeRevoke(tokenOrArgs: string | { token: string }): Promise<void> {
  const token = typeof tokenOrArgs === 'string' ? tokenOrArgs : tokenOrArgs.token;
  return callCommand<void>('friend_code_revoke', { token });
}

export function friendAdd(codeOrArgs: string | { code: string }): Promise<FriendAddResult> {
  const code = typeof codeOrArgs === 'string' ? codeOrArgs : codeOrArgs.code;
  return callCommand<FriendAddResult>('friend_add', { code });
}

export function friendPending(): Promise<FriendRedeemDto[]> {
  return callCommand<FriendRedeemDto[]>('friend_pending');
}

export function friendPendingCancel(creatorOrArgs: string | { creator: string }): Promise<void> {
  const creator = typeof creatorOrArgs === 'string' ? creatorOrArgs : creatorOrArgs.creator;
  return callCommand<void>('friend_pending_cancel', { creator });
}

export function friendList(): Promise<FriendDto[]> {
  return callCommand<FriendDto[]>('friend_list');
}

export function friendRename(endpointId: string, alias: string | null): Promise<FriendDto>;
export function friendRename(
  args:
    | { endpointId: string; alias: string | null }
    | { endpoint_id: string; alias: string | null },
): Promise<FriendDto>;
export function friendRename(
  endpointIdOrArgs:
    | string
    | { endpointId: string; alias: string | null }
    | { endpoint_id: string; alias: string | null },
  maybeAlias: string | null = null,
): Promise<FriendDto> {
  if (typeof endpointIdOrArgs === 'string') {
    // Tauri 2 maps the Rust `endpoint_id` argument to the camelCase key.
    return callCommand<FriendDto>('friend_rename', {
      endpointId: endpointIdOrArgs,
      alias: maybeAlias,
    });
  }
  const endpoint_id =
    'endpoint_id' in endpointIdOrArgs ? endpointIdOrArgs.endpoint_id : endpointIdOrArgs.endpointId;
  return callCommand<FriendDto>('friend_rename', {
    endpointId: endpoint_id,
    alias: endpointIdOrArgs.alias,
  });
}

export function friendRemove(
  endpointIdOrArgs: string | { endpointId: string } | { endpoint_id: string },
): Promise<void> {
  const endpoint_id =
    typeof endpointIdOrArgs === 'string'
      ? endpointIdOrArgs
      : 'endpoint_id' in endpointIdOrArgs
        ? endpointIdOrArgs.endpoint_id
        : endpointIdOrArgs.endpointId;
  return callCommand<void>('friend_remove', { endpointId: endpoint_id });
}

export const api = {
  // Shares
  shareCreate(args: { path: string }): Promise<ShareDto> {
    return callCommand<ShareDto>('share_create', args);
  },

  /** Cancels hashing of a share being created from `path`; `false` = nothing to cancel. */
  shareCancelCreate(args: { path: string }): Promise<boolean> {
    return callCommand<boolean>('share_cancel_create', args);
  },

  shareList(): Promise<ShareDto[]> {
    return callCommand<ShareDto[]>('share_list');
  },

  sharePause(args: { id: string }): Promise<void> {
    return callCommand<void>('share_pause', args);
  },

  shareResume(args: { id: string }): Promise<void> {
    return callCommand<void>('share_resume', args);
  },

  shareStop(args: { id: string }): Promise<void> {
    return callCommand<void>('share_stop', args);
  },

  shareInvite(args: { id: string }): Promise<{ text: string }> {
    return callCommand<{ text: string }>('share_invite', args);
  },

  shareSaveInvite(args: { id: string; path: string }): Promise<void> {
    return callCommand<void>('share_save_invite', args);
  },

  // Invites & Downloads
  /** Contents of a `.qbl` file dropped into the window. */
  inviteReadFile(args: { path: string }): Promise<{ text: string }> {
    return callCommand<{ text: string }>('invite_read_file', args);
  },

  /** `text`: a link or the whole contents of a `.qbl` file; the same goes for `downloadStart`. */
  inviteInspect(args: { text: string }): Promise<InvitePreviewDto> {
    return callCommand<InvitePreviewDto>('invite_inspect', args);
  },

  downloadStart(args: {
    text: string;
    targetDir?: string;
    selected?: number[];
  }): Promise<DownloadDto> {
    return callCommand<DownloadDto>('download_start', args);
  },

  downloadList(): Promise<DownloadDto[]> {
    return callCommand<DownloadDto[]>('download_list');
  },

  downloadPause(args: { id: string }): Promise<void> {
    return callCommand<void>('download_pause', args);
  },

  downloadResume(args: { id: string }): Promise<void> {
    return callCommand<void>('download_resume', args);
  },

  downloadRemove(args: { id: string; deleteFiles?: boolean }): Promise<void> {
    return callCommand<void>('download_remove', args);
  },

  downloadOpenFolder(args: { id: string }): Promise<void> {
    return callCommand<void>('download_open_folder', args);
  },

  // Peers
  peersOf(args: { id: string }): Promise<PeerDto[]> {
    return callCommand<PeerDto[]>('peers_of', args);
  },

  /** Which share/download is open in the UI: `peers://update` comes every second for it. */
  peersWatch(args: { id: string | null }): Promise<void> {
    return callCommand<void>('peers_watch', args);
  },

  // Rooms
  roomCreate(args: { name: string; memberLimit?: number }): Promise<RoomDto> {
    return callCommand<RoomDto>('room_create', args);
  },

  roomJoin(args: { idText: string }): Promise<RoomDto> {
    return callCommand<RoomDto>('room_join', args);
  },

  roomList(): Promise<RoomDto[]> {
    return callCommand<RoomDto[]>('room_list');
  },

  roomLeave(args: { id: string }): Promise<void> {
    return callCommand<void>('room_leave', args);
  },

  roomMessages(args: { id: string; before?: string; limit: number }): Promise<RoomEventDto[]> {
    return callCommand<RoomEventDto[]>('room_messages', args);
  },

  roomSend(args: { id: string; text: string }): Promise<RoomEventDto> {
    return callCommand<RoomEventDto>('room_send', args);
  },

  roomShareFile(args: { id: string; path: string }): Promise<RoomEventDto> {
    return callCommand<RoomEventDto>('room_share_file', args);
  },

  roomDownloadFile(args: {
    id: string;
    rootHash: string;
    targetDir?: string;
  }): Promise<DownloadDto> {
    return callCommand<DownloadDto>('room_download_file', args);
  },

  roomRemoveFile(args: { id: string; rootHash: string }): Promise<RoomEventDto> {
    return callCommand<RoomEventDto>('room_remove_file', args);
  },

  roomFiles(args: { id: string }): Promise<RoomFileDto[]> {
    return callCommand<RoomFileDto[]>('room_files', args);
  },

  roomPresence(args: { id: string }): Promise<OnlinePeerDto[]> {
    return callCommand<OnlinePeerDto[]>('room_presence', args);
  },

  roomMarkRead(args: { id: string }): Promise<void> {
    return callCommand<void>('room_mark_read', args);
  },

  // Friends
  friendCodeCreate,
  friendCodeList,
  friendCodeRevoke,
  friendAdd,
  friendPending,
  friendPendingCancel,
  friendList,
  friendRename,
  friendRemove,

  // Settings, Identity, Network
  settingsGet(): Promise<Settings> {
    return callCommand<Settings>('settings_get');
  },

  settingsSet(settings: Settings): Promise<Settings> {
    return callCommand<Settings>('settings_set', { settings });
  },

  identityGet(): Promise<IdentityDto> {
    return callCommand<IdentityDto>('identity_get');
  },

  identitySetNickname(args: { nickname: string }): Promise<IdentityDto> {
    return callCommand<IdentityDto>('identity_set_nickname', args);
  },

  netStatus(): Promise<NetStatus> {
    return callCommand<NetStatus>('net_status');
  },

  /** Invite passed on the command line at first launch (.qbl / qbl://), taken once. */
  appPendingInvite(): Promise<string | null> {
    return callCommand<string | null>('app_pending_invite');
  },

  /** `relay_url`/`use_dht` changed since start: a restart applies them. */
  appRestartRequired(): Promise<boolean> {
    return callCommand<boolean>('app_restart_required');
  },

  appRestart(): Promise<void> {
    return callCommand<void>('app_restart');
  },

  /** Latest GitHub release if it is newer than this build, else `null`. */
  updateCheck(): Promise<UpdateInfo | null> {
    return callCommand<UpdateInfo | null>('update_check');
  },

  /** Downloads and runs the signed installer; the app closes and restarts. */
  updateInstall(): Promise<void> {
    return callCommand<void>('update_install');
  },
};

/* ==========================================================================
   Typed Event Listeners
   ========================================================================== */

export function onRoomDelivered(
  handler: (event: RoomDeliveredEvent) => void,
): Promise<UnlistenFn> {
  return subscribeEvent<RoomDeliveredEvent>('room://delivered', handler);
}

export function onFriendUpdate(handler: (friend: FriendDto) => void): Promise<UnlistenFn> {
  return subscribeEvent<FriendDto>('friend://update', handler);
}

export function onFriendRemoved(
  handler: (event: FriendRemovedEvent) => void,
): Promise<UnlistenFn> {
  return subscribeEvent<FriendRemovedEvent>('friend://removed', handler);
}

export function onFriendPending(
  handler: (pending: FriendRedeemDto[]) => void,
): Promise<UnlistenFn> {
  return subscribeEvent<FriendRedeemDto[]>('friend://pending', handler);
}

export const events = {
  onTransferProgress(handler: (batch: TransferProgressItem[]) => void): Promise<UnlistenFn> {
    return subscribeEvent<TransferProgressItem[]>('transfer://progress', handler);
  },

  onTransferState(handler: (event: TransferStateEvent) => void): Promise<UnlistenFn> {
    return subscribeEvent<TransferStateEvent>('transfer://state', handler);
  },

  onPeersUpdate(handler: (event: PeersUpdateEvent) => void): Promise<UnlistenFn> {
    return subscribeEvent<PeersUpdateEvent>('peers://update', handler);
  },

  onRoomEvent(handler: (event: RoomEventDto) => void): Promise<UnlistenFn> {
    return subscribeEvent<RoomEventDto>('room://event', handler);
  },

  onRoomPresence(handler: (event: RoomPresenceEvent) => void): Promise<UnlistenFn> {
    return subscribeEvent<RoomPresenceEvent>('room://presence', handler);
  },

  onRoomDelivered,

  onFriendUpdate,

  onFriendRemoved,

  onFriendPending,

  onOpenInvite(handler: (event: OpenInviteEvent) => void): Promise<UnlistenFn> {
    return subscribeEvent<OpenInviteEvent>('app://open-invite', handler);
  },

  onNetStatus(handler: (status: NetStatus) => void): Promise<UnlistenFn> {
    return subscribeEvent<NetStatus>('net://status', handler);
  },

  /** `[downloaded, total]` bytes of the update installer; `total` may be null. */
  onUpdateProgress(handler: (progress: [number, number | null]) => void): Promise<UnlistenFn> {
    return subscribeEvent<[number, number | null]>('update://progress', handler);
  },
};
