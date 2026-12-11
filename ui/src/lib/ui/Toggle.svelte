<script lang="ts">
  export interface ToggleProps {
    checked?: boolean;
    label?: string;
    description?: string;
    disabled?: boolean;
    id?: string;
    class?: string;
    onchange?: (checked: boolean) => void;
  }

  let fallbackId = `qbl-toggle-${Math.random().toString(36).slice(2, 9)}`;

  let {
    checked = $bindable(false),
    label,
    description,
    disabled = false,
    id,
    class: className = '',
    onchange,
  }: ToggleProps = $props();

  const toggleId = $derived(id ?? fallbackId);

  function handleToggle() {
    if (disabled) return;
    checked = !checked;
    onchange?.(checked);
  }
</script>

<div class="toggle-row {disabled ? 'is-disabled' : ''} {className}">
  {#if label || description}
    <label class="meta" for={toggleId}>
      {#if label}
        <span class="label">{label}</span>
      {/if}
      {#if description}
        <span class="description">{description}</span>
      {/if}
    </label>
  {/if}

  <button
    id={toggleId}
    type="button"
    role="switch"
    aria-checked={checked}
    aria-label={label ?? 'Toggle'}
    {disabled}
    class="track {checked ? 'is-checked' : ''}"
    onclick={handleToggle}
  >
    <span class="thumb"></span>
  </button>
</div>

<style>
  .toggle-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-4);
  }

  .toggle-row.is-disabled {
    opacity: 0.56;
  }

  .meta {
    display: flex;
    flex-direction: column;
    gap: var(--space-0-5);
    cursor: pointer;
  }

  .toggle-row.is-disabled .meta {
    cursor: not-allowed;
  }

  .label {
    font-size: var(--text-sm);
    font-weight: var(--weight-medium);
    color: var(--color-text);
    line-height: var(--leading-tight);
  }

  .description {
    font-size: var(--text-xs);
    color: var(--color-text-muted);
    line-height: var(--leading-normal);
  }

  .track {
    position: relative;
    display: inline-flex;
    align-items: center;
    flex-shrink: 0;
    width: calc(var(--space-8) + var(--space-1));
    height: var(--space-5);
    padding: var(--space-0-5);
    border-radius: var(--radius-full);
    background-color: var(--color-surface-hover);
    border: var(--border-width) solid var(--color-border-strong);
    transition:
      background-color var(--duration-fast) var(--ease-standard),
      border-color var(--duration-fast) var(--ease-standard);
  }

  .track:disabled {
    cursor: not-allowed;
  }

  .track.is-checked {
    background-color: var(--color-accent);
    border-color: var(--color-accent);
  }

  .thumb {
    width: calc(var(--space-4) - var(--space-0-5));
    height: calc(var(--space-4) - var(--space-0-5));
    border-radius: var(--radius-full);
    background-color: var(--color-accent-contrast);
    box-shadow: var(--shadow-xs);
    transform: translateX(var(--space-0));
    transition: transform var(--duration-fast) var(--ease-out);
  }

  .track.is-checked .thumb {
    transform: translateX(var(--space-4));
  }
</style>
