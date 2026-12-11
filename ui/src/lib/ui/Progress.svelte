<script lang="ts">
  export interface ProgressProps {
    value?: number;
    max?: number;
    indeterminate?: boolean;
    size?: 'sm' | 'md';
    tone?: 'accent' | 'success' | 'warning' | 'danger';
    label?: string;
    class?: string;
  }

  let {
    value = 0,
    max = 100,
    indeterminate = false,
    size = 'md',
    tone = 'accent',
    label,
    class: className = '',
  }: ProgressProps = $props();

  const percent = $derived.by(() => {
    if (max <= 0) return 0;
    const clamped = Math.min(Math.max(value, 0), max);
    return (clamped / max) * 100;
  });
</script>

<div
  class="progress progress-{size} tone-{tone} {className}"
  role="progressbar"
  aria-label={label}
  aria-valuemin={0}
  aria-valuemax={max}
  aria-valuenow={indeterminate ? undefined : Math.round(value)}
>
  {#if indeterminate}
    <div class="bar bar-indeterminate"></div>
  {:else}
    <div class="bar bar-determinate" style:width="{percent}%"></div>
  {/if}
</div>

<style>
  .progress {
    position: relative;
    width: 100%;
    overflow: hidden;
    background-color: var(--color-surface-subtle);
    border-radius: var(--radius-full);
  }

  .progress-sm {
    height: var(--space-1);
  }

  .progress-md {
    height: var(--space-1-5);
  }

  .bar {
    height: 100%;
    border-radius: var(--radius-full);
    background-color: var(--progress-color);
  }

  .bar-determinate {
    transition: width var(--duration-normal) var(--ease-out);
  }

  .bar-indeterminate {
    position: absolute;
    inset-block: var(--space-0);
    width: 38%;
    animation: progress-slide calc(var(--duration-slow) * 4.5) var(--ease-in-out) infinite;
  }

  .tone-accent {
    --progress-color: var(--color-accent);
  }

  .tone-success {
    --progress-color: var(--color-success);
  }

  .tone-warning {
    --progress-color: var(--color-warning);
  }

  .tone-danger {
    --progress-color: var(--color-danger);
  }

  @keyframes progress-slide {
    0% {
      transform: translateX(-110%);
    }
    100% {
      transform: translateX(320%);
    }
  }
</style>
