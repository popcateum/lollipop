<script lang="ts">
  import { t } from './i18n.svelte';
  import { onMount, onDestroy } from 'svelte';
  import { WalletCards, Search } from '@lucide/svelte';
  import type { HDNodeWallet, Wallet } from 'ethers';
  import Select from './Select.svelte';
  import { errorText, type ExecutionAccount } from './api';
  import { addressText, balances, connect, pop, saveKey } from './funding';
  import {
    discover,
    encryptAccount,
    newPhrase,
    phraseRoot,
    privateWallet,
    unlock,
    type Candidate,
  } from './walletCrypto';

  let {
    profile,
    mainnet,
    creating,
    close,
    onsaved,
  }: {
    profile: string;
    mainnet: boolean;
    creating: boolean;
    close: () => void;
    onsaved: (n: number) => void;
  } = $props();
  let method = $state<'phrase' | 'private' | 'file'>('phrase'),
    phase = $state<'input' | 'accounts'>('input');
  let generated = $state(''),
    input = $state(''),
    original = $state(''),
    password = $state(''),
    confirm = $state('');
  let file = $state<File | null>(null),
    recorded = $state(false),
    busy = $state(''),
    error = $state(''),
    hint = $state('');
  let found = $state<Candidate[]>([]),
    selected = $state<number[]>([]),
    next = $state(0),
    startAt = $state(0);
  let root: HDNodeWallet | null = null,
    single: Wallet | null = null,
    dialog: HTMLDialogElement,
    live = true;
  onMount(() => {
    dialog.showModal();
    if (creating) generated = newPhrase();
  });
  function clearSecrets() {
    input = original = password = confirm = generated = '';
    root = single = null;
    file = null;
  }
  onDestroy(() => {
    live = false;
    clearSecrets();
  });
  function switchMethod() {
    input = original = '';
    file = null;
    error = '';
  }
  function merge(rows: Candidate[]) {
    if (!live) return;
    const map = new Map(found.map((row) => [row.index, row]));
    for (const row of rows) {
      if (row.wei !== null && BigInt(row.wei) > 0n && !map.has(row.index))
        selected = [...selected, row.index];
      map.set(row.index, row);
    }
    found = [...map.values()].sort((a, b) => a.index - b.index);
  }
  async function search(start: number) {
    if (!root || !mainnet || !Number.isSafeInteger(start) || start < 0 || start > 2147483647)
      return;
    error = hint = '';
    busy = t("계정 잔액 조회 중…");
    try {
      const end = await discover(
        root,
        start,
        async (addresses) => {
          if (!live) throw new Error(t("조회 종료"));
          return balances(profile, addresses);
        },
        (rows) => {
          merge(rows);
          if (live) {
            next = rows[rows.length - 1].index + 1;
            startAt = next;
          }
        }
      );
      if (live) {
        next = end;
        startAt = end;
        hint =
          t("마지막 조회 인덱스 ") +
          (end - 1).toLocaleString() +
          t(". 더 찾으려면 다음 시작 인덱스를 지정하세요.");
      }
    } catch (reason) {
      if (live) {
        error = errorText(reason);
        hint =
          t("잔액을 확인한 계정과 기본 계정을 가져올 수 있습니다. 같은 인덱스부터 다시 조회할 수 있습니다.");
      }
    } finally {
      if (live) busy = '';
    }
  }
  async function identify() {
    busy = t("계정 확인 중…");
    error = hint = '';
    found = [];
    selected = [];
    next = startAt = 0;
    try {
      if (creating || method === 'phrase') root = phraseRoot(creating ? generated : input);
      else if (method === 'private') single = privateWallet(input);
      else {
        if (!file || file.size > 65536)
          throw new Error(t("64 KiB 이하의 암호화된 V3 키 파일을 선택하세요."));
        const wallet = await unlock(await file.text(), original);
        if (!live) return;
        single = wallet;
      }
      const addr = (root?.deriveChild(0) ?? single)!.address;
      found = [{ index: 0, address: addr, wei: null }];
      selected = [0];
      phase = 'accounts';
      input = original = generated = '';
      file = null;
      if (!creating && root && mainnet) {
        await search(0);
        if (live) {
          const funded = found.filter((x) => x.wei !== null && BigInt(x.wei) > 0n);
          selected = funded.length ? funded.map((x) => x.index) : [0];
        }
      } else if (mainnet && !creating) {
        try {
          const [wei] = await balances(profile, [addr]);
          if (live) found = [{ index: 0, address: addr, wei }];
        } catch (reason) {
          if (live) error = errorText(reason);
        }
      }
    } catch (reason) {
      if (live) error = errorText(reason);
    } finally {
      if (live) busy = '';
    }
  }
  async function save() {
    if (!selected.length || !password || password !== confirm) {
      error = t("계정을 선택하고 같은 저장 암호를 두 번 입력하세요.");
      return;
    }
    let saved: ExecutionAccount[] = [];
    error = '';
    try {
      for (const index of selected) {
        if (!live) return;
        busy = t("암호화 중 · ") + (saved.length + 1) + ' / ' + selected.length;
        const key = (root?.deriveChild(index) ?? single)!.privateKey;
        const encrypted = await encryptAccount(key, password);
        if (!live) return;
        saved.push(await saveKey(profile, encrypted));
      }
      if (!live) return;
      const funded = found.find(
        (row) => selected.includes(row.index) && row.wei !== null && BigInt(row.wei) > 0n
      );
      const active =
        saved.find((account) => account.address.toLowerCase() === funded?.address.toLowerCase()) ??
        saved[0];
      await connect(profile, active.fileName);
      if (live) {
        clearSecrets();
        onsaved(saved.length);
      }
    } catch (reason) {
      if (live)
        error =
          (saved.length ? t("{0}개 계정을 저장했습니다. 다시 시도하세요. ", saved.length) : '') +
          errorText(reason);
    } finally {
      if (live) busy = '';
    }
  }
  async function submit(e: SubmitEvent) {
    e.preventDefault();
    if (busy) return;
    if (phase === 'input') await identify();
    else await save();
  }
  function toggle(index: number) {
    selected = selected.includes(index)
      ? selected.filter((i) => i !== index)
      : [...selected, index];
  }
</script>

<dialog
  bind:this={dialog}
  class="launch-dialog"
  aria-labelledby="wallet-action-title"
  oncancel={(e) => {
    e.preventDefault();
    if (!busy) close();
  }}
>
  <form onsubmit={submit}>
    <header>
      <div class="heading-icon">
        <WalletCards size={20} />
        <h2 id="wallet-action-title">{creating ? t("새 지갑 만들기") : t("지갑 가져오기")}</h2>
      </div>
    </header>
    <div class="launch-scroll">
      {#if phase === 'input'}
        {#if creating}
          <h3>{t("복구 문구 백업")}</h3>
          <p class="help">{t("12개 단어를 순서대로 기록하세요. 이 문구로 지갑을 복구할 수 있습니다.")}</p>
          <ol class="recovery-words">
            {#each generated.split(' ') as word, i (i)}<li><small>{i + 1}</small> {word}</li>{/each}
          </ol>
          <label class="check"
            ><input type="checkbox" bind:checked={recorded} required /><span
              >{t("복구 문구를 안전한 곳에 기록했습니다.")}</span
            ></label
          >
        {:else}
          <Select
            label={t("가져오기 방식")}
            showLabel
            bind:value={method}
            disabled={!!busy}
            onchange={switchMethod}
            options={[
              { value: 'phrase', label: t("복구 문구 (니모닉)") },
              { value: 'private', label: t("개인키") },
              { value: 'file', label: t("암호화된 EN 키 파일") },
            ]}
          />
          {#if method === 'file'}
            <label class="field"
              ><span>{t("EN 키스토어 파일 (V3)")}</span><input
                type="file"
                required
                onchange={(e) => (file = e.currentTarget.files?.[0] ?? null)}
              /></label
            >
            <label class="field"
              ><span>{t("기존 키 파일 암호")}</span><input
                type="password"
                autocomplete="off"
                bind:value={original}
                required
              /></label
            >
          {:else}
            <label class="field"
              ><span>{method === 'phrase' ? t("복구 문구") : t("개인키")}</span><input
                type="password"
                bind:value={input}
                required
                autocomplete="off"
                spellcheck="false"
                autocapitalize="off"
                placeholder={method === 'phrase' ? t("영문 단어를 순서대로 입력") : '0x…'}
              /></label
            >
            {#if method === 'phrase'}<p class="field-note">
                {t("MetaMask 기본 경로에서 POP를 보유한 계정을 찾습니다. 연속 20개 주소의 잔액이 0이면\n                자동 탐색을 마칩니다.")}
              </p>{/if}
          {/if}
        {/if}
      {:else}
        <h3>{creating ? t("생성한 계정") : t("가져올 계정")}</h3>
        <div class="funding-items" aria-label={t("가져올 계정")}>
          {#each found.filter((x) => x.index === 0 || (x.wei !== null && BigInt(x.wei) > 0n) || selected.includes(x.index) || (x.index === next - 20 && x.index > 0)) as item (item.index)}
            <label class="funding-row check"
              ><input
                type="checkbox"
                checked={selected.includes(item.index)}
                disabled={!!busy}
                onchange={() => toggle(item.index)}
              />
              <span
                ><strong>{t("계정")} {item.index + 1}</strong>
                <small
                  >{creating
                    ? ''
                    : item.wei === null
                      ? t("잔액 미조회")
                      : pop(item.wei) + ' POP'}</small
                ><code>{addressText(item.address)}</code></span
              >
            </label>
          {/each}
        </div>
        {#if !creating && method === 'phrase' && mainnet}
          <div class="account-scan">
            <label class="field"
              ><span>{t("탐색 시작 인덱스")}</span><input
                type="number"
                bind:value={startAt}
                min="0"
                max="2147483647"
                disabled={!!busy}
              /></label
            >
            <button
              type="button"
              class="outline"
              disabled={!!busy || !Number.isInteger(startAt) || startAt < 0 || startAt > 2147483647}
              onclick={() => search(startAt)}><Search size={15} /> {t("계정 더 찾기")}</button
            >
          </div>
        {/if}
        {#if hint}<p class="help">{hint}</p>{/if}
        <div class="field-pair wallet-passwords">
          <label class="field"
            ><span>{t("저장 암호")}</span><input
              type="password"
              bind:value={password}
              autocomplete="new-password"
              required
              minlength="8"
              maxlength="256"
            /></label
          >
          <label class="field"
            ><span>{t("저장 암호 확인")}</span><input
              type="password"
              bind:value={confirm}
              autocomplete="new-password"
              required
              minlength="8"
              maxlength="256"
            /></label
          >
        </div>
        <p class="field-note">
          {t("새 계정은 이 암호로 실행 노드 키스토어에 저장합니다. 이미 등록된 계정은 기존 암호로\n          서명합니다.")}
        </p>
      {/if}
      {#if error}<p class="alert" role="alert">{error}</p>{/if}
      {#if busy}<p class="help" role="status">{busy}</p>{/if}
    </div>
    <footer>
      <div class="form-actions">
        <button type="button" class="outline" disabled={!!busy} onclick={close}>{t("취소")}</button>
        <button
          class="primary"
          type="submit"
          disabled={!!busy ||
            (phase === 'input' && creating && !recorded) ||
            (phase === 'accounts' && !selected.length)}
        >
          {phase === 'input'
            ? creating
              ? t("다음")
              : method === 'phrase'
                ? t("계정 찾기")
                : t("계정 확인")
            : t("저장하고 연결")}</button
        >
      </div>
    </footer>
  </form>
</dialog>
