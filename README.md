# 🍭 Lollipop

Windows, macOS, Linux용 Popcateum 노드 관리 앱입니다. Svelte + TypeScript + Vite 화면을 Tauri 2로 패키징하고 독립 Rust 관리자가 `gpop`, `poprysm beacon`, `poprysm validator`를 실행합니다. 앱을 다시 열어 같은 노드의 동기화 상태와 로그를 볼 수 있습니다.

[최신 설치 파일 다운로드](https://github.com/popcateum/lollipop/releases/latest) · [운영 가이드](docs/operations.md)

설정 → 앱 버전에서 자동 확인을 켜거나 끌 수 있습니다. 설치를 승인하면 현재 프로필의 검증자, 비콘, 실행 노드를 순서대로 정상 종료한 뒤 업데이트합니다. macOS는 Sparkle을, Windows와 Linux는 Tauri Updater를 사용합니다.

![Lollipop 개요 화면에서 실행 노드와 비콘 노드의 동기화 상태, 검증자의 대기 상태, 최근 로그를 확인하는 모습](docs/screenshots/overview.png)

**지갑** 탭에서 기존 실행 계정과 POP 잔액을 확인하거나 복구 문구·개인키·암호화 키 파일을 가져올 수 있습니다. **검증자 → 검증자 예치**에서 공개 예치 파일을 확인하고 연결한 지갑으로 신규 예치 거래를 전송합니다. **예치 거래 확인**에서 해시나 전송 내역을 선택하면 블록 확인 수와 검증자별 예치 결과를 볼 수 있습니다. [지갑 및 검증자 사용법](docs/operations.md)

macOS 메뉴바와 Windows 알림 영역에서 앱 열기·노드 시작·중지·완전 종료를 지원합니다. 전원 버튼의 **완전 종료**는 현재 프로필의 노드와 관리자까지 정상 종료합니다. Linux에서는 지원되는 환경에 트레이를 표시하며, 창을 닫으면 완전 종료 확인창을 엽니다. [창 닫기와 종료 동작](docs/operations.md#창-닫기-트레이와-완전-종료)

## 실행

Node.js 24, Python 3, Rust와 [Tauri 빌드 도구](https://v2.tauri.app/start/prerequisites/)를 설치한 환경에서 다음 명령을 실행합니다.

```sh
npm ci
npm run tauri -- dev
```

첫 실행 시 현재 플랫폼의 고정된 노드·키 도구를 내려받고 체크섬을 확인합니다. 배포용으로 묶으려면 `npm run tauri -- build`를 사용합니다.

## 내장 클라이언트

Lollipop **1.0.1**에는 gpop **v1.17.13**과 Poprysm **v7.3.5**가 들어 있습니다. 메인넷에서는 Popsicle과 Glamsterdam 전환을 위해 슬롯 352,000(2026년 12월 24일 04:32:18 KST) 전에 두 클라이언트를 함께 업데이트하세요. [업데이트 절차와 포크 일정](docs/operations.md#내장-클라이언트-업데이트)

Windows x64, macOS x64·ARM64, Linux x64·ARM64의 공식 바이너리와 SHA-256을 [릴리스 목록](resources/releases.json)에 고정했습니다. 설치본에는 압축된 실행 파일이 포함되어, 실행 시 별도 다운로드 없이 검증·압축 해제합니다. 예치 키 도구는 EthStaker Deposit CLI v1.3.0입니다.

## 문서

- [실행과 운영](docs/operations.md) — 노드 시작·중지, 예치 키 생성 및 지갑 이전, 부팅 서비스, 설치 파일과 업데이트
- [리허설 프로필](docs/rehearsal.md) — 별도 체인 설정과 포트로 운영망과 독립된 노드 실행
- [격리 통합 시험](docs/isolated-smoke.md) — 실제 실행 파일로 노드 재연결과 폐기용 검증자 서명 재현
- [아키텍처](docs/architecture.md) — 프로세스 구성과 키 처리, 역할별 상태 조회, 배포 설계
- [단계별 구현 계획](docs/implementation-plan.md) — 단계별 작업과 출시 전 검증 기준
