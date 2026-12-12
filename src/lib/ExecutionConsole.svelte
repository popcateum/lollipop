<script lang="ts">
  import { t } from './i18n.svelte';
  import { tick } from 'svelte';
  import { Terminal } from '@lucide/svelte';
  import { rpcMethods } from './rpcMethods';
  import { executeRpc, errorText } from './api';

  let { profile, available }: { profile: string; available: boolean } = $props();
  type Entry = { command: string; output: string; failed: boolean };
  let command = $state(''), pending = $state(false);
  let entries = $state<Entry[]>([]);
  let input: HTMLInputElement;
  let output = $state<HTMLDivElement>();
  let cursor = 0, draft = '';

  const listId = $props.id();
  let suggest = $state(false), active = $state(-1);
  let prefix = $derived(command.trimStart().toLowerCase());
  let matches = $derived(suggest && available && !pending && /^[a-z0-9_.]+$/.test(prefix) && !rpcMethods.some(m => m === command.trimStart() || (m.includes('.') && m.toLowerCase() === prefix))
    ? rpcMethods.filter(method => method.toLowerCase().startsWith(prefix)) : []);
  function choose(method: string) {
    command = method.includes('.') ? method : method + ' ';
    suggest = false; active = -1;
    const cursorPosition = method.endsWith('()') ? command.length - 1 : command.length;
    void tick().then(() => {
      input.focus();
      input.setSelectionRange(cursorPosition, cursorPosition);
    });
  }
  function navigate(event: KeyboardEvent) {
    if (event.isComposing) return;
    if (matches.length) {
      if (event.key === 'Escape') { event.preventDefault(); suggest = false; return; }
      if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
        event.preventDefault();
        active = event.key === 'ArrowDown' ? (active + 1) % matches.length : (active <= 0 ? matches.length - 1 : active - 1);
        const index = active;
        void tick().then(() => document.getElementById(listId + '-' + index)?.scrollIntoView({block:'nearest'}));
        return;
      }
      if (event.key === 'Enter' || (event.key === 'Tab' && !event.shiftKey)) {
        event.preventDefault(); choose(matches[Math.max(active, 0)]); return;
      }
    }
    recall(event);
  }

  function recall(event: KeyboardEvent) {
    if (event.isComposing || !entries.length || !['ArrowUp', 'ArrowDown'].includes(event.key)) return;
    event.preventDefault();
    if (cursor === entries.length) draft = command;
    suggest = false;
    cursor = Math.max(0, Math.min(entries.length, cursor + (event.key === 'ArrowUp' ? -1 : 1)));
    command = entries[cursor]?.command ?? draft;
  }

  async function run(event: SubmitEvent) {
    event.preventDefault();
    const request = command.trim();
    if (!available || pending || !request) return;
    suggest = false; pending = true;
    let entry: Entry;
    try { entry = { command: request, output: await executeRpc(profile, request), failed: false }; }
    catch (reason) { entry = { command: request, output: errorText(reason), failed: true }; }
    entries = [...entries.slice(-11), entry];
    cursor = entries.length; draft = ''; command = ''; pending = false;
    await tick();
    if (output?.isConnected) {
      output.scrollTop = output.scrollHeight;
      input.focus({preventScroll: true});
    }
  }
</script>
<section class="panel form-panel rpc-console" aria-labelledby="console-title">
  <div class="panel-header"><div class="heading-icon"><Terminal size={19} /><h2 id="console-title">{t("RPC 콘솔")}</h2></div>
    {#if entries.length}<button class="text-button" disabled={pending} onclick={() => { entries = []; cursor = 0; draft = ''; }}>{t("기록 지우기")}</button>{/if}
  </div>
  <p class="help">{available ? t("eth.blockNumber로 현재 블록 높이를, eth.getBlock(100)으로 100번 블록을 조회하세요. eth. 또는 eth_를 입력하면 명령 후보가 표시됩니다.") : t("실행 노드를 시작하면 RPC 명령을 입력할 수 있습니다.")}</p>
  {#if entries.length}
    <div class="console-output" role="log" aria-label={t("콘솔 응답")} bind:this={output}>
      {#each entries as entry}
        <div class="console-entry"><code>› {entry.command}</code><pre class:failed={entry.failed}>{entry.output}</pre></div>
      {/each}
    </div>
  {/if}
  <form class="query-input" onsubmit={run}>
    <div class="rpc-command-field">
      <label for={listId + '-input'}>{t("RPC 명령")}</label>
      <input id={listId + '-input'} class="console-input" role="combobox" aria-autocomplete="list" aria-expanded={matches.length > 0}
        aria-controls={listId} aria-activedescendant={matches.length && active >= 0 ? listId + '-' + active : undefined}
        bind:this={input} bind:value={command} oninput={() => { suggest = true; active = -1; cursor = entries.length; }}
        onkeydown={navigate} onblur={() => suggest = false} onfocus={() => { active = -1; suggest = true; }}
        placeholder="eth.getBlock(100)" maxlength="131072" disabled={!available || pending}
        spellcheck="false" autocomplete="off" autocapitalize="off" />
      <div id={listId} class="rpc-suggestions" role="listbox" aria-label={t("RPC 메서드 후보")} hidden={!matches.length}>
        {#each matches as method, i (method)}
          <button type="button" role="option" id={listId + '-' + i} aria-selected={active === i} tabindex="-1"
            onpointerdown={event => event.preventDefault()} onclick={() => choose(method)}>{method}</button>
        {/each}
      </div>
    </div>
    <button class="primary" disabled={!available || pending || !command.trim()}>{pending ? t("실행 중…") : t("명령 실행")}</button>
  </form>
</section>
