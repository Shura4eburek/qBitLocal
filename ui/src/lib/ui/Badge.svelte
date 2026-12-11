<script lang="ts">
  import type { Snippet } from 'svelte';
  import type { HTMLAttributes } from 'svelte/elements';

  export interface BadgeProps extends HTMLAttributes<HTMLSpanElement> {
    variant?: 'neutral' | 'success' | 'warning' | 'accent' | 'danger';
    size?: 'sm' | 'md';
    dot?: boolean;
    children?: Snippet;
  }

  let {
    variant = 'neutral',
    size = 'md',
    dot = false,
    class: className = '',
    children,
    ...rest
  }: BadgeProps = $props();
</script>

<span class="badge badge-{variant} badge-{size} {className}" {...rest}>
  {#if dot}
    <span class="dot" aria-hidden="true"></span>
  {/if}
  {#if children}
    {@render children()}
  {/if}
</span>

<style>
  .badge {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1-5);
    border-radius: var(--radius-full);
    font-weight: var(--weight-medium);
    line-height: var(--leading-none);
    white-space: nowrap;
    border: var(--border-width) solid transparent;
  }

  .badge-sm {
    padding: var(--space-0-5) var(--space-2);
    font-size: var(--text-xs);
  }

  .badge-md {
    padding: var(--space-1) var(--space-2-5);
    font-size: var(--text-xs);
  }

  .dot {
    width: var(--space-1-5);
    height: var(--space-1-5);
    border-radius: var(--radius-full);
    background-color: currentColor;
    flex-shrink: 0;
  }

  .badge-neutral {
    background-color: var(--color-surface-subtle);
    color: var(--color-text-muted);
    border-color: var(--color-border);
  }

  .badge-accent {
    background-color: var(--color-accent-subtle);
    color: var(--color-accent);
  }

  .badge-success {
    background-color: var(--color-success-subtle);
    color: var(--color-success);
  }

  .badge-warning {
    background-color: var(--color-warning-subtle);
    color: var(--color-warning);
  }

  .badge-danger {
    background-color: var(--color-danger-subtle);
    color: var(--color-danger);
  }
</style>
