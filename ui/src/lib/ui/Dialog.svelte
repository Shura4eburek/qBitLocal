<script lang="ts">
  import type { Snippet } from 'svelte';
  import { X } from 'lucide-svelte';
  import Button from './Button.svelte';

  export interface DialogProps {
    open?: boolean;
    title?: string;
    description?: string;
    size?: 'sm' | 'md' | 'lg';
    closeOnBackdrop?: boolean;
    closeOnEscape?: boolean;
    closeLabel?: string;
    onclose?: () => void;
    children?: Snippet;
    footer?: Snippet;
  }

  let {
    open = $bindable(false),
    title,
    description,
    size = 'md',
    closeOnBackdrop = true,
    closeOnEscape = true,
    closeLabel = 'Close',
    onclose,
    children,
    footer,
  }: DialogProps = $props();

  const titleId = `qbl-dialog-title-${Math.random().toString(36).slice(2, 9)}`;
  const descId = `qbl-dialog-desc-${Math.random().toString(36).slice(2, 9)}`;

  function close() {
    open = false;
    onclose?.();
  }

  function handleKeydown(event: KeyboardEvent) {
    if (open && closeOnEscape && event.key === 'Escape') {
      event.preventDefault();
      close();
    }
  }

  function handleBackdropClick() {
    if (closeOnBackdrop) {
      close();
    }
  }
</script>

<svelte:window onkeydown={handleKeydown} />

{#if open}
  <div class="backdrop">
    <button
      type="button"
      class="backdrop-dismiss"
      tabindex="-1"
      aria-label={closeLabel}
      onclick={handleBackdropClick}
    ></button>
    <div
      class="panel panel-{size}"
      role="dialog"
      aria-modal="true"
      aria-labelledby={title ? titleId : undefined}
      aria-describedby={description ? descId : undefined}
    >
      <div class="header">
        <div class="header-text">
          {#if title}
            <h2 id={titleId} class="title">{title}</h2>
          {/if}
          {#if description}
            <p id={descId} class="description">{description}</p>
          {/if}
        </div>
        <Button
          variant="ghost"
          size="sm"
          iconOnly
          aria-label={closeLabel}
          onclick={close}
        >
          <X size={16} />
        </Button>
      </div>

      {#if children}
        <div class="body">
          {@render children()}
        </div>
      {/if}

      {#if footer}
        <div class="footer">
          {@render footer()}
        </div>
      {/if}
    </div>
  </div>
{/if}

<style>
  .backdrop {
    position: fixed;
    inset: var(--space-0);
    z-index: var(--z-dialog);
    display: flex;
    align-items: center;
    justify-content: center;
    padding: var(--space-4);
    background-color: var(--color-overlay);
    animation: backdrop-in var(--duration-normal) var(--ease-standard);
  }

  .backdrop-dismiss {
    position: absolute;
    inset: var(--space-0);
    width: 100%;
    height: 100%;
    cursor: default;
  }

  .panel {
    position: relative;
    z-index: 1;
    width: 100%;
    max-height: calc(100vh - var(--space-8));
    display: flex;
    flex-direction: column;
    background-color: var(--color-surface-elevated);
    border: var(--border-width) solid var(--color-border-strong);
    border-radius: var(--radius-lg);
    box-shadow: var(--shadow-lg);
    overflow: hidden;
    animation: panel-in var(--duration-normal) var(--ease-out);
  }

  .panel-sm {
    max-width: calc(var(--space-16) * 6.5);
  }

  .panel-md {
    max-width: calc(var(--space-16) * 8);
  }

  .panel-lg {
    max-width: calc(var(--space-16) * 10);
  }

  .header {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: var(--space-4);
    padding: var(--space-5) var(--space-5) var(--space-4);
  }

  .header-text {
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
    min-width: 0;
  }

  .title {
    font-size: var(--text-lg);
    font-weight: var(--weight-semibold);
    color: var(--color-text);
  }

  .description {
    font-size: var(--text-sm);
    color: var(--color-text-muted);
    line-height: var(--leading-normal);
  }

  .body {
    padding: var(--space-0) var(--space-5) var(--space-5);
    overflow-y: auto;
  }

  .footer {
    display: flex;
    align-items: center;
    justify-content: flex-end;
    gap: var(--space-2);
    padding: var(--space-3) var(--space-5);
    background-color: var(--color-surface-subtle);
    border-top: var(--border-width) solid var(--color-border);
  }

  @keyframes backdrop-in {
    from {
      opacity: 0;
    }
    to {
      opacity: 1;
    }
  }

  @keyframes panel-in {
    from {
      opacity: 0;
      transform: translateY(var(--space-2)) scale(0.98);
    }
    to {
      opacity: 1;
      transform: translateY(var(--space-0)) scale(1);
    }
  }
</style>
