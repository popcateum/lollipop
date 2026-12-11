# Lollipop 아키텍처

Lollipop은 한 대의 컴퓨터에서 Popcateum 실행 노드와 비콘 노드를 운영하는 데스크톱 앱이다. 사용자가 검증자 운영을 선택하면 검증자 클라이언트와 예치 키 도구도 이용할 수 있다. 이 문서는 앱의 구성과 운영 방식을 설명한다. 구현 단계와 검증 범위는 [단계별 구현 계획](implementation-plan.md)에 정리한다.

## 구성과 프로세스 수명

화면은 **Svelte + TypeScript**로 작성하고 **Vite**로 정적 빌드한다. **Tauri 2**는 데스크톱 창과 Rust 명령을 제공한다. **Rust + Tokio**로 작성한 독립 프로세스인 노드 관리자가 실행 파일, 프로세스 핸들, 상태 조회, 로그를 소유한다. macOS·Windows에서 창을 닫으면 GUI를 트레이로 숨기고 노드를 유지한다. Linux의 창 닫기와 모든 OS의 명시적 완전 종료는 확인 후 노드와 관리자를 순서대로 중지한다. 서명된 업데이트를 적용할 때도 검증자, 비콘, 실행 노드를 순서대로 중지한다. [Tauri 프로젝트 템플릿](https://v2.tauri.app/start/create-project/) · [외부 바이너리 번들링](https://v2.tauri.app/develop/sidecar/)

```mermaid
flowchart TD
    UI["Svelte 화면"] --> APP["Tauri 앱 · Rust"]
    APP <-->|"로컬 IPC"| MGR["Rust 노드 관리자"]
    MGR -->|실행·감독| EL["gpop"]
    MGR -->|실행·감독| BN["poprysm beacon"]
    MGR -->|선택 시 실행·감독| VC["poprysm validator"]
    VC -->|gRPC| BN
    BN -->|"Engine API · JWT"| EL
    APP -->|"키 생성 전용 세션"| KEY["EthStaker Deposit CLI"]
```

- **GUI와 관리자 사이.** Svelte는 시작·중지·상태 조회·로그 구독처럼 정해진 작업을 호출한다. 앱은 macOS·Linux에서 Unix 도메인 소켓, Windows에서 named pipe로 관리자에 연결한다. 소켓 권한이나 파이프 ACL은 해당 사용자로 제한한다. 관리자가 허용된 실행 파일과 인자 배열을 구성하므로 일반 노드 조작에 셸이나 터미널 창이 필요 없다.
- **관리자와 노드 사이.** `gpop`과 `poprysm` 두 실행 파일로 세 역할을 구동한다. 전체 시작 시 관리자는 실행 노드를 띄우고 Engine API가 준비되면 비콘을 연결한다. 두 노드는 함께 동기화할 수 있다. 검증자는 키와 수수료 수령 주소를 설정하면 노드 동기화 중에도 실행할 수 있다. 이때 관리자는 Poprysm의 로컬 시작 설정 응답을 보류한다. 실행·비콘 노드의 동기화와 프로필 일치를 확인하면 응답을 완료하고, 같은 검증자 프로세스가 지갑을 열어 비콘에 직접 연결한다. 전체 중지는 검증자 → 비콘 → 실행 노드 순으로 정상 종료를 요청하고 각 프로세스의 종료를 기다린다. [Poprysm 실행 및 키 가져오기](https://github.com/popcateum/poprysm/tree/v7.3.3#run-on-popcateum-mainnet)
- **중복 실행과 복구.** 같은 프로필의 관리자와 같은 데이터 디렉터리를 쓰는 역할은 각각 한 번만 실행한다. GUI 재연결은 상태 조회로 시작한다. 관리자 장애 후에는 남은 자식의 소유권과 데이터 잠금을 확인한다. 이전 서명기가 종료되었는지 불명확한 경우 검증자 재시작을 보류하고 원인을 표시한다.
- **부팅과 재연결.** 첫 설치본은 로그인 세션에서 GUI 종료와 독립적으로 노드 관리자를 실행한다. Tauri 번들은 실행 파일을 전달하는 용도이며, 장기 실행 노드의 소유권은 처음부터 관리자에 둔다. 상시 운영 모드에서는 같은 관리자를 Windows Service, macOS `launchd`의 LaunchDaemon, Linux `systemd` 서비스로 등록한다. 모드 전환 시 기존 관리자를 먼저 중지해 프로필당 한 관리자만 유지한다.

완전 종료는 `lifecycle` 모듈에서 확인·진행·실패 복구를 처리한다. 모든 관리자 클라이언트가 공유하는 요청 게이트를 닫아 진행 중인 IPC를 배출하고, 관리자 종료 뒤 프로필 잠금을 확보해 앱이 사라질 때까지 유지한다. 종료 실패 시 게이트를 다시 열어 상태 및 로그 조회를 재개한다.

macOS의 현재 Tao 버전에는 `applicationShouldTerminate:`가 없어 기본 메뉴·Dock 종료가 `ExitRequested`를 건너뛴다. `macos_exit` 모듈은 누락된 delegate 메서드만 추가하고 `NSTerminateLater`로 종료를 보류한다. 확인 취소·실패 시 AppKit에 취소를 알리고, 노드 및 관리자 종료가 확인되면 종료를 승인한다. Tauri/Tao를 업그레이드할 때 [상류 이슈](https://github.com/tauri-apps/tauri/issues/12978)를 확인하고 보완 코드 제거 여부를 검토한다. 이미 메서드가 존재하면 덮어쓰지 않고 호환성 오류를 낸다.

## 상태와 로그

관리자는 프로세스 생존 여부와 체인의 진행 상태를 별도로 수집한다. 아래 포트는 Popcateum 메인넷의 로컬 기본값이며, 프로필에서 변경하면 조회와 클라이언트 설정에 같은 값을 적용한다. [gpop RPC 문서](https://github.com/popcateum/go-popcateum#programmatically-interfacing-gpop-nodes) · [Poprysm 기본값](https://github.com/popcateum/poprysm/tree/v7.3.3#defaults)

| 화면 | 조회 경로 | 사용자에게 보여줄 정보 |
| --- | --- | --- |
| 실행 노드 | 로컬 JSON-RPC `9506`. `eth_chainId`, `eth_syncing`, `eth_getBlockByNumber`, `net_peerCount` | 체인, 동기화 진행, 최신 블록 높이와 시각, 피어 수 |
| 비콘 노드 | REST `33500`. `/eth/v1/node/syncing`, `/eth/v1/node/peer_count`, `/eth/v1/beacon/states/head/finality_checkpoints` | 헤드 슬롯, 동기화 거리, 피어 수, 마지막 확정 에폭 |
| 클라이언트 연결 | 비콘 → 실행 노드의 JWT 인증 Engine API `9551`, 검증자 → 비콘의 gRPC `34000` | 어느 연결에서 대기 중인지, 마지막 연결 오류 |
| 검증자 | 비콘 REST의 공개키별 검증자 상태, 검증자 메트릭 `35051`와 운영 로그 | 키별 등록·활성화 상태, 최근 검증 참여 결과, 설정된 수수료 수령 주소 |

API 조회가 실패하면 마지막 성공 시각과 오류를 표시한다. 예를 들어 비콘 프로세스가 살아 있는 상태에서 JWT 인증이 실패하면 실행 노드와의 연결 문제로 표시한다. 노드 로그는 역할별로 표준 출력과 오류를 수집해 크기·개수 제한을 두고 회전한다. GUI는 역할별 최근 로그를 읽고, 내용이 바뀌면 최신 200줄을 Tauri `Channel`로 묶어서 받는다. 화면의 일시정지는 디스크 기록에 영향을 주지 않는다. [Poprysm REST 경로](https://github.com/popcateum/poprysm/tree/v7.3.3/beacon-chain/rpc/eth) · [Tauri 채널](https://v2.tauri.app/develop/calling-frontend/#channels)

## 예치 키와 검증자

1. **새 키 생성.** 노드를 띄우지 않은 오프라인 장비에서도 키 생성 화면을 열 수 있게 한다. Rust가 번들된 EthStaker Deposit CLI의 `new-mnemonic`을 실행하고, Popcateum 프로필의 JSON 내용을 `--devnet_chain_setting`에 단일 인자로 전달한다. 사용자는 출금 주소와 검증자 수를 확인한다. 번들 버전의 프롬프트를 전용 PTY에서 읽어 암호 입력, 출금 주소 확인, 복구 단어 표시와 재입력 단계로 변환한다. GUI는 각 단계에 필요한 입력만 받으며, 화면을 닫으면 세션을 종료한다. 세션 입출력은 운영 로그·진단 파일·분석 이벤트에 기록하지 않고 비밀값은 명령행 인자로 넘기지 않는다. [EthStaker 키 생성 코드](https://github.com/ethstaker/ethstaker-deposit-cli/blob/v1.3.0/ethstaker_deposit/cli/new_mnemonic.py) · [네트워크 인자 정의](https://github.com/ethstaker/ethstaker-deposit-cli/blob/v1.3.0/ethstaker_deposit/cli/generate_keys.py)
2. **예치와 키 가져오기.** 지갑 탭은 실행 프로필의 V3 키스토어와 연결 계정을 사용한다. WebView는 ethers로 계정 파생과 암호화, 사용자 확인 후 로컬 거래 서명을 수행한다. Rust는 공개 `deposit_data-*.json`의 BLS 서명과 SSZ 루트를 검사하고 공식 RPC에서 메인넷 이력, 예치 계약 코드, 기존 예치, 계정 순번과 수수료를 확인한다. 검토한 거래와 서명된 원문을 대조하고 프로필에 거래 해시와 재전송용 서명을 먼저 저장한 뒤 방송한다. 공식 예치 이벤트와 3개 블록 확인으로 완료 상태를 표시한다. 기존 외부 예치 페이지도 배포 설정을 통해 열 수 있다. Rust 키 도구가 공개 예치 JSON의 BLS 서명, SSZ 루트, 금액, 출금 자격증명과 공개키를 검사한다. 같은 검증기를 GUI 입력과 지갑 가져오기에 적용한다. 암호화된 EIP-2335 키스토어는 서명 장비에서 `poprysm validator accounts import`로 가져온다. 가져오기에는 현재 프로필의 지갑 암호 파일과 비공개 임시 폴더의 키스토어 암호 파일을 전달한다. 가져온 키와 이전 이력 검사가 끝나면 지갑을 반영하고 임시 폴더를 제거한다. 거래 해시와 공개키로 로컬 실행 노드에서 영수증, 예치 계약 이벤트, 확인 블록 수를 조회한다. 비콘의 등록·활성화 상태는 공개키로, 검증자 프로세스의 최근 투표 슬롯은 메트릭으로 조회한다.
3. **네트워크 확인.** 메인넷 프로필에는 체인 ID `1213`, genesis fork version `0x909ca700`, 최소 활성화 금액 `32 POP`와 신뢰할 Popstar 체크포인트를 담는다. 네트워크에 연결한 뒤 실행 체인 이력과 비콘 설정을 프로필에 대조하고, 확정된 비콘 genesis validators root가 있으면 함께 확인한다. 리허설에서도 같은 체인 ID를 사용할 수 있으므로 서명 전에 체인 이력을 확인해야 한다. [gpop 메인넷 전환 명세](https://github.com/popcateum/go-popcateum/releases/tag/v1.11.6-popcateum-transition) · [Poprysm 네트워크 설정](https://github.com/popcateum/poprysm/blob/v7.3.3/config/params/popcateum.yaml)
4. **기존 검증자 이전.** 사용자가 이전 장비의 서명기를 중지한 뒤, 기존 지갑과 슬래싱 방지 이력을 새 장비로 이관하고 체인과 공개키를 확인한 후 서명을 시작한다. 같은 키를 두 장비에서 사용하면 상충하는 서명으로 불이익을 받을 수 있다. 로컬 잠금으로 확인할 수 있는 범위는 해당 컴퓨터뿐이다. [Poprysm 검증자 이전 안내](https://github.com/popcateum/poprysm/tree/v7.3.3#run-on-popcateum-mainnet)

## 데이터와 배포

프로필마다 네트워크, 데이터 경로, 포트, 실행할 역할을 저장한다. 체인 데이터, 비콘 DB, 검증자 지갑, 슬래싱 방지 DB, JWT, 로그는 설치 디렉터리 밖에 둔다. JWT 파일은 노드를 실행하는 OS 계정으로 접근을 제한하고 WebView에 전달하지 않는다. 실행 RPC와 비콘 REST의 수신 IP는 루프백을 기본값으로 사용하며 실행 옵션에서 변경할 수 있다. Engine API, gRPC와 메트릭은 루프백에 바인딩하고 외부 피어 연결에는 P2P 포트를 사용한다. 설치본을 교체해도 프로필과 서명 이력을 이어 쓸 수 있어야 한다.

배포 대상은 **Windows x64, macOS x64·ARM64, Linux x64·ARM64**다. 2026-12-09에 확인한 현재 내장 버전은 gpop `v1.17.12`, Poprysm `v7.3.3`, EthStaker Deposit CLI `v1.3.0`이다. 세 릴리스에 다섯 조합의 바이너리가 모두 있다. 각 설치본에는 해당 OS·CPU용 바이너리와 네트워크 설정을 동봉한다. 버전·해시·출처를 고정하고 조합별 설치 시험을 통과한 대상을 지원 표에 올린다. [gpop 릴리스](https://github.com/popcateum/go-popcateum/releases/tag/v1.17.12) · [Poprysm 릴리스](https://github.com/popcateum/poprysm/releases/tag/v7.3.3) · [EthStaker 릴리스](https://github.com/ethstaker/ethstaker-deposit-cli/releases/tag/v1.3.0)

운영자는 노드를 중단할 업데이트 시점을 선택한다. 특히 `poprysm` 한 파일을 비콘과 검증자가 함께 사용하므로 두 역할을 정상 종료한 뒤 교체한다. 새 버전이 기존 DB를 열 수 있는지 확인하고, 재시작 후 연결·동기화·검증 참여를 확인한다. 서명 이력을 과거 시점으로 되돌리는 자동 복구는 금지한다.

## 참고한 GUI 프로젝트

| 프로젝트 | Lollipop에 적용할 점 |
| --- | --- |
| Ethereum · NiceNode | 로컬 노드의 설치 및 시작 절차를 짧게 만드는 데스크톱 UX. 원본 저장소는 2026년 1월에 보관 처리됐다. [NiceNode 저장소](https://github.com/NiceNode/nice-node) |
| Ethereum · Stereum | 데스크톱 런처와 서버에서 계속 돌아가는 노드 서비스의 수명을 분리한다. Stereum은 SSH와 Docker를 사용한다. [Stereum 아키텍처](https://stereum-dev.github.io/ethereum-node-web-docs/docs/technical/technical-overview/) |
| Ethereum · Wagyu Key Gen | 같은 EthStaker Deposit CLI를 GUI로 제공한다. 오프라인 키 생성과 백업 확인 흐름의 참고 사례다. [Wagyu Key Gen 저장소](https://github.com/stake-house/wagyu-key-gen) |
| Solana · Firedancer | 실행 중인 검증자의 브라우저 모니터링 화면과 메트릭을 제공한다. 검증 참여 상태판을 설계할 때 참고한다. [Firedancer 모니터링](https://docs.firedancer.io/guide/monitoring.html) |
| Optimism L2 · Dappnode Rollups | 롤업 노드가 의존하는 Ethereum L1 연결을 화면에서 설정한다. 실행·비콘 연결 문제를 어느 화면에 드러낼지 참고한다. [Dappnode Optimism 설정](https://docs.dappnode.io/docs/user/rollups/optimism/) |
