<script lang="ts">
  import { t, language } from './i18n.svelte';
  import { Braces } from '@lucide/svelte';
  import { queryNodeApi, errorText, type NodeQuery } from './api';
  let { role, profile, available }: { role: 'execution' | 'beacon'; profile: string; available: boolean } = $props();
  type Choice = [NodeQuery, string, string];
  let operations: Record<'execution'|'beacon', Choice[]> = $derived({
    execution: [
      ['accounts',t("지갑 주소 목록"),'eth_accounts'], ['latestBlock',t("최신 블록"),'eth_getBlockByNumber'], ['executionSync',t("동기화 상태"),'eth_syncing'],
      ['executionPeers',t("피어 수"),'net_peerCount'], ['chainId',t("체인 ID"),'eth_chainId'], ['clientVersion',t("클라이언트 버전"),'web3_clientVersion'],
    ],
    beacon: [
      ['beaconSync',t("동기화 상태"),'/eth/v1/node/syncing'], ['finality',t("확정 체크포인트"),'/eth/v1/beacon/states/head/finality_checkpoints'],
      ['beaconPeers',t("피어 수"),'/eth/v1/node/peer_count'], ['genesis',t("제네시스"),'/eth/v1/beacon/genesis'], ['beaconVersion',t("클라이언트 버전"),'/eth/v1/node/version'],
    ],
  });
  let pending = $state(false), method = $state(''), result = $state(''), error = $state(''), time = $state('');
  let argument = $state('');
  async function lookup(event: SubmitEvent) {
    event.preventDefault();
    const value = argument.trim();
    await run(role === 'execution'
      ? [{balance:{address:value}}, t("계정 잔액"), 'eth_getBalance · ' + value]
      : [{header:{slot:value}}, t("블록 헤더"), '/eth/v1/beacon/headers/' + value]);
  }
  async function run([query,,endpoint]: Choice) {
    if (pending || !available) return;
    pending = true; method = endpoint; result = error = time = '';
    try {
      const data = await queryNodeApi(profile, query);
      result = JSON.stringify(data, null, 2);
      time = new Date().toLocaleTimeString(language.tag);
    } catch (reason) { error = errorText(reason); }
    finally { pending = false; }
  }
</script>
<section class="panel form-panel api-panel">
  <div class="heading-icon"><Braces size={19} /><h2>{role === 'execution' ? t("JSON-RPC 조회") : t("비콘 REST API 조회")}</h2></div>
  {#if !available}<p class="help">{t("노드가 실행되면 조회할 수 있습니다.")}</p>{/if}
  <div class="query-actions">{#each operations[role] as item}<button class="outline" title={item[2]} disabled={!available || pending} onclick={() => run(item)}>{item[1]}</button>{/each}</div>
  <form class="query-input" onsubmit={lookup}>
    <label>{role === 'execution' ? t("계정 주소") : t("슬롯 번호")}
      <input bind:value={argument} required disabled={!available || pending}
        pattern={role === 'execution' ? '0x[0-9a-fA-F]{40}' : '[0-9]+'}
        placeholder={role === 'execution' ? '0x…' : t("예: 144000")} spellcheck="false" />
    </label>
    <button class="outline" disabled={!available || pending}>{role === 'execution' ? t("계정 잔액 조회") : t("블록 헤더 조회")}</button>
  </form>
  {#if method}<div class="query-info" role="status"><code>{method}</code><span>{pending ? t("조회 중…") : time}</span></div>{/if}
  {#if error}<p class="alert" role="alert">{error}</p>{/if}
  {#if result}
    <label class="query-output">{t("응답")}{#if method.startsWith('eth_getBalance')} {t("· Wei (16진수)")}{/if}
      <textarea class="query-result" readonly value={result} rows={Math.min(12, Math.max(2, result.split('\n').length))}></textarea>
    </label>
  {/if}
</section>
