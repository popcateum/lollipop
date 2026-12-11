<script lang="ts">
  import { t } from './i18n.svelte';
  import ToastNotice from './ToastNotice.svelte';
  import { Database, Trash2 } from '@lucide/svelte';
  import { errorText, type NodeStatus, type SyncScope } from './api';
  let { profile, name, nodes, available, reset }: {profile: string; name?: string; nodes: NodeStatus[]; available: boolean; reset: (profile: string, scope: SyncScope) => Promise<void>} = $props();
  let options = $derived([
    { value: 'execution', label: t("실행 노드 동기화 데이터") },
    { value: 'beacon', label: t("비콘 노드 동기화 데이터") },
    { value: 'peerId', label: t("비콘 피어 ID (network-keys)") },
  ] as const);
  let selected = $state<(typeof options)[number]['value'][]>([]);
  let pending = $state(false), error = $state(''), result = $state('');
  let dialog: HTMLDialogElement;
  let execution = $derived(selected.includes('execution'));
  let beacon = $derived(selected.includes('beacon'));
  let peerId = $derived(selected.includes('peerId'));
  let label = $derived(options.filter(o => selected.includes(o.value)).map(o => o.label).join(', '));
  let blocked = $derived(selected.length > 0 && nodes.some(n => (execution || n.role !== 'execution') && (n.running || n.pid != null || n.ownershipUncertain)));
  async function confirm() {
    if (!selected.length || pending || !available || blocked) return;
    const scope: SyncScope = peerId ? { withBeaconPeerId: { execution, beacon } }
      : execution && beacon ? 'both' : execution ? 'execution' : 'beacon';
    pending = true; error = result = '';
    try {
      await reset(profile, scope);
      result = label + t(" 초기화를 완료했습니다.");
      dialog.close();
      selected = [];
    } catch (reason) { error = errorText(reason); }
    finally { pending = false; }
  }
</script>
<section class="panel form-panel" aria-labelledby="reset-title">
  <div class="heading-icon"><Database size={19} /><h2 id="reset-title">{t("동기화 데이터 초기화")}</h2></div>
  <div class="reset-controls">
    <fieldset class="reset-targets" disabled={pending}>
      <legend>{t("초기화할 항목")}</legend>
      {#each options as option}
        <label><input type="checkbox" bind:group={selected} value={option.value} /> {option.label}</label>
      {/each}
    </fieldset>
    <p class="help">{t("피어 ID만 선택하면 동기화 진행 상태를 유지하고, 다음 비콘 시작 시 새 피어 ID를 생성합니다.")}</p>
    <button class="outline" disabled={!selected.length || !available || blocked || pending} onclick={() => { error = result = ''; dialog.showModal(); }}><Trash2 size={16} /> {t("선택 항목 초기화")}</button>
  </div>
  {#if blocked}<p class="help">{t("{0}를 중지한 뒤 초기화할 수 있습니다.", execution ? t("실행·비콘 노드와 검증자") : t("비콘 노드와 검증자"))}</p>{/if}
  {#if result}<ToastNotice message={result} />{/if}
</section>
<dialog class="launch-dialog reset-dialog" bind:this={dialog} aria-labelledby="reset-confirm-title" oncancel={event => { if (pending) event.preventDefault(); }}>
  <header><h2 id="reset-confirm-title">{t("선택한 항목을 초기화할까요?")}</h2></header>
  <div class="launch-scroll">
    <p><strong>{name ?? t("현재 프로필")} · {label}</strong><br/><code>{profile}</code></p>
    {#if execution || beacon}<p>{t("선택한 노드의 체인 데이터를 삭제합니다. 다음 시작 시 다시 동기화합니다.")}</p>{/if}
    {#if peerId}<p>{t("기존 비콘 피어 식별 키를 삭제합니다. 다음 시작 시 다른 노드에는 새 피어 ID로 표시됩니다.")}</p>{/if}
    {#if error}<p class="alert" role="alert">{error}</p>{/if}
  </div>
  <footer><div class="form-actions">
    <button class="outline" disabled={pending} onclick={() => dialog.close()}>{t("취소")}</button>
    <button class="primary" disabled={!selected.length || pending || !available || blocked} onclick={confirm}>{pending ? t("초기화 중…") : t("선택 항목 삭제")}</button>
  </div></footer>
</dialog>
