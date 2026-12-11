<script lang="ts">
  import { t } from './i18n.svelte';
  import ToastNotice from './ToastNotice.svelte';
  import { FolderInput } from '@lucide/svelte';
  import PathField from './PathField.svelte';
  import { configureRehearsal, desktop, errorText, type Settings } from './api';
  let { running, onsave }: { running: boolean; onsave: (value: Settings) => void } = $props();
  let dir = $state(''), manifest = $state(''), busy = $state(false), error = $state(''), success = $state(false);
  async function submit(event: SubmitEvent) {
    event.preventDefault();
    if (!desktop || running || busy || !dir.trim() || !manifest.trim()) return;
    busy = true; success = false; error = '';
    try {
      const settings = await configureRehearsal(dir.trim(), manifest.trim());
      onsave(settings);
      success = true; dir = manifest = '';
    }
    catch (reason) { error = errorText(reason); }
    finally { busy = false; }
  }
</script>

<details class="panel form-panel boot-panel">
  <summary><FolderInput size={17} /> {t("리허설 네트워크 설정")}</summary>
  <p class="help">{t("운영자가 준비한 네트워크 매니페스트와 전용 데이터 폴더로 리허설 프로필을 만듭니다. 네트워크의 제네시스와 독립된 포크 버전을 확인하세요.")}</p>
  {#if running}<p class="notice">{t("프로필을 전환하려면 실행 중인 모든 노드를 먼저 중지하세요.")}</p>{/if}
  <form onsubmit={submit}>
    <PathField label={t("리허설 데이터 폴더")} bind:value={dir} disabled={busy} placeholder={t("새 프로필 전용 빈 폴더")} />
    <PathField label={t("네트워크 매니페스트 JSON")} bind:value={manifest} directory={false} disabled={busy} placeholder={t("운영자가 제공한 매니페스트 파일")} />
    <div class="form-actions"><button class="primary" type="submit" disabled={busy || running || !desktop || !dir.trim() || !manifest.trim()}>{t("리허설 프로필로 전환")}</button></div>
    {#if success}<ToastNotice message={t("리허설 프로필을 적용했습니다.")} />{/if}
    {#if error}<ToastNotice message={error} kind="error" />{/if}
  </form>
</details>
