<script lang="ts">
  import { t } from './i18n.svelte';
  import ToastNotice from './ToastNotice.svelte';
  import { Save, SlidersHorizontal } from '@lucide/svelte';
  import PathField from './PathField.svelte';
  import { desktop, errorText, saveSettings, type Settings } from './api';
  let { settings, profileName, onsave, openValidator }: { openValidator: () => void; settings: Settings; profileName?: string; onsave: (value: Settings) => void } = $props();
  let dataDir = $state(''), groupStartValidator = $state(false);
  let saving = $state(false), error = $state(''), success = $state(false);
  $effect(() => {
    dataDir = settings.dataDir;
    groupStartValidator = settings.groupStartValidator;
  });
  async function submit(event: SubmitEvent) {
    event.preventDefault();
    if (!desktop || saving) return;
    error = ''; success = false; saving = true;
    try {
      const path = dataDir.trim();
      const validator = path === settings.dataDir ? settings : { feeRecipient: null, walletPasswordFile: null, graffiti: '', doppelganger: false };
      const saved = await saveSettings({ ...validator, dataDir: path, groupStartValidator: path === settings.dataDir && groupStartValidator }, settings.dataDir);
      onsave(saved);
      success = true;
    } catch (reason) { error = errorText(reason); }
    finally { saving = false; }
  }
</script>

<section class="panel form-panel">
  <div class="panel-header"><div class="heading-icon"><SlidersHorizontal size={19} /><h2>{t("노드 프로필")}</h2></div><span class="muted">{profileName ?? t("네트워크 확인 대기")}</span></div>
  <form onsubmit={submit} oninput={() => { success = false; }}>
    <PathField label={t("데이터 폴더")} bind:value={dataDir} placeholder={t("체인 데이터와 로그를 저장할 절대 경로")} />
    <p class="field-note">{t("실행·비콘 데이터, 검증자 지갑과 로그가 저장됩니다. 경로를 변경하기 전에 노드를 중지하세요.")}</p>
    <label class="check boot-confirm"><input type="checkbox" bind:checked={groupStartValidator} disabled={dataDir.trim() !== settings.dataDir} />
      <span>{t("일괄 시작 시 검증자도 함께 실행")}</span></label>
    <p class="field-note">{t("개요와 트레이의 일괄 시작에 적용됩니다. 같은 키의 다른 서명기를 중지하고 이전한 키의 슬래싱 방지 이력을 복원한 뒤 켜세요.")}</p>
    <div class="form-actions"><button type="button" class="outline" onclick={openValidator}>{t("검증자 실행 설정")}</button><button type="submit" class="primary" disabled={!desktop || saving || !dataDir.trim()}><Save size={15} /> {saving ? t("저장 중…") : t("설정 저장")}</button></div>
    {#if error}<ToastNotice message={error} kind="error" />{/if}
    {#if success}<ToastNotice message={t("프로필을 저장했습니다.")} />{/if}
  </form>
</section>
