<script lang="ts">
  import { onMount } from 'svelte';
  import {
    Check,
    ChevronRight,
    Copy,
    Pencil,
    Plus,
    Trash2,
    UserMinus,
    UserPlus,
    Users,
  } from 'lucide-svelte';
  import { Badge, Button, Dialog, EmptyState, Input, toast } from '$lib/ui';
  import RoomView from './RoomView.svelte';
  import type { FriendCodeDto, FriendDto, RoomDto } from '$lib/api';
  import { copyTextToClipboard } from '$lib/dialogs';
  import { formatAppError, notifyError } from '$lib/errors';
  import { locale, t } from '$lib/i18n';
  import {
    addFriend,
    cancelPending,
    createFriendCode,
    friendCodes,
    friendNames,
    friendPending,
    friends,
    refreshFriendCodes,
    removeFriend,
    renameFriend,
    revokeFriendCode,
    setOpenDm,
  } from '$lib/stores/friends';

  const MAX_ALIAS = 64;

  let selectedId = $state<string | null>(null);

  // Add dialog
  let addOpen = $state(false);
  let addTab = $state<'create' | 'redeem'>('create');
  let creatingCode = $state(false);
  let copiedToken = $state<string | null>(null);
  let codeText = $state('');
  let codeError = $state<string | null>(null);
  let adding = $state(false);

  // Rename / remove dialogs
  let renameTarget = $state<FriendDto | null>(null);
  let renameOpen = $state(false);
  let renameValue = $state('');
  let renameError = $state<string | null>(null);
  let removeTarget = $state<FriendDto | null>(null);
  let removeOpen = $state(false);
  let removing = $state(false);

  const selected = $derived(selectedId ? ($friends.find((f) => f.endpoint_id === selectedId) ?? null) : null);

  const selectedRoom = $derived.by((): RoomDto | null => {
    if (!selected) return null;
    return {
      id: selected.dm_id,
      id_text: '',
      name: nameOf(selected),
      member_limit: 2,
      unread_count: selected.unread_count,
      online_count: selected.online ? 2 : 1,
    };
  });

  $effect(() => {
    if (selectedId && !selected) {
      selectedId = null;
    }
  });

  $effect(() => {
    setOpenDm(selected?.dm_id ?? null);
  });

  onMount(() => {
    void refreshFriendCodes().catch(() => {});
    return () => setOpenDm(null);
  });

  function nameOf(friend: FriendDto): string {
    return $friendNames.get(friend.endpoint_id) ?? (friend.alias || friend.nickname || friend.short_id);
  }

  function formatDate(secs: number): string {
    return new Date(secs * 1000).toLocaleDateString($locale === 'ru' ? 'ru-RU' : 'en-US', {
      day: 'numeric',
      month: 'long',
      hour: '2-digit',
      minute: '2-digit',
    });
  }

  function openAdd(tab: 'create' | 'redeem') {
    addTab = tab;
    codeText = '';
    codeError = null;
    copiedToken = null;
    addOpen = true;
  }

  async function handleCreateCode() {
    creatingCode = true;
    try {
      const code = await createFriendCode();
      await handleCopy(code);
    } catch (err) {
      notifyError(err);
    } finally {
      creatingCode = false;
    }
  }

  async function handleCopy(code: FriendCodeDto) {
    try {
      await copyTextToClipboard(code.text);
      copiedToken = code.token;
      toast.success(t('friends.addDialog.copied'));
    } catch (err) {
      notifyError(err);
    }
  }

  async function handleRevoke(code: FriendCodeDto) {
    try {
      await revokeFriendCode(code.token);
      toast.success(t('friends.addDialog.revokedToast'));
    } catch (err) {
      notifyError(err);
    }
  }

  async function handleRedeem(event: SubmitEvent) {
    event.preventDefault();
    const text = codeText.trim();
    if (!text) {
      codeError = t('friends.addDialog.inputEmptyError');
      return;
    }
    codeError = null;
    adding = true;
    try {
      const result = await addFriend(text);
      if (result.status === 'added') {
        addOpen = false;
        toast.success(t('friends.addDialog.addedToast', { name: nameOf(result.friend) }));
        selectedId = result.friend.endpoint_id;
      } else {
        codeText = '';
      }
    } catch (err) {
      codeError = formatAppError(err);
    } finally {
      adding = false;
    }
  }

  function openRename(friend: FriendDto) {
    renameTarget = friend;
    renameValue = friend.alias ?? '';
    renameError = null;
    renameOpen = true;
  }

  async function handleRename(event?: SubmitEvent, reset = false) {
    event?.preventDefault();
    if (!renameTarget) return;
    const value = reset ? '' : renameValue.trim();
    if (value.length > MAX_ALIAS) {
      renameError = t('friends.rename.tooLongError');
      return;
    }
    try {
      await renameFriend(renameTarget.endpoint_id, value || null);
      renameOpen = false;
      toast.success(t('friends.rename.savedToast'));
    } catch (err) {
      notifyError(err);
    }
  }

  function openRemove(friend: FriendDto) {
    removeTarget = friend;
    removeOpen = true;
  }

  async function handleRemove() {
    if (!removeTarget) return;
    const name = nameOf(removeTarget);
    removing = true;
    try {
      await removeFriend(removeTarget.endpoint_id);
      removeOpen = false;
      if (selectedId === removeTarget.endpoint_id) selectedId = null;
      toast.success(t('friends.remove.removedToast', { name }));
    } catch (err) {
      notifyError(err);
    } finally {
      removing = false;
    }
  }
</script>

<div class="friends-page {selectedRoom ? 'is-detail' : ''}">
  {#if selected && selectedRoom}
    <RoomView
      room={selectedRoom}
      friend={selected}
      onBack={() => (selectedId = null)}
      onRename={() => openRename(selected)}
      onRemove={() => openRemove(selected)}
    />
  {:else}
    <header class="page-header">
      <div class="header-left">
        <h1 class="page-title">{t('friends.title')}</h1>
        {#if $friends.length > 0}
          <Badge variant="neutral" size="sm" class="tabular-nums">{$friends.length}</Badge>
        {/if}
      </div>
      <div class="header-actions">
        <Button variant="secondary" onclick={() => openAdd('redeem')}>
          <UserPlus size={15} />
          {t('friends.addDialog.tabRedeem')}
        </Button>
        <Button variant="primary" onclick={() => openAdd('create')}>
          <Plus size={15} />
          {t('friends.add')}
        </Button>
      </div>
    </header>

    <div class="content">
      {#if $friendPending.length > 0}
        <ul class="pending-list">
          {#each $friendPending as p (p.creator)}
            <li class="pending-item">
              <span class="pending-dot" aria-hidden="true"></span>
              <span class="pending-text">
                {p.last_error && p.last_error !== 'Offline'
                  ? formatAppError({ code: p.last_error, message: p.last_error })
                  : t('friends.addDialog.pendingTitle')}
              </span>
              <span class="mono pending-id">{p.creator.slice(0, 6)}</span>
              <Button variant="ghost" size="sm" onclick={() => cancelPending(p.creator).catch(notifyError)}>
                {t('friends.addDialog.pendingCancel')}
              </Button>
            </li>
          {/each}
        </ul>
      {/if}

      {#if $friends.length === 0}
        <div class="empty-wrap">
          <EmptyState title={t('friends.emptyTitle')} description={t('friends.emptyDescription')}>
            {#snippet icon()}
              <Users size={22} />
            {/snippet}
            {#snippet action()}
              <Button variant="primary" onclick={() => openAdd('create')}>
                <Plus size={15} />
                {t('friends.add')}
              </Button>
            {/snippet}
          </EmptyState>
        </div>
      {:else}
        <ul class="friend-list">
          {#each $friends as friend (friend.endpoint_id)}
            <li class="friend-card">
              <button
                type="button"
                class="card-trigger"
                aria-label={`${nameOf(friend)} — ${t('friends.openDm')}`}
                onclick={() => (selectedId = friend.endpoint_id)}
              >
                <div class="avatar {friend.unread_count > 0 ? 'has-unread' : ''}" aria-hidden="true">
                  {nameOf(friend).slice(0, 1).toUpperCase()}
                  <span class="presence {friend.online ? 'is-online' : ''}"></span>
                </div>
                <div class="friend-body">
                  <div class="friend-top">
                    <span class="friend-name" title={friend.endpoint_id}>{nameOf(friend)}</span>
                    {#if friend.unread_count > 0}
                      <Badge variant="accent" size="sm" class="tabular-nums">{friend.unread_count}</Badge>
                    {/if}
                  </div>
                  <div class="friend-meta">
                    {#if friend.removed_by_peer}
                      <span class="removed">{t('friends.removedByPeerBanner')}</span>
                    {:else}
                      <span>{friend.online ? t('friends.online') : t('friends.offline')}</span>
                    {/if}
                    {#if friend.alias && friend.alias !== friend.nickname}
                      <span class="meta-sep" aria-hidden="true">·</span>
                      <span>{friend.nickname}</span>
                    {/if}
                  </div>
                </div>
                <span class="chevron" aria-hidden="true"><ChevronRight size={16} /></span>
              </button>
              <div class="friend-actions">
                <Button
                  variant="ghost"
                  size="sm"
                  iconOnly
                  title={t('friends.rename.action')}
                  aria-label={t('friends.rename.action')}
                  onclick={() => openRename(friend)}
                >
                  <Pencil size={14} />
                </Button>
                <Button
                  variant="ghost"
                  size="sm"
                  iconOnly
                  title={t('friends.remove.action')}
                  aria-label={t('friends.remove.action')}
                  onclick={() => openRemove(friend)}
                >
                  <UserMinus size={14} />
                </Button>
              </div>
            </li>
          {/each}
        </ul>
      {/if}
    </div>
  {/if}

  <Dialog
    bind:open={addOpen}
    title={t('friends.addDialog.title')}
    description={t('friends.addDialog.description')}
    closeLabel={t('common.close')}
    size="sm"
  >
    <div class="segmented" role="tablist">
      <button
        type="button"
        role="tab"
        aria-selected={addTab === 'create'}
        class="seg-btn {addTab === 'create' ? 'is-active' : ''}"
        onclick={() => (addTab = 'create')}
      >
        {t('friends.addDialog.tabCreate')}
      </button>
      <button
        type="button"
        role="tab"
        aria-selected={addTab === 'redeem'}
        class="seg-btn {addTab === 'redeem' ? 'is-active' : ''}"
        onclick={() => (addTab = 'redeem')}
      >
        {t('friends.addDialog.tabRedeem')}
      </button>
    </div>

    {#if addTab === 'create'}
      <div class="dialog-body">
        <p class="hint">{t('friends.addDialog.codeHint')}</p>
        {#if $friendCodes.length === 0}
          <p class="muted">{t('friends.addDialog.noActiveCodes')}</p>
        {:else}
          <ul class="code-list">
            {#each $friendCodes as code (code.token)}
              <li class="code-item">
                <Input value={code.text} readonly monospace aria-label={t('friends.addDialog.title')}>
                  {#snippet trailing()}
                    <Button
                      variant="ghost"
                      size="sm"
                      iconOnly
                      title={t('friends.addDialog.copy')}
                      aria-label={t('friends.addDialog.copy')}
                      onclick={() => handleCopy(code)}
                    >
                      {#if copiedToken === code.token}
                        <Check size={14} />
                      {:else}
                        <Copy size={14} />
                      {/if}
                    </Button>
                  {/snippet}
                </Input>
                <div class="code-meta">
                  <span>{t('friends.addDialog.expiresAt', { date: formatDate(code.expires_at) })}</span>
                  <Button variant="ghost" size="sm" onclick={() => handleRevoke(code)}>
                    <Trash2 size={13} />
                    {t('friends.addDialog.revoke')}
                  </Button>
                </div>
              </li>
            {/each}
          </ul>
        {/if}
      </div>
    {:else}
      <form id="redeem-form" class="dialog-body" onsubmit={handleRedeem} novalidate>
        <Input
          bind:value={codeText}
          label={t('friends.addDialog.inputLabel')}
          placeholder={t('friends.addDialog.inputPlaceholder')}
          error={codeError ?? undefined}
          monospace
          disabled={adding}
          oninput={() => {
            if (codeError) codeError = null;
          }}
        />
        {#if $friendPending.length > 0}
          <p class="muted">{t('friends.addDialog.pendingTitle')}</p>
        {/if}
      </form>
    {/if}

    {#snippet footer()}
      <Button variant="secondary" onclick={() => (addOpen = false)}>{t('common.close')}</Button>
      {#if addTab === 'create'}
        <Button variant="primary" loading={creatingCode} onclick={handleCreateCode}>
          <Plus size={14} />
          {t('friends.addDialog.createNew')}
        </Button>
      {:else}
        <Button type="submit" form="redeem-form" variant="primary" loading={adding}>
          {t('friends.addDialog.submit')}
        </Button>
      {/if}
    {/snippet}
  </Dialog>

  <Dialog
    bind:open={renameOpen}
    title={t('friends.rename.title')}
    description={t('friends.rename.description')}
    closeLabel={t('common.close')}
    size="sm"
  >
    <form id="rename-form" class="dialog-body" onsubmit={(e) => handleRename(e)} novalidate>
      <Input
        bind:value={renameValue}
        label={t('friends.rename.label')}
        placeholder={t('friends.rename.placeholder')}
        error={renameError ?? undefined}
        maxlength={MAX_ALIAS}
      />
    </form>
    {#snippet footer()}
      <Button variant="ghost" onclick={() => handleRename(undefined, true)}>{t('friends.rename.reset')}</Button>
      <Button variant="secondary" onclick={() => (renameOpen = false)}>{t('common.cancel')}</Button>
      <Button type="submit" form="rename-form" variant="primary">{t('common.save')}</Button>
    {/snippet}
  </Dialog>

  <Dialog
    bind:open={removeOpen}
    title={t('friends.remove.title')}
    description={removeTarget ? t('friends.remove.confirmDescription', { name: nameOf(removeTarget) }) : ''}
    closeLabel={t('common.close')}
    size="sm"
  >
    {#snippet footer()}
      <Button variant="secondary" disabled={removing} onclick={() => (removeOpen = false)}>
        {t('common.cancel')}
      </Button>
      <Button variant="danger" loading={removing} onclick={handleRemove}>
        {t('friends.remove.confirm')}
      </Button>
    {/snippet}
  </Dialog>
</div>

<style>
  .friends-page {
    position: relative;
    display: flex;
    flex-direction: column;
    min-height: 100%;
  }

  .friends-page.is-detail {
    height: 100%;
    min-height: 0;
    overflow: hidden;
  }

  .page-header {
    position: sticky;
    top: var(--space-0);
    z-index: var(--z-sticky);
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-4);
    flex-wrap: wrap;
    padding: var(--space-4) var(--space-6);
    background-color: var(--color-surface);
    border-bottom: var(--border-width) solid var(--color-border);
  }

  .header-left,
  .header-actions {
    display: flex;
    align-items: center;
    gap: var(--space-2);
  }

  .page-title {
    font-size: var(--text-lg);
    font-weight: var(--weight-semibold);
    letter-spacing: var(--tracking-tight);
    color: var(--color-text);
  }

  .content {
    flex: 1;
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
    padding: var(--space-5) var(--space-6) var(--space-8);
  }

  .empty-wrap {
    flex: 1;
    display: flex;
    align-items: center;
    justify-content: center;
  }

  .pending-list,
  .friend-list,
  .code-list {
    display: flex;
    flex-direction: column;
    gap: var(--space-2-5);
  }

  .pending-item {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    padding: var(--space-2) var(--space-3);
    border-radius: var(--radius-md);
    border: var(--border-width) dashed var(--color-border-strong);
    font-size: var(--text-sm);
    color: var(--color-text-muted);
  }

  .pending-text {
    flex: 1;
  }

  .pending-dot {
    width: 8px;
    height: 8px;
    border-radius: var(--radius-full);
    background-color: var(--color-warning, var(--color-accent));
  }

  .friend-card {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    padding: var(--space-3) var(--space-4);
    background-color: var(--color-surface);
    border: var(--border-width) solid var(--color-border);
    border-radius: var(--radius-lg);
    box-shadow: var(--shadow-xs);
  }

  .friend-card:hover {
    border-color: var(--color-border-strong);
    box-shadow: var(--shadow-sm);
  }

  .card-trigger {
    flex: 1;
    min-width: 0;
    display: flex;
    align-items: center;
    gap: var(--space-3);
    text-align: left;
    border-radius: var(--radius-md);
  }

  .avatar {
    position: relative;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: var(--control-height-md);
    height: var(--control-height-md);
    border-radius: var(--radius-full);
    background-color: var(--color-surface-subtle);
    color: var(--color-text-muted);
    font-weight: var(--weight-semibold);
    flex-shrink: 0;
  }

  .avatar.has-unread {
    background-color: var(--color-accent-subtle);
    color: var(--color-accent);
  }

  .presence {
    position: absolute;
    right: -1px;
    bottom: -1px;
    width: 10px;
    height: 10px;
    border-radius: var(--radius-full);
    background-color: var(--color-text-subtle);
    border: 2px solid var(--color-surface);
  }

  .presence.is-online {
    background-color: var(--color-success);
  }

  .friend-body {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
  }

  .friend-top {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    min-width: 0;
  }

  .friend-name {
    font-size: var(--text-md);
    font-weight: var(--weight-semibold);
    color: var(--color-text);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .friend-meta {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    font-size: var(--text-xs);
    color: var(--color-text-muted);
  }

  .removed {
    color: var(--color-danger);
  }

  .meta-sep,
  .chevron {
    color: var(--color-text-subtle);
  }

  .friend-actions {
    display: flex;
    gap: var(--space-1);
    padding-left: var(--space-2);
    border-left: var(--border-width) solid var(--color-border);
  }

  .segmented {
    display: flex;
    gap: var(--space-1);
    padding: var(--space-1);
    margin-bottom: var(--space-4);
    border-radius: var(--radius-md);
    background-color: var(--color-surface-subtle);
  }

  .seg-btn {
    flex: 1;
    padding: var(--space-1-5, 6px) var(--space-3);
    border-radius: var(--radius-sm);
    font-size: var(--text-sm);
    color: var(--color-text-muted);
  }

  .seg-btn.is-active {
    background-color: var(--color-surface);
    color: var(--color-text);
    box-shadow: var(--shadow-xs);
  }

  .dialog-body {
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
  }

  .hint,
  .muted {
    font-size: var(--text-sm);
    color: var(--color-text-muted);
  }

  .code-meta {
    display: flex;
    align-items: center;
    justify-content: space-between;
    font-size: var(--text-xs);
    color: var(--color-text-muted);
    margin-top: var(--space-1);
  }
</style>
