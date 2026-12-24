# LIC-06 호스트 이전 및 HTTPS 운영 검증

범위: [업무추적표](work-tracker.md) LP-04/08, LT-03/05. 기존 인증·교체 정책을 변경하지 않는다.
현재 상태: IN_PROGRESS, 합성 로컬 호스트 전환만 검증. 외부 HTTPS/ngrok, 실제 Windows 화면, 반도 적용은 미검증.

## 호스트 이전 절차 (운영 전 검증 대상)
1. 새 호스트에 동일 승인 소스의 서버 실행본과 보호된 비공개 데이터 디렉터리를 준비한다. 등록된 기기/권한/만료/관리자/교체키 예약 상태 및 서명 공개키 지문을 확인할 계획을 세운다. 실제 키 내용, 고객사 데이터는 협업 자료나 로그에 넣지 않는다.
2. 기존 인증 서비스를 중지하고 새 요청이 없는 상태에서 기존 CLI의 backup으로 SQLite와 동일 서명키를 함께 스냅샷한다. 대상은 비어 있어야 하며 저장소 밖 보호 경로를 사용한다. 이전 자료 전달은 운영자 승인으로 안전한 전달 경로를 사용한다.
3. 새 호스트에서 DB/서명 키 일치 및 보호 권한을 확인한 뒤 새 서버를 단독 기동한다. 동시에 두 권한 서버를 열지 않는다. 실제 고객 운영에 들어간 서버에 이전 백업을 덮어쓰지 않는다.
4. 기존 승인 HTTPS 주소가 유지되도록 ngrok 서비스의 주소/라우팅을 이전한다. 주소 자체를 바꿀 필요가 있으면 승인된 새 빌드 설정에 새 HTTPS 주소와 동일 검증 공개키를 넣는다. 사용자 PC에 기존 ngrok 설치/실행 프로세스 있음(2026-12-25 단순 조회), 기존 터널·설정·토큰 조회/변경 없음. 도메인 구매 또는 새 공개 주소 설정은 이 시험에서 하지 않는다.
5. 기존 장치 재인증, 사용 해제 장치 거부, 미사용 예약 키 동일 요청/등록, 사용 후 재사용 거부, 다른 고객 격리, 기존 서명 이용권 유효기간 및 기존 PC 보호 상태를 확인한다. 새 서버에 새 변경이 들어오기 전만 구 호스트 재개를 검토할 수 있다. 이후 장애는 최신 권한 DB로 단일 서버 복구하며 낡은 스냅샷을 재사용해 폐기키나 이용권을 되살리지 않는다.
6. 인터넷 단절 시 기존 서명 이용권 범위 내 이용 및 기존 제한 상태 유지. 공개 HTTPS 검증, 외부 연결 실패, 주소/인증서 유효도, ngrok 용량 및 로그/비밀 취급 등은 별도 점검 후에 운영 활성화한다. 실제 외부 노출과 반도 적용은 사용자 확인 전 하지 않는다.

## 2026-12-25 03:44 KST 합성 실행 증거
- `host_cutover_preserves_pending_replacement_and_existing_devices`: 실제 별도 SQLite 권한 DB와 서로 다른 loopback HTTP 주소에서 두 고객 등록, A 교체를 예약한 뒤 기존 서버 중지 및 접속 거부, 기존 CLI backup에 사용되는 동일 Store::backup으로 snapshot, 동일 공개키로 새 서버 단독 시작. A 예약·만료시간 및 동일 digest 재응답 유지, A 구 장치 갱신 거부, B 기존 장치 동일 ID 갱신, 새 A 등록 후 재사용 거부, A 목록에 B 미노출 및 소비 상태 확인. 기존 서명 이용권 검증도 동일 공개키로 수행. 신규 1/1 및 전체 Windows lifecycle 12/12 + 보호 저장소 4/4 성공.
- 이 검사는 실제 HTTP/SQLite 경로의 **로컬 호스트 전환**이며 외부 TLS/ngrok/서버 운영 이전이 아니다. 기존 운영 자료, 프로세스, 실제 키, 패키지 미변경.
- 다음: 실제 인증서 검증을 유지하는 합성 HTTPS 시험(신뢰하지 않는 인증서/잘못된 호스트/redirect 거부 포함) 및 Windows 실제 설정 진입·제한 검증. 새 운영 provider/공개 터널/인증 정책 변경 없이 진행한다.

## LIC-06/r02 - 2026-12-25 05:54 KST, synthetic HTTPS

- Existing native register/renew and customer-admin requests use one unchanged
  production transport policy: TLS verification, 4-second connect and
  10-second request timeout, no redirects. Only the test build can add a
  generated test CA and avoid proxies for loopback. No trust-store or
  production build configuration was changed.
- The Python standard-library fixture binds two ephemeral 127.0.0.1 HTTPS
  listeners; OpenSSL creates a short-lived CA and IP-SAN leaf in the synthetic
  temp fixture. One listener forwards only the four approved HTTP API paths to
  the actual synthetic standalone authority; the other issues 307 to its
  local HTTP address. No logs of keys or bodies, no real endpoints.
- Windows native regression: untrusted CA rejected, trusted CA with wrong
  hostname rejected, HTTPS redirect rejected for both registration and
  customer-admin inventory. Correct trusted localhost IP: registration,
  one scoped device listed, restart/reopen, same device renewal, authority
  revoke, signed denial and reopened denial. Existing token remained usable
  after all three rejected attempts; no duplicate enrollment.
- Local license_client tests 4/4 incl. new HTTPS and existing actual HTTP/DPAPI
  UI scenario. Native CI now explicitly demands the new HTTPS evidence in the
  same test invocation. No new Rust dependencies, source or system trust
  changes. Public ngrok, physical Windows UI, real external TLS and live
  host migration remain unverified; LIC-07 and operational activation pending.
