<script lang="ts">
  import { onMount, untrack } from 'svelte';
  import Select from './Select.svelte';
  import { Save } from '@lucide/svelte';
  import { errorText, type Network, type ClientOptions, type ExecutionOptions, type BeaconOptions } from './api';
  let { network, execution, beacon, lockExecution, lockBeacon, close, save }:
    { network: Network; execution: boolean; beacon: boolean; lockExecution: boolean; lockBeacon: boolean; close: () => void; save: (options: Partial<ClientOptions>) => Promise<void> } = $props();
  let el = $state(untrack(() => ({ ...network.clients.execution })));
  let bn = $state(untrack(() => ({ ...network.clients.beacon })));
  const advancedDefaults = untrack(() => Object.fromEntries(network.beaconAdvancedFlags.map(flag => [flag.name, flag.defaultValue])));
  let advanced = $state<Record<string, number>>(untrack(() => ({ ...advancedDefaults, ...bn.advanced })));
  let peersText = $state(untrack(() => (bn.peers ?? []).join('\n')));
  let bootnodesText = $state(untrack(() => (bn.additionalBootnodes ?? []).join('\n')));
  let advancedChanged = $derived(!!peersText.trim() || !!bootnodesText.trim() || network.beaconAdvancedFlags.some(flag => advanced[flag.name] !== flag.defaultValue));
  const mainnetHistoryCutoff = '9000000:0x77f8f0fb2ac16bc2b55f39c4cb4c17538e8bca85b62792f0644ca902dd490bf0';
  const syncModes = [{value:'snap', label:'스냅 (snap)'}, {value:'full', label:'전체 (full)'}] satisfies {value: ExecutionOptions['syncMode']; label:string}[];
  const natModes = [{value:'any', label:'자동 (UPnP / NAT-PMP)'}, {value:'upnp', label:'UPnP'}, {value:'pmp', label:'NAT-PMP'}, {value:'none', label:'사용 안 함'}] satisfies {value: ExecutionOptions['nat']; label:string}[];
  let editable = $derived((execution && !lockExecution) || (beacon && !lockBeacon));
  let dialog: HTMLDialogElement;
  let busy = $state(false), error = $state('');
  type NumKey<T> = { [K in keyof T]-?: T[K] extends number ? K : never }[keyof T];
  const elPorts: [NumKey<ExecutionOptions>, string, string][] = [
    ['rpcPort','HTTP RPC','--http.port'], ['enginePort','Engine API','--authrpc.port'],
    ['p2pPort','P2P TCP','--port'], ['discoveryPort','피어 탐색 UDP','--discovery.port'],
  ];
  const bnPorts: [NumKey<BeaconOptions>, string, string][] = [
    ['restPort','REST API','--http-port'], ['grpcPort','gRPC','--rpc-port'], ['metricsPort','메트릭','--monitoring-port'],
    ['tcpPort','P2P TCP','--p2p-tcp-port'], ['udpPort','피어 탐색 UDP','--p2p-udp-port'], ['quicPort','P2P QUIC','--p2p-quic-port'],
  ];
  onMount(() => { dialog.showModal(); });
  function addresses(text: string) {
    return [...new Set(text.split('\n').map(line => line.trim()).filter(Boolean))];
  }
  function resetBeaconAdvanced() {
    advanced = { ...advancedDefaults };
    peersText = bootnodesText = '';
  }
  async function submit(event: SubmitEvent) {
    event.preventDefault();
    if (busy || !editable) return;
    busy = true; error = '';
    try {
      const options: Partial<ClientOptions> = {};
      if (execution && !lockExecution) options.execution = { ...$state.snapshot(el), historyChain: el.historyChain.trim() };
      if (beacon && !lockBeacon) {
        const overrides = Object.fromEntries(network.beaconAdvancedFlags
          .filter(flag => advanced[flag.name] !== flag.defaultValue)
          .map(flag => [flag.name, advanced[flag.name]]));
        options.beacon = { ...$state.snapshot(bn), advanced: overrides,
          peers: addresses(peersText), additionalBootnodes: addresses(bootnodesText) };
      }
      await save(options);
      close();
    } catch (reason) { error = errorText(reason); }
    finally { busy = false; }
  }
</script>
<dialog class="launch-dialog" bind:this={dialog} aria-labelledby="launch-title" oncancel={event => { event.preventDefault(); if (!busy) close(); }}>
  <form onsubmit={submit}>
    <header><h2 id="launch-title">노드 실행 설정</h2><p class="help">{network.name} · 저장한 설정은 다음 시작부터 적용됩니다.</p></header>
    <div class="launch-scroll">
      {#if execution}
        <fieldset disabled={busy || lockExecution}><legend>gpop 실행 노드</legend>
          {#if lockExecution}<p class="help">실행 노드를 중지하면 설정을 변경할 수 있습니다.</p>{/if}
          <div class="launch-selects">
            <div><Select bind:value={el.syncMode} options={syncModes} label="동기화 모드" showLabel disabled={busy || lockExecution} /><small>--syncmode</small></div>
            <div><Select bind:value={el.nat} options={natModes} label="NAT 포트 매핑" showLabel disabled={busy || lockExecution || network.isolatedExecution} /><small>--nat</small></div>
          </div>
          <div class="launch-fields">
            <label>HTTP RPC 수신 IP<input required bind:value={el.httpIp} spellcheck="false" /><small>--http.addr</small></label>
            {#each elPorts as [key,label,flag]}<label>{label} 포트<input type="number" required min="1" max="65535" bind:value={el[key]} /><small>{flag}</small></label>{/each}
            <label>최대 피어 수<input type="number" required min="0" max="65535" bind:value={el.maxPeers} disabled={network.isolatedExecution} /><small>--maxpeers</small></label>
          </div>
          <div class="launch-checks">
            <label><input type="checkbox" bind:checked={el.noDiscovery} disabled={network.isolatedExecution} /> 피어 탐색 끄기 <small>--nodiscover</small></label>
            <label><input type="checkbox" bind:checked={el.jsonLogs} /> JSON 로그 <small>--log.format json</small></label>
          </div>
          <details class="advanced-options" open={!!network.clients.execution.historyChain}>
            <summary>체인 이력 보관 기준 (고급)</summary>
            <div class="launch-fields">
              <label class="wide-field">보관 시작 블록 또는 all
                <input bind:value={el.historyChain} spellcheck="false" autocapitalize="none" placeholder="gpop 기본값 (all)" />
                <small>비워 두면 --history.chain을 생략하고 gpop 기본값으로 전체 이력을 보관합니다.</small>
              </label>
            </div>
            {#if network.mainnet}
              <button type="button" class="text-button" onclick={() => el.historyChain = mainnetHistoryCutoff}>메인넷 9,000,000번 블록 값 입력</button>
            {/if}
            {#if el.historyChain}
              <button type="button" class="text-button" onclick={() => el.historyChain = ''}>기본값으로 되돌리기</button>
            {/if}
          </details>
        </fieldset>
      {/if}
      {#if beacon}
        <fieldset disabled={busy || lockBeacon}><legend>Poprysm 비콘 노드</legend>
          {#if lockBeacon}<p class="help">비콘 노드를 중지하면 설정을 변경할 수 있습니다.</p>{/if}
          <fieldset class="beacon-sync-mode">
            <legend>초기 동기화 방식</legend>
            <div>
              <label><input type="radio" name="beacon-sync-mode" bind:group={bn.syncMode} value="genesis" /> 풀 싱크 (제네시스부터)</label>
              <label><input type="radio" name="beacon-sync-mode" bind:group={bn.syncMode} value="checkpoint" /> 최근 확정 블록부터</label>
            </div>
          </fieldset>
          <div class="launch-fields">
            {#if bn.syncMode === 'checkpoint'}
              <label class="wide-field">체크포인트 동기화 URL
                <input type="url" required bind:value={bn.checkpointSyncUrl} spellcheck="false" autocapitalize="none" placeholder="https://…" />
                <small>--checkpoint-sync-url</small>
              </label>
            {/if}
            <label>REST API 수신 IP<input required bind:value={bn.httpIp} spellcheck="false" /><small>--http-host</small></label>
            {#each bnPorts as [key,label,flag]}<label>{label} 포트<input type="number" required min="1" max="65535" bind:value={bn[key]} /><small>{flag}</small></label>{/each}
            <label>최대 피어 수<input type="number" required min="0" max="65535" bind:value={bn.maxPeers} /><small>--p2p-max-peers</small></label>
          </div>
          <div class="launch-checks">
            <label><input type="checkbox" bind:checked={bn.enableUpnp} disabled={network.isolatedBeacon} /> UPnP 포트 매핑 <small>--enable-upnp</small></label>
            <label><input type="checkbox" bind:checked={bn.noDiscovery} disabled={network.isolatedBeacon} /> 피어 탐색 끄기 <small>--no-discovery</small></label>
            <label><input type="checkbox" bind:checked={bn.subscribeAllSubnets} /> 모든 서브넷 구독 <small>--subscribe-all-subnets</small></label>
          </div>
          <details class="advanced-options beacon-advanced">
            <summary>동기화·피어 고급 옵션</summary>
            <div class="launch-fields">
              <label class="wide-field">고정 피어 <small>--peer</small>
                <textarea rows="2" bind:value={peersText} disabled={network.isolatedBeacon} spellcheck="false" autocapitalize="none"
                  placeholder="/ip4/…/tcp/…/p2p/…"></textarea>
                <span class="field-note">직접 연결할 신뢰 피어의 multiaddr, ENR 또는 enode 주소를 한 줄에 하나씩 입력하세요.</span>
              </label>
              <label class="wide-field">추가 부트노드 <small>--bootstrap-node</small>
                <textarea rows="2" bind:value={bootnodesText} disabled={network.isolatedBeacon} spellcheck="false" autocapitalize="none"
                  placeholder="enr:… 또는 enode://…"></textarea>
                <span class="field-note">기본 탐색 목록에 추가할 ENR 또는 enode 주소를 한 줄에 하나씩 입력하세요. 피어 탐색을 켜면 적용됩니다.</span>
              </label>
            </div>
            {#if network.isolatedBeacon}<p class="help">격리 리허설 프로필에서는 피어 주소를 지정할 수 없습니다.</p>{/if}
            <p class="help">배치 한도는 한 번에 주고받는 수량이고, 버스트 배수는 일시적으로 허용하는 배치 한도의 배수입니다.</p>
            <div class="launch-fields">
              {#each network.beaconAdvancedFlags as flag (flag.name)}
                <label>{flag.label}
                  <input type="number" required min={flag.min} max={flag.max} step="1" bind:value={advanced[flag.name]}
                    oninvalid={event => { const panel = event.currentTarget.closest('details'); if (panel) panel.open = true; }} />
                  <small>--{flag.name}</small>
                  <span class="field-note">기본 {flag.defaultValue}{flag.name === 'block-batch-limit' ? ' · 최대 ' + flag.max : ''}</span>
                </label>
              {/each}
            </div>
            <button type="button" class="text-button" disabled={!advancedChanged} onclick={resetBeaconAdvanced}>고급 옵션 기본값으로 되돌리기</button>
          </details>
        </fieldset>
      {/if}
      <p class="help">수신 IP가 127.0.0.1이면 이 장비에서만 API에 연결할 수 있습니다. 0.0.0.0은 모든 IPv4 인터페이스에서 연결을 받습니다.</p>
    </div>
    <footer>
      {#if error}<p class="alert" role="alert">{error}</p>{/if}
      <div class="form-actions"><button type="button" class="outline" disabled={busy} onclick={close}>{editable ? '취소' : '닫기'}</button>{#if editable}<button type="submit" class="primary" disabled={busy}><Save size={16} /> {busy ? '저장 중…' : '설정 저장'}</button>{/if}</div>
    </footer>
  </form>
</dialog>
