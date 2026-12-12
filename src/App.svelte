<script lang="ts">
  import { diagnostic } from './lib/diagnostics';
  import { t, language, setLanguage, type LanguagePreference } from './lib/i18n.svelte';
  import Select from './lib/Select.svelte';
  import { invoke } from '@tauri-apps/api/core';
  import { onMount } from 'svelte';
  import { listen } from '@tauri-apps/api/event';
  import ToastHost from './lib/ToastHost.svelte';
  import { clearNotice, notify } from './lib/toasts';
  import LaunchDialog from './lib/LaunchDialog.svelte';
  import ExecutionConsole from './lib/ExecutionConsole.svelte';
  import SnapSyncProgress from './lib/SnapSyncProgress.svelte';
  import SyncReset from './lib/SyncReset.svelte';
  import ExecutionWallet from './lib/ExecutionWallet.svelte';
  import ApiQueries from './lib/ApiQueries.svelte';
  import RuntimeSettings from './lib/RuntimeSettings.svelte';
  import { Activity, ArrowRight, Blocks, ChevronDown, CircleAlert, Download, FileText, Home, Layers3, Play, Power, RefreshCw, Server, Settings as Gear, ShieldCheck, Users, Wallet } from '@lucide/svelte';
  import NodeCard from './lib/NodeCard.svelte';
  import StorageMetric from './lib/StorageMetric.svelte';
  import ValidatorSettings from './lib/ValidatorSettings.svelte';
  import WalletPanel from './lib/WalletPanel.svelte';
  import ValidatorDeposit from './lib/ValidatorDeposit.svelte';
  import KeyTools from './lib/KeyTools.svelte';
  import ImportedValidatorKeys from './lib/ImportedValidatorKeys.svelte';
  import LogPanel from './lib/LogPanel.svelte';
  import RehearsalSettings from './lib/RehearsalSettings.svelte';
  import ValidatorLookup from './lib/ValidatorLookup.svelte';
  import { updates, checkForUpdate } from './lib/updates.svelte';
  import DistributionSettings from './lib/DistributionSettings.svelte';
  import BootService from './lib/BootService.svelte';
  import ProfileSettings from './lib/ProfileSettings.svelte';
  import poprysmTerms from '../resources/notices/poprysm-terms.txt?raw';
  import { removeImportedValidatorKeys, exportSlashingHistory, pickPath, resetSyncData, type SyncScope, saveLaunchOptions, getRuntimeControls, requestCompleteExit, type RuntimeControls, type ClientOptions, desktop, getSnapshot, getSettings, getDistribution, getNetwork, controlNodeGroup, controlNode, errorText, nodeState, numberText, syncState, binaries, roleNames, type Role, type Page, type Snapshot, type Settings, type Distribution, type Network } from './lib/api';

  const languages: {value: LanguagePreference; label: string}[] = $derived([
    {value: 'system', label: t("시스템 언어 사용")},
    {value: 'ko', label: '한국어'},
    {value: 'en', label: 'English'},
  ]);
  let nav = $derived([
    { id: 'overview', label: t("개요"), icon: Home },
    { id: 'execution', label: t("실행 노드"), icon: Server },
    { id: 'beacon', label: t("비콘 노드"), icon: Layers3 },
    { id: 'validator', label: t("검증자"), icon: Users },
    { id: 'wallet', label: t("지갑"), icon: Wallet },
    { id: 'logs', label: t("로그"), icon: FileText },
  ] as const);
  let titles: Record<Page, string> = $derived({ overview: t("노드 개요"), execution: t("실행 노드"), beacon: t("비콘 노드"), validator: t("검증자"), wallet:t("지갑"), logs: t("운영 로그"), settings: t("설정") });
  let page = $state<Page>('overview'), snapshot = $state<Snapshot | null>(null), settings = $state<Settings | null>(null);
  let statusError = $state(''), settingsError = $state('');
  let busy = $state(false), refreshing = $state(false), checked = $state<number | null>(null), signerChecked = $state(false);
  let network = $state<Network | null>(null), networkError = $state('');
  let runtime = $state<RuntimeControls | null>(null);
  let profileRevision = 0;
  let distribution = $state<Distribution | null>(null), distributionError = $state('');
  let generatedDeposit = $state('');
  let recentPubkeys = $state<string[]>([]);
  let importedKeysRevision = $state(0);
  let logRole = $state<Role | 'all'>('all');

  let validatorSettingsOpen = $state(false);
  let keysBusy = $state(false);
  let historyExportBusy = $state(false);
  type LaunchTarget = 'execution' | 'beacon' | 'group';
  let review = $state<{profile: string; network: Network; execution: boolean; beacon: boolean; lockExecution: boolean; lockBeacon: boolean} | null>(null);

  async function openLaunchSettings(target: LaunchTarget) {
    if (!desktop || busy || review || runtime?.exiting) return;
    busy = true;
    const revision = profileRevision;
    try {
      const [prefs, config, status] = await Promise.all([getSettings(), getNetwork(), getSnapshot()]);
      if (revision !== profileRevision) return;
      const stopped = (role: Role) => status.nodes.some(n => n.role === role && !n.running);
      review = {profile: prefs.dataDir, network: config, execution: target !== 'beacon', beacon: target !== 'execution',
        lockExecution: !stopped('execution'), lockBeacon: !stopped('beacon')};
    } catch (reason) { notify(errorText(reason), 'error'); }
    finally { busy = false; }
  }
  async function saveOptions(options: Partial<ClientOptions>) {
    if (!review) throw new Error(t("실행 설정을 다시 여세요."));
    await saveLaunchOptions(review.profile, options);
    notify(t("실행 설정을 저장했습니다. 다음 시작부터 적용됩니다."));
    void loadNetwork();
  }
  async function resetData(profile: string, scope: SyncScope) {
    if (busy) throw new Error(t("진행 중인 작업을 마친 뒤 다시 시도하세요."));
    busy = true;
    try { await resetSyncData(profile, scope); }
    finally { busy = false; void refresh(); }
  }
  async function exportHistory() {
    if (!canManageValidatorKeys) return;
    const profile = dataProfile;
    historyExportBusy = true;
    try {
      const folder = await pickPath(true);
      if (typeof folder !== 'string') return;
      const path = await exportSlashingHistory(profile, folder);
      signerChecked = false;
      notify(t("슬래싱 방지 이력을 저장했습니다. ") + path);
    } catch (reason) { notify(errorText(reason), 'error'); }
    finally { historyExportBusy = false; }
  }
  async function removeValidatorKeys(profile: string, pubkeys: string[], all: boolean) {
    if (!canManageValidatorKeys || profile !== dataProfile) throw new Error(t("검증자와 지갑 작업의 중지 상태를 확인하세요."));
    busy = true;
    try {
      const remaining = await removeImportedValidatorKeys(profile, pubkeys, all);
      if (dataProfile === profile) {
        signerChecked = false;
        const removed = new Set(pubkeys.map(key => key.slice(2)));
        recentPubkeys = recentPubkeys.filter(key => !removed.has(key.replace(/^0x/i, '').toLowerCase()));
        if (network) network = { ...network, walletReady: remaining.length > 0 };
        void loadNetwork();
      }
      notify(t("검증자 키 {0}개를 제거했습니다.", pubkeys.length.toLocaleString(language.tag)));
      return remaining;
    } finally { busy = false; }
  }
  function openValidatorLookup(pubkey: string) {
    recentPubkeys = [pubkey, ...recentPubkeys.filter(key => key.replace(/^0x/, '').toLowerCase() !== pubkey.slice(2).toLowerCase())];
    requestAnimationFrame(() => document.getElementById('validator-lookup')?.scrollIntoView({block:'start'}));
  }
  function go(next: Page) {
    page = next; signerChecked = false; validatorSettingsOpen = false;
    if (next === 'logs') logRole = 'all';
    window.scrollTo({ top: 0 });
  }
  async function refresh() {
    if (!desktop || refreshing || runtime?.exiting) return;
    const revision = profileRevision;
    refreshing = true;
    try {
      const next = await getSnapshot();
      if (revision === profileRevision) {
        if (next.rpcError !== snapshot?.rpcError) {
          if (next.rpcError) notify(diagnostic(next.rpcError), 'error', 'rpc'); else clearNotice('rpc');
        }
        if (statusError) clearNotice('manager');
        snapshot = next; checked = Date.now(); statusError = '';
      }
    }
    catch (reason) {
      if (revision === profileRevision) {
        const error = errorText(reason);
        if (statusError !== error) notify(t("관리자 상태 조회 실패 · ") + error, 'error', 'manager');
        statusError = error;
      }
    }
    finally { if (revision === profileRevision) refreshing = false; }
  }
  async function loadSettings() {
    if (!desktop) return;
    try { settings = await getSettings(); settingsError = ''; }
    catch (reason) { settingsError = errorText(reason); }
  }
  async function loadNetwork() {
    if (!desktop) return;
    const revision = profileRevision;
    try {
      const value = await getNetwork();
      if (revision === profileRevision) { network = value; networkError = ''; }
    }
    catch (reason) { if (revision === profileRevision) networkError = errorText(reason); }
  }
  function appliedSettings(saved: Settings) {
    if (saved.dataDir !== settings?.dataDir) { recentPubkeys = []; generatedDeposit = ''; }
    settings = saved; signerChecked = false;
    clearNotice('rpc'); clearNotice('manager');
    profileRevision++;
    snapshot = network = null; checked = null; refreshing = false; statusError = networkError = '';
    void loadNetwork(); void refresh();
  }
  async function loadDistribution() {
    if (!desktop) return;
    try { distribution = await getDistribution(); distributionError = ''; }
    catch (reason) { distributionError = errorText(reason); }
  }
  $effect(() => {
    if (!desktop || !distribution?.updatesEnabled || !updates.automatic) return;
    let active = true;
    const check = async () => {
      const version = await checkForUpdate();
      if (active && version) notify(t("설정에서 Lollipop {0} 업데이트를 설치할 수 있습니다.", version));
    };
    // Read busy/available inside the callback, outside Svelte effect tracking.
    const startup = setTimeout(check, 0);
    const daily = setInterval(check, 24 * 60 * 60 * 1000);
    return () => { active = false; clearTimeout(startup); clearInterval(daily); };
  });
  async function quit() {
    try { await requestCompleteExit(); } catch (reason) { notify(errorText(reason), 'error'); }
  }
  $effect(() => {
    document.documentElement.lang = language.code;
    if (desktop) void invoke('set_ui_language', { locale: language.code }).catch(reason => notify(errorText(reason), 'error'));
  });
  onMount(() => {
    let active = true;
    let unlisten: (() => void) | undefined;
    if (desktop) void (async () => {
      let revision = 0;
      try {
        const off = await listen<RuntimeControls>('lollipop-lifecycle', event => {
          revision++;
          if (active) runtime = event.payload;
        });
        if (!active) { off(); return; }
        unlisten = off;
        const current = revision;
        const value = await getRuntimeControls();
        if (active && revision === current) runtime = value;
      } catch (reason) { if (active) notify(errorText(reason), 'error'); }
    })();
    void loadDistribution();
    void loadNetwork();
    void loadSettings();
    void refresh();
    const timer = setInterval(refresh, 4000);
    return () => { active = false; unlisten?.(); clearInterval(timer); };
  });
  async function control(role: Role, start: boolean) {
    if (busy || !desktop) return;
    busy = true;
    try {
      await controlNode(role, start);
      notify(roleNames[role] + (start ? t(" 시작 요청을 처리했습니다.") : t(" 중지 요청을 처리했습니다.")));
      if (role === 'validator') signerChecked = false;
    } catch (reason) { notify(errorText(reason), 'error'); }
    finally { busy = false; void refresh(); }
  }
  async function controlGroup(start: boolean) {
    if (!desktop || busy) return;
    busy = true;
    try {
      await controlNodeGroup(start);
      notify(start ? groupStartLabel + t(" 요청을 완료했습니다.") : t("이 프로필의 모든 노드를 중지했습니다."));
    } catch (reason) { notify(errorText(reason), 'error'); }
    finally { busy = false; void refresh(); }
  }
  const node = (role: Role) => snapshot?.nodes.find(n => n.role === role);
  let execution = $derived(node('execution')), beacon = $derived(node('beacon')), validator = $derived(node('validator'));
  let showSnapSync = $derived(network?.clients.execution.syncMode === 'snap' && !!execution?.running && !statusError);
  let synced = $derived(!!(execution?.running && beacon?.running && snapshot?.executionSyncing === false && snapshot?.beaconSyncing === false && network && snapshot.chainId === network.chainId && !statusError));
  let wrongChain = $derived(!!network && snapshot?.chainId != null && snapshot.chainId !== network.chainId);
  let headline = $derived(!desktop ? t("데스크톱 연결 대기") : statusError ? t("상태 조회 실패") : !snapshot ? t("노드 확인 중") : wrongChain ? t("체인 불일치") : snapshot?.rpcError ? t("노드 API 확인 필요") : snapshot?.startingApis?.length ? t("노드 API 준비 중") : synced ? t("동기화 완료") : execution?.lastError || beacon?.lastError ? t("노드 확인 필요") : !execution?.running && !beacon?.running ? t("노드 중지됨") : !execution?.running || !beacon?.running ? t("일부 노드 실행 중") : (snapshot.executionSyncing || snapshot.beaconSyncing) ? t("동기화 중") : t("동기화 상태 확인 중"));
  let signingNetworkReady = $derived(synced && (snapshot?.beaconReadyForSigning ?? (snapshot?.syncDistance === 0)));
  let canStartValidator = $derived(execution?.running && beacon?.running && !wrongChain && !validator?.ownershipUncertain && !!network?.walletReady && !keysBusy && !historyExportBusy && !!settings?.feeRecipient && !!settings?.walletPasswordFile);
  let currentRole = $derived(page === 'execution' || page === 'beacon' || page === 'validator' ? page : null);
  let currentNode = $derived(currentRole ? node(currentRole) : undefined);
  let apiStarting = $derived(currentRole != null && snapshot?.startingApis?.includes(currentRole));
  let lookupBlocked = $derived(!desktop || !snapshot || !!statusError || busy || !!runtime?.exiting);
  let dataProfile = $derived(settings?.dataDir ?? '');
  let groupStartLabel = $derived(settings?.groupStartValidator ? t("실행·비콘·검증자 시작") : t("실행·비콘 시작"));
  let validatorStopped = $derived(!!validator && !validator.running && !validator.waitingForSync && validator.pid == null && !validator.ownershipUncertain);
  let canManageValidatorKeys = $derived(!!dataProfile && !lookupBlocked && validatorStopped && !keysBusy && !historyExportBusy);
</script>

<svelte:head><title>{titles[page]} · Lollipop</title></svelte:head>

{#if validatorSettingsOpen && settings && !runtime?.exiting}
  <ValidatorSettings {settings} close={() => validatorSettingsOpen = false} onsave={(saved) => { appliedSettings(saved); notify(t("검증자 실행 설정을 저장했습니다. 다음 시작부터 적용됩니다.")); }} />
{/if}
{#if review && !runtime?.exiting}
  <LaunchDialog network={review.network} execution={review.execution} beacon={review.beacon} lockExecution={review.lockExecution} lockBeacon={review.lockBeacon} close={() => review = null} save={saveOptions} />
{/if}
{#if runtime?.exiting}
  <div class="shutdown-overlay"><div class="panel shutdown-progress" role="status" aria-live="polite"><Power size={28} /><h2>{t("모든 노드를 종료하고 있습니다")}</h2><p>{t("검증자, 비콘, 실행 노드의 정상 종료를 기다리고 있습니다. 완료되면 앱이 자동으로 닫힙니다.")}</p></div></div>
{/if}
{#if !runtime?.exiting}<ToastHost />{/if}
<div class="shell" inert={runtime?.exiting ?? false}>
  <a class="skip-link" href="#main-content">{t("본문으로 이동")}</a>
  <header class="app-header">
    <button class="brand" onclick={() => go('overview')} aria-label={t("Lollipop 개요")}>
      <span class="brand-icon"><img src="/branding/lollipop-mark.svg" width="38" height="38" alt="" /></span><strong>Lollipop</strong>
    </button>
    <nav aria-label={t("주 메뉴")}>
      {#each nav as item}
        <button class:active={page === item.id} aria-current={page === item.id ? 'page' : undefined} onclick={() => go(item.id)} title={item.label}>
          <item.icon size={17} aria-hidden="true" /><span>{item.label}</span>
        </button>
      {/each}
    </nav>
    <div class="header-tools">
      <button class="network" onclick={() => go('settings')} title={t("네트워크 및 프로필 설정")}><Blocks size={15} aria-hidden="true" /><span>{network?.name ?? t("네트워크 확인 대기")}</span><ChevronDown size={15} aria-hidden="true" /></button>
      <button class="icon-btn settings-nav" class:active={page === 'settings'} aria-current={page === 'settings' ? 'page' : undefined} onclick={() => go('settings')} title={t("설정")} aria-label={t("설정")}><Gear size={20} /></button>
      <button class="icon-btn quit-app" disabled={!desktop || runtime?.exiting} onclick={quit} title={t("모든 노드 중지 후 완전 종료")} aria-label={t("완전 종료")}><Power size={19} /></button>
    </div>
  </header>
  <main id="main-content" data-page={page}>
    {#if !desktop}
      <p class="notice"><CircleAlert size={16} /> {t("노드 관리와 키 생성은 Lollipop 데스크톱 앱에서 사용할 수 있습니다.")}</p>
    {/if}

    {#if page === 'overview'}
      <section class="hero panel">
        <div class="hero-content">
          <div class="hero-badges">
            <span class="chain-badge">CHAIN ID {snapshot?.chainId ?? network?.chainId ?? '—'}</span>
            <span class="state-badge">{statusError || wrongChain || snapshot?.rpcError ? 'CHECK NEEDED' : !snapshot ? 'WAITING' : snapshot.startingApis?.length ? 'STARTING' : synced ? 'SYNCED' : execution?.running || beacon?.running ? 'RUNNING' : 'STOPPED'}</span>
          </div>
          <h1>{headline}</h1>
          <p>{wrongChain ? t("프로필의 체인 ID {0}와 연결된 노드를 확인하세요.", network?.chainId) : settings?.groupStartValidator ? t("실행 노드, 비콘 노드와 검증자를 한 번에 가동하세요.") : t("gpop 실행 노드와 poprysm 비콘 노드를 한 번에 가동하세요.")}</p>
        </div>
        <div class="node-actions">
          {#if !execution?.running || !beacon?.running || (settings?.groupStartValidator && !validator?.running)}
            <button class="primary hero-button" disabled={lookupBlocked || !settings || (settings.groupStartValidator && (keysBusy || historyExportBusy))} onclick={() => controlGroup(true)}><Play size={20} /> {busy ? t("처리 중…") : groupStartLabel}</button>
          {/if}
          <button class="outline hero-button" disabled={lookupBlocked} onclick={() => openLaunchSettings('group')}><Gear size={18} /> {t("실행 설정")}</button>
          {#if execution?.running || beacon?.running || validator?.running}
            <button class="outline hero-button" disabled={lookupBlocked} onclick={() => controlGroup(false)}><Power size={19} /> {busy ? t("처리 중…") : validator?.running ? t("검증자 포함 전체 중지") : t("전체 중지")}</button>
          {/if}
        </div>
      </section>
      <div class="node-grid">
        <NodeCard role="execution" {snapshot} {showSnapSync} open={() => go('execution')} />
        <NodeCard role="beacon" {snapshot} open={() => go('beacon')} />
        <section class="panel validator-card">
          <div class="card-title"><div><h2>{t("검증자")}</h2><span class="binary">poprysm validator</span></div><span class="status" class:waiting={validator?.waitingForSync} class:on={validator?.running && !validator.waitingForSync}>{validator?.running || validator?.lastError ? nodeState(validator) : network?.walletReady && settings?.feeRecipient && settings?.walletPasswordFile ? t("설정됨") : settings ? t("미설정") : t("확인 대기")}</span></div>
          <p>{validator?.waitingForSync ? t("실행·비콘 노드가 준비되면 자동으로 검증을 시작합니다.") : validator?.running ? t("최근 검증 투표 슬롯 ") + numberText(snapshot?.lastAttestedSlot) : t("수수료 주소와 지갑 암호 파일을 설정해 검증을 시작하세요.")}</p>
          <StorageMetric role="validator" {snapshot} />
          <button class="outline" onclick={() => go('validator')}>{t("검증자 관리")} <ArrowRight size={16} /></button>
        </section>
      </div>
      <LogPanel compact profile={dataProfile} open={() => go('logs')} />
    {:else if page === 'wallet'}
      {#if settings && network}
        {#key dataProfile}<WalletPanel profile={dataProfile} mainnet={network.mainnet} goDeposit={() => { go('validator'); requestAnimationFrame(() => document.getElementById('validator-deposit')?.scrollIntoView()); }} />{/key}
      {:else}<section class="panel form-panel"><h2>{t("지갑")}</h2><p class="help">{networkError || settingsError || t("프로필 확인 대기")}</p></section>{/if}
    {:else if page === 'settings'}
      <div class="page-heading"><span class="eyebrow">PREFERENCES</span><h1>{t("설정")}</h1><p>{t("노드 프로필과 앱의 실행 환경을 관리하세요.")}</p></div>
      <section class="panel form-panel">
        <Select value={language.preference} options={languages}
          label={t("표시 언어")} showLabel onchange={setLanguage} />
      </section>
      <RuntimeSettings {runtime} {quit} />
      {#if settings}
        <ProfileSettings {settings} openValidator={() => validatorSettingsOpen = true} profileName={network?.name} onsave={appliedSettings} />
        {#key dataProfile}<SyncReset profile={dataProfile} name={network?.name} nodes={snapshot?.nodes ?? []} available={!lookupBlocked} reset={resetData} />{/key}
        <RehearsalSettings running={!!snapshot?.nodes.some(n => n.running || n.pid != null)} onsave={appliedSettings} />
        {#if networkError}<p class="alert">{t("네트워크 프로필 조회 실패 ·")} {networkError} <button class="text-button" onclick={loadNetwork}>{t("다시 조회")}</button></p>{/if}
        {#key dataProfile}<BootService {settings} />{/key}
        {#if distribution}<DistributionSettings {distribution} />{/if}
        <details class="panel form-panel boot-panel">
          <summary><FileText size={17} /> {t("Poprysm 이용약관")}</summary>
          <p class="help">{t("비콘과 검증자를 시작하면 Lollipop이 Poprysm에 약관 동의 옵션을 전달합니다.")}</p>
          <pre class="client-terms" lang="en">{poprysmTerms}</pre>
        </details>
        {#if distributionError}<p class="alert">{t("배포 설정 조회 실패 ·")} {distributionError} <button class="text-button" onclick={loadDistribution}>{t("다시 조회")}</button></p>{/if}
      {:else}
        <section class="panel form-panel"><h2>{t("노드 프로필")}</h2><p class="help">{settingsError || (desktop ? t("프로필을 불러오는 중입니다.") : t("데스크톱 앱에서 데이터 경로와 검증자 설정을 지정할 수 있습니다."))}</p>{#if desktop}<button class="outline" onclick={loadSettings}>{t("다시 불러오기")}</button>{/if}</section>
      {/if}

    {:else if page === 'logs'}
      <div class="page-heading"><span class="eyebrow">NODE ACTIVITY</span><h1>{t("운영 로그")}</h1><p>{t("프로세스별 기록을 확인하고 필요한 메시지를 찾아보세요.")}</p></div>
      <LogPanel initial={logRole} profile={dataProfile} />
    {:else if currentRole}
      <section class="panel role-hero" data-role={currentRole}>
        <div class="role-identity">
          <span class="role-icon">{#if currentRole === 'execution'}<Server size={25} />{:else if currentRole === 'beacon'}<Layers3 size={25} />{:else}<ShieldCheck size={25} />{/if}</span>
          <div><div class="role-title"><h1>{binaries[currentRole]}</h1><span class="state-badge" class:waiting={currentNode?.waitingForSync || apiStarting}>{!currentNode ? 'WAITING' : currentNode.waitingForSync ? t("동기화 대기 중") : apiStarting ? t("API 준비 중") : currentNode.running ? 'RUNNING' : currentNode.lastError ? 'ERROR' : 'STOPPED'}</span></div>
            <p class="subtext">{currentRole === 'execution' ? t("실행 클라이언트") : currentRole === 'beacon' ? t("비콘 클라이언트") : t("검증자 클라이언트")} · PID <span class="mono">{currentNode?.pid ?? '—'}</span>{#if currentRole === 'validator'} {t("· 최근 검증 투표 슬롯")} <span class="mono">{numberText(snapshot?.lastAttestedSlot)}</span>{/if}</p>
            <div class="role-storage"><StorageMetric role={currentRole} {snapshot} /></div>
          </div>
        </div>
        <div class="detail-actions">
          {#if currentRole === 'validator'}<button class="outline" disabled={!settings || keysBusy} onclick={() => validatorSettingsOpen = true}><Gear size={16} /> {t("설정")}</button>{/if}
          {#if currentNode?.running}
            <button class="outline" disabled={lookupBlocked} onclick={() => currentRole && control(currentRole, false)}><Power size={17} /> {busy ? t("처리 중…") : currentNode.waitingForSync ? t("대기 취소") : t("중지")}</button>
          {:else}
            <button class="primary" disabled={lookupBlocked || (currentRole === 'validator' && (!signerChecked || !canStartValidator))} onclick={() => currentRole && control(currentRole, true)}><Play size={17} /> {busy ? t("처리 중…") : t("시작")}</button>
          {/if}
          {#if currentRole !== 'validator'}
            <button class="outline" disabled={lookupBlocked} onclick={() => currentRole && openLaunchSettings(currentRole)}><Gear size={16} /> {t("실행 설정")}</button>
          {/if}
        </div>
      </section>
      {#if currentNode?.lastError}<p class="alert" role="alert">{diagnostic(currentNode.lastError)}</p>{/if}
      {#if currentRole === 'validator'}
        <div class="validator-grid">
          <section class="panel readiness-panel">
            <h2>{t("검증자 구성 상태")}</h2>
            <dl class="validator-checks">
              <div><dt>{t("수수료 수령 주소")}</dt><dd>{settings?.feeRecipient || t("미설정")}</dd></div>
              <div><dt>{t("지갑 암호 파일")}</dt><dd>{settings?.walletPasswordFile || t("미설정")}</dd></div>
              <div><dt>{t("검증자 키")}</dt><dd>{network ? network.walletReady ? t("가져오기 완료") : t("가져오기 필요") : t("확인 중")}</dd></div>
              <div><dt>{t("실행·비콘 노드")}</dt><dd>{wrongChain ? t("체인 불일치") : !execution?.running || !beacon?.running ? t("실행·비콘 노드를 먼저 시작하세요") : signingNetworkReady ? t("동기화 완료") : synced ? t("비콘 헤드 검증 대기") : t("동기화 확인 중")}</dd></div>
            </dl>
            {#if !currentNode?.running}
              {#if execution?.running && beacon?.running && !wrongChain && !signingNetworkReady}<p class="help">{t("지금 시작하면 동기화가 끝날 때까지 검증자가 대기합니다.")}</p>{/if}
              <label class="check signer-check"><input type="checkbox" bind:checked={signerChecked} /><span>{t("같은 키를 사용하는 다른 서명기가 중지되었으며, 이전한 키의 슬래싱 방지 이력을 복원했습니다.")}</span></label>
            {:else if currentNode.waitingForSync}<p class="notice" role="status">{t("동기화 대기 중입니다. 실행·비콘 노드의 동기화와 네트워크 확인이 끝나면 자동으로 검증을 시작합니다.")}</p>
            {:else}<p class="success">{t("검증자가 실행 중입니다. 검증 투표와 로그를 확인하세요.")}</p>{/if}
            <div>
              <button type="button" class="outline" disabled={!canManageValidatorKeys} onclick={exportHistory}>
                <Download size={16} /> {historyExportBusy ? t("내보내는 중…") : t("슬래싱 방지 이력 내보내기")}
              </button>
              <p class="help">{validatorStopped ? t("저장할 폴더를 선택하면 EIP-3076 JSON 파일을 만듭니다. 기기를 이전할 때는 이 장비의 검증자 자동 시작을 꺼 두세요.") : t("검증자가 완전히 중지되면 이력을 내보낼 수 있습니다.")}</p>
            </div>
          </section>
          {#key dataProfile}<KeyTools ondeposit={file => generatedDeposit = file} walletConfigured={!!settings?.walletPasswordFile} importLocked={!!currentNode?.running || !!currentNode?.ownershipUncertain || historyExportBusy}
            openSettings={() => validatorSettingsOpen = true} onbusy={(value) => { keysBusy = value; if (value) signerChecked = false; }}
            depositEnabled={!!network?.mainnet && !!distribution?.depositPageEnabled} onkeys={(keys, imported) => {
              recentPubkeys = keys;
              if (imported) importedKeysRevision++;
              void loadNetwork();
            }} />{/key}
        </div>
        {#if dataProfile}
          {#key [dataProfile, settings?.walletPasswordFile, importedKeysRevision]}
            <ImportedValidatorKeys profile={dataProfile} selectKey={openValidatorLookup} openSettings={() => validatorSettingsOpen = true}
              beaconReady={!!beacon?.running && snapshot?.beaconSyncing === false && !statusError} canRemove={canManageValidatorKeys} {validatorStopped} removeKeys={removeValidatorKeys} />
          {/key}
        {/if}
        {#if dataProfile && network?.mainnet}{#key dataProfile}<ValidatorDeposit openValidator={openValidatorLookup} profile={dataProfile} generated={generatedDeposit} openWallet={() => go('wallet')} />{/key}{/if}
        {#key dataProfile}<ValidatorLookup profile={dataProfile} keys={recentPubkeys} mainnet={network?.mainnet ?? false} />{/key}
        {#key currentRole}<LogPanel initial={currentRole} profile={dataProfile} compact open={() => { go('logs'); logRole = 'validator'; }} />{/key}
      {:else}
        <div class="details-grid" data-role={currentRole}>
          {#if currentRole === 'execution'}
            <div class="panel"><span>{t("최근 블록 시각")}</span><strong>{snapshot?.latestBlockTime == null ? '—' : new Date(snapshot.latestBlockTime * 1000).toLocaleTimeString(language.tag)}</strong></div>
            <div class="panel"><span>{t("블록 높이")}</span><strong>{numberText(snapshot?.blockHeight)}</strong></div>
            <div class="panel"><span>{t("피어 수")}</span><strong>{numberText(snapshot?.executionPeers)}</strong></div>
            <div class="panel accent"><span>{t("체인 ID")}</span><strong>{snapshot?.chainId ?? '—'}</strong></div>
          {:else}
            <div class="panel"><span>{t("동기화 거리")}</span><strong>{numberText(snapshot?.syncDistance)}</strong></div>
            <div class="panel"><span>{t("헤드 슬롯")}</span><strong>{numberText(snapshot?.headSlot)}</strong></div>
            <div class="panel"><span>{t("피어 수")}</span><strong>{numberText(snapshot?.beaconPeers)}</strong></div>
            <div class="panel accent"><span>{t("확정 에폭")}</span><strong>{numberText(snapshot?.finalizedEpoch)}</strong></div>
          {/if}
        </div>
        {#if currentRole === 'execution' && showSnapSync && snapshot}
          <SnapSyncProgress {snapshot} />
        {/if}
        {#key currentRole + dataProfile}
          {#if currentRole === 'execution'}
            <ExecutionConsole profile={dataProfile} available={!!dataProfile && !lookupBlocked && !!currentNode?.running && !apiStarting} />
          {/if}
          <ApiQueries role={currentRole} profile={dataProfile} available={!lookupBlocked && !!currentNode?.running && !apiStarting} />
          {#if currentRole === 'execution'}
            <ExecutionWallet profile={dataProfile} available={!!dataProfile && desktop && !busy && !runtime?.exiting} />
          {/if}
        {/key}
        <div class="node-detail-grid">
          <section class="panel sync-panel">
            <div class="heading-icon"><Activity size={20} /><h2>{t("동기화 & 연결")}</h2></div>
            <dl class="connection-details">
              <div><dt>{t("동기화")}</dt><dd>{apiStarting ? t("API 준비 중") : syncState(currentRole === 'execution' ? snapshot?.executionSyncing : snapshot?.beaconSyncing)}</dd></div>
              <div><dt>{t("프로세스")}</dt><dd>{nodeState(currentNode)}</dd></div>
              <div><dt>{currentRole === 'execution' ? t("비콘 노드") : t("실행 노드")}</dt><dd>{nodeState(currentRole === 'execution' ? beacon : execution)}</dd></div>
              <div><dt>{t("네트워크")}</dt><dd>{network?.name ?? t("확인 대기")}</dd></div>
            </dl>
            <p class="field-note">{t("프로세스 실행 상태와 네트워크 동기화 상태는 별도로 조회합니다.")}</p>
          </section>
          {#key currentRole}<LogPanel initial={currentRole} profile={dataProfile} compact open={() => { if (currentRole) { const role = currentRole; go('logs'); logRole = role; } }} />{/key}
        </div>
      {/if}
    {/if}
  </main>
  <footer><span><i class:reachable={desktop && snapshot && !statusError}></i>{!desktop ? t("데스크톱 연결 대기") : statusError ? t("관리자 연결 오류") : snapshot ? t("로컬 노드 관리자 연결됨") : t("로컬 노드 관리자 연결 중")}</span><button class="text-button" disabled={!desktop || refreshing} onclick={refresh}><RefreshCw size={13} />{checked ? t("최근 조회 ") + new Date(checked).toLocaleTimeString(language.tag, {hour12:false}) : t("상태 갱신")}</button></footer>
</div>
