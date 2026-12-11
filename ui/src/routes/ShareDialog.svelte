<script lang="ts">
  import {
    AlertCircle,
    Check,
    Copy,
    Download,
    FileUp,
    FolderUp,
    RotateCcw,
  } from 'lucide-svelte';
  import { Badge, Button, Dialog, Input, Progress, toast } from '$lib/ui';
  import { api } from '$lib/api';
  import {
    copyTextToClipboard,
    pickFileForShare,
    pickFolderForShare,
    pickSaveInvitePath,
  } from '$lib/dialogs';
  import { formatAppError, notifyError } from '$lib/errors';
  import { formatBytes } from '$lib/format';
  import { locale, t } from '$lib/i18n';
  import { transferKey, transfers, upsertShare } from '$lib/stores/transfers';

  export interface ShareDialogProps {
    open?: boolean;
    initialPath?: string | null;
    onclose?: () => void;
  }

  let {
    open = $bindable(false),
    initialPath = null,
    onclose,
  }: ShareDialogProps = $props();

  type Phase = 'pick' | 'creating' | 'preparing' | 'ready' | 'error';

  let phase = $state<Phase>('pick');
  let shareId = $state<string | null>(null);
  let lastPath = $state<string | null>(null);
  let inviteText = $state('');
  let loadingInvite = $state(false);
  let savingInvite = $state(false);
  let copiedRecently = $state(false);
  let errorMessage = $state<string | null>(null);
  let copyTimer: ReturnType<typeof setTimeout> | null = null;
  let wasOpen = false;

  const activeShare = $derived.by(() => {
    if (!shareId) return null;
    const key = transferKey('share', shareId);
    return $transfers.find((item) => item.key === key) ?? null;
  });

  const preparePercent = $derived.by(() => {
    if (!activeShare || activeShare.totalBytes <= 0) return 0;
    return Math.min(100, Math.round((activeShare.doneBytes / activeShare.totalBytes) * 100));
  });

  function resetState() {
    phase = 'pick';
    shareId = null;
    lastPath = null;
    inviteText = '';
    loadingInvite = false;
    savingInvite = false;
    copiedRecently = false;
    errorMessage = null;
    if (copyTimer) {
      clearTimeout(copyTimer);
      copyTimer = null;
    }
  }

  $effect(() => {
    if (open && !wasOpen) {
      wasOpen = true;
      resetState();
      if (initialPath) {
        void startShare(initialPath);
      }
    } else if (!open && wasOpen) {
      wasOpen = false;
      if (copyTimer) {
        clearTimeout(copyTimer);
        copyTimer = null;
      }
    }
  });

  // React to share state updates from transfer://progress and transfer://state
  $effect(() => {
    if (!open || !shareId || !activeShare) return;

    if (phase === 'preparing' && (activeShare.state === 'Active' || activeShare.state === 'Paused')) {
      phase = 'ready';
      void loadInviteText(shareId);
    } else if (phase === 'preparing' && activeShare.state === 'Error') {
      phase = 'error';
      errorMessage = activeShare.error || t('errors.Io');
    }
  });

  async function startShare(path: string) {
    lastPath = path;
    errorMessage = null;
    phase = 'creating';

    try {
      const dto = await api.shareCreate({ path });
      shareId = dto.id;
      upsertShare(dto);

      if (dto.state === 'Active' || dto.state === 'Paused') {
        phase = 'ready';
        await loadInviteText(dto.id);
      } else if (dto.state === 'Error') {
        phase = 'error';
        errorMessage = dto.error || t('errors.Io');
      } else {
        phase = 'preparing';
      }
    } catch (err) {
      phase = 'error';
      errorMessage = formatAppError(err);
    }
  }

  async function loadInviteText(id: string): Promise<string | null> {
    if (inviteText) return inviteText;
    loadingInvite = true;
    try {
      const res = await api.shareInvite({ id });
      inviteText = res.text;
      return res.text;
    } catch (err) {
      notifyError(err);
      return null;
    } finally {
      loadingInvite = false;
    }
  }

  async function handlePickFile() {
    try {
      const path = await pickFileForShare();
      if (path) {
        await startShare(path);
      }
    } catch (err) {
      notifyError(err);
    }
  }

  async function handlePickFolder() {
    try {
      const path = await pickFolderForShare();
      if (path) {
        await startShare(path);
      }
    } catch (err) {
      notifyError(err);
    }
  }

  async function handleCopyLink() {
    if (!shareId) return;
    const text = inviteText || (await loadInviteText(shareId));
    if (!text) return;

    try {
      await copyTextToClipboard(text);
      copiedRecently = true;
      toast.success(t('shareDialog.copiedToast'));
      if (copyTimer) clearTimeout(copyTimer);
      copyTimer = setTimeout(() => {
        copiedRecently = false;
      }, 2000);
    } catch (err) {
      notifyError(err);
    }
  }

  async function handleSaveInvite() {
    if (!shareId || !activeShare) return;
    savingInvite = true;
    try {
      const savePath = await pickSaveInvitePath(activeShare.name);
      if (!savePath) return;
      await api.shareSaveInvite({ id: shareId, path: savePath });
      toast.success(t('shareDialog.savedToast'));
    } catch (err) {
      notifyError(err);
    } finally {
      savingInvite = false;
    }
  }

  function handleClose() {
    open = false;
    onclose?.();
  }

  const dialogTitle = $derived.by(() => {
    if (phase === 'preparing' || phase === 'creating') return t('shareDialog.preparingTitle');
    if (phase === 'ready') return t('shareDialog.readyTitle');
    return t('shareDialog.title');
  });

  const dialogDescription = $derived.by(() => {
    if (phase === 'pick') return t('shareDialog.description');
    if (phase === 'ready') return t('shareDialog.readyDescription');
    return undefined;
  });
</script>

<Dialog
  bind:open
  title={dialogTitle}
  description={dialogDescription}
  closeLabel={t('common.close')}
  size="md"
  onclose={onclose}
>
  {#if phase === 'pick'}
    <div class="pick-grid">
      <button type="button" class="pick-card" onclick={handlePickFile}>
        <span class="pick-icon" aria-hidden="true">
          <FileUp size={22} />
        </span>
        <span class="pick-title">{t('shareDialog.pickFile')}</span>
        <span class="pick-hint">{t('shareDialog.pickFileHint')}</span>
      </button>

      <button type="button" class="pick-card" onclick={handlePickFolder}>
        <span class="pick-icon" aria-hidden="true">
          <FolderUp size={22} />
        </span>
        <span class="pick-title">{t('shareDialog.pickFolder')}</span>
        <span class="pick-hint">{t('shareDialog.pickFolderHint')}</span>
      </button>
    </div>
  {:else if phase === 'creating' || phase === 'preparing'}
    <div class="preparing-box">
      <div class="prep-head">
        <span class="prep-name">{activeShare?.name ?? lastPath ?? ''}</span>
        {#if activeShare && activeShare.totalBytes > 0}
          <span class="prep-percent tabular-nums">{preparePercent}%</span>
        {/if}
      </div>

      <Progress
        value={preparePercent}
        indeterminate={!activeShare || activeShare.totalBytes <= 0 || activeShare.doneBytes <= 0}
        tone="accent"
        label={t('shareDialog.preparingTitle')}
      />

      <div class="prep-meta">
        <span class="prep-hint">{t('shareDialog.preparingHint')}</span>
        {#if activeShare && activeShare.totalBytes > 0}
          <span class="prep-bytes tabular-nums">
            {formatBytes(activeShare.doneBytes, $locale)} / {formatBytes(
              activeShare.totalBytes,
              $locale,
            )}
          </span>
        {/if}
      </div>
    </div>
  {:else if phase === 'ready' && activeShare}
    <div class="ready-stack">
      <div class="summary-card">
        <div class="summary-main">
          <span class="summary-name" title={activeShare.name}>{activeShare.name}</span>
          <div class="summary-meta tabular-nums">
            <span>{formatBytes(activeShare.totalBytes, $locale)}</span>
            {#if activeShare.fileCount && activeShare.fileCount > 1}
              <span>·</span>
              <span>{t('transfers.filesCount', { count: activeShare.fileCount })}</span>
            {/if}
          </div>
        </div>
        <Badge variant="success" size="sm" dot>
          {t('transfers.states.Active')}
        </Badge>
      </div>

      <Input
        value={loadingInvite ? t('common.loading') : inviteText}
        label={t('shareDialog.inviteLinkLabel')}
        monospace
        readonly
      >
        {#snippet trailing()}
          <Button
            variant="ghost"
            size="sm"
            iconOnly
            aria-label={t('common.copy')}
            disabled={loadingInvite || !inviteText}
            onclick={handleCopyLink}
          >
            {#if copiedRecently}
              <Check size={14} />
            {:else}
              <Copy size={14} />
            {/if}
          </Button>
        {/snippet}
      </Input>

      <div class="ready-actions">
        <Button
          variant="primary"
          loading={savingInvite}
          disabled={loadingInvite}
          onclick={handleSaveInvite}
        >
          <Download size={15} />
          {t('shareDialog.saveInvite')}
        </Button>
        <Button
          variant="secondary"
          disabled={loadingInvite || !inviteText}
          onclick={handleCopyLink}
        >
          {#if copiedRecently}
            <Check size={15} />
          {:else}
            <Copy size={15} />
          {/if}
          {t('shareDialog.copyLink')}
        </Button>
      </div>
    </div>
  {:else if phase === 'error'}
    <div class="error-box" role="alert">
      <AlertCircle size={18} class="error-icon" />
      <p class="error-text">{errorMessage ?? t('errors.Internal')}</p>
    </div>
  {/if}

  {#snippet footer()}
    {#if phase === 'pick'}
      <Button variant="secondary" onclick={handleClose}>{t('common.cancel')}</Button>
    {:else if phase === 'creating' || phase === 'preparing'}
      <Button variant="secondary" onclick={handleClose}>{t('common.close')}</Button>
    {:else if phase === 'error'}
      <Button variant="secondary" onclick={() => (phase = 'pick')}>
        {t('common.cancel')}
      </Button>
      {#if lastPath}
        <Button variant="primary" onclick={() => lastPath && startShare(lastPath)}>
          <RotateCcw size={14} />
          {t('common.retry')}
        </Button>
      {/if}
    {:else}
      <Button variant="secondary" onclick={handleClose}>{t('shareDialog.done')}</Button>
    {/if}
  {/snippet}
</Dialog>

<style>
  .pick-grid {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: var(--space-3);
  }

  .pick-card {
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    text-align: center;
    gap: var(--space-2);
    padding: var(--space-6) var(--space-4);
    border-radius: var(--radius-lg);
    background-color: var(--color-surface);
    border: var(--border-width) solid var(--color-border-strong);
    transition:
      border-color var(--duration-fast) var(--ease-standard),
      background-color var(--duration-fast) var(--ease-standard),
      box-shadow var(--duration-fast) var(--ease-standard);
  }

  .pick-card:hover {
    border-color: var(--color-accent);
    background-color: var(--color-accent-subtle);
    box-shadow: var(--shadow-sm);
  }

  .pick-icon {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: var(--space-10);
    height: var(--space-10);
    border-radius: var(--radius-md);
    background-color: var(--color-surface-subtle);
    color: var(--color-accent);
  }

  .pick-title {
    font-size: var(--text-sm);
    font-weight: var(--weight-semibold);
    color: var(--color-text);
  }

  .pick-hint {
    font-size: var(--text-xs);
    color: var(--color-text-muted);
    line-height: var(--leading-normal);
  }

  .preparing-box {
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
    padding: var(--space-4);
    border-radius: var(--radius-md);
    background-color: var(--color-surface-subtle);
    border: var(--border-width) solid var(--color-border);
  }

  .prep-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-3);
  }

  .prep-name {
    font-size: var(--text-sm);
    font-weight: var(--weight-semibold);
    color: var(--color-text);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .prep-percent {
    font-size: var(--text-xs);
    font-weight: var(--weight-semibold);
    color: var(--color-accent);
    flex-shrink: 0;
  }

  .prep-meta {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-3);
    flex-wrap: wrap;
    font-size: var(--text-xs);
    color: var(--color-text-muted);
  }

  .prep-bytes {
    flex-shrink: 0;
  }

  .ready-stack {
    display: flex;
    flex-direction: column;
    gap: var(--space-4);
  }

  .summary-card {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-3);
    padding: var(--space-3) var(--space-4);
    border-radius: var(--radius-md);
    background-color: var(--color-surface-subtle);
    border: var(--border-width) solid var(--color-border);
  }

  .summary-main {
    display: flex;
    flex-direction: column;
    gap: var(--space-0-5);
    min-width: 0;
  }

  .summary-name {
    font-size: var(--text-sm);
    font-weight: var(--weight-semibold);
    color: var(--color-text);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .summary-meta {
    display: flex;
    align-items: center;
    gap: var(--space-1-5);
    font-size: var(--text-xs);
    color: var(--color-text-muted);
  }

  .ready-actions {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    flex-wrap: wrap;
  }

  .error-box {
    display: flex;
    align-items: flex-start;
    gap: var(--space-3);
    padding: var(--space-3) var(--space-4);
    border-radius: var(--radius-md);
    background-color: var(--color-danger-subtle);
    border: var(--border-width) solid var(--color-danger);
    color: var(--color-danger);
  }

  .error-text {
    font-size: var(--text-sm);
    line-height: var(--leading-normal);
  }
</style>
