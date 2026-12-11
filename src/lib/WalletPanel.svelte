<script lang="ts">
  import { t } from './i18n.svelte';
  import { onMount, onDestroy } from 'svelte';
  import { Wallet, RefreshCw, Plus, Import, Link2, Unlink, ArrowRight } from '@lucide/svelte';
  import { listExecutionAccounts, errorText, desktop, type ExecutionAccount } from './api';
  import { balances, connection, connect, pop, addressText } from './funding';
  import WalletImport from './WalletImport.svelte';
  import { notify } from './toasts';
  let {
    profile,
    mainnet,
    goDeposit,
  }: { profile: string; mainnet: boolean; goDeposit: () => void } = $props();
  let accounts = $state<ExecutionAccount[]>([]),
    active = $state<ExecutionAccount | null>(null);
  let amounts = $state<Record<string, string>>({}),
    busy = $state(false),
    error = $state(''),
    live = true;
  let dialog = $state<'new' | 'import' | null>(null);
  let revision = 0;
  async function refresh() {
    const request = ++revision;
    busy = true;
    error = '';
    try {
      const [rows, selected] = await Promise.all([
        listExecutionAccounts(profile),
        connection(profile),
      ]);
      if (!live || request !== revision) return;
      accounts = rows;
      active = selected;
      amounts = {};
      if (!mainnet) return;
      const addresses = [...new Set(rows.map((r) => r.address))];
      for (let i = 0; i < addresses.length; i += 100) {
        const batch = addresses.slice(i, i + 100),
          values = await balances(profile, batch);
        if (!live || request !== revision) return;
        amounts = { ...amounts, ...Object.fromEntries(batch.map((addr, j) => [addr, values[j]])) };
      }
    } catch (reason) {
      if (live && request === revision) error = errorText(reason);
    } finally {
      if (live && request === revision) busy = false;
    }
  }
  async function select(account: ExecutionAccount | null) {
    busy = true;
    try {
      await connect(profile, account?.fileName ?? null);
      if (live) active = account;
    } catch (reason) {
      if (live) error = errorText(reason);
    } finally {
      if (live) busy = false;
    }
  }
  onMount(() => {
    if (desktop) void refresh();
  });
  onDestroy(() => {
    live = false;
  });
</script>

<section class="panel role-hero wallet-hero">
  <div class="role-identity">
    <span class="role-icon" aria-hidden="true"><Wallet size={25} /></span>
    <div>
      <h2>{t("연결 지갑")}</h2>
      {#if active}
        <p class="wallet-balance">
          {amounts[active.address] === undefined ? '—' : pop(amounts[active.address])}
          <small>POP</small>
        </p>
        <code class="wallet-address">{addressText(active.address)}</code>
      {:else}
        <p class="help">{t("예치금을 보낼 계정을 연결하세요.")}</p>
      {/if}
    </div>
  </div>
  {#if active && mainnet}<button class="outline" onclick={goDeposit}
      >{t("검증자 예치")} <ArrowRight size={16} /></button
    >{/if}
</section>
<section class="panel form-panel">
  <div class="panel-header">
    <h2>{t("내 계정")}</h2>
    <div class="form-actions wallet-actions">
      <button
        class="outline"
        disabled={!desktop || busy}
        onclick={refresh}
        aria-label={t("잔액 새로고침")}><RefreshCw size={16} /> {t("새로고침")}</button
      >
      <button class="outline" disabled={!desktop} onclick={() => (dialog = 'import')}
        ><Import size={16} /> {t("가져오기")}</button
      >
      <button class="primary" disabled={!desktop} onclick={() => (dialog = 'new')}
        ><Plus size={16} /> {t("새 지갑")}</button
      >
    </div>
  </div>
  <p class="help">
    {t("이 프로필의 실행 노드와 공유하는 계정입니다.")} {mainnet
      ? t("잔액은 공식 메인넷 RPC에서 조회합니다.")
      : t("메인넷 프로필에서 POP 잔액을 조회할 수 있습니다.")}
  </p>
  {#if accounts.length}<div class="funding-items">
      {#each accounts as account (account.fileName)}
        <div class="funding-row">
          <div>
            <code>{addressText(account.address)}</code><strong
              >{amounts[account.address] === undefined
                ? t("잔액 미조회")
                : pop(amounts[account.address]) + ' POP'}</strong
            >
          </div>
          {#if active?.fileName === account.fileName}<button
              class="outline"
              disabled={busy}
              onclick={() => select(null)}><Unlink size={14} /> {t("연결 해제")}</button
            >
          {:else}<button class="outline" disabled={busy} onclick={() => select(account)}
              ><Link2 size={14} /> {t("연결")}</button
            >{/if}
        </div>{/each}
    </div>
  {:else if !busy && !error}<p class="wallet-empty">
      {t("등록된 계정이 없습니다. 복구 문구를 새로 만들거나 기존 지갑을 가져오세요.")}
    </p>{/if}
  {#if busy}<p class="help" role="status">{t("계정 및 잔액을 조회하고 있습니다…")}</p>{/if}
  {#if error}<p class="alert" role="alert">{error}</p>{/if}
</section>
{#if dialog}<WalletImport
    {profile}
    {mainnet}
    creating={dialog === 'new'}
    close={() => (dialog = null)}
    onsaved={(n) => {
      dialog = null;
      notify(t("{0}개 계정을 확인하고 지갑을 연결했습니다.", n), 'success', 'wallet-connection');
      void refresh();
    }}
  />{/if}
