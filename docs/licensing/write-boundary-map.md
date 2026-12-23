# LIC-01: 라이선스 적용 경계 및 최초 구현 계약

- 기준: main `cffedb40c4275807e459a609420055fca65395c0`, 2026-12-24 KST.
- 상위 설계: [업무추적표](work-tracker.md)의 LP-01~08, LT-01~05. 기능 추가/삭제 및 운영 제한 활성화는 이 단계에 포함하지 않는다.
- 근거: 현재 Windows egui의 LocalGateway, 운영 v2 SQLite, 별도 접수/학습 SQLite, 파일 작업 및 시작/백그라운드 경로. 개발용 HTTP 모드는 release에서 거부한다(`gateway.rs:1609`). 구 Tauri 실행 경로를 신판 사용자 기능으로 세지 않는다.

## A. 실제 호출 경로와 권한 분류

| ID | 최초 발생 / 실제 생산 진입점 | 저장 또는 출력 | 만료·정지·유예 종료 상태 |
|---|---|---|---|
| W01 | 상품·브랜드·분류·별칭·가격표 관리: `product_manager.rs:841,2783`→`gateway.rs:793` | `patch_product_v2`, 운영 SQLite CAS(상품/설정) | 금지 |
| W02 | 모델군 관리→`gateway.rs:748` | `patch_model_groups_v2` | 금지 |
| W03 | 거래처 상세/수정→`gateway.rs:725`→`client_master.rs:69`; Excel/주소 검수 반영→:154 | 운영 거래처 writer / revision 검사 | 금지. 조회 및 원본 내보내기 허용 |
| W04 | 판매경로·사업자·출고지·계좌·자동문구 등 설정→`gateway.rs:738,742,744`→`settings_store.rs:341,453,495` | `patch`(:272 connection), 계좌·출고지 이전 writer | 금지 |
| W05 | 운임관리→`gateway.rs:908` | `update_v2_entity_if_changed`, 기존 shipping rule | 금지 |
| W06 | 접수/제작/입금/배송 등 UI→`main.rs:11294,11385`→`gateway.rs:983` | action allowlist → `update_v2_snapshot/update_v2_shipment_snapshot`(:1250 이후), 확인/취소/재배치/운임/재통지/복사기록/확정주문 수정 | 금지; 기존 문구의 조회·복사는 읽기와 분리 |
| W07 | 배송목록/Excel 업무상태 변경→`gateway.rs:818`→`excel_service.rs:202` | reducer, `write_v2_snapshot` | 금지(발생운임, 회송, 배송완료, 이력 삭제 등) |
| W08 | 퀵 기사 연락처·사용자 메모→`gateway.rs:830,833`→`order_history_memo.rs:14,72` | scoped shipment SQLite write | 금지 |
| W09 | 상품/거래처 Excel 가져오기→`gateway.rs:870` / `client_master.rs:154` | `patch_product_v2` / client workbook writer; 기존 파일 검증 | 반영 금지(조회·기존 파일 열기는 허용) |
| W10 | 직접입력/발주서 원문/분석결과/수정/삭제→`main.rs:2416,2456`→`source_autosave.rs`→`gateway.rs:1334,1337`→`preview_store.rs:994,1006` | 별도 접수 SQLite, 이미지 staging/삭제 journal | 신규 또는 수정/삭제 금지; 기존 미확정 원문 읽기 허용. 제한 상태 전환 시 미저장 원문을 조용히 버리지 않음 |
| W11 | OCR 및 정정 수집→`source_autosave.rs:298,338,362`→`preview_store.rs:1119,1155,1227,1249` | 학습 DB insert/update | 신규 업무 정정/학습 수집 금지; 완료된 합법적 쓰기의 제한적 정합성 회복만 분리 |
| W12 | 이미지 폴더 접수/반환/결제 후 보관→`folder_image_inbox.rs:298,350,535`, :660/739 자동복구·재시도 | journal 및 원본 파일 이동/보관 | 신규 접수·반환·업무 상태 변경 금지. 이미 커밋한 원본 보전용 journal 완료는 범위 고정, 재처리 시 새 업무 생성 금지 |
| W13 | 공장 회신 자동감지→`main.rs:12692`→`factory_reply_inbox.rs:398`, 알림 승인→:215 | `open_db`(:22) → 회신/업무 변경 및 원본 보관 | 신규 회신 수집·승인 금지; 기존 회신 조회 허용 |
| W14 | 알림센터→`notification_center.rs:16,84,113` | Read/Dismiss는 상태기록 write, RetryImage/ApproveReply는 W12/13 | 기존 조회 허용. 신규 승인/재시도 금지, 읽음/닫기는 업무 상태를 바꾸지 않는 화면 편의 상태로 분리 |
| W15 | 학습 동기화·재학습→`gateway.rs:1294,1312,1624`→`preview_store.rs:1431,1565,2372,2463`, `recognition_learning_store.rs` | 기존 확정·정정 근거로 별도 학습 ledger 변경 | 신규 학습 승인/업무 변화 금지. 기존 커밋 잔여 journal만 수습; merge/학습 자동 실행은 보류 |
| W16 | DB 복원: `settings_store.rs:385`→`open_restore_connection`→`restore_backup_preserving_image_jobs` | exclusive 업무 DB 교체 | 데이터 수정이므로 금지; 백업 파일 목록/생성 허용 |
| W17 | 초기 설치/업그레이드 `main.rs:13444,13485`→`first_install.rs:84`, `business_state.rs:953,968`, `product_images.rs:239` | 새 DB 또는 기존 DB schema/레거시 경로/색상/사진 이관 | 첫 설치용 빈 DB만 준비 가능. 기존 데이터 조회에 필요한 호환성 보완과 업무 변경 구분; 제한 중 임의 업무 설정 이관 금지. 최초 등록 후 승인된 기존 일회성 이관 수행 |
| W18 | `--recover-preview-records`→`main.rs:13467`→`preview_store.rs:459` | 정정/접수 감사 DB 복구 | 복원형 쓰기, 일반 읽기 권한으로 우회 금지 |
| R01 | 관리/접수/이력/일일결산/송장 목록→`gateway.rs:689~717,774,1365`; `business_state.rs:1106~1138` | RO projection / pure rules | 허용. 신규 분석/업무 조작은 별도 W10 |
| R02 | 수동 백업 `settings_store.rs:385` 및 자동 `business_state.rs:1029`, `preview_store.rs:1638` | `backup_service::manual_backup/automatic_backup_if_needed`는 원본 Connection에서 사본 생성 | 허용. 현재 RW 권한에 묶인 source를 RO backup 경로로 분리해야 함 |
| R03 | 상품·거래처 Excel 내보내기 `gateway.rs:849`, `client_master.rs:129`, `excel_service.rs:130,138` | 기존 데이터→파일 저장 | 허용. 기존 업무 필드 불변 검증 |
| R04 | Excel 송장 작성 `gateway.rs:838`→`excel_service.rs:156`→`output/export_history.rs:finalize` → `storage.rs:106` | 파일+exports 기록뿐 아니라 queue status=EXPORTED, exportId/exportedAt, workflow event | **혼합 경로**. 단순 기존 정보 사본은 허용, 업무 상태 전이 금지. LIC-04에서 읽기 전용 내보내기와 업무 실행 분리 검증; 기존 운용 버튼의 의미/화면 변경은 필요시 사용자 확인 |
| R05 | 저장한 Excel/폴더 열기→`gateway.rs:841,844,855`, `excel_service.rs:277~287` | 기존 파일 조회 | 허용 |
| R06 | Excel 집계 복구 worker→`excel_aggregate.rs:run,321,335`→`factory_reply_inbox::open_db` | 기존 exports 기반 파생 파일·job 상태 | 기존 이미 확정된 export의 제한된 파일 재생성만 허용; 신규 송장/업무 전이 금지 |
| R07 | 주소/공휴일 데이터 업데이트 `address_service.rs:1540,1559`, `holiday_calendar.rs` 초기화; `window_state.rs` | 외부 공개 기초자료 캐시/앱 로컬 UI 표시 환경 | 허용. 거래처 주소 적용은 W03; 업무 DB 수정 금지 |

### 현재 구조에서 단순 차단이 실패하는 이유
- `business_state.rs:263~309`의 실제 운영 DB open은 read/write path, schema, restore exclusive lock을 검증한다. :883의 write path는 테스트/정상 설치 경로 권한만 확인하고 :915 UI probe는 250ms 캐시다. 라이선스 권한이 아니다.
- 운영 DB RW를 통째로 막으면 수동·자동 백업도 막힌다. 반대로 그곳만 막으면 preview_store 및 이미지·학습 파일, CLI 복구, background 작업이 남는다.
- 업무 버튼만 숨기면 이미 예약된 작업/비동기 요청 또는 다른 진입점이 저장할 수 있다. 모든 W 계열은 실제 writer 이전·transaction 직전 검증; 사용자 요청과 비동기 작업의 proof epoch/정지/만료를 다시 확인한다. 정해진 트랜잭션은 원자적으로 마치고 재시도는 새 권한 확인, 미완료 파일은 기존 저널 정합성 수습만 허용한다.
- R 계열은 운영 DB를 RO/query_only로 유지하고, 업무 DB 쓰기를 필요로 하는 혼합 경로는 목적별 좁은 권한과 before/after 필드 검사를 따로 마련한다. 일반 쓰기 허용으로 우회하지 않는다.
- GUI 버튼 상태는 친절한 안내용이고 실제 권한의 증거가 아님. 차단 사유를 명시하되 서버 접속 실패 자체와 만료/회수를 구별한다. 초기 사용 제한은 LIC-07 테스트 및 배포에서만 활성화한다.

## B. 최초 서버·클라이언트 계약(승인된 13개 정책의 기술적 실현)

서버는 ERP 데이터와 분리된 신규 SQLite 및 프로세스. 고객사 식별자, 모듈(기본/연동), 유효기간/출처, 상태, 허용 PC 수, 장치 ID/공개키 및 상태, 일회용 토큰 해시와 사용 이력, 인증 이벤트만 기록. 결제 API·PG 계약·쇼핑몰 기능은 구현하지 않는다. 서버 키는 별도 보호 저장소, 앱에는 공개키만. 테스트 키/DB와 운영 키/DB를 분리한다. 공개 릴리스에 고객사 키/서버 서명키/ngrok 토큰 없음.

| 계약 | 요청/응답 및 검증 |
|---|---|
| 서버 상태 | 고객사 entitlement(module/source/validUntil/status), 장치(publicKey/status), 등록키(digest, customer, consumed/expiry), 인증 이벤트. 등록·정원 확인·토큰 소진을 하나의 SQLite transaction으로. 취소/만료/분리된 모듈은 유효 기한 밖으로 발급 안 함. 고객사 간 스코프 분리. |
| 최초 등록 | 각 장치 생성 키로 소유 증명, 고객사별 일회용 등록키(충분한 CSPRNG entropy) 제시. 무효·재사용·정원 초과·만료는 실패/DB 불변. 응답 유실로 재요청할 때 동일 장치 신원임을 검증한 경우만 등록 결과 복구; 다른 장치 재사용 금지. |
| 자동 갱신 | 장치 개인키로 서버의 짧은 수명·1회성 challenge(작업/장치/버전/nonce에 바인딩)를 서명. 서버 활성 고객사·모듈/장치·기한 확인. 재생 공격 거부. 등록키 재입력 없음. |
| 서명된 grant | 프로토콜 버전, 서버 key ID, 고객사 ID, device ID와 공개키 digest, 모듈과 유효기한, 발급시각/유효종료시각, 고유 ID를 명확한 바이트 형식으로 서명. 검증은 서명 먼저, 모든 필드와 장치 일치, 유효기한, 버전 확인. 오프라인 허용 한도=마지막 서버 발급 시각 + 7일 및 기본 이용권 종료 중 빠른 시점. 온라인 회수/정지는 검증된 서버 거절로 즉시 반영(네트워크 장애와 구분; 임의 응답으로 회수 금지). |
| 로컬 상태 | 보호된 장치키·마지막 발급 grant를 ERP DB와 별도 저장. 앱 재시작/시간 되돌리기로 기간 연장 불가: 마지막 신뢰 서버 시각/최대 관찰 시각을 로컬 보호 저장소에서 검증. 저장소 유실 및 장치키 불일치 시 재인증. Windows 정상 부품 교체 허용, 키 유실/새 장치는 관리자 교체. |
| 접속 | 초기 서버는 소유자 PC loopback만 bind, ngrok HTTPS는 LIC-06부터 연결. 별도 admin 인터페이스(공개 tunnel에서 admin 접근 금지). 공개 endpoint 설정은 서버 서명/고정 신뢰키 및 검증된 마지막 주소 사용; 주소와 키 로테이션 분리. TLS 검증 유지. 인증 서버는 이미 설치된 ngrok 3.39.11의 기존 설치본 사용 가능; 기존 RPG 터널과 설정 미변경. |
| 권한 반환 | 앱에 `writeAllowed`/scope와 사유/유효기간을 전달하는 단일 로컬 판단; 신판 실행하더라도 실패 시 앱 종료가 아니라 R01~07 조회·사본 경로 제공. 실제 업무 쓰기는 중앙 경계 + 직접 경로에서 검증, 테스트 전용 override는 실제 공개 release에 포함하지 않음. |

## C. 단계 검증 및 남은 의사결정
- LP01~08/LT01~05 → LA01~10 연결은 [업무추적표](work-tracker.md) 유지. 위 W01~18, R01~07은 LIC-04에서 실제 합성 DB/파일/GUI A/B로 검증할 후보 전부를 기록한 초기 생성/소비 목록(세부 action 분기 포함). 소스 대조 자체를 런타임 검증 합격으로 집계하지 않는다.
- 백업은 실제 운영 원본을 RO에서 복제하고 원본 bytes/데이터 불변, 복원 차단을 함께 확인. 예외 권한을 쓰기 경로 공통 허가로 사용하지 않음.
- 기존 송장 파일 출력의 업무 전이(R04)는 확인된 혼합 기능. 제한 상태에서 기존 정보 파일 사본 허용과 업무 전이 금지를 분리하여 LIC-04에서 검증. UI에 별도 출고/업무 기능 추가하지 않으며 사용자 선택 필요한 동작은 그 단계 전에 확인.
- 고객사용 관리자 UI/개발자 override는 LIC-05, 실제 ngrok 연결·서버 이전은 LIC-06, 반도 실장치 사전등록 및 배포 제한 활성화는 LIC-07. 현재 운영 DB/서버/터널/실사용 제한 변경 없음.
