<script lang="ts">
  import { t } from './i18n.svelte';
  import { CircleCheck, CircleAlert, X } from '@lucide/svelte';
  import { fade } from 'svelte/transition';
  import { toasts, dismiss } from './toasts';
  function expire(node: HTMLElement, {id, delay}: {id: number; delay: number}) {
    let timer: ReturnType<typeof setTimeout>;
    function pause() { clearTimeout(timer); }
    function resume() {
      pause();
      if (!node.matches(':hover, :focus-within')) timer = setTimeout(() => dismiss(id), delay);
    }
    resume();
    node.addEventListener('pointerenter', pause);
    node.addEventListener('pointerleave', resume);
    node.addEventListener('focusin', pause);
    node.addEventListener('focusout', resume);
    return { destroy() {
      pause();
      node.removeEventListener('pointerenter', pause); node.removeEventListener('pointerleave', resume);
      node.removeEventListener('focusin', pause); node.removeEventListener('focusout', resume);
    }};
  }
</script>

<div class="toast-layer" aria-label={t("알림")}>
  {#each $toasts as toast (toast.id)}
    <div class="toast" class:failure={toast.kind === 'error'} transition:fade={{duration: 140}}
      use:expire={{id:toast.id, delay:toast.kind === 'error' ? 7000 : 4000}}>
      {#if toast.kind === 'error'}<CircleAlert size={19} />{:else}<CircleCheck size={19} />{/if}
      <span role={toast.kind === 'error' ? 'alert' : 'status'}>{toast.message}</span>
      <button aria-label={t("알림 닫기")} onclick={() => dismiss(toast.id)}><X size={16}/></button>
    </div>
  {/each}
</div>
