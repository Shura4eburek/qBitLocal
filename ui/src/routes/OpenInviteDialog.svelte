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
  import {
    buildFileTreeIndex,
    calculateVirtualWindow,
    clearFileSelection,
    computeScrollTopForIndex,
    computeSelectionAggregates,
    DEFAULT_VIRTUAL_OVERSCAN,
    findParentFlatIndex,
    flattenFileTree,
    getNodeCheckState,
    selectAllFiles,
    toggleNodeSelection,
    type FileTreeNode,
    type SelectionAggregates,
  } from '$lib/fileTree';
  import { formatBytes } from '$lib/format';
  import { locale, t } from '$lib/i18n';
  import { inviteLine } from '$lib/inviteFile';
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

  const ROW_HEIGHT = 28;
  const DEFAULT_VIEWPORT_HEIGHT = 224;
  const OVERSCAN = DEFAULT_VIRTUAL_OVERSCAN;
  const EMPTY_AGGREGATES: SelectionAggregates = {
    selectedCount: 0,
    selectedBytes: 0,
    totalFiles: 0,
    allSelected: false,
    someSelected: false,
    dirSelectedCounts: new Map(),
  };

  const treeIdPrefix = `qbl-tree-${Math.random().toString(36).slice(2, 9)}`;

  let inviteText = $state('');
  /** Whole contents of the opened `.qbl` file; the input shows only its first line. */
  let fileText: string | null = null;
  let inspecting = $state(false);
  let inspectError = $state<string | null>(null);
  let preview = $state<InvitePreviewDto | null>(null);
  let selectedIndices = $state<Set<number>>(new Set());
  let collapsedDirs = $state<Set<string>>(new Set());
  let targetDir = $state('');
  let starting = $state(false);
  let startError = $state<string | null>(null);
  let fileInputEl: HTMLInputElement | undefined = $state();
  let treeListEl: HTMLDivElement | undefined = $state();
  let scrollTop = $state(0);
  let viewportHeight = $state(DEFAULT_VIEWPORT_HEIGHT);
  let focusedIndex = $state(0);
  let treeHasFocus = $state(false);
  let wasOpen = false;
  let lastAppliedInitialText: string | null = null;
  let inspectToken = 0;

  const treeIndex = $derived(preview ? buildFileTreeIndex(preview.files) : null);
  const flatNodes = $derived(treeIndex ? flattenFileTree(treeIndex.roots, collapsedDirs) : []);
  const selectionAggregates = $derived(
    treeIndex ? computeSelectionAggregates(treeIndex, selectedIndices) : EMPTY_AGGREGATES,
  );

  // Without the list (sender offline, or a huge share) only the whole share can be downloaded.
  const listMissing = $derived(preview !== null && !preview.files_known);
  const totalFiles = $derived(
    preview && !preview.files_known ? preview.file_count : (treeIndex?.totalFiles ?? 0),
  );
  const selectedCount = $derived(selectionAggregates.selectedCount);
  const selectedBytes = $derived(selectionAggregates.selectedBytes);
  const allSelected = $derived(selectionAggregates.allSelected);
  const someSelected = $derived(selectionAggregates.someSelected);

  const virtualWindow = $derived(
    calculateVirtualWindow({
      totalCount: flatNodes.length,
      rowHeight: ROW_HEIGHT,
      scrollTop,
      viewportHeight,
      overscan: OVERSCAN,
    }),
  );
  const visibleNodes = $derived(flatNodes.slice(virtualWindow.startIndex, virtualWindow.endIndex));

  const safeFocusedIndex = $derived(
    flatNodes.length > 0 ? Math.min(focusedIndex, flatNodes.length - 1) : -1,
  );
  const activeDescendantId = $derived(
    safeFocusedIndex >= virtualWindow.startIndex && safeFocusedIndex < virtualWindow.endIndex
      ? rowDomId(safeFocusedIndex)
      : undefined,
  );

  function rowDomId(index: number): string {
    return `${treeIdPrefix}-row-${index}`;
  }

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
    fileText = null;
    inspecting = false;
    inspectError = null;
    preview = null;
    selectedIndices = new Set();
    collapsedDirs = new Set();
    scrollTop = 0;
    viewportHeight = DEFAULT_VIEWPORT_HEIGHT;
    focusedIndex = 0;
    treeHasFocus = false;
    targetDir = $settings.download_dir;
    starting = false;
    startError = null;
  }

  $effect(() => {
    const el = treeListEl;
    if (!el) return;

    const measure = () => {
      const h = el.clientHeight;
      if (h > 0) {
        viewportHeight = h;
      }
    };

    measure();

    if (typeof ResizeObserver === 'undefined') return;
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    return () => ro.disconnect();
  });

  $effect(() => {
    const el = treeListEl;
    if (!el) return;
    const maxScroll = Math.max(0, flatNodes.length * ROW_HEIGHT - viewportHeight);
    if (scrollTop > maxScroll) {
      scrollTop = maxScroll;
      el.scrollTop = maxScroll;
    }
  });

  $effect(() => {
    if (open && !wasOpen) {
      wasOpen = true;
      resetState();
      lastAppliedInitialText = initialText ?? null;
      if (initialText) {
        applyText(initialText);
      }
    } else if (open && wasOpen && initialText && initialText !== lastAppliedInitialText) {
      lastAppliedInitialText = initialText;
      applyText(initialText);
    } else if (!open && wasOpen) {
      wasOpen = false;
      lastAppliedInitialText = null;
    }
  });

  function applyText(text: string) {
    fileText = text;
    inviteText = inviteLine(text);
    void inspectInvite();
  }

  /** What goes to the core. Editing the input drops the file. */
  function currentText(): string {
    const line = inviteText.trim();
    return fileText !== null && inviteLine(fileText) === line ? fileText.trim() : line;
  }

  async function inspectInvite() {
    const trimmed = currentText();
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
      const nextSelected = new Set<number>();
      for (let i = 0; i < result.files.length; i += 1) {
        nextSelected.add(i);
      }
      selectedIndices = nextSelected;
      collapsedDirs = new Set();
      scrollTop = 0;
      viewportHeight = DEFAULT_VIEWPORT_HEIGHT;
      focusedIndex = 0;
      if (treeListEl) {
        treeListEl.scrollTop = 0;
      }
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
    void inspectInvite();
  }

  function handlePaste(event: ClipboardEvent) {
    const pasted = event.clipboardData?.getData('text');
    if (pasted && pasted.trim()) {
      queueMicrotask(() => {
        void inspectInvite();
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
      applyText(await file.text());
    } catch (err) {
      inspectError = formatAppError(err);
    }
  }

  function toggleSelectAll() {
    if (!treeIndex) return;
    selectedIndices = allSelected ? clearFileSelection() : selectAllFiles(treeIndex);
  }

  function handleToggleNodeSelection(node: FileTreeNode) {
    if (!treeIndex) return;
    selectedIndices = toggleNodeSelection(
      treeIndex,
      selectedIndices,
      node,
      selectionAggregates,
    );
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

  function handleTreeScroll(event: Event) {
    const el = event.currentTarget as HTMLDivElement;
    scrollTop = el.scrollTop;
  }

  function scrollRowIntoView(index: number) {
    const el = treeListEl;
    const effectiveViewport = el && el.clientHeight > 0 ? el.clientHeight : viewportHeight;
    const nextTop = computeScrollTopForIndex(
      index,
      ROW_HEIGHT,
      el ? el.scrollTop : scrollTop,
      effectiveViewport,
      flatNodes.length,
    );
    scrollTop = nextTop;
    if (el && el.scrollTop !== nextTop) {
      el.scrollTop = nextTop;
    }
  }

  function focusRow(index: number) {
    if (flatNodes.length === 0) return;
    const clamped = Math.min(Math.max(0, index), flatNodes.length - 1);
    focusedIndex = clamped;
    scrollRowIntoView(clamped);
  }

  function handleTreeBlur(event: FocusEvent) {
    const next = event.relatedTarget as Node | null;
    if (!next || !treeListEl?.contains(next)) {
      treeHasFocus = false;
    }
  }

  function handleTreeKeydown(event: KeyboardEvent) {
    if (flatNodes.length === 0) return;
    const currentIndex = safeFocusedIndex >= 0 ? safeFocusedIndex : 0;
    const node = flatNodes[currentIndex];
    if (!node) return;

    const target = event.target as HTMLElement | null;
    const isNativeControl =
      target instanceof HTMLInputElement || target instanceof HTMLButtonElement;
    const isOnContainer = target === treeListEl;
    const pageSize = Math.max(1, Math.floor(viewportHeight / ROW_HEIGHT));

    switch (event.key) {
      case 'ArrowDown':
        event.preventDefault();
        focusRow(currentIndex + 1);
        if (!isOnContainer) treeListEl?.focus({ preventScroll: true });
        break;

      case 'ArrowUp':
        event.preventDefault();
        focusRow(currentIndex - 1);
        if (!isOnContainer) treeListEl?.focus({ preventScroll: true });
        break;

      case 'PageDown':
        event.preventDefault();
        focusRow(currentIndex + pageSize);
        if (!isOnContainer) treeListEl?.focus({ preventScroll: true });
        break;

      case 'PageUp':
        event.preventDefault();
        focusRow(currentIndex - pageSize);
        if (!isOnContainer) treeListEl?.focus({ preventScroll: true });
        break;

      case 'Home':
        event.preventDefault();
        focusRow(0);
        if (!isOnContainer) treeListEl?.focus({ preventScroll: true });
        break;

      case 'End':
        event.preventDefault();
        focusRow(flatNodes.length - 1);
        if (!isOnContainer) treeListEl?.focus({ preventScroll: true });
        break;

      case 'ArrowRight':
        event.preventDefault();
        if (node.isDir) {
          if (collapsedDirs.has(node.id)) {
            toggleDirCollapsed(node.id);
          } else if (node.children.length > 0 && currentIndex + 1 < flatNodes.length) {
            focusRow(currentIndex + 1);
          }
        }
        if (!isOnContainer) treeListEl?.focus({ preventScroll: true });
        break;

      case 'ArrowLeft':
        event.preventDefault();
        if (node.isDir && !collapsedDirs.has(node.id)) {
          toggleDirCollapsed(node.id);
        } else {
          const parentIdx = findParentFlatIndex(flatNodes, currentIndex);
          if (parentIdx >= 0) {
            focusRow(parentIdx);
          }
        }
        if (!isOnContainer) treeListEl?.focus({ preventScroll: true });
        break;

      case ' ':
        if (!isNativeControl) {
          event.preventDefault();
          handleToggleNodeSelection(node);
        }
        break;

      case 'Enter':
        if (!isNativeControl) {
          event.preventDefault();
          if (node.isDir) {
            toggleDirCollapsed(node.id);
          } else {
            handleToggleNodeSelection(node);
          }
        }
        break;

      default:
        break;
    }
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
    if (!preview || (selectedCount === 0 && !listMissing)) return;

    starting = true;
    startError = null;

    try {
      const selectedArg = allSelected || listMissing
        ? undefined
        : [...selectedIndices].sort((a, b) => a - b);

      const dto = await api.downloadStart({
        text: currentText(),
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

        {#if listMissing}
          <p class="list-missing">
            {preview.list_rejected
              ? t('openInviteDialog.listRejected')
              : t('openInviteDialog.listMissing')}
          </p>
        {:else}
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

          <div
            bind:this={treeListEl}
            class="tree-list"
            role="tree"
            tabindex="0"
            aria-label={preview.name}
            aria-multiselectable="true"
            aria-activedescendant={activeDescendantId}
            onscroll={handleTreeScroll}
            onkeydown={handleTreeKeydown}
            onfocusin={() => (treeHasFocus = true)}
            onfocusout={handleTreeBlur}
          >
            {#if virtualWindow.topSpacerHeight > 0}
              <div
                class="tree-spacer"
                style:height="{virtualWindow.topSpacerHeight}px"
                aria-hidden="true"
              ></div>
            {/if}

            {#each visibleNodes as node, offset (node.id)}
              {@const rowIndex = virtualWindow.startIndex + offset}
              {@const checkState = getNodeCheckState(node, selectedIndices, selectionAggregates)}
              <div
                id={rowDomId(rowIndex)}
                class="tree-row"
                class:is-active={treeHasFocus && rowIndex === safeFocusedIndex}
                role="treeitem"
                tabindex="-1"
                aria-level={node.depth + 1}
                aria-posinset={rowIndex + 1}
                aria-setsize={flatNodes.length}
                aria-selected={checkState === 'checked'}
                aria-expanded={node.isDir ? !collapsedDirs.has(node.id) : undefined}
                style:height="{ROW_HEIGHT}px"
                style:padding-left="calc(var(--space-3) + var(--space-4) * {node.depth})"
                onpointerdown={() => (focusedIndex = rowIndex)}
              >
                {#if node.isDir}
                  <button
                    type="button"
                    tabindex="-1"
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
                  tabindex="-1"
                  class="checkbox"
                  aria-label={node.name}
                  checked={checkState === 'checked'}
                  use:setIndeterminate={checkState === 'indeterminate'}
                  onchange={() => handleToggleNodeSelection(node)}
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

            {#if virtualWindow.bottomSpacerHeight > 0}
              <div
                class="tree-spacer"
                style:height="{virtualWindow.bottomSpacerHeight}px"
                aria-hidden="true"
              ></div>
            {/if}
          </div>
        {/if}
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
      disabled={!preview || (selectedCount === 0 && !listMissing) || inspecting}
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

  .list-missing {
    margin: 0;
    padding: var(--space-3) var(--space-4);
    color: var(--color-text-muted);
    font-size: var(--text-sm);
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
    overflow: auto;
    padding: var(--space-0);
  }

  .tree-list:focus-visible {
    outline: var(--border-width) solid var(--color-accent);
    outline-offset: calc(var(--border-width) * -1);
    box-shadow: inset 0 0 0 var(--border-width) var(--color-accent);
  }

  .tree-spacer {
    width: 100%;
    flex-shrink: 0;
    pointer-events: none;
  }

  .tree-row {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    height: var(--control-height-sm);
    padding-top: var(--space-0);
    padding-bottom: var(--space-0);
    padding-right: var(--space-3);
    font-size: var(--text-xs);
    transition: background-color var(--duration-instant) var(--ease-standard);
  }

  .tree-row:hover {
    background-color: var(--color-surface-subtle);
  }

  .tree-row.is-active {
    background-color: var(--color-accent-subtle);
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
