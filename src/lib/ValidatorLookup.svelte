<script lang="ts">
  import { t, language } from './i18n.svelte';
  import ValidatorWithdrawal from './ValidatorWithdrawal.svelte';
  import { Search } from '@lucide/svelte';
  import { desktop, errorText, getDepositReceipt, getValidatorStatus, validatorStatusLabel, type DepositReceipt, type ValidatorStatus } from './api';

  let { keys, profile, mainnet = false }: { keys: string[]; profile: string; mainnet?: boolean } = $props();
  let pubkey = $state(''), busy = $state(false), error = $state(''), result = $state<ValidatorStatus | null>(null);
  let txHash = $state(''), receiptBusy = $state(false), receiptError = $state(''), receipt = $state<DepositReceipt | null>(null);
  let receiptLabels: Record<DepositReceipt['state'], string> = $derived({
    unknown: t("실행 노드에서 거래를 찾지 못함"), awaitingReceipt: t("거래 수신 · 영수증 대기"),
    reverted: t("거래 실행 실패"), noMatchingDeposit: t("거래 성공 · 이 공개키의 예치 기록 없음"),
    depositIncluded: t("거래 성공 · 이 공개키의 예치 확인"),
  });
  const keyValid = $derived(/^0x[\da-f]{96}$/i.test(pubkey.trim()));
  function clearResults() {
    result = null; error = ''; receipt = null; receiptError = '';
  }
  $effect(() => {
    const key = keys[0];
    if (key) { pubkey = normalize(key); clearResults(); }
  });
  function normalize(key: string) {
    return key.startsWith('0x') ? key : '0x' + key;
  }
  function formatBalance(value: string | null) {
    if (value === null || !/^\d+$/.test(value)) return '—';
    const gwei = BigInt(value), unit = 1_000_000_000n;
    const whole = (gwei / unit).toLocaleString(language.tag);
    const frac = (gwei % unit).toString().padStart(9, '0').replace(/0+$/, '');
    return whole + (frac ? '.' + frac : '') + ' POP';
  }
  async function lookup(event: SubmitEvent) {
    event.preventDefault();
    const key = pubkey.trim();
    if (!desktop || busy || !/^0x[\da-f]{96}$/i.test(key)) return;
    busy = true; result = null; error = '';
    try {
      const info = await getValidatorStatus(key);
      if (pubkey.trim() === key) result = info;
    } catch (reason) { if (pubkey.trim() === key) error = errorText(reason); }
    finally { busy = false; }
  }
  async function lookupReceipt(event: SubmitEvent) {
    event.preventDefault();
    const hash = txHash.trim(), key = pubkey.trim();
    if (!desktop || receiptBusy || !keyValid || !/^0x[\da-f]{64}$/i.test(hash)) return;
    receiptBusy = true; receipt = null; receiptError = '';
    try {
      const info = await getDepositReceipt(hash, key);
      if (pubkey.trim() === key && txHash.trim() === hash) receipt = info;
    } catch (reason) { if (pubkey.trim() === key && txHash.trim() === hash) receiptError = errorText(reason); }
    finally { receiptBusy = false; }
  }
</script>
<section id="validator-lookup" class="panel form-panel">
  <div class="heading-icon"><Search size={18} /><h2>{t("공개키 상태 조회")}</h2></div>
  <form onsubmit={lookup}>
    <label class="field"><span>{t("검증자 공개키")}</span><input list="validator-keys" bind:value={pubkey} disabled={busy || receiptBusy} oninput={clearResults} required pattern={'0x[0-9a-fA-F]{96}'} placeholder={t("0x로 시작하는 48바이트 공개키")} spellcheck="false" autocomplete="off" /></label>
    <datalist id="validator-keys">{#each keys as key}<option value={normalize(key)}></option>{/each}</datalist>
    <div class="form-actions"><button class="outline" type="submit" disabled={!desktop || busy || !pubkey.trim()}><Search size={14} />{busy ? t("조회 중…") : t("비콘에서 조회")}</button></div>
  </form>
  {#if error}<p class="alert" role="alert">{error}</p>{/if}
  {#if result}
    <dl class="validator-checks" aria-live="polite">
      <div><dt>{t("비콘 등록 상태")}</dt><dd>{validatorStatusLabel(result.status)}</dd></div>
      <div><dt>{t("검증자 인덱스")}</dt><dd>{result.index ?? '—'}</dd></div>
      <div><dt>{t("잔액")}</dt><dd>{formatBalance(result.balanceGwei)}</dd></div>
      <div><dt>{t("조회 시각")}</dt><dd>{new Date(result.observedAt < 1e12 ? result.observedAt * 1000 : result.observedAt).toLocaleString(language.tag)}</dd></div>
    </dl>
  {/if}
  <details class="local-receipt" open={!mainnet}>
  <summary>{t("로컬 실행 노드에서 공개키별 영수증 대조")}</summary>
  <form onsubmit={lookupReceipt}>
    <label class="field"><span>{t("로컬 노드에서 확인할 거래 해시")}</span><input bind:value={txHash} disabled={receiptBusy} oninput={() => { receipt = null; receiptError = ''; }} required pattern={'0x[0-9a-fA-F]{64}'} placeholder={t("0x로 시작하는 32바이트 거래 해시")} spellcheck="false" autocomplete="off" /></label>
    <div class="form-actions"><button class="outline" type="submit" disabled={!desktop || receiptBusy || !keyValid || !txHash.trim()}><Search size={14} />{receiptBusy ? t("조회 중…") : t("예치 영수증 조회")}</button></div>
  </form>
  {#if receiptError}<p class="alert" role="alert">{receiptError}</p>{/if}
  {#if receipt}
    <dl class="validator-checks" aria-live="polite">
      <div><dt>{t("온체인 예치")}</dt><dd>{receiptLabels[receipt.state]}</dd></div>
      {#if receipt.blockNumber !== null}<div><dt>{t("거래 포함 블록")}</dt><dd>{receipt.blockNumber.toLocaleString(language.tag)}</dd></div>{/if}
      {#if receipt.confirmations !== null}<div><dt>{t("포함 블록부터의 확인 수")}</dt><dd>{receipt.confirmations.toLocaleString(language.tag)}</dd></div>{/if}
    </dl>
  {/if}
  </details>
</section>

{#if mainnet}{#key pubkey.trim().toLowerCase()}<ValidatorWithdrawal {profile} pubkey={pubkey.trim().toLowerCase()} />{/key}{/if}
