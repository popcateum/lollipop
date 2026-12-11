<script lang="ts">
  import { diagnostic } from './diagnostics';
  import { t, language } from './i18n.svelte';
  import { onMount, onDestroy } from 'svelte';
  import { ReceiptText, RefreshCw, Search, ChevronDown, ChevronUp } from '@lucide/svelte';
  import Select from './Select.svelte';
  import { desktop, errorText } from './api';
  import {
    addressText,
    awaitingDeposit,
    listDepositTransactions, removeDepositHistory,
    lookupDepositTransaction,
    pop,
    type DepositLookup,
    type DepositStatus,
  } from './funding';

  let {
    profile, initialExpanded,
    last,
    polling,
    processing,
    canRetry,
    refreshLatest,
    retry,
    openValidator,
  }: {
    profile: string; initialExpanded: boolean;
    last: DepositStatus | null;
    polling: boolean;
    processing: boolean;
    canRetry: boolean;
    refreshLatest: () => Promise<void>;
    retry: () => Promise<void>;
    openValidator: (key: string) => void;
  } = $props();
  const hashInputId = $props.id();
  let historyLoaded = $state(false);
  let saved = $state<string[]>([]),
    historyError = $state('');
  let mode = $state<'latest' | 'hash'>('latest'),
    input = $state(''),
    selected = $state('');
  let result = $state<DepositLookup | null>(null),
    lookupError = $state(''),
    searching = $state(false);
  let queried = '',
    version = 0,
    live = true;
  let expanded = $state(false), deleting = $state(false), deletionError = $state('');
  let targets = $state<string[]>([]), deletionDialog: HTMLDialogElement;
  const hashes = $derived(saved);
  function askDelete(items: string[]) {
    targets = [...items];
    deletionError = '';
    deletionDialog.showModal();
  }
  async function confirmDelete() {
    if (deleting || !targets.length) return;
    deleting = true;
    try {
      const remaining = await removeDepositHistory(profile, [...targets]);
      if (!live) return;
      saved = remaining;
      historyError = '';
      if (targets.includes(selected) || targets.includes(queried)) { edit(); input = ''; mode = 'latest'; }
      deletionDialog.close();
    } catch (e) {
      if (live) { deletionError = errorText(e); await loadHistory(); }
    } finally { deleting = false; }
  }
  const choice = $derived(
    hashes.includes(selected) ? selected : mode === 'latest' && last && saved.includes(last.hash) ? last.hash : ''
  );
  const valid = $derived(/^0x[\da-fA-F]{64}$/.test(input.trim()));
  const shown = $derived(
    mode === 'latest' ? (last && (saved.includes(last.hash) || selected === last.hash) ? last : null) : result?.kind === 'found' ? result.status : null
  );
  let states: Record<DepositStatus['state'], string> = $derived({
    unseen: t("RPC 접수 확인 대기"),
    pending: t("RPC 접수 · 영수증 대기"),
    included: t("예치 포함 · 블록 확인 중"),
    confirmed: t("예치 이벤트 확인 완료"),
    reverting: t("거래 실행 실패 · 블록 확인 중"),
    reverted: t("거래 실행 실패"),
    rejected: t("RPC 접수 거절"),
    replaced: t("같은 순번의 다른 거래로 대체됨"),
    unknown: t("영수증 조회 대기"),
  });
  function short(hash: string) {
    return hash.slice(0, 12) + '…' + hash.slice(-10);
  }
  function withdrawal(credentials: string) {
    const hex = credentials.slice(2);
    if (hex.startsWith('00')) return 'BLS · ' + credentials;
    if (/^(01|02)0{22}[0-9a-f]{40}$/i.test(hex)) {
      return '0x' + hex.slice(0, 2) + ' · ' + addressText('0x' + hex.slice(24));
    }
    return credentials;
  }
  async function loadHistory() {
    try {
      const list = await listDepositTransactions(profile);
      if (live) {
        historyLoaded = true;
        saved = list;
        historyError = '';
      }
    } catch (reason) {
      if (live) historyError = errorText(reason);
    }
  }
  onMount(() => {
    expanded = initialExpanded;
    if (!desktop) return;
    void loadHistory();
    const timer = setInterval(() => {
      if (
        mode === 'hash' &&
        !searching &&
        !processing &&
        queried &&
        result?.kind === 'found' &&
        awaitingDeposit(result.status.state)
      )
        void readHash(queried);
    }, 15000);
    return () => clearInterval(timer);
  });
  onDestroy(() => {
    live = false;
    version++;
  });
  function edit() {
    version++;
    mode = 'hash';
    selected = '';
    queried = '';
    searching = false;
    lookupError = '';
    result = null;
  }
  async function readHash(hash: string) {
    const request = ++version;
    searching = true;
    lookupError = '';
    queried = hash;
    try {
      const response = await lookupDepositTransaction(profile, hash);
      if (live && request === version) result = response;
    } catch (reason) {
      if (live && request === version) {
        lookupError = errorText(reason);
      }
    } finally {
      if (live && request === version) searching = false;
    }
  }
  async function inspect(hash: string) {
    edit();
    input = hash;
    selected = hash;
    if (last && hash === last.hash) {
      mode = 'latest';
      await refreshLatest();
      return;
    }
    await readHash(hash);
  }
  function submit(e: SubmitEvent) {
    e.preventDefault();
    if (valid && desktop && !searching) void inspect(input.trim().toLowerCase());
  }
</script>

<section id="deposit-tracking" class="panel form-panel">
  <div class="panel-header">
    <div class="heading-icon">
      <ReceiptText size={20} />
      <h2>{t("예치 거래 확인")}</h2>
    </div>
    <button class="outline" aria-expanded={expanded} onclick={() => expanded = !expanded}>
      {#if expanded}<ChevronUp size={15} /> {t("접기")}{:else}<ChevronDown size={15} /> {t("펼치기")}{/if}
    </button>
  </div>
  {#if !expanded}<p class="help">{historyError ? t("전송 내역 조회 실패") : historyLoaded ? t("최근 전송 내역 {0}건", hashes.length) : t("전송 내역 조회 중…")}{last && awaitingDeposit(last.state) ? t(" · 예치 처리 중") : ''}</p>{/if}
  {#if expanded}
  <form onsubmit={submit}>
    <div class="field">
      <label for={hashInputId}>{t("예치 거래 해시")}</label>
      <span class="input-group"
        ><input
          id={hashInputId}
          bind:value={input}
          oninput={edit}
          placeholder={t("0x로 시작하는 32바이트 거래 해시")}
          autocomplete="off"
          autocapitalize="off"
          spellcheck="false"
          required
        />
        <button type="submit" class="outline" disabled={!desktop || !valid || searching}
          ><Search size={15} /> {t("조회")}</button
        ></span
      >
    </div>
  </form>
  {#if hashes.length}
    <Select
      label={t("내 예치 전송 내역")}
      showLabel
      value={choice}
      options={[
        { value: '', label: t("예치 거래 선택"), disabled: true },
        ...hashes.map((h) => ({
          value: h,
          label: (h === last?.hash ? t("최근 전송 · ") : '') + short(h),
        })),
      ]}
      onchange={(hash) => {
        void inspect(hash);
      }}
    />
    <div class="form-actions">
      <button class="outline" disabled={!hashes.includes(choice) || deleting} onclick={() => askDelete([choice])}>{t("선택 내역 삭제")}</button>
      <button class="outline" disabled={deleting} onclick={() => askDelete(hashes)}>{t("전체 내역 삭제")}</button>
    </div>
  {/if}
  {#if last && awaitingDeposit(last.state) && !shown && !hashes.includes(last.hash)}
    <button class="outline" onclick={() => last && inspect(last.hash)}>{t("진행 중인 예치 확인")}</button>
  {/if}
  {#if historyError}<p class="alert" role="alert">
      {historyError} <button class="text-button" onclick={loadHistory}>{t("전송 내역 다시 읽기")}</button>
    </p>{/if}
  {#if searching}<p class="help" role="status">{t("공식 RPC에서 예치 거래를 조회하고 있습니다…")}</p>{/if}
  {#if lookupError}<p class="alert" role="alert">{lookupError}</p>{/if}
  {#if mode === 'hash' && result?.kind === 'notFound'}<p class="help" role="status">
      {t("공식 RPC에서 이 거래 해시를 아직 찾지 못했습니다. 해시를 확인하거나 잠시 후 다시 조회하세요.")}
    </p>
  {:else if mode === 'hash' && result?.kind === 'notDeposit'}<p class="help" role="status">
      {t("이 거래에서 공식 검증자 예치 호출이나 예치 이벤트를 확인할 수 없습니다.")}
    </p>{/if}
  {#if shown}
    <div class="deposit-receipt">
      <div class="panel-header">
        <h3>
          {mode === 'latest'
            ? t("최근 예치 거래")
            : lookupError
              ? t("마지막으로 조회한 예치 거래")
              : t("조회한 예치 거래")}
        </h3>
        <span
          class="status"
          role="status"
          class:on={shown.state === 'confirmed'}
          class:waiting={awaitingDeposit(shown.state)}>{states[shown.state]}</span
        >
      </div>
      <dl class="funding-details">
        <dt>{t("거래 해시")}</dt>
        <dd><code>{shown.hash}</code></dd>
        <dt>{t("발신 계정")}</dt>
        <dd><code>{addressText(shown.from)}</code></dd>
        <dt>{shown.entries.length ? t("예치 원금") : t("요청 금액")}</dt>
        <dd>{pop(shown.value)} POP</dd>
        {#if shown.blockNumber !== null}<dt>{t("포함 블록")}</dt>
          <dd>{shown.blockNumber.toLocaleString(language.tag)}</dd>{/if}
        <dt>{t("블록 확인")}</dt>
        <dd>{t("{0}회 · 완료 기준 3회", shown.confirmations.toLocaleString(language.tag))}</dd>
        {#if shown.feeWei !== null}<dt>{t("실제 수수료")}</dt>
          <dd>{pop(shown.feeWei)} POP</dd>{/if}
      </dl>
      {#if shown.detail}<p class="help">{diagnostic(shown.detail)}</p>{/if}
      {#if shown.entries.length}
        <h3>{t("검증자별 예치 이벤트 · {0}건", shown.entries.length)}</h3>
        <div class="funding-items">
          {#each shown.entries as entry (entry.depositIndex)}
            <div class="funding-row">
              <div>
                <strong>{pop(entry.amountGwei, 9)} POP</strong><code>{t("공개키")} {entry.pubkey}</code>
                <code>{t("출금")} {withdrawal(entry.withdrawalCredentials)}</code><small
                  >{t("예치 인덱스")} {entry.depositIndex}</small
                >
              </div>
              <button class="outline" onclick={() => openValidator(entry.pubkey)}
                >{t("공개키 조회로 이동")}</button
              >
            </div>
          {/each}
        </div>
      {/if}
      <div class="form-actions">
        <button
          class="outline"
          disabled={polling || searching || processing}
          onclick={() => (mode === 'latest' ? refreshLatest() : readHash(queried))}
          ><RefreshCw size={14} /> {t("영수증 확인")}</button
        >
        {#if mode === 'latest' && canRetry}<button
            class="outline"
            disabled={processing || polling}
            onclick={retry}>{t("같은 예치 거래 재전송")}</button
          >{/if}
      </div>
    </div>
  {/if}
  {/if}
</section>
<dialog bind:this={deletionDialog} class="launch-dialog" aria-labelledby="deposit-delete-title" oncancel={e => { if (deleting) e.preventDefault(); }}>
  <header><h2 id="deposit-delete-title">{t("예치 거래 내역 {0}건을 삭제할까요?", targets.length)}</h2></header>
  <div class="launch-scroll"><p>{t("이 프로필의 최근 전송 목록에서 삭제합니다. 거래 해시로 온체인 영수증을 다시 조회할 수 있습니다.")}</p>
    {#if targets.length === 1}<code class="wallet-address">{targets[0]}</code>{/if}
    {#if deletionError}<p class="alert" role="alert">{deletionError}</p>{/if}
  </div>
  <footer><div class="form-actions"><button class="outline" disabled={deleting} onclick={() => deletionDialog.close()}>{t("취소")}</button>
    <button class="outline" disabled={deleting} onclick={confirmDelete}>{deleting ? t("삭제 중…") : t("내역 삭제")}</button></div></footer>
</dialog>
