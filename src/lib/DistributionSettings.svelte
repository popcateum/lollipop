<script lang="ts">
  import { language, t } from './i18n.svelte';
  import { Download, LoaderCircle } from '@lucide/svelte';
  import { type Distribution } from './api';
  import { updates, setAutomatic, checkForUpdate, installUpdate } from './updates.svelte';
  let { distribution }: { distribution: Distribution } = $props();
  let approved = $state<string | null>(null);
</script>
<section class="panel form-panel">
  <div class="panel-header"><div class="heading-icon"><Download size={18} /><h2>{t("앱 버전")}</h2></div><span class="muted">{distribution.version}</span></div>
  {#if distribution.updatesEnabled}
    <label class="check"><input type="checkbox" checked={updates.automatic} onchange={e => setAutomatic(e.currentTarget.checked)} /><span>{t("업데이트 자동 확인")}</span></label>
    <p class="muted">{t("앱을 열 때와 실행 중 하루에 한 번 확인합니다.")}</p>
    <button class="outline" disabled={updates.busy} onclick={() => { approved = null; void checkForUpdate(); }}>{#if updates.busy}<LoaderCircle size={14} />{/if} {t("업데이트 확인")}</button>
    {#if updates.checkedAt}<p class="muted">{t("마지막 확인")} · {new Date(updates.checkedAt).toLocaleString(language.tag)}</p>{/if}
    {#if updates.available}
      <div class="update-confirm">
        <p>{t("설치할 버전")} <strong>{updates.available}</strong></p>
        <label class="check"><input type="checkbox" disabled={updates.busy} checked={approved === updates.available} onchange={e => approved = e.currentTarget.checked ? updates.available : null} /><span>{t("검증자, 비콘, 실행 노드를 순서대로 중지하고 이 버전을 설치합니다.")}</span></label>
        <button class="primary" disabled={updates.busy || approved !== updates.available} onclick={() => { const version = approved; approved = null; if (version) void installUpdate(version); }}>{updates.installing ? t("처리 중…") : t("노드 중지 및 업데이트")}</button>
      </div>
    {:else if updates.checkedAt && !updates.error}<p role="status">{t("현재 버전이 최신입니다.")}</p>{/if}
    {#if updates.error}<p class="alert" role="alert">{updates.error}</p>{/if}
  {/if}
</section>
