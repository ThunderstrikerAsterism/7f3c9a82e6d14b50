# 별무리 라이선스 인증 시스템 — 업무추적표

- 최초 작성: 2026-12-23 KST
- 설계 기준: 2026-12-23 별무리 라이선스 설계 인터뷰(정책 8/8, 기술 5/5 사용자 선택 완료)
- 최초 소스 기준: `a75d67f79d9939d5edde68050991109435131cd1` (main)
- Current: **LIC-01 VERIFIED / LIC-02 VERIFIED / LIC-03 VERIFIED / LIC-04 VERIFIED / LIC-05 IN_PROGRESS**. No production enforcement, key issuance, public tunnel, or release yet.
- 최초 목표: 반도 사용 환경에서 별도 직원 등록 없이 정상 업무를 유지하면서, 신규 배포판의 무단 복제·이용권 미보유 사용을 제한한다. 향후 Cafe24 및 다른 플랫폼에 설치·결제 경로를 추가할 수 있는 독립적인 인증 구조를 만든다.

## 1. 확정 정책 (변경은 별도 사용자 승인 필요)

| ID | 사용자 확정 사항 | 구현·검증에 적용할 기준 |
|---|---|---|
| LP-01 | 고객사 단위 라이선스 + 허용 PC 수 관리 | 고객사를 기준으로 이용권을 관리. 개발자 관리자가 허용 수를 조절할 수 있으며 등록·교체의 동시 요청도 제한을 넘지 못한다. |
| LP-02 | 반도 예외 선등록 | 기존 사용자만 별도 직원 등록 과정 없이 적용. 개별 장치에 안전하게 귀속하는 초기 등록 수단은 상세 설계에서 결정한다. 공용 배포판에 반도 전용 등록키·인증값·예외 코드 또는 재사용 가능한 비밀을 포함하지 않는다. 공개 판매 후에도 이미 발급된 반도 이용권은 유지한다. |
| LP-03 | 고객사 관리자 PC 교체 + 개발자 관리자 권한 | 고객사 관리자가 자기 장치를 교체할 수 있고 개발자가 허용 수 변경·해제 가능. 다른 고객사 제어 불가. 오프라인 장치의 기존 서명 인증 유효기간 경계는 LP-04에 따른다. |
| LP-04 | 하루 1회 자동 갱신 + 최대 7일 오프라인 | 유효한 서버 인증을 받은 장치의 연결 장애 시 마지막 유효 인증 기준 최대 7일. 인증 요청 실패와 서버가 명시적으로 이용권을 정지한 경우는 구분. 재시작·오류 반복 때문에 기간이 연장되지 않으며 알려진 이용권 만료를 무시하지 않는다. |
| LP-05 | 만료, 정지, 유예 종료 후 조회·백업·내보내기 허용 / 신규·수정 제한 | 기존 정보 열람 및 사용자 데이터 반출 보장. 주문·상품·설정 등 새로운 업무 데이터와 기존 업무 상태 변경은 차단. 화면 버튼만 막지 말고 실제 저장 진입점에서 보장. 내보내기의 필수 생성 이력 등은 업무 상태 변경과 분리 검증. |
| LP-06 | Cafe24 초기 출시 및 독립형 직접판매 | Cafe24 구매 시 별무리 이용권 연동, 독립 고객 별도 직접 판매. 고객사·기본 기능·플랫폼 연동 모듈·결제 출처·이용기간을 구분한다. OAuth/쇼핑몰 API 연결 권한은 라이선스와 별도. 쿠팡·네이버의 실제 연동/결제 기능은 최초 범위에 없음. |
| LP-07 | 신규판부터 적용, 구버전 업데이트 자율 | 구버전을 강제 차단하거나 기존 고객 DB를 잠그지 않는다. 신규 인증판의 배포 시작 시점에 제한 활성화. |
| LP-08 | 초기 자체 PC 서버, 추후 이전 가능 | 인증 DB·서명키·서비스 설정을 별도로 관리하고 안전하게 이전/복구. 호스트가 바뀌어도 이용권과 장치 등록이 보존되어야 한다. ERP 주문·주소·연락처 등 업무 데이터는 인증 서버로 보내지 않는다. |

## 2. 확정 기술 결정

| ID | 결정 | 구현·검증 기준 |
|---|---|---|
| LT-01 | 고객사별 일회용 등록키 + 자동 인증 | 허용 PC마다 개별 일회용 키로 등록. 만료·사용 완료·재사용·다른 고객사 키 검사. 등록 이후 수동 입력 없이 인증 갱신. |
| LT-02 | 장치별 키 + 정상 부품 교체 허용 | 장치에서 생성한 키를 Windows 보호 저장소에 보관, 가능한 경우 비내보내기 키/TPM 활용. 서버 서명된 기간 제한 인증을 장치키와 결합. RAM 등 정상 부품 교체로 잠금 금지, 장치키 유실/새 PC는 재등록. 단순 HW ID 또는 복사 가능한 설정만으로 인증하지 않는다. 구체 알고리즘/저장 API는 현행 의존성 및 위협 모델을 조사한 다음 확정. |
| LT-03 | ngrok 고정 HTTPS 주소 + 개발자 PC 서버 | 초기 도메인 구매·Cloudflare 불필요. 인증 주소/호스트 교체 가능한 구성 및 검증된 신뢰 경계. 관리자 경로는 공개 인증 경로와 분리. 서버/서명키/등록 DB의 백업·복원과 이관 시험. 무료 요금 한도·상업 이용 조건은 운영 전 공식 기준 재확인. |
| LT-04 | 직접 결제일 통합 + 플랫폼 실제 이용기간 분리 | 기본 이용권과 모듈별 권한, 직접·플랫폼 결제 원천/실제 이용기간을 별도 저장. 직접 확장 시 잔여기간에 맞춘 일할 계산을 지원할 수 있게 하고 중복 결제 금지. 플랫폼 결제·일할 처리·환불은 제휴 정책 확인 전 실제 구현/과금 금지. 예시 3만원/2만원/5만원은 확정 가격 아님. |
| LT-05 | 테스트 DB 검증 후 반도 배포와 동시에 제한 활성화 | 최소 등록·갱신·오프라인·정지·만료·교체·복구·데이터 반출·복제 방지 테스트 및 CI. 배포 전 오류 시 제한을 적용하지 않고 원인 해결; 구버전 백업/복구 절차 검증. 운영 배포는 사용자의 별도 배포 결정 후에만 진행. |

## 3. 최초 구현 범위 및 제외 범위

포함: 인증 서버/API와 별도 라이선스 저장소, 고객사·장치·이용권 정책의 단일 판단, 안전한 등록·갱신·오프라인 인증, 기존 앱 업무 쓰기 제한 및 읽기/반출 보장, 개발자/고객사 관리자 기능, ngrok 연결·백업·이전, 반도 초기 등록 및 테스트 배포 준비. 기본 기능과 연동 모듈의 권한을 분리할 수 있는 최소 데이터 모델은 포함한다.

제외: Cafe24/네이버/쿠팡의 실제 주문·송장/API 연동, 실제 결제·정산/환불/일할 청구 처리, 가격 확정, 공개 앱스토어 출시, 도메인 구매, 상용 클라우드 전환, 기존 ERP 기능·UI의 개선 또는 재설계, 구버전 강제 업데이트나 차단, 임의 고객 데이터 이관. 이 범위는 별도 요청·승인 전 착수하지 않는다. 기존 테스트를 대체하거나 CI/보안 검사를 약화하지 않는다.

## 4. 단계별 추적표

상태: `PENDING`(미착수) / `IN_PROGRESS` / `BLOCKED`(차단) / `VERIFIED`(증빙 포함 검증) / `DEFERRED`(별도 승인 대기). 단계 진행 시 파일·함수·작업 SHA·실행 결과·미검증 범위를 기록한다. 후속 단계의 성공으로 앞 단계가 자동 합격하지 않는다.

| 단계 | 목표 | 선행 | 완료 판정 | 상태 |
|---|---|---|---|---|
| LIC-01 | 실제 앱 실행·업무 생성·쓰기/읽기 경로 인벤토리, 상세 인증 설계 및 최소 인터페이스 확정 | 승인 정책 13개 | 현재 egui 실제 호출 경로와 승인 요구 1:1 대조표, 차단/허용 목록, 오류·비동기·보안 경계, 초기 배포·이전 계획, 테스트 목록. 미확정 항목은 질문/보류로 남김 | VERIFIED (정적 경계 25개 분류·계약 문서; 런타임 검증은 LIC-04) |
| LIC-02 | 인증 서버 및 독립 SQLite/보호된 서명키, 고객사·PC·이용권 발급/갱신/정지 | LIC-01 | 실제 서버와 테스트 클라이언트, 등록 경쟁조건/토큰 위조·재사용·고객사 격리 테스트, 백업/복원, 실제 운영 개인정보 미사용 | VERIFIED (c475120b5; local & CI 10/10; Native 843/843, RustSec server & gitleaks PASS) |
| LIC-03 | 신규 앱 등록, Windows 장치키, 인증 상태 관리, 하루 1회 갱신·오프라인 7일 | LIC-02 | 정상/오류/시각 변조/인증서 복제/부품 교체/재시작 검증, UI 스레드 비차단, signed grant 검증 | VERIFIED (c128956e6; Native 51385715959, client 3/3, RustSec Rust 4/4, gitleaks PASS) |
| LIC-04 | 라이선스 상태를 실제 업무의 허용/제한 경계에 연결 | LIC-03 | 최초 UI 발생→공용 Rust 저장 경계→DB A/B까지 확인. 유효 인증 시 기존 업무 동일, 정지/만료 시 새 업무·수정 불가, 기존 조회·백업·내보내기 정상. 백그라운드 쓰기와 우회 경로 검사 | VERIFIED (exact Native CI; physical and deployment limits documented) |
| LIC-05 | 관리자 기능 및 고객사 PC 직접 교체, 개발자 제어 | LIC-02~04 | 서버 관리자 권한 분리, 고객사 자기 PC 교체·허용 수 제한·폐기, 시간 경계 및 장치 상태 갱신, 승인한 최소 UI 실제 사용 검증 | IN_PROGRESS |
| LIC-06 | ngrok 운영 및 장애·이전·복구 종합 시험 | LIC-02~05 | 고정 주소에서 테스트 요청, 서버 종료/재시작/주소 전환, 백업 복원 후 기존 인증 지속, 키 비밀/관리자 접근격리/실패 처리 검증. 실제 공개 서버 노출은 별도 승인 및 점검 | IN_PROGRESS (합성 호스트 전환, 외부 HTTPS/운영 미검증) |
| LIC-07 | 반도 선등록 및 신규판 배포 준비 | LIC-01~06 | 운영 데이터와 분리한 테스트 DB의 전체 경로·실화면·CI, 패키지 비밀검사, 기존 데이터 복원 및 0.8.3 호환 기록, 배포 후보 SHA; 사용자 배포 승인 후 제한 동시 활성화 | PENDING |
| FUT-01 | Cafe24 구매/구독·해지/기간·환불 연동 | 제휴 조건 별도 확인 및 승인 | 인증 모델과 계약 일치. 초기 배포와 독립 | DEFERRED |
| FUT-02 | 다른 플랫폼·직접 결제 확장 | 별도 승인 | 결제 원천·잔여기간 유지, 기본권·모듈 중복 과금 금지 | DEFERRED |

## 5. LIC-01 초기 소스 지도 (첫 조사, 후보 확인 수준)

최신 main 기준으로 연결 가능한 진입점 목록을 기록한다. 이 목록만으로 보안 적용 완료 또는 전체 경로 확인으로 간주하지 않는다. 다음 단계에서 실제 호출·공통 쓰기/파일 작업·백그라운드·GUI 외 실행 경로까지 신원을 대조한다.

| 현재 파일/진입점 | 분류 | 남은 검증 및 주의 |
|---|---|---|
| `egui-app/src/main.rs`, `gateway.rs` | 실행 초기화, 사용자 UI와 서비스 경계 | 실제 실행 초기화·업무 접근 시 점검 위치 및 인증 장애 비동기 처리 확인 |
| `gateway.rs:725` mutate_client_master; :738 patch_settings; :748 patch_model_groups; :793 mutate_product; :908 mutate_shipping | 거래처·설정·상품·배송 그룹 변경 | 정상 라이선스·제한 상태에서 각 실제 저장 경로, 원자적 실패 및 DB 불변 검증 |
| `gateway.rs:818` mutate_excel_workflow; :838 export_excel | 엑셀 업무 반영/출력 | 기존 조회·내보내기와 실제 업무 상태 변경 구분; 기존 기록 반출은 제한하지 않음 |
| `gateway.rs:830` save_quick_driver_phone; :833 save_shipment_management_memo; :983 mutate_workflow | 배송·주문 단계·운임·메모·입금·확정·송장 업무 변경 | 허용된 조작 및 후속 실제 저장 경계까지 조사. UI만 막거나 내부 기능을 새 기능으로 가정 금지 |
| `gateway.rs:1334` save_working_source; :1337 save_working_source_with_images; `preview_store.rs:994–1011` | 미확정 접수/분석 자료 저장, 자동 저장·파일 | 신규 업무 생성 제한, 기존 미확정 데이터 조회·반출 보존, 오류 시 이미 저장한 입력을 삭제하지 않음 |
| `business_state.rs`, `settings_store.rs`, `crates/bando-data-access` | DB 권한·읽기·쓰기·백업·설정·복원 | 공통 저장/파일 경계, 초기화/마이그레이션/백업, 직접 호출, 운영 데이터 보호를 조사. 조회·백업 허용, 복원은 변경 성격으로 별도 확인 |
| `egui-app/packaging`, 배포 scripts 및 기존 CI | 패키징·배포·검증 | 기존 운영 규칙과 동일, 인증 키의 비밀 포함 금지, 복구/테스트 DB 구분, 정식 배포 전 정확 SHA 검증 |


**LIC-01 조사 결과:** [실제 쓰기/조회 경계 및 서버·클라이언트 계약](write-boundary-map.md). 위 최초 후보 목록을 상세화했으며, 이 결과를 LIC-04 실제 경로 검증 기준으로 사용한다.

## 6. 필수 인수검증 (초기 목표 이탈 방지)

| 검증 ID | 시나리오 | 기대 결과 | 담당 단계 |
|---|---|---|---|
| LA-01 | 고객사 생성, 등록키 정상/중복/틀린 고객사/허용 PC 초과/동시 등록 | 할당된 장치만 등록, 동일 키 재사용 불가 | 02–03 |
| LA-02 | 정상 자동 인증 및 앱 재시작 | 별도 키 재입력 없이 업무 가능, 하루 1회 갱신 | 03 |
| LA-03 | 인증서/설정 복사, 변조·위조·만료 증명 | 다른 장치·위조/만료 증명으로 접근 불가, 오류 메시지 | 02–03 |
| LA-04 | 연결 장애 7일 경계, 재시작·오류 반복·시각 역행, 유효기간 경계 | 승인 범위까지만 유지, 기간 리셋 및 조용한 우회 없음 | 03–06 |
| LA-05 | 명시 정지·만료·장치해제와 복구 | 온라인에서 상태 반영, 오프라인 grant의 제한된 잔여기간 명시, 계정 재인증 정상 | 03–05 |
| LA-06 | 새 주문/상품/거래처/설정·수정/단계 변경 vs 기존 조회·백업·내보내기 | 차단 경계에서 DB 불변, 기존 데이터 조회·반출은 실제 성공, 정상 라이선스 전/후 업무 결과 동일 | 04 |
| LA-07 | 고객사 장치 교체, 개발자 강제 해제, 정상 부품 교체/키 유실 | 허용 PC 초과 없음, 고객사 관리자 영역 분리, 정상 교체 허용, 키 유실 시 재등록 | 03–05 |
| LA-08 | 서버 중단, 정상 재개, 인증 DB/키 백업→복원, 호스트 변경 | 기간 내 업무 지속, 정상 갱신 복구, 고객사·기존 장치 유지 | 06 |
| LA-09 | 반도 예외 선등록 테스트, 공개 ZIP/EXE 검사 | 반도 직원에게 별도 등록 요구 없이 유효 장치 인증, 다른 장치 또는 공용 배포 복제는 무효. 키·예외·서버 관리자 비밀 없음 | 07 |
| LA-10 | 기존 기능/DB 보존 및 최초 인증판 복구 | 0.8.3 구버전 강제 변경 없음, 기존 업무 정상, 신규 제한판 실패 시 검증된 백업/복구, 운영 데이터 무손상 | 04–07 |

현행 앱 실조작 기본 1920×1080 및 필요한 좁은 화면, 합성 테스트 DB에서 실제 UI의 초기 발생 경로를 따라 실행한다. 코드 단독/규칙 단위 테스트/로컬 SQLite/정확 SHA Native CI/실물 Windows UI/패키지 검증을 구분한다. 미실행 항목을 합격으로 표시하지 않는다. CI 통과만으로 배포 가능 판단 금지.

## 7. 변경 통제 및 작업 일지

- 매 단계 착수·완료 전 최신 main, AGENTS.md, 이 추적표와 스코프를 비교. 구현 전 최초 발생 경로와 저장·조회/출력까지 확인. 임의 정책·UI·업무 기능 추가 금지.
- 승인된 최초 목표에 필요한 경계가 추가 발견되면 해당 단계 안에서 조사하고 근거를 적는다. 사용자 결정이 필요한 정책 변경은 흐름을 멈추고 한 번만 질문한다. 구현 수단은 보안 근거를 기록하여 확정하되 기능 범위를 넓히지 않는다.
- 새 의존성/키 관리/공개 네트워크/실제 데이터 활용은 보안·권한 위험을 명시, 정책 승인과 구현 완료를 혼동하지 않는다. 인증 서버 private key, 운영 고객 비밀, ngrok token은 저장소 또는 클라이언트 패키지에 포함 금지.
- 회귀는 설계 의도가 분명한 실제 기능 연결에 최소 단위로 작성해 기존 CI에 통합한다. 검증 사례는 해당 초기 생성 경로, 실제 입력과 결과, 부정 사례 및 데이터 보존을 포함한다.
- 표에는 다음 기록을 추가하며 이전 결정을 삭제하거나 슬쩍 변경하지 않는다: 날짜, 단계/요구 ID, 기준 SHA, 변경 파일/호출 경로, 기대/실제 결과, 로컬/CI/실화면 증거, 미확인/차단, 다음 단계. 설계 변경은 사용자 승인 원문/일시가 있는 별도 항목으로 남긴다.

| 일자(KST) | 단계 | 변경·증빙 | 결과 / 다음 |
|---|---|---|---|
| 2026-12-23 | 설계 / LIC-01 | 정책 8개 및 기술 5개 사용자 확정. 최초 main `a75d67f79d9939d5edde68050991109435131cd1`. 주요 gateway 쓰기 및 preview store 후보 진입점 읽기. | 추적표 작성 완료. 인증 구현·실 DB 변경·서버 구동 없음. 다음: 실제 경로 전수 지도 및 상세 인증 계약·허용/차단 규칙 작성. |
| 2026-12-24 | LIC-01 | 기준 main `cffedb40c4275807e459a609420055fca65395c0`. [실제 경계 및 계약](write-boundary-map.md), W01~18/R01~07 분류, 별도 접수 DB·백그라운드·CLI·백업/송장 혼합 경로 확인. | 정적 조사 VERIFIED; 제품 실행/회귀/배포 검증 미수행. 기존 데이터 사본과 업무 상태 전이 구분은 LIC-04에서 확인. 다음 LIC-02 별도 서버/합성 DB. |
| 2026-12-24 | LIC-02 | 독립 서버/SQLite/서명·challenge/장치 슬롯/일회용 등록키/회수/백업, [구현 기록](server-implementation.md). | 로컬 lifecycle 6/6 + 보호 저장소 4/4. 기존 Native CI/RustSec 대상 추가, 정확 SHA 결과 대기. 실제 서버·고객 키·ngrok 미가동. |
| 2026-12-24 | LIC-02 VERIFIED / LIC-03 start | c475120b53dfa1ab16487ac3e9bb535cc9ce5359; Windows Native CI 51368845252/158708113963, lifecycle 6/6 + ACL 4/4; full native 843 passed, 6 ignored. RustSec server 51368845183/158708112835; gitleaks 51368845177/158708111775 passed. | Existing unrelated Python OCR Pillow 13.0.0 CVE-2026-137940 failed; no waiver or deployment. Next: client device key, signed grant verification, registration/renewal, offline status. |

| 2026-12-24 | LIC-03 local checkpoint | Windows 장치 보호키·등록 UI·백그라운드 HTTP·서명 이용권·오프라인/시각·회수 저널·모듈 기간. 로컬 3/3 (실제 egui 포인터→localhost 포함). | [클라이언트 구현 기록](client-implementation.md). 정확한 Native/RustSec/gitleaks 대기. 실제 운영 제한·선등록·ngrok·배포 미적용. |

| 2026-12-24 | LIC-03 CI UI correction | 588e9b2fb: Native license tests 3/3, SQLite 843/843, RustSec server/client and gitleaks pass; shared UI 8 violations. | Existing common modal rows/status labels, stable rendered action rect; local 3/3 and static gates pass. Exact new CI pending. |

| 2026-12-24 17:50 KST | LIC-04 local Windows checkpoint | Base 4583840b3bb3c6682e53ea33230f7c464cf39aeb, updated [access evidence](access-implementation.md). W15 actual confirmed order / pending marker / revoke / one reauth recovery, W18 native backup restore. | Latest isolated 1/1, ordinary 5/5, ledger 3/3, W18 1/1, shared UI and placement 0 violations. Exact Native CI pending; no deployment or real credentials. LIC-05 remains next after CI. |

| 2026-12-24 19:50 KST | LIC-04 exact CI / LIC-05 start | 49ec3f30cda2913a1c3135374b7d84d82d166d91: Native 51551416775 success (12 success, 1 optional integration build skipped); RustSec four success, gitleaks success. | Existing Python OCR Pillow 13.0.0 CVE-2026-137940 still fails; no waiver/deployment. LIC-05 local operator inventory and atomic replacement first, customer-scoped authentication and actual UI remain open. |
| 2026-12-24 19:55 KST | LIC-05 local operator boundary | Existing local CLI only: list customers, per-customer devices, transactional device replacement + one-use registration key. Windows lifecycle 8/8, including real CLI and rollback on failed key INSERT. | Cross-customer, inactive and expired request refused; old PC online renewal denied; existing signed offline grant unchanged, replacement registration and reopened DB verified. Customer-admin credentials/scoped authorization and actual app UI remain pending, public HTTP admin route absent. No deployment. |
| 2026-12-24 21:50 KST | LIC-05 customer-admin server boundary | Local CLI creates/rotates/revokes customer-scoped credential; loopback HTTP derives company from credential; atomic replacement digest receipt, reserved PC slot, expired unused recovery; previous-schema reopen. Windows lifecycle 11/11. | Actual store+HTTP+CLI verified, no remote developer route/no production keys. Native customer-admin UI/client transient token handling and HTTPS/ngrok remain pending. |

| 2026-12-24 23:50 KST | LIC-05 recovery inventory | Previous 3bf814186 exact Native 51588490844 green, Rust 4/4 + secrets green, existing Pillow CVE remains. Customer scoped admin list adds recovery state and pending expiry only. Windows lifecycle 11/11 then strengthened admin 2/2. | Actual SQLite/HTTP, exact natural expiry, unused reissue and old token refusal. No UI/release; next native customer admin entry and transient token workflow, no extra policy. |
| 2026-12-25 01:55 KST | LIC-05 customer PC administration UI | Native registration / limited + settings entry, authenticated scoped inventory, actual dropdown and confirm/cancel; retained digest retry, consumed receipt cleared, replacement registration and old denial. Windows license client 3/3. | Exact source CI pending; headless 1920×1080 and active request at 1280×720, physical UI / actual settings-card click / external TLS not verified. No release or actual keys. |

| 2026-12-25 03:44 KST | LIC-05 correction / LIC-06 local cutover | Native 51629508336 exact state-layout failed 3 middle dots; corrected, local same gate 283 files/0 violations, license_client 3/3. [Host transfer](host-transfer-verification.md) new actual local HTTP/SQLite cutover 1/1, lifecycle 12/12 + storage 4/4. | Exact new CI pending; Rust4/secret pass at preceding SHA, existing Python Pillow CVE remains. Physical settings click and external HTTPS/ngrok remain unverified; no production/keys/deploy. |

| 2026-12-25 05:54 KST | LIC-05 copy correction / LIC-06 synthetic TLS | Exact 25bf060ad Native51646497406 and e9ae2e961 Native51648611760: 11 successful jobs, same direct UI prose failure; middle-dot gate passed. Replaced expiry sentence with existing labeled status row; shared UI 127 files/0 failures. Local synthetic HTTPS client 4/4: verified valid test CA/IP, untrusted CA, wrong host, redirect refusal, register/admin/list/reopen/renew/revocation denial. | Native CI now explicitly requires TLS regression; no new Rust dependency or system trust change. Exact new CI pending, prior Rust4/secret passed and Python Pillow CVE persists. External ngrok, physical screen, deployment remain unverified. |

| 2026-12-25 17:01 KST | LIC-07 local package security checkpoint | Release preflight now requires the tracked license-server Cargo.lock and the exact successful rust (crates/asterism-license-server) job. Packager tests 41/41, including missing/skipped/failed/wrong-SHA/wrong-attempt rejection. | No release, no production keys, no new build target. Licensed candidate configuration, synthetic registration/upgrade/restart and external endpoint remain pending. |

| 2026-12-25 18:34 KST | LIC-07 explicit licensed candidate guard | Exact 7434b0e38 Native 51759270446 12 success/1 optional skip, Rust4+secret success, Python 160010415083 failure/XLSX skip. New local `-Licensed` validates explicit process HTTPS endpoint/canonical 32-byte public key; same parser in client, explicit build marker remains restricted even with both settings missing; metadata public-key SHA256 only. Windows packager 44/44, app access 3/3 and configuration 1/1. | No new build target, no actual archive/keys/deploy. Semantic key pairing with live signer, licensed candidate isolated execution, actual settings route/physical UI and synthetic 0.8.3 preregistration/reopen remain pending. |

| 2026-12-26 02:47 KST | LIC-07 / current self-release UI synthetic checkpoint | Base 0540560ec, local uncommitted common UI patch. Existing isolated Windows client 4/4 including previously excluded HTTP/HTTPS (explicit `--include-ignored`). Strengthened real registration inputs: click/paste masked synthetic key, copy denied, both-empty/valid-key without device name cannot submit, native Latin/IME caret stable, then register via input and button. Native existing Settings/System/Program Info card click, cancel/self-release, same customer key re-registration, DPAPI reopen/renew/deny/recovery, 7 status pairs delta 0.00px. | Current single-customer-key and own-PC release policy; no cross-PC customer admin. Tests-only local update to already-required CI test; actual physical screen/public ngrok and final publication still unverified. No production keys or data. |

| 2026-12-26 04:49 KST | LIC-07 / two-seat authority and lost response | Windows five client tests pass (0 fail, 0 ignored, 1942 filtered). New `license_client_two_named_slots_release_response_lost_and_retry`: synthetic operator pre-issues persistent customer key, empty inventory and limit 2, base indefinitely active; two independent DPAPI identities register simultaneously with named store devices. First direct run returned server_rejected; diagnostic forwarding observed exact 503 server_busy count 1 (existing server try_lock). One sequential retry with same local identity admits both, grants capped at 7d; distinct IDs and names, third refused, no registration row. Actual release proof committed by authority then response deliberately dropped by loopback proxy; local ReleasePending survived reopen; other PC remains valid, replacement registers in released slot before old retry; old retry receives signed revocation, resets only own credential, cannot exceed limit; remaining two renew and reopen exact identity/names. Final inventory three historical rows, only two active. | Transient busy can require another registration attempt; not automatic retry or physical UI verified. Test-only change and exact mandatory Native CI evidence name added, no real Bando key/PC/install/production DB or ngrok. No new DEV build, commit/push/deploy. Physical and exact CI gate remains open. |


### LIC07 B01 initial registration receipt loss (2026-12-26 16:45 KST)
Windows synthetic loopback authority, 2 permitted named devices, B registered normally. A uses native Panel inputs + actual Register button, successful server prove response alone discarded by proxy. The server shows both A/B active, local A reports NotRegistered with exact failed registration status, no grant, token cleared, no auto renewal. Close/reopen same protected DPAPI directory; name and key explicitly reentered in actual native form, fresh exchange yields the same A device ID/key digest and total active two; B unchanged and both renew; A reopen remains Valid. New integration test 1/1 and full license_client tests 6/6 including ignored HTTPS fixture, 0 fail/ignored. Exact mandatory Native CI matcher added. Local test only; unconfigured synthetic gate is not an enforcement proof; no actual production key, operating DB, real Bando preregistration, public ngrok, physical screen, CI remote, commit, push or deployment. Next B02 split pretransaction WouldBlock new typed retryable response from poison/join outcomes and legacy nonretry, then limited retry validation.


### LIC07 B02 server error contract (2026-12-26 18:46 KST)
Only WouldBlock before task execution now returns HTTP 503 server_busy_retryable (TryLockError::WouldBlock); poisoned store and worker join failure separately return server_store_poisoned and server_worker_outcome_unknown, not retryable. Worker fixture holds lock, confirms no operation, then commits a synthetic customer before injected panic, confirms distinct outcome and durable row after reopen, checks poisoned store and legacy response. Server 5/5 unit + 14/14 lifecycle; existing Windows client 6/6 with updated test proxy; old client still rejects all non2xx. Exact required CI test matcher added. Local dirty only, no production DB/keys/physical/ngrok/remote CI/commit/push/deploy. Next strict mixed-version HTTP fault injection and bounded fresh exchange retry, not yet implemented.


### LIC07 B02-2 strict bounded client retry (2026-12-26 20:50 KST)
Only HTTP503 + application/json + <=1024-byte strict known-field JSON server_busy_retryable signals pre-execution contention; legacy/poisoned/outcome unknown/other or malformed bodies/status/network never automatically retry. Fresh challenge each attempt, same device identity, maximum three exchanges, jitter 100–150 and 250–350ms total <=500ms, per request <=10s, existing connect timeout 4s, whole exchange deadline 20s (expired budget has no outbound request); worker drop blocks further retries at request boundaries, in-flight request retains timeout. Synthetic Python loopback proxy 28 negative stage cases zero extra requests, typed saturation three, expired deadline zero, cancellation after first challenge one then zero, register/renew/release each 5 HTTP requests (2 injected busy/fresh challenge, actual signed success), single device slot and DPAPI reopen, no unexpected changes. Windows full license_client 7/7 including previous HTTPS/response-loss/signed denial tests; exact CI matcher added. Initial test-only mutability compile fix. Local dirty, no physical/real authority/real keys/DB/remote CI/commit/push/deploy. Slow full-duration 20s wall measurement and Worker::drop integration not independently executed; B04 measure synthetic concurrency and lock hold. No server queue before evidence.

### LIC07 B02-3 Worker shutdown and additional HTTP boundaries (2026-12-26 22:50 KST)

Expanded the existing mandatory Windows loopback test. Test-only observation at retry wait entry, actual Worker dropped while the observed 100–150 ms wait was still in budget, join confirms no further HTTP requests; DPAPI reopen NotRegistered and server inventory unchanged. Real release proof forwarded to authority; proxy reports committed success then delays signed receipt 500 ms; drop Worker/UI receiver before receipt, join; signed release persists, DPAPI reopened NotRegistered with release_pending false, rotated key and zero active server slots. Charset application/json and exactly 1024-byte strict JSON accept typed busy, three prove failures exactly six requests; JSON-patch media type and 1025-byte body stop after two requests. Challenge TTL static 300 seconds versus 20-second exchange window (no TTL wall-time fault test). Extended single integration 1/1 and full Windows 7/7, 0 failed/ignored; initial test mutability compile errors corrected, initial full run missing OpenSSL env corrected (6/7 then 7/7). Exact existing mandatory matcher unchanged. Same HDD test target. No production data/keys, physical screen, remote CI, commit, push or deployment. Next B04 synthetic simultaneous 2/5/10 measurement; full wall-time deadline, oversleep deadline, UI exhausted notice and actual mixed binary remain separate.

### LIC07 B02-4 hard client process termination (2026-12-27 00:49 KST)
Expanded existing mandatory Windows loopback integration. Spawn exact test executable as isolated child limited to synthetic UUID temp release-crash directory and loopback trust; real release proof commits at authority, proxy holds receipt until child disconnects, parent confirms still running then kills only test child. After nonzero exit and disconnected event, no extra request, authority inactive and active count zero. Reopen same protected record: ReleasePending, same key digest, renew rejected. Repeat own release against original authority; signed denial finalizes NotRegistered, pending=false, rotated key, no grant; reopen and unchanged authority inventory verified. Exact integration 1/1 27.04s, all Windows license_client 7/7 27.15s, zero failed/ignored. Existing CI matcher unchanged. Test-only changes, no physical/production/remote CI/commit/push/deploy. B04 measured concurrency next; power loss and force termination at other write boundaries not verified.
