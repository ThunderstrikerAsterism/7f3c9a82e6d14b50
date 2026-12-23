# LIC-02 독립 인증 서버 개발 기록

기준 설계: [업무추적표](work-tracker.md), [LIC-01 적용 경계](write-boundary-map.md).

## 구현
- `crates/asterism-license-server`: 일반 Rust 서버 바이너리, ERP와 독립 SQLite. 서버와 클라이언트 간 JSON v1 계약은 `src/protocol.rs`.
- `src/store.rs`: 고객사·허용 장치수, 모듈별 출처/유효기간, 고객사별 일회용 등록키(SHA-256 digest만 저장), 장치 공개키/상태, challenge/인증 이력. 등록 키 소진·정원 확인·장치 등록은 SQLite IMMEDIATE transaction.
- 32바이트 보안 난수 등록키/nonce, Ed25519 장치 소유 증명과 서버 서명 grant. grant는 실제 모듈별 기간과 기본 이용권의 끝, 발급 후 7일 중 제한된 기한. 승인된 명시 회수/정지/만료 상태는 서버 서명된 거절로 전달. 이전 발급 시각보다 이른 서버 시간은 실패. 클라이언트 검증/오프라인 저장·하루 갱신은 LIC-03.
- 등록 응답 유실 시 같은 장치 키의 검증된 재요청은 기존 장치 결과를 반환; 다른 장치 재사용 불가. 부정 요청, 만료 challenge, 다른 고객사 장치 회수, 정원 초과를 거부. 등록·갱신 HTTP 요청 최대 4KB. challenge 개수 상한. 외부 운영 rate limit/timeouts 및 HTTPS tunnel은 LIC-06에서 실제 환경 검증.
- 실제 서버 키와 DB를 자동 생성하지 않는다. 명시 `init`에서만 새롭고 비어 있는 보호 디렉터리를 만들고 기존 키/DB를 덮지 않음. 기존 `private_storage.rs`를 재사용해 Windows 보호 DACL(SYSTEM/현재 계정), Unix 0700/0600. 이는 계정 간 접근 제한이며 디스크 암호화가 아님. 테스트 키는 고유 임시 디렉터리에서만 생성되고 정리. 소스 저장소 안 운영 키 생성 금지. 서버 키는 클라이언트/패키지 미포함.
- HTTP는 loopback에만 bind; 공개 admin route 없음. 관리자 초기 관리 명령은 로컬 OS 권한에서만 실행(고객사·이용권·키 발급·회수); 화면과 고객사 직접 교체는 LIC-05. 별도 보호 백업 디렉터리에 DB SQLite backup + 같은 서명키 보관 후 DB/키 일치 확인; 실제 호스트 이전은 LIC-06.
- 소스/도구 명칭과 연결은 아직 미배포. 기존 서버·ngrok·RPG·ERP DB 변경 없음. 공개 운영 시크릿 부재.

## 합성 검사
Windows 로컬 `cargo test --offline --locked --manifest-path crates/asterism-license-server/Cargo.toml -- --nocapture`:
- 등록/같은 장치 응답 복구/타 장치 키 재사용·정원 제한/다른 고객사 회수 거부/갱신·위조·정지·회수.
- 결제 출처별 모듈/기간 분리, 기본 이용권 종료, 서버 시간 회귀, 보호 백업·다시 열기.
- 위조 장치 증명, 등록키 및 challenge 만료.
- 독립 SQLite 연결의 동시 정원 경쟁, 동일 토큰 경쟁.
- 실제 임시 127.0.0.1 HTTP challenge→등록/갱신, 요청 초과/재생 거절, admin route 부재.
- 다른 키+DB 조합, 기존 파일이 있는 경로 초기화 거부.
- 재사용 보호 저장소 Windows DACL 검사 4개.
결과: lifecycle 6/6, ACL 4/4, 총 10/10. 임시 서버는 test 종료 때 정지. 운영 적용/실제 장치키 보호 및 사용자 실화면은 미검증.
기존 Windows Native CI에 lifecycle 검사를 추가하고 기존 RustSec lockfile 감사 matrix에 standalone server를 포함. 정확한 커밋 CI 증빙 대기 단계. CI 검사 삭제/우회 없음.

## 로컬 작업 명령(실제 운영 승인 전 실행 금지)
`asterism-license-server <절대경로-별도-보호-데이터폴더> init` 및 `serve <포트>`는 개발자가 명시적으로 실행한다. CLI의 create-customer / set-customer / set-entitlement / issue-key / revoke-device / backup / public-key 는 LIC-05 및 LIC-06 준비에 사용한다. 일회용 키는 로컬 발급 시에만 반환되며 운영 값은 저장소, 배포 파일, 채팅, CI 로그에 남기지 않는다. 사용자 실제 등록이나 반도 배포는 LIC-07에서 진행.

## Exact CI evidence (2026-12-24 KST)
- Source c475120b53dfa1ab16487ac3e9bb535cc9ce5359; [Native CI](https://github.com/ThunderstrikerAsterism/7f3c9a82e6d14b50/actions/runs/51368845252/job/158708113963) passed, standalone lifecycle 6/6 and protection ACL 4/4; full native 843 passed, 6 ignored.
- [Server RustSec](https://github.com/ThunderstrikerAsterism/7f3c9a82e6d14b50/actions/runs/51368845183/job/158708112835) and [gitleaks](https://github.com/ThunderstrikerAsterism/7f3c9a82e6d14b50/actions/runs/51368845177/job/158708111775) passed. Existing unrelated Python OCR Pillow 13.0.0 vulnerability remains; no release waiver.
- LIC-02 VERIFIED. LIC-03 can begin; actual production server, keys, enrollment, ngrok and release have not been activated.
