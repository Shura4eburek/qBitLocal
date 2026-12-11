<script lang="ts">
  import {
    Check,
    ChevronRight,
    Copy,
    LogIn,
    MessageSquare,
    Plus,
    Users,
  } from 'lucide-svelte';
  import { Badge, Button, Dialog, EmptyState, Input, toast } from '$lib/ui';
  import RoomView from './RoomView.svelte';
  import type { RoomDto } from '$lib/api';
  import { copyTextToClipboard } from '$lib/dialogs';
  import { formatAppError, getErrorCode, notifyError } from '$lib/errors';
  import { t } from '$lib/i18n';
  import { createRoom, joinRoom, rooms, roomsLoading } from '$lib/stores/rooms';

  const MIN_NAME_LEN = 1;
  const MAX_NAME_LEN = 64;
  const MIN_LIMIT = 2;
  const MAX_LIMIT = 50;
  const DEFAULT_LIMIT = 20;

  let selectedRoomId = $state<string | null>(null);

  // Create room dialog state
  let createOpen = $state(false);
  let createName = $state('');
  let createLimit = $state(String(DEFAULT_LIMIT));
  let createNameError = $state<string | null>(null);
  let createLimitError = $state<string | null>(null);
  let creating = $state(false);
  let createdRoom = $state<RoomDto | null>(null);
  let copiedCreatedId = $state(false);

  // Join room dialog state
  let joinOpen = $state(false);
  let joinIdText = $state('');
  let joinError = $state<string | null>(null);
  let joining = $state(false);

  const selectedRoom = $derived(
    selectedRoomId ? ($rooms.find((r) => r.id === selectedRoomId) ?? null) : null,
  );

  $effect(() => {
    if (selectedRoomId && !selectedRoom) {
      selectedRoomId = null;
    }
  });

  function openCreateDialog() {
    createName = '';
    createLimit = String(DEFAULT_LIMIT);
    createNameError = null;
    createLimitError = null;
    createdRoom = null;
    copiedCreatedId = false;
    createOpen = true;
  }

  function closeCreateDialog() {
    createOpen = false;
    createdRoom = null;
    copiedCreatedId = false;
  }

  async function handleCreateSubmit(event: SubmitEvent) {
    event.preventDefault();
    const trimmedName = createName.trim();
    const parsedLimit = Number(createLimit.trim());
    const validLimit =
      createLimit.trim().length > 0 &&
      Number.isInteger(parsedLimit) &&
      parsedLimit >= MIN_LIMIT &&
      parsedLimit <= MAX_LIMIT;

    createNameError =
      trimmedName.length < MIN_NAME_LEN || trimmedName.length > MAX_NAME_LEN
        ? t('rooms.createDialog.nameError')
        : null;
    createLimitError = validLimit ? null : t('rooms.createDialog.limitError');

    if (createNameError || createLimitError) {
      return;
    }

    creating = true;
    try {
      createdRoom = await createRoom(trimmedName, parsedLimit);
    } catch (err) {
      notifyError(err);
    } finally {
      creating = false;
    }
  }

  async function handleCopyCreatedId() {
    if (!createdRoom) return;
    try {
      await copyTextToClipboard(createdRoom.id_text);
      copiedCreatedId = true;
      toast.success(t('rooms.idCopied'));
    } catch (err) {
      notifyError(err);
    }
  }

  function handleOpenCreatedRoom() {
    if (!createdRoom) return;
    const id = createdRoom.id;
    closeCreateDialog();
    selectedRoomId = id;
  }

  function openJoinDialog() {
    joinIdText = '';
    joinError = null;
    joinOpen = true;
  }

  function closeJoinDialog() {
    joinOpen = false;
    joinError = null;
  }

  async function handleJoinSubmit(event: SubmitEvent) {
    event.preventDefault();
    const trimmed = joinIdText.trim();
    if (!trimmed) {
      joinError = t('rooms.joinDialog.idEmptyError');
      return;
    }

    joinError = null;
    joining = true;
    try {
      const joined = await joinRoom(trimmed);
      closeJoinDialog();
      toast.success(t('rooms.joinDialog.joinedToast', { name: joined.name }));
      selectedRoomId = joined.id;
    } catch (err) {
      const code = getErrorCode(err);
      if (code === 'RoomNotFound' || code === 'RoomFull') {
        joinError = formatAppError(err);
      } else {
        joinError = formatAppError(err);
        notifyError(err);
      }
    } finally {
      joining = false;
    }
  }

  async function handleCopyRoomId(room: RoomDto) {
    try {
      await copyTextToClipboard(room.id_text);
      toast.success(t('rooms.idCopied'));
    } catch (err) {
      notifyError(err);
    }
  }
</script>

<div class="rooms-page {selectedRoom ? 'is-detail' : ''}">
  {#if selectedRoom}
    <RoomView room={selectedRoom} onBack={() => (selectedRoomId = null)} />
  {:else}
    <header class="page-header">
      <div class="header-left">
        <h1 class="page-title">{t('rooms.title')}</h1>
        {#if $rooms.length > 0}
          <Badge variant="neutral" size="sm" class="tabular-nums">{$rooms.length}</Badge>
        {/if}
      </div>

      <div class="header-actions">
        <Button variant="secondary" onclick={openJoinDialog}>
          <LogIn size={15} />
          {t('rooms.join')}
        </Button>
        <Button variant="primary" onclick={openCreateDialog}>
          <Plus size={15} />
          {t('rooms.create')}
        </Button>
      </div>
    </header>

    <div class="content">
      {#if $roomsLoading && $rooms.length === 0}
        <div class="loading-wrap">
          <span>{t('common.loading')}</span>
        </div>
      {:else if $rooms.length === 0}
        <div class="empty-wrap">
          <EmptyState title={t('rooms.emptyTitle')} description={t('rooms.emptyDescription')}>
            {#snippet icon()}
              <MessageSquare size={22} />
            {/snippet}
            {#snippet action()}
              <Button variant="primary" onclick={openCreateDialog}>
                <Plus size={15} />
                {t('rooms.create')}
              </Button>
              <Button variant="secondary" onclick={openJoinDialog}>
                <LogIn size={15} />
                {t('rooms.join')}
              </Button>
            {/snippet}
          </EmptyState>
        </div>
      {:else}
        <ul class="room-list">
          {#each $rooms as room (room.id)}
            <li class="room-card">
              <button
                type="button"
                class="card-trigger"
                aria-label={`${room.name} — ${t('rooms.openRoom')}`}
                onclick={() => (selectedRoomId = room.id)}
              >
                <div
                  class="room-avatar {room.unread_count > 0 ? 'has-unread' : ''}"
                  aria-hidden="true"
                >
                  <MessageSquare size={16} />
                </div>

                <div class="room-body">
                  <div class="room-top">
                    <span class="room-name" title={room.name}>{room.name}</span>
                    <Badge
                      variant={room.online_count > 0 ? 'success' : 'neutral'}
                      size="sm"
                      dot={room.online_count > 0}
                      class="tabular-nums"
                    >
                      {t('rooms.onlineCount', { count: room.online_count })}
                    </Badge>
                    {#if room.unread_count > 0}
                      <Badge variant="accent" size="sm" class="tabular-nums">
                        {room.unread_count}
                      </Badge>
                    {/if}
                  </div>

                  <div class="room-meta">
                    <span class="room-id mono" title={room.id_text}>{room.id_text}</span>
                    <span class="meta-sep" aria-hidden="true">·</span>
                    <span class="room-limit tabular-nums">
                      <Users size={12} />
                      {t('rooms.limitBadge', { limit: room.member_limit })}
                    </span>
                  </div>
                </div>

                <span class="room-chevron" aria-hidden="true">
                  <ChevronRight size={16} />
                </span>
              </button>

              <div class="room-actions">
                <Button
                  variant="ghost"
                  size="sm"
                  iconOnly
                  title={t('rooms.copyId')}
                  aria-label={t('rooms.copyId')}
                  onclick={() => handleCopyRoomId(room)}
                >
                  <Copy size={14} />
                </Button>
              </div>
            </li>
          {/each}
        </ul>
      {/if}
    </div>
  {/if}

  <Dialog
    bind:open={createOpen}
    title={createdRoom ? t('rooms.createDialog.createdTitle') : t('rooms.createDialog.title')}
    description={createdRoom
      ? t('rooms.createDialog.createdDescription')
      : t('rooms.createDialog.description')}
    closeLabel={t('common.close')}
    size="sm"
    onclose={closeCreateDialog}
  >
    {#if createdRoom}
      <div class="created-body">
        <div class="created-summary">
          <span class="created-name">{createdRoom.name}</span>
          <Badge variant="neutral" size="sm" class="tabular-nums">
            {t('rooms.limitBadge', { limit: createdRoom.member_limit })}
          </Badge>
        </div>

        <Input
          label={t('rooms.createDialog.roomIdLabel')}
          value={createdRoom.id_text}
          readonly
          monospace
        >
          {#snippet trailing()}
            <Button
              variant="ghost"
              size="sm"
              iconOnly
              title={t('common.copy')}
              aria-label={t('common.copy')}
              onclick={handleCopyCreatedId}
            >
              {#if copiedCreatedId}
                <Check size={14} />
              {:else}
                <Copy size={14} />
              {/if}
            </Button>
          {/snippet}
        </Input>
      </div>
    {:else}
      <form id="create-room-form" class="dialog-form" onsubmit={handleCreateSubmit} novalidate>
        <Input
          bind:value={createName}
          label={t('rooms.createDialog.nameLabel')}
          placeholder={t('rooms.createDialog.namePlaceholder')}
          hint={t('rooms.createDialog.nameHint')}
          error={createNameError ?? undefined}
          maxlength={MAX_NAME_LEN}
          disabled={creating}
          oninput={() => {
            if (createNameError) createNameError = null;
          }}
        />

        <Input
          bind:value={createLimit}
          type="number"
          min={MIN_LIMIT}
          max={MAX_LIMIT}
          step={1}
          label={t('rooms.createDialog.limitLabel')}
          hint={t('rooms.createDialog.limitHint')}
          error={createLimitError ?? undefined}
          disabled={creating}
          oninput={() => {
            if (createLimitError) createLimitError = null;
          }}
        />
      </form>
    {/if}

    {#snippet footer()}
      {#if createdRoom}
        <Button variant="secondary" onclick={handleCopyCreatedId}>
          {#if copiedCreatedId}
            <Check size={14} />
            {t('common.copied')}
          {:else}
            <Copy size={14} />
            {t('common.copy')}
          {/if}
        </Button>
        <Button variant="primary" onclick={handleOpenCreatedRoom}>
          {t('rooms.createDialog.openCreated')}
        </Button>
      {:else}
        <Button variant="secondary" disabled={creating} onclick={closeCreateDialog}>
          {t('common.cancel')}
        </Button>
        <Button type="submit" form="create-room-form" variant="primary" loading={creating}>
          {t('rooms.createDialog.submit')}
        </Button>
      {/if}
    {/snippet}
  </Dialog>

  <Dialog
    bind:open={joinOpen}
    title={t('rooms.joinDialog.title')}
    description={t('rooms.joinDialog.description')}
    closeLabel={t('common.close')}
    size="sm"
    onclose={closeJoinDialog}
  >
    <form id="join-room-form" class="dialog-form" onsubmit={handleJoinSubmit} novalidate>
      <Input
        bind:value={joinIdText}
        label={t('rooms.joinDialog.idLabel')}
        placeholder={t('rooms.joinDialog.idPlaceholder')}
        hint={t('rooms.joinDialog.idHint')}
        error={joinError ?? undefined}
        monospace
        disabled={joining}
        oninput={() => {
          if (joinError) joinError = null;
        }}
      />
    </form>

    {#snippet footer()}
      <Button variant="secondary" disabled={joining} onclick={closeJoinDialog}>
        {t('common.cancel')}
      </Button>
      <Button type="submit" form="join-room-form" variant="primary" loading={joining}>
        {t('rooms.joinDialog.submit')}
      </Button>
    {/snippet}
  </Dialog>
</div>

<style>
  .rooms-page {
    position: relative;
    display: flex;
    flex-direction: column;
    min-height: 100%;
  }

  .rooms-page.is-detail {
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

  .header-left {
    display: flex;
    align-items: center;
    gap: var(--space-2-5);
  }

  .page-title {
    font-size: var(--text-lg);
    font-weight: var(--weight-semibold);
    letter-spacing: var(--tracking-tight);
    color: var(--color-text);
  }

  .header-actions {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    flex-wrap: wrap;
  }

  .content {
    flex: 1;
    display: flex;
    flex-direction: column;
    padding: var(--space-5) var(--space-6) var(--space-8);
  }

  .empty-wrap,
  .loading-wrap {
    flex: 1;
    display: flex;
    align-items: center;
    justify-content: center;
    color: var(--color-text-muted);
    font-size: var(--text-sm);
  }

  .room-list {
    display: flex;
    flex-direction: column;
    gap: var(--space-2-5);
  }

  .room-card {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    padding: var(--space-3) var(--space-4);
    background-color: var(--color-surface);
    border: var(--border-width) solid var(--color-border);
    border-radius: var(--radius-lg);
    box-shadow: var(--shadow-xs);
    transition:
      border-color var(--duration-fast) var(--ease-standard),
      background-color var(--duration-fast) var(--ease-standard),
      box-shadow var(--duration-fast) var(--ease-standard);
  }

  .room-card:hover {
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

  .room-avatar {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: var(--control-height-md);
    height: var(--control-height-md);
    border-radius: var(--radius-md);
    background-color: var(--color-surface-subtle);
    color: var(--color-text-muted);
    flex-shrink: 0;
  }

  .room-avatar.has-unread {
    background-color: var(--color-accent-subtle);
    color: var(--color-accent);
  }

  .room-body {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
  }

  .room-top {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    flex-wrap: wrap;
    min-width: 0;
  }

  .room-name {
    font-size: var(--text-md);
    font-weight: var(--weight-semibold);
    color: var(--color-text);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    max-width: 100%;
  }

  .room-meta {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    font-size: var(--text-xs);
    color: var(--color-text-muted);
    min-width: 0;
  }

  .room-id {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: var(--color-text-subtle);
  }

  .meta-sep {
    color: var(--color-text-subtle);
    flex-shrink: 0;
  }

  .room-limit {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1);
    white-space: nowrap;
    flex-shrink: 0;
  }

  .room-chevron {
    display: inline-flex;
    align-items: center;
    color: var(--color-text-subtle);
    flex-shrink: 0;
  }

  .room-actions {
    display: flex;
    align-items: center;
    gap: var(--space-1);
    flex-shrink: 0;
    padding-left: var(--space-2);
    border-left: var(--border-width) solid var(--color-border);
  }

  .dialog-form,
  .created-body {
    display: flex;
    flex-direction: column;
    gap: var(--space-4);
  }

  .created-summary {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-2);
    padding: var(--space-2-5) var(--space-3);
    border-radius: var(--radius-md);
    background-color: var(--color-surface-subtle);
    border: var(--border-width) solid var(--color-border);
  }

  .created-name {
    font-size: var(--text-sm);
    font-weight: var(--weight-semibold);
    color: var(--color-text);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
</style>
