<script lang="ts">
  import {
    AlertCircle,
    ArrowDown,
    ArrowLeft,
    ArrowUp,
    Clock,
    Copy,
    Download,
    FolderOpen,
    Pause,
    Play,
    Square,
    Users,
  } from 'lucide-svelte';
  import { Badge, Button, Card, Dialog, EmptyState, Progress, toast } from '$lib/ui';
  import { api, events, isTauri, type ConnType, type PeerDto, type UnlistenFn } from '$lib/api';
  import { copyTextToClipboard } from '$lib/dialogs';
  import { notifyError } from '$lib/errors';
  import { formatBytes, formatEta, formatSpeed } from '$lib/format';
  import { locale, t } from '$lib/i18n';
  import { saveShareInvite } from '$lib/inviteFile';
  import {
    connTypeBadgeVariant,
    formatRtt,
    peerDisplayName,
    peerProgressPercent,
    peerStateBadgeVariant,
    shortenEndpointId,
    sortPeers,
    summarizePeers,
  } from '$lib/peers';
  import {
    openDownloadFolder,
    pauseTransfer,
    removeTransfer,
    resumeTransfer,
    type TransferItem,
  } from '$lib/stores/transfers';

  export interface ShareDetailProps {
    transfer: TransferItem;
    onClose: () => void;
  }

  let { transfer, onClose }: ShareDetailProps = $props();

  type DetailTab = 'peers';

  let activeTab = $state<DetailTab>('peers');
  let peers = $state<PeerDto[]>([]);
  let peersLoading = $state(true);
  let busy = $state(false);
  let stopDialogOpen = $state(false);
  let stopping = $state(false);

  const transferId = $derived(transfer.id);
  const sortedPeers = $derived(sortPeers(peers));
  const peerSummary = $derived(summarizePeers(peers));

  const pct = $derived.by(() => {
    if (transfer.kind === 'share') {
      if (transfer.state === 'Preparing') {
        if (transfer.totalBytes <= 0) return 0;
        return Math.min(100, (transfer.doneBytes / transfer.totalBytes) * 100);
      }
      return 100;
    }
    if (transfer.state === 'Completed') return 100;
    if (transfer.totalBytes <= 0) return 0;
    return Math.min(100, (transfer.doneBytes / transfer.totalBytes) * 100);
  });

  const indeterminate = $derived.by(() => {
    if (
      transfer.state === 'Connecting' ||
      transfer.state === 'Verifying' ||
      transfer.state === 'Exporting'
    ) {
      return true;
    }
    if (transfer.state === 'Preparing' && transfer.doneBytes <= 0) {
      return true;
    }
    return false;
  });

  const progressTone = $derived.by((): 'accent' | 'success' | 'warning' | 'danger' => {
    if (transfer.state === 'Error') return 'danger';
    if (transfer.state === 'Completed' || transfer.state === 'Active') return 'success';
    if (
      transfer.state === 'Paused' ||
      transfer.state === 'WaitingForPeers' ||
      transfer.state === 'Queued'
    ) {
      return 'warning';
    }
    return 'accent';
  });

  const stateLabel = $derived.by(() => {
    if (
      transfer.kind === 'download' &&
      transfer.state === 'Queued' &&
      transfer.queuePos != null &&
      transfer.queuePos > 0
    ) {
      return t('transfers.queuedPosition', { pos: transfer.queuePos });
    }
    return t(`transfers.states.${transfer.state}`);
  });

  const showConnBadge = $derived.by(() => {
    if (transfer.connType === 'None') return false;
    if (
      transfer.state === 'Paused' ||
      transfer.state === 'Stopped' ||
      transfer.state === 'Error'
    ) {
      return false;
    }
    return true;
  });

  const canPause = $derived.by(() => {
    if (transfer.kind === 'share') return transfer.state === 'Active';
    return (
      transfer.state === 'Queued' ||
      transfer.state === 'Connecting' ||
      transfer.state === 'Downloading' ||
      transfer.state === 'WaitingForPeers'
    );
  });

  const canResume = $derived.by(() => {
    if (transfer.kind === 'share') return transfer.state === 'Paused';
    return transfer.state === 'Paused' || transfer.state === 'Error';
  });

  const canCopyInvite = $derived(
    transfer.kind === 'share' && (transfer.state === 'Active' || transfer.state === 'Paused'),
  );

  const canStopShare = $derived(transfer.kind === 'share' && transfer.state !== 'Stopped');

  const emptyPeersDescription = $derived.by(() => {
    if (transfer.kind === 'share') {
      if (transfer.state === 'Paused') {
        return t('shareDetail.empty.sharePausedDescription');
      }
      return t('shareDetail.empty.shareDescription');
    }
    if (transfer.state === 'Completed') {
      return t('shareDetail.empty.downloadCompletedDescription');
    }
    return t('shareDetail.empty.downloadDescription');
  });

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

  function connBadgeLabel(conn: ConnType): string {
    switch (conn) {
      case 'Direct':
        return t('network.direct');
      case 'Relay':
        return t('network.relay');
      case 'Mixed':
        return t('network.mixed');
      case 'None':
      default:
        return t('shareDetail.connNone');
    }
  }

  function handleKeydown(event: KeyboardEvent) {
    if (event.key !== 'Escape' || event.defaultPrevented || stopDialogOpen) return;
    event.preventDefault();
    onClose();
  }

  async function handleCopyInvite() {
    busy = true;
    try {
      const { text } = await api.shareInvite({ id: transfer.id });
      await copyTextToClipboard(text);
      toast.success(t('transfers.inviteCopied'));
    } catch (err) {
      notifyError(err);
    } finally {
      busy = false;
    }
  }

  async function handleSaveInvite() {
    busy = true;
    try {
      if (await saveShareInvite(transfer.id, transfer.name)) {
        toast.success(t('shareDialog.savedToast'));
      }
    } catch (err) {
      notifyError(err);
    } finally {
      busy = false;
    }
  }

  async function handlePause() {
    busy = true;
    try {
      await pauseTransfer(transfer.kind, transfer.id);
    } catch (err) {
      notifyError(err);
    } finally {
      busy = false;
    }
  }

  async function handleResume() {
    busy = true;
    try {
      await resumeTransfer(transfer.kind, transfer.id);
    } catch (err) {
      notifyError(err);
    } finally {
      busy = false;
    }
  }

  async function handleOpenFolder() {
    try {
      await openDownloadFolder(transfer.id);
      if (!isTauri()) {
        toast.info(transfer.targetDir || t('transfers.folderOpened'));
      }
    } catch (err) {
      notifyError(err);
    }
  }

  async function handleConfirmStop() {
    stopping = true;
    try {
      await removeTransfer('share', transfer.id);
      stopDialogOpen = false;
      toast.info(t('shareDetail.stoppedToast'));
      onClose();
    } catch (err) {
      notifyError(err);
    } finally {
      stopping = false;
    }
  }

  $effect(() => {
    const id = transferId;
    let active = true;
    let receivedLiveUpdate = false;
    let unlisten: UnlistenFn | null = null;

    peers = [];
    peersLoading = true;

    void api.peersWatch({ id }).catch(() => {});

    void events
      .onPeersUpdate((event) => {
        if (!active || event.id !== id) return;
        receivedLiveUpdate = true;
        peers = event.peers;
        peersLoading = false;
      })
      .then((fn) => {
        if (!active) {
          fn();
        } else {
          unlisten = fn;
        }
      })
      .catch((err) => {
        if (active) notifyError(err);
      });

    void api
      .peersOf({ id })
      .then((initial) => {
        if (!active || receivedLiveUpdate) return;
        peers = initial;
        peersLoading = false;
      })
      .catch((err) => {
        if (!active) return;
        peersLoading = false;
        notifyError(err);
      });

    return () => {
      active = false;
      unlisten?.();
      void api.peersWatch({ id: null }).catch(() => {});
    };
  });
</script>

<svelte:window onkeydown={handleKeydown} />

<div class="detail-page">
  <header class="detail-header">
    <div class="header-left">
      <Button
        variant="ghost"
        size="sm"
        aria-label={t('shareDetail.back')}
        title={t('shareDetail.back')}
        onclick={onClose}
      >
        <ArrowLeft size={15} />
        {t('common.back')}
      </Button>

      <div class="header-divider" aria-hidden="true"></div>

      <div
        class="kind-pill kind-{transfer.kind} state-{transfer.state.toLowerCase()}"
        title={transfer.kind === 'share'
          ? t('transfers.kindShare')
          : t('transfers.kindDownload')}
        aria-label={transfer.kind === 'share'
          ? t('transfers.kindShare')
          : t('transfers.kindDownload')}
      >
        {#if transfer.kind === 'share'}
          <ArrowUp size={15} />
        {:else}
          <ArrowDown size={15} />
        {/if}
      </div>

      <div class="title-block">
        <div class="title-row">
          <h1 class="detail-title" title={transfer.name}>{transfer.name}</h1>
          <Badge variant={stateBadgeVariant(transfer.state)} size="sm">
            {stateLabel}
          </Badge>
          {#if showConnBadge}
            <Badge variant={connTypeBadgeVariant(transfer.connType)} size="sm" dot>
              {connBadgeLabel(transfer.connType)}
            </Badge>
          {/if}
        </div>
      </div>
    </div>

    <div class="header-actions">
      {#if canCopyInvite}
        <Button variant="secondary" size="sm" disabled={busy} onclick={handleCopyInvite}>
          <Copy size={14} />
          {t('transfers.copyInvite')}
        </Button>
        <Button variant="secondary" size="sm" disabled={busy} onclick={handleSaveInvite}>
          <Download size={14} />
          {t('transfers.saveInvite')}
        </Button>
      {/if}

      {#if canPause}
        <Button variant="secondary" size="sm" disabled={busy} onclick={handlePause}>
          <Pause size={14} />
          {t('common.pause')}
        </Button>
      {:else if canResume}
        <Button variant="secondary" size="sm" disabled={busy} onclick={handleResume}>
          <Play size={14} />
          {t('common.resume')}
        </Button>
      {/if}

      {#if transfer.kind === 'download' && transfer.targetDir}
        <Button variant="secondary" size="sm" disabled={busy} onclick={handleOpenFolder}>
          <FolderOpen size={14} />
          {t('common.openFolder')}
        </Button>
      {/if}

      {#if canStopShare}
        <Button
          variant="danger"
          size="sm"
          disabled={busy || stopping}
          onclick={() => (stopDialogOpen = true)}
        >
          <Square size={13} />
          {t('shareDetail.stopShare')}
        </Button>
      {/if}
    </div>
  </header>

  <div class="detail-content">
    <Card padding="md">
      <div class="summary-body">
        <div class="progress-head tabular-nums">
          <div class="meta-inline">
            <span class="meta-kind">
              {transfer.kind === 'share'
                ? t('transfers.kindShare')
                : t('transfers.kindDownload')}
            </span>
            <span class="meta-sep" aria-hidden="true">·</span>
            <span>{formatBytes(transfer.totalBytes, $locale)}</span>
            {#if transfer.fileCount != null && transfer.fileCount > 0}
              <span class="meta-sep" aria-hidden="true">·</span>
              <span>{t('transfers.filesCount', { count: transfer.fileCount })}</span>
            {/if}
            {#if transfer.kind === 'download' && transfer.targetDir}
              <span class="meta-sep" aria-hidden="true">·</span>
              <span class="meta-path mono" title={transfer.targetDir}>{transfer.targetDir}</span>
            {/if}
          </div>

          <div class="progress-right">
            {#if transfer.kind === 'download' && transfer.state !== 'Completed'}
              <span>{formatBytes(transfer.doneBytes, $locale)}</span>
              <span class="meta-sep">/</span>
              <span>{formatBytes(transfer.totalBytes, $locale)}</span>
              <span class="pct-strong">({Math.round(pct)}%)</span>
            {:else if transfer.kind === 'share' && transfer.state === 'Preparing'}
              <span>{formatBytes(transfer.doneBytes, $locale)}</span>
              <span class="meta-sep">/</span>
              <span>{formatBytes(transfer.totalBytes, $locale)}</span>
              <span class="pct-strong">({Math.round(pct)}%)</span>
            {:else if transfer.kind === 'share'}
              <span>
                {t('transfers.uploaded', { size: formatBytes(transfer.uploadedBytes, $locale) })}
              </span>
            {:else}
              <span class="pct-strong">100%</span>
            {/if}
          </div>
        </div>

        <Progress
          value={pct}
          {indeterminate}
          size="md"
          tone={progressTone}
          label={transfer.name}
        />

        {#if transfer.state === 'Error' && transfer.error}
          <div class="error-banner" role="alert">
            <AlertCircle size={15} />
            <span>{transfer.error}</span>
          </div>
        {/if}

        <dl class="stats-grid tabular-nums">
          <div class="stat-item">
            <dt class="stat-label">{t('shareDetail.stats.size')}</dt>
            <dd class="stat-value">{formatBytes(transfer.totalBytes, $locale)}</dd>
          </div>

          {#if transfer.fileCount != null && transfer.fileCount > 0}
            <div class="stat-item">
              <dt class="stat-label">{t('shareDetail.stats.files')}</dt>
              <dd class="stat-value">{transfer.fileCount}</dd>
            </div>
          {/if}

          <div class="stat-item">
            <dt class="stat-label">
              {transfer.kind === 'share'
                ? t('shareDetail.stats.uploaded')
                : t('shareDetail.stats.progress')}
            </dt>
            <dd class="stat-value">
              {#if transfer.kind === 'share'}
                {formatBytes(transfer.uploadedBytes, $locale)}
              {:else}
                {Math.round(pct)}%
              {/if}
            </dd>
          </div>

          <div class="stat-item">
            <dt class="stat-label">{t('shareDetail.stats.downSpeed')}</dt>
            <dd class="stat-value stat-speed">
              {#if transfer.downRate > 0}
                <ArrowDown size={13} />
                <span>{formatSpeed(transfer.downRate, $locale)}</span>
              {:else}
                <span class="muted">—</span>
              {/if}
            </dd>
          </div>

          <div class="stat-item">
            <dt class="stat-label">{t('shareDetail.stats.upSpeed')}</dt>
            <dd class="stat-value stat-speed">
              {#if transfer.upRate > 0}
                <ArrowUp size={13} />
                <span>{formatSpeed(transfer.upRate, $locale)}</span>
              {:else}
                <span class="muted">—</span>
              {/if}
            </dd>
          </div>

          {#if transfer.kind === 'download' && transfer.state === 'Downloading'}
            <div class="stat-item">
              <dt class="stat-label">{t('shareDetail.stats.eta')}</dt>
              <dd class="stat-value stat-speed">
                <Clock size={13} />
                <span>{formatEta(transfer.etaS, $locale)}</span>
              </dd>
            </div>
          {/if}
        </dl>
      </div>
    </Card>

    <section class="peers-section" aria-label={t('shareDetail.tabPeers')}>
      <div class="tabs-bar">
        <div class="segmented" role="tablist" aria-label={t('shareDetail.tabPeers')}>
          <button
            type="button"
            role="tab"
            aria-selected={activeTab === 'peers'}
            class="seg-btn {activeTab === 'peers' ? 'is-active' : ''}"
            onclick={() => (activeTab = 'peers')}
          >
            <Users size={13} />
            <span>{t('shareDetail.tabPeers')}</span>
            <span class="seg-count tabular-nums">{sortedPeers.length}</span>
          </button>
        </div>

        {#if peerSummary.total > 0}
          <div class="peer-summary tabular-nums">
            {#if peerSummary.active > 0}
              <Badge variant="success" size="sm">
                {t('shareDetail.summary.active', { count: peerSummary.active })}
              </Badge>
            {/if}
            {#if peerSummary.queued > 0}
              <Badge variant="warning" size="sm">
                {t('shareDetail.summary.queued', { count: peerSummary.queued })}
              </Badge>
            {/if}
            {#if peerSummary.idle > 0}
              <Badge variant="neutral" size="sm">
                {t('shareDetail.summary.idle', { count: peerSummary.idle })}
              </Badge>
            {/if}
          </div>
        {/if}
      </div>

      <Card padding="none">
        {#snippet header()}
          <div class="peers-card-header">
            <h2 class="peers-heading">
              {transfer.kind === 'share'
                ? t('shareDetail.recipientsTitle')
                : t('shareDetail.sourcesTitle')}
            </h2>
            <p class="peers-hint">
              {transfer.kind === 'share'
                ? t('shareDetail.recipientsHint')
                : t('shareDetail.sourcesHint')}
            </p>
          </div>
        {/snippet}

        {#if peersLoading && sortedPeers.length === 0}
          <div class="peers-loading">
            <span>{t('common.loading')}</span>
          </div>
        {:else if sortedPeers.length === 0}
          <EmptyState
            title={transfer.kind === 'share'
              ? t('shareDetail.empty.shareTitle')
              : t('shareDetail.empty.downloadTitle')}
            description={emptyPeersDescription}
          >
            {#snippet icon()}
              <Users size={22} />
            {/snippet}
          </EmptyState>
        {:else}
          <div class="table-wrap">
            <table class="peers-table">
              <thead>
                <tr>
                  <th scope="col">{t('shareDetail.table.peer')}</th>
                  <th scope="col">{t('shareDetail.table.connection')}</th>
                  <th scope="col" class="col-num">{t('shareDetail.table.rtt')}</th>
                  <th scope="col" class="col-num">{t('shareDetail.table.downRate')}</th>
                  <th scope="col" class="col-num">{t('shareDetail.table.upRate')}</th>
                  <th scope="col" class="col-progress">{t('shareDetail.table.progress')}</th>
                  <th scope="col" class="col-status">{t('shareDetail.table.status')}</th>
                </tr>
              </thead>
              <tbody class="tabular-nums">
                {#each sortedPeers as peer (peer.endpoint_id)}
                  {@const identity = peerDisplayName(peer)}
                  {@const progressPct = peerProgressPercent(peer.progress)}
                  <tr>
                    <td title={peer.endpoint_id}>
                      <div class="peer-identity">
                        <span class="peer-name {identity.isShortId ? 'mono' : ''}">
                          {identity.label}
                        </span>
                        {#if !identity.isShortId}
                          <span class="peer-id mono">
                            {shortenEndpointId(peer.endpoint_id)}
                          </span>
                        {/if}
                      </div>
                    </td>

                    <td>
                      <Badge
                        variant={connTypeBadgeVariant(peer.conn_type)}
                        size="sm"
                        dot={peer.conn_type !== 'None'}
                      >
                        {connBadgeLabel(peer.conn_type)}
                      </Badge>
                    </td>

                    <td class="col-num">
                      <span class={peer.rtt_ms === null ? 'muted' : ''}>
                        {formatRtt(peer.rtt_ms, $locale)}
                      </span>
                    </td>

                    <td class="col-num">
                      {#if peer.down_rate > 0}
                        <span>{formatSpeed(peer.down_rate, $locale)}</span>
                      {:else}
                        <span class="muted">—</span>
                      {/if}
                    </td>

                    <td class="col-num">
                      {#if peer.up_rate > 0}
                        <span>{formatSpeed(peer.up_rate, $locale)}</span>
                      {:else}
                        <span class="muted">—</span>
                      {/if}
                    </td>

                    <td class="col-progress">
                      {#if progressPct !== null}
                        <div class="peer-progress">
                          <Progress
                            value={progressPct}
                            size="sm"
                            tone={progressPct >= 100
                              ? 'success'
                              : peer.state === 'Queued'
                                ? 'warning'
                                : 'accent'}
                            label={identity.label}
                          />
                          <span class="peer-pct">{progressPct}%</span>
                        </div>
                      {:else}
                        <span class="muted">—</span>
                      {/if}
                    </td>

                    <td class="col-status">
                      <Badge variant={peerStateBadgeVariant(peer.state)} size="sm">
                        {t(`shareDetail.peerStates.${peer.state}`)}
                      </Badge>
                    </td>
                  </tr>
                {/each}
              </tbody>
            </table>
          </div>
        {/if}
      </Card>
    </section>
  </div>

  <Dialog
    bind:open={stopDialogOpen}
    title={t('shareDetail.confirmStop.title')}
    description={t('shareDetail.confirmStop.description', { name: transfer.name })}
    closeLabel={t('common.close')}
    size="sm"
  >
    {#snippet footer()}
      <Button variant="secondary" disabled={stopping} onclick={() => (stopDialogOpen = false)}>
        {t('common.cancel')}
      </Button>
      <Button variant="danger" loading={stopping} onclick={handleConfirmStop}>
        {t('shareDetail.confirmStop.confirm')}
      </Button>
    {/snippet}
  </Dialog>
</div>

<style>
  .detail-page {
    display: flex;
    flex-direction: column;
    min-height: 100%;
  }

  .detail-header {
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
    gap: var(--space-3);
    min-width: 0;
    flex: 1;
  }

  .header-divider {
    width: var(--border-width);
    height: var(--space-5);
    background-color: var(--color-border);
    flex-shrink: 0;
  }

  .kind-pill {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: var(--control-height-sm);
    height: var(--control-height-sm);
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

  .title-block {
    min-width: 0;
    flex: 1;
  }

  .title-row {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    flex-wrap: wrap;
    min-width: 0;
  }

  .detail-title {
    font-size: var(--text-lg);
    font-weight: var(--weight-semibold);
    letter-spacing: var(--tracking-tight);
    color: var(--color-text);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    max-width: 100%;
  }

  .header-actions {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    flex-wrap: wrap;
    flex-shrink: 0;
  }

  .detail-content {
    flex: 1;
    display: flex;
    flex-direction: column;
    gap: var(--space-5);
    padding: var(--space-5) var(--space-6) var(--space-8);
  }

  .summary-body {
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
  }

  .progress-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-3);
    flex-wrap: wrap;
    font-size: var(--text-xs);
    color: var(--color-text-muted);
  }

  .meta-inline {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    min-width: 0;
    flex: 1;
    overflow: hidden;
  }

  .meta-kind {
    color: var(--color-text);
    font-weight: var(--weight-medium);
    flex-shrink: 0;
  }

  .meta-sep {
    color: var(--color-text-subtle);
    flex-shrink: 0;
  }

  .meta-path {
    color: var(--color-text-subtle);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    min-width: 0;
  }

  .progress-right {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1);
    white-space: nowrap;
    flex-shrink: 0;
  }

  .pct-strong {
    color: var(--color-text);
    font-weight: var(--weight-semibold);
  }

  .error-banner {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    padding: var(--space-2-5) var(--space-3);
    border-radius: var(--radius-md);
    background-color: var(--color-danger-subtle);
    color: var(--color-danger);
    font-size: var(--text-xs);
    font-weight: var(--weight-medium);
  }

  .stats-grid {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(calc(var(--space-16) * 1.75), 1fr));
    gap: var(--space-3) var(--space-4);
    padding-top: var(--space-3);
    border-top: var(--border-width) solid var(--color-border);
    margin: var(--space-0);
  }

  .stat-item {
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
    min-width: 0;
  }

  .stat-label {
    font-size: var(--text-xs);
    color: var(--color-text-subtle);
  }

  .stat-value {
    font-size: var(--text-sm);
    font-weight: var(--weight-semibold);
    color: var(--color-text);
    margin: var(--space-0);
  }

  .stat-speed {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1);
  }

  .muted {
    color: var(--color-text-subtle);
    font-weight: var(--weight-regular);
  }

  .peers-section {
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
  }

  .tabs-bar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-3);
    flex-wrap: wrap;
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

  .peer-summary {
    display: flex;
    align-items: center;
    gap: var(--space-1-5);
    flex-wrap: wrap;
  }

  .peers-card-header {
    display: flex;
    align-items: baseline;
    justify-content: space-between;
    gap: var(--space-3);
    flex-wrap: wrap;
    padding: var(--space-3) var(--space-4);
  }

  .peers-heading {
    font-size: var(--text-sm);
    font-weight: var(--weight-semibold);
    color: var(--color-text);
  }

  .peers-hint {
    font-size: var(--text-xs);
    color: var(--color-text-muted);
  }

  .peers-loading {
    display: flex;
    align-items: center;
    justify-content: center;
    padding: var(--space-10) var(--space-6);
    font-size: var(--text-sm);
    color: var(--color-text-muted);
  }

  .table-wrap {
    width: 100%;
    overflow-x: auto;
  }

  .peers-table {
    width: 100%;
    border-collapse: collapse;
    font-size: var(--text-xs);
  }

  .peers-table th {
    padding: var(--space-2-5) var(--space-4);
    text-align: left;
    font-size: var(--text-xs);
    font-weight: var(--weight-medium);
    color: var(--color-text-subtle);
    background-color: var(--color-surface-subtle);
    border-bottom: var(--border-width) solid var(--color-border);
    white-space: nowrap;
  }

  .peers-table td {
    padding: var(--space-3) var(--space-4);
    color: var(--color-text);
    border-bottom: var(--border-width) solid var(--color-border);
    vertical-align: middle;
    white-space: nowrap;
  }

  .peers-table tbody tr:last-child td {
    border-bottom: none;
  }

  .peers-table tbody tr:hover {
    background-color: var(--color-surface-subtle);
  }

  .peer-identity {
    display: flex;
    flex-direction: column;
    gap: var(--space-0-5);
    max-width: calc(var(--space-16) * 3.5);
  }

  .peer-name {
    font-size: var(--text-sm);
    font-weight: var(--weight-medium);
    color: var(--color-text);
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .peer-id {
    font-size: var(--text-xs);
    color: var(--color-text-subtle);
  }

  .peers-table th.col-num,
  .peers-table td.col-num {
    text-align: right;
  }

  .col-progress {
    min-width: calc(var(--space-16) * 2.25);
  }

  .peers-table th.col-status,
  .peers-table td.col-status {
    text-align: right;
  }

  .peer-progress {
    display: flex;
    align-items: center;
    gap: var(--space-2);
  }

  .peer-pct {
    font-size: var(--text-xs);
    font-weight: var(--weight-medium);
    color: var(--color-text-muted);
    min-width: var(--space-8);
    text-align: right;
  }
</style>
