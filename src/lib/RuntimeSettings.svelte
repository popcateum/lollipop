<script lang="ts">
  import { t } from './i18n.svelte';
  import ToastNotice from './ToastNotice.svelte';
  import { Monitor, PanelTopClose, Power } from '@lucide/svelte';
  import { desktop, hideToTray, errorText, type RuntimeControls } from './api';
  let { runtime, quit }: { runtime: RuntimeControls | null; quit: () => void } = $props();
  let error = $state('');
  async function hide() {
    try { await hideToTray(); error = ''; } catch (reason) { error = errorText(reason); }
  }
</script>
<section class="panel form-panel">
  <div class="panel-header"><div class="heading-icon"><Monitor size={19} /><h2>{t("백그라운드 실행과 종료")}</h2></div></div>
  <p class="help">
    {#if runtime?.closeToTray}
      {t("창을 닫아도 노드는 계속 실행됩니다. {0}의 Lollipop 아이콘에서 앱을 다시 열거나 노드를 제어할 수 있습니다.", runtime.platform === 'macos' ? t("상단 메뉴바") : t("작업 표시줄 알림 영역"))}
    {:else if runtime?.platform === 'linux'}
      {t("지원되는 데스크톱에서는 트레이 메뉴를 사용할 수 있습니다. GNOME 등 트레이가 표시되지 않는 환경을 고려해 창 닫기는 완전 종료 확인으로 연결됩니다. 노드를 계속 실행하려면 창을 최소화하세요.")}
    {:else}
      {t("트레이를 사용할 수 없으면 창 닫기는 완전 종료 확인으로 연결됩니다. 노드를 계속 실행하려면 창을 최소화하세요.")}
    {/if}
  </p>
  <p class="help">{t("완전 종료는 현재 프로필의 검증자 → 비콘 → 실행 노드와 관리자를 정상 종료합니다. 다음 부팅의 자동 시작 설정은 유지됩니다.")}</p>
  <div class="form-actions">
    {#if runtime?.closeToTray}<button class="outline" disabled={runtime.exiting} onclick={hide}><PanelTopClose size={16} /> {t("백그라운드로 숨기기")}</button>{/if}
    <button class="outline" disabled={!desktop || runtime?.exiting} onclick={quit}><Power size={16} /> {t("모든 노드 중지 후 완전 종료")}</button>
  </div>
  {#if error}<ToastNotice message={error} kind="error" />{/if}
</section>
