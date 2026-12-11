<script lang="ts">
  import { t, language } from './i18n.svelte';
  import { onMount } from 'svelte';
  import { KeyRound, RefreshCw, Search, Trash2 } from '@lucide/svelte';
  import { errorText, getValidatorParticipation, listImportedValidatorKeys } from './api';

  let { profile, selectKey, openSettings, beaconReady, canRemove, validatorStopped, removeKeys }: {
    profile: string;
    selectKey: (key: string) => void;
    openSettings: () => void;
    canRemove: boolean;
    beaconReady: boolean;
    validatorStopped: boolean;
    removeKeys: (profile: string, pubkeys: string[], all: boolean) => Promise<string[]>;
  } = $props();
  let keys = $state<string[]>([]);
  let loading = $state(true), error = $state('');
  let selected = $state<string[]>([]), targets = $state<string[]>([]), all = $state(false);
  let removing = $state(false), removalError = $state('');
  let dialog: HTMLDialogElement;

  let participation = $state<number | null>(null), participationError = $state('');
  $effect(() => {
    const list = [...keys], currentProfile = profile;
    participation = null;
    participationError = '';
    if (!beaconReady || loading || error || !list.length) return;
    let live = true, timer: ReturnType<typeof setTimeout>;
    async function update() {
      try {
        const result = await getValidatorParticipation(currentProfile, list);
        if (live) { participation = result; participationError = ''; }
      } catch (reason) {
        if (live) { participation = null; participationError = errorText(reason); }
      } finally { if (live) timer = setTimeout(update, 60_000); }
    }
    void update();
    return () => { live = false; clearTimeout(timer); };
  });

  function chooseKeys(list: string[], entireWallet = false) {
    if (!list.length || !canRemove || removing) return;
    targets = [...list];
    all = entireWallet;
    removalError = '';
    dialog.showModal();
  }

  async function confirmRemoval() {
    if (!targets.length || !canRemove || removing) return;
    removing = true;
    removalError = '';
    try {
      keys = await removeKeys(profile, [...targets], all);
      selected = [];
      dialog.close();
    } catch (reason) { removalError = errorText(reason); }
    finally { removing = false; }
  }

  async function refresh() {
    selected = [];
    loading = true;
    error = '';
    try { keys = await listImportedValidatorKeys(profile); }
    catch (reason) { keys = []; error = errorText(reason); }
    finally { loading = false; }
  }

  onMount(() => { void refresh(); });
</script>

<section class="panel form-panel" aria-labelledby="imported-keys-title">
  <div class="panel-header">
    <div class="heading-icon"><KeyRound size={18} /><h2 id="imported-keys-title">{t("가져온 검증자 키")}</h2></div>
    <button type="button" class="outline" onclick={refresh} disabled={loading || removing}><RefreshCw size={15} />{t("새로고침")}</button>
  </div>
  <div aria-live="polite">
    {#if loading}
      <p class="help">{t("검증자 지갑을 읽는 중…")}</p>
    {:else if error}
      <p class="alert">{error}</p>
      <button type="button" class="text-button" onclick={openSettings}>{t("검증자 설정 열기")}</button>
    {:else if keys.length === 0}
      <p class="help">{t("이 프로필에 가져온 검증자 키가 없습니다.")}</p>
    {:else}
      <p class="help">{t("이 프로필에 등록된 공개키 {0}개", keys.length.toLocaleString(language.tag))}</p>
      {#if !validatorStopped}<p class="help">{t("검증자가 완전히 중지되면 키를 제거할 수 있습니다.")}</p>{/if}
    {/if}
  </div>
  {#if !loading && !error}
    <div class="participation">
      <strong>{t("이 프로필의 활성 검증자 키")}</strong>
      {#if !keys.length}<span>{t("0개")}</span>
      {:else if !beaconReady}<span>{t("비콘 동기화 대기 중")}</span>
      {:else if participationError}<span>{t("조회 실패 ·")} {participationError}</span>
      {:else if participation !== null}<span>{t("{0}개", participation.toLocaleString(language.tag))}</span>
      {:else}<span>{t("조회 중…")}</span>{/if}
    </div>
  {/if}
  {#if !loading && !error && keys.length > 0}
    <div class="bulk-actions">
      <label><input type="checkbox" checked={selected.length === keys.length} indeterminate={selected.length > 0 && selected.length < keys.length}
        onchange={e => selected = e.currentTarget.checked ? [...keys] : []} disabled={!canRemove} /> {t("전체 선택")}</label>
      <button class="outline remove" disabled={!canRemove || !selected.length} onclick={() => chooseKeys(selected)}>{t("선택 제거 (")}{selected.length})</button>
      <button class="outline remove" disabled={!canRemove} onclick={() => chooseKeys(keys, true)}>{t("전체 제거")}</button>
    </div>
    <ul class="funding-items imported-keys">
      {#each keys as key (key)}
        <li class="funding-row">
          <label class="key-choice"><input type="checkbox" bind:group={selected} value={key} aria-label={key + t(" 선택")} disabled={!canRemove} /><code>{key}</code></label>
          <div class="key-actions">
            <button type="button" class="outline" onclick={() => selectKey(key)} aria-label={key + t(" 상태 조회로 이동")}><Search size={14} />{t("상태 조회로 이동")}</button>
            <button type="button" class="outline remove" disabled={!canRemove || removing} onclick={() => chooseKeys([key])} aria-label={key + t(" 키 제거")}><Trash2 size={14} />{t("키 제거")}</button>
          </div>
        </li>
      {/each}
    </ul>
  {/if}
</section>

<dialog class="launch-dialog reset-dialog" bind:this={dialog} aria-labelledby="remove-key-title"
  onclose={() => { targets = []; }} oncancel={event => { if (removing) event.preventDefault(); }}>
  <header><h2 id="remove-key-title">{all ? t("전체 검증자 키 {0}개를 제거할까요?", targets.length) : t("선택한 검증자 키 {0}개를 제거할까요?", targets.length)}</h2></header>
  <div class="launch-scroll">
    <ul class="target-list">{#each targets as key}<li><code class="selected-key">{key}</code></li>{/each}</ul>
    <p>{t("현재 프로필의 지갑에서 선택한 서명 키를 제거합니다. 다시 가져오려면 원본 키스토어와 암호 또는 복구 문구가 필요합니다.")}</p>
    <p class="help">{t("슬래싱 방지 이력은 계속 내보낼 수 있습니다. 온체인 검증자 종료와 출금은 별도 절차입니다.")}</p>
    {#if removalError}<p class="alert" role="alert">{removalError}</p>{/if}
  </div>
  <footer><div class="form-actions">
    <button type="button" class="outline" disabled={removing} onclick={() => dialog.close()}>{t("취소")}</button>
    <button type="button" class="primary confirm-remove" disabled={removing || !canRemove} onclick={confirmRemoval}>{removing ? t("제거 중…") : t("확인 후 제거")}</button>
  </div></footer>
</dialog>

<style>
  .participation { display: flex; gap: 8px 16px; align-items: baseline; flex-wrap: wrap; padding: 10px 0; }
  .bulk-actions, .key-choice { display: flex; gap: 8px; align-items: center; }
  .bulk-actions { flex-wrap: wrap; margin-top: 12px; }
  .key-choice { min-width: 0; }
  .target-list { max-height: 12rem; overflow: auto; padding-inline-start: 1.5rem; }
  .imported-keys { padding: 0; margin-bottom: 0; }
  .imported-keys code { min-width: 0; }
  .key-actions { display: flex; flex: 0 0 auto; flex-wrap: wrap; gap: 8px; }
  .selected-key { font: 13px/1.6 var(--mono); overflow-wrap: anywhere; user-select: text; }
  .remove:enabled { color: #922c39; }
  .confirm-remove { background: #ffe0e1; }
  @media (max-width: 700px) { .imported-keys li { align-items: flex-start; flex-direction: column; } }
</style>
