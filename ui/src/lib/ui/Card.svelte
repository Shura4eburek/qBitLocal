<script lang="ts">
  import type { Snippet } from 'svelte';
  import type { HTMLAttributes } from 'svelte/elements';

  export interface CardProps extends HTMLAttributes<HTMLDivElement> {
    padding?: 'none' | 'sm' | 'md' | 'lg';
    elevated?: boolean;
    interactive?: boolean;
    header?: Snippet;
    footer?: Snippet;
    children?: Snippet;
  }

  let {
    padding = 'md',
    elevated = false,
    interactive = false,
    class: className = '',
    header,
    footer,
    children,
    ...rest
  }: CardProps = $props();
</script>

<div
  class="card pad-{padding} {elevated ? 'card-elevated' : ''} {interactive ? 'card-interactive' : ''} {className}"
  {...rest}
>
  {#if header}
    <div class="card-header">
      {@render header()}
    </div>
  {/if}

  {#if children}
    <div class="card-body">
      {@render children()}
    </div>
  {/if}

  {#if footer}
    <div class="card-footer">
      {@render footer()}
    </div>
  {/if}
</div>

<style>
  .card {
    background-color: var(--color-surface);
    border: var(--border-width) solid var(--color-border);
    border-radius: var(--radius-lg);
    box-shadow: var(--shadow-xs);
    transition:
      background-color var(--duration-fast) var(--ease-standard),
      border-color var(--duration-fast) var(--ease-standard),
      box-shadow var(--duration-fast) var(--ease-standard);
  }

  .card-elevated {
    background-color: var(--color-surface-elevated);
    box-shadow: var(--shadow-sm);
  }

  .card-interactive:hover {
    border-color: var(--color-border-strong);
    box-shadow: var(--shadow-md);
  }

  .pad-none {
    --card-pad: var(--space-0);
  }

  .pad-sm {
    --card-pad: var(--space-3);
  }

  .pad-md {
    --card-pad: var(--space-4);
  }

  .pad-lg {
    --card-pad: var(--space-6);
  }

  .card-body {
    padding: var(--card-pad);
  }

  .card-header {
    padding: var(--card-pad);
    border-bottom: var(--border-width) solid var(--color-border);
  }

  .card-footer {
    padding: var(--card-pad);
    border-top: var(--border-width) solid var(--color-border);
  }
</style>
