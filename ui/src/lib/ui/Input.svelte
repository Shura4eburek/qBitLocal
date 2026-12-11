<script lang="ts">
  import type { Snippet } from 'svelte';
  import type { HTMLInputAttributes } from 'svelte/elements';

  export interface InputProps extends HTMLInputAttributes {
    value?: string;
    label?: string;
    hint?: string;
    error?: string;
    monospace?: boolean;
    leading?: Snippet;
    trailing?: Snippet;
  }

  let fallbackId = `qbl-input-${Math.random().toString(36).slice(2, 9)}`;

  let {
    value = $bindable(''),
    label,
    hint,
    error,
    monospace = false,
    leading,
    trailing,
    id,
    disabled = false,
    class: className = '',
    ...rest
  }: InputProps = $props();

  const inputId = $derived(id ?? fallbackId);
  const messageId = $derived(error || hint ? `${inputId}-msg` : undefined);
</script>

<div class="field {className}">
  {#if label}
    <label class="label" for={inputId}>{label}</label>
  {/if}

  <div class="control {error ? 'has-error' : ''} {disabled ? 'is-disabled' : ''}">
    {#if leading}
      <span class="affix affix-leading">
        {@render leading()}
      </span>
    {/if}

    <input
      id={inputId}
      bind:value
      {disabled}
      aria-invalid={error ? 'true' : undefined}
      aria-describedby={messageId}
      class="input {monospace ? 'is-mono' : ''}"
      {...rest}
    />

    {#if trailing}
      <span class="affix affix-trailing">
        {@render trailing()}
      </span>
    {/if}
  </div>

  {#if error}
    <p id={messageId} class="message message-error" role="alert">{error}</p>
  {:else if hint}
    <p id={messageId} class="message message-hint">{hint}</p>
  {/if}
</div>

<style>
  .field {
    display: flex;
    flex-direction: column;
    gap: var(--space-1-5);
    width: 100%;
  }

  .label {
    font-size: var(--text-sm);
    font-weight: var(--weight-medium);
    color: var(--color-text);
    line-height: var(--leading-tight);
  }

  .control {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    height: var(--control-height-md);
    padding: var(--space-0) var(--space-3);
    background-color: var(--color-surface);
    border: var(--border-width) solid var(--color-border-strong);
    border-radius: var(--radius-md);
    box-shadow: var(--shadow-xs);
    transition:
      border-color var(--duration-fast) var(--ease-standard),
      box-shadow var(--duration-fast) var(--ease-standard),
      background-color var(--duration-fast) var(--ease-standard);
  }

  .control:hover:not(.is-disabled):not(.has-error) {
    border-color: var(--color-text-subtle);
  }

  .control:focus-within {
    border-color: var(--color-accent);
    box-shadow: 0 0 0 var(--focus-ring-width) var(--color-focus-ring);
  }

  .control.has-error {
    border-color: var(--color-danger);
  }

  .control.has-error:focus-within {
    border-color: var(--color-danger);
    box-shadow: 0 0 0 var(--focus-ring-width) var(--color-danger-subtle);
  }

  .control.is-disabled {
    background-color: var(--color-surface-subtle);
    opacity: 0.6;
    cursor: not-allowed;
  }

  .input {
    width: 100%;
    min-width: 0;
    height: 100%;
    border: none;
    background: transparent;
    color: var(--color-text);
    font-size: var(--text-sm);
    padding: var(--space-0);
  }

  .input:focus-visible {
    outline: none;
    box-shadow: none;
  }

  .input::placeholder {
    color: var(--color-text-subtle);
  }

  .input:disabled {
    cursor: not-allowed;
  }

  .input.is-mono {
    font-family: var(--font-mono);
    font-size: var(--text-xs);
  }

  .affix {
    display: inline-flex;
    align-items: center;
    color: var(--color-text-muted);
    flex-shrink: 0;
  }

  .message {
    font-size: var(--text-xs);
    line-height: var(--leading-normal);
  }

  .message-hint {
    color: var(--color-text-muted);
  }

  .message-error {
    color: var(--color-danger);
  }
</style>
