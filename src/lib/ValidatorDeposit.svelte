<script lang="ts">
  import { t } from './i18n.svelte';
  import { onMount, onDestroy, tick } from 'svelte';
  import { Coins, FileCheck2, Wallet } from '@lucide/svelte';
  import DepositTransactions from './DepositTransactions.svelte';
  import PathField from './PathField.svelte';
  import { desktop, errorText, type ExecutionAccount } from './api';
  import {
    addressText,
    awaitingDeposit,
    connection,
    depositStatus,
    encryptedKey,
    pop,
    prepareDeposit,
    readDeposit,
    retryDeposit,
    submitDeposit,
    type DepositRow,
    type DepositStatus,
    type Quote,
  } from './funding';
  import { signQuote } from './walletCrypto';
  let {
    profile,
    generated,
    openWallet,
    openValidator,
  }: {
    profile: string;
    generated: string;
    openWallet: () => void;
    openValidator: (pubkey: string) => void;
  } = $props();
  let path = $state(''),
    verifiedPath = $state(''),
    rows = $state<DepositRow[]>([]),
    selected = $state<string[]>([]);
  let account = $state<ExecutionAccount | null>(null),
    last = $state<DepositStatus | null>(null),
    quote = $state<Quote | null>(null);
  let dialog = $state<HTMLDialogElement>(),
    password = $state(''),
    error = $state(''),
    reviewError = $state(''),
    working = $state(''),
    polling = $state(false),
    live = true;
  let total = $derived(
    rows
      .filter((row) => selected.includes(row.pubkey))
      .reduce((sum, row) => sum + BigInt(row.amount), 0n)
  );
  let sentVersion = $state(0);
  let pending = $derived(!!last && awaitingDeposit(last.state));
  $effect(() => {
    if (generated) path = generated;
  });
  onMount(() => {
    if (!desktop) return;
    void refreshAccount();
    void check();
    const timer = setInterval(() => {
      if (pending && !working) void check();
    }, 15000);
    return () => clearInterval(timer);
  });
  onDestroy(() => {
    live = false;
    password = '';
  });
  async function refreshAccount() {
    try {
      const a = await connection(profile);
      if (live) account = a;
    } catch (reason) {
      if (live) error = errorText(reason);
    }
  }
  async function check() {
    if (polling || !desktop) return;
    polling = true;
    const version = sentVersion;
    try {
      const s = await depositStatus(profile);
      if (live && version === sentVersion) last = s;
    } catch (reason) {
      if (live) error = errorText(reason);
    } finally {
      if (live) polling = false;
    }
  }
  async function load() {
    const file = path.trim();
    error = '';
    working = t("공개키와 예치 서명 확인 중…");
    rows = [];
    selected = [];
    verifiedPath = '';
    try {
      const valid = await readDeposit(profile, file);
      if (live) {
        rows = valid;
        selected = valid.slice(0, 100).map((x) => x.pubkey);
        verifiedPath = file;
      }
    } catch (reason) {
      if (live) error = errorText(reason);
    } finally {
      if (live) working = '';
    }
  }
  async function prepare() {
    error = '';
    reviewError = '';
    password = '';
    working = t("공식 RPC에서 예치 이력과 수수료를 확인하고 있습니다…");
    try {
      const q = await prepareDeposit(profile, verifiedPath, $state.snapshot(selected));
      if (live) {
        quote = q;
        await tick();
        if (live) dialog?.showModal();
      }
    } catch (reason) {
      if (live) error = errorText(reason);
    } finally {
      if (live) working = '';
    }
  }
  function cancel() {
    dialog?.close();
    quote = null;
    reviewError = password = '';
  }
  async function send(e: SubmitEvent) {
    e.preventDefault();
    const q = quote;
    if (!q || !password || working) return;
    working = t("서명 및 전송 중…");
    reviewError = '';
    try {
      const signed = await signQuote(q, await encryptedKey(profile, q.fileName), password);
      password = '';
      if (!live || quote?.id !== q.id) return;
      const sent = await submitDeposit(profile, q.id, signed);
      if (live) {
        last = sent;
        sentVersion++;
        cancel();
        await tick();
        if (live) {
          document.getElementById('deposit-tracking')?.scrollIntoView({ block: 'start' });
          void check();
        }
      }
    } catch (reason) {
      if (live) {
        password = '';
        reviewError = errorText(reason);
      }
    } finally {
      if (live) working = '';
    }
  }
  async function retry() {
    if (!last) return;
    error = '';
    working = t("같은 서명 거래를 확인하고 있습니다…");
    try {
      const status = await retryDeposit(profile, last.hash);
      if (live) last = status;
    } catch (reason) {
      if (live) error = errorText(reason);
    } finally {
      if (live) working = '';
    }
  }
  function toggle(key: string) {
    selected = selected.includes(key) ? selected.filter((v) => v !== key) : [...selected, key];
  }
  function withdrawal(row: DepositRow) {
    const cred = row.withdrawal_credentials;
    return cred.startsWith('00')
      ? 'BLS · 0x' + cred
      : '0x' + cred.slice(0, 2) + ' · ' + addressText('0x' + cred.slice(24));
  }
</script>

<section class="panel form-panel" id="validator-deposit">
  <div class="panel-header">
    <div class="heading-icon">
      <Coins size={20} />
      <h2>{t("검증자 예치")}</h2>
    </div>
    <button class="outline" onclick={openWallet}><Wallet size={15} /> {t("지갑 관리")}</button>
  </div>
  <p class="help">
    {account ? t("발신 계정") : t("지갑 탭에서 예치금을 보낼 계정을 연결하세요.")}
    {#if account}<code class="wallet-address">{addressText(account.address)}</code>{/if}
  </p>
  <p class="field-note">{t("Popcateum 메인넷 · dataseed.popcateum.org · 체인 ID 1213")}</p>
  <p class="alert">{t("검증자가 활성화된 뒤 오프라인이면 검증 투표를 놓쳐 예치 잔액이 줄어들 수 있습니다. 종료 에폭까지 검증자를 실행하세요.")}</p>
  <PathField
    label={t("공개 예치 JSON")}
    bind:value={path}
    directory={false}
    disabled={!!working}
    placeholder={t("deposit_data 파일을 선택하세요")}
  />
  <div class="form-actions">
    <button class="outline" disabled={!desktop || !path.trim() || !!working} onclick={load}
      ><FileCheck2 size={15} /> {t("예치 파일 확인")}</button
    >
  </div>
  {#if rows.length && path.trim() === verifiedPath}
    <div class="panel-header">
      <h3>{t("예치할 검증자")}</h3>
      <span class="field-note">{t("{0}개 선택 ·", selected.length)} {pop(total, 9)} POP</span>
    </div>
    <div class="funding-items">
      {#each rows as row (row.pubkey)}
        <label class="funding-row check"
          ><input
            type="checkbox"
            checked={selected.includes(row.pubkey)}
            onchange={() => toggle(row.pubkey)}
            disabled={!!working || (!selected.includes(row.pubkey) && selected.length >= 100)}
          />
          <span
            ><strong>{pop(BigInt(row.amount), 9)} POP</strong><code>{t("공개키 0x")}{row.pubkey}</code
            ><code>{t("출금")} {withdrawal(row)}</code></span
          >
        </label>
      {/each}
    </div>
    <div class="form-actions">
      <button
        class="primary"
        disabled={!account || !selected.length || !!working || pending}
        onclick={prepare}>{t("예치 거래 검토")}</button
      >
    </div>
  {/if}
  {#if working && !quote}<p class="help" role="status">{working}</p>{/if}
  {#if error}<p class="alert" role="alert">{error}</p>{/if}
</section>
{#key sentVersion}
  <DepositTransactions
    {profile}
    {last}
    {polling}
    initialExpanded={sentVersion > 0}
    refreshLatest={check}
    {openValidator}
    canRetry={!!last &&
      last.state === 'unseen' &&
      account?.address.toLowerCase() === last.from.toLowerCase()}
    processing={!!working}
    {retry}
  />
{/key}
{#if quote}
  <dialog
    bind:this={dialog}
    class="launch-dialog"
    aria-labelledby="deposit-review-title"
    oncancel={(e) => {
      e.preventDefault();
      if (!working) cancel();
    }}
  >
    <form onsubmit={send}>
      <header><h2 id="deposit-review-title">{t("예치 거래 확인")}</h2></header>
      <div class="launch-scroll">
        <dl class="funding-details">
          <dt>{t("네트워크")}</dt>
          <dd>{t("Popcateum 메인넷 ·")} {quote.chainId}</dd>
          <dt>{t("발신 계정")}</dt>
          <dd><code>{addressText(quote.from)}</code></dd>
          <dt>{t("예치 계약")}</dt>
          <dd><code>{addressText(quote.to)}</code></dd>
          <dt>{t("예치 원금")}</dt>
          <dd>{pop(quote.value)} POP</dd>
          <dt>{t("최대 수수료")}</dt>
          <dd>{pop(quote.fee)} POP</dd>
          <dt>{t("최대 지출")}</dt>
          <dd><strong>{pop(BigInt(quote.value) + BigInt(quote.fee))} POP</strong></dd>
        </dl>
        <p class="alert">{t("검증자가 활성화된 뒤 오프라인이면 검증 투표를 놓쳐 예치 잔액이 줄어들 수 있습니다. 종료 에폭까지 검증자를 실행하세요.")}</p>
        <h3>{t("검증자 {0}개", quote.rows.length)}</h3>
        <div class="funding-items">
          {#each quote.rows as row (row.pubkey)}<div class="funding-row">
              <div>
                <strong>{pop(BigInt(row.amount), 9)} POP</strong>
                <code>{t("공개키 0x")}{row.pubkey}</code><code>{t("출금")} {withdrawal(row)}</code>
              </div>
            </div>{/each}
        </div>
        <label class="field"
          ><span>{t("발신 지갑 암호")}</span><input
            type="password"
            autocomplete="off"
            bind:value={password}
            required
            disabled={!!working}
          /></label
        >
        <p class="field-note">{t("주소와 금액을 확인하세요. 전송 후 예치 거래를 취소할 수 없습니다.")}</p>
        {#if reviewError}<p class="alert" role="alert">{reviewError}</p>{/if}
      </div>
      <footer>
        <div class="form-actions">
          <button type="button" class="outline" disabled={!!working} onclick={cancel}>{t("취소")}</button>
          <button type="submit" class="primary" disabled={!password || !!working}
            >{working || t("서명하고 예치 전송")}</button
          >
        </div>
      </footer>
    </form>
  </dialog>
{/if}
