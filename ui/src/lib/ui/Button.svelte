<script lang="ts">
  import type { Snippet } from 'svelte';
  import type { HTMLButtonAttributes } from 'svelte/elements';

  export interface ButtonProps extends HTMLButtonAttributes {
    variant?: 'primary' | 'secondary' | 'ghost' | 'danger';
    size?: 'sm' | 'md';
    loading?: boolean;
    iconOnly?: boolean;
    children?: Snippet;
  }

  let {
    variant = 'secondary',
    size = 'md',
    loading = false,
    iconOnly = false,
    disabled = false,
    type = 'button',
    class: className = '',
    children,
    ...rest
  }: ButtonProps = $props();

  const isDisabled = $derived(disabled || loading);
</script>

<button
  {type}
  disabled={isDisabled}
  aria-busy={loading || undefined}
  class="btn btn-{variant} btn-{size} {iconOnly ? 'btn-icon' : ''} {className}"
  {...rest}
>
  {#if loading}
    <span class="spinner" aria-hidden="true"></span>
  {/if}
  {#if children && (!iconOnly || !loading)}
    <span class="content">
      {@render children()}
    </span>
  {/if}
</button>

<style>
  .btn {
    position: relative;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: var(--space-2);
    border-radius: var(--radius-md);
    border: var(--border-width) solid transparent;
    font-weight: var(--weight-medium);
    line-height: var(--leading-none);
    white-space: nowrap;
    user-select: none;
    transition:
      background-color var(--duration-fast) var(--ease-standard),
      border-color var(--duration-fast) var(--ease-standard),
      color var(--duration-fast) var(--ease-standard),
      box-shadow var(--duration-fast) var(--ease-standard),
      transform var(--duration-instant) var(--ease-standard),
      opacity var(--duration-fast) var(--ease-standard);
  }

  .btn:active:not(:disabled) {
    transform: translateY(var(--border-width));
  }

  .btn:disabled {
    opacity: 0.52;
    cursor: not-allowed;
  }

  .content {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: var(--space-1-5);
  }

  /* Sizes */
  .btn-sm {
    height: var(--control-height-sm);
    padding: var(--space-0) var(--space-2-5);
    font-size: var(--text-xs);
    border-radius: var(--radius-sm);
  }

  .btn-md {
    height: var(--control-height-md);
    padding: var(--space-0) var(--space-3);
    font-size: var(--text-sm);
  }

  .btn-icon.btn-sm {
    width: var(--control-height-sm);
    padding: var(--space-0);
  }

  .btn-icon.btn-md {
    width: var(--control-height-md);
    padding: var(--space-0);
  }

  /* Variants */
  .btn-primary {
    background-color: var(--color-accent);
    color: var(--color-accent-contrast);
    box-shadow: var(--shadow-xs);
  }

  .btn-primary:hover:not(:disabled) {
    background-color: var(--color-accent-hover);
  }

  .btn-primary:active:not(:disabled) {
    background-color: var(--color-accent-active);
  }

  .btn-secondary {
    background-color: var(--color-surface);
    color: var(--color-text);
    border-color: var(--color-border-strong);
    box-shadow: var(--shadow-xs);
  }

  .btn-secondary:hover:not(:disabled) {
    background-color: var(--color-surface-subtle);
  }

  .btn-secondary:active:not(:disabled) {
    background-color: var(--color-surface-hover);
  }

  .btn-ghost {
    background-color: transparent;
    color: var(--color-text-muted);
  }

  .btn-ghost:hover:not(:disabled) {
    background-color: var(--color-surface-subtle);
    color: var(--color-text);
  }

  .btn-ghost:active:not(:disabled) {
    background-color: var(--color-surface-hover);
  }

  .btn-danger {
    background-color: var(--color-danger);
    color: var(--color-danger-contrast);
    box-shadow: var(--shadow-xs);
  }

  .btn-danger:hover:not(:disabled) {
    background-color: var(--color-danger-hover);
  }

  .btn-danger:active:not(:disabled) {
    background-color: var(--color-danger-active);
  }

  /* Loading spinner */
  .spinner {
    width: 1em;
    height: 1em;
    border-radius: var(--radius-full);
    border: calc(var(--border-width) * 2) solid currentColor;
    border-right-color: transparent;
    animation: btn-spin calc(var(--duration-slow) * 2.5) linear infinite;
    flex-shrink: 0;
  }

  @keyframes btn-spin {
    to {
      transform: rotate(360deg);
    }
  }
</style>
