<script lang="ts">
  import { t } from './i18n.svelte';
  import ToastNotice from './ToastNotice.svelte';
  import { Download, LoaderCircle } from '@lucide/svelte';
  import { desktop, errorText, applyUpdate, checkUpdate, type Distribution } from './api';
  let { distribution }: { distribution: Distribution } = $props();
  let busy = $state(false), checked = $state(false), confirm = $state(false), installed = $state(false);
  let available = $state<string | null>(null), error = $state('');
  async function check() {
    if (busy) return;
    busy = true; error = ''; checked = confirm = installed = false; available = null;
    try { available = await checkUpdate(); checked = true; }
    catch (reason) { error = errorText(reason); }
    finally { busy = false; }
  }
  async function apply() {
    if (busy || !confirm || !available) return;
    busy = true; error = '';
    try { await applyUpdate(available); installed = true; available = null; checked = false; }
    catch (reason) { error = errorText(reason); }
    finally { busy = confirm = false; }
  }
</script>
<section class="panel form-panel">
  <div class="panel-header"><div class="heading-icon"><Download size={18} /><h2>{t("앱 버전")}</h2></div><span class="muted">{distribution.version}</span></div>
  {#if distribution.updatesEnabled}
    <button class="outline" disabled={busy || !desktop} onclick={check}>{#if busy}<LoaderCircle size={14} />{/if} {t("업데이트 확인")}</button>
    {#if available}
      <div class="update-confirm">
        <p>{t("설치할 버전")} <strong>{available}</strong></p>
        <label class="check"><input type="checkbox" bind:checked={confirm} /><span>{t("실행 중인 노드와 검증자를 순서대로 정지하고 이 버전을 설치합니다.")}</span></label>
        <button class="primary" disabled={busy || !confirm} onclick={apply}>{t("노드 중지 및 업데이트")}</button>
      </div>
    {:else if checked}<ToastNotice message={t("현재 버전이 최신입니다.")} />
    {:else if installed}<ToastNotice message={t("업데이트 설치를 완료했습니다.")} />{/if}
    {#if error}<ToastNotice message={error} kind="error" />{/if}
  {/if}
</section>
