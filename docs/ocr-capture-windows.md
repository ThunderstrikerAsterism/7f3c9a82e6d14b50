# 반도허브 OCR - Python 설치 없이 사용하는 배포판

## 배포 정책

- 업무용 PC에는 Python, pip, PaddleOCR를 설치하지 않습니다. 설치된 Python 3.15.2도 그대로 유지합니다.
- 한글 인식 엔진은 기존 PaddleOCR PP-OCRv5 (CPU)입니다.
- 현행 egui 배포 결과는 `Asterism.exe`와 같은 위치의 `ocr` 폴더입니다.
- `ocr/runtime/python.exe`는 프로그램 전용 내장 Python 3.11.9입니다. 직원 PC의 PATH, Python 버전이나 AppData의 이전 가상환경과 관계없습니다.
- `ocr/models`에는 `PP-OCRv5_mobile_det`, `korean_PP-OCRv5_mobile_rec`을 빌드 시 미리 저장합니다.
- OCR은 로컬에서 실행하며 클라우드 유료 OCR API를 호출하지 않습니다. 패키지를 만든 뒤 사용하는 PC에는 OCR 모델 다운로드가 필요 없습니다.

## 직원 PC에 배포

1. `release/BANDO-HUB-v<버전>-windows-x64.zip`을 전체 압축 해제합니다.
2. `Asterism.exe`를 실행합니다. 반드시 같은 폴더에 `ocr` 디렉터리가 있어야 합니다.
3. `발주 원문`의 `캡처 범위 지정`을 누른 뒤 Windows 캡처 UI에서 범위를 선택합니다.
4. 이미지와 인식된 글자를 검토하고 필요하면 수정해 `원문 교체` 또는 `원문에 추가`를 누릅니다.
5. 확인하지 않고 `취소`하면 원문과 주문 데이터는 변경하지 않습니다.

`SETUP_OCR_WINDOWS.cmd`는 과거 버전 호환 안내만 표시하며, 이제 더는 실행할 필요가 없습니다.
기존에 실패한 `%LOCALAPPDATA%/BandoHub/OCR/venv` 설치 흔적은 새 배포판이 사용하지 않습니다. 삭제를 자동 실행하지도 않습니다.

## 개발 PC에서 배포판 만들기

Windows x64 개발 PC에서 현행 [Windows egui 배포 규격](windows-egui-release.md)을 따릅니다.

1. Rust MSVC x64 toolchain과 Visual Studio C++ build tools를 준비합니다.
2. 기존 독립 승인 OCR 런타임 및 승인 목록과 SHA256을 재사용합니다. 처음 준비하거나 구성이 달라진 경우에만 `PACKAGE_WINDOWS_EGUI.cmd -PrepareOcrInputs`와 독립 승인 입력을 사용하는 `-PrepareOcrRuntime`으로 후보를 조립합니다. 후보 생성은 배포 승인이 아닙니다.
3. 기존 `PACKAGE_WINDOWS_EGUI.cmd`를 실행합니다. 현재 Rust 패키징 엔진이 정확한 커밋의 보안 CI, OCR 승인 자료와 의존성, Release 빌드 및 ZIP 검증을 수행합니다.
4. Full ZIP은 승인된 OCR과 EXE를 포함합니다. Update ZIP은 호환되는 기존 OCR을 보존하고 EXE 등을 갱신합니다. 운영 데이터베이스를 배포 ZIP에 포함하거나 초기화하지 않습니다.

개발 PC의 시스템 Python은 변경하지 않습니다. Full의 독립 Python 감사 및 압축 해제 후 OCR 추론은 유지합니다. Windows 통합 배포 검증은 승인된 OCR 자료가 제공된 수동 acceptance에서 수행하며, 컴파일 통과만으로 배포 완료를 판정하지 않습니다.

## 오류 및 데이터 보호

- `ocr` 폴더, Python 런타임 또는 모델 디렉터리가 누락되면 실행 중인 주문에는 영향을 주지 않고 복구 방법을 안내합니다.
- 임시 캡처 BMP와 OCR 출력은 자동 삭제됩니다. OCR 원문 및 이미지가 주문 DB에 자동 저장되지 않습니다.
- 기존 미확정 원문 교체 시 별도 확인을 요구합니다. 주문 확정 후에는 OCR로 원문을 변경할 수 없습니다.
- 실제 사무실 Windows 10 PC의 보안 설정, 마우스 캡처, 모델 인식률은 배포 후 실기기 검증이 필요합니다.
- 지정 폴더의 자동 OCR 감시는 이번 배포 변경 범위에 포함되지 않습니다.

기술 근거: [PaddleOCR 공식 OCR 모델 경로 가이드](https://github.com/PaddlePaddle/PaddleOCR/blob/main/docs/version3.x/pipeline_usage/OCR.en.md), [PaddlePaddle 3.2.0 Windows 패키지](https://pypi.org/project/paddlepaddle/3.2.0/).

## 2026-12-17 발주원문 화면 캡처 실행 경로

- 기준 main 051fb3c5f. 접수 → 화면 캡처 → 판매경로 선택 → 창 최소화 이후 도구가 열리지 않는 사례. 최초 egui 구현 7c0f88baa와 같은 키 입력 합성 경로로, 호출 성공 여부를 확인하지 못했다.
- 같은 Windows 세션에서 분리 시험 시 합성 키로는 관련 프로세스를 관찰하지 못했고 ms-screenclip: 직접 호출은 ScreenClippingHost 시작을 확인했다. 이 세션에서 전경 창은 식별할 수 없었으므로 사용자 환경의 최초 발생 시점과 화면 표시 여부는 미확정이다.
- clipboard_intake::capture_screen_region에서 ShellExecuteW 결과가 32 이하이면 대기 전에 오류를 반환한다. begin_region_capture의 창 복원, 새 이미지 판별, Esc 취소, 분석 경로는 유지한다. 오류 경계 단위 검사 통과.
- WINDOWS/VISUAL 미검증 항목은 실제 판매경로 클릭 후 영역 표시, Esc 복원 및 선택한 이미지의 분석 검토창 진입이다. 실행 요청 수락만으로 화면 표시 성공을 판정하지 않는다.

## 2026-12-17 화면 캡처 취소 및 접수 보존

- 기준 main 3fe7c2a2f. start_intake_route에서 캡처 전 새 접수 생성과 저장을 보류하고, poll_clipboard_intake가 유효한 분석 결과를 받은 뒤 판매경로를 재검사하여 접수를 준비한다. 취소와 실패 시 보류한 경로를 버린다.
- Esc 또는 취소 요청은 즉시 처리한다. 호출 전부터 보이던 창을 제외하고 새 Windows 캡처 창을 관측한 후 사라지면 이미지 게시 지연을 고려해 800ms 대기한다. 이미지가 없으면 OCR_CANCELLED로 반환하고 기존 RegionCaptureRestore로 복원한다. 창을 식별할 수 없거나 다른 캡처 창이 계속 보이는 경우 기존 75초 제한이 적용될 수 있다.
- 회귀 검사 대상은 창 표시 전 대기, 일시적인 사라짐, 닫기 판정, 취소 시 접수 및 원문 보존이다. 실제 Windows 판매경로 클릭 → Esc/X → 창 위치와 최대화 상태 및 입력 보존, 정상 선택 → 분석 검토는 실화면 확인 전까지 미검증이다.
