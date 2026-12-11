<script lang="ts">
  import { untrack } from 'svelte';
  import { notify } from './toasts';
  let { message, kind = 'success' }: {message: string; kind?: 'error' | 'success'} = $props();
  $effect(() => {
    const text = message, severity = kind;
    if (text) untrack(() => notify(text, severity));
  });
</script>
