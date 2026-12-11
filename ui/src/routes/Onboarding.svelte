<script lang="ts">
  import { onMount } from 'svelte';
  import { ArrowRight, FolderOpen, Globe, Share2 } from 'lucide-svelte';
  import { Button, Card, Input, toast } from '$lib/ui';
  import type { LanguageCode } from '$lib/api';
  import { pickTargetDirectory } from '$lib/dialogs';
  import { notifyError } from '$lib/errors';
  import { setLocale, t } from '$lib/i18n';
  import {
    NICKNAME_MAX_LEN,
    parseServerSettingsError,
    validateNickname,
  } from '$lib/settingsForm';
  import {
    identity,
    identityLoaded,
    initIdentityStore,
    saveSettings,
    setNickname,
    settings,
  } from '$lib/stores/settings';

  let nickname = $state($identity.nickname);
  let downloadDir = $state($settings.download_dir);
  let selectedLanguage = $state<LanguageCode>($settings.language);
  let hydratedIdentity = $state($identityLoaded);
  let nicknameError = $state<string | null>(null);
  let downloadDirError = $state<string | null>(null);
  let submitting = $state(false);

  // Подставляем начальный ник из ОС, когда загрузится identity
  $effect(() => {
    if (!hydratedIdentity && $identityLoaded) {
      if (!nickname.trim() && $identity.nickname) {
        nickname = $identity.nickname;
      }
      hydratedIdentity = true;
    }
  });

  // Подставляем папку загрузок по умолчанию, если поле ещё пусто
  $effect(() => {
    if (!downloadDir && $settings.download_dir) {
      downloadDir = $settings.download_dir;
    }
  });

  onMount(() => {
    if (!$identityLoaded) {
      void initIdentityStore();
    }
  });

  function switchLanguage(next: LanguageCode) {
    selectedLanguage = next;
    setLocale(next);
    if (typeof document !== 'undefined') {
      document.documentElement.lang = next;
    }
  }

  async function handlePickFolder() {
    try {
      const picked = await pickTargetDirectory(downloadDir || undefined);
      if (picked) {
        downloadDir = picked;
        downloadDirError = null;
      }
    } catch (err) {
      notifyError(err);
    }
  }

  async function handleSubmit(event: SubmitEvent) {
    event.preventDefault();

    const nickRes = validateNickname(nickname);
    if (!nickRes.ok) {
      if (nickRes.error === 'empty') {
        nicknameError = t('settings.errors.nicknameEmpty');
      } else if (nickRes.error === 'tooLong') {
        nicknameError = t('settings.errors.nicknameTooLong');
      } else {
        nicknameError = t('settings.errors.nicknameControlChars');
      }
    } else {
      nicknameError = null;
    }

    const trimmedDir = downloadDir.trim();
    downloadDirError = trimmedDir.length === 0 ? t('settings.errors.downloadDirEmpty') : null;

    if (!nickRes.ok || trimmedDir.length === 0) {
      return;
    }

    submitting = true;
    try {
      await setNickname(nickRes.value);
      await saveSettings({
        ...$settings,
        download_dir: trimmedDir,
        language: selectedLanguage,
        onboarded: true,
      });
    } catch (err) {
      const parsed = parseServerSettingsError(err);
      if (parsed) {
        if (parsed.field === 'nickname') {
          nicknameError = parsed.message;
        } else if (parsed.field === 'download_dir') {
          downloadDirError = parsed.message;
        }
        toast.error(parsed.message);
      } else {
        notifyError(err);
      }
    } finally {
      submitting = false;
    }
  }
</script>

<div class="onboarding-screen" role="dialog" aria-modal="true" aria-labelledby="onboarding-title">
  <div class="onboarding-wrap">
    <Card padding="lg" elevated>
      <div class="onboarding-body">
        <div class="top-row">
          <div class="brand">
            <div class="brand-mark" aria-hidden="true">
              <Share2 size={16} />
            </div>
            <span class="brand-name">{t('app.name')}</span>
          </div>

          <div class="segmented" role="group" aria-label={t('language.label')}>
            <button
              type="button"
              class="seg-btn {selectedLanguage === 'ru' ? 'is-active' : ''}"
              aria-pressed={selectedLanguage === 'ru'}
              onclick={() => switchLanguage('ru')}
            >
              <Globe size={12} />
              <span>RU</span>
            </button>
            <button
              type="button"
              class="seg-btn {selectedLanguage === 'en' ? 'is-active' : ''}"
              aria-pressed={selectedLanguage === 'en'}
              onclick={() => switchLanguage('en')}
            >
              <span>EN</span>
            </button>
          </div>
        </div>

        <div class="intro">
          <h1 id="onboarding-title" class="title">{t('onboarding.title')}</h1>
          <p class="subtitle">{t('onboarding.subtitle')}</p>
        </div>

        <form class="form" onsubmit={handleSubmit} novalidate>
          <Input
            label={t('onboarding.nicknameLabel')}
            placeholder={t('onboarding.nicknamePlaceholder')}
            hint={t('onboarding.nicknameHint')}
            error={nicknameError ?? undefined}
            maxlength={NICKNAME_MAX_LEN}
            disabled={submitting}
            bind:value={nickname}
            oninput={() => {
              if (nicknameError) nicknameError = null;
            }}
          />

          <div class="dir-row">
            <div class="dir-input">
              <Input
                label={t('onboarding.downloadDirLabel')}
                placeholder={t('onboarding.downloadDirPlaceholder')}
                hint={t('onboarding.downloadDirHint')}
                error={downloadDirError ?? undefined}
                monospace
                disabled={submitting}
                bind:value={downloadDir}
                oninput={() => {
                  if (downloadDirError) downloadDirError = null;
                }}
              />
            </div>
            <div class="dir-btn">
              <Button variant="secondary" disabled={submitting} onclick={handlePickFolder}>
                <FolderOpen size={15} />
                {t('onboarding.browse')}
              </Button>
            </div>
          </div>

          <div class="actions">
            <Button type="submit" variant="primary" loading={submitting} class="start-btn">
              {submitting ? t('onboarding.starting') : t('onboarding.start')}
              {#if !submitting}
                <ArrowRight size={15} />
              {/if}
            </Button>
          </div>
        </form>
      </div>
    </Card>
  </div>
</div>

<style>
  .onboarding-screen {
    position: fixed;
    inset: var(--space-0);
    z-index: var(--z-dialog);
    display: flex;
    align-items: center;
    justify-content: center;
    padding: var(--space-6);
    background-color: var(--color-bg);
    overflow-y: auto;
  }

  .onboarding-wrap {
    width: 100%;
    max-width: 520px;
  }

  .onboarding-body {
    display: flex;
    flex-direction: column;
    gap: var(--space-5);
  }

  .top-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-3);
  }

  .brand {
    display: inline-flex;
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
    color: var(--color-text);
  }

  .segmented {
    display: inline-flex;
    align-items: center;
    padding: var(--space-0-5);
    border-radius: var(--radius-md);
    background-color: var(--color-surface-subtle);
    border: var(--border-width) solid var(--color-border);
    gap: var(--space-0-5);
  }

  .seg-btn {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1);
    height: calc(var(--control-height-sm) - var(--space-1));
    padding: var(--space-0) var(--space-2);
    border-radius: var(--radius-sm);
    font-size: var(--text-xs);
    font-weight: var(--weight-medium);
    color: var(--color-text-muted);
    transition:
      background-color var(--duration-fast) var(--ease-standard),
      color var(--duration-fast) var(--ease-standard);
  }

  .seg-btn:hover {
    color: var(--color-text);
  }

  .seg-btn.is-active {
    background-color: var(--color-surface);
    color: var(--color-text);
    box-shadow: var(--shadow-xs);
  }

  .intro {
    display: flex;
    flex-direction: column;
    gap: var(--space-1-5);
  }

  .title {
    font-size: var(--text-xl);
    font-weight: var(--weight-semibold);
    letter-spacing: var(--tracking-tight);
    color: var(--color-text);
  }

  .subtitle {
    font-size: var(--text-sm);
    color: var(--color-text-muted);
    line-height: var(--leading-normal);
  }

  .form {
    display: flex;
    flex-direction: column;
    gap: var(--space-4);
  }

  .dir-row {
    display: flex;
    align-items: flex-start;
    gap: var(--space-2);
  }

  .dir-input {
    flex: 1;
    min-width: 0;
  }

  .dir-btn {
    padding-top: calc(var(--text-sm) * var(--leading-tight) + var(--space-1-5));
    flex-shrink: 0;
  }

  .actions {
    display: flex;
    justify-content: flex-end;
    padding-top: var(--space-2);
  }

  :global(.start-btn) {
    min-width: 140px;
  }

  @media (max-width: 560px) {
    .dir-row {
      flex-direction: column;
      align-items: stretch;
    }

    .dir-btn {
      padding-top: var(--space-0);
    }

    .actions {
      justify-content: stretch;
    }

    :global(.start-btn) {
      width: 100%;
    }
  }
</style>
