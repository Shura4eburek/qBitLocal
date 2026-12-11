<script lang="ts">
  import {
    AlertTriangle,
    ChevronDown,
    ChevronRight,
    Download,
    File as FileIcon,
    FileKey2,
    Folder,
    FolderOpen,
    Search,
  } from 'lucide-svelte';
  import { Badge, Button, Dialog, Input, toast } from '$lib/ui';
  import { api, type InvitePreviewDto } from '$lib/api';
  import { pickTargetDirectory } from '$lib/dialogs';
  import { formatAppError } from '$lib/errors';
  import { buildFileTree, flattenFileTree, type FileTreeNode } from '$lib/fileTree';
  import { formatBytes } from '$lib/format';
  import { locale, t } from '$lib/i18n';
  import { settings } from '$lib/stores/settings';
  import { upsertDownload } from '$lib/stores/transfers';

  export interface OpenInviteDialogProps {
    open?: boolean;
    initialText?: string | null;
    onclose?: () => void;
  }

  let {
    open = $bindable(false),
    initialText = null,
    onclose,
  }: OpenInviteDialogProps = $props();

  let inviteText = $state('');
  let inspecting = $state(false);
  let inspectError = $state<string | null>(null);
  let preview = $state<InvitePreviewDto | null>(null);
  let selectedIndices = $state<Set<number>>(new Set());
  let collapsedDirs = $state<Set<string>>(new Set());
  let targetDir = $state('');
  let starting = $state(false);
  let startError = $state<string | null>(null);
  let fileInputEl: HTMLInputElement | undefined = $state();
  let wasOpen = false;
  let lastAppliedInitialText: string | null = null;
  let inspectToken = 0;

  const tree = $derived(preview ? buildFileTree(preview.files) : []);
  const flatNodes = $derived(flattenFileTree(tree, collapsedDirs));

  const totalFiles = $derived(preview?.files.length ?? 0);
  const selectedCount = $derived(selectedIndices.size);
  const allSelected = $derived(totalFiles > 0 && selectedCount === totalFiles);
  const someSelected = $derived(selectedCount > 0 && selectedCount < totalFiles);

  const selectedBytes = $derived.by(() => {
    if (!preview) return 0;
    let sum = 0;
    for (const idx of selectedIndices) {
      sum += preview.files[idx]?.size ?? 0;
    }
    return sum;
  });

  function setIndeterminate(node: HTMLInputElement, value: boolean) {
    node.indeterminate = value;
    return {
      update(next: boolean) {
        node.indeterminate = next;
      },
    };
  }

  function resetState() {
    inspectToken += 1;
    inviteText = '';
    inspecting = false;
    inspectError = null;
    preview = null;
    selectedIndices = new Set();
    collapsedDirs = new Set();
    targetDir = $settings.download_dir;
    starting = false;
    startError = null;
  }

  $effect(() => {
    if (open && !wasOpen) {
      wasOpen = true;
      resetState();
      lastAppliedInitialText = initialText ?? null;
      if (initialText) {
        inviteText = initialText;
        void inspectInvite(initialText);
      }
    } else if (open && wasOpen && initialText && initialText !== lastAppliedInitialText) {
      lastAppliedInitialText = initialText;
      inviteText = initialText;
      void inspectInvite(initialText);
    } else if (!open && wasOpen) {
      wasOpen = false;
      lastAppliedInitialText = null;
    }
  });

  async function inspectInvite(rawText: string) {
    const trimmed = rawText.trim();
    if (!trimmed) {
      preview = null;
      inspectError = null;
      return;
    }

    const token = ++inspectToken;
    inspecting = true;
    inspectError = null;
    startError = null;

    try {
      const result = await api.inviteInspect({ text: trimmed });
      if (token !== inspectToken) return;
      preview = result;
      selectedIndices = new Set(result.files.map((_, idx) => idx));
      collapsedDirs = new Set();
    } catch (err) {
      if (token !== inspectToken) return;
      preview = null;
      selectedIndices = new Set();
      inspectError = formatAppError(err);
    } finally {
      if (token === inspectToken) {
        inspecting = false;
      }
    }
  }

  function handleInspectSubmit(event: Event) {
    event.preventDefault();
    void inspectInvite(inviteText);
  }

  function handlePaste(event: ClipboardEvent) {
    const pasted = event.clipboardData?.getData('text');
    if (pasted && pasted.trim()) {
      queueMicrotask(() => {
        void inspectInvite(inviteText);
      });
    }
  }

  function triggerQblFilePick() {
    fileInputEl?.click();
  }

  async function handleQblFileSelected(event: Event) {
    const input = event.currentTarget as HTMLInputElement;
    const file = input.files?.[0];
    input.value = '';
    if (!file) return;

    try {
      const text = (await file.text()).trim();
      inviteText = text;
      await inspectInvite(text);
    } catch (err) {
      inspectError = formatAppError(err);
    }
  }

  function toggleSelectAll() {
    if (!preview) return;
    if (allSelected) {
      selectedIndices = new Set();
    } else {
      selectedIndices = new Set(preview.files.map((_, idx) => idx));
    }
  }

  function isNodeChecked(node: FileTreeNode): boolean {
    if (node.leafIndices.length === 0) return false;
    return node.leafIndices.every((idx) => selectedIndices.has(idx));
  }

  function isNodeIndeterminate(node: FileTreeNode): boolean {
    if (!node.isDir || node.leafIndices.length === 0) return false;
    let count = 0;
    for (const idx of node.leafIndices) {
      if (selectedIndices.has(idx)) count += 1;
    }
    return count > 0 && count < node.leafIndices.length;
  }

  function toggleNodeSelection(node: FileTreeNode) {
    const next = new Set(selectedIndices);
    const checked = isNodeChecked(node);
    for (const idx of node.leafIndices) {
      if (checked) {
        next.delete(idx);
      } else {
        next.add(idx);
      }
    }
    selectedIndices = next;
  }

  function toggleDirCollapsed(dirId: string) {
    const next = new Set(collapsedDirs);
    if (next.has(dirId)) {
      next.delete(dirId);
    } else {
      next.add(dirId);
    }
    collapsedDirs = next;
  }

  async function handleBrowseTargetDir() {
    try {
      const picked = await pickTargetDirectory(targetDir || $settings.download_dir);
      if (picked) {
        targetDir = picked;
        startError = null;
      }
    } catch (err) {
      startError = formatAppError(err);
    }
  }

  async function handleStartDownload() {
    if (!preview || selectedCount === 0) return;

    starting = true;
    startError = null;

    try {
      const selectedArg = allSelected
        ? undefined
        : [...selectedIndices].sort((a, b) => a - b);

      const dto = await api.downloadStart({
        text: inviteText.trim(),
        targetDir: targetDir.trim() || undefined,
        selected: selectedArg,
      });

      upsertDownload(dto);
      toast.success(t('openInviteDialog.startedToast', { name: dto.name }));
      open = false;
      onclose?.();
    } catch (err) {
      startError = formatAppError(err);
    } finally {
      starting = false;
    }
  }

  function handleClose() {
    open = false;
    onclose?.();
  }
</script>

<Dialog
  bind:open
  title={t('openInviteDialog.title')}
  description={t('openInviteDialog.description')}
  closeLabel={t('common.close')}
  size="lg"
  onclose={onclose}
>
  <div class="stack">
    <form class="invite-form" onsubmit={handleInspectSubmit}>
      <div class="invite-input-wrap">
        <Input
          bind:value={inviteText}
          label={t('openInviteDialog.inputLabel')}
          placeholder={t('openInviteDialog.inputPlaceholder')}
          error={inspectError ?? undefined}
          monospace
          onpaste={handlePaste}
        >
          {#snippet leading()}
            <FileKey2 size={14} />
          {/snippet}
        </Input>
      </div>

      <div class="invite-buttons">
        <Button variant="secondary" size="md" onclick={triggerQblFilePick}>
          <FolderOpen size={14} />
          {t('openInviteDialog.chooseFile')}
        </Button>
        <Button
          type="submit"
          variant="secondary"
          size="md"
          loading={inspecting}
          disabled={!inviteText.trim()}
        >
          <Search size={14} />
          {t('openInviteDialog.inspect')}
        </Button>
      </div>

      <input
        bind:this={fileInputEl}
        type="file"
        accept=".qbl,.txt"
        class="sr-only"
        onchange={handleQblFileSelected}
      />
    </form>

    {#if preview}
      <div class="preview-card">
        <div class="preview-header">
          <div class="preview-title-group">
            <h3 class="preview-name" title={preview.name}>{preview.name}</h3>
            <span class="preview-size tabular-nums">
              {formatBytes(preview.size, $locale)}
            </span>
          </div>
          <Badge variant="neutral" size="sm">
            {t('transfers.filesCount', { count: totalFiles })}
          </Badge>
        </div>

        {#if totalFiles > 1}
          <div class="tree-toolbar">
            <label class="checkbox-label">
              <input
                type="checkbox"
                class="checkbox"
                checked={allSelected}
                use:setIndeterminate={someSelected}
                onchange={toggleSelectAll}
              />
              <span>{t('openInviteDialog.selectAll')}</span>
            </label>
            <span class="selected-summary tabular-nums">
              {t('openInviteDialog.selectedSummary', {
                selected: selectedCount,
                total: totalFiles,
                size: formatBytes(selectedBytes, $locale),
              })}
            </span>
          </div>
        {/if}

        <div class="tree-list" role="tree" aria-label={preview.name}>
          {#each flatNodes as node (node.id)}
            <div
              class="tree-row"
              role="treeitem"
              aria-selected={isNodeChecked(node)}
              style:padding-left="calc(var(--space-3) + var(--space-4) * {node.depth})"
            >
              {#if node.isDir}
                <button
                  type="button"
                  class="chevron-btn"
                  aria-label={node.name}
                  onclick={() => toggleDirCollapsed(node.id)}
                >
                  {#if collapsedDirs.has(node.id)}
                    <ChevronRight size={14} />
                  {:else}
                    <ChevronDown size={14} />
                  {/if}
                </button>
              {:else}
                <span class="chevron-spacer" aria-hidden="true"></span>
              {/if}

              <input
                type="checkbox"
                class="checkbox"
                checked={isNodeChecked(node)}
                use:setIndeterminate={isNodeIndeterminate(node)}
                onchange={() => toggleNodeSelection(node)}
              />

              <span class="node-icon" aria-hidden="true">
                {#if node.isDir}
                  <Folder size={14} />
                {:else}
                  <FileIcon size={14} />
                {/if}
              </span>

              <span class="node-name" title={node.name}>{node.name}</span>
              <span class="node-size tabular-nums">{formatBytes(node.size, $locale)}</span>
            </div>
          {/each}
        </div>
      </div>

      <div class="target-row">
        <div class="target-input">
          <Input
            bind:value={targetDir}
            label={t('openInviteDialog.targetDirLabel')}
            placeholder={t('openInviteDialog.targetDirPlaceholder')}
            monospace
          />
        </div>
        <div class="target-browse">
          <Button variant="secondary" onclick={handleBrowseTargetDir}>
            {t('openInviteDialog.browse')}
          </Button>
        </div>
      </div>
    {/if}

    {#if startError}
      <div class="alert-danger" role="alert">
        <AlertTriangle size={16} />
        <span>{startError}</span>
      </div>
    {/if}
  </div>

  {#snippet footer()}
    <Button variant="secondary" onclick={handleClose}>{t('common.cancel')}</Button>
    <Button
      variant="primary"
      loading={starting}
      disabled={!preview || selectedCount === 0 || inspecting}
      onclick={handleStartDownload}
    >
      <Download size={15} />
      {t('openInviteDialog.download')}
    </Button>
  {/snippet}
</Dialog>

<style>
  .stack {
    display: flex;
    flex-direction: column;
    gap: var(--space-4);
  }

  .invite-form {
    display: flex;
    align-items: flex-start;
    gap: var(--space-2);
    flex-wrap: wrap;
  }

  .invite-input-wrap {
    flex: 1;
    min-width: calc(var(--space-16) * 4);
  }

  .invite-buttons {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    padding-top: calc(var(--text-sm) * var(--leading-tight) + var(--space-1-5));
  }

  .preview-card {
    display: flex;
    flex-direction: column;
    border-radius: var(--radius-md);
    background-color: var(--color-surface);
    border: var(--border-width) solid var(--color-border-strong);
    overflow: hidden;
  }

  .preview-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-3);
    padding: var(--space-3) var(--space-4);
    background-color: var(--color-surface-subtle);
    border-bottom: var(--border-width) solid var(--color-border);
  }

  .preview-title-group {
    display: flex;
    align-items: baseline;
    gap: var(--space-2-5);
    min-width: 0;
  }

  .preview-name {
    font-size: var(--text-sm);
    font-weight: var(--weight-semibold);
    color: var(--color-text);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .preview-size {
    font-size: var(--text-xs);
    color: var(--color-text-muted);
    flex-shrink: 0;
  }

  .tree-toolbar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-3);
    padding: var(--space-2) var(--space-3);
    border-bottom: var(--border-width) solid var(--color-border);
    font-size: var(--text-xs);
  }

  .checkbox-label {
    display: inline-flex;
    align-items: center;
    gap: var(--space-2);
    font-weight: var(--weight-medium);
    color: var(--color-text);
    cursor: pointer;
    user-select: none;
  }

  .selected-summary {
    color: var(--color-text-muted);
  }

  .tree-list {
    max-height: calc(var(--space-16) * 3.5);
    overflow-y: auto;
    padding: var(--space-1) var(--space-0);
  }

  .tree-row {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    padding-top: var(--space-1-5);
    padding-bottom: var(--space-1-5);
    padding-right: var(--space-3);
    font-size: var(--text-xs);
    transition: background-color var(--duration-instant) var(--ease-standard);
  }

  .tree-row:hover {
    background-color: var(--color-surface-subtle);
  }

  .chevron-btn {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: var(--space-4);
    height: var(--space-4);
    border-radius: var(--radius-sm);
    color: var(--color-text-muted);
    flex-shrink: 0;
  }

  .chevron-btn:hover {
    color: var(--color-text);
    background-color: var(--color-surface-hover);
  }

  .chevron-spacer {
    width: var(--space-4);
    flex-shrink: 0;
  }

  .checkbox {
    width: var(--space-4);
    height: var(--space-4);
    accent-color: var(--color-accent);
    cursor: pointer;
    flex-shrink: 0;
    margin: var(--space-0);
  }

  .node-icon {
    display: inline-flex;
    color: var(--color-text-muted);
    flex-shrink: 0;
  }

  .node-name {
    flex: 1;
    min-width: 0;
    color: var(--color-text);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .node-size {
    color: var(--color-text-muted);
    flex-shrink: 0;
  }

  .target-row {
    display: flex;
    align-items: flex-end;
    gap: var(--space-2);
  }

  .target-input {
    flex: 1;
    min-width: 0;
  }

  .target-browse {
    flex-shrink: 0;
  }

  .alert-danger {
    display: flex;
    align-items: center;
    gap: var(--space-2-5);
    padding: var(--space-3) var(--space-3);
    border-radius: var(--radius-md);
    background-color: var(--color-danger-subtle);
    border: var(--border-width) solid var(--color-danger);
    color: var(--color-danger);
    font-size: var(--text-xs);
    font-weight: var(--weight-medium);
  }
</style>
