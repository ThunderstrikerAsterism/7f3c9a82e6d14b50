# 별무리 (Asterism) Windows 배포





## 기본 Update CMD CI stderr 처리 수정 (2026-12-05)

- 기준 4fb7260 push CI 6/7 성공. portable acceptance 47397487707 / job 145270946595에서 Full ZIP 생성·압축 해제 OCR 무결성·한글 BMP 추론·ZIP 게시 성공(SHA256 79ce6511042245d4821f4ac3cc7355220fc7adf3929c6378de5150d19f2b7f23). 기본 Update CMD 출력 수집 중 Windows PowerShell의 `NativeCommandError`가 Cargo의 정상 `Finished release profile` stderr를 중단 오류로 처리. Update 종료 코드/후속 검증 결과는 회수되지 않음.
- 해당 workflow 실행 단계만 기존 다른 검증과 동일한 pwsh로 전환하고 PSNativeCommandUseErrorActionPreference를 false로 명시한다. CMD의 종료 코드 즉시 검사, 승인 로그·Update 선택·ZIP 크기/보존 해시 및 후속 검사 전부 유지. Rust 엔진·승인 목록 변경 없음. 신규 CI 및 사용자 PC 결과는 OPEN.

## v0.8.1 기존 OCR Update 기준 재사용 (2026-12-05)

- 사용자 첨부 v0.8.1 Full ZIP SHA256 5036ba19372d1f5c5e34685c338977abd287bae0d8a1ca5e6f49ba2b3b6f51f5와 검증된 v0.8.2 Full ZIP(artifact 15787325036, SHA256 27d4d902d3978b49a0bb9f3717faa2963748a0775a837bcaaf946537d074c3a7)을 읽기 전용 전수 대조. 현재 독립 승인 목록 digest 03dfee1c… 일치 확인. 경로 구분자 정규화 후 14682개 중 동일 14639, 추가/누락 0, 차이 43(래퍼 EXE 24: 동일 스텁/내부 코드, 임시 interpreter 경로와 시각 차이; RECORD 18: 대응 래퍼의 해시·크기; bundle-info 1). Python/라이브러리/모델과 호환 지문 동일. RECORD의 설치 시 상대 경로가 배포 tree와 다르므로 대응 bin 파일 이름과 해시·크기를 대조했으며 CLI wrapper 이식성을 승인하지 않는다.
- 사용자 재사용 요청 범위에서 이번 전수 비교의 정확한 목록 digest 009c01eb17c6c1bfe1918c149f9994b9866c4d066c8e4462ef8519c035e3b5d4를 기존 review record의 Update 참조 전용 기록으로 보존. 기준 독립 승인 digest와 호환 지문에 결합하며 Full 생성/임의 변형을 승인하지 않는다. 기존 ZIP 구분자만 읽기 전용 기준 ZIP 검사에서 정규화하며 경로 검증·정규화 충돌 거부 유지, 새 ZIP/추출 정책 불변. 기본 기준 ZIP은 전체 해시를 한 번 계산해 승인된 목록 또는 고정 digest와 일치할 때만 채택하고 metadata/정확한 source CI를 유지한다. 명시적 승인 경로 및 Full 검증 유지. 사용자 PC 파일/환경 변경 없음.
- PATCH/STATIC: 기존 baseline/metadata fixture에 구형 경로, 충돌 및 traversal 거부, 고정 digest 일치/변조 거부 추가. 신규 CI 및 Windows 패키징 검증은 OPEN.

## 사용자 PC OCR 승인 불일치 후속 수정 (2026-12-05)

- 기준 main ec0b615. 기본 CMD는 호환 지문만으로 가장 최근 Full ZIP 하나를 선결정하던 경로에서, 동일 호환 기준의 Full 후보들을 수정일 역순으로 독립 승인/metadata/전체 해시까지 검사하고 처음 검증된 참조만 선택하도록 수정한다. 명시적 BaselineZip은 실패 시 다른 ZIP으로 전환하지 않는다. 검증된 후보가 없으면 기존 ZIP을 보존하고 중단한다. 선택 경로 및 불일치 digest를 로그에 출력한다.
- 기존 독립 승인 digest, Full 검증, Update 기준 ZIP 전체 검증, 정확한 커밋 CI, 데이터/ZIP 보존 계약은 유지한다. Update 기준 ZIP은 결과에 복사하지 않으므로 후보 선택 시 전체 검사 후 같은 검사를 다시 호출하지 않는다. 최초 승인 목록 복원 후 별도 검증은 유지한다. 자동 다운로드/재승인/환경 변경 없음.
- 기존 승인 Full ZIP artifact 15787325036 (run 47225864129)은 조회 시 expired=false, 만료 2026-12-10T23:48:58Z. 사용자의 로컬 ZIP 및 개별 파일 차이는 미확인. 승인된 Full ZIP이 없으면 수동으로 확보하여 release 폴더에 두어야 한다.
- PATCH: 자동 선택/명시 선택/모든 후보 실패 및 기존 ZIP 보존 회귀 fixture 추가. STATIC/UNIT/CI/Windows 사용자 PC 검증은 신규 커밋 확인 후 별도 기록한다. 완료 판정 OPEN.

## 215차 사용자 PC 기본 CMD 승인 정보 복구

- 사용자 PC에서 Rust compile 통과 후 `Incomplete independent approval configuration; do not mix scopes` 발생. CI가 환경변수 완전한 쌍을 미리 공급하여 인수 없는 로컬 실행을 검증하지 못한 누락으로 이전 종료 상태를 기본 CMD 범위에서 재개한다.
- 독립 승인된 기존 review record의 registeredRuntime과 manifestSha256 일치를 확인한 뒤, 로컬에서 선택된 OCR 기준 ZIP/트리의 원본 경로 및 SHA256 목록을 정렬·기존과 동일한 JSON 형식으로 재구성한다. **고정된 독립 검토 해시와 정확히 일치할 때만** release/ocr-approval-<digest>.json을 생성·재사용한다. 현재 승인 원본 manifest 14682개/2720850 bytes의 canonical serialization 일치 확인. 로컬에서 계산한 digest를 승인값으로 사용하지 않는다. 모든 기존 무결성/CI/감사/추론 기준 유지. 완전한 명시적 인수 및 환경변수 쌍은 유지하고, 불완전한 환경변수 쌍은 혼합하지 않고 고정 승인 경로로 전환한다. Windows 사용자 설정을 수정하지 않는다.
- 호환되고 승인된 기존 Full ZIP이 있으면 인수 없는 CMD로 Update 자동 선택. 과거 미승인/다른 승인 OCR은 여전히 거부하며 ZIP을 보존한다. 처음부터 승인된 런타임이나 Full ZIP이 없거나 기존 ZIP의 내용이 승인 기록과 다르면 승인 Full ZIP을 1회 확보해야 한다. 이전 검증 artifact 15787325036 (run 47225864129)의 Full ZIP SHA256 27d4d902d3978b49a0bb9f3717faa2963748a0775a837bcaaf946537d074c3a7. 아티팩트는 보존기간 및 GitHub 접근 조건이 있으므로 자동 네트워크 다운로드 또는 배포는 추가하지 않는다. 사용자 자료/임의 OCR을 승인하지 않는다.
- 신규 Windows acceptance는 Full 생성 후 승인 환경변수 제거 및 인수 없는 CMD 호출을 직접 검증하고, Update 자동 선택/독립 승인 기록 재구성/기존 전체 설치 검증을 요구한다. 신규 commit의 CI와 사용자 PC 재검증 전 OPEN.

## 215차 패키징 단일 엔진 전환 및 최종 재검증

- 비교 기준 source `3fbfa5855be0a498e6f059c100abee35d8538b94`, run 47218536883: 양 엔진 Full/Update 생성, 네트워크 차단 OCR 및 격리 DB EXE/CMD 시작 검사 성공. legacy job 144660513943은 자체 Full ZIP 명시 선택을 거부(일반 Update는 외부 승인 runtime으로 대체), maintenance 실패; ZIP 내부 원본이 업로드되지 않아 구형 결함의 세부 원인은 미확정. Rust job 144660514066은 303개 이미지 원본 일치 및 일반 ZIP 불변, 잘못된 approval SHA256 거부 및 모든 기존 ZIP 보존 로그를 모두 출력. CI FAIL은 의도된 비정상 종료 코드 1이 검사의 마지막 종료 코드로 남은 오류. 두 job 모두 결론 failure로 비교 artifact 없음. 두 엔진 전체 CI PASS라고 기록하지 않는다.
- Full/Update wall-time 관측: legacy 776.2003903/349.0544959초, Rust 433.2798686/251.568418초. 별도 hosted runner, cache/build 상태, legacy Update의 승인 runtime 대체 경로 차이로 통제된 동일 경로 benchmark 아님. 양 엔진 보통 패키지의 구성/설치/추론 검증 성공 및 Rust의 추가 기능/보존 근거를 사용해 목적 달성에 불필요한 구형 엔진 유지·재구현 대신 단일 경로로 전환한다. 기존 결함을 복제하거나 구형 경로 실패를 합격으로 변경하지 않는다. 전체 동등성 판정은 구형 baseline 결함 때문에 제한됨.
- D01~D05 PS 5개 및 운영 Full의 중복 Python metadata 비교 제거. native approved metadata 검사, 8개 tree/ZIP 회귀 fixture, 독립 lock 검증/모델 출처·해시 검사, hash-locked pip-audit, 원본/사본/추출 OCR 무결성 및 추론, 독립 PS trust/identity fixture 유지. 구형 엔진 원본/비교 CI는 위 Git SHA에 보존. 이후 과거 버전 재현은 별도 checkout에서만. 비교 workflow는 현행 Rust 단일 acceptance로 전환하고 기존 승인 artifact를 검증해 재사용. approval.json SHA256/정확한 커밋 security CI 조건 불변. maintenance/잘못된 승인값 거부 검사 일반 acceptance에서도 항상 실행. 의도된 실패의 코드와 로그, 보존 해시를 확인한 뒤 exit 0 명시.
- 최종 검증 **PASS / CLOSED (PK01~PK11, R04~R07)**. 기준 구현 SHA `758b60451d857f4e95eca7c2db856a26f29743e0`, 2026-12-04 KST. 전체 push CI 6/6 성공: Windows compile 47225864162, native dependency audit 47225864270, history secret audit 47225864145, UI terminology 47225864160, unused code 47225864068, portable acceptance 47225864129. 승인 재등록은 의도적으로 생략(기존 run 47218536883, artifact 15779369198 검증 재사용). exact security job 144679944952 및 acceptance job 144683044488 성공.
- 최종 Windows: Full/명시적 Full 기준 Update/네트워크 차단 OCR/격리 DB EXE·CMD 시작/maintenance 이미지 303개 원본 대조/일반 ZIP 불변/잘못된 승인값 거부 시 전체 ZIP 불변/검증 배포 artifact 및 timing 업로드 모두 PASS. Full 431.7064193초, Update 212.8062204초. 비교 수치는 상이한 runner와 경로 조건의 관측치로만 기록.
- Full SHA256 `27d4d902d3978b49a0bb9f3717faa2963748a0775a837bcaaf946537d074c3a7`, Update `2e696d5643af2767322affae96b6109e65a18308adffcffa84dd685830c99ec8`, maintenance `77945b186a6d761e210194ee26d8b84a1b2d506f0d3931d951dee9540d1125ad`. 검증 배포 artifact 15787325036 (269556415 bytes, SHA256 `5bf592ec84eb5d799ae579dbe699925fff8b58e304e3e4d7933411d8e674c474`), timing artifact 15786396913. 보존 기간 7일. 자동 배포/설치 또는 운영 DB 접근 없음. maintenance ZIP 내부 이미지 구성 검증과 운영 DB 이관은 별개. CLI wrapper 임시 경로 이식성 및 legacy ZIP 결함의 세부 원인은 미검증/미확정으로 보존하며 현재 OCR 호출과 Rust 패키징 완료를 차단하지 않는다. 이 종료 기록은 검증된 구현 SHA를 명시하는 문서 변경이며 새 구현 검증의 대체가 아니다.

## 215차 source-only 런타임 독립 검토 및 양 엔진 비교 실행

- export run 47216830081 분할 3개를 독립 다운로드해 원본 ZIP SHA256 2899f4dd8eca1ca36ab0d10e5dd48916ae6564d37e256af5319d602ff6a5d5d4, manifest 03dfee1ce8cd77137f51d113df6f66926bc8e9436f2681f9a5172c6188117ce5 및 전체 14682개 파일의 해시/정확한 경로/누락/중복 검사 완료. 기존 후보도 재결합·해시 확인, 9758개 pyc만 삭제, 추가 0개, 14595개 동일, 63개 RECORD는 pyc 행 제거 및 wrapper hash 갱신, 24개 wrapper는 이전 검토와 stub/스크립트 동일·임시 Python 경로만 달라짐. 입력 artifact와 고정 lock·pip·CPython·wheel·모델 전수 대조: 원본 일치 14466개, 생성 RECORD/INSTALLER/REQUESTED/wrapper 213개, 설정 3개. RECORD 파일별 hash/size 대조 완료. CLI wrapper 임시 경로는 별도 이식성 한계이며 OCR recognize.py 구동 결과는 acceptance 전 미확정.
- 사용자 일괄 진행 지시에 따라 이 특정 후보에만 독립 검토 요청 `security/ocr/reviewed-runtime-request.json`을 등록. 기존 register/portable acceptance를 재사용 호출하고 register 성공과 해당 비교 commit의 security CI 성공을 모두 기다린 후 compare를 실행한다. 기존 수동 입력과 assembly push 경로 보존. 후보 생성자가 approval SHA를 만들어 실행하는 구조 아님. 승인된 런타임 등록/양 엔진 Full/Update/maintenance/오류 보존/성능 비교는 신규 CI 결과 확인 전 미완료. 배포 및 legacy 삭제는 자동 수행하지 않는다.

## 215차 source-only 런타임 조립 결과 및 독립 검토 전달

- source `c49f060` / run 47216031137: 기존 독립 검토 입력에서 no-compile 런타임 조립 및 site-packages standalone pyc 거부 검사, 미승인 후보 업로드 성공. artifact 15779512439 / 757470721 bytes / SHA256 2899f4dd8eca1ca36ab0d10e5dd48916ae6564d37e256af5319d602ff6a5d5d4. 기존 921184796-byte 후보보다 163714075 bytes 작다. 이는 무압축 artifact ZIP 크기 차이이며 Full 배포 압축 크기/속도/실행 효과는 아직 미검증.
- 기존 byte-preserving review export의 조각 수를 ceil(size/256MiB)로 변경(최대 4개), 없는 조각은 업로드 생략. 새 미승인 runtime의 기존 원본 ZIP을 3개로 나누며 이전 후보/검토 결과/바이트코드 불일치 증거를 보존한다. 새 후보의 독립 검토 전 승인 금지. R04~R07 OPEN.

## 215차 불필요한 설치 바이트코드 생성 제거

- run 47214384363: 정확한 Windows CPython 3.11.9 비교 실행 성공, 전체 9758개 중 9683 byte-identical / 75 byte-different. 원인은 아직 확정되지 않았고 변조로 단정하지 않는다. 이전 runtime 15773448568은 미승인 보존.
- Python `-B`는 자동 import cache 기록만 차단하고 pip의 명시적 compileall을 막지 않는다. offline Rust 및 legacy PS 조립에 `--no-compile` 추가, site-packages의 standalone .pyc 거부, 새 Rust 후보 디렉터리 suffix source-only 사용. 원본 wheel/CPython ZIP 내부를 변경하지 않고, 실행 소스·의존성·공식 모델·기존 OCR fingerprint 유지. 기존 0.8.1 fresh 경로는 변경하지 않는다. `-B`를 사용하는 OCR 검사에서 별도 cache는 필요하지 않다. cold-start 및 크기 효과는 새 acceptance 전 미확정.
- 기존 독립 검토된 입력 run/manifest/artifact 동일값으로 오프라인 조립만 재실행한다. request assemblyPolicy를 고정하고 이전 미승인 runtime과 구별한다. 새로운 후보의 독립 검토 및 배포 acceptance 전 승인하지 않는다. 기존 bytecode 검사 결과/파일은 증거로 유지한다.

## 215차 바이트코드 검사 환경 복구

- run 47210367993은 Ubuntu 26.04의 setup-python 3.11.9 미지원으로 compiler 설치 단계에서 실패. 후보 바이트코드 비교 미실행. 나머지 보안 CI 3건 통과.
- Windows runner에서 기존 공식 CPython 3.11.9 x64 embed ZIP의 독립 고정 SHA256을 검증한 별도 compiler를 사용한다. 후보 runtime이나 wheel을 import/실행하지 않으며 동일 원본 ZIP, manifest, cache 수 및 byte-for-byte 판정 기준을 유지한다. 검사 workflow/스크립트 변경도 push 검사 대상에 포함. 비교 성공과 runtime 승인 전까지 OPEN.

## 215차 조립 결과 독립 전수 검사

- 원본 921184796 bytes ZIP을 분할 자료 4개에서 재결합해 원본 SHA256 일치, 후보 manifest 816e44b64157e8e40be8e15ab1537d7d7d0174218f768a56098c727733924526 및 runtime 24440개 파일 개별 SHA256, 안전 경로·중복 검사 완료. 승인 입력 72개 재해시, CPython/wheel의 원본 14448개 설치 파일 모두 일치, 누락/충돌/변경 0, 모델 6개 일치.
- 설치 생성물: pip 26.3 고정 wheel의 distlib x64 stub 및 PipScriptMaker template와 entry point 24개 일치; INSTALLER/REQUESTED 126개 내용 일치; 최상위 63개 RECORD 경로/hash/size, 내부 vendor RECORD 12개 원본 hash 일치; _pth와 bundle 정보 확인. 생성 wrapper의 shebang은 임시 조립 절대 경로로 현재 OCR의 recognize.py 실행과 구별하며 CLI 래퍼 이식성은 보장하지 않는다.
- 남은 9758개 pyc의 magic/header/source size/원본 compiler filename을 전수 대조 완료. 현 검토 환경 Python 3.13이므로 정확한 3.11.9의 bytecode 재컴파일 대조를 기존 immutable runtime artifact에 한정해 실행한다. 검토 소스는 이미 확인한 wheel 원본과 동일한 ZIP/manifest에 결합. 후보 코드 실행 및 marshal.loads 없이 compile과 timestamp pyc 직렬화 비교만 수행. 불일치는 승인 보류이며 직렬화 차이 자체를 악성으로 단정하지 않는다.
- 조립/분할/후보 수집 반복 없음. bytecode 비교와 별도 완성 runtime 승인 이후 Full/Update 비교, 유지보수 및 성능 확인, legacy 폐기. 현재 R04~R07 OPEN.

## 215차 완성 런타임 독립 검토 자료 확보

- 조립 run 47203251055 / source `cfcdb33` 성공, 미승인 runtime artifact 15773448568 (921184796 bytes). GitHub 연결 도구의 다운로드 최대 536870912 bytes 제한으로 원본 ZIP 독립 다운로드가 차단됨.
- `ocr-runtime-review-export.yml`은 해당 원본 run·commit·artifact ID·크기·GitHub 기록 SHA256을 검증하고 ZIP 원본을 변경 없이 최대 256 MiB 조각 4개로 분할한다. 각 조각과 전체 ZIP 해시, 후보 manifest를 별도 검토용 자료로 제공한다. 다운로드 경로만 추가하며 후보 코드 실행·조립·승인·배포는 수행하지 않는다.
- 독립 검토자는 네 조각을 순서대로 연결해 원본 ZIP 해시를 재확인하고, 전체 파일/승인 입력 출처 및 설치 메타데이터를 확인한 다음 별도 runtime 승인 여부를 판정한다. 원본과 분할본은 모두 미승인. 이후 R04/R07 비교 실행과 R05/R06 폐기는 검증 증거 확보 후 진행한다.

## 215차 잔여 배포 검증 범위 보완

기존 compare matrix의 Full/Update 설치 및 OCR 검증 뒤 두 엔진 각각의 명시적 maintenance update, 원본 이미지/manifest/추출 파일 정합성, 일반 ZIP 불변, 틀린 승인 SHA256 거부 시 기존 ZIP 전체 해시 보존을 검사한다. Full/Update 시간 측정 뒤 실시하므로 기존 시간 측정을 섞지 않는다. 잘못된 승인 거부는 preflight 실패 경로의 보존 증거이며 모든 파일시스템 장애를 재현하는 검사는 아니다. Rust atomic replacement 단위 검사는 기존 유지. maintenance DB 이관의 운영 환경 검증과 비교 CI 실행은 여전히 별도다. 승인된 런타임 없는 상태에서 구형 엔진을 삭제하지 않는다.

## 215차 검토된 입력 조립 실행 및 잔여 종료 조건

- 입력 감사: source `a6b803c`, run 47200837411, artifact 15773321305를 독립 다운로드해 ZIP SHA256, 후보 72개 전체 파일 SHA256, wheel 63개 top-level METADATA 이름/버전과 고정 hash, LF 정규화한 committed lock Git blob, CPython/pip pin, 고정 모델 6종 hash 및 config Git blob, 경로/중복을 확인했다. Setuptools 내부 vendor METADATA는 독립 설치 wheel이 아니므로 top-level dist-info와 구별한다. upstream 모델 리비전 증거는 source CI 로그의 독립 비교 결과에 근거한다. 실행하지 않았다.
- 사용자 일괄 진행 요청에 따라 이 입력에 한정한 `security/ocr/reviewed-input-request.json`을 등록한다. 기존 approval-transfer workflow는 해당 파일의 main 변경에만 assemble을 자동 실행한다. source run/commit/artifact ID/ZIP digest/manifest SHA256을 고정 확인하며 후보 수집 로그로 새 승인값을 만들지 않는다. 수동 assemble/register도 그대로 유지. 이 기록은 입력 조립에만 사용하고 출력 런타임 승인으로 전용하지 않는다.
- 중복 확인 구분: 후보 재사용 확인, 독립 출처 확인, 승인 목록 및 복사본 검증, 압축 해제 후 검증은 서로 다른 경계이므로 유지한다. pip wheel 중복 다운로드는 이미 제거. 동일 입력의 기존 artifact를 이용해 후보 수집을 반복하지 않는다. legacy 비교용 Python metadata 및 5개 PS 파일은 승인된 양 엔진 동등성 확인 전 폐기하지 않는다.
- R04~R07: 조립 결과 `unapproved-ocr-runtime`을 독립 검토하고 register 후 compare 실행; Full/Update, OCR 추론, 실패 보존/maintenance 및 wall-time 증거 확보 후 폐기. 신규 조립 실행의 성공 여부는 CI 재조회 전 미확정. 자동 승인/배포 금지.

## 215차 A02 모델 고정 리비전 출처 대조

- 기존 공식 TAR 비교 뒤 `verify-ocr-pinned-models.py`로 기존 `build-fresh-ocr.py`의 공식 PaddlePaddle 고정 리비전에서 6개 모델 파일을 독립 다운로드하여 크기, 설정 Git blob, 고정 가중치 SHA256 및 후보 바이트 SHA256을 대조한다. 기존 fingerprint 입력 파일은 수정하지 않는다. 후보 manifest와 결합한 `pinned-model-review.json`은 출처 확인 증거이며 승인 아님.
- 승인 전달 assemble 단계는 해당 검사 성공 기록과 동일 manifest SHA256에 연결된 검토 기록을 요구한다. 이전 후보는 보존하되 신규 출처 검사 없는 run을 이 경로에서 승인 입력으로 사용하지 않는다. 독립 승인/오프라인 설치/Full·Update acceptance는 별도. 신규 네트워크 실행 결과 확인 전 A02는 OPEN.

## 215차 해시 고정 pip wheel 통합

- 신규 입력 후보 `ocr-inputs-<version>-pinned-pip`는 기존 감사 도구 lock의 pip wheel을 검증된 도구 사본에서 `pip-wheel.whl`로 복사한다. 별도 mutable pip.pyz 다운로드/실행 폐기. 출처 기록은 원래 wheel 파일명·pin·PyPI source를 포함하며 재사용 시 committed pin 재검증.
- Rust 승인 오프라인 조립은 입력 목록과 원본/사본 해시 및 고정 pip pin 확인 후 wheel을 scratch에 추출하여 승인 CPython에서 pip 모듈을 실행한다. --no-index, --find-links, --require-hashes, --only-binary 유지. bootstrap은 배포 runtime에 포함하지 않는다. 구형 pip.pyz 후보는 새 입력 형식에서 거부하며 기존 기록은 보존. 새 런타임 후보는 `ocr-baseline-<version>-pinned-pip`로 구분. 기존 승인 runtime의 호환 식별자는 변경하지 않는다.
- legacy 수집/assembly도 동일 고정 wheel로 전환. 새 입력 후보 아티팩트에 별도 독립 검토 필요. Windows offline assembly와 CI는 검증 대기.

## 215차 독립 승인 OCR 전달 절차

기존 공식 모델 네트워크 검사에는 후보 manifest/provenance만 남았고 `approved-ocr-runtime` 생성 경로가 없었다. 새 네트워크 실행은 격리 runner의 공개 upstream 입력만 `unapproved-ocr-inputs`로 보존한다. 후보 목록과 출처 기록을 독립적으로 검토하여 입력 승인 SHA256을 확보해야 한다. 해시 계산 자체가 승인은 아니다.

1. 성공한 OCR candidate network compatibility run의 `unapproved-ocr-inputs`를 확보하여 `inputs/`, `candidate.json`, `sources.json` 검토. Python/pip, 모델 및 고정 wheel의 출처와 바이트를 확인한다. 운영 데이터나 로컬 설치 파일은 업로드하지 않는다.
2. OCR independent approval transfer 수동 실행에서 `stage=assemble`, 위 run ID와 독립 검토된 입력 manifest SHA256을 입력한다. 승인된 입력만 오프라인 조립한다. 결과 `unapproved-ocr-runtime`는 미승인이다.
3. 출력 runtime의 파일과 설치 출처, 의존성, fingerprint를 별도로 검토한다. 같은 workflow에서 `stage=register`, assemble run ID와 독립 검토된 runtime manifest SHA256을 제공한다. 소스 workflow, 저장소, main, 성공 여부 및 파일 전체 해시를 검증한다. 등록 단계는 OCR 실행 없이 승인된 manifest 원본을 `approval.json`으로 전달한다.
4. Windows egui portable OCR acceptance에서 `packaging_engine=compare`, register run ID, 동일 독립 runtime manifest SHA256을 입력한다. 두 엔진의 승인 Full/Update, OCR/설치 검증 및 시간 기록을 확인한다. maintenance와 실패 보존 증거도 폐기 전 확인한다.

아티팩트 보존 기간은 7일. 후보를 자동 승인하는 분기, 보안 CI 생략, 검토 해시 자동 전달은 없음. 이 절의 workflow 구현은 검토자 승인을 대신하지 않는다. 연결 도구는 workflow_dispatch 실행을 지원하지 않으며, 수동 단계는 독립 검토 및 실행 권한 확보 후 진행한다.

## 215차 R03~R07 검증 경로 및 폐기 조건

- R03: 공식 모델 2종 및 고정 wheel 후보를 Windows의 기존 Rust CMD로 수집하고 재사용 시 리뷰 기록 보존을 검사하는 `ocr-candidate-network.yml` 추가. 별도의 신뢰된 Python으로 동일 URL의 TAR를 다시 내려받아 원본 SHA256/크기 및 모델 파일 3종 해시를 legacy 추출 결과와 비교한다. 결과는 미승인 후보 리뷰 기록만 업로드한다. 모델 파일 형식/네트워크 호환 판정은 새 CI 완료 후 가능하다.
- R04: 기존 수동 portable acceptance에 `packaging_engine=compare` 선택을 추가. 동일 소스 커밋·독립 승인 OCR run ID·manifest SHA256으로 두 엔진의 Full/Update 및 네트워크 차단 후 OCR/설치 검증을 각각 수행하고, 두 검사가 모두 성공한 경우에만 비교 결과를 제공한다. 독립 승인 조건 불변. 조회 시 approved-ocr-runtime artifact 0건; 승인 없이 실행/생성하지 않는다.
- R07: Full/Update CMD 호출의 wall time, ZIP 크기/해시, 소스와 승인 자료 식별자를 기록한다. 두 hosted runner의 관측값은 cache/runner 차이를 포함하므로 동일 장비 통제 벤치마크나 확정 성능 향상률로 간주하지 않는다.
- R05/R06: legacy 비교·복구 엔진 5개 및 Python metadata 교차 검사 제거는 위 승인 검증 및 실패 보존/maintenance 확인 뒤 진행. pip-audit, 독립 승인, OCR 추론 검사 및 독립 trust/identity 검사 도구는 폐기 대상이 아니다. 네트워크 후보 검사와 Full/Update 검증을 혼동하지 않는다. 아직 모두 OPEN 또는 BLOCKED.

## 215차 후보 수집 동등성 후속 감사

- 기준 ed58295의 Windows 패키징 계약 32개 성공(144229114055), RustSec 및 Python/metadata/bootstrap CI 성공. 네트워크 수집과 승인 Full/Update 미검증.
- F01: legacy Python inventory는 동일 JSON 문서의 의미를 비교하며 키 순서/공백 차이로 Rust 후보를 거부하지 않는다. 기록 원본 및 독립 해시는 변경하지 않는다. F02: 후보 재사용의 경로 표기까지 원본 목록과 대조. 일반 Windows 승인 검사의 대소문자 정책은 변경하지 않는다. F03: 네 다운로드 출처/크기/SHA256 형식과 보존된 Python/pip 파일의 바이트, wheelhouse 존재/일반 wheel 파일을 재검증한다. TAR 원본은 보존하지 않으므로 기록된 모델 TAR 해시는 출처 검토 자료일 뿐 검증된 출처 증거가 아니다. 합성 정상 재사용/변조/경로 변경/누락 및 JSON 호환 회귀 추가. 기존 독립 승인, pip, OCR 추론 계약 유지. 신규 CI 및 공식 TAR 수집은 OPEN.

## 215차 OCR 후보 수집 Rust 이전

- `-PrepareOcrInputs`는 `acquisition.rs`에서 후보 다운로드, 출처 및 SHA256 기록, 모델 TAR 추출, review 목록 생성 및 재사용을 담당한다. 기존 후보 이름과 schemaVersion 1을 유지하며, Python 생성 기존 후보도 파일 목록 및 해시로 재검사한다. 후보 해시는 독립 승인으로 간주하지 않는다.
- HTTPS 동일 호스트/포트 리다이렉트만 제한적으로 허용, 파일별 256MiB 다운로드 제한, 모델별 128MiB 및 전체 TAR 해제 512MiB 제한. 고정 모델 파일 3종만 생성한다. 일반 TAR/gzip TAR를 지원하고 GNU/PAX 확장 헤더, bzip2/xz는 실패 처리한다. 공식 모델 배포 파일 형식과 네트워크 실행은 별도 확인 필요. 해시 고정 도구 Python의 pip wheel 다운로드 및 별도 승인 후 offline 설치, pip-audit, OCR 추론은 유지.
- `prepare-ocr-inputs.py`는 legacy 비교·복구 및 독립 검사에 남겨 둔다. 신규 tar 의존성과 lock은 Windows/Linux Cargo --locked 및 RustSec로 확인해야 한다. 후보 수집의 네트워크 실행 및 Full/Update acceptance는 아직 OPEN.

## 215차 현행 규격 및 폐기 상태 (v0.8.2)

이 절이 아래 누적 이력의 과거 실행 안내보다 우선한다. `PACKAGE_WINDOWS_EGUI.cmd`는 독립 Rust 패키징 crate를 호출하며 Cargo가 필요하다. `DEV_WINDOWS_EGUI.cmd`는 변경하지 않는다. 일반 Update는 Python 실행 없이 승인된 OCR 참조의 파일 해시와 wheel metadata를 검증한다. Full은 독립 승인, Rust wheel metadata 검사 및 hash-locked pip-audit, 추출 후 OCR 추론을 유지한다. 자동 legacy fallback은 없다.

- D06~D08: `ensure-ocr-package.ps1`, `packaging-user-env.ps1`, `packaging-dependency-bridge.ps1` 제거. 기존 CMD, CI 워크플로, 패키징 Rust 및 관련 스크립트 직접 조회에서 호출 없음. Git 코드 검색은 불완전 응답, 저장소 전체 내용 grep은 미실시. 삭제 전 원본은 기준 커밋 b3aa5f6에 보존. D01~D05는 215차 최종 단일 경로 전환에서 제거했고 독립 OCR 검증 스크립트 네 개는 유지한다. 최신 통합 검증은 위 절을 따른다.
- P04: 승인된 최초 OCR 입력의 복사와 원본 SHA256 계산을 동일한 읽기에서 수행한다. 입력 목록/경로 검사, 사본 전체 readback, 복사 전후 lock 검증을 유지한다. 기존 Full과 공통 verified staging 함수 사용. 변조·누락·추가 파일 및 사본 변조 회귀 fixture 추가. 시간 측정은 새 staging 단계에 기록하며 Windows 실측 전 절감 시간을 확정하지 않는다.
- Python 잔존: 후보 수집의 다운로드/manifest 및 TAR 검사 일부는 후속 Rust 이전 가능. pip의 wheel 선택·설치, PaddleOCR 추론 및 독립 pip-audit은 현재 유지한다. `validate-ocr-audit-lock.py`는 독립 CI 잠금 검증에 유지하며 Full 패키징의 중복 호출만 제거한다. `build-fresh-ocr.py`는 역사적 경로뿐 아니라 현행 OCR fingerprint 입력과 연결되어 있으므로 단순 삭제 금지.
- 검증 상태: PATCH/STATIC 변경 및 신규 회귀 fixture 준비. CI 및 Windows Full/Update/이미지 maintenance/실패 보존 검증은 신규 커밋 결과로 별도 판정한다. 독립 승인 OCR artifact run ID 및 manifest SHA256 없이는 배포 동등성 OPEN.


> [필수 보안 게이트](security-v0.8.0-release-gate.md)를 적용한다. 승인된 OCR 런타임과 승인 목록·SHA256은 구성 파일이 변경되지 않는 동안 재사용한다. 매 배포마다 새 OCR 런타임이나 새 승인 목록을 생성하지 않는다. 자동 OCR 다운로드 및 미승인 캐시 사용은 금지한다.

## 빌드 컴퓨터
Windows x64, Rust MSVC x64 toolchain, Visual Studio C++ build tools가 필요하다. 저장소 최신 main을 받은 뒤 루트의 PACKAGE_WINDOWS_EGUI.cmd를 실행한다. Cargo 의존성 및 보안 검사에는 인터넷이 필요하다. 패키징은 깨끗한 체크아웃의 정확한 커밋에 대한 GitHub Actions 비밀정보 검사 및 의존성/회귀검사 성공 기록을 조회하여 재사용한다. 미실행·실패·조회 불가이면 차단한다. 기존 main의 전체/업데이트 선택 및 상품 이미지 이전 옵션을 유지한다. 전체 ZIP에 포함되는 OCR은 승인 목록, 설치 의존성 감사, 압축 해제 후 실추론을 검증한다. 업데이트 ZIP은 호환되는 이전 승인 전체 ZIP의 OCR 목록·해시와 현재 커밋 CI를 검증하고 OCR 복사, 재압축, 설치 및 실추론을 수행하지 않는다. OCR 최초 준비 또는 변경 시에만 승인된 오프라인 입력으로 후보를 별도로 준비한다.

## 기존 OCR 패키지 재사용 (최초 설정 1회)

기존에 사용하던 `ocr/`의 출처 및 실제 구성 파일을 확인한다. 검증 가능한 원본 배포 자료와 해시를 대조해 독립적으로 승인한 파일 목록(schemaVersion 1, files의 각 항목은 path와 sha256)과 해당 목록 자체의 SHA256을 확보한다. 현재 폴더에서 해시를 계산했다는 사실만으로 출처 검증이나 승인이 완료되는 것은 아니다. 출처를 확인할 수 없는 구성요소만 신뢰 가능한 원본으로 교체한다. 승인 목록은 OCR 폴더 밖에 둔다.

- 기존 승인 런타임을 `release/ocr`에 그대로 두면 기본 경로로 사용된다. 다른 경로에 이미 있다면 이동하거나 복제할 필요 없이 `BANDO_OCR_RUNTIME_DIR`로 지정한다.
- 승인 파일의 절대 경로와 별도로 검증한 SHA256은 Windows 사용자 환경변수에 한 번 등록한다. 아래 값은 예시 자리표시자이며 그대로 실행하지 않는다.

```powershell
[Environment]::SetEnvironmentVariable('BANDO_OCR_APPROVAL_MANIFEST', '<승인 목록 절대 경로>', 'User')
[Environment]::SetEnvironmentVariable('BANDO_OCR_APPROVAL_SHA256', '<독립 검증한 64자리 SHA256>', 'User')
# release/ocr 이외의 기존 경로를 사용하는 경우에만:
[Environment]::SetEnvironmentVariable('BANDO_OCR_RUNTIME_DIR', '<기존 승인 OCR 폴더 절대 경로>', 'User')
```

새로 시작한 Windows 세션/프로세스에 해당 환경변수가 전달된 상태에서 기존 `PACKAGE_WINDOWS_EGUI.cmd`를 실행한다. 같은 패키지와 승인 자료라면 다시 설정하거나 설치하지 않는다. 기존 환경변수가 다른 폴더를 가리키면 먼저 올바른 승인 경로인지 확인한다. 전체 패키지는 승인 목록·파일 해시, 설치된 의존성 감사, 압축 해제 후 OCR 실추론을 검증한다. 업데이트는 이미 전체 배포 검증을 통과한 동일 OCR을 재사용하는 경우에만 허용한다. 승인 목록은 변경하지 않고 이전 전체 ZIP의 OCR 항목을 스트리밍 SHA256 검사한다. 최신 커밋의 의존성 CI는 계속 필수이며, 신뢰된 CPython 3.11 표준 라이브러리로 ZIP 내부 wheel METADATA의 패키지명·버전과 CI 고정 목록을 대조한다. 업데이트 시 OCR 실행이나 별도 pip-audit 환경 설치는 하지 않는다. 전체 패키지는 설치된 wheel 목록의 동일성도 확인한다. 오프라인 후보 준비 시 외부 requirements.lock은 저장소의 고정 목록과 정확히 같은 파일이어야 한다. 기존 승인 런타임이나 전체 ZIP이 변경된 경우 재검토한다. 승인되지 않은 런타임은 실행하지 않는다. 호환 식별자는 OCR 런타임/모델 인터페이스 계약, 인식 코드, 고정 의존성 목록을 기준으로 하며 패키징·검사 스크립트 변경 자체는 포함하지 않는다. 실제 모델 파일은 독립 승인 목록의 해시로 확인한다. 이번 식별자 규칙 변경으로 이전 기준 ZIP과 호환되지 않을 수 있다. 필요한 경우에만 새로운 전체 기준 ZIP을 준비한다.

## v0.8.1 신규 OCR 기준 패키지

일반 CMD 실행은 이전 OCR과 외부 승인값을 요구하지 않고 새 OCR을 구성한다. 이 경로는 외부 후보의 독립 승인 정책을 대신하는 명시적 고정 출처 빌드 정책이다. Python 및 wheel 해시와 PaddlePaddle 공식 모델 저장소의 고정 리비전, 가중치 SHA256 및 설정 파일 Git blob ID를 확인한다. 신규 구성에서 만든 inventory는 독립 승인이 아니라 복사 및 ZIP 무결성 검사용 기록이다. 기존 외부 OCR 입력 경로는 종전 독립 승인 규칙을 유지한다. 소스 CI, 의존성 감사 및 압축 해제 후 OCR 인식 검사는 생략하지 않는다. 전체 ZIP 옆에 OCR inventory 및 SHA256 기록을 남긴다. 이후 버전에서 이를 독립 승인 자료로 간주하지 않으며 별도 신뢰 검토 후 재사용할 수 있다.



개발자 PC의 Python 설치 및 버전과 무관하게 패키징 전용 CPython 3.11.9를 공식 임베디드 ZIP에서 확보한다. Qt 미러에 공개된 독립 SHA256과 일치해야 하며, pip는 기존 Windows 감사 도구 잠금 파일의 wheel 해시를 사용한다. 검증된 다운로드만 `release/packaging-tools`에 저장하고 매 실행 시 새로운 작업 폴더에 복원한다. 시스템 PATH·레지스트리·Python 설치 상태는 변경하지 않으며 작업 폴더는 종료 시 정리한다. 릴리즈 보안 검사도 동일한 독립 인터프리터와 별도 hash-locked 감사 도구를 사용한다. OCR 후보의 독립 승인 절차는 유지한다.


신규 후보 준비 전용 명령을 추가했다. 다운로드·후보 목록 작성은 승인과 분리한다. 기존 OCR 폴더는 참조하지 않는다.

1. `PACKAGE_WINDOWS_EGUI.cmd -PrepareOcrInputs` — Python 공식 배포처, PyPA pip 배포처, 고정 PyPI wheel 목록, PaddleOCR 공식 모델 배포처에서 후보 자료만 수집한다. 다운로드된 Python/pip/모델을 실행하지 않는다. `release/ocr-inputs-0.8.1`, `.candidate.json`, `.sources.json`을 생성한다. PyPI wheel은 기존 고정 SHA256 목록으로 검사한다. 다른 다운로드의 해시는 후보 검토 자료일 뿐이며 출처·서명·해시를 독립 검토해야 한다.
2. 검토한 입력 목록의 SHA256을 확보한 뒤 `PACKAGE_WINDOWS_EGUI.cmd -PrepareOcrRuntime -InputApprovalSha256 "<독립 확인한 입력 목록 SHA256>"` — 승인 입력을 사용해 신규 런타임을 준비하고 `release/ocr-baseline-0.8.1.candidate.json`을 생성한다. ZIP은 생성하지 않는다.
3. 신규 런타임의 독립 검토를 마친 뒤 `PACKAGE_WINDOWS_EGUI.cmd -ApprovalSha256 "<독립 확인한 런타임 목록 SHA256>"` — 기존 보안 검사, Release 빌드, 압축 해제 후 OCR 인식 검사 및 ZIP 생성. 기존 환경변수에 승인 자료를 저장해 두었으면 기존 명령도 사용할 수 있다.

후보 목록의 출력 해시를 그대로 승인값으로 간주하지 않는다. 다운로드와 승인 자료는 저장소 밖 또는 Git 제외 `release/`에 보존한다. 후보 수집은 기존 후보를 덮어쓰지 않는다. 동일한 수집 명령을 반복하면 저장된 후보 목록과 고정 의존성 해시를 확인하여 다운로드를 반복하지 않는다. 준비 단계는 Rust Cargo를 요구하지 않는다. 검토가 완료되지 않았으면 배포하지 않는다.



v0.8.1의 일반 `PACKAGE_WINDOWS_EGUI.cmd` 실행은 전체 패키지를 선택한다. 이전 ZIP과 `release/ocr`, 개발 폴더 및 환경변수의 기존 런타임은 조회하지 않는다. 승인된 오프라인 입력(별도 입력 디렉터리, 독립 승인 목록, SHA256)에서 `release/ocr-baseline-0.8.1`을 새로 구성한다. 입력 환경변수는 `BANDO_OCR_INPUT_DIR`, `BANDO_OCR_INPUT_MANIFEST`, `BANDO_OCR_INPUT_SHA256`이다. 후보가 이미 준비되었으면 해당 신규 후보에서 재개한다. 신규 후보의 독립 출력 승인 목록과 SHA256을 등록한 뒤 같은 명령을 실행한다. 후보 준비나 승인 실패 시 이전 OCR 및 ZIP은 보존된다. 자동 승인이나 미검증 런타임 실행은 금지한다.

전체 ZIP은 신규 OCR의 무결성, 의존성 및 압축 해제 후 인식 검사를 통과한 경우에만 생성한다. 이후 v0.8.2부터 이 전체 ZIP을 호환성 기준으로 사용한다. 별도 승인 자료로 준비된 신규 후보를 검증하는 CI에서는 `-Full -PreparedOcrRoot <경로>`를 사용한다. 명시적 `-Update`는 새 전체 ZIP을 확보한 후 업데이트 검증에만 사용한다.

## 기존 설치 업데이트 전용

- v0.8.2 이후 일반 실행은 기존 호환 전체 ZIP(이미지 이전용 전체 ZIP 포함)을 자동 검색한다.
- `PACKAGE_WINDOWS_EGUI.cmd -Update`는 OCR을 포함하지 않는 업데이트만 허용한다. 전체 ZIP이 없으면 기존 승인된 호환 OCR 폴더를 읽기 전용 검증 자료로 사용한다. 독립 승인 목록 및 SHA256, OCR 호환 식별자와 CI 의존성 목록의 일치를 모두 요구한다. 호환 참조가 없으면 전체 패키지로 전환하지 않고 중단한다.
- 기존 전체 ZIP이 다른 위치에 있다면 `PACKAGE_WINDOWS_EGUI.cmd -Update -BaselineZip "<전체 ZIP 절대 경로>"`로 지정한다.
- 승인 정보는 프로세스 또는 Windows 사용자 환경변수에 등록한 완전한 쌍을 재사용한다. 둘 다 프로세스에 없으면 사용자 범위에서 조회하므로 기존 터미널을 다시 열 필요가 없다. 별도 입력이 필요할 경우 `-ApprovalManifest`와 `-ApprovalSha256`를 함께 지정한다. 승인 자료 자체가 없다면 자동 생성하거나 검증을 건너뛰지 않는다.
- 업데이트는 기존 설치 OCR을 변경하지 않는다. 고객 PC의 OCR 호환성 확인은 별도이며, 처음 설치하는 컴퓨터에는 전체 패키지가 필요하다.

## 별도 수동 CI

로컬 배포 과정에 OCR 패키지를 GitHub에 업로드할 필요는 없다. 기존 수동 GitHub Actions portable acceptance는 별도 승인 자료가 준비된 경우에만 실행한다. 로컬 패키징의 실추론 검사와 별개로, 네이티브 egui 어댑터의 한글 경로 및 외부 네트워크 차단 검증을 수행한다. 같은 저장소의 기존 `approved-ocr-runtime` 아티팩트에는 `ocr/`와 `approval.json`을 포함하며, 승인 목록 SHA256은 별도로 확보하여 실행 입력에 제공한다. 공개 저장소에 올려도 되는 구성 요소만 허용한다. 아티팩트가 없으면 실제 OCR 검증은 미완료로 남으며 임의 캐시나 다운로드로 대체하지 않는다. 이 문서 변경은 승인 아티팩트가 이미 존재한다는 뜻이 아니다.

## 별무리 로고와 Windows 아이콘

- 심볼을 바꿀 때는 egui-app/assets/branding/Asterism-Mark.svg 한 파일만 수정한다. 앱 상단 심볼이 같은 SVG를 읽고, Cargo가 빌드 시 실행 파일용 ICO와 창용 48px PNG를 생성한다.
- 별무리 글자(워드마크)는 별도 파일이다. 출력 아이콘은 Cargo 빌드 폴더에 생성되므로 따로 저장하거나 배포 ZIP에 추가하지 않는다.

## 배포 커밋 보안 확인

- 평소 push·PR에는 무거운 Windows 검사(xlsx-resource)를 실행하지 않는다. 기존 Rust/Python 의존성과 비밀정보 검사는 그대로 유지한다.
- 배포할 때는 main의 배포 커밋 메시지에 [release checkpoint]를 넣고 push하거나, GitHub Actions의 Native dependency security audit에서 Run workflow를 선택한다. 수동 실행 후에는 결과의 커밋이 실제 패키징할 커밋과 같은지 확인한다.
- 전체판·업데이트판 모두 같은 커밋에서 Windows 검사까지 통과해야 패키징할 수 있다. 실행을 건너뛰었거나 실패했다면 배포하지 않는다.

## 결과
- 전체: `release/Asterism-v0.8.3-windows-x64.zip` (`PACKAGE_WINDOWS_EGUI.cmd -Full`로 강제 가능)
- OCR 미변경 업데이트: `release/Asterism-v0.8.3-update-x64.zip`
- 별도 이미지 이전: `PACKAGE_WINDOWS_EGUI.cmd -ImportProductImages`로 명시한 유지보수 패키지만 사용한다. 해당 옵션의 실제 Release 빌드 및 실행 검증은 별도 수행한다.

- ZIP 이름만 Asterism으로 변경한다. 기존 BANDO-HUB 전체 ZIP도 OCR 기준본으로 계속 인식하며, ZIP 내부 이름과 DB 경로는 유지한다.
- Asterism.exe: 새 Windows 실행 파일. 기존 설치는 같은 폴더에 업데이트를 풀고 새 EXE에서 기존 데이터가 보이는지 확인한 뒤, 옛 `BANDO-HUB.exe`만 삭제하고 바로가기를 새로 만드세요. DB와 `ocr` 폴더는 그대로 둡니다.
- RUN_BANDO_HUB.cmd: 선택 실행 진입점
- ocr/: 전체 패키지에만 포함되는 CPython, PaddleOCR, 한국어 모델
- ocr-required-id.txt: 설치 OCR 호환 식별자
- build-info.json: 소스 커밋·실행 파일 SHA256·패키지 유형
- product-images/: 명시한 이미지 이전 유지보수 패키지에만 포함
- README.txt: 실행 안내

버전의 원본은 egui-app/Cargo.toml이다. 배포 ZIP에는 운영/개발 DB, 사용자 설정, 발주 원문, 고객 자료를 넣지 않는다. 패키징은 앱을 실행하거나 업무 DB를 직접 열지 않는다.

## 배포 컴퓨터
1. 기존 프로그램 종료 후 운영 DB와 기존 실행 파일을 백업한다.
2. 전체 ZIP은 별도 폴더에 압축 해제한다. 업데이트 ZIP은 종료한 기존 호환 설치 폴더에 적용하며 기존 ocr 폴더를 삭제하거나 교체하지 않는다.
3. Asterism.exe를 직접 실행하거나 선택적으로 RUN_BANDO_HUB.cmd를 실행한다. CMD는 실행 환경이나 DB 경로를 변경하지 않고 EXE만 시작한다. 두 진입점 모두 동일한 실행 환경에서는 EXE의 Gateway 선택, DB 검증 및 권한 초기화 규칙을 사용한다. 표준 운영 DB와 검증된 격리 개발자 TEST DB에서만 저장을 허용한다. 업무별 쓰기 활성화 환경변수는 폐지하며, 명시적으로 연결한 비표준 DB는 읽기 전용이다. 명시적인 외부 DB 설정을 CMD가 표준 운영 DB로 덮어쓰지 않으며 Release의 HTTP 연결 요청은 거부한다. ocr 폴더를 EXE 옆에 유지하며 product-images는 명시적 유지보수 패키지에만 포함한다.
4. 기존 %APPDATA%\com.bandostand.bandohub.tauri\bando-hub-v001.sqlite의 호환 스키마가 필요하다. 신규 운영 DB 초기화는 이 패키지 범위가 아니다.
5. 설정 버전, 접수, 상품/거래처 수정, 엑셀 송장 출력 및 회신, OCR, 주문 내역 및 일일 결산을 점검한다. 기존 DB에 자동 색상 정리 경로가 있으므로 업그레이드 전 백업은 필수다.

빌드와 OCR 검증 성공 여부는 Windows에서 실제 패키징 실행 후 판정한다. 운영 배포 승인 및 UI 실화면 검증은 별도이며 이 문서는 합격 증거가 아니다.

## 213차 Rust 패키징 이전 후보 (검증 중)

- 기존 운영 CMD는 유지. 현행 v0.8.2 Full/Update의 Rust 후보는 `cargo run --release --locked --manifest-path egui-app/packaging/Cargo.toml --bin asterism-packager -- -Update` 또는 `-Full -PreparedOcrRoot <승인 경로>`로 실행한다. 승인 환경변수 및 명시 옵션은 종전 계약 유지. 실행은 Windows x64, 정확한 소스 CI 및 독립 승인 자료가 필요하며 검증 후 ZIP을 생성하므로 테스트 목적은 승인된 격리 환경으로 제한한다.
- 패키징은 별도 bin이며 고객 EXE에 포함되지 않는다. 기존 의존성과 Cargo.lock 사용. Rust가 옵션/버전/호환 식별자/기준 ZIP 및 OCR 선택, 파일/해시/CI 검증, Release 빌드, 파일 구성, ZIP 생성·추출 검증, Windows 원자 교체/백업과 임시 작업 정리를 담당한다. PowerShell의 사용자 환경변수 조회 및 hash-pinned CPython 준비, Python 의존성 검증/감사 및 OCR 추론은 유지. v0.8.1 신규 OCR 후보 준비는 종전 스크립트로만 수행한다.
- 기존 CMD, 스크립트, 수동 승인 OCR acceptance 및 업무 엔진은 삭제/변경하지 않는다. 후보의 CI, 기존 스크립트와 동일한 승인 자료를 이용한 Full/Update 대조 및 이전 ZIP 보존 검증 전 기본 경로 전환 금지. 병합만으로 배포 승인 아님. Windows 패키징 검증 전 OPEN.

- 후속 개선: 업데이트 후보는 Rust의 exact hashed lock 및 wheel METADATA 비교로 CPython 준비/실행을 완전히 생략한다. 전체 패키지는 Rust metadata 검사 및 별도의 기존 hash-locked Python 감사와 추론을 유지한다. 수동 Windows egui portable OCR acceptance의 `packaging_engine=rust-candidate` 선택을 추가; 승인된 OCR artifact/독립 manifest SHA256이 필요한 기존 조건은 불변. 기본값은 legacy이며 통합 검증 후 전환한다.

- 213차 후속: Rust 후보의 일반 Full/Update 호출 경로에서 PowerShell 사용자 환경변수 조회와 감사용 CPython bootstrap 제거. Windows 사용자 레지스트리 읽기 전용 조회, 기존 해시 고정 CPython/PyPI pip wheel/venv 원본의 검증과 사본 복원, Python 감사 도구 직접 실행으로 대체. 독립 승인/CI/기존 OCR 무결성·감사 유지. `-VerifyPackagingPython`는 격리된 도구 bootstrap 확인 전용이며 ZIP/업무 DB를 만들거나 열지 않는다. 기존 스크립트 및 기본 CMD는 동등성 검증 전 유지. v0.8.1 후보 준비 및 별도 OCR 초기 준비 경로는 아직 이식 대상.

- Rust 후보에서 `-PrepareOcrInputs`(후보 수집) 및 `-PrepareOcrRuntime [-InputApprovalSha256 <독립 검증한 SHA256>]`(승인된 오프라인 입력으로 후보만 조립) 명시 진입점을 제공한다. 후자는 현재 버전에서도 기존 독립 `package-ocr-runtime.ps1`의 역할을 수행하며 일반 Full/Update의 자동 다운로드·자동 승인 정책을 변경하지 않는다. 기존 후보/리뷰 파일은 덮어쓰지 않고 보존. Python 후보 수집/설치/추론과 잠금 감사는 유지하되 Rust 후보에서 PowerShell을 호출하지 않는다. v0.8.1의 역사적 암시적 신규 기준 패키지 분기는 현재 버전 기본 실행과 분리해 보존한다. 기존 운영 CMD와 PS 스크립트 제거/전환은 승인된 Windows Full/Update 검증 이후.

- 213차 F01~F05: 원본 상품 이미지 해시를 추출 ZIP의 이미지 해시와 직접 비교. 기존 OCR 후보/리뷰가 모두 있고 현행 fingerprint와 의존성 목록·파일이 동일한 경우에만 재개(리뷰는 독립 승인 아님); 불완전/변경된 후보는 보존하고 차단. Windows ZIP의 비정규 대소문자 metadata 경로 차단, Python/Rust 동일 합성 fixture 비교, 승인 scope 불혼합 및 Windows 미등록 레지스트리 값 검사. Rust 패키징 실행은 release의 Windows 독점 파일 핸들로 직렬화하고 일반/이미지 maintenance의 지속형 target을 legacy build와 분리; 빌드 전후 HEAD/clean checkout 검증. 일반 ZIP의 해시 목록에서 독립 검증되는 OCR subtree만 제외하여 두 번의 중복 해시 순회 제거. 원본/스테이지/추출 OCR 독립 검증 및 Full Python 감사 유지. 기존 CMD/PowerShell 유지, Windows 승인 Full/Update acceptance 및 시간 실측 전 전환 금지.

- 213차 fail-fast: 로컬 옵션/버전/clean checkout/승인 목록·fingerprint/참조·출력·필수 도구·상품 이미지 검사를 먼저 수행하고, 승인된 개별 METADATA 바이트의 해시와 의존성 목록 대조 후 정확한 소스 보안 CI를 조회한다. 전체 OCR 해시, 복사 및 복사본 검증, Full 감사, Release 빌드, 압축/추출, 추출 OCR 검증·추론, 최종 해시·교체 순서. [TIME] 단계별 경과시간 및 PASS/FAIL을 기록(전체 실측 전 예상 소요시간을 확정하지 않음). 조기 metadata 검사는 독립 승인 해시로 바이트를 대조하며 전체 검증을 대체하지 않는다. Full의 Python 독립 비교는 승인된 전체 OCR의 동등성 acceptance 완료 후 제거 검토; pip-audit 자체는 유지. OCR 최초 조립은 오프라인 lock을 큰 입력 복사 전에 검사.
- CMD 전환 보류 조건: 승인된 OCR artifact run ID와 독립 manifest SHA256, Rust/legacy의 동일 승인 Full/Update 패키지 구성 및 설치/추론 비교, 이미지 maintenance 및 실패 시 기존 ZIP 보존 확인. 이전 완료 후 `package-windows-egui.ps1`, `check-release-security.ps1`, `packaging-python.ps1`, `verify-packaged-ocr.ps1`, `package-ocr-runtime.ps1`, `ensure-ocr-package.ps1`의 남은 호출 경로를 정리한 뒤 폐기 검토. `packaging-user-env.ps1`, `packaging-dependency-bridge.ps1`는 Rust에서 호출하지 않는 과도기 helper. `ocr-release-trust.ps1`, `ocr-package-identity.ps1`, `test-ocr-release-trust.ps1`, `verify-egui-portable-ocr.ps1`는 독립 검증 경로에서 여전히 사용하므로 단순 삭제 금지. 기존 CMD/CI/스크립트는 이 변경에서 삭제하지 않는다.

- 213차 O13~O24: `egui-app/packaging/Cargo.toml` 독립 crate, 별도 lock 및 RustSec matrix, 실행용 Release profile. 앱 profile/dependency 버전 유지. 일반/maintenance Rust 빌드는 동일 전용 target과 독점 잠금 아래 실행, EXE 사본을 잠금 해제 전에 확보. 임시 OCR 트리 파일의 개별 fsync 제거, Full source copy와 source SHA256 계산 결합, 복사본과 압축 해제본의 독립 disk readback 검증 유지. Deflate level 3, 필요한 대용량 파일에만 ZIP64 사전 선언. 압축 결과 내용 계약 유지, 압축률/소요시간은 acceptance에서 비교. 감사 wheel 다운로드 cache 선택 적용(설치 hash/최신 audit 유지), metadata regex 재사용, Git tracked-lock 조회 통합, 보안 job 조회 병렬화. 기존 CMD/PowerShell 및 독립 acceptance 유지. 별도 lock은 기존 그래프의 도달 가능한 고정 버전으로 구성, 반드시 Cargo --locked CI 검증을 통과해야 함. O17 추출본 readback은 제거하지 않음.

## 213차 기본 CMD 전환 (Windows 배포 동등성 미검증)

- 사용자 지시에 따라 현행 `PACKAGE_WINDOWS_EGUI.cmd`의 기본 실행 엔진을 독립 Rust crate로 전환한다. 파일명·더블클릭·종전 Full/Update/이미지 이전 옵션 전달·종료 코드·비 CI 환경 pause 유지. `DEV_WINDOWS_EGUI.cmd`는 변경하지 않는다. Rust 실패 시 자동 legacy fallback 금지.
- 직전 main `f5ebd2e`의 독립 Cargo.lock, RustSec, Windows compile, 패키징 회귀, Python 비교 및 bootstrap CI는 통과. 이번 CMD 경로의 --help 및 상충 옵션 오류 전달을 기존 Windows compile gate에서 별도로 검증한다. 이 테스트는 OCR/ZIP/업무 DB를 생성하지 않는다.
- 수동 portable acceptance의 기본 선택을 Rust로 바꾸고 기존 CMD를 통해 Full/Update를 실행한다. 승인 artifact와 독립 SHA256 요건은 불변. 이번 변경은 승인된 전체 OCR의 Windows Full/Update 및 설치 검증이 완료됐다는 뜻이 아니다. 해당 검증은 여전히 OPEN.
- 기존 PowerShell 파일은 비교/복구 목적으로 유지한다. 명시적 복구가 필요한 경우 저장소 루트에서 `powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts/package-windows-egui.ps1`에 기존 옵션을 전달할 수 있다. Rust와 동시에 실행하지 않는다. v0.8.1 역사적 분기는 기존 스크립트에 남는다. 구형 스크립트 삭제 및 O07 독립 Python 비교 제거는 승인된 OCR 동등성 검증과 참조 정리 후 별도 진행한다.
