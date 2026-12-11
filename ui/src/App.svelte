<script lang="ts">
  import { onMount } from 'svelte';
  import { Settings } from 'lucide-svelte';
  import { EmptyState, Toast } from '$lib/ui';
  import Sidebar, { type AppRoute } from '$lib/Sidebar.svelte';
  import Transfers from './routes/Transfers.svelte';
  import Rooms from './routes/Rooms.svelte';
  import ShareDialog from './routes/ShareDialog.svelte';
  import OpenInviteDialog from './routes/OpenInviteDialog.svelte';
  import Showcase from './routes/Showcase.svelte';
  import { api, events, type UnlistenFn } from '$lib/api';
  import { t } from '$lib/i18n';
  import { initNetStore } from '$lib/stores/net';
  import { initRoomsStore } from '$lib/stores/rooms';
  import { applyThemeToDocument, initSettingsStore, settings } from '$lib/stores/settings';
  import { initTransfersStore } from '$lib/stores/transfers';

  const isDev = import.meta.env.DEV;

  let activeRoute = $state<AppRoute>('transfers');
  let shareDialogOpen = $state(false);
  let shareInitialPath = $state<string | null>(null);
  let inviteDialogOpen = $state(false);
  let inviteInitialText = $state<string | null>(null);

  $effect(() => {
    applyThemeToDocument($settings.theme);
  });

  function openShareDialog(initialPath?: string) {
    shareInitialPath = initialPath ?? null;
    shareDialogOpen = true;
  }

  function openInviteDialog(initialText?: string) {
    inviteInitialText = initialText ?? null;
    inviteDialogOpen = true;
  }

  onMount(() => {
    const cleanups: UnlistenFn[] = [];
    let destroyed = false;

    void initSettingsStore();

    void initNetStore().then((unlisten) => {
      if (destroyed) {
        unlisten();
      } else {
        cleanups.push(unlisten);
      }
    });

    void initTransfersStore().then((unlisten) => {
      if (destroyed) {
        unlisten();
      } else {
        cleanups.push(unlisten);
      }
    });

    void initRoomsStore().then((unlisten) => {
      if (destroyed) {
        unlisten();
      } else {
        cleanups.push(unlisten);
      }
    });

    void events
      .onOpenInvite(({ text }) => {
        activeRoute = 'transfers';
        openInviteDialog(text);
      })
      .then((unlisten) => {
        if (destroyed) {
          unlisten();
        } else {
          cleanups.push(unlisten);
        }
        return api.appPendingInvite();
      })
      .then((text) => {
        if (text && !destroyed) {
          activeRoute = 'transfers';
          openInviteDialog(text);
        }
      })
      .catch(() => {});

    return () => {
      destroyed = true;
      for (const unlisten of cleanups) {
        unlisten();
      }
    };
  });
</script>

<div class="app-shell">
  <Sidebar bind:activeRoute />

  <main class="app-main">
    {#if activeRoute === 'transfers'}
      <Transfers onOpenShare={openShareDialog} onOpenInvite={openInviteDialog} />
    {:else if activeRoute === 'rooms'}
      <Rooms />
    {:else if activeRoute === 'settings'}
      <div class="placeholder-page">
        <EmptyState title={t('settings.emptyTitle')} description={t('settings.emptyDescription')}>
          {#snippet icon()}
            <Settings size={22} />
          {/snippet}
        </EmptyState>
      </div>
    {:else if activeRoute === 'showcase' && isDev}
      <Showcase />
    {/if}
  </main>

  <ShareDialog
    bind:open={shareDialogOpen}
    initialPath={shareInitialPath}
    onclose={() => (shareInitialPath = null)}
  />

  <OpenInviteDialog
    bind:open={inviteDialogOpen}
    initialText={inviteInitialText}
    onclose={() => (inviteInitialText = null)}
  />

  <Toast />
</div>

<style>
  .app-shell {
    display: flex;
    height: 100vh;
    width: 100%;
    overflow: hidden;
    background-color: var(--color-bg);
    color: var(--color-text);
  }

  .app-main {
    flex: 1;
    min-width: 0;
    height: 100%;
    overflow-y: auto;
    display: flex;
    flex-direction: column;
  }

  .placeholder-page {
    flex: 1;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: var(--space-8);
  }
</style>
