<script lang="ts">
  import { tick } from 'svelte';
  import {
    ArrowDown,
    ArrowLeft,
    Check,
    Copy,
    Download,
    FilePlus2,
    FileText,
    Folder,
    FolderOpen,
    FolderPlus,
    LogIn,
    LogOut,
    MessageSquare,
    Pencil,
    UserMinus,
    Paperclip,
    Send,
    Settings2,
    Trash2,
    Users,
  } from 'lucide-svelte';
  import { Badge, Button, Dialog, EmptyState, toast } from '$lib/ui';
  import {
    api,
    isTauri,
    type FriendDto,
    type OnlinePeerDto,
    type RoomDto,
    type RoomEventDto,
    type RoomFileDto,
  } from '$lib/api';
  import {
    copyTextToClipboard,
    pickFileForShare,
    pickFolderForShare,
  } from '$lib/dialogs';
  import { notifyError } from '$lib/errors';
  import { formatBytes, formatRelativeTime } from '$lib/format';
  import { locale, t } from '$lib/i18n';
  import { shortenEndpointId } from '$lib/peers';
  import {
    closeRoom,
    downloadRoomFile,
    leaveRoom,
    loadOlderMessages,
    openRoom,
    removeRoomFile,
    roomFilesByRoom,
    roomMessagesByRoom,
    roomPaginationByRoom,
    roomPresenceByRoom,
    sendRoomMessage,
    shareRoomFile,
  } from '$lib/stores/rooms';
  import { openDownloadFolder, transfers, type TransferItem } from '$lib/stores/transfers';

  export interface RoomViewProps {
    room: RoomDto;
    onBack: () => void;
    /** Direct chat with this friend (specs/004): no room ID, no leave, delivery marks. */
    friend?: FriendDto | null;
    onRename?: () => void;
    onRemove?: () => void;
  }

  let { room, onBack, friend = null, onRename, onRemove }: RoomViewProps = $props();

  const isDm = $derived(friend !== null);
  const dmRemoved = $derived(friend?.removed_by_peer ?? false);

  const MAX_MESSAGE_LEN = 4000;

  type RoomTab = 'chat' | 'files';

  let activeTab = $state<RoomTab>('chat');
  let showOnlinePanel = $state(true);
  let myEndpointId = $state<string | null>(null);

  // Chat state
  let draft = $state('');
  let sending = $state(false);
  let feedEl = $state<HTMLDivElement | null>(null);
  let composerEl = $state<HTMLTextAreaElement | null>(null);
  let isNearBottom = $state(true);
  let hasUnreadBelow = $state(false);
  let didInitialScroll = $state(false);
  let lastKnownEventId = $state<string | null>(null);
  let lastKnownCount = $state(0);

  // Files state
  let sharingFile = $state(false);
  let downloadingHashes = $state<Set<string>>(new Set());
  let removeFileTarget = $state<RoomFileDto | null>(null);
  let removeFileDialogOpen = $state(false);
  let removingFile = $state(false);

  // Leave room dialog state
  let leaveDialogOpen = $state(false);
  let leaving = $state(false);

  const roomId = $derived(room.id);
  const allMessages = $derived($roomMessagesByRoom[roomId] ?? []);
  // A direct chat hides the technical Join of the two friends.
  const messages = $derived(isDm ? allMessages.filter((ev) => ev.body.type !== 'Join') : allMessages);
  const files = $derived($roomFilesByRoom[roomId] ?? []);
  const presence = $derived($roomPresenceByRoom[roomId] ?? []);
  const pagination = $derived(
    $roomPaginationByRoom[roomId] ?? {
      hasMore: true,
      loading: true,
      loadingOlder: false,
      initialized: false,
    },
  );

  const onlinePeers = $derived.by(() => {
    return [...presence].sort((a, b) => {
      const aMe = myEndpointId !== null && a.endpoint_id === myEndpointId;
      const bMe = myEndpointId !== null && b.endpoint_id === myEndpointId;
      if (aMe !== bMe) return aMe ? -1 : 1;
      const nameA = peerLabel(a).toLowerCase();
      const nameB = peerLabel(b).toLowerCase();
      const cmp = nameA.localeCompare(nameB);
      if (cmp !== 0) return cmp;
      return a.endpoint_id.localeCompare(b.endpoint_id);
    });
  });

  const downloadsById = $derived.by(() => {
    const map = new Map<string, TransferItem>();
    for (const item of $transfers) {
      if (item.kind === 'download') {
        map.set(item.id, item);
      }
    }
    return map;
  });

  const draftTrimmed = $derived(draft.trim());
  const draftTooLong = $derived(draft.length > MAX_MESSAGE_LEN);
  const canSend = $derived(draftTrimmed.length > 0 && !draftTooLong && !sending && !dmRemoved);

  function peerLabel(peer: Pick<OnlinePeerDto, 'endpoint_id' | 'nickname'>): string {
    const nick = peer.nickname?.trim();
    return nick || shortenEndpointId(peer.endpoint_id);
  }

  function eventAuthorLabel(ev: RoomEventDto): string {
    const nick = ev.author_nickname?.trim();
    if (nick) return nick;
    if (ev.body.type === 'Join' && ev.body.nickname.trim()) {
      return ev.body.nickname.trim();
    }
    return shortenEndpointId(ev.author);
  }

  function formatTimeHHMM(wallSec: number): string {
    const date = new Date(wallSec * 1000);
    const loc = $locale === 'ru' ? 'ru-RU' : 'en-US';
    return date.toLocaleTimeString(loc, { hour: '2-digit', minute: '2-digit' });
  }

  function formatFullDateTime(wallSec: number): string {
    const date = new Date(wallSec * 1000);
    const loc = $locale === 'ru' ? 'ru-RU' : 'en-US';
    return date.toLocaleString(loc, {
      year: 'numeric',
      month: 'short',
      day: 'numeric',
      hour: '2-digit',
      minute: '2-digit',
    });
  }

  function dayKey(wallSec: number): string {
    const d = new Date(wallSec * 1000);
    return `${d.getFullYear()}-${d.getMonth()}-${d.getDate()}`;
  }

  function formatDayDivider(wallSec: number): string {
    const d = new Date(wallSec * 1000);
    const now = new Date();
    const todayKey = `${now.getFullYear()}-${now.getMonth()}-${now.getDate()}`;
    const yesterday = new Date(now);
    yesterday.setDate(now.getDate() - 1);
    const yesterdayKey = `${yesterday.getFullYear()}-${yesterday.getMonth()}-${yesterday.getDate()}`;
    const currentKey = dayKey(wallSec);

    if (currentKey === todayKey) return t('rooms.view.chat.today');
    if (currentKey === yesterdayKey) return t('rooms.view.chat.yesterday');

    const loc = $locale === 'ru' ? 'ru-RU' : 'en-US';
    return d.toLocaleDateString(loc, {
      day: 'numeric',
      month: 'long',
      year: d.getFullYear() === now.getFullYear() ? undefined : 'numeric',
    });
  }

  function systemEventText(ev: RoomEventDto): string {
    const name = eventAuthorLabel(ev);
    switch (ev.body.type) {
      case 'Join':
        return t('rooms.view.system.join', { name: ev.body.nickname.trim() || name });
      case 'Leave':
        return t('rooms.view.system.leave', { name });
      case 'Meta':
        return t('rooms.view.system.meta', {
          name,
          roomName: ev.body.name,
          limit: ev.body.member_limit,
        });
      case 'FileShared':
        return t('rooms.view.system.fileShared', {
          name,
          fileName: ev.body.name,
          size: formatBytes(ev.body.size, $locale),
        });
      case 'FileRemoved':
        return t('rooms.view.system.fileRemoved', { name });
      default:
        return '';
    }
  }

  function scrollToBottom(behavior: ScrollBehavior = 'auto') {
    if (!feedEl) return;
    feedEl.scrollTo({ top: feedEl.scrollHeight, behavior });
    isNearBottom = true;
    hasUnreadBelow = false;
  }

  function resizeComposer() {
    if (!composerEl) return;
    composerEl.style.height = 'auto';
    const maxHeight = 140;
    composerEl.style.height = `${Math.min(composerEl.scrollHeight, maxHeight)}px`;
  }

  function setHashDownloading(rootHash: string, active: boolean) {
    const next = new Set(downloadingHashes);
    if (active) {
      next.add(rootHash);
    } else {
      next.delete(rootHash);
    }
    downloadingHashes = next;
  }

  async function handleLoadOlder() {
    if (!feedEl || pagination.loadingOlder || !pagination.hasMore) return;
    const prevHeight = feedEl.scrollHeight;
    const prevTop = feedEl.scrollTop;
    try {
      const added = await loadOlderMessages(roomId);
      if (added > 0) {
        await tick();
        if (feedEl) {
          const delta = feedEl.scrollHeight - prevHeight;
          feedEl.scrollTop = prevTop + delta;
        }
      }
    } catch (err) {
      notifyError(err);
    }
  }

  function handleFeedScroll() {
    if (!feedEl) return;
    const distanceFromBottom = feedEl.scrollHeight - feedEl.scrollTop - feedEl.clientHeight;
    isNearBottom = distanceFromBottom < 80;
    if (isNearBottom) {
      hasUnreadBelow = false;
    }

    if (feedEl.scrollTop <= 60 && pagination.hasMore && !pagination.loadingOlder && !pagination.loading) {
      void handleLoadOlder();
    }
  }

  async function handleSend() {
    if (!canSend) return;
    const text = draftTrimmed;
    sending = true;
    try {
      await sendRoomMessage(roomId, text);
      draft = '';
      await tick();
      resizeComposer();
      scrollToBottom('smooth');
      composerEl?.focus();
    } catch (err) {
      notifyError(err);
    } finally {
      sending = false;
    }
  }

  function handleComposerKeydown(event: KeyboardEvent) {
    if (event.key === 'Enter' && !event.shiftKey && !event.isComposing) {
      event.preventDefault();
      void handleSend();
    }
  }

  async function handleCopyId() {
    try {
      await copyTextToClipboard(room.id_text);
      toast.success(t('rooms.idCopied'));
    } catch (err) {
      notifyError(err);
    }
  }

  async function handleConfirmLeave() {
    leaving = true;
    try {
      const name = room.name;
      await leaveRoom(roomId);
      leaveDialogOpen = false;
      toast.info(t('rooms.view.leftToast', { name }));
      onBack();
    } catch (err) {
      notifyError(err);
    } finally {
      leaving = false;
    }
  }

  async function handleSharePath(kind: 'file' | 'folder') {
    if (sharingFile) return;
    sharingFile = true;
    try {
      const path = kind === 'file' ? await pickFileForShare() : await pickFolderForShare();
      if (!path) return;
      const ev = await shareRoomFile(roomId, path);
      const sharedName = ev.body.type === 'FileShared' ? ev.body.name : path;
      toast.success(t('rooms.view.files.sharedToast', { name: sharedName }));
    } catch (err) {
      notifyError(err);
    } finally {
      sharingFile = false;
    }
  }

  async function handleDownloadFile(file: RoomFileDto) {
    setHashDownloading(file.root_hash, true);
    try {
      await downloadRoomFile(roomId, file.root_hash);
      toast.success(t('rooms.view.files.downloadStartedToast', { name: file.name }));
    } catch (err) {
      notifyError(err);
    } finally {
      setHashDownloading(file.root_hash, false);
    }
  }

  async function handleOpenFileFolder(transfer: TransferItem) {
    try {
      await openDownloadFolder(transfer.id);
      if (!isTauri()) {
        toast.info(transfer.targetDir || t('transfers.folderOpened'));
      }
    } catch (err) {
      notifyError(err);
    }
  }

  function requestRemoveFile(file: RoomFileDto) {
    removeFileTarget = file;
    removeFileDialogOpen = true;
  }

  async function handleConfirmRemoveFile() {
    const target = removeFileTarget;
    if (!target) return;
    removingFile = true;
    try {
      await removeRoomFile(roomId, target.root_hash);
      removeFileDialogOpen = false;
      removeFileTarget = null;
      toast.info(t('rooms.view.files.removedToast', { name: target.name }));
    } catch (err) {
      notifyError(err);
    } finally {
      removingFile = false;
    }
  }

  function fileDownloadStatus(file: RoomFileDto): {
    kind: 'none' | 'downloading' | 'completed';
    pct: number | null;
    transfer: TransferItem | null;
  } {
    if (!file.download_id) {
      return { kind: 'none', pct: null, transfer: null };
    }
    const transfer = downloadsById.get(file.download_id) ?? null;
    if (transfer?.state === 'Completed') {
      return { kind: 'completed', pct: 100, transfer };
    }
    const pct =
      transfer && transfer.totalBytes > 0
        ? Math.min(100, Math.round((transfer.doneBytes / transfer.totalBytes) * 100))
        : null;
    return { kind: 'downloading', pct, transfer };
  }

  // Open room lifecycle
  $effect(() => {
    const id = roomId;
    didInitialScroll = false;
    lastKnownEventId = null;
    lastKnownCount = 0;
    isNearBottom = true;
    hasUnreadBelow = false;

    void api
      .identityGet()
      .then((identity) => {
        myEndpointId = identity.endpoint_id;
      })
      .catch(() => {});

    void openRoom(id).catch((err) => {
      notifyError(err);
    });

    return () => {
      closeRoom(id);
    };
  });

  // Auto-scroll on initial load and when new messages arrive at the bottom
  $effect(() => {
    const list = messages;
    const tab = activeTab;
    const el = feedEl;
    if (tab !== 'chat' || !el) return;

    const latest = list[list.length - 1] ?? null;

    if (!didInitialScroll && list.length > 0 && !pagination.loading) {
      didInitialScroll = true;
      lastKnownEventId = latest?.id ?? null;
      lastKnownCount = list.length;
      void tick().then(() => scrollToBottom('auto'));
      return;
    }

    if (latest && latest.id !== lastKnownEventId && list.length >= lastKnownCount) {
      lastKnownEventId = latest.id;
      lastKnownCount = list.length;
      if (isNearBottom || latest.mine) {
        void tick().then(() => scrollToBottom('smooth'));
      } else {
        hasUnreadBelow = true;
      }
    } else {
      lastKnownEventId = latest?.id ?? null;
      lastKnownCount = list.length;
    }
  });
</script>

<div class="room-view">
  <header class="room-header">
    <div class="header-left">
      <Button
        variant="ghost"
        size="sm"
        aria-label={t(isDm ? 'friends.dm.back' : 'rooms.view.back')}
        title={t(isDm ? 'friends.dm.back' : 'rooms.view.back')}
        onclick={onBack}
      >
        <ArrowLeft size={15} />
        {t('common.back')}
      </Button>

      <div class="header-divider" aria-hidden="true"></div>

      <div class="title-block">
        <div class="title-row">
          <h1 class="room-title" title={friend?.endpoint_id ?? room.name}>{room.name}</h1>
          {#if friend}
            <Badge variant={friend.online ? 'success' : 'neutral'} size="sm" dot={friend.online}>
              {friend.online ? t('friends.online') : t('friends.offline')}
            </Badge>
          {:else}
            <Badge
              variant={onlinePeers.length > 0 ? 'success' : 'neutral'}
              size="sm"
              dot={onlinePeers.length > 0}
              class="tabular-nums"
            >
              {t('rooms.memberLimitCount', {
                online: onlinePeers.length || room.online_count,
                limit: room.member_limit,
              })}
            </Badge>
          {/if}
        </div>
      </div>

      <div class="segmented" role="tablist" aria-label={room.name}>
        <button
          type="button"
          role="tab"
          aria-selected={activeTab === 'chat'}
          class="seg-btn {activeTab === 'chat' ? 'is-active' : ''}"
          onclick={() => {
            activeTab = 'chat';
            didInitialScroll = false;
          }}
        >
          <MessageSquare size={13} />
          <span>{t('rooms.view.tabChat')}</span>
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={activeTab === 'files'}
          class="seg-btn {activeTab === 'files' ? 'is-active' : ''}"
          onclick={() => (activeTab = 'files')}
        >
          <Folder size={13} />
          <span>{t('rooms.view.tabFiles')}</span>
          <span class="seg-count tabular-nums">{files.length}</span>
        </button>
      </div>
    </div>

    <div class="header-actions">
      {#if isDm}
      <Button variant="ghost" size="sm" onclick={() => onRename?.()}>
        <Pencil size={14} />
        {t('friends.rename.action')}
      </Button>
      <Button variant="danger" size="sm" onclick={() => onRemove?.()}>
        <UserMinus size={14} />
        {t('friends.remove.action')}
      </Button>
      {:else}
      <Button
        variant={showOnlinePanel ? 'secondary' : 'ghost'}
        size="sm"
        title={t('rooms.view.toggleOnline')}
        aria-pressed={showOnlinePanel}
        onclick={() => (showOnlinePanel = !showOnlinePanel)}
      >
        <Users size={14} />
        <span class="tabular-nums">{onlinePeers.length || room.online_count}</span>
      </Button>

      <Button variant="secondary" size="sm" onclick={handleCopyId}>
        <Copy size={14} />
        {t('rooms.copyId')}
      </Button>

      <Button
        variant="danger"
        size="sm"
        disabled={leaving}
        onclick={() => (leaveDialogOpen = true)}
      >
        <LogOut size={14} />
        {t('rooms.view.leave')}
      </Button>
      {/if}
    </div>
  </header>

  {#if dmRemoved}
    <div class="dm-banner" role="status">{t('friends.removedByPeerBanner')}</div>
  {/if}

  <div class="room-body">
    <section class="room-main" aria-label={activeTab === 'chat' ? t('rooms.view.tabChat') : t('rooms.view.tabFiles')}>
      {#if activeTab === 'chat'}
        <div class="chat-wrap">
          <div class="chat-feed" bind:this={feedEl} onscroll={handleFeedScroll}>
            {#if pagination.loading && messages.length === 0}
              <div class="feed-center">
                <span>{t('common.loading')}</span>
              </div>
            {:else if messages.length === 0}
              <div class="feed-center">
                <EmptyState
                  title={t('rooms.view.chat.emptyTitle')}
                  description={t('rooms.view.chat.emptyDescription')}
                >
                  {#snippet icon()}
                    <MessageSquare size={22} />
                  {/snippet}
                </EmptyState>
              </div>
            {:else}
              <div class="history-bar">
                {#if pagination.loadingOlder}
                  <span class="history-label">{t('rooms.view.chat.loadingOlder')}</span>
                {:else if pagination.hasMore}
                  <Button variant="ghost" size="sm" onclick={handleLoadOlder}>
                    {t('rooms.view.chat.loadOlder')}
                  </Button>
                {:else if pagination.initialized}
                  <span class="history-label">{t(isDm ? 'friends.dm.historyStart' : 'rooms.view.chat.historyStart')}</span>
                {/if}
              </div>

              <div class="messages-stack">
                {#each messages as ev, index (ev.id)}
                  {@const prev = index > 0 ? messages[index - 1] : null}
                  {@const showDay = !prev || dayKey(prev.wall_time) !== dayKey(ev.wall_time)}

                  {#if showDay}
                    <div class="day-divider">
                      <span class="day-pill">{formatDayDivider(ev.wall_time)}</span>
                    </div>
                  {/if}

                  {#if ev.body.type === 'Chat'}
                    <div class="msg-row {ev.mine ? 'is-mine' : 'is-theirs'}">
                      <article class="msg-bubble {ev.mine ? 'is-mine' : 'is-theirs'}">
                        <header class="msg-head">
                          <span class="msg-author">{eventAuthorLabel(ev)}</span>
                          <time
                            class="msg-time tabular-nums"
                            title={formatFullDateTime(ev.wall_time)}
                          >
                            {formatTimeHHMM(ev.wall_time)}
                          </time>
                        </header>
                        <p class="msg-text">{ev.body.text}</p>
                        {#if isDm && ev.mine && ev.delivered !== null}
                          <span class="msg-delivery {ev.delivered ? 'is-delivered' : ''}">
                            {#if ev.delivered}
                              <Check size={11} />
                              {t('friends.delivery.delivered')}
                            {:else}
                              {t('friends.delivery.pending')}
                            {/if}
                          </span>
                        {/if}
                      </article>
                    </div>
                  {:else if ev.body.type === 'FileShared'}
                    <div class="system-row">
                      <button
                        type="button"
                        class="system-chip is-interactive"
                        onclick={() => (activeTab = 'files')}
                      >
                        <Paperclip size={12} />
                        <span>{systemEventText(ev)}</span>
                        <time
                          class="system-time tabular-nums"
                          title={formatFullDateTime(ev.wall_time)}
                        >
                          {formatTimeHHMM(ev.wall_time)}
                        </time>
                      </button>
                    </div>
                  {:else}
                    <div class="system-row">
                      <span class="system-chip">
                        {#if ev.body.type === 'Join'}
                          <LogIn size={12} />
                        {:else if ev.body.type === 'Leave'}
                          <LogOut size={12} />
                        {:else if ev.body.type === 'Meta'}
                          <Settings2 size={12} />
                        {:else if ev.body.type === 'FileRemoved'}
                          <Trash2 size={12} />
                        {/if}
                        <span>{systemEventText(ev)}</span>
                        <time
                          class="system-time tabular-nums"
                          title={formatFullDateTime(ev.wall_time)}
                        >
                          {formatTimeHHMM(ev.wall_time)}
                        </time>
                      </span>
                    </div>
                  {/if}
                {/each}
              </div>
            {/if}
          </div>

          {#if hasUnreadBelow && !isNearBottom}
            <div class="jump-bottom">
              <Button variant="secondary" size="sm" onclick={() => scrollToBottom('smooth')}>
                <ArrowDown size={13} />
                {t('rooms.view.chat.scrollToBottom')}
              </Button>
            </div>
          {/if}

          <div class="chat-composer">
            <div class="composer-box {draftTooLong ? 'has-error' : ''}">
              <textarea
                bind:this={composerEl}
                bind:value={draft}
                rows={1}
                placeholder={t('rooms.view.chat.inputPlaceholder')}
                aria-label={t('rooms.view.chat.inputPlaceholder')}
                disabled={sending || dmRemoved}
                oninput={resizeComposer}
                onkeydown={handleComposerKeydown}
                class="composer-input"
              ></textarea>

              <Button
                variant="primary"
                size="sm"
                loading={sending}
                disabled={!canSend}
                aria-label={t('rooms.view.chat.send')}
                onclick={handleSend}
              >
                <Send size={14} />
                {t('rooms.view.chat.send')}
              </Button>
            </div>

            <div class="composer-meta">
              <span class="composer-hint">{t('rooms.view.chat.inputHint')}</span>
              {#if draft.length > 3200 || draftTooLong}
                <span class="char-counter tabular-nums {draftTooLong ? 'is-over' : ''}">
                  {#if draftTooLong}
                    {t('rooms.view.chat.tooLong')} ·
                  {/if}
                  {draft.length} / {MAX_MESSAGE_LEN}
                </span>
              {/if}
            </div>
          </div>
        </div>
      {:else}
        <div class="files-wrap">
          <div class="files-toolbar">
            <div class="files-toolbar-left">
              <h2 class="files-heading">{t('rooms.view.tabFiles')}</h2>
              <Badge variant="neutral" size="sm" class="tabular-nums">{files.length}</Badge>
            </div>

            <div class="files-toolbar-actions">
              <Button
                variant="secondary"
                size="sm"
                disabled={sharingFile}
                onclick={() => handleSharePath('folder')}
              >
                <FolderPlus size={14} />
                {t('rooms.view.files.shareFolder')}
              </Button>
              <Button
                variant="primary"
                size="sm"
                loading={sharingFile}
                onclick={() => handleSharePath('file')}
              >
                <FilePlus2 size={14} />
                {t('rooms.view.files.shareFile')}
              </Button>
            </div>
          </div>

          <div class="files-content">
            {#if files.length === 0}
              <div class="feed-center">
                <EmptyState
                  title={t('rooms.view.files.emptyTitle')}
                  description={t('rooms.view.files.emptyDescription')}
                >
                  {#snippet icon()}
                    <Folder size={22} />
                  {/snippet}
                  {#snippet action()}
                    <Button
                      variant="primary"
                      size="sm"
                      loading={sharingFile}
                      onclick={() => handleSharePath('file')}
                    >
                      <FilePlus2 size={14} />
                      {t('rooms.view.files.shareFile')}
                    </Button>
                    <Button
                      variant="secondary"
                      size="sm"
                      disabled={sharingFile}
                      onclick={() => handleSharePath('folder')}
                    >
                      <FolderPlus size={14} />
                      {t('rooms.view.files.shareFolder')}
                    </Button>
                  {/snippet}
                </EmptyState>
              </div>
            {:else}
              <ul class="file-list">
                {#each files as file (file.root_hash)}
                  {@const status = fileDownloadStatus(file)}
                  {@const busyDl = downloadingHashes.has(file.root_hash)}
                  <li class="file-card">
                    <div class="file-icon" aria-hidden="true">
                      {#if file.file_count > 1}
                        <Folder size={16} />
                      {:else}
                        <FileText size={16} />
                      {/if}
                    </div>

                    <div class="file-body">
                      <div class="file-top">
                        <span class="file-name" title={file.name}>{file.name}</span>
                        {#if file.file_count > 1}
                          <span class="file-count tabular-nums">
                            {t('transfers.filesCount', { count: file.file_count })}
                          </span>
                        {/if}
                      </div>

                      <div class="file-meta tabular-nums">
                        <span>{formatBytes(file.size, $locale)}</span>
                        <span class="meta-sep" aria-hidden="true">·</span>
                        <span>{file.author_nickname?.trim() || shortenEndpointId(file.author)}</span>
                        <span class="meta-sep" aria-hidden="true">·</span>
                        <time title={formatFullDateTime(file.wall_time)}>
                          {formatRelativeTime(file.wall_time * 1000, $locale)}
                        </time>
                      </div>
                    </div>

                    <div class="file-actions">
                      {#if status.kind === 'completed'}
                        <Badge variant="success" size="sm">
                          <Check size={12} />
                          {t('rooms.view.files.downloaded')}
                        </Badge>
                        {#if status.transfer}
                          <Button
                            variant="ghost"
                            size="sm"
                            iconOnly
                            title={t('common.openFolder')}
                            aria-label={t('common.openFolder')}
                            onclick={() => status.transfer && handleOpenFileFolder(status.transfer)}
                          >
                            <FolderOpen size={14} />
                          </Button>
                        {/if}
                      {:else if status.kind === 'downloading' && friend && !friend.online && !file.mine}
                        <Badge variant="neutral" size="sm">
                          <Download size={12} />
                          {t('friends.dm.friendOffline')}
                        </Badge>
                      {:else if status.kind === 'downloading'}
                        <Badge variant="accent" size="sm" class="tabular-nums">
                          <Download size={12} />
                          {#if status.pct !== null && status.pct > 0}
                            {t('rooms.view.files.downloadingPct', { pct: status.pct })}
                          {:else}
                            {t('rooms.view.files.downloading')}
                          {/if}
                        </Badge>
                      {:else}
                        <Button
                          variant="secondary"
                          size="sm"
                          loading={busyDl}
                          onclick={() => handleDownloadFile(file)}
                        >
                          <Download size={14} />
                          {t('rooms.view.files.download')}
                        </Button>
                      {/if}

                      {#if file.mine}
                        <Button
                          variant="ghost"
                          size="sm"
                          iconOnly
                          title={t('common.delete')}
                          aria-label={t('common.delete')}
                          onclick={() => requestRemoveFile(file)}
                        >
                          <Trash2 size={14} />
                        </Button>
                      {/if}
                    </div>
                  </li>
                {/each}
              </ul>
            {/if}
          </div>
        </div>
      {/if}
    </section>

    {#if showOnlinePanel && !isDm}
      <aside class="online-panel" aria-label={t('rooms.view.onlineTitle')}>
        <div class="online-head">
          <h2 class="online-title">{t('rooms.view.onlineTitle')}</h2>
          <span class="online-count tabular-nums">
            {onlinePeers.length} / {room.member_limit}
          </span>
        </div>

        {#if onlinePeers.length === 0}
          <p class="online-empty">{t('rooms.view.onlineEmpty')}</p>
        {:else}
          <ul class="online-list">
            {#each onlinePeers as peer (peer.endpoint_id)}
              {@const isMe = myEndpointId !== null && peer.endpoint_id === myEndpointId}
              <li class="online-item" title={peer.endpoint_id}>
                <span class="online-dot" aria-hidden="true"></span>
                <div class="online-info">
                  <div class="online-name-row">
                    <span class="online-name">{peerLabel(peer)}</span>
                    {#if isMe}
                      <Badge variant="accent" size="sm">{t('rooms.view.youBadge')}</Badge>
                    {/if}
                  </div>
                  <span class="online-id mono">{shortenEndpointId(peer.endpoint_id)}</span>
                </div>
              </li>
            {/each}
          </ul>
        {/if}
      </aside>
    {/if}
  </div>

  <Dialog
    bind:open={leaveDialogOpen}
    title={t('rooms.view.confirmLeave.title')}
    description={t('rooms.view.confirmLeave.description', { name: room.name })}
    closeLabel={t('common.close')}
    size="sm"
  >
    {#snippet footer()}
      <Button variant="secondary" disabled={leaving} onclick={() => (leaveDialogOpen = false)}>
        {t('common.cancel')}
      </Button>
      <Button variant="danger" loading={leaving} onclick={handleConfirmLeave}>
        {t('rooms.view.confirmLeave.confirm')}
      </Button>
    {/snippet}
  </Dialog>

  <Dialog
    bind:open={removeFileDialogOpen}
    title={t('rooms.view.files.confirmRemove.title')}
    description={removeFileTarget
      ? t('rooms.view.files.confirmRemove.description', { name: removeFileTarget.name })
      : undefined}
    closeLabel={t('common.close')}
    size="sm"
  >
    {#snippet footer()}
      <Button
        variant="secondary"
        disabled={removingFile}
        onclick={() => (removeFileDialogOpen = false)}
      >
        {t('common.cancel')}
      </Button>
      <Button variant="danger" loading={removingFile} onclick={handleConfirmRemoveFile}>
        {t('rooms.view.files.confirmRemove.confirm')}
      </Button>
    {/snippet}
  </Dialog>
</div>

<style>
  .room-view {
    display: flex;
    flex-direction: column;
    height: 100%;
    min-height: 0;
    overflow: hidden;
  }

  .room-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-3);
    flex-wrap: wrap;
    padding: var(--space-3) var(--space-6);
    background-color: var(--color-surface);
    border-bottom: var(--border-width) solid var(--color-border);
    flex-shrink: 0;
  }

  .header-left {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    min-width: 0;
    flex: 1;
    flex-wrap: wrap;
  }

  .header-divider {
    width: var(--border-width);
    height: var(--space-5);
    background-color: var(--color-border);
    flex-shrink: 0;
  }

  .title-block {
    min-width: 0;
  }

  .title-row {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    min-width: 0;
  }

  .room-title {
    font-size: var(--text-lg);
    font-weight: var(--weight-semibold);
    letter-spacing: var(--tracking-tight);
    color: var(--color-text);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    max-width: calc(var(--space-16) * 4.5);
  }

  .segmented {
    display: inline-flex;
    align-items: center;
    padding: var(--space-0-5);
    gap: var(--space-0-5);
    background-color: var(--color-surface-subtle);
    border: var(--border-width) solid var(--color-border);
    border-radius: var(--radius-md);
  }

  .seg-btn {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1-5);
    height: var(--space-6);
    padding: var(--space-0) var(--space-2-5);
    border-radius: var(--radius-sm);
    font-size: var(--text-xs);
    font-weight: var(--weight-medium);
    color: var(--color-text-muted);
    transition:
      background-color var(--duration-fast) var(--ease-standard),
      color var(--duration-fast) var(--ease-standard),
      box-shadow var(--duration-fast) var(--ease-standard);
  }

  .seg-btn:hover {
    color: var(--color-text);
  }

  .seg-btn.is-active {
    background-color: var(--color-surface);
    color: var(--color-text);
    box-shadow: var(--shadow-xs);
  }

  .seg-count {
    font-size: var(--text-xs);
    color: var(--color-text-subtle);
  }

  .seg-btn.is-active .seg-count {
    color: var(--color-text-muted);
  }

  .header-actions {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    flex-shrink: 0;
  }

  .room-body {
    flex: 1;
    min-height: 0;
    display: flex;
    overflow: hidden;
  }

  .room-main {
    flex: 1;
    min-width: 0;
    min-height: 0;
    display: flex;
    flex-direction: column;
    overflow: hidden;
  }

  /* --- Chat --- */
  .chat-wrap {
    position: relative;
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
  }

  .chat-feed {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    padding: var(--space-4) var(--space-6);
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
  }

  .feed-center {
    flex: 1;
    display: flex;
    align-items: center;
    justify-content: center;
    color: var(--color-text-muted);
    font-size: var(--text-sm);
  }

  .history-bar {
    display: flex;
    align-items: center;
    justify-content: center;
    padding: var(--space-1) var(--space-0);
  }

  .history-label {
    font-size: var(--text-xs);
    color: var(--color-text-subtle);
  }

  .messages-stack {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
  }

  .day-divider {
    display: flex;
    align-items: center;
    justify-content: center;
    margin: var(--space-2) var(--space-0);
  }

  .day-pill {
    padding: var(--space-0-5) var(--space-2-5);
    border-radius: var(--radius-full);
    background-color: var(--color-surface-subtle);
    border: var(--border-width) solid var(--color-border);
    font-size: var(--text-xs);
    font-weight: var(--weight-medium);
    color: var(--color-text-muted);
  }

  .msg-row {
    display: flex;
    width: 100%;
  }

  .msg-row.is-mine {
    justify-content: flex-end;
  }

  .msg-row.is-theirs {
    justify-content: flex-start;
  }

  .msg-bubble {
    max-width: min(76%, calc(var(--space-16) * 9.5));
    padding: var(--space-2-5) var(--space-3);
    border-radius: var(--radius-lg);
    border: var(--border-width) solid var(--color-border);
    box-shadow: var(--shadow-xs);
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
  }

  .msg-bubble.is-theirs {
    background-color: var(--color-surface);
    border-top-left-radius: var(--radius-sm);
  }

  .msg-bubble.is-mine {
    background-color: var(--color-accent-subtle);
    border-color: var(--color-border-strong);
    border-top-right-radius: var(--radius-sm);
  }

  .msg-head {
    display: flex;
    align-items: baseline;
    justify-content: space-between;
    gap: var(--space-3);
  }

  .msg-author {
    font-size: var(--text-xs);
    font-weight: var(--weight-semibold);
    color: var(--color-accent);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .msg-bubble.is-mine .msg-author {
    color: var(--color-text);
  }

  .msg-delivery {
    display: inline-flex;
    align-items: center;
    gap: 2px;
    align-self: flex-end;
    margin-top: var(--space-1);
    font-size: var(--text-xs);
    color: var(--color-text-subtle);
  }

  .msg-delivery.is-delivered {
    color: var(--color-success);
  }

  .dm-banner {
    padding: var(--space-2) var(--space-6);
    font-size: var(--text-sm);
    color: var(--color-danger);
    background-color: var(--color-surface-subtle);
    border-bottom: var(--border-width) solid var(--color-border);
  }

  .msg-time {
    font-size: var(--text-xs);
    color: var(--color-text-subtle);
    flex-shrink: 0;
  }

  .msg-text {
    font-size: var(--text-sm);
    line-height: var(--leading-normal);
    color: var(--color-text);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }

  .system-row {
    display: flex;
    align-items: center;
    justify-content: center;
    padding: var(--space-0-5) var(--space-0);
  }

  .system-chip {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1-5);
    padding: var(--space-1) var(--space-2-5);
    border-radius: var(--radius-full);
    background-color: var(--color-surface-subtle);
    border: var(--border-width) solid var(--color-border);
    font-size: var(--text-xs);
    color: var(--color-text-muted);
    max-width: 90%;
  }

  .system-chip.is-interactive {
    transition:
      background-color var(--duration-fast) var(--ease-standard),
      border-color var(--duration-fast) var(--ease-standard),
      color var(--duration-fast) var(--ease-standard);
  }

  .system-chip.is-interactive:hover {
    background-color: var(--color-surface-hover);
    border-color: var(--color-border-strong);
    color: var(--color-text);
  }

  .system-time {
    color: var(--color-text-subtle);
    margin-left: var(--space-1);
  }

  .jump-bottom {
    position: absolute;
    right: var(--space-6);
    bottom: calc(var(--space-16) + var(--space-6));
    z-index: var(--z-sticky);
  }

  .chat-composer {
    flex-shrink: 0;
    padding: var(--space-3) var(--space-6) var(--space-4);
    background-color: var(--color-surface);
    border-top: var(--border-width) solid var(--color-border);
    display: flex;
    flex-direction: column;
    gap: var(--space-1-5);
  }

  .composer-box {
    display: flex;
    align-items: flex-end;
    gap: var(--space-2);
    padding: var(--space-2) var(--space-2-5);
    background-color: var(--color-bg);
    border: var(--border-width) solid var(--color-border-strong);
    border-radius: var(--radius-lg);
    transition:
      border-color var(--duration-fast) var(--ease-standard),
      box-shadow var(--duration-fast) var(--ease-standard);
  }

  .composer-box:focus-within {
    border-color: var(--color-accent);
    box-shadow: 0 0 0 var(--focus-ring-width) var(--color-focus-ring);
  }

  .composer-box.has-error {
    border-color: var(--color-danger);
  }

  .composer-box.has-error:focus-within {
    box-shadow: 0 0 0 var(--focus-ring-width) var(--color-danger-subtle);
  }

  .composer-input {
    flex: 1;
    min-width: 0;
    min-height: var(--space-6);
    max-height: calc(var(--space-16) * 2.2);
    resize: none;
    border: none;
    background: transparent;
    color: var(--color-text);
    font-size: var(--text-sm);
    line-height: var(--leading-normal);
    padding: var(--space-0-5) var(--space-1);
    overflow-y: auto;
  }

  .composer-input:focus-visible {
    outline: none;
    box-shadow: none;
  }

  .composer-input::placeholder {
    color: var(--color-text-subtle);
  }

  .composer-meta {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-2);
    padding: var(--space-0) var(--space-1);
  }

  .composer-hint {
    font-size: var(--text-xs);
    color: var(--color-text-subtle);
  }

  .char-counter {
    font-size: var(--text-xs);
    color: var(--color-text-muted);
  }

  .char-counter.is-over {
    color: var(--color-danger);
    font-weight: var(--weight-medium);
  }

  /* --- Files --- */
  .files-wrap {
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
    overflow: hidden;
  }

  .files-toolbar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-3);
    flex-wrap: wrap;
    padding: var(--space-3) var(--space-6);
    background-color: var(--color-surface);
    border-bottom: var(--border-width) solid var(--color-border);
    flex-shrink: 0;
  }

  .files-toolbar-left {
    display: flex;
    align-items: center;
    gap: var(--space-2);
  }

  .files-heading {
    font-size: var(--text-md);
    font-weight: var(--weight-semibold);
    color: var(--color-text);
  }

  .files-toolbar-actions {
    display: flex;
    align-items: center;
    gap: var(--space-2);
  }

  .files-content {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    padding: var(--space-4) var(--space-6) var(--space-8);
    display: flex;
    flex-direction: column;
  }

  .file-list {
    display: flex;
    flex-direction: column;
    gap: var(--space-2-5);
  }

  .file-card {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    padding: var(--space-3) var(--space-4);
    background-color: var(--color-surface);
    border: var(--border-width) solid var(--color-border);
    border-radius: var(--radius-lg);
    box-shadow: var(--shadow-xs);
  }

  .file-icon {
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

  .file-body {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
  }

  .file-top {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    min-width: 0;
  }

  .file-name {
    font-size: var(--text-sm);
    font-weight: var(--weight-semibold);
    color: var(--color-text);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .file-count {
    font-size: var(--text-xs);
    color: var(--color-text-muted);
    flex-shrink: 0;
  }

  .file-meta {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    flex-wrap: wrap;
    font-size: var(--text-xs);
    color: var(--color-text-muted);
  }

  .meta-sep {
    color: var(--color-text-subtle);
  }

  .file-actions {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    flex-shrink: 0;
  }

  /* --- Online Side Panel --- */
  .online-panel {
    width: calc(var(--space-16) * 3.5);
    flex-shrink: 0;
    display: flex;
    flex-direction: column;
    background-color: var(--color-surface);
    border-left: var(--border-width) solid var(--color-border);
    overflow: hidden;
  }

  .online-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-2);
    padding: var(--space-3) var(--space-4);
    border-bottom: var(--border-width) solid var(--color-border);
    flex-shrink: 0;
  }

  .online-title {
    font-size: var(--text-xs);
    font-weight: var(--weight-semibold);
    text-transform: uppercase;
    letter-spacing: var(--tracking-wide);
    color: var(--color-text-muted);
  }

  .online-count {
    font-size: var(--text-xs);
    font-weight: var(--weight-medium);
    color: var(--color-text-subtle);
  }

  .online-empty {
    padding: var(--space-4);
    font-size: var(--text-xs);
    color: var(--color-text-subtle);
  }

  .online-list {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    padding: var(--space-2);
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
  }

  .online-item {
    display: flex;
    align-items: center;
    gap: var(--space-2-5);
    padding: var(--space-2) var(--space-2-5);
    border-radius: var(--radius-md);
  }

  .online-item:hover {
    background-color: var(--color-surface-subtle);
  }

  .online-dot {
    width: var(--space-2);
    height: var(--space-2);
    border-radius: var(--radius-full);
    background-color: var(--color-success);
    flex-shrink: 0;
  }

  .online-info {
    min-width: 0;
    flex: 1;
    display: flex;
    flex-direction: column;
    gap: var(--space-0-5);
  }

  .online-name-row {
    display: flex;
    align-items: center;
    gap: var(--space-1-5);
    min-width: 0;
  }

  .online-name {
    font-size: var(--text-sm);
    font-weight: var(--weight-medium);
    color: var(--color-text);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .online-id {
    font-size: var(--text-xs);
    color: var(--color-text-subtle);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
</style>
