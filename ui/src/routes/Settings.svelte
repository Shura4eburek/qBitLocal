<script lang="ts">
  import { onMount } from 'svelte';
  import { getVersion } from '@tauri-apps/api/app';
  import {
    AlertTriangle,
    Check,
    Copy,
    Download,
    FolderOpen,
    Globe,
    Info,
    Monitor,
    Moon,
    Network,
    RefreshCw,
    RotateCcw,
    Save,
    Sliders,
    Sun,
  } from 'lucide-svelte';
  import { Badge, Button, Card, Input, Toggle, toast } from '$lib/ui';
  import { api, events, isTauri, type LanguageCode, type ThemeMode, type UpdateInfo } from '$lib/api';
  import { copyTextToClipboard, pickTargetDirectory } from '$lib/dialogs';
  import { notifyError } from '$lib/errors';
  import { t } from '$lib/i18n';
  import {
    IDLE_DISCONNECT_MAX,
    IDLE_DISCONNECT_MIN,
    MAX_CONNECTIONS_MAX,
    MAX_CONNECTIONS_MIN,
    MAX_PEERS_PER_SHARE_MAX,
    MAX_PEERS_PER_SHARE_MIN,
    hasFormChanges,
    parseServerSettingsError,
    settingsToFormDraft,
    toggleRateLimitUnlimited,
    validateSettingsForm,
    type SettingsFieldErrorCodes,
    type SettingsFieldKey,
    type SettingsFormDraft,
  } from '$lib/settingsForm';
  import {
    identity,
    identityLoaded,
    initIdentityStore,
    refreshRestartRequired,
    restartApp,
    restartRequired,
    saveSettings,
    setNickname,
    settings,
    settingsLoaded,
  } from '$lib/stores/settings';

  let draft = $state<SettingsFormDraft>(settingsToFormDraft($settings, $identity.nickname));
  let hydrated = $state(false);
  let fieldErrors = $state<Partial<Record<SettingsFieldKey, string>>>({});
  let saving = $state(false);
  let restarting = $state(false);
  let update = $state<UpdateInfo | null>(null);
  let updateChecked = $state(false);
  let updateChecking = $state(false);
  let updatePercent = $state<number | null>(null);
  let appVersion = $state('0.1.0');
  let copiedEndpoint = $state(false);
  let copyTimer: ReturnType<typeof setTimeout> | null = null;

  const isDirty = $derived(hasFormChanges(draft, $settings, $identity.nickname));

  // Заполняем черновик формы, как только загрузятся настройки и профиль
  $effect(() => {
    if (!hydrated && $settingsLoaded && $identityLoaded) {
      draft = settingsToFormDraft($settings, $identity.nickname);
      hydrated = true;
    }
  });

  onMount(() => {
    let active = true;

    if (!$identityLoaded) {
      void initIdentityStore();
    }
    void refreshRestartRequired();
    if (isTauri()) void checkUpdate(false);

    if (isTauri()) {
      void getVersion()
        .then((version) => {
          if (active && version) {
            appVersion = version;
          }
        })
        .catch(() => {
          if (active) {
            appVersion = '0.1.0';
          }
        });
    }

    return () => {
      active = false;
      if (copyTimer) {
        clearTimeout(copyTimer);
        copyTimer = null;
      }
    };
  });

  function clearFieldError(key: SettingsFieldKey) {
    if (fieldErrors[key]) {
      const next = { ...fieldErrors };
      delete next[key];
      fieldErrors = next;
    }
  }

  function localizeErrors(codes: SettingsFieldErrorCodes): Partial<Record<SettingsFieldKey, string>> {
    const out: Partial<Record<SettingsFieldKey, string>> = {};

    if (codes.nickname === 'empty') {
      out.nickname = t('settings.errors.nicknameEmpty');
    } else if (codes.nickname === 'tooLong') {
      out.nickname = t('settings.errors.nicknameTooLong');
    } else if (codes.nickname === 'controlChars') {
      out.nickname = t('settings.errors.nicknameControlChars');
    }

    if (codes.download_dir === 'empty') {
      out.download_dir = t('settings.errors.downloadDirEmpty');
    }

    const mapRateError = (code: SettingsFieldErrorCodes['download_limit_kbps']) => {
      if (code === 'empty') return t('settings.errors.rateLimitEmpty');
      if (code === 'notInteger') return t('settings.errors.rateLimitNotInteger');
      if (code === 'mustBePositive') return t('settings.errors.rateLimitMustBePositive');
      return undefined;
    };

    const dlErr = mapRateError(codes.download_limit_kbps);
    if (dlErr) out.download_limit_kbps = dlErr;

    const ulErr = mapRateError(codes.upload_limit_kbps);
    if (ulErr) out.upload_limit_kbps = ulErr;

    const mapIntError = (
      code: SettingsFieldErrorCodes['max_connections_total'],
      min: number,
      max: number,
    ) => {
      if (code === 'empty') return t('settings.errors.intEmpty');
      if (code === 'notInteger') return t('settings.errors.intNotInteger');
      if (code === 'outOfRange') return t('settings.errors.intOutOfRange', { min, max });
      return undefined;
    };

    const maxConnErr = mapIntError(
      codes.max_connections_total,
      MAX_CONNECTIONS_MIN,
      MAX_CONNECTIONS_MAX,
    );
    if (maxConnErr) out.max_connections_total = maxConnErr;

    const maxPeersErr = mapIntError(
      codes.max_peers_per_share,
      MAX_PEERS_PER_SHARE_MIN,
      MAX_PEERS_PER_SHARE_MAX,
    );
    if (maxPeersErr) out.max_peers_per_share = maxPeersErr;

    const idleErr = mapIntError(
      codes.idle_disconnect_min,
      IDLE_DISCONNECT_MIN,
      IDLE_DISCONNECT_MAX,
    );
    if (idleErr) out.idle_disconnect_min = idleErr;

    if (codes.relay_url === 'invalidScheme') {
      out.relay_url = t('settings.errors.relayInvalidScheme');
    } else if (codes.relay_url === 'invalidUrl') {
      out.relay_url = t('settings.errors.relayInvalidUrl');
    }

    return out;
  }

  function handleLanguageSelect(lang: LanguageCode) {
    draft.language = lang;
  }

  function handleThemeSelect(theme: ThemeMode) {
    draft.theme = theme;
  }

  async function handlePickDownloadDir() {
    try {
      const picked = await pickTargetDirectory(draft.download_dir || undefined);
      if (picked) {
        draft.download_dir = picked;
        clearFieldError('download_dir');
      }
    } catch (err) {
      notifyError(err);
    }
  }

  function handleDownloadUnlimitedToggle(nextUnlimited: boolean) {
    draft.downloadLimit = toggleRateLimitUnlimited(draft.downloadLimit, nextUnlimited);
    clearFieldError('download_limit_kbps');
  }

  function handleUploadUnlimitedToggle(nextUnlimited: boolean) {
    draft.uploadLimit = toggleRateLimitUnlimited(draft.uploadLimit, nextUnlimited);
    clearFieldError('upload_limit_kbps');
  }

  function handleReset() {
    draft = settingsToFormDraft($settings, $identity.nickname);
    fieldErrors = {};
  }

  async function handleSave(event: SubmitEvent) {
    event.preventDefault();

    const validation = validateSettingsForm(draft, $settings);
    if (!validation.ok) {
      fieldErrors = localizeErrors(validation.errors);
      toast.error(t('settings.validationErrorToast'));
      return;
    }

    fieldErrors = {};
    saving = true;

    try {
      let savedNickname = $identity.nickname;
      if (validation.nickname !== $identity.nickname) {
        const updatedIdentity = await setNickname(validation.nickname);
        savedNickname = updatedIdentity.nickname;
      }

      const saved = await saveSettings(validation.settings);
      draft = settingsToFormDraft(saved, savedNickname);
      toast.success(t('settings.savedToast'));
    } catch (err) {
      const parsed = parseServerSettingsError(err);
      if (parsed) {
        if (parsed.field) {
          fieldErrors = { ...fieldErrors, [parsed.field]: parsed.message };
        }
        toast.error(parsed.message);
      } else {
        notifyError(err);
      }
    } finally {
      saving = false;
    }
  }

  async function checkUpdate(manual: boolean) {
    updateChecking = true;
    try {
      update = await api.updateCheck();
      updateChecked = true;
    } catch (err) {
      if (manual) toast.error(t('settings.about.updateFailed'));
      else console.warn('update check failed', err);
    } finally {
      updateChecking = false;
    }
  }

  async function installUpdate() {
    updatePercent = 0;
    const unlisten = await events.onUpdateProgress(([done, total]) => {
      updatePercent = total ? Math.min(100, Math.floor((done / total) * 100)) : null;
    });
    try {
      await api.updateInstall();
    } catch (err) {
      notifyError(err);
      updatePercent = null;
    } finally {
      unlisten();
    }
  }

  async function handleRestart() {
    restarting = true;
    try {
      await restartApp();
      if (!isTauri()) {
        toast.info(t('settings.restartBanner.restartedToast'));
      }
    } catch (err) {
      notifyError(err);
    } finally {
      restarting = false;
    }
  }

  async function handleCopyEndpointId() {
    const endpointId = $identity.endpoint_id;
    if (!endpointId) return;
    try {
      await copyTextToClipboard(endpointId);
      copiedEndpoint = true;
      toast.success(t('settings.about.endpointIdCopied'));
      if (copyTimer) clearTimeout(copyTimer);
      copyTimer = setTimeout(() => {
        copiedEndpoint = false;
        copyTimer = null;
      }, 2000);
    } catch (err) {
      notifyError(err);
    }
  }
</script>

<div class="settings-page">
  <header class="page-header">
    <div class="header-left">
      <h1 class="page-title">{t('settings.title')}</h1>
      {#if isDirty}
        <Badge variant="accent" size="sm" dot>{t('settings.unsavedChanges')}</Badge>
      {/if}
    </div>

    <div class="header-actions">
      <Button variant="secondary" disabled={!isDirty || saving} onclick={handleReset}>
        <RotateCcw size={14} />
        {t('settings.reset')}
      </Button>
      <Button type="submit" form="settings-form" variant="primary" loading={saving}>
        <Save size={14} />
        {t('common.save')}
      </Button>
    </div>
  </header>

  <div class="content">
    <div class="settings-container">
      {#if $restartRequired}
        <div class="restart-banner" role="status">
          <div class="restart-icon" aria-hidden="true">
            <AlertTriangle size={18} />
          </div>
          <div class="restart-text">
            <p class="restart-title">{t('settings.restartBanner.title')}</p>
            <p class="restart-desc">{t('settings.restartBanner.description')}</p>
          </div>
          <Button
            variant="primary"
            size="sm"
            loading={restarting}
            onclick={handleRestart}
          >
            <RefreshCw size={13} />
            {restarting
              ? t('settings.restartBanner.restarting')
              : t('settings.restartBanner.action')}
          </Button>
        </div>
      {/if}

      <form id="settings-form" class="sections-stack" onsubmit={handleSave} novalidate>
        <!-- Общие -->
        <Card padding="lg">
          {#snippet header()}
            <div class="section-head">
              <span class="section-icon" aria-hidden="true">
                <Sliders size={16} />
              </span>
              <div class="section-head-text">
                <h2 class="section-title">{t('settings.sections.general')}</h2>
                <p class="section-desc">{t('settings.sections.generalDesc')}</p>
              </div>
            </div>
          {/snippet}

          <div class="section-body">
            <Input
              label={t('settings.general.nicknameLabel')}
              placeholder={t('settings.general.nicknamePlaceholder')}
              hint={t('settings.general.nicknameHint')}
              error={fieldErrors.nickname}
              maxlength={32}
              bind:value={draft.nickname}
              oninput={() => clearFieldError('nickname')}
            />

            <div class="two-col">
              <div class="control-group">
                <span class="field-label">{t('settings.general.languageLabel')}</span>
                <div class="segmented" role="group" aria-label={t('settings.general.languageLabel')}>
                  <button
                    type="button"
                    class="seg-btn {draft.language === 'ru' ? 'is-active' : ''}"
                    aria-pressed={draft.language === 'ru'}
                    onclick={() => handleLanguageSelect('ru')}
                  >
                    <Globe size={13} />
                    <span>{t('language.ru')}</span>
                  </button>
                  <button
                    type="button"
                    class="seg-btn {draft.language === 'en' ? 'is-active' : ''}"
                    aria-pressed={draft.language === 'en'}
                    onclick={() => handleLanguageSelect('en')}
                  >
                    <span>{t('language.en')}</span>
                  </button>
                </div>
              </div>

              <div class="control-group">
                <span class="field-label">{t('settings.general.themeLabel')}</span>
                <div class="segmented" role="group" aria-label={t('settings.general.themeLabel')}>
                  <button
                    type="button"
                    class="seg-btn {draft.theme === 'system' ? 'is-active' : ''}"
                    aria-pressed={draft.theme === 'system'}
                    onclick={() => handleThemeSelect('system')}
                  >
                    <Monitor size={13} />
                    <span>{t('theme.system')}</span>
                  </button>
                  <button
                    type="button"
                    class="seg-btn {draft.theme === 'light' ? 'is-active' : ''}"
                    aria-pressed={draft.theme === 'light'}
                    onclick={() => handleThemeSelect('light')}
                  >
                    <Sun size={13} />
                    <span>{t('theme.light')}</span>
                  </button>
                  <button
                    type="button"
                    class="seg-btn {draft.theme === 'dark' ? 'is-active' : ''}"
                    aria-pressed={draft.theme === 'dark'}
                    onclick={() => handleThemeSelect('dark')}
                  >
                    <Moon size={13} />
                    <span>{t('theme.dark')}</span>
                  </button>
                </div>
              </div>
            </div>

            <div class="divider"></div>

            <div class="toggles-stack">
              <Toggle
                label={t('settings.general.autostartLabel')}
                description={t('settings.general.autostartDesc')}
                bind:checked={draft.autostart}
              />
              <Toggle
                label={t('settings.general.startMinimizedLabel')}
                description={t('settings.general.startMinimizedDesc')}
                bind:checked={draft.start_minimized}
              />
              <Toggle
                label={t('settings.general.closeToTrayLabel')}
                description={t('settings.general.closeToTrayDesc')}
                bind:checked={draft.close_to_tray}
              />
              <Toggle
                label={t('settings.general.notificationsLabel')}
                description={t('settings.general.notificationsDesc')}
                bind:checked={draft.notifications}
              />
            </div>
          </div>
        </Card>

        <!-- Загрузки -->
        <Card padding="lg">
          {#snippet header()}
            <div class="section-head">
              <span class="section-icon" aria-hidden="true">
                <Download size={16} />
              </span>
              <div class="section-head-text">
                <h2 class="section-title">{t('settings.sections.downloads')}</h2>
                <p class="section-desc">{t('settings.sections.downloadsDesc')}</p>
              </div>
            </div>
          {/snippet}

          <div class="section-body">
            <div class="dir-row">
              <div class="dir-input">
                <Input
                  label={t('settings.downloads.dirLabel')}
                  placeholder={t('settings.downloads.dirPlaceholder')}
                  error={fieldErrors.download_dir}
                  monospace
                  bind:value={draft.download_dir}
                  oninput={() => clearFieldError('download_dir')}
                />
              </div>
              <div class="dir-btn">
                <Button variant="secondary" onclick={handlePickDownloadDir}>
                  <FolderOpen size={15} />
                  {t('settings.downloads.browse')}
                </Button>
              </div>
            </div>

            <div class="divider"></div>

            <Toggle
              label={t('settings.downloads.keepSeedingLabel')}
              description={t('settings.downloads.keepSeedingDesc')}
              bind:checked={draft.keep_seeding_after_complete}
            />
          </div>
        </Card>

        <!-- Сеть -->
        <Card padding="lg">
          {#snippet header()}
            <div class="section-head">
              <span class="section-icon" aria-hidden="true">
                <Network size={16} />
              </span>
              <div class="section-head-text">
                <h2 class="section-title">{t('settings.sections.network')}</h2>
                <p class="section-desc">{t('settings.sections.networkDesc')}</p>
              </div>
            </div>
          {/snippet}

          <div class="section-body">
            <div class="two-col">
              <div class="limit-card">
                <div class="limit-head">
                  <span class="field-label">{t('settings.network.downloadLimitLabel')}</span>
                  <Toggle
                    label={t('settings.network.unlimitedToggle')}
                    checked={draft.downloadLimit.unlimited}
                    onchange={handleDownloadUnlimitedToggle}
                  />
                </div>
                <Input
                  type="number"
                  min={1}
                  step={1}
                  inputmode="numeric"
                  disabled={draft.downloadLimit.unlimited}
                  error={fieldErrors.download_limit_kbps}
                  value={draft.downloadLimit.unlimited ? '' : draft.downloadLimit.kbpsText}
                  placeholder={draft.downloadLimit.unlimited
                    ? t('common.unlimited')
                    : String(draft.downloadLimit.lastLimitKbps)}
                  oninput={(e) => {
                    draft.downloadLimit.kbpsText = (e.currentTarget as HTMLInputElement).value;
                    clearFieldError('download_limit_kbps');
                  }}
                >
                  {#snippet trailing()}
                    <span class="unit-label">{t('settings.network.kbpsUnit')}</span>
                  {/snippet}
                </Input>
              </div>

              <div class="limit-card">
                <div class="limit-head">
                  <span class="field-label">{t('settings.network.uploadLimitLabel')}</span>
                  <Toggle
                    label={t('settings.network.unlimitedToggle')}
                    checked={draft.uploadLimit.unlimited}
                    onchange={handleUploadUnlimitedToggle}
                  />
                </div>
                <Input
                  type="number"
                  min={1}
                  step={1}
                  inputmode="numeric"
                  disabled={draft.uploadLimit.unlimited}
                  error={fieldErrors.upload_limit_kbps}
                  value={draft.uploadLimit.unlimited ? '' : draft.uploadLimit.kbpsText}
                  placeholder={draft.uploadLimit.unlimited
                    ? t('common.unlimited')
                    : String(draft.uploadLimit.lastLimitKbps)}
                  oninput={(e) => {
                    draft.uploadLimit.kbpsText = (e.currentTarget as HTMLInputElement).value;
                    clearFieldError('upload_limit_kbps');
                  }}
                >
                  {#snippet trailing()}
                    <span class="unit-label">{t('settings.network.kbpsUnit')}</span>
                  {/snippet}
                </Input>
              </div>
            </div>

            <div class="divider"></div>

            <div class="three-col">
              <Input
                type="number"
                min={MAX_CONNECTIONS_MIN}
                max={MAX_CONNECTIONS_MAX}
                step={1}
                inputmode="numeric"
                label={t('settings.network.maxConnectionsLabel')}
                hint={t('settings.network.maxConnectionsHint')}
                error={fieldErrors.max_connections_total}
                bind:value={draft.maxConnectionsText}
                oninput={() => clearFieldError('max_connections_total')}
              />

              <Input
                type="number"
                min={MAX_PEERS_PER_SHARE_MIN}
                max={MAX_PEERS_PER_SHARE_MAX}
                step={1}
                inputmode="numeric"
                label={t('settings.network.maxPeersPerShareLabel')}
                hint={t('settings.network.maxPeersPerShareHint')}
                error={fieldErrors.max_peers_per_share}
                bind:value={draft.maxPeersPerShareText}
                oninput={() => clearFieldError('max_peers_per_share')}
              />

              <Input
                type="number"
                min={IDLE_DISCONNECT_MIN}
                max={IDLE_DISCONNECT_MAX}
                step={1}
                inputmode="numeric"
                label={t('settings.network.idleDisconnectLabel')}
                hint={t('settings.network.idleDisconnectHint')}
                error={fieldErrors.idle_disconnect_min}
                bind:value={draft.idleDisconnectMinText}
                oninput={() => clearFieldError('idle_disconnect_min')}
              >
                {#snippet trailing()}
                  <span class="unit-label">{t('settings.network.idleDisconnectUnit')}</span>
                {/snippet}
              </Input>
            </div>

            <div class="divider"></div>

            <Input
              type="url"
              label={t('settings.network.relayUrlLabel')}
              placeholder={t('settings.network.relayUrlPlaceholder')}
              hint={t('settings.network.relayUrlHint')}
              error={fieldErrors.relay_url}
              monospace
              bind:value={draft.relayUrlText}
              oninput={() => clearFieldError('relay_url')}
            />

            <div class="dht-block">
              <Toggle
                label={t('settings.network.dhtLabel')}
                description={t('settings.network.dhtDesc')}
                bind:checked={draft.use_dht}
              />
              <div class="dht-meta">
                <Badge variant="warning" size="sm">{t('settings.network.restartNote')}</Badge>
              </div>
            </div>
          </div>
        </Card>

        <!-- О программе -->
        <Card padding="lg">
          {#snippet header()}
            <div class="section-head">
              <span class="section-icon" aria-hidden="true">
                <Info size={16} />
              </span>
              <div class="section-head-text">
                <h2 class="section-title">{t('settings.sections.about')}</h2>
                <p class="section-desc">{t('settings.sections.aboutDesc')}</p>
              </div>
            </div>
          {/snippet}

          <div class="section-body">
            <div class="about-version-row">
              <div class="about-meta">
                <span class="field-label">{t('app.name')}</span>
                <span class="field-hint">{t('app.tagline')}</span>
              </div>
              <Badge variant="neutral" size="md" class="mono tabular-nums">
                {t('settings.about.versionLabel')} {appVersion}
              </Badge>
            </div>

            <div class="divider"></div>

            <div class="about-version-row">
              <div class="about-meta">
                <span class="field-label">{t('settings.about.updateLabel')}</span>
                <span class="field-hint">
                  {#if update}
                    {t('settings.about.updateAvailable', { version: update.version })}
                  {:else if updateChecked}
                    {t('settings.about.updateCurrent')}
                  {:else}
                    {t('settings.about.updateHint')}
                  {/if}
                </span>
              </div>
              {#if update}
                <Button
                  variant="primary"
                  size="sm"
                  loading={updatePercent !== null}
                  onclick={installUpdate}
                >
                  <Download size={14} />
                  {updatePercent !== null
                    ? t('settings.about.updateInstalling', { percent: updatePercent })
                    : t('settings.about.updateInstall')}
                </Button>
              {:else}
                <Button
                  variant="secondary"
                  size="sm"
                  loading={updateChecking}
                  disabled={!isTauri()}
                  onclick={() => checkUpdate(true)}
                >
                  <RefreshCw size={14} />
                  {updateChecking ? t('settings.about.updateChecking') : t('settings.about.updateCheck')}
                </Button>
              {/if}
            </div>

            <div class="divider"></div>

            <div class="endpoint-block">
              <div class="about-meta">
                <span class="field-label">{t('settings.about.endpointIdLabel')}</span>
                <span class="field-hint">{t('settings.about.endpointIdHint')}</span>
              </div>

              <div class="endpoint-row">
                <code class="endpoint-value mono" title={$identity.endpoint_id}>
                  {$identity.endpoint_id || '—'}
                </code>
                <Button
                  variant="secondary"
                  size="sm"
                  disabled={!$identity.endpoint_id}
                  onclick={handleCopyEndpointId}
                >
                  {#if copiedEndpoint}
                    <Check size={14} />
                    {t('common.copied')}
                  {:else}
                    <Copy size={14} />
                    {t('common.copy')}
                  {/if}
                </Button>
              </div>
            </div>
          </div>
        </Card>
      </form>
    </div>
  </div>
</div>

<style>
  .settings-page {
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
    gap: var(--space-2-5);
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
    flex-wrap: wrap;
  }

  .content {
    flex: 1;
    padding: var(--space-5) var(--space-6) var(--space-10);
  }

  .settings-container {
    width: 100%;
    max-width: 820px;
    margin: 0 auto;
    display: flex;
    flex-direction: column;
    gap: var(--space-5);
  }

  .restart-banner {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    padding: var(--space-3-5, var(--space-4));
    border-radius: var(--radius-lg);
    background-color: var(--color-warning-subtle);
    border: var(--border-width) solid var(--color-warning);
    flex-wrap: wrap;
  }

  .restart-icon {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    color: var(--color-warning);
    flex-shrink: 0;
  }

  .restart-text {
    flex: 1;
    min-width: 220px;
    display: flex;
    flex-direction: column;
    gap: var(--space-0-5);
  }

  .restart-title {
    font-size: var(--text-sm);
    font-weight: var(--weight-semibold);
    color: var(--color-text);
    line-height: var(--leading-tight);
  }

  .restart-desc {
    font-size: var(--text-xs);
    color: var(--color-text-muted);
    line-height: var(--leading-normal);
  }

  .sections-stack {
    display: flex;
    flex-direction: column;
    gap: var(--space-5);
  }

  .section-head {
    display: flex;
    align-items: flex-start;
    gap: var(--space-3);
  }

  .section-icon {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: var(--control-height-sm);
    height: var(--control-height-sm);
    border-radius: var(--radius-md);
    background-color: var(--color-surface-subtle);
    color: var(--color-text-muted);
    flex-shrink: 0;
    margin-top: var(--space-0-5);
  }

  .section-head-text {
    display: flex;
    flex-direction: column;
    gap: var(--space-0-5);
    min-width: 0;
  }

  .section-title {
    font-size: var(--text-md);
    font-weight: var(--weight-semibold);
    color: var(--color-text);
  }

  .section-desc {
    font-size: var(--text-xs);
    color: var(--color-text-muted);
  }

  .section-body {
    display: flex;
    flex-direction: column;
    gap: var(--space-4);
  }

  .two-col {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: var(--space-4);
  }

  .three-col {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: var(--space-4);
  }

  .control-group {
    display: flex;
    flex-direction: column;
    gap: var(--space-1-5);
  }

  .field-label {
    font-size: var(--text-sm);
    font-weight: var(--weight-medium);
    color: var(--color-text);
    line-height: var(--leading-tight);
  }

  .field-hint {
    font-size: var(--text-xs);
    color: var(--color-text-muted);
    line-height: var(--leading-normal);
  }

  .segmented {
    display: inline-flex;
    align-items: center;
    padding: var(--space-0-5);
    border-radius: var(--radius-md);
    background-color: var(--color-surface-subtle);
    border: var(--border-width) solid var(--color-border);
    gap: var(--space-0-5);
    width: fit-content;
    max-width: 100%;
    flex-wrap: wrap;
  }

  .seg-btn {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: var(--space-1-5);
    height: var(--control-height-sm);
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

  .divider {
    height: var(--border-width);
    background-color: var(--color-border);
  }

  .toggles-stack {
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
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

  .limit-card {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
    padding: var(--space-3);
    border-radius: var(--radius-md);
    background-color: var(--color-surface-subtle);
    border: var(--border-width) solid var(--color-border);
  }

  .limit-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-2);
    flex-wrap: wrap;
  }

  .unit-label {
    font-size: var(--text-xs);
    color: var(--color-text-muted);
    white-space: nowrap;
  }

  .dht-block {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
    padding: var(--space-3);
    border-radius: var(--radius-md);
    background-color: var(--color-surface-subtle);
    border: var(--border-width) solid var(--color-border);
  }

  .dht-meta {
    display: flex;
    align-items: center;
  }

  .about-version-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-4);
    flex-wrap: wrap;
  }

  .about-meta {
    display: flex;
    flex-direction: column;
    gap: var(--space-0-5);
  }

  .endpoint-block {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
  }

  .endpoint-row {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    padding: var(--space-2) var(--space-3);
    border-radius: var(--radius-md);
    background-color: var(--color-surface-subtle);
    border: var(--border-width) solid var(--color-border);
  }

  .endpoint-value {
    flex: 1;
    min-width: 0;
    font-size: var(--text-xs);
    color: var(--color-text);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    user-select: all;
  }

  @media (max-width: 760px) {
    .two-col,
    .three-col {
      grid-template-columns: 1fr;
    }

    .dir-row {
      flex-direction: column;
      align-items: stretch;
    }

    .dir-btn {
      padding-top: var(--space-0);
    }
  }
</style>
