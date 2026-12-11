<script lang="ts">
  import { t, language } from './i18n.svelte';
  import Select from './Select.svelte';
  import { ChevronRight, FileText, Pause, Play, Search } from '@lucide/svelte';
  import { desktop, errorText, getLogs, subscribeLogs, roles, type Role } from './api';
  let { initial = 'all', compact = false, open, profile = '' }:
    { initial?: Role | 'all'; compact?: boolean; open?: () => void; profile?: string } = $props();
  let selected = $state<Role | 'all'>('all');
  $effect(() => { selected = initial; });
  let query = $state(''), paused = $state(false), error = $state(''), loading = $state(true);
  const roleTags = { execution: 'gpop', beacon: 'beacon', validator: 'validator' };
  type Line = { role: Role; message: string; timestamp: number | null };
  let rows = $state<Line[]>([]);
  let filtered = $derived(rows.filter(r => !query || (r.message + roleTags[r.role]).toLowerCase().includes(query.toLowerCase())));

  function line(role: Role, raw: string): Line {
    const matched = raw.match(/^\[?(\d{13}|\d{10}|\d{4}-\d\d-\d\dT[\d:.,+Z-]+)\]?\s+(.+)$/);
    if (!matched) return { role, message: raw, timestamp: null };
    const value = matched[1];
    const stamp = /^\d+$/.test(value) ? Number(value) * (value.length === 10 ? 1000 : 1) : Date.parse(value);
    return { role, message: matched[2], timestamp: Number.isFinite(stamp) ? stamp : null };
  }
  $effect(() => {
    const current = selected, stopped = paused, small = compact;
    // A data-directory change reconnects all subscriptions to the new manager.
    void profile;
    if (!desktop || stopped) { loading = false; return; }
    let active = true;
    const groups = new Map<Role, Line[]>();
    const failures = new Map<Role, string>();
    const off: (() => Promise<void>)[] = [];
    const timers: ReturnType<typeof setTimeout>[] = [];
    const selectedRoles = current === 'all' ? roles : [current];
    loading = true; error = ''; rows = [];
    function update(role: Role, raw: string[]) {
      if (!active) return;
      groups.set(role, raw.slice(-(small ? 6 : 150)).map(text => line(role, text)).reverse());
      rows = Array.from(groups.values()).flat().sort((a, b) => (b.timestamp ?? 0) - (a.timestamp ?? 0));
      failures.delete(role);
      error = Array.from(failures.values()).join(' · ');
      loading = false;
    }
    async function connect(role: Role) {
      try {
        update(role, await getLogs(role, small ? 6 : 150));
        if (!active) return;
        const stop = await subscribeLogs(role, (latest) => update(role, latest));
        if (active) off.push(stop);
        else await stop();
      } catch (reason) {
        if (!active) return;
        failures.set(role, roleTags[role] + ' · ' + errorText(reason));
        error = Array.from(failures.values()).join(' · ');
        loading = false;
        timers.push(setTimeout(() => { if (active) void connect(role); }, 5000));
      }
    }
    for (const role of selectedRoles) void connect(role);
    return () => {
      active = false;
      for (const timer of timers) clearTimeout(timer);
      for (const stop of off) void stop().catch(() => {});
    };
  });
</script>

<section class="panel logs-panel">
  <div class="panel-header">
    <div class="heading-icon"><FileText size={18} /><h2>{compact ? t("최근 로그") : t("프로세스 로그")}</h2></div>
    {#if compact && open}
      <button class="text-button" onclick={open}>{t("전체 로그")} <ChevronRight size={15} /></button>
    {:else}
      <button class="outline small" onclick={() => { paused = !paused; }} aria-pressed={paused}>
        {#if paused}<Play size={13} /> {t("다시 보기")}{:else}<Pause size={13} /> {t("일시정지")}{/if}
      </button>
    {/if}
  </div>
  {#if !compact}
    <div class="log-controls">
      <Select label={t("로그 대상")} bind:value={selected} disabled={paused} options={[
        { value: 'all', label: t("모든 프로세스") }, { value: 'execution', label: t("실행 노드") },
        { value: 'beacon', label: t("비콘 노드") }, { value: 'validator', label: t("검증자") },
      ]} />
      <label class="search"><Search size={15} /><input bind:value={query} placeholder={t("로그 검색")} aria-label={t("로그 검색")} /></label>
    </div>
  {/if}
  {#if error}<p class="alert" role="status">{error}</p>{/if}
  {#if filtered.length}
    <ol class="log-list" class:compact>
      {#each filtered.slice(0, compact ? 4 : 450) as row}
        <li class:log-error={/\b(error|fatal|crit)\b/i.test(row.message)} class:log-warn={/\bwarn(?:ing)?\b/i.test(row.message)}><time title={row.timestamp ? new Date(row.timestamp).toLocaleString(language.tag) : ''}>{row.timestamp ? new Date(row.timestamp).toLocaleTimeString('en-GB', {hour12:false}) : '—'}</time><span class="log-tag">{roleTags[row.role]}</span><code>{row.message}</code></li>
      {/each}
    </ol>
  {:else}
    <div class="empty-log"><FileText size={28} /><p>{loading ? t("로그를 불러오는 중…") : query ? t("검색 결과가 없습니다.") : t("표시할 로그가 없습니다.")}</p>{#if !loading && !query}<small>{!desktop ? t("데스크톱 앱에서 노드의 실시간 로그를 확인할 수 있습니다.") : t("노드를 시작하면 동기화 및 피어 연결 기록이 여기에 표시됩니다.")}</small>{/if}</div>
  {/if}
</section>
