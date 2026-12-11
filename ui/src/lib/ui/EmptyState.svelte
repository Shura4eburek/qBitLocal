<script lang="ts">
  import type { Snippet } from 'svelte';

  export interface EmptyStateProps {
    title: string;
    description?: string;
    icon?: Snippet;
    action?: Snippet;
    class?: string;
  }

  let {
    title,
    description,
    icon,
    action,
    class: className = '',
  }: EmptyStateProps = $props();
</script>

<div class="empty {className}">
  {#if icon}
    <div class="icon-well" aria-hidden="true">
      {@render icon()}
    </div>
  {/if}

  <div class="text">
    <h3 class="title">{title}</h3>
    {#if description}
      <p class="description">{description}</p>
    {/if}
  </div>

  {#if action}
    <div class="action">
      {@render action()}
    </div>
  {/if}
</div>

<style>
  .empty {
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    text-align: center;
    gap: var(--space-3);
    padding: var(--space-10) var(--space-6);
  }

  .icon-well {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: var(--space-12);
    height: var(--space-12);
    border-radius: var(--radius-lg);
    background-color: var(--color-surface-subtle);
    border: var(--border-width) solid var(--color-border);
    color: var(--color-text-muted);
  }

  .text {
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
    max-width: calc(var(--space-16) * 5.5);
  }

  .title {
    font-size: var(--text-md);
    font-weight: var(--weight-semibold);
    color: var(--color-text);
  }

  .description {
    font-size: var(--text-sm);
    color: var(--color-text-muted);
    line-height: var(--leading-normal);
  }

  .action {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: var(--space-2);
    margin-top: var(--space-1);
  }
</style>
