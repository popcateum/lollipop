<script lang="ts">
  import { t } from './i18n.svelte';
  import ToastNotice from './ToastNotice.svelte';
  import Select from './Select.svelte';
  import { Download, Power } from '@lucide/svelte';
  import { desktop, pickPath, errorText, exportBootService, getBootRoles, setBootRoles, type BootMode, type Settings } from './api';
  let { settings }: { settings: Settings } = $props();
  let mode = $state<BootMode>('off'), saved = $state<BootMode | undefined>();
  let busy = $state(false), error = $state(''), result = $state(''), signerChecked = $state(false);

  async function load(event: Event) {
    if (!(event.currentTarget as HTMLDetailsElement).open || !desktop || saved !== undefined || busy) return;
    busy = true; error = '';
    try { saved = mode = await getBootRoles(); }
    catch (reason) { error = errorText(reason); }
    finally { busy = false; }
  }
  async function apply() {
    busy = true; error = result = '';
    try {
      await setBootRoles(mode); saved = mode; signerChecked = false;
      result = t("부팅 시 실행할 역할을 저장했습니다.");
    } catch (reason) { error = errorText(reason); }
    finally { busy = false; }
  }
  async function exportFile() {
    busy = true; error = result = '';
    try {
      const path = await pickPath(true);
      if (typeof path === 'string') result = t("서비스 설치 파일을 저장했습니다. ") + await exportBootService(path);
    } catch (reason) { error = errorText(reason); }
    finally { busy = false; }
  }
</script>
<details class="panel form-panel boot-panel" ontoggle={load}>
  <summary><Power size={17} /> {t("부팅 서비스")}</summary>
  <p class="help">{t("현재 계정용 서비스 설정을 내보내고 운영체제에서 설치하면 로그인 전에도 노드 관리자가 시작됩니다.")}</p>
  <Select label={t("부팅 시 실행할 역할")} showLabel bind:value={mode} disabled={busy || saved === undefined}
    onchange={() => { signerChecked = false; result = ''; }} options={[
      { value: 'off', label: t("자동 시작 끄기") }, { value: 'node', label: t("실행·비콘 노드") },
      { value: 'validator', label: t("실행·비콘·검증자"), disabled: !settings.feeRecipient || !settings.walletPasswordFile },
    ]} />
  {#if mode === 'validator' && saved !== mode}<label class="check boot-confirm"><input type="checkbox" bind:checked={signerChecked} /><span>{t("다른 서명기를 중지했고 이 장비에서만 자동으로 검증자를 시작합니다.")}</span></label>{/if}
  <div class="form-actions boot-actions">
    <button class="outline" disabled={!desktop || busy} onclick={exportFile}><Download size={15} /> {t("설치 파일 내보내기")}</button>
    <button class="primary" disabled={!desktop || busy || saved === undefined || saved === mode || (mode === 'validator' && !signerChecked)} onclick={apply}>{t("역할 저장")}</button>
  </div>
  {#if result}<ToastNotice message={result} />{/if}{#if error}<ToastNotice message={error} kind="error" />{/if}
</details>
