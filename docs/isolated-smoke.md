# 격리된 Linux 노드·서명 시험

두 시험은 빈 데이터 디렉터리에서 릴리스 매니페스트의 실제 gpop과 Poprysm을 실행한다. 실행 컨테이너에는 루프백만 활성화한다. 기존 노드 데이터나 지갑은 마운트하지 않는다.

- `packaged.rs`는 메인넷 프로필로 실행·비콘 클라이언트를 띄운다. `gpop --mainnet dumpgenesis`에서 빌더 계약 활성화 에포크와 Amsterdam 시각을, 비콘 API의 `/eth/v1/config/fork_schedule`에서 Popsicle과 Gloas의 에포크와 버전을 확인한다. 실행 블록 번호와 비콘 API 버전을 실제로 읽고, GUI 재연결과 중복 시작 뒤에 같은 PID가 유지되는지 확인한다. RPC 포트를 먼저 점유해 시작 거부와 포트 번호를 확인하고, JWT를 일시 교체해 인증 실패 뒤 비콘이 시작되지 않는지 검사한다. JWT를 복원해 재시도한 뒤 중지 순서와 로그 보존을 검사한다. 네트워크를 격리하므로 이 시험에서 관측되는 최신 실행 블록은 제네시스다.
- `rehearse-validator.py`는 체인 ID `49991`, 제네시스 포크 `0x100004bd`로 별도 체인을 만든다. gpop 개발 모드에서 실행 블록을 미리 생성해 거래 인덱스를 초기화한다. 비콘 노드가 하나뿐이므로 이 시험에서만 `min-sync-peers`를 0으로 설정한다. 번들 예치 도구로 매번 새 BLS 키 8개와 서명된 예치 데이터를 생성한다. Prysmctl로 이 예치를 포함한 Phase0 제네시스 상태를 준비하고 두 개의 지갑에 서로 다른 4개 키를 가져온다. 노드 관리자가 체인 이력과 동기화를 확인한 뒤 첫 번째 지갑의 검증자를 시작한다. 보조 검증자가 블록을 생산할 수 있어 부팅 시간 차이가 나도 체인이 진행된다. 성공 조건은 비콘 API로 읽은 정규 블록의 검증 투표에서 **관리 지갑의 검증자 인덱스, 해당 위원회 집계 비트, 서명**을 확인하는 것이다.
- 서명 시험은 예치 데이터를 제네시스에 반영한다. 실행 체인의 시험용 계약은 예치 건수 조회에 고정값 8을 반환한다. 지갑을 통한 예치 계약 거래 제출과 메인넷 동기화는 별도의 운영 검증 절차다.

## 재현 방법

아래 명령은 Linux AMD64 또는 ARM64 Docker 엔진, Python 3, Bash, curl을 사용한다. 저장소 루트에서 실행한다. 네트워크에 연결한 준비 단계에서 도구를 받아 두고 실제 노드와 검증자는 `--network none` 컨테이너에서만 시작한다.

```bash
fixture=$(mktemp -d)
mkdir -p "$fixture/bin"
image=rust:1.97-bookworm
arch=$(docker run --rm "$image" uname -m)
case "$arch" in
  aarch64) upstream=arm64 ;;
  x86_64) upstream=amd64 ;;
  *) exit 1 ;;
esac
target="$arch-unknown-linux-gnu"
python3 scripts/prepare-sidecars.py --target "$target" --output "$fixture/staged"
for name in gpop poprysm ethstaker-deposit; do
  cp "$fixture/staged/$name-$target" "$fixture/bin/$name"
done
curl --fail --location --output "$fixture/bin/prysmctl" \
  "https://github.com/OffchainLabs/prysm/releases/download/v3.1.2/prysmctl-v3.1.2-linux-$upstream"
chmod +x "$fixture/bin/prysmctl"

docker run --rm -v "$PWD:/source:ro" -v "$fixture:/out" -w /source \
  -e CARGO_TARGET_DIR=/out/target "$image" bash -euc '
    cargo test --locked -p lollipop-node-manager --test packaged --no-run \
      --message-format=json > /out/test-binaries.jsonl
    python3 - <<"PY"
import json, shutil
with open("/out/test-binaries.jsonl") as stream:
    for line in stream:
        item = json.loads(line)
        if item.get("executable") and item["target"]["name"] == "packaged":
            shutil.copy2(item["executable"], "/out/bin/smoke")
PY
    cp /out/target/debug/lollipop-node-manager /out/bin/manager
  '

docker run --rm --network none -v "$fixture/bin:/fixture:ro" \
  -e LOLLIPOP_BUNDLED_NODES=/fixture -e LOLLIPOP_BUNDLED_MANAGER=/fixture/manager \
  "$image" /fixture/smoke --ignored --nocapture

docker run --rm --network none -v "$fixture/bin:/fixture:ro" -v "$PWD:/source:ro" \
  "$image" python3 /source/build-support/rehearse-validator.py \
  --bin-dir /fixture --manager /fixture/manager --prysmctl /fixture/prysmctl
```

제네시스 상태 생성에 쓰는 Prysmctl `v3.1.2`는 시험 전용이다. 시험 스크립트는 상류 릴리스의 CPU별 SHA-256을 검사한 뒤 실행한다. 세 제품 바이너리도 저장소의 릴리스 매니페스트와 대조한다. 임시 노드·지갑·슬래싱 데이터는 컨테이너 안에만 생성되고 종료 시 함께 정리된다. 마지막으로 출력하는 JSON에는 체인 ID, 실행 제네시스 해시, 검증자 인덱스, 서명 슬롯과 이를 포함한 블록 슬롯이 담긴다. [Prysm 테스트 도구 릴리스](https://github.com/OffchainLabs/prysm/releases/tag/v3.1.2)

## 설치한 Linux GUI 검증

Desktop CI는 Linux AMD64와 ARM64에서 빌드한 Debian 패키지를 설치한 뒤 일반 사용자 권한으로 GUI를 실행한다. Debian·Ubuntu에서 같은 시험을 실행하려면 Python 3.9 이상, WebKitGTK에 맞는 WebKitWebDriver, Xvfb, xauth, dbus-run-session이 필요하다. 저장소 루트에서 현재 CPU용 패키지를 설치하고 실행한다.

```bash
sudo apt-get install webkit2gtk-driver xvfb xauth dbus-daemon
sudo apt-get install ./target/release/bundle/deb/*.deb
LIBGL_ALWAYS_SOFTWARE=1 python3 build-support/smoke-linux-ui.py
```

시험은 임시 홈과 독립 D-Bus 세션, 가상 디스플레이에서 `/usr/bin/lollipop`을 연다. 실제 앱의 설정 조회와 노드 관리자 IPC를 호출해 실행·비콘·검증자 역할이 모두 중지 상태이고 비콘 로그가 비어 있는지 확인한다. WebDriver로 상단 메뉴의 각 화면을 클릭해 페이지 이동, 제목 표시, 가로 넘침 여부를 검사한다. 대시보드 화면을 저장하려면 마지막 명령에 `--screenshot overview.png`를 추가한다. 시험을 마치면 임시 프로필의 관리자를 종료한다.

실제 GUI 버튼으로 노드 수명 주기까지 검사하려면 위 패키지와 시험 도구를 설치한 Docker 이미지를 사용한다. 아래 예시는 그 로컬 이미지에 `lollipop-ui-test:local` 태그를 붙인 경우다.

```bash
docker run --rm --network none --user 65534:65534 -e LIBGL_ALWAYS_SOFTWARE=1 \
  -v "$PWD/build-support/smoke-linux-ui.py:/test.py:ro" \
  lollipop-ui-test:local python3 /test.py --exercise-nodes
```

`--exercise-nodes`는 Docker 안에서 활성 인터페이스가 루프백뿐인지 확인한 뒤 대시보드의 **실행·비콘 시작**을 클릭한다. gpop의 체인 ID `1213`과 블록 높이, 비콘 REST API의 버전, 운영체제가 보고한 각 프로세스의 실행 파일과 데이터 경로를 검사한다. 앱을 닫고 다시 열었을 때 두 PID가 유지되는지 확인한 뒤 **전체 중지**를 클릭한다. 두 프로세스의 종료와 역할별 로그 보존을 확인하며, 검증자는 시험 내내 중지 상태로 둔다.

## 검증자 예치 거래

공식 표준 예치 계약과 BatchDepositV2 바이트코드를 갖춘 일회용 로컬 Anvil에서 데스크톱의 서명 거래 전송, 블록 포함, 세 번째 확인, 영수증 복원, 해시 조회를 함께 시험할 수 있다. 첫 번째 인수는 Popcateum `deposit-contracts`의 `artifacts` 폴더이며 두 번째는 Anvil 실행 파일이다. 두 번째 인수를 생략하면 PATH에서 `anvil`을 실행한다.

```sh
node build-support/rehearse-deposit.mjs ../popcateum2-dev/deposit-contracts/artifacts
```

공식 메인넷에서 이미 포함된 예치 거래의 검증자 64건을 조회하려면 `cargo test -p lollipop-desktop official_historical_deposit_by_hash -- --ignored`를 실행한다.
