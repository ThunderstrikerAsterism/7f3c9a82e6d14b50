# LIC-04 업무 접근 경계 (초안 / 배포 미적용)

정책 LP-05, LT-05. 미구성 빌드 인증 비활성, 명시적 인증 구성은 기본 제한. 유효한 서명 이용권을 확인한 작업 스레드만 단조 만료시한을 보고한다. 만료/회수 후 발행된 이전 쓰기 권한은 재인증 후에도 재사용하지 않는다. SQLite commit hook은 만료 또는 회수된 트랜잭션을 롤백한다. 미설정 빌드에는 hook 미설치.

## 이번 작업 범위
- 실제 공통 업무 SQLite 쓰기 경로 및 수신 원본/학습/이미지 SQLite 쓰기 연결. 기존 제한 중 preview migration 금지; 신규 isolated DB 초기화만 별도. 읽기 전용 상품·거래처·기존 발주서 조회, 상품/거래처 파일 내보내기, 수동/자동 SQLite 백업 분리.
- source backup은 SQLite Backup API로 검증된 staging 파일에 복사하고 대상만 compact, 검증/기존 원자적 파일 게시 유지. 복원은 독점 경계에서 안전 백업 이후 실제 복원 직전 라이선스를 검사; 시작한 복구/원상복구만 완료 허용.
- 기존 공유 Excel 메뉴의 다운로드/업로드 권한 분리, 제한 전환 시 설정/상품/거래처 편집 및 직접 원문 입력에 현재 상태 반영. 신규 송장용 업무 상태 전이와 파일-only 출력은 동일 권한이 아니다.
- 합성 Native gateway A/B 테스트 및 기존 Native CI 단계 추가. 실제 Windows/현재 커밋 전체 CI 확인 전 이 단계는 미완료.

## 현재 연결 검사 기록 (W01~18 / R01~07)
| 경계 | 합성 실행 범위 및 남은 항목 |
|---|---|
| W01/W03/W04/W05 | 실제 gateway 상품·거래처·설정·배송그룹 변경, 제한 거절/정확한 SQLite 재조회 및 재인증. W02 실제 등록 gateway 브랜드·공통별칭·상품군·카테고리·모델군의 동일한 정상 요청 제한 A/B 및 재조회 통과. 실제 UI 입력/삭제·특수 분기는 미검증. |
| W06 | 정상 판매경로 등록/활성, 2,000원 상품 + 운임 3,000원 접수 견적, 실제 주문 확인·운임·입금 안내·복사기록·전체 입금·출고에 대해 동일 유효 요청 제한 A/B. 기존 계좌안내 문구 및 결산 조회 허용. 실제 OS 클립보드 미검증. |
| W07/R04/R05 | 새 송장 파일 및 EXPORTED 전이 차단, 재인증 후 같은 유효 요청 XLSX 저장/이력 및 조회용 파일 경로 확인. 파일 생성 전 원래 permit 재검사, 파일 이후 같은 permit commit hook 유지. 발생운임 수정 A/B 추가. |
| W08 | 유효 배송 건 사용자 메모 A/B. 실제 새 퀵 주문 계산→확정→입금 안내→전체 입금→출고→기사 전화번호 신규/변경 A/B, 발생운임 25,000원·기존 택배 주문 불변, 실화면 미검증. |
| W09 | 신규 상품 1행, 기존 거래처 주소 1행의 기존 검토/반영 API A/B; 기존 확정 주문 불변. Linux는 Windows 전용 파일 선택 앞의 동일 공유 검토 엔진 사용, Windows CI는 실제 gateway 검토 사용. |
| W10 | 1920×1080 egui 렌더링 포인터로 새 주문 차단 및 재개, 기존 발주서 탐색/직접입력·수동분류 진입 차단, 읽기 중 자동 분석·가격 갱신을 인증 후로 보류. 원문 autosave 기존 revision 보존 및 별도 인증 실패 안내. 실제 autosave worker에서 승인 상태의 원문 편집 접수→180ms debounce 이전 회수→저장 실패/close flush 거절→재인증 시 동일 편집 보존·저장·재조회. 활성 편집 중 실제 포인터/나머지 셀 진입은 추가 검증. |
| W11 | 기존 접수에 대한 OCR 정정 1건 A/B 및 기존 정정 조회. 학습 승인·머지·실제 재학습의 독립 경로 및 W15 잔여 작업 확인 필요. |
| W12 | 실제 합성 PNG 소유권 CAS 거절/재인증, 승인된 원본 이동 직전 만료 시 원본 불변, 이후 동일 journal로 이동 재개와 정확 바이트 대조. 정상 원본의 명시 미확정 삭제→반환 및 실제 입금 후 보관 A/B, 재인증 후 기존 알림 생성·재시도 및 원본/보관 사본 바이트 확인. 라이선스 회수와 동시에 발생하는 실제 중간 journal 실패는 남음. |
| W13 | 승인된 주문의 실제 송장 출력 이후 기존 공장 회신 스캐너 1행 XLSX 적용 A/B, 송장번호·발생운임·원본 및 보관 파일 확인. 회신 정정 승인·중간 실패 및 실제 Windows 파일 권한 추가 확인. |
| W14 | 알림 조회 허용, 업무 journal 쓰기 거절, 읽음/숨기기는 제한 중 현재 실행의 화면 상태만 바꾸고 보관 미완료 항목을 숨기지 않음. 실제 포인터 및 재조회 동작 확인 필요. |
| W16/R02/R03 | 기존 상품/거래처 내보내기·수동 백업 사본 비교, 유효 백업 복원 거절 후 재인증 복원, 복원 직전 거절 안전 사본 보존. 제한 중 동일 생산 자동 백업 worker의 업무/접수 DB 두 사본·원본 revision 및 당일 중복 없음 Linux 합성 확인. Windows 실제 실행 필요. |
| W17 | 이전 preview 스키마 읽기 시 기존 마이그레이션 기본값만 가상 조회, 원문·revision·파일 바이트 불변, 유효 인증 시 기존 이관 재개. 사용 이력이 있는 별도 legacy DB는 필요한 실제 시작 이관을 건너뛰지 않도록 재실행 안내, 재실행 전 업무쓰기 금지. 테스트에서 새 프로세스 latch reset 후 기존 이관 엔진/백업 확인. 실제 Windows 신판 실행 및 기존 이관 검증 남음. |
| W18 | 기존 복구 CLI는 writer permit 및 commit hook 검사. Windows 실제 유효 복구 파일 A/B 미실행. |
| R06/R07 | 실제 확정 송장·회신 예약의 취합 파일 첫 게시/누락 복구 및 원본과 업무 snapshot 불변 확인. 제한 연결은 기존 job 상태 열만 UPDATE 허용, INSERT·DELETE·DDL·권한/경로/binding 변경·업무 테이블 쓰기·외부 DB 차단. schema/legacy backfill은 재인증 이후 1회 재개. R07 실제 PC 로컬 효과 수준 저장·공휴일 캐시 조회 확인; 공개 주소·공휴일 원격 갱신/실제 Windows 창 유지 미검증. |

제한 상태는 기존 운영 데이터를 유지하며, 기존 화면에서 신규 상태전이만 제한한다. 실제 운영 DB/라이선스 키/포털/ngrok 배포는 손대지 않음.

## 2026-12-24 02:49 KST 클라우드 합성 검사
- 재구성 초안 Linux Native cargo check 통과(마지막 보완 이전), 상태/epoch 및 SQLite commit/자동 commit 롤백 2/2 성공.
- 실제 합성 gateway 단독 프로세스 1/1 성공: 상품·거래처·배송 그룹·설정·접수 원문 생성, 정지 뒤 같은 mutation 차단 및 DB/원문 revision 불변, 기존 상품/거래처 Excel 파일 저장, 읽기 전용 원본 DB 백업 내용 대조, 복원 거절, 재인증 후 변경/정상 복원 확인.
- 공유 UI 검사 127개 파일 0 오류(기존 advisory 2), 새 state layout/sizing 위반 0. 마지막 commit hook 등록 결과 처리 보완 후 정확 소스 재실행 중. Windows 및 남은 W/R 연결 시험 전 완료 불인정.
- 02:50 KST 마지막 hook 오류 처리 보완 포함한 정확 현재 코드 다시 컴파일 후 두 정책 테스트 2/2 및 실제 gateway/SQLite 통합 1/1 통과. 공유 백업 회귀 16/16(신규 복원 직전 거절 테스트 포함). 전체 Windows Native CI와 W06~W15 등 미검증 범위 때문에 LIC-04 상태 유지.


## 2026-12-24 03:23 KST 추가 Linux 합성 검사
- 정확 c128 checkout의 지속 보관 patch 복원(sha256 검증). 주문 확정→입금 안내→전체 입금→출고→실제 송장 XLSX→공장 회신 스캔까지 같은 실제 Native gateway/SQLite 경로 A/B 통과. 기존 계좌문구 조회·결산·송장 존재 확인, 운임 3,000원과 발생운임 4,000원 분리. 실제 파일 읽기/쓰기만 합성 fixture.
- 새 주문/직접입력/수동분류 제한과 재인증, 기존 발주서 탐색이 불필요한 저장 트리거가 되지 않도록 보완. 1920×1080 포인터 테스트와 실제 Native gateway 통합 1/1 통과, 정책 2/2, 구버전 preview 읽기/이관 1/1, UI 진입 1/1, 자동저장 오류 분류 1/1 통과(추가 테스트/수정 재실행 중).
- 최초 restricted 실행에서 기존 업무 DB 이관이 실제 필요한 때만 재실행으로 기존 startup 순서가 재개되도록 제한 유지. 합성 구버전 fixture의 원본 유지/백업/기존 이관 엔진 통과. 승인된 기존 이미지 소유권이 있을 때 제한 상태 파일 이동 거절, 재인증 후 동일 journal 이동 완료, 원본과 보관 파일 바이트 일치.
- 공통 UI 검사 127개 파일 0 오류(기존 advisory 2). 조건 변경으로 신규 state-layout advisory 2건은 기존 버튼 위치 불변 렌더링 시험에 추가. 크기 신규 직접 위반 0. 최종 Windows/Native CI 전 LIC-04는 미완료.
- 03:26 KST 최종 Linux 정확 소스: 정책 및 실제 1920×1080 접수 버튼/메시지·이관·알림 편의 5/5, 독립 실제 gateway/SQLite 파일 통합 1/1, 자동저장 오류 분류 1/1. 이전 16/16 백업 회귀 포함. 기존 수동분류 버튼/빈 접수경로 버튼 위치는 허가 상태를 바꾸어도 동일(Rect 대조); 신규 layout advisory 2건은 이 권한 조건 변화이며 신규 sizing 위반 0. 공통 UI 127개 검사 오류 0. 공장 회신 후 발생운임 수정(4,000→4,100) 제한/재인증 검증 통과. 제한 중 기존 계좌/자동문구 복사는 조회용 클립보드로 분기하여 입금 안내 기록을 생성하지 않음(실제 OS 클립보드 검증은 Windows에서 필요). 알림 읽음/숨김은 현재 실행에서만 기억하며 재활성화된 보관 실패를 숨기거나 읽음으로 오판하지 않음. CI 라이선스 경계 테스트는 기존 게이트 1회 일반 검사 + 독립 통합 검사로 통합하여 중복 컴파일 없음.
- 미완료: 실제 Windows 실행/정확 main Native CI, W02/기타 관리 분기, 퀵기사 실제 입력, 수동분류 활성 편집 중 만료, 이미지 반환·결제 후 보관/중간 journal, 공장 회신 정정 승인, W15 기존 학습 잔여 복구, R06 기존 취합파일만의 제한적 재생성 경계, R07 공개 자료/로컬 UI, 실제 CLI 복구. 새 기능을 추가하거나 인증 제한을 우회하지 않고 기존 경로를 검증한다.


## 2026-12-24 05:43 KST 추가 합성 검증
- R06: 기존 실제 주문 송장 EXPORTED와 실제 공장 회신이 커밋한 취합 예약만 제한 중 첫 게시 및 누락 파일 재생성. 별도 SQLite authorizer는 기존 job의 saved_revision/file_hash/retry_count/next_retry_at/last_error 다섯 열 UPDATE만 허용, 쓰기·DDL·새 예약·업무 상태·원래 경로/desired revision/legacy binding 수정·첨부 DB·트리거/뷰 거절. 일반 업무 db writer는 기존 라이선스 permit 유지. 신판 시작의 미초기화 aggregate schema는 생성/이관하지 않고, 제한 중 신규 backfill을 유효 인증 다음 회차에 재개. 제한 상태에서 두 개의 실제 송장/회신 취합 파일 생성 후 양쪽 파일 제거·기존 예약 재복구, 셀 값 대조, 기존 개별 XLSX와 전체 업무 JSON 및 revision 불변. 이전 일반 worker의 실제 회귀 22/22 통과(별도 프로세스 helper 1 제외).
- W02: 실제 동일 정상 요청의 브랜드, 공통 별칭, 상품군, 하위 카테고리, 실제 두 번째 상품 및 모델군 저장 제한 거절/재인증 성공. 업무 DB 재조회 확인. W08: 승인된 기존 퀵 경로로 정상 접수·27,000원 청구·전체 입금·출고 이후 기사 전화번호 등록/변경 A/B, 발생운임 25,000원 및 기존 택배 주문/송장 큐 보존. W10: 동일 격리 테스트 프로세스의 실제 worker도 동일 합성 권한을 공유하도록 테스트 전용 격리. 승인 중 원문 편집을 큐에 입력한 뒤 회수, 원문 autosave 및 close flush 실패, 기존 revision/raw 그대로. 재인증 후 같은 worker가 보유한 원문을 flush하여 revision 증가·재조회 성공. 실제 활성 inline UI 포인터 및 저장 중간 commit revoke는 별도(일반 SQLite commit revoke는 기존 2/2).
- R07: 제한 중 실제 UI 효과 수준 파일 저장/조회, 실제 로컬 공휴일 캐시 재조회 및 KST 당일 stamp로 외부 통신 없이 성탄절 표시 확인, 업무 원본 불변. 실제 공개 주소 자료 조회 및 remote update 미검증.
- Linux exact draft 일반 권한/UI 5/5, 단독 실제 gateway 및 위 모든 연결 통합 1/1. 관련 취합 worker 22/22(1 helper 제외), 기사 전화번호 1/1, 자동저장 진단 1/1. 공유 UI 127 파일 오류 0, 기존 advisory 2 및 이전 조건 advisory 2, 신규 sizing 0. Windows 실행/Native CI 미실행. 운영 DB, 개인 데이터, 실제 인증키, 운영 배포 미변경.
- 남은 W/R: 실제 Windows/Native CI, 관리 UI 분기·삭제, W06 OS 클립보드, W08 퀵 기사 실제 창, W10 활성 inline 편집 중 만료, W12 이미지 반환·결제 후 보관/중간 journal, W13 회신 정정 승인, W15 기존 커밋 학습 잔여 복구, W16 자동 백업 Windows, W18 복구 CLI, R07 공개 주소/휴일 원격 갱신·실제 창. 4단계 이전 완료 기준을 임의 완화하지 않음.

## 2026-12-24 07:50 KST 후속 초안
- W12: 정상 합성 이미지 접수 → 실제 처리 중 이동 → 명시 미확정 발주 삭제(제한 거절/재인증) → 반환 intent 생성 → 제한 중 반환 거절/원본 보전 → 재인증 기존 알림 재생성 및 실제 알림 재시도 → 반환/소유권 해제·같은 원본 바이트를 검사하는 통합 회귀 추가. 별도 합성 이미지에 실제 주문 확정·입금 및 기존 출고 흐름을 연결, 보관 전 제한 거절 및 뒤늦은 인증 시 이미 커밋한 상태에서 기존 보관 미완료 알림 생성·재시도 검증 추가. 새 원본 보관을 자동 수행하지 않고 기존 메타데이터 조정만 재인증 1회 실행.
- W16: 생산 startup의 두 DB 백업 worker를 공통 spawn 경계로 분리하고 격리 실제 worker의 제한 중 업무/접수 백업, 사본 내용·revision, 두 번째 자동 백업 중복 없음 검사 추가. 생산 launch guard 및 기존 백업 정책 유지.
- 위 항목은 컴파일/실행 결과를 확인하기 전 미검증 상태이며, 기존 05:43까지의 통과 근거와 구분한다. 실제 Windows CI 및 W13·W15·W18, W12 진짜 중간 journal 실패 등은 남아 있다.

- 07:53 KST 정확 소스 Linux 컴파일 통과. 권한/기존 UI 5/5 및 별도 격리 실제 gateway/SQLite/file integration 1/1 (11.60초). W12 실제 삭제/반환 및 완납/보관 승인 후 제한 전환, 제한 동안 파일/DB 보존·기존 journal 없음, 재인증 시 정상 이전 알림 재생성(파일 자동 이동 없음), 알림 재시도 실제 반환/보관·소유권/바이트 및 반복 호출 불변 검증. W16 실제 기존 startup 스레드로 두 DB 자동 백업 및 같은 날 재실행 중복 없음, 원본과 사본 내용·revision 대조. 기존 폴더 이미지 회귀 10/10 (기존 journal 실패/재시도 및 결제 역전 포함, 라이선스 중간 회수 시험은 별도), 이미지 CAS 1/1, 자동백업 결과/접수 DB 백업 회귀 2/2. 총 이번 정확 소스 19/19. 첫 컴파일에서 worker 분리 과정의 시그니처 누락은 보완하고 재컴파일 후 통과. 실제 Windows/CI, W13 실제 검토 대상 회신 승인·W15 기존 학습 잔여·W18 CLI, W12 회수 중간 journal 및 그 외 위의 잔여 경계 계속. 운영 DB/실제 키/배포 미변경.

## 2026-12-24 09:55 KST 추가 합성 검증
- W13: 실제 신규 접수 두 건(동일 수취인·주소·전화번호, 다른 주문 ID) 각각 견적→확정→입금안내→전체입금→출고→기존 송장 XLSX 출력. 실제 스캐너로 동일 수취인 회신 1행을 읽어 1건 보류/0건 반영 및 AMBIGUOUS_TARGET 알림 발생, 기존 두 주문/배송 건 불변. 제한 중 실제 알림의 replyId/row로 review API 조회 및 정확한 두 후보 선택 가능, 같은 유효 승인 요청 거절 및 전체 DB snapshot 불변. 재인증 후 승인으로 선택한 한 건만 송장번호 000099990001·발생운임 5,100 적용(청구 운임 불변), 나머지 전체 배송 건 및 기존 회신 원본/파일 보존. 새 정정 이력 1건, 기존 행 해결 상태 조회 및 중복 승인 거절·재조회. 실제 Windows 알림 포인터/창은 미검증.
- W12: 기존 실제 완납 후 생성된 보관 미완료 알림의 재시도에서 테스트 격리 권한만 정확히 회수(실제 임시 파일 검증·plannedDestination journal 커밋 직후, 최종 destination 커밋 전). 실제 작업 실패 후 동일 원본과 검증된 게시 사본의 바이트, pending 및 tempReady/계획 경로 존재·최종 destination 미기록, 전체 업무 snapshot 불변. 제한 중 재시도 거절 후 재인증하여 동일 계획 경로로 보관 완료, 원본 제거/사본 유지 및 반복 호출 무변경. 새 파일 이동을 제한 중 자동 승인하지 않으며 production 코드에는 회수 테스트 hook이 포함되지 않음.
- 정확 c128 기반 현재 소스 Linux 일반 권한/UI 5/5, 격리 실제 gateway 1/1 (17.06초), 기존 공장 회신 18/18 및 폴더 이미지 10/10, 총 34/34. 공유 UI 127파일 오류 0(기존 advisory 2), state-layout 기존 권한 조건 2개, sizing 신규 0. Windows PC 두 대 오프라인으로 정확 Windows/Native CI, W15 기존 학습 잔여, W18 CLI, 실제 Windows 물리 조작 등 미검증 유지. 운영 데이터/실제 키/배포 변경 없음.

## 2026-12-24 15:44 KST Windows checkpoint
- Exact v9 (SHA256 dc1957f460307186a60162106595bf81a2e6af81f58065fc7fe506f430d928d9) was verified on Windows before the HDD move: license/UI 5/5, isolated actual native gateway 1/1 (19.71 s), factory reply 18/18, image inbox 12/12; total 36/36. The initial inherited developer-test environment caused invalid fixture binding; after removing BANDO_EGUI_/BANDO_HUB_ variables only in the child, the same binary passed. No operational DB use. Physical UI and exact Native CI remain pending.
- W15 source boundary: normal order commit precedes synchronize_learning; mark_pending is committed separately, then the contribution replacement/clear_pending commit is atomic. Startup recover_learning_in enumerates all tracked and previously confirmed orders, may summarize new inputs, apply a delta and reconcile approval revocations, then the worker requests fitting. It is NOT a narrow journal completion API. Restricted access must not invoke this broad path. Reauthentication currently resumes image reconciliation only; learning recovery after a restricted start/revocation remains an explicit gap. No blanket write exemption or new learning feature is authorized.
- W18: added an isolated Windows DEV child regression for the exact PreviewStore::recover_learning_records method used by --recover-preview-records, with a real validated backup, omitted historical record, license-denied unchanged DB, valid recovery, idempotent retry, preserved current source and unchanged business snapshot/backup bytes. Windows compile/test pending at this checkpoint. This does not claim a physical invocation of the command-line dialog.
- 15:49 KST exact Windows W18 regression passed 1/1 (nested DEV child 1/1, same test; do not double-count). Compile 5m58s using D:\Asterism\egui-app\target, test binary bando_hub_egui-a002a547d44a13c8.exe. Synthetic valid backup and restricted denial, successful restore and idempotence, current draft revision 41, business snapshot and original backup bytes verified. No production data. Existing v9 Windows learning pending/revocation/lifecycle tests also passed 3/3 (normal ledger, not license A/B). W15 reauth recovery connection remains to be checked; actual CLI dialog not exercised.

## 2026-12-24 17:50 KST Windows W15 checkpoint
- Startup and false-to-true reauthentication now request the same existing local learning recovery worker. One request per valid grant generation; the queued newer grant cannot revive the in-flight old permit. Only the authenticated writer may open or publish learning data. No pending-ID write exception, new journal, approval feature, or operating DB access.
- Exact isolated Windows native test exercised the original-order analysis through the normal reception service, durable accepted source, native confirmation and sealed learning state. The existing synchronize_learning callback was intentionally interrupted after committing pending. Restricted recovery request rejected; original fingerprint/fact count/proof and business snapshot unchanged. Another grant was revoked from inside the actual recovery summary and could not publish; reauthentication resumed once, duplicate same-generation request rejected, pending 1 -> 0, sealed facts and original business state unchanged. Initial test failed because the fixture omitted client-match evidence; the corrected full path passed (25.04 s), not a bypass.
- Latest Windows binary: native isolated 1/1; ordinary license/UI 5/5, existing pending/revocation/lifecycle 3/3, W18 valid backup recovery 1/1 (nested child not counted twice). Shared UI compile contracts 117 files/0 failures and placement 116 files/0 violations; design API inventory reports advisories. Earlier 36/36 v9 regression evidence retained above; no duplication of pass count.
- Exact main Native CI and security results pending; W06 physical OS clipboard, W08 actual quick-driver pop-up, W10 physical active inline editor, W18 physical CLI dialog and R07 live official-address refresh/physical window remain explicitly unverified. No release, real license keys, public endpoint, or operating DB changes.
## 2026-12-24 18:03 KST exact CI correction
- In 9cc89739e Native CI 51549490001, state-layout job 159317737014 detected four forbidden middle dots in two license denial messages. Both unused-code jobs (159317737519 Windows, 159317737668 Ubuntu) reported the same Windows test-only Client::status helper as unused outside its test build. Replaced the middle dots with ordinary commas; compiled the helper only under its actual Windows test consumer. No gate suppression or policy change.
- Local exact middle-dot check 283 files / 0 violations; final Windows license unit/UI 7/7 (two explicit isolated jobs excluded), isolated native gateway 1/1 (26.10 s), review panel 34/34. Separate QA test-only commit eb5155ed2 passed backend 9/9. Prior native compile and interaction CI jobs still running at this point; final exact Native CI must establish green.
- Security 51549489549 RustSec four groups pass, Python job 159317734611 still fails on existing Pillow 13.0.0 CVE-2026-137940; gitleaks 51549489757 passed. No waivers or release.

## 2026-12-24 19:50 KST exact CI result
- Source 49ec3f30cda2913a1c3135374b7d84d82d166d91, Native [51551416775](https://github.com/ThunderstrikerAsterism/7f3c9a82e6d14b50/actions/runs/51551416775): 12 success, optional integration-release-build skipped; previously failed layout and both unused-code jobs now pass. RustSec four groups in 51551416678 pass; Python job 159324149314 confirms Pillow 13.0.0 CVE-2026-137940; XLSX-resource skipped. Gitleaks 51551416710 passes. No deployment waiver. Earlier physical UI/live API exclusions remain. LIC-04 VERIFIED at source/CI evidence; LIC-05 begins.
