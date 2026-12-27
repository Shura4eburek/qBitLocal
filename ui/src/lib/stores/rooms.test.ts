import { get } from 'svelte/store';
import { describe, expect, it } from 'vitest';
import type { RoomDto, RoomEventDto, RoomFileDto } from '$lib/api';
import { getErrorCode } from '$lib/errors';
import {
  applyFileEvent,
  applyPresenceToRoomList,
  applyRoomEventToRoomList,
  closeRoom,
  compareRoomEvents,
  computeRoomFiles,
  initRoomsStore,
  joinRoom,
  loadOlderMessages,
  markRoomReadInList,
  mergeRoomEvents,
  markDelivered,
  isDmEvent,
  oldestEventCursor,
  openRoom,
  removeRoom,
  roomFilesByRoom,
  roomMessagesByRoom,
  roomPaginationByRoom,
  roomPresenceByRoom,
  rooms,
  sendRoomMessage,
  setRoomFileDownloadId,
  upsertRoom,
} from './rooms';

function makeRoom(overrides: Partial<RoomDto> = {}): RoomDto {
  return {
    id: 'room-1',
    id_text: 'qbl-aaaaaa-bbbbbb-cccccc',
    name: 'Friends',
    member_limit: 20,
    unread_count: 0,
    online_count: 1,
    ...overrides,
  };
}

function makeEvent(overrides: Partial<RoomEventDto> = {}): RoomEventDto {
  return {
    id: 'ev-001',
    room: 'room-1',
    author: 'peer-a',
    author_nickname: 'Alice',
    lamport: 1,
    wall_time: 1_700_000_000,
    mine: false,
    body: { type: 'Chat', text: 'hello' },
    dm: null,
    delivered: null,
    ...overrides,
  };
}

describe('direct-chat events', () => {
  it('do not touch the room list and are recognized by dm or id', () => {
    const list = [
      { id: 'room-1', id_text: 'qbl-x', name: 'R', member_limit: 20, unread_count: 0, online_count: 1 },
    ];
    const dm = makeEvent({ room: 'dm-abc', dm: 'abc' });
    expect(isDmEvent(dm)).toBe(true);
    expect(isDmEvent(makeEvent())).toBe(false);
    expect(applyRoomEventToRoomList(list, dm, null)).toBe(list);
  });

  it('marks delivered once and keeps delivered on merge', () => {
    const sent = makeEvent({ id: 'm1', room: 'dm-abc', dm: 'abc', mine: true, delivered: false });
    const marked = markDelivered([sent], ['m1', 'other']);
    expect(marked[0].delivered).toBe(true);
    expect(markDelivered(marked, ['m1'])).toBe(marked);
    expect(mergeRoomEvents([sent], [{ ...sent, delivered: true }])[0].delivered).toBe(true);
    expect(mergeRoomEvents(marked, [sent])[0].delivered).toBe(true);
  });
});

describe('rooms store pure reducers', () => {
  it('sorts events by lamport ascending, then id ascending', () => {
    const e1 = makeEvent({ id: 'ev-b', lamport: 5 });
    const e2 = makeEvent({ id: 'ev-a', lamport: 5 });
    const e3 = makeEvent({ id: 'ev-z', lamport: 2 });

    expect([e1, e2, e3].sort(compareRoomEvents).map((e) => e.id)).toEqual([
      'ev-z',
      'ev-a',
      'ev-b',
    ]);
  });

  it('merges and deduplicates events by id across pagination and live echoes', () => {
    const existing = [
      makeEvent({ id: 'ev-30', lamport: 30, body: { type: 'Chat', text: 'm30' } }),
      makeEvent({ id: 'ev-31', lamport: 31, body: { type: 'Chat', text: 'm31' } }),
    ];

    // Simulate upward pagination returning an overlapping event + older events
    const olderPage = [
      makeEvent({ id: 'ev-28', lamport: 28, body: { type: 'Chat', text: 'm28' } }),
      makeEvent({ id: 'ev-29', lamport: 29, body: { type: 'Chat', text: 'm29' } }),
      makeEvent({ id: 'ev-30', lamport: 30, body: { type: 'Chat', text: 'm30-dup' } }),
    ];

    const afterPage = mergeRoomEvents(existing, olderPage);
    expect(afterPage.map((e) => e.id)).toEqual(['ev-28', 'ev-29', 'ev-30', 'ev-31']);
    expect(afterPage[2].body).toEqual({ type: 'Chat', text: 'm30' });

    // Simulate room_send + room://event echo of own message
    const ownMsg = makeEvent({
      id: 'ev-32',
      lamport: 32,
      mine: true,
      body: { type: 'Chat', text: 'my message' },
    });
    const afterSend = mergeRoomEvents(afterPage, [ownMsg]);
    const afterEcho = mergeRoomEvents(afterSend, [{ ...ownMsg }]);
    expect(afterEcho.map((e) => e.id)).toEqual(['ev-28', 'ev-29', 'ev-30', 'ev-31', 'ev-32']);
  });

  it('finds oldest event cursor accurately even on unsorted input', () => {
    expect(oldestEventCursor([])).toBeUndefined();
    const list = [
      makeEvent({ id: 'ev-10', lamport: 10 }),
      makeEvent({ id: 'ev-02', lamport: 2 }),
      makeEvent({ id: 'ev-01', lamport: 2 }),
    ];
    expect(oldestEventCursor(list)).toBe('ev-01');
  });

  it('computes active room files from events respecting causal order and author-only removal', () => {
    const events: RoomEventDto[] = [
      // Out-of-order arrival: removal arrives before share in array, but has higher lamport
      makeEvent({
        id: 'ev-4',
        lamport: 4,
        wall_time: 1400,
        author: 'peer-a',
        body: { type: 'FileRemoved', root_hash: 'hash-1' },
      }),
      makeEvent({
        id: 'ev-1',
        lamport: 1,
        wall_time: 1100,
        author: 'peer-a',
        author_nickname: 'Alice',
        body: {
          type: 'FileShared',
          root_hash: 'hash-1',
          name: 'Draft.zip',
          size: 1024,
          file_count: 1,
        },
      }),
      makeEvent({
        id: 'ev-2',
        lamport: 2,
        wall_time: 1200,
        author: 'peer-b',
        author_nickname: 'Bob',
        body: {
          type: 'FileShared',
          root_hash: 'hash-2',
          name: 'Footage',
          size: 5000,
          file_count: 4,
        },
      }),
      // Unauthorized removal attempt by peer-a for peer-b's file -> must be ignored
      makeEvent({
        id: 'ev-3',
        lamport: 3,
        wall_time: 1300,
        author: 'peer-a',
        body: { type: 'FileRemoved', root_hash: 'hash-2' },
      }),
      makeEvent({
        id: 'ev-5',
        lamport: 5,
        wall_time: 1500,
        author: 'peer-a',
        author_nickname: 'Alice',
        mine: true,
        body: {
          type: 'FileShared',
          root_hash: 'hash-3',
          name: 'Final.mov',
          size: 9000,
          file_count: 1,
        },
      }),
    ];

    const existingFiles: RoomFileDto[] = [
      {
        root_hash: 'hash-2',
        name: 'Footage',
        size: 5000,
        file_count: 4,
        author: 'peer-b',
        author_nickname: 'Bob',
        wall_time: 1200,
        mine: false,
        download_id: 'dl-existing-2',
      },
    ];

    const files = computeRoomFiles(events, existingFiles);
    expect(files.map((f) => f.root_hash)).toEqual(['hash-3', 'hash-2']);
    expect(files[0].mine).toBe(true);
    expect(files[0].download_id).toBeNull();
    expect(files[1].download_id).toBe('dl-existing-2');
  });

  it('incrementally applies FileShared, FileRemoved, and download_id updates', () => {
    const initial: RoomFileDto[] = [
      {
        root_hash: 'h1',
        name: 'A.bin',
        size: 100,
        file_count: 1,
        author: 'peer-a',
        author_nickname: 'Alice',
        wall_time: 1000,
        mine: true,
        download_id: null,
      },
    ];

    // Chat event leaves array untouched
    const afterChat = applyFileEvent(initial, makeEvent({ body: { type: 'Chat', text: 'hi' } }));
    expect(afterChat).toBe(initial);

    // New FileShared prepended newest-first
    const afterShare = applyFileEvent(
      initial,
      makeEvent({
        id: 'ev-share',
        lamport: 2,
        wall_time: 2000,
        author: 'peer-b',
        author_nickname: 'Bob',
        mine: false,
        body: { type: 'FileShared', root_hash: 'h2', name: 'B.bin', size: 200, file_count: 2 },
      }),
    );
    expect(afterShare.map((f) => f.root_hash)).toEqual(['h2', 'h1']);

    // Attaching download_id
    const withDl = setRoomFileDownloadId(afterShare, 'h2', 'dl-99');
    expect(withDl[0].download_id).toBe('dl-99');

    // Wrong author cannot remove h2
    const afterBadRemove = applyFileEvent(
      withDl,
      makeEvent({
        id: 'ev-bad-rm',
        author: 'peer-a',
        body: { type: 'FileRemoved', root_hash: 'h2' },
      }),
    );
    expect(afterBadRemove).toBe(withDl);

    // Original author removes h1
    const afterRemove = applyFileEvent(
      withDl,
      makeEvent({
        id: 'ev-rm',
        author: 'peer-a',
        body: { type: 'FileRemoved', root_hash: 'h1' },
      }),
    );
    expect(afterRemove.map((f) => f.root_hash)).toEqual(['h2']);
  });

  it('tracks unread_count, Meta updates, and presence across rooms', () => {
    const list = [
      makeRoom({ id: 'r1', name: 'Room 1', unread_count: 1, online_count: 1 }),
      makeRoom({ id: 'r2', name: 'Room 2', unread_count: 0, online_count: 2 }),
    ];

    // New event in non-open room increments unread
    const afterBgEvent = applyRoomEventToRoomList(
      list,
      makeEvent({ id: 'e1', room: 'r2' }),
      'r1',
      false,
    );
    expect(afterBgEvent[1].unread_count).toBe(1);

    // Duplicate event (alreadySeen=true) does not double increment
    const afterDup = applyRoomEventToRoomList(
      afterBgEvent,
      makeEvent({ id: 'e1', room: 'r2' }),
      'r1',
      true,
    );
    expect(afterDup[1].unread_count).toBe(1);

    // Event in open room keeps unread at 0 and applies Meta changes
    const afterOpenMeta = applyRoomEventToRoomList(
      afterDup,
      makeEvent({
        id: 'e2',
        room: 'r1',
        body: { type: 'Meta', name: 'Renamed Room', member_limit: 35 },
      }),
      'r1',
      false,
    );
    expect(afterOpenMeta[0].name).toBe('Renamed Room');
    expect(afterOpenMeta[0].member_limit).toBe(35);
    expect(afterOpenMeta[0].unread_count).toBe(0);

    // Presence update updates online_count
    const afterPresence = applyPresenceToRoomList(afterOpenMeta, {
      id: 'r2',
      online: [
        { endpoint_id: 'p1', nickname: 'A' },
        { endpoint_id: 'p2', nickname: 'B' },
        { endpoint_id: 'p3', nickname: 'C' },
      ],
    });
    expect(afterPresence[1].online_count).toBe(3);

    // Mark read zeroes unread_count
    const afterRead = markRoomReadInList(afterPresence, 'r2');
    expect(afterRead[1].unread_count).toBe(0);

    // Upsert & remove
    const added = upsertRoom(afterRead, makeRoom({ id: 'r3', name: 'Room 3' }));
    expect(added.map((r) => r.id)).toEqual(['r3', 'r1', 'r2']);
    const removed = removeRoom(added, 'r1');
    expect(removed.map((r) => r.id)).toEqual(['r3', 'r2']);
  });
});

describe('rooms store with mockApi integration', () => {
  it('loads rooms, paginates messages upward, deduplicates room_send echo, and returns RoomFull/RoomNotFound errors', async () => {
    const unlisten = await initRoomsStore();
    try {
      const list = get(rooms);
      expect(list.length).toBeGreaterThanOrEqual(2);

      const studio = list.find((r) => r.id === 'room-friends-studio');
      expect(studio).toBeDefined();

      await openRoom(studio!.id);

      const firstPage = get(roomMessagesByRoom)[studio!.id] ?? [];
      expect(firstPage.length).toBe(30);
      expect(get(roomPaginationByRoom)[studio!.id]?.hasMore).toBe(true);
      expect((get(roomPresenceByRoom)[studio!.id] ?? []).length).toBeGreaterThanOrEqual(2);
      expect((get(roomFilesByRoom)[studio!.id] ?? []).length).toBeGreaterThanOrEqual(2);

      // Opening room zeroes unread_count
      expect(get(rooms).find((r) => r.id === studio!.id)?.unread_count).toBe(0);

      // Paginate older messages upward
      const added = await loadOlderMessages(studio!.id);
      expect(added).toBeGreaterThan(0);
      const afterOlder = get(roomMessagesByRoom)[studio!.id] ?? [];
      expect(afterOlder.length).toBe(30 + added);
      expect(get(roomPaginationByRoom)[studio!.id]?.hasMore).toBe(false);

      // Send a message; mockApi also emits room://event — store must deduplicate
      const sent = await sendRoomMessage(studio!.id, 'Test message from vitest');
      const afterSend = get(roomMessagesByRoom)[studio!.id] ?? [];
      expect(afterSend.filter((e) => e.id === sent.id).length).toBe(1);
      expect(afterSend[afterSend.length - 1]?.id).toBe(sent.id);

      // Join errors
      await expect(joinRoom('qbl-full')).rejects.toMatchObject({ code: 'RoomFull' });
      try {
        await joinRoom('qbl-does-not-exist');
        expect.unreachable('Should have thrown RoomNotFound');
      } catch (err) {
        expect(getErrorCode(err)).toBe('RoomNotFound');
      }

      closeRoom(studio!.id);
    } finally {
      unlisten();
    }
  });
});
