<script lang="ts">
  import { t } from './i18n.svelte';
  import ToastNotice from './ToastNotice.svelte';
  import { onMount } from 'svelte';
  import { Download, FolderOpen, Wallet } from '@lucide/svelte';
  import { desktop, createExecutionAccount, listExecutionAccounts, exportExecutionAccount, revealExecutionAccount, pickPath, errorText, type ExecutionAccount } from './api';

  let { profile, available }: { profile: string; available: boolean } = $props();
  let editing = $state(false), pending = $state(false), password = $state(''), confirmation = $state('');
  let accounts = $state<ExecutionAccount[]>([]), loading = $state(false);
  let error = $state(''), listError = $state(''), notice = $state('');
  async function load() {
    if (!desktop || !profile) return;
    loading = true; listError = '';
    try { accounts = await listExecutionAccounts(profile); }
    catch (reason) { listError = errorText(reason); }
    finally { loading = false; }
  }
  onMount(() => { void load(); });
  async function manage(account: ExecutionAccount, action: 'export' | 'reveal') {
    if (!available || pending) return;
    pending = true; error = notice = '';
    try {
      if (action === 'reveal') await revealExecutionAccount(profile, account.fileName);
      else {
        const destination = await pickPath(true);
        if (!destination) return;
        await exportExecutionAccount(profile, account.fileName, destination);
        notice = t("{0} 지갑의 암호화 키 파일을 내보냈습니다.", account.address);
      }
    } catch (reason) { error = errorText(reason); }
    finally { pending = false; }
  }
  function close() { password = confirmation = error = ''; editing = false; }
  async function create(event: SubmitEvent) {
    event.preventDefault();
    if (!available || pending || !password || password !== confirmation) return;
    pending = true; error = '';
    try {
      const account = await createExecutionAccount(profile, password);
      accounts = [account, ...accounts];
      notice = t("실행 지갑을 생성했습니다. 키 파일을 백업하세요.");
      close();
    } catch (reason) { error = errorText(reason); }
    finally { pending = false; }
  }
</script>
<section class="panel form-panel" aria-labelledby="wallet-title">
  <div class="panel-header"><div class="heading-icon"><Wallet size={19} /><h2 id="wallet-title">{t("실행 지갑")}</h2></div>
    {#if !editing}<button class="outline" disabled={!available || pending || loading} onclick={() => { editing = true; error = notice = ''; }}>{t("지갑 생성")}</button>{/if}
  </div>
  {#if editing}
    <p class="help">{t("이 프로필에 새 계정의 암호화 키 파일을 만듭니다. 계정을 복원하려면 키 파일과 암호가 모두 필요합니다.")}</p>
    <form class="wallet-form" onsubmit={create}>
      <div class="query-input">
        <label>{t("지갑 암호")}<input type="password" required bind:value={password} autocomplete="new-password" disabled={pending} /></label>
        <label>{t("암호 확인")}<input type="password" required bind:value={confirmation} autocomplete="new-password" disabled={pending} /></label>
      </div>
      {#if confirmation && confirmation !== password}<p class="help" role="status">{t("두 암호가 일치하지 않습니다.")}</p>{/if}
      <div class="form-actions"><button class="outline" type="button" disabled={pending} onclick={close}>{t("취소")}</button><button class="primary" disabled={!available || pending || !password || password !== confirmation}>{pending ? t("생성 중…") : t("새 계정 생성")}</button></div>
    </form>
  {/if}
  {#if error}<ToastNotice message={error} kind="error" />{/if}
  {#if notice}<ToastNotice message={notice} />{/if}
  {#if listError}<p class="alert" role="alert">{listError} <button class="text-button" disabled={pending || loading} onclick={load}>{t("목록 다시 읽기")}</button></p>{/if}
  {#if accounts.length}
    <ul class="wallet-accounts" aria-label={t("이 프로필의 실행 지갑")}>
      {#each accounts as account (account.fileName)}
        <li><code>{account.address}</code><div class="wallet-actions">
          <button class="outline" disabled={!available || pending || editing} onclick={() => manage(account, 'reveal')}><FolderOpen size={15} /> {t("폴더로 보기")}</button>
          <button class="outline" disabled={!available || pending || editing} onclick={() => manage(account, 'export')}><Download size={15} /> {t("내보내기")}</button>
        </div></li>
      {/each}
    </ul>
  {:else if !editing && !listError}
    <p class="help">{loading ? t("지갑 목록을 불러오는 중입니다.") : t("이 프로필에 생성한 실행 지갑이 없습니다.")}</p>
  {/if}
</section>
