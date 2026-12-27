<script lang="ts">
  import { onMount } from 'svelte';
  import { Toast } from '$lib/ui';
  import Sidebar, { type AppRoute } from '$lib/Sidebar.svelte';
  import Transfers from './routes/Transfers.svelte';
  import Rooms from './routes/Rooms.svelte';
  import Friends from './routes/Friends.svelte';
  import SettingsView from './routes/Settings.svelte';
  import Onboarding from './routes/Onboarding.svelte';
  import ShareDialog from './routes/ShareDialog.svelte';
  import OpenInviteDialog from './routes/OpenInviteDialog.svelte';
  import Showcase from './routes/Showcase.svelte';
  import { api, events, type UnlistenFn } from '$lib/api';
  import { initNetStore } from '$lib/stores/net';
  import { initRoomsStore } from '$lib/stores/rooms';
  import { initFriendsStore } from '$lib/stores/friends';
  import {
    applyThemeToDocument,
    initIdentityStore,
    initSettingsStore,
    settings,
    settingsLoaded,
  } from '$lib/stores/settings';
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
    void initIdentityStore();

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

    void initFriendsStore()
      .then((unlisten) => {
        if (destroyed) {
          unlisten();
        } else {
          cleanups.push(unlisten);
        }
      })
      .catch(() => {});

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
    {:else if activeRoute === 'friends'}
      <Friends />
    {:else if activeRoute === 'settings'}
      <SettingsView />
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

  {#if $settingsLoaded && !$settings.onboarded}
    <Onboarding />
  {/if}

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
</style>
