<script lang="ts">
  import { numberText, type Snapshot } from './api';
  let { snapshot }: { snapshot: Snapshot } = $props();
  let current = $derived(snapshot.executionSyncCurrentBlock);
  let highest = $derived(snapshot.executionSyncHighestBlock);
</script>

<section class="panel snap-progress" aria-labelledby="snap-progress-title">
  <div class="panel-header">
    <h2 id="snap-progress-title">스냅 동기화</h2>
    {#if snapshot.executionSyncing}
      <span>{highest === 0 ? '목표 블록 대기' : '동기화 중'}</span>
    {/if}
  </div>
  {#if snapshot.executionSyncing}
    <dl>
      <div><dt>현재 동기화 블록 <code>eth.syncing.currentBlock</code></dt><dd>{numberText(current)}</dd></div>
      <div><dt>목표 블록 <code>eth.syncing.highestBlock</code></dt><dd>{numberText(highest)}</dd></div>
    </dl>
    {#if current != null && highest != null && highest > 0}
      <progress value={Math.min(current, highest)} max={highest} aria-label="목표 블록 대비 현재 동기화 블록" aria-valuetext={numberText(current) + ' / ' + numberText(highest)}></progress>
    {/if}
  {:else}
    <p class="help">{snapshot.executionSyncing === false ? '진행 중인 동기화가 없습니다.' : snapshot.startingApis?.includes('execution') ? '실행 RPC 준비 중' : '동기화 상태 응답 대기'}</p>
  {/if}
</section>
