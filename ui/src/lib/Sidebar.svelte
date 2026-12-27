<script lang="ts">
  import {
    ArrowLeftRight,
    MessageSquare,
    Palette,
    Radio,
    Settings,
    Share2,
    UserRound,
    WifiOff,
  } from 'lucide-svelte';
  import { t } from '$lib/i18n';
  import { netStatus } from '$lib/stores/net';
  import { totalUnreadFriends } from '$lib/stores/friends';
  import { totalUnreadRooms } from '$lib/stores/rooms';
  import { activeTransferCount } from '$lib/stores/transfers';

  export type AppRoute = 'transfers' | 'rooms' | 'friends' | 'settings' | 'showcase';

  export interface SidebarProps {
    activeRoute: AppRoute;
  }

  let { activeRoute = $bindable<AppRoute>('transfers') }: SidebarProps = $props();

  const isDev = import.meta.env.DEV;

  function formatRelayHost(url: string | null): string | null {
    if (!url) return null;
    try {
      const parsed = new URL(url);
      return parsed.host.replace(/\.$/, '');
    } catch {
      return url.replace(/^https?:\/\//, '').replace(/[/.]+$/, '');
    }
  }

  const relayLabel = $derived.by(() => {
    const net = $netStatus;
    if (!net.online) {
      return t('network.offline');
    }
    if (net.relay_url) {
      return formatRelayHost(net.relay_url) ?? t('network.relayCustom');
    }
    if (net.home_relay) {
      return formatRelayHost(net.home_relay) ?? t('network.relayPublic');
    }
    return t('network.directAddrs', { count: net.direct_addrs_count });
  });

  const relayTooltip = $derived.by(() => {
    const net = $netStatus;
    const parts: string[] = [net.online ? t('network.online') : t('network.offline')];
    if (net.relay_url) {
      parts.push(`${t('network.relayCustom')}: ${net.relay_url}`);
    } else if (net.home_relay) {
      parts.push(`${t('network.relay')}: ${net.home_relay}`);
    }
    if (net.direct_addrs_count > 0) {
      parts.push(t('network.directAddrs', { count: net.direct_addrs_count }));
    }
    return parts.join(' · ');
  });
</script>

<aside class="sidebar" aria-label={t('app.name')}>
  <div class="brand">
    <div class="brand-mark" aria-hidden="true">
      <Share2 size={15} />
    </div>
    <span class="brand-name">{t('app.name')}</span>
  </div>

  <nav class="nav">
    <button
      type="button"
      class="nav-item {activeRoute === 'transfers' ? 'is-active' : ''}"
      aria-current={activeRoute === 'transfers' ? 'page' : undefined}
      onclick={() => (activeRoute = 'transfers')}
    >
      <span class="nav-icon" aria-hidden="true">
        <ArrowLeftRight size={16} />
      </span>
      <span class="nav-label">{t('nav.transfers')}</span>
      {#if $activeTransferCount > 0}
        <span class="nav-count tabular-nums">{$activeTransferCount}</span>
      {/if}
    </button>

    <button
      type="button"
      class="nav-item {activeRoute === 'rooms' ? 'is-active' : ''}"
      aria-current={activeRoute === 'rooms' ? 'page' : undefined}
      onclick={() => (activeRoute = 'rooms')}
    >
      <span class="nav-icon" aria-hidden="true">
        <MessageSquare size={16} />
      </span>
      <span class="nav-label">{t('nav.rooms')}</span>
      {#if $totalUnreadRooms > 0}
        <span class="nav-count tabular-nums">{$totalUnreadRooms}</span>
      {/if}
    </button>

    <button
      type="button"
      class="nav-item {activeRoute === 'friends' ? 'is-active' : ''}"
      aria-current={activeRoute === 'friends' ? 'page' : undefined}
      onclick={() => (activeRoute = 'friends')}
    >
      <span class="nav-icon" aria-hidden="true">
        <UserRound size={16} />
      </span>
      <span class="nav-label">{t('nav.friends')}</span>
      {#if $totalUnreadFriends > 0}
        <span class="nav-count tabular-nums">{$totalUnreadFriends}</span>
      {/if}
    </button>

    <button
      type="button"
      class="nav-item {activeRoute === 'settings' ? 'is-active' : ''}"
      aria-current={activeRoute === 'settings' ? 'page' : undefined}
      onclick={() => (activeRoute = 'settings')}
    >
      <span class="nav-icon" aria-hidden="true">
        <Settings size={16} />
      </span>
      <span class="nav-label">{t('nav.settings')}</span>
    </button>

    {#if isDev}
      <div class="nav-divider" role="separator"></div>
      <button
        type="button"
        class="nav-item {activeRoute === 'showcase' ? 'is-active' : ''}"
        aria-current={activeRoute === 'showcase' ? 'page' : undefined}
        onclick={() => (activeRoute = 'showcase')}
      >
        <span class="nav-icon" aria-hidden="true">
          <Palette size={16} />
        </span>
        <span class="nav-label">{t('nav.showcase')}</span>
      </button>
    {/if}
  </nav>

  <div class="footer">
    <div class="net-card" title={relayTooltip}>
      <div class="net-head">
        <span
          class="net-dot {$netStatus.online ? 'is-online' : 'is-offline'}"
          aria-hidden="true"
        ></span>
        <span class="net-state">
          {$netStatus.online ? t('network.online') : t('network.offline')}
        </span>
        <span class="net-icon" aria-hidden="true">
          {#if $netStatus.online}
            <Radio size={13} />
          {:else}
            <WifiOff size={13} />
          {/if}
        </span>
      </div>
      <div class="net-sub">
        <span class="net-relay mono">{relayLabel}</span>
      </div>
    </div>
  </div>
</aside>

<style>
  .sidebar {
    width: calc(var(--space-16) * 3.5);
    flex-shrink: 0;
    height: 100%;
    display: flex;
    flex-direction: column;
    background-color: var(--color-surface);
    border-right: var(--border-width) solid var(--color-border);
    padding: var(--space-4) var(--space-3);
    user-select: none;
  }

  .brand {
    display: flex;
    align-items: center;
    gap: var(--space-2-5);
    padding: var(--space-1) var(--space-2) var(--space-5);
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
    flex-shrink: 0;
  }

  .brand-name {
    font-size: var(--text-md);
    font-weight: var(--weight-semibold);
    letter-spacing: var(--tracking-tight);
    color: var(--color-text);
  }

  .nav {
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
    flex: 1;
  }

  .nav-item {
    display: flex;
    align-items: center;
    gap: var(--space-2-5);
    width: 100%;
    height: var(--control-height-md);
    padding: var(--space-0) var(--space-2-5);
    border-radius: var(--radius-md);
    color: var(--color-text-muted);
    font-size: var(--text-sm);
    font-weight: var(--weight-medium);
    text-align: left;
    transition:
      background-color var(--duration-fast) var(--ease-standard),
      color var(--duration-fast) var(--ease-standard);
  }

  .nav-item:hover {
    background-color: var(--color-surface-subtle);
    color: var(--color-text);
  }

  .nav-item.is-active {
    background-color: var(--color-accent-subtle);
    color: var(--color-accent);
  }

  .nav-icon {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    flex-shrink: 0;
  }

  .nav-label {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .nav-count {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    min-width: var(--space-5);
    height: var(--space-5);
    padding: var(--space-0) var(--space-1-5);
    border-radius: var(--radius-full);
    background-color: var(--color-surface-subtle);
    color: var(--color-text-muted);
    font-size: var(--text-xs);
    font-weight: var(--weight-semibold);
  }

  .nav-item.is-active .nav-count {
    background-color: var(--color-accent);
    color: var(--color-accent-contrast);
  }

  .nav-divider {
    height: var(--border-width);
    background-color: var(--color-border);
    margin: var(--space-2) var(--space-2);
  }

  .footer {
    margin-top: auto;
    padding-top: var(--space-3);
    border-top: var(--border-width) solid var(--color-border);
  }

  .net-card {
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
    padding: var(--space-2-5) var(--space-3);
    border-radius: var(--radius-md);
    background-color: var(--color-surface-subtle);
    border: var(--border-width) solid var(--color-border);
  }

  .net-head {
    display: flex;
    align-items: center;
    gap: var(--space-2);
  }

  .net-dot {
    width: var(--space-2);
    height: var(--space-2);
    border-radius: var(--radius-full);
    flex-shrink: 0;
  }

  .net-dot.is-online {
    background-color: var(--color-success);
  }

  .net-dot.is-offline {
    background-color: var(--color-danger);
  }

  .net-state {
    flex: 1;
    font-size: var(--text-xs);
    font-weight: var(--weight-semibold);
    color: var(--color-text);
  }

  .net-icon {
    display: inline-flex;
    color: var(--color-text-subtle);
  }

  .net-sub {
    display: flex;
    align-items: center;
    min-width: 0;
  }

  .net-relay {
    font-size: var(--text-xs);
    color: var(--color-text-muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
</style>
