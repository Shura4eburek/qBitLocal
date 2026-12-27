import { describe, expect, it } from 'vitest';
import type { FriendDto } from '$lib/api';
import {
  friendBaseName,
  friendDisplayNames,
  markFriendRead,
  removeFriendFromList,
  sortFriends,
  upsertFriend,
} from './friends';

function friend(overrides: Partial<FriendDto> = {}): FriendDto {
  const id = overrides.endpoint_id ?? 'aaaaaa1111';
  return {
    endpoint_id: id,
    short_id: id.slice(0, 6),
    nickname: 'Kent',
    alias: null,
    online: false,
    unread_count: 0,
    removed_by_peer: false,
    added_at: 1,
    dm_id: `dm-${id}`,
    ...overrides,
  };
}

describe('friends store helpers', () => {
  it('prefers alias, then nickname, then short id', () => {
    expect(friendBaseName(friend({ alias: 'Brother' }))).toBe('Brother');
    expect(friendBaseName(friend())).toBe('Kent');
    expect(friendBaseName(friend({ nickname: '  ' }))).toBe('aaaaaa');
  });

  it('adds the short id to equal names only', () => {
    const a = friend({ endpoint_id: 'aaaaaa1111' });
    const b = friend({ endpoint_id: 'bbbbbb2222', nickname: 'kent' });
    const c = friend({ endpoint_id: 'cccccc3333', nickname: 'Masha' });
    const names = friendDisplayNames([a, b, c]);
    expect(names.get(a.endpoint_id)).toBe('Kent · aaaaaa');
    expect(names.get(b.endpoint_id)).toBe('kent · bbbbbb');
    expect(names.get(c.endpoint_id)).toBe('Masha');
  });

  it('sorts online, then unread, then name', () => {
    const offline = friend({ endpoint_id: 'o1', nickname: 'A' });
    const unread = friend({ endpoint_id: 'u1', nickname: 'Z', unread_count: 2 });
    const online = friend({ endpoint_id: 'n1', nickname: 'Y', online: true });
    expect(sortFriends([offline, unread, online]).map((f) => f.endpoint_id)).toEqual(['n1', 'u1', 'o1']);
  });

  it('applies update, removal and read', () => {
    const a = friend({ endpoint_id: 'a1', unread_count: 3 });
    let list = upsertFriend([], a);
    list = upsertFriend(list, { ...a, nickname: 'New' });
    expect(list).toHaveLength(1);
    expect(list[0].nickname).toBe('New');
    const read = markFriendRead(list, 'dm-a1');
    expect(read[0].unread_count).toBe(0);
    expect(markFriendRead(read, 'dm-a1')).toBe(read);
    expect(removeFriendFromList(list, 'a1')).toEqual([]);
  });
});
