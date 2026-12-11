<script lang="ts">
  import {
    ArrowDown,
    ArrowUp,
    Copy,
    FolderOpen,
    Globe,
    HardDrive,
    KeyRound,
    Monitor,
    Moon,
    Pause,
    Play,
    Plus,
    RefreshCw,
    Search,
    Settings,
    Share2,
    Sun,
    Trash2,
    UploadCloud,
  } from 'lucide-svelte';
  import {
    Badge,
    Button,
    Card,
    Dialog,
    EmptyState,
    Input,
    Progress,
    Toast,
    Toggle,
    toast,
  } from '$lib/ui';
  import { formatBytes, formatEta, formatRelativeTime, formatSpeed } from '$lib/format';
  import { locale, setLocale, t, type Locale } from '$lib/i18n';

  type ThemeMode = 'light' | 'dark' | 'system';

  let theme = $state<ThemeMode>('light');
  let nickname = $state('Alex');
  let inviteCode = $state('qbl-7k4m2p-9x3v8n-2q5w1r');
  let showInviteError = $state(false);
  let dialogOpen = $state(false);
  let dialogInput = $state('qbl-9a2f4c-8d1e7b-3c6a0f');
  let loadingDemo = $state(false);

  let autostart = $state(false);
  let keepSeeding = $state(true);
  let useDht = $state(false);

  let transferProgress = $state(64);
  let transferPaused = $state(false);

  const now = Date.now();

  $effect(() => {
    const root = document.documentElement;
    if (theme === 'system') {
      root.removeAttribute('data-theme');
    } else {
      root.setAttribute('data-theme', theme);
    }
  });

  function switchLocale(next: Locale) {
    setLocale(next);
    document.documentElement.lang = next;
  }

  function triggerLoading() {
    loadingDemo = true;
    setTimeout(() => {
      loadingDemo = false;
      toast.success(t('showcase.toast.successMsg'));
    }, 1200);
  }

  function stepProgress(delta: number) {
    transferProgress = Math.min(100, Math.max(0, transferProgress + delta));
  }

  const tokenSwatches = [
    { name: 'bg', cssVar: '--color-bg' },
    { name: 'surface', cssVar: '--color-surface' },
    { name: 'elevated', cssVar: '--color-surface-elevated' },
    { name: 'subtle', cssVar: '--color-surface-subtle' },
    { name: 'accent', cssVar: '--color-accent' },
    { name: 'success', cssVar: '--color-success' },
    { name: 'warning', cssVar: '--color-warning' },
    { name: 'danger', cssVar: '--color-danger' },
  ] as const;
</script>

<div class="page">
  <header class="topbar">
    <div class="topbar-inner">
      <div class="brand">
        <div class="brand-mark" aria-hidden="true">
          <Share2 size={15} />
        </div>
        <span class="brand-name">{t('app.name')}</span>
        <Badge variant="accent" size="sm">{t('showcase.badge')}</Badge>
      </div>

      <div class="topbar-controls">
        <div class="segmented" role="group" aria-label={t('theme.label')}>
          <button
            type="button"
            class="seg-btn {theme === 'light' ? 'is-active' : ''}"
            onclick={() => (theme = 'light')}
          >
            <Sun size={13} />
            <span>{t('theme.light')}</span>
          </button>
          <button
            type="button"
            class="seg-btn {theme === 'dark' ? 'is-active' : ''}"
            onclick={() => (theme = 'dark')}
          >
            <Moon size={13} />
            <span>{t('theme.dark')}</span>
          </button>
          <button
            type="button"
            class="seg-btn {theme === 'system' ? 'is-active' : ''}"
            onclick={() => (theme = 'system')}
          >
            <Monitor size={13} />
            <span>{t('theme.system')}</span>
          </button>
        </div>

        <div class="segmented" role="group" aria-label={t('language.label')}>
          <button
            type="button"
            class="seg-btn {$locale === 'ru' ? 'is-active' : ''}"
            onclick={() => switchLocale('ru')}
          >
            <Globe size={13} />
            <span>RU</span>
          </button>
          <button
            type="button"
            class="seg-btn {$locale === 'en' ? 'is-active' : ''}"
            onclick={() => switchLocale('en')}
          >
            <span>EN</span>
          </button>
        </div>
      </div>
    </div>
  </header>

  <main class="container">
    <section class="hero">
      <h1 class="hero-title">{t('showcase.title')}</h1>
      <p class="hero-subtitle">{t('showcase.subtitle')}</p>
    </section>

    <div class="grid">
      <!-- Buttons -->
      <Card padding="lg">
        {#snippet header()}
          <div class="section-head">
            <h2 class="section-title">{t('showcase.sections.buttons')}</h2>
            <span class="section-meta">Button · sm / md / loading / iconOnly</span>
          </div>
        {/snippet}

        <div class="stack-md">
          <div class="row-wrap">
            <Button variant="primary" onclick={() => toast.info(t('showcase.toast.infoMsg'))}>
              <UploadCloud size={15} />
              {t('showcase.buttons.primary')}
            </Button>
            <Button variant="secondary" onclick={() => (dialogOpen = true)}>
              <FolderOpen size={15} />
              {t('showcase.buttons.secondary')}
            </Button>
            <Button variant="ghost">{t('showcase.buttons.ghost')}</Button>
            <Button variant="danger" onclick={() => (dialogOpen = true)}>
              <Trash2 size={15} />
              {t('showcase.buttons.danger')}
            </Button>
          </div>

          <div class="divider"></div>

          <div class="row-wrap">
            <Button variant="primary" size="sm" loading={loadingDemo} onclick={triggerLoading}>
              {loadingDemo ? t('showcase.buttons.loading') : t('showcase.buttons.small')}
            </Button>
            <Button variant="secondary" size="sm" loading>
              {t('showcase.buttons.loading')}
            </Button>
            <Button variant="secondary" size="sm" disabled>{t('common.pause')}</Button>
            <Button variant="secondary" size="md" iconOnly aria-label={t('common.pause')}>
              <Pause size={15} />
            </Button>
            <Button variant="ghost" size="sm" iconOnly aria-label={t('nav.settings')}>
              <Settings size={15} />
            </Button>
            <Button variant="primary" size="sm" iconOnly aria-label={t('rooms.create')}>
              <Plus size={15} />
            </Button>
          </div>
        </div>
      </Card>

      <!-- Badges -->
      <Card padding="lg">
        {#snippet header()}
          <div class="section-head">
            <h2 class="section-title">{t('showcase.sections.badges')}</h2>
            <span class="section-meta">Badge · 5 variants</span>
          </div>
        {/snippet}

        <div class="stack-md">
          <div class="row-wrap">
            <Badge variant="success" dot>{t('network.direct')}</Badge>
            <Badge variant="warning" dot>{t('network.relay')}</Badge>
            <Badge variant="accent" dot>{t('network.mixed')}</Badge>
            <Badge variant="neutral" dot>{t('network.queued')}</Badge>
            <Badge variant="danger" dot>{t('network.offline')}</Badge>
          </div>

          <div class="divider"></div>

          <div class="row-wrap">
            <Badge variant="neutral" size="sm">{t('transfers.peersCount', { count: 6 })}</Badge>
            <Badge variant="accent" size="sm">{t('rooms.onlineCount', { count: 12 })}</Badge>
            <Badge variant="success" size="sm">BLAKE3 OK</Badge>
            <Badge variant="warning" size="sm">64% · 128 MB</Badge>
            <Badge variant="danger" size="sm">DiskFull</Badge>
          </div>
        </div>
      </Card>

      <!-- Progress -->
      <Card padding="lg" class="span-2">
        {#snippet header()}
          <div class="section-head">
            <h2 class="section-title">{t('showcase.sections.progress')}</h2>
            <div class="row-tight">
              <Button variant="ghost" size="sm" onclick={() => stepProgress(-15)}>-15%</Button>
              <Button variant="ghost" size="sm" onclick={() => stepProgress(15)}>+15%</Button>
              <Button
                variant="secondary"
                size="sm"
                iconOnly
                aria-label={transferPaused ? t('common.resume') : t('common.pause')}
                onclick={() => (transferPaused = !transferPaused)}
              >
                {#if transferPaused}
                  <Play size={14} />
                {:else}
                  <Pause size={14} />
                {/if}
              </Button>
            </div>
          </div>
        {/snippet}

        <div class="stack-lg">
          <div class="transfer-row">
            <div class="transfer-top">
              <div class="row-tight">
                <span class="transfer-name">Design_Assets_2026.tar</span>
                <Badge variant={transferPaused ? 'neutral' : 'success'} size="sm" dot>
                  {transferPaused ? t('common.pause') : t('network.direct')}
                </Badge>
              </div>
              <span class="transfer-stats tabular-nums">
                {formatBytes((transferProgress / 100) * 14.8 * 1024 ** 3, $locale)} / {formatBytes(
                  14.8 * 1024 ** 3,
                  $locale,
                )}
              </span>
            </div>
            <Progress
              value={transferProgress}
              tone={transferProgress === 100 ? 'success' : transferPaused ? 'warning' : 'accent'}
              label="Design_Assets_2026.tar"
            />
            <div class="transfer-bottom tabular-nums">
              <span class="metric">
                <ArrowDown size={12} />
                {formatSpeed(transferPaused ? 0 : 84.6 * 1024 * 1024, $locale)}
              </span>
              <span class="metric">
                <ArrowUp size={12} />
                {formatSpeed(12.3 * 1024 * 1024, $locale)}
              </span>
              <span>
                {t('transfers.eta', {
                  eta: formatEta(transferPaused ? null : 142, $locale),
                })}
              </span>
              <span>{t('transfers.peersCount', { count: 4 })}</span>
            </div>
          </div>

          <div class="transfer-row">
            <div class="transfer-top">
              <div class="row-tight">
                <span class="transfer-name">Backup_Photos_RAW/</span>
                <Badge variant="warning" size="sm" dot>{t('network.relay')}</Badge>
              </div>
              <span class="transfer-stats">{t('common.loading')}</span>
            </div>
            <Progress indeterminate size="sm" tone="accent" label="Connecting" />
          </div>
        </div>
      </Card>

      <!-- Inputs & Toggles -->
      <Card padding="lg">
        {#snippet header()}
          <div class="section-head">
            <h2 class="section-title">{t('showcase.sections.inputs')}</h2>
            <span class="section-meta">Input · Toggle</span>
          </div>
        {/snippet}

        <div class="stack-md">
          <Input
            bind:value={nickname}
            label={t('showcase.inputs.nicknameLabel')}
            placeholder={t('showcase.inputs.nicknamePlaceholder')}
            hint={t('showcase.inputs.nicknameHint')}
          >
            {#snippet leading()}
              <Search size={14} />
            {/snippet}
          </Input>

          <Input
            bind:value={inviteCode}
            monospace
            label={t('showcase.inputs.inviteLabel')}
            placeholder={t('showcase.inputs.invitePlaceholder')}
            error={showInviteError ? t('showcase.inputs.inviteError') : undefined}
          >
            {#snippet leading()}
              <KeyRound size={14} />
            {/snippet}
            {#snippet trailing()}
              <Button
                variant="ghost"
                size="sm"
                iconOnly
                aria-label={t('common.copy')}
                onclick={() => toast.info(t('common.copied'))}
              >
                <Copy size={13} />
              </Button>
            {/snippet}
          </Input>

          <div class="row-wrap">
            <Button
              variant="ghost"
              size="sm"
              onclick={() => (showInviteError = !showInviteError)}
            >
              <RefreshCw size={13} />
              {showInviteError ? 'Hide error' : 'Simulate error'}
            </Button>
          </div>

          <div class="divider"></div>

          <div class="stack-sm">
            <Toggle
              bind:checked={autostart}
              label={t('showcase.inputs.autostartTitle')}
              description={t('showcase.inputs.autostartDesc')}
            />
            <Toggle
              bind:checked={keepSeeding}
              label={t('showcase.inputs.seedingTitle')}
              description={t('showcase.inputs.seedingDesc')}
            />
            <Toggle
              bind:checked={useDht}
              label={t('showcase.inputs.dhtTitle')}
              description={t('showcase.inputs.dhtDesc')}
            />
          </div>
        </div>
      </Card>

      <!-- Overlays: Dialog & Toasts -->
      <Card padding="lg">
        {#snippet header()}
          <div class="section-head">
            <h2 class="section-title">{t('showcase.sections.overlays')}</h2>
            <span class="section-meta">Dialog · Toast</span>
          </div>
        {/snippet}

        <div class="stack-md">
          <div class="row-wrap">
            <Button variant="primary" onclick={() => (dialogOpen = true)}>
              {t('showcase.dialog.trigger')}
            </Button>
          </div>

          <div class="divider"></div>

          <div class="row-wrap">
            <Button
              variant="secondary"
              size="sm"
              onclick={() =>
                toast.info(t('showcase.toast.infoMsg'), { title: t('network.direct') })}
            >
              {t('showcase.toast.info')}
            </Button>
            <Button
              variant="secondary"
              size="sm"
              onclick={() => toast.success(t('showcase.toast.successMsg'))}
            >
              {t('showcase.toast.success')}
            </Button>
            <Button
              variant="secondary"
              size="sm"
              onclick={() => toast.warning(t('showcase.toast.warningMsg'))}
            >
              {t('showcase.toast.warning')}
            </Button>
            <Button
              variant="secondary"
              size="sm"
              onclick={() =>
                toast.error(t('showcase.toast.errorMsg'), { title: t('errors.DiskFull') })}
            >
              {t('showcase.toast.error')}
            </Button>
          </div>

          <div class="divider"></div>

          <div class="section-head">
            <h3 class="subsection-title">{t('showcase.sections.formatters')}</h3>
            <span class="section-meta">{$locale.toUpperCase()}</span>
          </div>

          <dl class="format-list tabular-nums">
            <div class="format-item">
              <dt>formatBytes(14.8 GiB)</dt>
              <dd>{formatBytes(14.8 * 1024 ** 3, $locale)}</dd>
            </div>
            <div class="format-item">
              <dt>formatSpeed(84.6 MiB/s)</dt>
              <dd>{formatSpeed(84.6 * 1024 ** 2, $locale)}</dd>
            </div>
            <div class="format-item">
              <dt>formatEta(5415)</dt>
              <dd>{formatEta(5415, $locale)}</dd>
            </div>
            <div class="format-item">
              <dt>formatRelativeTime(-3m)</dt>
              <dd>{formatRelativeTime(now - 3 * 60_000, $locale, now)}</dd>
            </div>
          </dl>
        </div>
      </Card>

      <!-- Empty State -->
      <Card padding="none">
        {#snippet header()}
          <div class="card-head-padded">
            <h2 class="section-title">{t('showcase.sections.emptyState')}</h2>
            <span class="section-meta">EmptyState</span>
          </div>
        {/snippet}

        <EmptyState
          title={t('transfers.emptyTitle')}
          description={t('transfers.emptyDescription')}
        >
          {#snippet icon()}
            <HardDrive size={22} />
          {/snippet}
          {#snippet action()}
            <Button variant="primary" size="sm">
              <UploadCloud size={14} />
              {t('transfers.share')}
            </Button>
            <Button variant="secondary" size="sm">
              {t('transfers.openInvite')}
            </Button>
          {/snippet}
        </EmptyState>
      </Card>

      <!-- Color Tokens -->
      <Card padding="lg">
        {#snippet header()}
          <div class="section-head">
            <h2 class="section-title">{t('showcase.sections.tokens')}</h2>
            <span class="section-meta">tokens.css</span>
          </div>
        {/snippet}

        <div class="swatch-grid">
          {#each tokenSwatches as swatch (swatch.name)}
            <div class="swatch">
              <span class="swatch-chip" style:background-color="var({swatch.cssVar})"></span>
              <span class="swatch-name mono">{swatch.name}</span>
            </div>
          {/each}
        </div>
      </Card>
    </div>
  </main>

  <Dialog
    bind:open={dialogOpen}
    title={t('showcase.dialog.title')}
    description={t('showcase.dialog.description')}
    closeLabel={t('common.close')}
    size="sm"
  >
    <Input
      bind:value={dialogInput}
      monospace
      label={t('showcase.dialog.roomIdLabel')}
    />

    {#snippet footer()}
      <Button variant="secondary" onclick={() => (dialogOpen = false)}>
        {t('common.cancel')}
      </Button>
      <Button
        variant="danger"
        onclick={() => {
          dialogOpen = false;
          toast.warning(t('showcase.buttons.danger'));
        }}
      >
        {t('common.confirm')}
      </Button>
    {/snippet}
  </Dialog>

  <Toast />
</div>

<style>
  .page {
    min-height: 100vh;
    background-color: var(--color-bg);
    color: var(--color-text);
  }

  .topbar {
    position: sticky;
    top: var(--space-0);
    z-index: var(--z-sticky);
    background-color: var(--color-surface);
    border-bottom: var(--border-width) solid var(--color-border);
  }

  .topbar-inner {
    max-width: calc(var(--space-16) * 16.5);
    margin: var(--space-0) auto;
    padding: var(--space-3) var(--space-6);
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-4);
    flex-wrap: wrap;
  }

  .brand {
    display: flex;
    align-items: center;
    gap: var(--space-2-5);
  }

  .brand-mark {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: var(--control-height-sm);
    height: var(--control-height-sm);
    border-radius: var(--radius-md);
    background-color: var(--color-accent);
    color: var(--color-accent-contrast);
  }

  .brand-name {
    font-size: var(--text-md);
    font-weight: var(--weight-semibold);
    letter-spacing: var(--tracking-tight);
  }

  .topbar-controls {
    display: flex;
    align-items: center;
    gap: var(--space-2);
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

  .seg-btn:hover {
    color: var(--color-text);
  }

  .seg-btn.is-active {
    background-color: var(--color-surface);
    color: var(--color-text);
    box-shadow: var(--shadow-xs);
  }

  .container {
    max-width: calc(var(--space-16) * 16.5);
    margin: var(--space-0) auto;
    padding: var(--space-8) var(--space-6) var(--space-12);
    display: flex;
    flex-direction: column;
    gap: var(--space-6);
  }

  .hero {
    display: flex;
    flex-direction: column;
    gap: var(--space-1-5);
  }

  .hero-title {
    font-size: var(--text-2xl);
    font-weight: var(--weight-semibold);
  }

  .hero-subtitle {
    font-size: var(--text-md);
    color: var(--color-text-muted);
    max-width: calc(var(--space-16) * 10);
  }

  .grid {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: var(--space-4);
  }

  .grid :global(.span-2) {
    grid-column: span 2;
  }

  @media (max-width: 820px) {
    .grid {
      grid-template-columns: minmax(0, 1fr);
    }

    .grid :global(.span-2) {
      grid-column: span 1;
    }
  }

  .section-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-3);
  }

  .card-head-padded {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-3);
    padding: var(--space-4) var(--space-6);
  }

  .section-title {
    font-size: var(--text-md);
    font-weight: var(--weight-semibold);
  }

  .subsection-title {
    font-size: var(--text-sm);
    font-weight: var(--weight-semibold);
  }

  .section-meta {
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    color: var(--color-text-subtle);
  }

  .stack-sm {
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
  }

  .stack-md {
    display: flex;
    flex-direction: column;
    gap: var(--space-4);
  }

  .stack-lg {
    display: flex;
    flex-direction: column;
    gap: var(--space-5);
  }

  .row-wrap {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: var(--space-2);
  }

  .row-tight {
    display: flex;
    align-items: center;
    gap: var(--space-2);
  }

  .divider {
    height: var(--border-width);
    background-color: var(--color-border);
  }

  .transfer-row {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
  }

  .transfer-top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-3);
    flex-wrap: wrap;
  }

  .transfer-name {
    font-size: var(--text-sm);
    font-weight: var(--weight-medium);
    color: var(--color-text);
  }

  .transfer-stats {
    font-size: var(--text-xs);
    color: var(--color-text-muted);
  }

  .transfer-bottom {
    display: flex;
    align-items: center;
    gap: var(--space-4);
    flex-wrap: wrap;
    font-size: var(--text-xs);
    color: var(--color-text-muted);
  }

  .metric {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1);
  }

  .format-list {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
  }

  .format-item {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-3);
    font-size: var(--text-xs);
  }

  .format-item dt {
    font-family: var(--font-mono);
    color: var(--color-text-muted);
  }

  .format-item dd {
    font-weight: var(--weight-medium);
    color: var(--color-text);
  }

  .swatch-grid {
    display: grid;
    grid-template-columns: repeat(4, minmax(0, 1fr));
    gap: var(--space-3);
  }

  .swatch {
    display: flex;
    flex-direction: column;
    gap: var(--space-1-5);
  }

  .swatch-chip {
    height: var(--space-10);
    border-radius: var(--radius-md);
    border: var(--border-width) solid var(--color-border-strong);
  }

  .swatch-name {
    font-size: var(--text-xs);
    color: var(--color-text-muted);
  }
</style>
