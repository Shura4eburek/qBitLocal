import { derived, get, writable } from 'svelte/store';
import {
  api,
  events,
  type FriendCodeDto,
  type FriendDto,
  type FriendRedeemDto,
  type UnlistenFn,
} from '$lib/api';

/* ==========================================================================
   Pure helpers (covered by Vitest)
   ========================================================================== */

/** Name shown for a friend: the local alias, else the nickname, else the short id. */
export function friendBaseName(friend: Pick<FriendDto, 'alias' | 'nickname' | 'short_id'>): string {
  return friend.alias?.trim() || friend.nickname.trim() || friend.short_id;
}

/**
 * Display names of all friends; two friends with the same name get `· short_id`
 * so they can be told apart (nicknames are not unique).
 */
export function friendDisplayNames(list: readonly FriendDto[]): Map<string, string> {
  const counts = new Map<string, number>();
  for (const f of list) {
    const base = friendBaseName(f).toLowerCase();
    counts.set(base, (counts.get(base) ?? 0) + 1);
  }
  const out = new Map<string, string>();
  for (const f of list) {
    const base = friendBaseName(f);
    const dup = (counts.get(base.toLowerCase()) ?? 0) > 1;
    out.set(f.endpoint_id, dup ? `${base} · ${f.short_id}` : base);
  }
  return out;
}

/** Online first, then unread, then by name. */
export function sortFriends(list: readonly FriendDto[]): FriendDto[] {
  return [...list].sort((a, b) => {
    if (a.online !== b.online) return a.online ? -1 : 1;
    const ua = a.unread_count > 0;
    const ub = b.unread_count > 0;
    if (ua !== ub) return ua ? -1 : 1;
    const cmp = friendBaseName(a).toLowerCase().localeCompare(friendBaseName(b).toLowerCase());
    if (cmp !== 0) return cmp;
    return a.endpoint_id.localeCompare(b.endpoint_id);
  });
}

export function upsertFriend(list: readonly FriendDto[], friend: FriendDto): FriendDto[] {
  const idx = list.findIndex((f) => f.endpoint_id === friend.endpoint_id);
  if (idx === -1) return sortFriends([...list, friend]);
  const copy = [...list];
  copy[idx] = friend;
  return sortFriends(copy);
}

export function removeFriendFromList(list: readonly FriendDto[], endpointId: string): FriendDto[] {
  return list.filter((f) => f.endpoint_id !== endpointId);
}

/** Opening a chat clears its counter locally before the core confirms it. */
export function markFriendRead(list: readonly FriendDto[], dmId: string): FriendDto[] {
  let changed = false;
  const next = list.map((f) => {
    if (f.dm_id !== dmId || f.unread_count === 0) return f;
    changed = true;
    return { ...f, unread_count: 0 };
  });
  return changed ? next : (list as FriendDto[]);
}

/* ==========================================================================
   Reactive store
   ========================================================================== */

const rawFriends = writable<FriendDto[]>([]);
const rawPending = writable<FriendRedeemDto[]>([]);
const rawCodes = writable<FriendCodeDto[]>([]);
const rawOpenDm = writable<string | null>(null);

export const friends = { subscribe: rawFriends.subscribe };
export const friendPending = { subscribe: rawPending.subscribe };
export const friendCodes = { subscribe: rawCodes.subscribe };
export const openDmId = { subscribe: rawOpenDm.subscribe };

export const friendNames = derived(rawFriends, ($f) => friendDisplayNames($f));

export const totalUnreadFriends = derived(rawFriends, ($f) =>
  $f.reduce((sum, f) => sum + Math.max(0, f.unread_count), 0),
);

export async function refreshFriends(): Promise<void> {
  const [list, pending] = await Promise.all([api.friendList(), api.friendPending()]);
  const open = get(rawOpenDm);
  const sorted = sortFriends(list);
  rawFriends.set(open ? markFriendRead(sorted, open) : sorted);
  rawPending.set(pending);
}

export async function refreshFriendCodes(): Promise<void> {
  rawCodes.set(await api.friendCodeList());
}

export async function createFriendCode(): Promise<FriendCodeDto> {
  const code = await api.friendCodeCreate();
  rawCodes.update((list) => [code, ...list.filter((c) => c.token !== code.token)]);
  return code;
}

export async function revokeFriendCode(token: string): Promise<void> {
  await api.friendCodeRevoke(token);
  rawCodes.update((list) => list.filter((c) => c.token !== token));
}

export async function addFriend(code: string) {
  const result = await api.friendAdd(code.trim());
  if (result.status === 'added') {
    rawFriends.update((list) => upsertFriend(list, result.friend));
  } else {
    rawPending.set(await api.friendPending());
  }
  return result;
}

export async function cancelPending(creator: string): Promise<void> {
  await api.friendPendingCancel(creator);
  rawPending.update((list) => list.filter((p) => p.creator !== creator));
}

export async function renameFriend(endpointId: string, alias: string | null): Promise<void> {
  const friend = await api.friendRename(endpointId, alias);
  rawFriends.update((list) => upsertFriend(list, friend));
}

export async function removeFriend(endpointId: string): Promise<void> {
  await api.friendRemove(endpointId);
  rawFriends.update((list) => removeFriendFromList(list, endpointId));
}

/** The direct chat open in the UI (its unread counter stays at 0). */
export function setOpenDm(dmId: string | null): void {
  rawOpenDm.set(dmId);
  if (dmId) {
    rawFriends.update((list) => markFriendRead(list, dmId));
  }
}

export async function initFriendsStore(): Promise<UnlistenFn> {
  const unlisteners = await Promise.all([
    events.onFriendUpdate((friend) => {
      const open = get(rawOpenDm);
      const f = open === friend.dm_id ? { ...friend, unread_count: 0 } : friend;
      rawFriends.update((list) => upsertFriend(list, f));
      if (open === friend.dm_id && friend.unread_count > 0) {
        void api.roomMarkRead({ id: friend.dm_id }).catch(() => {});
      }
    }),
    events.onFriendRemoved(({ endpoint_id }) => {
      rawFriends.update((list) => removeFriendFromList(list, endpoint_id));
    }),
    events.onFriendPending((pending) => {
      rawPending.set(pending);
      void refreshFriends().catch(() => {});
    }),
  ]);
  void refreshFriends().catch(() => {});
  return () => {
    for (const u of unlisteners) u();
  };
}
