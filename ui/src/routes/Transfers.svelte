<script lang="ts">
  import { onMount } from 'svelte';
  import { getCurrentWebview } from '@tauri-apps/api/webview';
  import {
    AlertCircle,
    ArrowDown,
    ArrowUp,
    Clock,
    Copy,
    Download,
    FileKey2,
    FolderOpen,
    HardDrive,
    Pause,
    Play,
    Trash2,
    UploadCloud,
    Users,
  } from 'lucide-svelte';
  import { Badge, Button, Dialog, EmptyState, Progress, toast } from '$lib/ui';
  import ShareDetail from './ShareDetail.svelte';
  import { api, isTauri, type ConnType } from '$lib/api';
  import { copyTextToClipboard } from '$lib/dialogs';
  import { notifyError } from '$lib/errors';
  import { formatBytes, formatEta, formatSpeed } from '$lib/format';
  import { locale, t } from '$lib/i18n';
  import { saveShareInvite } from '$lib/inviteFile';
  import {
    openDownloadFolder,
    pauseTransfer,
    removeTransfer,
    resumeTransfer,
    transfers,
    type TransferItem,
  } from '$lib/stores/transfers';

  export interface TransfersProps {
    onOpenShare: (initialPath?: string) => void;
    onOpenInvite: (initialText?: string) => void;
  }

  let { onOpenShare, onOpenInvite }: TransfersProps = $props();

  type FilterMode = 'all' | 'share' | 'download';

  let filter = $state<FilterMode>('all');
  let selectedKey = $state<string | null>(null);
  let dragging = $state(false);
  let busyKeys = $state<Set<string>>(new Set());

  // Confirmation dialog state
  let confirmTarget = $state<TransferItem | null>(null);
  let confirmOpen = $state(false);
  let deleteFilesChecked = $state(false);
  let confirming = $state(false);

  const selectedTransfer = $derived(
    selectedKey ? ($transfers.find((item) => item.key === selectedKey) ?? null) : null,
  );

  $effect(() => {
    if (selectedKey && !selectedTransfer) {
      selectedKey = null;
    }
  });

  const shareCount = $derived($transfers.filter((item) => item.kind === 'share').length);
  const downloadCount = $derived($transfers.filter((item) => item.kind === 'download').length);

  const filteredTransfers = $derived.by(() => {
    if (filter === 'all') return $transfers;
    return $transfers.filter((item) => item.kind === filter);
  });

  function setKeyBusy(key: string, busy: boolean) {
    const next = new Set(busyKeys);
    if (busy) {
      next.add(key);
    } else {
      next.delete(key);
    }
    busyKeys = next;
  }

  function progressPercent(item: TransferItem): number {
    if (item.kind === 'share') {
      if (item.state === 'Preparing') {
        if (item.totalBytes <= 0) return 0;
        return Math.min(100, (item.doneBytes / item.totalBytes) * 100);
      }
      return 100;
    }
    if (item.state === 'Completed') return 100;
    if (item.totalBytes <= 0) return 0;
    return Math.min(100, (item.doneBytes / item.totalBytes) * 100);
  }

  function isIndeterminate(item: TransferItem): boolean {
    if (item.state === 'Connecting' || item.state === 'Verifying' || item.state === 'Exporting') {
      return true;
    }
    if (item.state === 'Preparing' && item.doneBytes <= 0) {
      return true;
    }
    return false;
  }

  function progressTone(item: TransferItem): 'accent' | 'success' | 'warning' | 'danger' {
    if (item.state === 'Error') return 'danger';
    if (item.state === 'Completed' || item.state === 'Active') return 'success';
    if (
      item.state === 'Paused' ||
      item.state === 'WaitingForPeers' ||
      item.state === 'Queued'
    ) {
      return 'warning';
    }
    return 'accent';
  }

  function stateBadgeLabel(item: TransferItem): string {
    if (
      item.kind === 'download' &&
      item.state === 'Queued' &&
      item.queuePos != null &&
      item.queuePos > 0
    ) {
      return t('transfers.queuedPosition', { pos: item.queuePos });
    }
    return t(`transfers.states.${item.state}`);
  }

  function stateBadgeVariant(
    state: TransferItem['state'],
  ): 'neutral' | 'success' | 'warning' | 'accent' | 'danger' {
    switch (state) {
      case 'Active':
      case 'Completed':
        return 'success';
      case 'Downloading':
      case 'Preparing':
      case 'Connecting':
      case 'Verifying':
      case 'Exporting':
        return 'accent';
      case 'WaitingForPeers':
      case 'Queued':
        return 'warning';
      case 'Error':
        return 'danger';
      case 'Paused':
      case 'Stopped':
      default:
        return 'neutral';
    }
  }

  function connBadgeVariant(conn: ConnType): 'success' | 'warning' | 'accent' | 'neutral' {
    switch (conn) {
      case 'Direct':
        return 'success';
      case 'Relay':
        return 'warning';
      case 'Mixed':
        return 'accent';
      default:
        return 'neutral';
    }
  }

  function connBadgeLabel(conn: ConnType): string {
    switch (conn) {
      case 'Direct':
        return t('network.direct');
      case 'Relay':
        return t('network.relay');
      case 'Mixed':
        return t('network.mixed');
      default:
        return '';
    }
  }

  function showConnBadge(item: TransferItem): boolean {
    if (item.connType === 'None') return false;
    if (item.state === 'Paused' || item.state === 'Stopped' || item.state === 'Error') return false;
    return true;
  }

  function canPause(item: TransferItem): boolean {
    if (item.kind === 'share') return item.state === 'Active';
    return (
      item.state === 'Queued' ||
      item.state === 'Connecting' ||
      item.state === 'Downloading' ||
      item.state === 'WaitingForPeers'
    );
  }

  function canResume(item: TransferItem): boolean {
    if (item.kind === 'share') return item.state === 'Paused';
    return item.state === 'Paused' || item.state === 'Error';
  }

  function canCopyInvite(item: TransferItem): boolean {
    return item.kind === 'share' && (item.state === 'Active' || item.state === 'Paused');
  }

  async function handlePause(item: TransferItem) {
    setKeyBusy(item.key, true);
    try {
      await pauseTransfer(item.kind, item.id);
    } catch (err) {
      notifyError(err);
    } finally {
      setKeyBusy(item.key, false);
    }
  }

  async function handleResume(item: TransferItem) {
    setKeyBusy(item.key, true);
    try {
      await resumeTransfer(item.kind, item.id);
    } catch (err) {
      notifyError(err);
    } finally {
      setKeyBusy(item.key, false);
    }
  }

  async function handleCopyInvite(item: TransferItem) {
    setKeyBusy(item.key, true);
    try {
      const { text } = await api.shareInvite({ id: item.id });
      await copyTextToClipboard(text);
      toast.success(t('transfers.inviteCopied'));
    } catch (err) {
      notifyError(err);
    } finally {
      setKeyBusy(item.key, false);
    }
  }

  async function handleSaveInvite(item: TransferItem) {
    setKeyBusy(item.key, true);
    try {
      if (await saveShareInvite(item.id, item.name)) {
        toast.success(t('shareDialog.savedToast'));
      }
    } catch (err) {
      notifyError(err);
    } finally {
      setKeyBusy(item.key, false);
    }
  }

  async function handleOpenFolder(item: TransferItem) {
    try {
      await openDownloadFolder(item.id);
      if (!isTauri()) {
        toast.info(item.targetDir || t('transfers.folderOpened'));
      }
    } catch (err) {
      notifyError(err);
    }
  }

  function requestDelete(item: TransferItem) {
    confirmTarget = item;
    deleteFilesChecked = false;
    confirmOpen = true;
  }

  async function handleConfirmDelete() {
    const target = confirmTarget;
    if (!target) return;
    confirming = true;
    try {
      await removeTransfer(target.kind, target.id, deleteFilesChecked);
      confirmOpen = false;
      confirmTarget = null;
    } catch (err) {
      notifyError(err);
    } finally {
      confirming = false;
    }
  }

  function handleDroppedPaths(paths: string[]) {
    const first = paths[0];
    if (!first) return;
    if (first.toLowerCase().endsWith('.qbl')) {
      // The drop gives a path: the dialog needs the contents.
      api
        .inviteReadFile({ path: first })
        .then(({ text }) => onOpenInvite(text))
        .catch(notifyError);
    } else {
      onOpenShare(first);
    }
  }

  onMount(() => {
    let unlistenNative: (() => void) | null = null;
    let dragDepth = 0;

    if (isTauri()) {
      void getCurrentWebview()
        .onDragDropEvent((event) => {
          if (event.payload.type === 'enter' || event.payload.type === 'over') {
            dragging = true;
          } else if (event.payload.type === 'leave') {
            dragging = false;
          } else if (event.payload.type === 'drop') {
            dragging = false;
            handleDroppedPaths(event.payload.paths);
          }
        })
        .then((fn) => {
          unlistenNative = fn;
        })
        .catch(() => {});
    }

    const onDragEnter = (e: DragEvent) => {
      if (!e.dataTransfer?.types.includes('Files')) return;
      e.preventDefault();
      dragDepth += 1;
      dragging = true;
    };

    const onDragOver = (e: DragEvent) => {
      if (!e.dataTransfer?.types.includes('Files')) return;
      e.preventDefault();
    };

    const onDragLeave = (e: DragEvent) => {
      if (!e.dataTransfer?.types.includes('Files')) return;
      e.preventDefault();
      dragDepth = Math.max(0, dragDepth - 1);
      if (dragDepth === 0) {
        dragging = false;
      }
    };

    const onDrop = async (e: DragEvent) => {
      if (!e.dataTransfer?.files?.length) return;
      e.preventDefault();
      dragDepth = 0;
      dragging = false;

      const file = e.dataTransfer.files[0];
      if (!file) return;

      if (file.name.toLowerCase().endsWith('.qbl')) {
        try {
          const text = (await file.text()).trim();
          onOpenInvite(text);
        } catch (err) {
          notifyError(err);
        }
      } else {
        onOpenShare(file.name);
      }
    };

    window.addEventListener('dragenter', onDragEnter);
    window.addEventListener('dragover', onDragOver);
    window.addEventListener('dragleave', onDragLeave);
    window.addEventListener('drop', onDrop);

    return () => {
      unlistenNative?.();
      window.removeEventListener('dragenter', onDragEnter);
      window.removeEventListener('dragover', onDragOver);
      window.removeEventListener('dragleave', onDragLeave);
      window.removeEventListener('drop', onDrop);
    };
  });
</script>

<div class="transfers-page">
  {#if selectedTransfer}
    <ShareDetail transfer={selectedTransfer} onClose={() => (selectedKey = null)} />
  {:else}
    <header class="page-header">
    <div class="header-left">
      <h1 class="page-title">{t('transfers.title')}</h1>

      <div class="segmented" role="tablist" aria-label={t('transfers.title')}>
        <button
          type="button"
          role="tab"
          aria-selected={filter === 'all'}
          class="seg-btn {filter === 'all' ? 'is-active' : ''}"
          onclick={() => (filter = 'all')}
        >
          <span>{t('transfers.filterAll')}</span>
          <span class="seg-count tabular-nums">{$transfers.length}</span>
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={filter === 'share'}
          class="seg-btn {filter === 'share' ? 'is-active' : ''}"
          onclick={() => (filter = 'share')}
        >
          <span>{t('transfers.filterShares')}</span>
          <span class="seg-count tabular-nums">{shareCount}</span>
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={filter === 'download'}
          class="seg-btn {filter === 'download' ? 'is-active' : ''}"
          onclick={() => (filter = 'download')}
        >
          <span>{t('transfers.filterDownloads')}</span>
          <span class="seg-count tabular-nums">{downloadCount}</span>
        </button>
      </div>
    </div>

    <div class="header-actions">
      <Button variant="secondary" onclick={() => onOpenInvite()}>
        <FileKey2 size={15} />
        {t('transfers.openInvite')}
      </Button>
      <Button variant="primary" onclick={() => onOpenShare()}>
        <UploadCloud size={15} />
        {t('transfers.share')}
      </Button>
    </div>
  </header>

  <div class="content">
    {#if $transfers.length === 0}
      <div class="empty-wrap">
        <EmptyState
          title={t('transfers.emptyTitle')}
          description={t('transfers.emptyDescription')}
        >
          {#snippet icon()}
            <HardDrive size={22} />
          {/snippet}
          {#snippet action()}
            <Button variant="primary" onclick={() => onOpenShare()}>
              <UploadCloud size={15} />
              {t('transfers.share')}
            </Button>
            <Button variant="secondary" onclick={() => onOpenInvite()}>
              <FileKey2 size={15} />
              {t('transfers.openInvite')}
            </Button>
          {/snippet}
        </EmptyState>
      </div>
    {:else if filteredTransfers.length === 0}
      <div class="empty-wrap">
        <EmptyState
          title={t('transfers.filteredEmptyTitle')}
          description={t('transfers.filteredEmptyDescription')}
        >
          {#snippet icon()}
            <HardDrive size={22} />
          {/snippet}
        </EmptyState>
      </div>
    {:else}
      <ul class="transfer-list">
        {#each filteredTransfers as item (item.key)}
          {@const pct = progressPercent(item)}
          {@const busy = busyKeys.has(item.key)}
          <li class="transfer-card">
            <button
              type="button"
              class="card-trigger"
              aria-label={`${item.name} — ${t('transfers.openDetails')}`}
              onclick={() => (selectedKey = item.key)}
            >
              <div
                class="kind-pill kind-{item.kind} state-{item.state.toLowerCase()}"
                title={item.kind === 'share'
                  ? t('transfers.kindShare')
                  : t('transfers.kindDownload')}
                aria-hidden="true"
              >
                {#if item.kind === 'share'}
                  <ArrowUp size={15} />
                {:else}
                  <ArrowDown size={15} />
                {/if}
              </div>

              <div class="item-body">
                <div class="item-top">
                  <div class="item-title-group">
                    <span class="item-name" title={item.name}>{item.name}</span>
                    {#if item.fileCount && item.fileCount > 1}
                      <span class="item-files tabular-nums">
                        {t('transfers.filesCount', { count: item.fileCount })}
                      </span>
                    {/if}
                    <Badge variant={stateBadgeVariant(item.state)} size="sm">
                      {stateBadgeLabel(item)}
                    </Badge>
                    {#if showConnBadge(item)}
                      <Badge variant={connBadgeVariant(item.connType)} size="sm" dot>
                        {connBadgeLabel(item.connType)}
                      </Badge>
                    {/if}
                  </div>

                  <div class="item-size tabular-nums">
                    {#if item.kind === 'download' && item.state !== 'Completed'}
                      <span>{formatBytes(item.doneBytes, $locale)}</span>
                      <span class="sep">/</span>
                      <span>{formatBytes(item.totalBytes, $locale)}</span>
                      <span class="pct">({Math.round(pct)}%)</span>
                    {:else if item.kind === 'share' && item.state === 'Preparing'}
                      <span>{formatBytes(item.doneBytes, $locale)}</span>
                      <span class="sep">/</span>
                      <span>{formatBytes(item.totalBytes, $locale)}</span>
                      <span class="pct">({Math.round(pct)}%)</span>
                    {:else}
                      <span>{formatBytes(item.totalBytes, $locale)}</span>
                    {/if}
                  </div>
                </div>

                <Progress
                  value={pct}
                  indeterminate={isIndeterminate(item)}
                  size="sm"
                  tone={progressTone(item)}
                  label={item.name}
                />

                <div class="item-bottom tabular-nums">
                  {#if item.state === 'Error' && item.error}
                    <span class="metric metric-error">
                      <AlertCircle size={12} />
                      <span>{item.error}</span>
                    </span>
                  {:else}
                    {#if item.kind === 'download' && item.downRate > 0}
                      <span class="metric metric-speed">
                        <ArrowDown size={12} />
                        {formatSpeed(item.downRate, $locale)}
                      </span>
                    {/if}

                    {#if item.upRate > 0}
                      <span class="metric metric-speed">
                        <ArrowUp size={12} />
                        {formatSpeed(item.upRate, $locale)}
                      </span>
                    {/if}

                    {#if item.kind === 'download' && item.state === 'Downloading'}
                      <span class="metric metric-eta">
                        <Clock size={12} />
                        {t('transfers.eta', { eta: formatEta(item.etaS, $locale) })}
                      </span>
                    {/if}

                    {#if item.peers > 0}
                      <span class="metric">
                        <Users size={12} />
                        {t('transfers.peersCount', { count: item.peers })}
                      </span>
                    {/if}

                    {#if item.kind === 'share' && item.uploadedBytes > 0}
                      <span class="metric">
                        {t('transfers.uploaded', { size: formatBytes(item.uploadedBytes, $locale) })}
                      </span>
                    {/if}

                    {#if item.kind === 'download' && item.targetDir && item.downRate === 0}
                      <span class="metric metric-path mono" title={item.targetDir}>
                        {item.targetDir}
                      </span>
                    {/if}
                  {/if}
                </div>
              </div>
            </button>

            <div class="item-actions">
              {#if canCopyInvite(item)}
                <Button
                  variant="ghost"
                  size="sm"
                  iconOnly
                  disabled={busy}
                  title={t('transfers.copyInvite')}
                  aria-label={t('transfers.copyInvite')}
                  onclick={() => handleCopyInvite(item)}
                >
                  <Copy size={14} />
                </Button>
                <Button
                  variant="ghost"
                  size="sm"
                  iconOnly
                  disabled={busy}
                  title={t('transfers.saveInvite')}
                  aria-label={t('transfers.saveInvite')}
                  onclick={() => handleSaveInvite(item)}
                >
                  <Download size={14} />
                </Button>
              {/if}

              {#if canPause(item)}
                <Button
                  variant="ghost"
                  size="sm"
                  iconOnly
                  disabled={busy}
                  title={t('common.pause')}
                  aria-label={t('common.pause')}
                  onclick={() => handlePause(item)}
                >
                  <Pause size={14} />
                </Button>
              {:else if canResume(item)}
                <Button
                  variant="ghost"
                  size="sm"
                  iconOnly
                  disabled={busy}
                  title={t('common.resume')}
                  aria-label={t('common.resume')}
                  onclick={() => handleResume(item)}
                >
                  <Play size={14} />
                </Button>
              {/if}

              {#if item.kind === 'download' && item.targetDir}
                <Button
                  variant="ghost"
                  size="sm"
                  iconOnly
                  disabled={busy}
                  title={t('common.openFolder')}
                  aria-label={t('common.openFolder')}
                  onclick={() => handleOpenFolder(item)}
                >
                  <FolderOpen size={14} />
                </Button>
              {/if}

              <Button
                variant="ghost"
                size="sm"
                iconOnly
                disabled={busy}
                title={item.kind === 'share' ? t('common.stop') : t('common.delete')}
                aria-label={item.kind === 'share' ? t('common.stop') : t('common.delete')}
                onclick={() => requestDelete(item)}
              >
                <Trash2 size={14} />
              </Button>
            </div>
          </li>
        {/each}
      </ul>
    {/if}
  </div>
  {/if}

  {#if dragging}
    <div class="drop-overlay" aria-live="polite">
      <div class="drop-card">
        <div class="drop-icon" aria-hidden="true">
          <UploadCloud size={28} />
        </div>
        <h2 class="drop-title">{t('transfers.dropTitle')}</h2>
        <p class="drop-hint">{t('transfers.dropHint')}</p>
      </div>
    </div>
  {/if}

  <Dialog
    bind:open={confirmOpen}
    title={confirmTarget?.kind === 'share'
      ? t('transfers.confirmStop.title')
      : t('transfers.confirmRemove.title')}
    description={confirmTarget
      ? confirmTarget.kind === 'share'
        ? t('transfers.confirmStop.description', { name: confirmTarget.name })
        : t('transfers.confirmRemove.description', { name: confirmTarget.name })
      : undefined}
    closeLabel={t('common.close')}
    size="sm"
  >
    {#if confirmTarget?.kind === 'download'}
      <label class="confirm-checkbox">
        <input type="checkbox" bind:checked={deleteFilesChecked} />
        <span>{t('transfers.confirmRemove.deleteFiles')}</span>
      </label>
    {/if}

    {#snippet footer()}
      <Button variant="secondary" disabled={confirming} onclick={() => (confirmOpen = false)}>
        {t('common.cancel')}
      </Button>
      <Button variant="danger" loading={confirming} onclick={handleConfirmDelete}>
        {confirmTarget?.kind === 'share'
          ? t('transfers.confirmStop.confirm')
          : t('transfers.confirmRemove.confirm')}
      </Button>
    {/snippet}
  </Dialog>
</div>

<style>
  .transfers-page {
    position: relative;
    display: flex;
    flex-direction: column;
    min-height: 100%;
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
    gap: var(--space-4);
    flex-wrap: wrap;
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

  .content {
    flex: 1;
    display: flex;
    flex-direction: column;
    padding: var(--space-5) var(--space-6) var(--space-8);
  }

  .empty-wrap {
    flex: 1;
    display: flex;
    align-items: center;
    justify-content: center;
  }

  .transfer-list {
    display: flex;
    flex-direction: column;
    gap: var(--space-2-5);
  }

  .transfer-card {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    padding: var(--space-3) var(--space-4);
    background-color: var(--color-surface);
    border: var(--border-width) solid var(--color-border);
    border-radius: var(--radius-lg);
    box-shadow: var(--shadow-xs);
    transition:
      border-color var(--duration-fast) var(--ease-standard),
      background-color var(--duration-fast) var(--ease-standard);
  }

  .transfer-card:hover {
    border-color: var(--color-border-strong);
    background-color: var(--color-surface-elevated);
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

  .kind-pill {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: var(--control-height-md);
    height: var(--control-height-md);
    border-radius: var(--radius-md);
    flex-shrink: 0;
    background-color: var(--color-surface-subtle);
    color: var(--color-text-muted);
  }

  .kind-pill.kind-share.state-active,
  .kind-pill.kind-download.state-completed {
    background-color: var(--color-success-subtle);
    color: var(--color-success);
  }

  .kind-pill.kind-download.state-downloading,
  .kind-pill.kind-download.state-connecting,
  .kind-pill.kind-download.state-verifying,
  .kind-pill.kind-download.state-exporting,
  .kind-pill.kind-share.state-preparing {
    background-color: var(--color-accent-subtle);
    color: var(--color-accent);
  }

  .kind-pill.kind-download.state-queued,
  .kind-pill.kind-download.state-waitingforpeers {
    background-color: var(--color-warning-subtle);
    color: var(--color-warning);
  }

  .kind-pill.state-error {
    background-color: var(--color-danger-subtle);
    color: var(--color-danger);
  }

  .item-body {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
  }

  .item-top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-3);
  }

  .item-title-group {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    min-width: 0;
    flex: 1;
  }

  .item-name {
    font-size: var(--text-sm);
    font-weight: var(--weight-semibold);
    color: var(--color-text);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .item-files {
    font-size: var(--text-xs);
    color: var(--color-text-subtle);
    flex-shrink: 0;
  }

  .item-size {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1);
    font-size: var(--text-xs);
    color: var(--color-text-muted);
    flex-shrink: 0;
    white-space: nowrap;
  }

  .item-size .sep {
    color: var(--color-text-subtle);
  }

  .item-size .pct {
    color: var(--color-text);
    font-weight: var(--weight-medium);
    min-width: var(--space-10);
    text-align: right;
  }

  .item-bottom {
    display: flex;
    align-items: center;
    gap: var(--space-4);
    min-height: var(--space-4);
    font-size: var(--text-xs);
    color: var(--color-text-muted);
    overflow: hidden;
  }

  .metric {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1);
    white-space: nowrap;
    flex-shrink: 0;
  }

  .metric-speed {
    min-width: calc(var(--space-16) + var(--space-4));
  }

  .metric-eta {
    min-width: calc(var(--space-16) * 1.5);
  }

  .metric-path {
    flex-shrink: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    color: var(--color-text-subtle);
  }

  .metric-error {
    color: var(--color-danger);
    flex-shrink: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .item-actions {
    display: flex;
    align-items: center;
    gap: var(--space-1);
    flex-shrink: 0;
  }

  .drop-overlay {
    position: fixed;
    inset: var(--space-0);
    z-index: var(--z-dialog);
    display: flex;
    align-items: center;
    justify-content: center;
    padding: var(--space-8);
    background-color: var(--color-overlay);
    pointer-events: none;
  }

  .drop-card {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: var(--space-2-5);
    padding: var(--space-10) var(--space-12);
    border-radius: var(--radius-xl);
    background-color: var(--color-surface-elevated);
    border: calc(var(--border-width) * 2) dashed var(--color-accent);
    box-shadow: var(--shadow-lg);
    text-align: center;
  }

  .drop-icon {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: var(--space-12);
    height: var(--space-12);
    border-radius: var(--radius-lg);
    background-color: var(--color-accent-subtle);
    color: var(--color-accent);
  }

  .drop-title {
    font-size: var(--text-lg);
    font-weight: var(--weight-semibold);
    color: var(--color-text);
  }

  .drop-hint {
    font-size: var(--text-sm);
    color: var(--color-text-muted);
  }

  .confirm-checkbox {
    display: inline-flex;
    align-items: center;
    gap: var(--space-2);
    font-size: var(--text-sm);
    color: var(--color-text);
    cursor: pointer;
    user-select: none;
  }

  .confirm-checkbox input {
    width: var(--space-4);
    height: var(--space-4);
    accent-color: var(--color-danger);
    cursor: pointer;
  }
</style>
