<script lang="ts">
  import { t } from './i18n.svelte';
  import StorageMetric from './StorageMetric.svelte';
  import { ChevronRight } from '@lucide/svelte';
  import { binaries, nodeState, numberText, roleNames, type Snapshot } from './api';
  let { role, snapshot, showSnapSync = false, open }: { role: 'execution' | 'beacon'; snapshot: Snapshot | null; showSnapSync?: boolean; open: () => void } = $props();
  let node = $derived(snapshot?.nodes.find((n) => n.role === role));
  let execution = $derived(role === 'execution');
  let syncing = $derived(execution ? snapshot?.executionSyncing : snapshot?.beaconSyncing);
</script>
<button class="panel node-card" data-role={role} onclick={open} aria-label={roleNames[role] + t(" 상세 보기")}>
  <div class="card-title">
    <div><h2>{roleNames[role]}</h2><span class="binary">{binaries[role]}</span></div>
    <span class="status" class:on={node?.running} class:bad={node?.lastError && !node?.running}>{nodeState(node)}</span>
  </div>
  <div class="metrics">
    <div class="metric"><span class="metric-label">{execution ? t("블록 높이") : t("헤드 슬롯")}</span><strong>{numberText(execution ? snapshot?.blockHeight : snapshot?.headSlot)}</strong></div>
    <div class="metric"><span class="metric-label">{t("피어")}</span><strong>{numberText(execution ? snapshot?.executionPeers : snapshot?.beaconPeers)}</strong></div>
    {#if showSnapSync && snapshot?.executionSyncing}
      <div class="card-sync-blocks">
        <span class="metric-label">{t("동기화 블록 (현재 / 목표)")}</span>
        <b>{numberText(snapshot.executionSyncCurrentBlock)} / {numberText(snapshot.executionSyncHighestBlock)}</b>
      </div>
    {/if}
  </div>
  <StorageMetric {role} {snapshot} />
  <div class="metric-foot"><span class="foot-right">{t("상세 보기")} <ChevronRight size={15} /></span><span>{snapshot?.startingApis?.includes(role) ? t("API 준비 중") : syncing == null ? t("응답 대기") : syncing ? t("동기화 중") : t("동기화 완료")}</span></div>
</button>
