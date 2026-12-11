<script lang="ts">
  import { AlertCircle, AlertTriangle, CheckCircle2, Info, X } from 'lucide-svelte';
  import { toast, toasts } from './toast';
</script>

{#if $toasts.length > 0}
  <div class="toast-viewport" role="region" aria-label="Notifications" aria-live="polite">
    {#each $toasts as item (item.id)}
      <div class="toast toast-{item.variant}" role="status">
        <span class="icon" aria-hidden="true">
          {#if item.variant === 'success'}
            <CheckCircle2 size={16} />
          {:else if item.variant === 'warning'}
            <AlertTriangle size={16} />
          {:else if item.variant === 'error'}
            <AlertCircle size={16} />
          {:else}
            <Info size={16} />
          {/if}
        </span>

        <div class="body">
          {#if item.title}
            <p class="title">{item.title}</p>
          {/if}
          <p class="message">{item.message}</p>
        </div>

        <button
          type="button"
          class="close"
          aria-label="Dismiss"
          onclick={() => toast.dismiss(item.id)}
        >
          <X size={14} />
        </button>
      </div>
    {/each}
  </div>
{/if}

<style>
  .toast-viewport {
    position: fixed;
    right: var(--space-4);
    bottom: var(--space-4);
    z-index: var(--z-toast);
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
    width: min(calc(var(--space-16) * 5.75), calc(100vw - var(--space-8)));
    pointer-events: none;
  }

  .toast {
    pointer-events: auto;
    display: flex;
    align-items: flex-start;
    gap: var(--space-2-5);
    padding: var(--space-3) var(--space-3);
    background-color: var(--color-surface-elevated);
    border: var(--border-width) solid var(--color-border-strong);
    border-radius: var(--radius-md);
    box-shadow: var(--shadow-md);
    animation: toast-in var(--duration-normal) var(--ease-out);
  }

  .icon {
    display: inline-flex;
    align-items: center;
    margin-top: var(--space-0-5);
    flex-shrink: 0;
  }

  .toast-info .icon {
    color: var(--color-accent);
  }

  .toast-success .icon {
    color: var(--color-success);
  }

  .toast-warning .icon {
    color: var(--color-warning);
  }

  .toast-error .icon {
    color: var(--color-danger);
  }

  .body {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: var(--space-0-5);
  }

  .title {
    font-size: var(--text-sm);
    font-weight: var(--weight-semibold);
    color: var(--color-text);
    line-height: var(--leading-tight);
  }

  .message {
    font-size: var(--text-sm);
    color: var(--color-text-muted);
    line-height: var(--leading-normal);
    word-break: break-word;
  }

  .close {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: var(--space-6);
    height: var(--space-6);
    border-radius: var(--radius-sm);
    color: var(--color-text-subtle);
    flex-shrink: 0;
    transition:
      background-color var(--duration-fast) var(--ease-standard),
      color var(--duration-fast) var(--ease-standard);
  }

  .close:hover {
    background-color: var(--color-surface-subtle);
    color: var(--color-text);
  }

  @keyframes toast-in {
    from {
      opacity: 0;
      transform: translateY(var(--space-2));
    }
    to {
      opacity: 1;
      transform: translateY(var(--space-0));
    }
  }
</style>
