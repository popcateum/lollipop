<script lang="ts">
  import { t } from './i18n.svelte';
  import { onDestroy } from 'svelte';
  import { KeyRound, FileKey2, ExternalLink, ArrowRight, Copy, Check } from '@lucide/svelte';
  import ToastNotice from './ToastNotice.svelte';
  import Select from './Select.svelte';
  import PathField from './PathField.svelte';
  import { gwei } from './funding';
  import { generationPrompt, type KeyStep } from './generationPrompt';
  import { desktop, errorText, closeKeySession, copyRecoveryPhrase, openDepositPage, readKeySession, startKeySession, startImportSession, writeKeySession } from './api';

  let { depositEnabled, walletConfigured, importLocked, openSettings, onbusy, onkeys, ondeposit }: {
    depositEnabled: boolean; walletConfigured: boolean; importLocked: boolean; openSettings: () => void;
    ondeposit: (file: string) => void; onbusy: (value: boolean) => void; onkeys: (keys: string[], imported: boolean) => void;
  } = $props();
  let previouslySigned = $state(false), importConfirmed = $state(false), historyFile = $state('');
  let mode = $state<'create' | 'import'>('create');
  let withdrawal = $state(''), count = $state(1), output = $state(''), keysDir = $state('');
  let compounding = $state(true), amount = $state('32');
  let amountGwei = $derived(gwei(compounding ? amount : '32'));
  let validAmount = $derived(amountGwei !== null && amountGwei >= 32000000000 && amountGwei <= 2048000000000);
  let busy = $state(false), error = $state(''), result = $state(''), generated = $state('');
  let step = $state<KeyStep | null>(null), words = $state<string[]>([]), entry = $state(''), accountPassword = $state('');
  let stepError = $state(''), checkingPhrase = false, creating = false;
  let copyState = $state<'ready' | 'copying' | 'copied' | 'failed'>('ready');
  let dialog: HTMLDialogElement, id: string | undefined, epoch = 0;
  let timer: ReturnType<typeof setTimeout>, buffer = '', decoder = new TextDecoder(), lastOutput = 0;

  function switchMode(value: 'create' | 'import') {
    mode = value; result = error = accountPassword = ''; importConfirmed = false;
  }
  async function copyWords() {
    if (!id || step !== 'backup' || copyState === 'copying') return;
    const shown = words;
    copyState = 'copying';
    try {
      await copyRecoveryPhrase(id, shown.join(' '));
      if (words === shown) copyState = 'copied';
    } catch {
      if (words === shown) copyState = 'failed';
    }
  }
  async function finish() {
    const session = id;
    ++epoch; id = undefined; clearTimeout(timer);
    words = []; entry = accountPassword = buffer = stepError = ''; step = null;
    checkingPhrase = creating = false; decoder = new TextDecoder();
    dialog?.close();
    if (session) {
      try { await closeKeySession(session); }
      catch (reason) { error = errorText(reason); }
    }
    busy = false; onbusy(false);
  }
  async function advance(e: SubmitEvent) {
    e.preventDefault();
    const session = id, current = step, revision = epoch;
    if (!session || !current) return;
    stepError = '';
    let answer = '\r';
    if (current === 'verify') {
      const phrase = entry.trim().toLowerCase().split(/\s+/);
      if (phrase.length !== 24 || phrase.some(word => !/^[a-z]+$/.test(word))) {
        stepError = t("기록한 영문 단어 24개를 순서대로 입력하세요."); return;
      }
      answer = phrase.join(' ') + '\r'; checkingPhrase = true;
    } else if (current === 'password' || current === 'confirmPassword') {
      if ([...entry].length < 12 || /[\x00-\x1f\x7f]/.test(entry) || entry.trim() !== entry) {
        stepError = t("앞뒤 공백과 제어문자 없이 12자 이상 입력하세요."); return;
      }
      answer = entry + '\r';
    } else if (current === 'withdrawal') answer = withdrawal.trim() + '\r';
    entry = ''; words = []; step = null; buffer = ''; lastOutput = Date.now();
    try { await writeKeySession(session, answer); if (revision === epoch) schedule(session, revision); }
    catch (reason) { if (revision === epoch) { error = errorText(reason); await finish(); } }
  }
  function schedule(session: string, revision: number) {
    timer = setTimeout(() => { void poll(session, revision); }, 120);
  }
  async function poll(session: string, revision: number) {
    if (revision !== epoch) return;
    try {
      const part = await readKeySession(session);
      if (revision !== epoch) return;
      if (part.exitCode !== null) {
        const importing = mode === 'import';
        if (part.exitCode !== 0) throw new Error(part.error || (importing ? t("가져오기에 실패했습니다. 지갑 암호 파일과 키스토어 암호를 확인하세요.") : t("키 생성에 실패했습니다. 입력값과 저장 폴더를 확인하세요.")));
        if (!importing && part.depositFile) { generated = part.depositFile; ondeposit(generated); }
        await finish();
        importConfirmed = false;
        result = importing ? t("검증자 지갑에 키를 가져왔습니다.") : t("키와 공개 예치 파일을 생성했습니다.");
        onkeys(part.pubkeys, importing);
        return;
      }
      if (part.bytes.length) {
        buffer += decoder.decode(Uint8Array.from(part.bytes), { stream: true });
        lastOutput = Date.now();
      }
      if (mode === 'create') {
        const found = generationPrompt(buffer);
        if (found) {
          buffer = ''; words = found.words; copyState = 'ready';
          if (found.step === 'finish') { await writeKeySession(session, '\r'); }
          else {
            stepError = found.retry ? t("입력값을 다시 확인하세요.") : found.step === 'backup' && checkingPhrase ? t("복구 문구가 일치하지 않습니다. 단어와 순서를 다시 확인하세요.") : '';
            step = found.step; return;
          }
        } else if (buffer.includes('Creating your keys.')) creating = true;
        if (!creating && Date.now() - lastOutput > 90_000) throw new Error(t("키 생성 도구의 다음 단계를 확인할 수 없습니다. 다시 시도하세요."));
      } else if (/password[^\r\n]{0,100}:\s*$/i.test(buffer) || /\[accept\/decline\]/.test(buffer)) {
        throw new Error(t("가져오기를 완료할 수 없습니다. 키스토어 암호와 지갑 암호 파일을 확인하세요."));
      }
      buffer = buffer.slice(-8192);
      if (revision === epoch) schedule(session, revision);
    } catch (reason) {
      if (revision === epoch) { error = errorText(reason); await finish(); }
    }
  }
  async function start(e: SubmitEvent) {
    e.preventDefault();
    if (busy || !desktop || (mode === 'create' && !validAmount) || (mode === 'import' && (importLocked || !walletConfigured || !importConfirmed))) return;
    const revision = ++epoch;
    busy = true; onbusy(true); error = result = ''; lastOutput = Date.now();
    dialog.showModal();
    try {
      const session = mode === 'create'
        ? await startKeySession(output.trim(), withdrawal.trim(), count, { compounding, amountGwei: amountGwei! })
        : await startImportSession(keysDir.trim(), previouslySigned, previouslySigned ? historyFile.trim() : null, previouslySigned && importConfirmed, accountPassword);
      if (revision !== epoch) { await closeKeySession(session); return; }
      accountPassword = ''; id = session; lastOutput = Date.now(); schedule(session, revision);
    } catch (reason) { if (revision === epoch) { error = errorText(reason); await finish(); } }
  }
  function importGenerated() {
    keysDir = generated.replace(/[\\/][^\\/]+$/, '');
    previouslySigned = false; switchMode('import');
  }
  async function launchDeposit() {
    error = '';
    try { await openDepositPage(); } catch (reason) { error = errorText(reason); }
  }
  onDestroy(() => { void finish(); });
</script>

<section class="panel form-panel key-tools">
  <div class="panel-header"><div class="heading-icon"><KeyRound size={19} /><h2>{t("검증자 키")}</h2></div>
  <div class="segmented" aria-label={t("키 작업")}>
    <button type="button" class:active={mode === 'create'} aria-pressed={mode === 'create'} disabled={busy} onclick={() => switchMode('create')}>{t("새 키 생성")}</button>
    <button type="button" class:active={mode === 'import'} aria-pressed={mode === 'import'} disabled={busy} onclick={() => switchMode('import')}>{t("키 가져오기")}</button>
  </div>
  </div>
  <form onsubmit={start}>
    {#if mode === 'create'}
      <p class="help">{t("출금 주소를 확인하고 복구 문구를 오프라인에 보관하세요. 예치에는 공개 예치 JSON 파일을 사용합니다.")}</p>
      <div class="field-pair">
        <label class="field"><span>{t("출금 주소")}</span><input bind:value={withdrawal} required pattern={'0x[0-9a-fA-F]{40}'} placeholder="0x…" spellcheck="false" autocomplete="off" /></label>
        <label class="field"><span>{t("검증자 수")}</span><input type="number" bind:value={count} required min="1" max="65535" step="1" /></label>
      </div>
      <div class="field-pair deposit-terms">
        <Select label={t("출금 자격 증명")} showLabel bind:value={compounding} disabled={busy} options={[
          {value:true,label:t("0x02 · 복리형")}, {value:false,label:t("0x01 · 일반형")}
        ]} />
        <label class="field"><span>{t("키당 예치 수량 (POP)")}</span>
          {#if compounding}<input type="text" inputmode="decimal" bind:value={amount} required aria-invalid={!validAmount} />
          {:else}<input value="32" readonly />{/if}
        </label>
      </div>
      <p class="field-note">{compounding ? t("키당 32~2,048 POP를 소수점 9자리까지 지정할 수 있습니다.") : t("일반형은 키당 32 POP를 예치합니다.")} {t("입력한 수량과 출금 주소가 예치 서명에 포함됩니다.")}</p>
      <PathField label={t("키와 공개 예치 파일을 저장할 폴더")} bind:value={output} placeholder={t("저장할 폴더를 선택하세요")} />
    {:else}
      <p class="help">{t("EIP-2335 키스토어가 있는 폴더를 선택하세요. 함께 있는 공개 예치 JSON은 서명과 키스토어의 공개키가 일치하는지 검사합니다.")}</p>
      <PathField label={t("키스토어 폴더")} bind:value={keysDir} placeholder={t("keystore 파일이 있는 validator_keys 폴더")} />
      <label class="field"><span>{t("키스토어 암호")}</span><input type="password" bind:value={accountPassword} required autocomplete="off" /></label>
      {#if !walletConfigured}<p class="help">{t("가져올 지갑의 잠금 해제 파일을 먼저 설정하세요.")} <button type="button" class="text-button" onclick={openSettings}>{t("검증자 설정 열기")}</button></p>{/if}
      {#if importLocked}<p class="help">{t("검증자를 중지하고 서명기 상태를 확인하면 키를 가져올 수 있습니다.")}</p>{/if}
      <Select label={t("키 사용 이력")} showLabel bind:value={previouslySigned} disabled={busy}
        onchange={() => { importConfirmed = false; }} options={[
          { value: false, label: t("처음 사용하는 키") }, { value: true, label: t("기존 서명기에서 이전") },
        ]} />
      {#if previouslySigned}
        <PathField label={t("슬래싱 방지 이력 (EIP-3076 JSON)")} bind:value={historyFile} directory={false} placeholder={t("이전 서명기에서 내보낸 파일")} />
      {/if}
      <label class="check boot-confirm"><input type="checkbox" bind:checked={importConfirmed} required />
        <span>{previouslySigned ? t("이 키를 사용하는 이전 서명기를 중지했습니다.") : t("이 키로 블록이나 검증 투표에 서명한 적이 없습니다.")}</span>
      </label>
    {/if}
    {#if mode === 'import'}<p class="field-note">{t("가져오기를 시작하면 설정에서 볼 수 있는 Poprysm 이용약관에 동의합니다. 폴더 안의 키스토어는 같은 암호를 사용해야 합니다.")}</p>{/if}
    <div class="form-actions"><button type="submit" class="primary" disabled={!desktop || busy || (mode === 'create' ? !output.trim() || !validAmount : importLocked || !walletConfigured || !importConfirmed || !keysDir.trim() || (previouslySigned && !historyFile.trim()))}><FileKey2 size={15} /> {mode === 'create' ? t("키 생성 시작") : t("가져오기 시작")}</button></div>
  </form>
  {#if error}<p class="alert" role="alert">{error}</p>{/if}
  {#if generated && mode === 'create'}
    <p class="help">{t("공개 예치 파일")} <code class="key-path">{generated}</code></p>
    <button type="button" class="outline" onclick={importGenerated} disabled={busy}>{t("생성한 키 가져오기")} <ArrowRight size={15} /></button>
  {/if}
  {#if result}<ToastNotice message={result} />{/if}
  {#if depositEnabled}
    <div class="deposit-link"><span class="field-note">{t("기본 브라우저에서 공개 예치 JSON을 선택하고 지갑으로 거래를 확인합니다.")}</span><button type="button" class="outline" onclick={launchDeposit}><ExternalLink size={14} /> {t("예치 페이지 열기")}</button></div>
  {/if}
</section>
<dialog bind:this={dialog} class="launch-dialog" aria-labelledby="key-title" oncancel={e => { e.preventDefault(); void finish(); }}>
  <form onsubmit={advance}>
    <header><h2 id="key-title">{mode === 'create' ? t("검증자 키 생성") : t("검증자 키 가져오기")}</h2></header>
    <div class="launch-scroll">
      {#if step === 'backup'}
        <div class="panel-header">
          <h3>{t("복구 문구를 순서대로 기록하세요")}</h3>
          <button type="button" class="outline" onclick={copyWords} disabled={copyState === 'copying'}>
            {#if copyState === 'copied'}<Check size={15} />{:else}<Copy size={15} />{/if}
            <span aria-live="polite">{copyState === 'copied' ? t("복사 완료") : t("복구 문구 복사")}</span>
          </button>
        </div>
        {#if copyState === 'failed'}<p class="alert" role="alert">{t("클립보드에 복사하지 못했습니다. 다시 시도하세요.")}</p>{/if}
        <p class="help">{t("이 24개 단어로 검증자 키를 복구할 수 있습니다. 종이에 기록해 안전하게 보관하세요. 다음 화면에서 문구를 확인합니다.")}</p>
        <ol class="recovery-words">{#each words as word, i (i)}<li><small>{i + 1}</small> {word}</li>{/each}</ol>
      {:else if step === 'verify'}
        <label class="field"><span>{t("복구 문구 확인")}</span><textarea required rows="3" bind:value={entry} autocomplete="off" autocapitalize="none" spellcheck="false" placeholder={t("기록한 24개 단어를 공백으로 구분해 입력하세요")}></textarea></label>
      {:else if step === 'password' || step === 'confirmPassword'}
        <label class="field"><span>{step === 'password' ? t("새 키스토어 암호") : t("키스토어 암호 확인")}</span>
          <input type="password" required minlength="12" autocomplete="new-password" bind:value={entry} /></label>
        <p class="help">{t("키를 지갑에 가져올 때 사용할 암호를 12자 이상 입력하세요.")}</p>
      {:else if step === 'withdrawal'}
        <h3>{t("출금 주소 확인")}</h3><code class="key-path">{withdrawal}</code><p class="help">{t("체인에 등록하면 변경할 수 없습니다. 이 주소가 본인의 출금 주소인지 확인하세요.")}</p>
      {:else if step === 'clipboard'}
        <p>{t("복구 문구를 확인했습니다. 예치 도구가 시스템 클립보드를 비운 뒤 키를 생성합니다.")}</p>
      {:else if step === 'online'}
        <p>{t("인터넷 연결이 감지되었습니다. 오프라인에서 키를 생성하는 것을 권장합니다. 이 장비에서 계속할 수 있습니다.")}</p>
      {:else if step === 'enter'}
        <p>{t("입력한 값으로 키 생성을 계속합니다.")}</p>
      {:else}
        <p role="status">{mode === 'create' ? t("키 생성 도구가 처리 중입니다…") : t("키스토어와 지갑을 확인하고 가져오는 중입니다…")}</p>
      {/if}
      {#if stepError}<p class="alert" role="alert">{stepError}</p>{/if}
    </div>
    <footer><div class="form-actions">
      <button type="button" class="outline" onclick={() => { void finish(); }}>{t("취소")}</button>
      {#if step}<button class="primary" type="submit">{step === 'backup' ? t("기록 완료") : step === 'clipboard' ? t("클립보드 비우고 생성") : step === 'withdrawal' ? t("이 주소로 생성") : t("계속")}</button>{/if}
    </div></footer>
  </form>
</dialog>
