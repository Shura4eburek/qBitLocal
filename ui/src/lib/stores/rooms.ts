import { derived, get, writable } from 'svelte/store';
import {
  api,
  events,
  type DownloadDto,
  type OnlinePeerDto,
  type RoomDto,
  type RoomEventDto,
  type RoomFileDto,
  type RoomPresenceEvent,
  type UnlistenFn,
} from '$lib/api';
import { upsertDownload } from '$lib/stores/transfers';

export const ROOM_MESSAGES_PAGE_SIZE = 30;

export interface RoomPaginationState {
  hasMore: boolean;
  loading: boolean;
  loadingOlder: boolean;
  initialized: boolean;
}

const DEFAULT_PAGINATION: RoomPaginationState = {
  hasMore: true,
  loading: false,
  loadingOlder: false,
  initialized: false,
};

/* ==========================================================================
   Pure Reducers & Helpers (covered by Vitest)
   ========================================================================== */

/**
 * Deterministic ordering of room events by (lamport, id) ascending.
 */
export function compareRoomEvents(a: RoomEventDto, b: RoomEventDto): number {
  if (a.lamport !== b.lamport) {
    return a.lamport - b.lamport;
  }
  if (a.id < b.id) return -1;
  if (a.id > b.id) return 1;
  return 0;
}

/**
 * Merges and deduplicates room events by `id`, returning them sorted by (lamport, id) ascending.
 */
export function mergeRoomEvents(
  existing: readonly RoomEventDto[],
  incoming: readonly RoomEventDto[],
): RoomEventDto[] {
  const byId = new Map<string, RoomEventDto>();
  for (const ev of existing) {
    byId.set(ev.id, ev);
  }
  for (const ev of incoming) {
    const known = byId.get(ev.id);
    // A direct-chat message becomes "delivered" once; never the other way back.
    if (!known || (ev.delivered === true && known.delivered === false)) {
      byId.set(ev.id, ev);
    }
  }
  return Array.from(byId.values()).sort(compareRoomEvents);
}

/**
 * Returns the opaque cursor (`id`) of the oldest loaded event for upward pagination.
 */
export function oldestEventCursor(eventList: readonly RoomEventDto[]): string | undefined {
  if (eventList.length === 0) return undefined;
  let oldest = eventList[0];
  for (let i = 1; i < eventList.length; i += 1) {
    if (compareRoomEvents(eventList[i], oldest) < 0) {
      oldest = eventList[i];
    }
  }
  return oldest.id;
}

function sortRoomFilesDesc(files: readonly RoomFileDto[]): RoomFileDto[] {
  return [...files].sort((a, b) => {
    if (b.wall_time !== a.wall_time) {
      return b.wall_time - a.wall_time;
    }
    return a.root_hash.localeCompare(b.root_hash);
  });
}

/**
 * Computes the active file list of a room from a sequence of `RoomEventDto`s.
 * Applies `FileShared` and `FileRemoved` (only when removed by the file's author)
 * in causal (lamport, id) order, preserving known `download_id`s and sorting newest first.
 */
export function computeRoomFiles(
  roomEvents: readonly RoomEventDto[],
  existingFiles: readonly RoomFileDto[] = [],
): RoomFileDto[] {
  const downloadByHash = new Map<string, string | null>();
  for (const file of existingFiles) {
    if (file.download_id) {
      downloadByHash.set(file.root_hash, file.download_id);
    }
  }

  const ordered = mergeRoomEvents([], roomEvents);
  const active = new Map<string, RoomFileDto>();

  for (const ev of ordered) {
    if (ev.body.type === 'FileShared') {
      const prevDownloadId =
        active.get(ev.body.root_hash)?.download_id ??
        downloadByHash.get(ev.body.root_hash) ??
        null;
      active.set(ev.body.root_hash, {
        root_hash: ev.body.root_hash,
        name: ev.body.name,
        size: ev.body.size,
        file_count: ev.body.file_count,
        author: ev.author,
        author_nickname: ev.author_nickname ?? null,
        wall_time: ev.wall_time,
        mine: ev.mine,
        download_id: prevDownloadId,
      });
    } else if (ev.body.type === 'FileRemoved') {
      const existing = active.get(ev.body.root_hash);
      if (existing && existing.author === ev.author) {
        active.delete(ev.body.root_hash);
      }
    }
  }

  return sortRoomFilesDesc(Array.from(active.values()));
}

/**
 * Incrementally applies a single `RoomEventDto` to an already-loaded room file list.
 */
export function applyFileEvent(
  currentFiles: readonly RoomFileDto[],
  event: RoomEventDto,
): RoomFileDto[] {
  if (event.body.type === 'FileShared') {
    const { root_hash, name, size, file_count } = event.body;
    const existing = currentFiles.find((f) => f.root_hash === root_hash);
    const nextFile: RoomFileDto = {
      root_hash,
      name,
      size,
      file_count,
      author: event.author,
      author_nickname: event.author_nickname ?? null,
      wall_time: event.wall_time,
      mine: event.mine,
      download_id: existing?.download_id ?? null,
    };
    const filtered = currentFiles.filter((f) => f.root_hash !== root_hash);
    return sortRoomFilesDesc([nextFile, ...filtered]);
  }

  if (event.body.type === 'FileRemoved') {
    const { root_hash } = event.body;
    const target = currentFiles.find((f) => f.root_hash === root_hash);
    if (!target || target.author !== event.author) {
      return currentFiles as RoomFileDto[];
    }
    return currentFiles.filter((f) => f.root_hash !== root_hash);
  }

  return currentFiles as RoomFileDto[];
}

export function setRoomFileDownloadId(
  currentFiles: readonly RoomFileDto[],
  rootHash: string,
  downloadId: string | null,
): RoomFileDto[] {
  let changed = false;
  const next = currentFiles.map((file) => {
    if (file.root_hash !== rootHash) return file;
    changed = true;
    return { ...file, download_id: downloadId };
  });
  return changed ? next : (currentFiles as RoomFileDto[]);
}

export function upsertRoom(current: readonly RoomDto[], incoming: RoomDto): RoomDto[] {
  const idx = current.findIndex((r) => r.id === incoming.id);
  if (idx === -1) {
    return [incoming, ...current];
  }
  const copy = [...current];
  copy[idx] = incoming;
  return copy;
}

export function removeRoom(current: readonly RoomDto[], roomId: string): RoomDto[] {
  return current.filter((r) => r.id !== roomId);
}

export function markRoomReadInList(current: readonly RoomDto[], roomId: string): RoomDto[] {
  let changed = false;
  const next = current.map((room) => {
    if (room.id !== roomId || room.unread_count === 0) return room;
    changed = true;
    return { ...room, unread_count: 0 };
  });
  return changed ? next : (current as RoomDto[]);
}

export function applyRoomEventToRoomList(
  current: readonly RoomDto[],
  event: RoomEventDto,
  openRoomId: string | null,
  alreadySeen = false,
): RoomDto[] {
  let changed = false;
  const next = current.map((room) => {
    if (room.id !== event.room) return room;

    const isOpen = openRoomId === room.id;
    let nextName = room.name;
    let nextLimit = room.member_limit;
    if (event.body.type === 'Meta') {
      nextName = event.body.name;
      nextLimit = event.body.member_limit;
    }

    const nextUnread = isOpen
      ? 0
      : alreadySeen
        ? room.unread_count
        : room.unread_count + 1;

    if (
      nextName === room.name &&
      nextLimit === room.member_limit &&
      nextUnread === room.unread_count
    ) {
      return room;
    }

    changed = true;
    return {
      ...room,
      name: nextName,
      member_limit: nextLimit,
      unread_count: nextUnread,
    };
  });

  return changed ? next : (current as RoomDto[]);
}

/** Marks own direct-chat messages as delivered (`room://delivered`). */
export function markDelivered(
  current: readonly RoomEventDto[],
  eventIds: readonly string[],
): RoomEventDto[] {
  const ids = new Set(eventIds);
  let changed = false;
  const next = current.map((ev) => {
    if (!ids.has(ev.id) || ev.delivered !== false) return ev;
    changed = true;
    return { ...ev, delivered: true };
  });
  return changed ? next : (current as RoomEventDto[]);
}

/** Events of a direct chat (`dm` set) belong to «Друзья», never to the room list. */
export function isDmEvent(event: Pick<RoomEventDto, 'dm' | 'room'>): boolean {
  return (event.dm ?? null) !== null || event.room.startsWith('dm-');
}

export function applyPresenceToRoomList(
  current: readonly RoomDto[],
  presenceEvent: RoomPresenceEvent,
): RoomDto[] {
  let changed = false;
  const next = current.map((room) => {
    if (room.id !== presenceEvent.id) return room;
    const nextOnline = presenceEvent.online.length;
    if (room.online_count === nextOnline) return room;
    changed = true;
    return { ...room, online_count: nextOnline };
  });
  return changed ? next : (current as RoomDto[]);
}

/* ==========================================================================
   Reactive Store
   ========================================================================== */

const rawRooms = writable<RoomDto[]>([]);
const rawRoomsLoading = writable(false);
const rawActiveRoomId = writable<string | null>(null);
const rawMessagesByRoom = writable<Record<string, RoomEventDto[]>>({});
const rawFilesByRoom = writable<Record<string, RoomFileDto[]>>({});
const rawPresenceByRoom = writable<Record<string, OnlinePeerDto[]>>({});
const rawPaginationByRoom = writable<Record<string, RoomPaginationState>>({});

const seenEventIds = new Map<string, Set<string>>();

function recordSeenEvents(roomId: string, evs: readonly RoomEventDto[]): void {
  let set = seenEventIds.get(roomId);
  if (!set) {
    set = new Set<string>();
    seenEventIds.set(roomId, set);
  }
  for (const ev of evs) {
    set.add(ev.id);
  }
}

function hasSeenEvent(roomId: string, eventId: string): boolean {
  return seenEventIds.get(roomId)?.has(eventId) ?? false;
}

export const rooms = {
  subscribe: rawRooms.subscribe,
};

export const roomsLoading = {
  subscribe: rawRoomsLoading.subscribe,
};

export const activeRoomId = {
  subscribe: rawActiveRoomId.subscribe,
};

export const roomMessagesByRoom = {
  subscribe: rawMessagesByRoom.subscribe,
};

export const roomFilesByRoom = {
  subscribe: rawFilesByRoom.subscribe,
};

export const roomPresenceByRoom = {
  subscribe: rawPresenceByRoom.subscribe,
};

export const roomPaginationByRoom = {
  subscribe: rawPaginationByRoom.subscribe,
};

export const totalUnreadRooms = derived(rawRooms, ($rooms) =>
  $rooms.reduce((sum, room) => sum + Math.max(0, room.unread_count), 0),
);

function updatePagination(
  roomId: string,
  patch: Partial<RoomPaginationState>,
): void {
  rawPaginationByRoom.update((map) => ({
    ...map,
    [roomId]: {
      ...(map[roomId] ?? DEFAULT_PAGINATION),
      ...patch,
    },
  }));
}

function ingestEventIntoRoom(event: RoomEventDto): void {
  const openId = get(rawActiveRoomId);
  const alreadySeen = hasSeenEvent(event.room, event.id);
  recordSeenEvents(event.room, [event]);

  rawMessagesByRoom.update((map) => {
    const existing = map[event.room];
    if (!existing && openId !== event.room) {
      return map;
    }
    return {
      ...map,
      [event.room]: mergeRoomEvents(existing ?? [], [event]),
    };
  });

  if (event.body.type === 'FileShared' || event.body.type === 'FileRemoved') {
    rawFilesByRoom.update((map) => {
      const existing = map[event.room];
      if (!existing && openId !== event.room) {
        return map;
      }
      return {
        ...map,
        [event.room]: applyFileEvent(existing ?? [], event),
      };
    });
  }

  if (!isDmEvent(event)) {
    rawRooms.update((list) => applyRoomEventToRoomList(list, event, openId, alreadySeen));
  }

  if (openId === event.room) {
    void api.roomMarkRead({ id: event.room }).catch(() => {});
  }
}

export async function refreshRooms(): Promise<void> {
  rawRoomsLoading.set(true);
  try {
    const list = await api.roomList();
    const openId = get(rawActiveRoomId);
    rawRooms.set(openId ? markRoomReadInList(list, openId) : list);
  } finally {
    rawRoomsLoading.set(false);
  }
}

export async function openRoom(roomId: string): Promise<void> {
  rawActiveRoomId.set(roomId);
  rawRooms.update((list) => markRoomReadInList(list, roomId));
  void api.roomMarkRead({ id: roomId }).catch(() => {});

  const prevPag = get(rawPaginationByRoom)[roomId];
  updatePagination(roomId, { loading: true });

  try {
    const [fetchedMessages, fetchedPresence, fetchedFiles] = await Promise.all([
      api.roomMessages({ id: roomId, limit: ROOM_MESSAGES_PAGE_SIZE }),
      api.roomPresence({ id: roomId }),
      api.roomFiles({ id: roomId }),
    ]);

    recordSeenEvents(roomId, fetchedMessages);

    rawMessagesByRoom.update((map) => ({
      ...map,
      [roomId]: mergeRoomEvents(map[roomId] ?? [], fetchedMessages),
    }));

    rawPresenceByRoom.update((map) => ({
      ...map,
      [roomId]: fetchedPresence,
    }));

    rawFilesByRoom.update((map) => ({
      ...map,
      [roomId]: sortRoomFilesDesc(fetchedFiles),
    }));

    rawRooms.update((list) =>
      applyPresenceToRoomList(markRoomReadInList(list, roomId), {
        id: roomId,
        online: fetchedPresence,
      }),
    );

    updatePagination(roomId, {
      loading: false,
      initialized: true,
      hasMore: prevPag?.initialized
        ? prevPag.hasMore
        : fetchedMessages.length >= ROOM_MESSAGES_PAGE_SIZE,
    });
  } catch (err) {
    updatePagination(roomId, { loading: false });
    throw err;
  }
}

export function closeRoom(roomId?: string): void {
  rawActiveRoomId.update((current) => {
    if (!roomId || current === roomId) {
      return null;
    }
    return current;
  });
}

/**
 * Loads an older page of events strictly before the oldest loaded event `id`.
 * Returns the number of newly added events.
 */
export async function loadOlderMessages(roomId: string): Promise<number> {
  const pag = get(rawPaginationByRoom)[roomId] ?? DEFAULT_PAGINATION;
  if (pag.loadingOlder || !pag.hasMore) {
    return 0;
  }

  const currentMessages = get(rawMessagesByRoom)[roomId] ?? [];
  const before = oldestEventCursor(currentMessages);
  if (!before) {
    updatePagination(roomId, { hasMore: false });
    return 0;
  }

  updatePagination(roomId, { loadingOlder: true });
  try {
    const older = await api.roomMessages({
      id: roomId,
      before,
      limit: ROOM_MESSAGES_PAGE_SIZE,
    });
    recordSeenEvents(roomId, older);

    const beforeCount = (get(rawMessagesByRoom)[roomId] ?? []).length;
    let addedCount = 0;
    rawMessagesByRoom.update((map) => {
      const merged = mergeRoomEvents(map[roomId] ?? [], older);
      addedCount = merged.length - beforeCount;
      return {
        ...map,
        [roomId]: merged,
      };
    });

    updatePagination(roomId, {
      loadingOlder: false,
      hasMore: older.length >= ROOM_MESSAGES_PAGE_SIZE && addedCount > 0,
    });

    return addedCount;
  } catch (err) {
    updatePagination(roomId, { loadingOlder: false });
    throw err;
  }
}

export async function createRoom(name: string, memberLimit?: number): Promise<RoomDto> {
  const room = await api.roomCreate({ name, memberLimit });
  rawRooms.update((list) => upsertRoom(list, room));
  return room;
}

export async function joinRoom(idText: string): Promise<RoomDto> {
  const room = await api.roomJoin({ idText });
  rawRooms.update((list) => upsertRoom(list, room));
  return room;
}

export async function leaveRoom(roomId: string): Promise<void> {
  await api.roomLeave({ id: roomId });
  rawRooms.update((list) => removeRoom(list, roomId));
  seenEventIds.delete(roomId);
  rawMessagesByRoom.update((map) => {
    const next = { ...map };
    delete next[roomId];
    return next;
  });
  rawFilesByRoom.update((map) => {
    const next = { ...map };
    delete next[roomId];
    return next;
  });
  rawPresenceByRoom.update((map) => {
    const next = { ...map };
    delete next[roomId];
    return next;
  });
  rawPaginationByRoom.update((map) => {
    const next = { ...map };
    delete next[roomId];
    return next;
  });
  closeRoom(roomId);
}

export async function sendRoomMessage(roomId: string, text: string): Promise<RoomEventDto> {
  const ev = await api.roomSend({ id: roomId, text });
  ingestEventIntoRoom(ev);
  return ev;
}

export async function shareRoomFile(roomId: string, path: string): Promise<RoomEventDto> {
  const ev = await api.roomShareFile({ id: roomId, path });
  ingestEventIntoRoom(ev);
  return ev;
}

export async function downloadRoomFile(
  roomId: string,
  rootHash: string,
  targetDir?: string,
): Promise<DownloadDto> {
  const dl = await api.roomDownloadFile({ id: roomId, rootHash, targetDir });
  upsertDownload(dl);
  rawFilesByRoom.update((map) => {
    const files = map[roomId];
    if (!files) return map;
    return {
      ...map,
      [roomId]: setRoomFileDownloadId(files, rootHash, dl.id),
    };
  });
  return dl;
}

export async function removeRoomFile(roomId: string, rootHash: string): Promise<RoomEventDto> {
  const ev = await api.roomRemoveFile({ id: roomId, rootHash });
  ingestEventIntoRoom(ev);
  return ev;
}

let unknownRoomTimer: ReturnType<typeof setTimeout> | undefined;

function refreshUnknownRoom(): void {
  if (unknownRoomTimer) return;
  unknownRoomTimer = setTimeout(() => {
    unknownRoomTimer = undefined;
    refreshRooms().catch(() => {});
  }, 300);
}

export async function initRoomsStore(): Promise<UnlistenFn> {
  const unlisteners: UnlistenFn[] = [];

  try {
    unlisteners.push(
      await events.onRoomEvent((event) => {
        ingestEventIntoRoom(event);
        // A room joined/created outside this window (another code path, restore): reload.
        if (!isDmEvent(event) && !get(rawRooms).some((r) => r.id === event.room)) {
          refreshUnknownRoom();
        }
      }),
    );
    unlisteners.push(
      await events.onRoomPresence((presenceEvent) => {
        rawPresenceByRoom.update((map) => ({
          ...map,
          [presenceEvent.id]: presenceEvent.online,
        }));
        rawRooms.update((list) => applyPresenceToRoomList(list, presenceEvent));
      }),
    );
    unlisteners.push(
      await events.onRoomDelivered(({ id, event_ids }) => {
        rawMessagesByRoom.update((map) => {
          const existing = map[id];
          if (!existing) return map;
          const next = markDelivered(existing, event_ids);
          return next === existing ? map : { ...map, [id]: next };
        });
      }),
    );
  } catch {
    // Ignore listener setup errors in non-interactive test environments
  }

  try {
    await refreshRooms();
  } catch {
    // Keep empty list if backend is unavailable
  }

  return () => {
    for (const unlisten of unlisteners) {
      unlisten();
    }
  };
}
