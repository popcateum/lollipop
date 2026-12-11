<script lang="ts">
  import { t, language } from './i18n.svelte';
  import { HardDrive } from '@lucide/svelte';
  import type { Role, Snapshot } from './api';

  let { role, snapshot }: { role: Role; snapshot: Snapshot | null } = $props();
  let descriptions = $derived({
    execution: t("체인 DB와 과거 블록 파일"),
    beacon: t("비콘 DB, 블롭, 데이터 컬럼 파일"),
    validator: t("슬래싱 방지 이력을 보관하는 검증자 DB"),
  });
  const units = ['B', 'KiB', 'MiB', 'GiB', 'TiB', 'PiB'];
  function formatBytes(bytes: number) {
    let amount = bytes;
    let unit = 0;
    while (amount >= 1024 && unit < units.length - 1) {
      amount /= 1024;
      unit++;
    }
    return amount.toLocaleString(language.tag, { maximumFractionDigits: 1 }) + ' ' + units[unit];
  }

  let usage = $derived(snapshot?.storageUsage);
  let bytes = $derived(usage?.[role]);
  let value = $derived(!usage ? '—' : usage.measuredAt == null ? t("집계 중") : bytes == null ? t("조회 불가") : formatBytes(bytes));
  let description = $derived.by(() => {
    const scope = t("{0}의 디스크 할당량", descriptions[role]);
    if (usage?.measuredAt == null) return scope;
    if (bytes == null) return scope + t("을 확인할 수 없습니다. 데이터 경로와 읽기 권한을 확인하세요.");
    return scope + ' · ' + bytes.toLocaleString(language.tag) + ' B · ' + new Date(usage.measuredAt * 1000).toLocaleTimeString(language.tag) + t(" 측정");
  });
</script>

<div class="storage-metric" title={description}>
  <span><HardDrive size={15} aria-hidden="true" />{role === 'validator' ? t("슬래싱 방지 DB") : t("동기화 데이터")}</span>
  <strong>{value}</strong>
</div>

<style>
  .storage-metric { display: flex; align-items: baseline; justify-content: space-between; flex-wrap: wrap; gap: 4px 12px; }
  span { display: inline-flex; align-items: center; gap: 6px; font-size: 12px; font-weight: 650; }
  strong { font: 700 14px var(--mono); }
</style>
