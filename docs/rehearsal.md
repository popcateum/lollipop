# 리허설 네트워크 연결

설정에서 새 전용 데이터 폴더와 네트워크 운영자가 제공한 `network.json`을 선택한다. Lollipop은 매니페스트와 함께 전달된 공개 체인 파일을 검증해 선택한 폴더의 `network/`에 복사한다. 실행 전 기존 프로필의 노드는 정지되어 있어야 한다. 키스토어나 복구 문구는 네트워크 패키지에 넣지 않는다.

아래는 JSON 형식 예시다. 블록 해시·포크 버전·계약 주소·SHA-256은 운영자가 검증한 해당 리허설의 실제 값으로 채운다. EL genesis의 `config.chainId`와 CL 설정의 `GENESIS_FORK_VERSION`도 매니페스트와 일치해야 한다.

```json
{
  "name": "Popcateum local rehearsal",
  "chainId": 1213,
  "checkpointBlock": 0,
  "checkpointHash": "0x<신뢰할 실행 블록 해시 32바이트>",
  "forkVersion": "0x100004bd",
  "exitForkVersion": "0x120004bd",
  "genesisValidatorsRoot": null,
  "depositAddress": "0x<예치 계약 주소 20바이트>",
  "depositBlock": 0,
  "ports": {
    "executionRpc": 19506, "engine": 19551, "beaconRest": 43500,
    "beaconGrpc": 44000, "executionP2p": 50606, "beaconTcp": 43000,
    "beaconUdp": 42000, "beaconMetrics": 45050, "validatorMetrics": 45051
  },
  "elGenesis": { "file": "genesis.json", "sha256": "<64자리 SHA-256>" },
  "beaconConfig": { "file": "chain-config.yaml", "sha256": "<64자리 SHA-256>" },
  "beaconGenesis": null,
  "executionBootnodes": [],
  "beaconBootnodes": []
}
```

- `checkpointBlock`과 `checkpointHash`는 검증자 시작 때 로컬 실행 노드에서 교차 확인한다. `genesisValidatorsRoot`를 알고 있으면 32바이트 `0x` 값으로 지정한다. genesis가 이미 있는 네트워크는 `beaconGenesis`에 SSZ 파일의 `file`과 `sha256`을 지정할 수 있다.
- 첨부 파일은 매니페스트와 같은 폴더의 일반 파일이다. SHA-256에는 `0x`를 붙이지 않는다. 키 생성 도구가 사용하는 예치 포크는 이 프로필의 `forkVersion`이며 검증자 최소 활성화 금액은 32 POP다.
- 메인넷과 같은 실행 체인 ID로 리허설할 수 있다. 예치 키의 혼용을 막기 위해 리허설의 genesis fork version은 메인넷 값과 구분되어야 한다.
- 리허설 노드끼리 연결하려면 `executionBootnodes`에 실행 노드의 `enode://` 주소, `beaconBootnodes`에 비콘의 `enr:` 값을 지정한다. 빈 배열은 독립 실행용이다. 외부 네트워크의 피어·예치·활성화는 자동으로 생기지 않는다.

설정은 선택한 리허설 매니페스트의 해시를 프로필 외부에도 저장한다. 장치가 분리되거나 매니페스트가 교체되면 키 생성과 노드 시작이 중단된다. 원래 장치와 파일을 복원한 뒤 다시 조회한다. 체인 설정을 바꾸려면 새 리허설 폴더에 등록한다.
