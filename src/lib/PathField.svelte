<script lang="ts">
  import { t } from './i18n.svelte';
  import ToastNotice from './ToastNotice.svelte';
  import { FolderOpen } from '@lucide/svelte';
  import { desktop, errorText, pickPath } from './api';
  let { label, value = $bindable(''), directory = true, placeholder = '', disabled = false }:
    { label: string; value?: string; directory?: boolean; placeholder?: string; disabled?: boolean } = $props();
  const id = $props.id();
  let error = $state('');
  async function browse() {
    error = '';
    try {
      const selected = await pickPath(directory);
      if (typeof selected === 'string') value = selected;
    } catch (reason) { error = errorText(reason); }
  }
</script>

<div class="field">
  <label for={id}>{label}</label>
  <span class="input-group">
    <input {id} bind:value {placeholder} {disabled} spellcheck="false" autocomplete="off" />
    <button type="button" class="browse" onclick={browse} disabled={disabled || !desktop} aria-label={label + t(" 찾아보기")}>
      <FolderOpen size={16} aria-hidden="true" /> {t("찾아보기")}
    </button>
  </span>
</div>
{#if error}<ToastNotice message={error} kind="error" />{/if}
