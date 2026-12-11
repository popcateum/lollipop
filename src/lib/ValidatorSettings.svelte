<script lang="ts">
  import { t } from './i18n.svelte';
  import { onMount, untrack } from 'svelte';
  import { Save } from '@lucide/svelte';
  import PathField from './PathField.svelte';
  import { errorText, saveSettings, type Settings } from './api';
  let { settings, close, onsave }: { settings: Settings; close: () => void; onsave: (prefs: Settings) => void } = $props();
  const initial = untrack(() => ({ ...settings }));
  let fee = $state(initial.feeRecipient ?? ''), file = $state(initial.walletPasswordFile ?? '');
  let graffiti = $state(initial.graffiti ?? ''), doppelganger = $state(initial.doppelganger ?? false);
  let create = $state(false), password = $state(''), confirmation = $state('');
  let busy = $state(false), error = $state(''), dialog: HTMLDialogElement;
  const bytes = $derived(new TextEncoder().encode(graffiti).length);
  onMount(() => { dialog.showModal(); });
  async function submit(e: SubmitEvent) {
    e.preventDefault();
    if (busy) return;
    error = '';
    if (create && password !== confirmation) { error = t("두 지갑 암호가 일치하지 않습니다."); return; }
    if (bytes > 32) { error = t("블록 메시지를 32바이트 이하로 줄이세요."); return; }
    busy = true;
    try {
      const saved = await saveSettings({ ...initial, feeRecipient: fee.trim() || null,
        walletPasswordFile: create ? null : file.trim() || null, graffiti, doppelganger }, initial.dataDir, create ? password : null);
      password = confirmation = '';
      onsave(saved); close();
    } catch (reason) { error = errorText(reason); }
    finally { busy = false; }
  }
</script>
<dialog class="launch-dialog" bind:this={dialog} aria-labelledby="validator-settings-title" oncancel={e => { e.preventDefault(); if (!busy) close(); }}>
  <form onsubmit={submit}>
    <header><h2 id="validator-settings-title">{t("검증자 실행 설정")}</h2><p class="help">{t("저장한 값은 poprysm validator를 다음에 시작할 때 적용됩니다.")}</p></header>
    <div class="launch-scroll">
      <label class="field"><span>{t("수수료 수령 주소")}</span><input bind:value={fee} pattern={'0x[0-9a-fA-F]{40}'} placeholder="0x…" autocomplete="off" spellcheck="false" /><small>--suggested-fee-recipient</small></label>
      <fieldset class="beacon-sync-mode"><legend>{t("지갑 잠금 해제")}</legend>
        <div><label><input type="radio" bind:group={create} value={false} /> {t("기존 암호 파일 선택")}</label>
        <label><input type="radio" bind:group={create} value={true} /> {t("암호 파일 만들기")}</label></div>
      </fieldset>
      {#if create}
        <p class="help">{t("현재 프로필에 지갑 암호를 담은 파일을 저장합니다. 이미 가져온 지갑은 기존 지갑 암호를 입력하세요.")}</p>
        <div class="field-pair"><label class="field"><span>{t("지갑 암호")}</span><input type="password" required minlength="8" bind:value={password} autocomplete="new-password" /></label>
        <label class="field"><span>{t("지갑 암호 확인")}</span><input type="password" required minlength="8" bind:value={confirmation} autocomplete="new-password" /></label></div>
      {:else}
        <PathField label={t("지갑 암호 파일")} bind:value={file} directory={false} placeholder={t("현재 검증자 지갑의 암호 파일")} />
      {/if}
      <label class="field"><span>{t("블록 메시지 (graffiti)")}</span><input bind:value={graffiti} placeholder={t("제안 블록에 남길 메시지 (선택)")} /><small>--graffiti · {bytes} {t("/ 32 바이트")}</small></label>
      <label class="check"><input type="checkbox" bind:checked={doppelganger} /> {t("시작 시 같은 키의 다른 서명기 감지 (doppelganger)")}</label>
      {#if error}<p class="alert" role="alert">{error}</p>{/if}
    </div>
    <footer><div class="form-actions"><button type="button" class="outline" onclick={close} disabled={busy}>{t("취소")}</button>
      <button type="submit" class="primary" disabled={busy || bytes > 32}><Save size={15} /> {busy ? t("저장 중…") : t("설정 저장")}</button></div></footer>
  </form>
</dialog>
