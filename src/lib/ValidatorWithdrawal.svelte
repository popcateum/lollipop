<script lang="ts">
  import { onDestroy, onMount, tick } from 'svelte';
  import { invoke } from '@tauri-apps/api/core';
  import { Coins } from '@lucide/svelte';
  import { desktop, errorText, validatorStatusLabel } from './api';
  import { t, language } from './i18n.svelte';
  import { connection, encryptedKey, pop, type Quote } from './funding';
  import { signQuote } from './walletCrypto';

  type Info = {
    status: string; owner: string | null; prefix: number; currentEpoch: number;
    requestEpoch: number | null; exitEpoch: number | null; withdrawableEpoch: number | null;
    pendingEpoch: number | null; delayEpochs: number; genesisTime: number; epochSeconds: number;
    balance: string; available: string; canExit: boolean; canPartial: boolean;
  };
  let { profile, pubkey }: { profile: string; pubkey: string } = $props();
  let info = $state<Info | null>(null), wallet = $state(''), busy = $state(false), error = $state('');
  let mode = $state<'' | 'partial' | 'exit'>(''), amount = $state(''), password = $state('');
  let review = $state<Omit<Quote, 'rows'> | null>(null), dialog: HTMLDialogElement;
  let hash = $state(''), receipt = $state(''), live = true;
  const validKey = $derived(/^0x[0-9a-f]{96}$/.test(pubkey));
  const owns = $derived(!!wallet && wallet.toLowerCase() === info?.owner?.toLowerCase());
  onMount(() => {
    if (desktop && validKey) void invoke<string | null>('latest_withdrawal', {profile, pubkey})
      .then(last => { if (live && !hash && last) hash = last; })
      .catch(e => { if (live) error = errorText(e); });
  });
  onDestroy(() => { live = false; password = ''; });

  function gwei(text: string): bigint | null {
    if (!/^\d{1,11}(\.\d{1,9})?$/.test(text)) return null;
    const [whole, fraction = ''] = text.split('.');
    return BigInt(whole) * 1000000000n + BigInt(fraction.padEnd(9, '0'));
  }
  const quantity = $derived(mode === 'exit' ? 0n : gwei(amount));
  const eligible = $derived(owns && info && (mode === 'exit' ? info.canExit :
    mode === 'partial' && info.canPartial && quantity !== null && quantity > 0n && quantity <= BigInt(info.available)));
  function when(epoch: number) {
    const timestamp = (info!.genesisTime + epoch * info!.epochSeconds) * 1000;
    return t("에폭 {0} · {1}", epoch.toLocaleString(language.tag), new Date(timestamp).toLocaleString(language.tag));
  }
  async function lookup() {
    busy = true; error = ''; info = null; mode = ''; amount = '';
    try {
      const [next, account] = await Promise.all([invoke<Info>('withdrawal_info', {profile, pubkey}), connection(profile)]);
      if (live) { info = next; wallet = account?.address ?? ''; }
    } catch (e) { if (live) error = errorText(e); }
    finally { if (live) busy = false; }
  }
  function close() { dialog.close(); password = ''; review = null; }
  async function prepare() {
    if (busy || !eligible || quantity === null) return;
    busy = true; error = '';
    try {
      const q = await invoke<Omit<Quote, 'rows'>>('prepare_withdrawal', {profile, pubkey, amountGwei: quantity.toString(), fullExit: mode === 'exit'});
      if (live) { review = q; await tick(); if (live) dialog.showModal(); }
    } catch (e) { if (live) error = errorText(e); }
    finally { if (live) busy = false; }
  }
  async function send(event: SubmitEvent) {
    event.preventDefault();
    const q = review;
    if (!q || busy || !password) return;
    busy = true; error = '';
    try {
      const signed = await signQuote(q, await encryptedKey(profile, q.fileName), password);
      password = '';
      if (!live || review !== q) return;
      const result = await invoke<{hash:string; acknowledged:boolean}>('submit_withdrawal', {profile, id:q.id, signed});
      if (live) {
        hash = result.hash; receipt = result.acknowledged ? 'submitted' : 'unconfirmed';
        close(); info = null; mode = '';
      }
    } catch (e) { if (live) { close(); error = errorText(e); } }
    finally { if (live) busy = false; }
  }
  async function check() {
    busy = true; error = '';
    try { receipt = await invoke<string>('withdrawal_receipt', {profile, hash}); }
    catch (e) { if (live) error = errorText(e); }
    finally { if (live) busy = false; }
  }
</script>

<section class="panel form-panel" aria-labelledby="withdrawal-title">
  <div class="heading-icon"><Coins size={18}/><h2 id="withdrawal-title">{t("검증자 출금")}</h2></div>
  {#if validKey}<code class="wallet-address">{pubkey}</code>{:else}<p class="help">{t("위의 공개키 상태 조회에 검증자 공개키를 입력하세요.")}</p>{/if}
  <button class="outline" onclick={lookup} disabled={!desktop || !validKey || busy}>{t("출금 시점 조회")}</button>
  {#if busy && !review}<p role="status">{t("처리 중…")}</p>{/if}
  {#if info}
    <dl class="funding-details">
      <dt>{t("비콘 등록 상태")}</dt><dd>{validatorStatusLabel(info.status)}</dd>
      <dt>{t("현재 에폭")}</dt><dd>{info.currentEpoch}</dd>
      <dt>{t("잔액")}</dt><dd>{pop(info.balance,9)} POP</dd>
      <dt>{t("출금 주소")}</dt><dd><code>{info.owner ?? t("실행 계층 출금 주소 미설정")}</code></dd>
      <dt>{t("최초 요청 가능 시점")}</dt><dd>{info.requestEpoch === null ? t("활성화 대기") : when(info.requestEpoch)}</dd>
      <dt>{t("종료 에폭")}</dt><dd>{info.exitEpoch === null ? t("미정") : when(info.exitEpoch)}</dd>
      <dt>{t("전액 출금 가능 시점")}</dt><dd>{info.withdrawableEpoch === null ? t("종료 처리 후 결정") : when(info.withdrawableEpoch)}</dd>
      {#if info.pendingEpoch !== null}<dt>{t("가장 빠른 대기 중 부분 출금")}</dt><dd>{when(info.pendingEpoch)}</dd>{/if}
      {#if info.prefix === 2}<dt>{t("부분 출금 가능 잔액")}</dt><dd>{pop(info.available,9)} POP</dd>{/if}
    </dl>
    {#if info.prefix === 1}<p class="help">{t("0x01 검증자의 보상 초과분은 프로토콜이 자동 지급합니다. 예치 원금을 출금하려면 전액 종료를 요청하세요.")}</p>{/if}
    <p class="help">{t("종료 후 최소 {0}에폭을 기다립니다. 지급 자격이 생기면 프로토콜이 등록된 출금 주소로 순차 지급하므로 실제 입금은 더 늦을 수 있습니다.", info.delayEpochs)}</p>
    {#if !owns}<p class="help">{t("검증자에 등록된 출금 지갑을 연결하세요.")}</p>{/if}
    <fieldset disabled={busy || !owns}><legend>{t("출금 요청 종류")}</legend>
      <label><input type="radio" bind:group={mode} value="partial" disabled={!info.canPartial}/> {t("부분 출금 (0x02)")}</label>
      <label><input type="radio" bind:group={mode} value="exit" disabled={!info.canExit}/> {t("검증자 종료 및 전액 출금")}</label>
    </fieldset>
    {#if mode === 'partial'}<label class="field">{t("부분 출금액 (POP)")}<input bind:value={amount} inputmode="decimal" placeholder="0.0" disabled={busy}/></label>{/if}
    <button class="outline" disabled={busy || !eligible} onclick={prepare}>{t("출금 요청 검토")}</button>
  {/if}
  {#if hash}
    <p>{t("최근 출금 요청 거래")} <code class="wallet-address">{hash}</code></p>
    <button class="outline" disabled={busy} onclick={check}>{t("영수증 확인")}</button>
    <p role="status">{receipt === 'included' ? t("요청 거래 포함 · 비콘 처리 및 지급 상태는 출금 시점 조회로 확인하세요.") : receipt === 'reverted' ? t("거래 실행 실패") : receipt === 'submitted' ? t("RPC 접수 · 영수증 대기") : receipt === 'unconfirmed' ? t("영수증 미확인 · 다시 전송하기 전에 이 해시를 조회하세요.") : ''}</p>
  {/if}
  {#if error}<p class="alert" role="alert">{error}</p>{/if}
</section>
<dialog class="launch-dialog" bind:this={dialog} aria-labelledby="withdraw-review-title" oncancel={e=>{e.preventDefault(); if(!busy) close();}}>
  {#if review && info}<form onsubmit={send}>
    <header><h2 id="withdraw-review-title">{mode === 'exit' ? t("검증자 종료 및 전액 출금") : t("부분 출금 (0x02)")}</h2></header>
    <div class="launch-scroll">
      <dl class="funding-details">
        <dt>{t("네트워크")}</dt><dd>Popcateum Mainnet · {review.chainId}</dd>
        <dt>{t("검증자 공개키")}</dt><dd><code>{pubkey}</code></dd>
        <dt>{t("출금 주소")}</dt><dd><code>{review.from}</code></dd>
        <dt>{t("출금 요청 계약")}</dt><dd><code>{review.to}</code></dd>
        <dt>{t("요청 금액")}</dt><dd>{mode === 'exit' ? t("종료 후 남은 잔액 전부") : amount + ' POP'}</dd>
        <dt>{t("요청 수수료")}</dt><dd>{pop(review.value)} POP</dd>
        <dt>{t("최대 가스 수수료")}</dt><dd>{pop(review.fee)} POP</dd>
      </dl>
      {#if mode === 'exit'}<p class="alert">{t("전액 출금은 검증자 종료를 요청합니다. 종료가 처리되면 취소할 수 없습니다. 종료 에폭까지 검증자를 실행하세요.")}</p>{/if}
      <label class="field">{t("발신 지갑 암호")}<input type="password" autocomplete="off" required bind:value={password} disabled={busy}/></label>
    </div>
    <footer class="form-actions"><button type="button" class="outline" disabled={busy} onclick={close}>{t("취소")}</button>
      <button class="primary" type="submit" disabled={busy || !password}>{busy ? t("서명 및 전송 중…") : t("서명하고 출금 요청 전송")}</button></footer>
  </form>{/if}
</dialog>
