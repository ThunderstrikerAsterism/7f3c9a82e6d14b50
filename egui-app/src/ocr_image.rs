//! Shared OCR image and process boundary. No clipboard listener or capture.
use std::sync::atomic::AtomicBool;
#[cfg(windows)]
use std::{fs,path::PathBuf,process::{Command,Stdio},sync::atomic::Ordering,time::{Duration,Instant}};

#[derive(Debug)]
pub struct ClipboardImage {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

#[cfg(windows)]
pub(super) fn ocr_runtime_path(exe:&std::path::Path,debug:bool,override_path:Option<PathBuf>)->Result<PathBuf,String>{
    if debug{
        if let Some(path)=override_path.filter(|path|!path.as_os_str().is_empty()){return Ok(path);}
    }
    Ok(exe.parent().ok_or("실행파일 폴더 확인 실패")?.join("ocr"))
}

/// Returns recognized text for employee verification beside the source image.
/// Approval in the caller preserves the original input route as OCR.
/// The image stays in the caller's buffer, never in the DB.
#[cfg(windows)]
pub fn recognize_image(image: &ClipboardImage, cancelled: &AtomicBool) -> Result<String, String> {
    use std::os::windows::process::CommandExt;
    if cancelled.load(Ordering::Acquire) { return Err("OCR_CANCELLED".into()); }
    let runtime_dir=ocr_runtime_path(
        std::env::current_exe().map_err(|e|format!("실행파일 경로 확인 실패: {e}"))?.as_path(),
        cfg!(debug_assertions),
        std::env::var_os("BANDO_OCR_RUNTIME_DIR").map(PathBuf::from),
    )?;
    // Update ZIPs intentionally omit OCR. When a distribution declares a
    // required identity, refuse a missing or incompatible installed runtime.
    // Legacy/debug harnesses without a distribution marker remain supported.
    if !cfg!(debug_assertions) {
        let required=runtime_dir.parent().ok_or("이미지 분석기 설치 폴더 확인 실패")?.join("ocr-required-id.txt");
        if required.exists(){
            let expected=fs::read_to_string(&required).map_err(|_|"이미지 분석기 배포 버전 확인 실패")?;
            let actual=fs::read_to_string(runtime_dir.join("bando-runtime-id.txt"))
                .map_err(|_|"기존 이미지 분석기 버전을 확인할 수 없습니다. 전체 배포 ZIP을 적용하세요.")?;
            let expected=expected.trim();
            if expected.len()!=64 || !expected.bytes().all(|b|b.is_ascii_hexdigit())
                || actual.trim()!=expected{
                return Err("설치된 이미지 분석기 버전이 업데이트와 호환되지 않습니다. 전체 배포 ZIP을 적용하세요.".into());
            }
        }
    }
    let python = runtime_dir.join("runtime").join("python.exe");
    let models = runtime_dir.join("models");
    if !python.is_file() ||
        !models.join("PP-OCRv5_mobile_det").is_dir() ||
        !models.join("korean_PP-OCRv5_mobile_rec").is_dir()
    {
        return Err("이미지 인식에 필요한 파일이 없습니다.".into());
    }
    use std::io::{Read,Write};
    let bmp = bmp_from_rgba(image)?;
    // bmp_from_rgba already bounds input to 24,000,000 bytes plus header.
    // The Python receiver independently bounds its stdin.
    let temp = TempFolder::create()?;
    let mut command = Command::new(python);
    command.arg("-I").arg("-B").arg("-X").arg("utf8").arg("-c")
        .arg(include_str!("../assets/ocr/recognize.py"))
        .arg("-")
        .current_dir(&runtime_dir)
        .env("BANDO_OCR_MODEL_ROOT", &models)
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .env("PADDLE_PDX_CACHE_HOME", temp.path.join("paddlex-cache"))
        .env("TMP", &temp.path).env("TEMP", &temp.path).env("TMPDIR", &temp.path)
        .env_remove("PYTHONHOME").env_remove("PYTHONPATH")
        .creation_flags(0x08000000)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    // No screenshot, OCR result or exception text is written to disk.
    // Drain concurrently so a large result cannot deadlock the child.
    struct ChildGuard(std::process::Child);
    impl Drop for ChildGuard{
        fn drop(&mut self){let _=self.0.kill();let _=self.0.wait();}
    }
    let mut child=ChildGuard(command.spawn().map_err(|_|"이미지 분석기 실행 실패")?);
    let mut input=child.0.stdin.take().ok_or("이미지 분석기로 파일 전달 실패")?;
    let output=child.0.stdout.take().ok_or("이미지 인식 결과 연결 실패")?;
    let (input_tx,input_rx)=std::sync::mpsc::sync_channel(1);
    let (output_tx,output_rx)=std::sync::mpsc::sync_channel(1);
    std::thread::Builder::new().name("bando-ocr-input".into()).spawn(move||{
        let result=input.write_all(&bmp).is_ok();drop(input);let _=input_tx.send(result);
    }).map_err(|_|"이미지 분석기 입력 작업 시작 실패")?;
    std::thread::Builder::new().name("bando-ocr-output".into()).spawn(move||{
        let mut bytes=Vec::new();
        let result=output.take(8*1024*1024+1).read_to_end(&mut bytes)
            .map(|_|bytes).map_err(|_|"이미지 인식 결과 읽기 실패");
        let _=output_tx.send(result);
    }).map_err(|_|"이미지 분석기 출력 작업 시작 실패")?;
    let started=Instant::now();
    let status=loop{
        if cancelled.load(Ordering::Acquire){return Err("OCR_CANCELLED".into())}
        if let Some(status)=child.0.try_wait().map_err(|_|"이미지 분석기 실행 상태 확인 실패")?{break status;}
        if started.elapsed()>Duration::from_secs(180){return Err("이미지 인식 시간이 초과됐습니다.".into())}
        std::thread::sleep(Duration::from_millis(150));
    };
    if cancelled.load(Ordering::Acquire){return Err("OCR_CANCELLED".into())}
    if !status.success(){return Err(format!("이미지 분석기 실행 실패 (코드 {:?})",status.code()))}
    if !input_rx.recv_timeout(Duration::from_secs(2)).unwrap_or(false){return Err("이미지 분석기로 파일 전달 실패".into())}
    let bytes=output_rx.recv_timeout(Duration::from_secs(2)).map_err(|_|"이미지 인식 결과 반환 시간 초과")??;
    if bytes.len()>8*1024*1024{return Err("이미지 인식 결과 크기 초과".into())}
    let out=String::from_utf8(bytes).map_err(|_|"이미지 인식 결과 문자 형식 오류")?;
    let payload = out.lines().rev().find_map(|line| line.strip_prefix("BANDO_OCR_RESULT="))
        .ok_or("이미지 인식 결과가 반환되지 않았습니다.")?;
    let result: serde_json::Value = serde_json::from_str(payload)
        .map_err(|e| format!("이미지 인식 결과 형식 오류: {e}"))?;
    let text = result.get("text").and_then(serde_json::Value::as_str)
        .unwrap_or("").trim().to_owned();
    if text.is_empty() { return Err("클립보드 이미지에서 문자를 인식하지 못했습니다.".into()); }
    Ok(text)
}

#[cfg(not(windows))]
pub fn recognize_image(_image: &ClipboardImage, _cancelled: &AtomicBool)
    -> Result<String, String>
{
    Err("이미지 인식 접수는 Windows에서 지원합니다.".into())
}

#[cfg(windows)]
struct TempFolder { path: PathBuf }
#[cfg(windows)]
impl TempFolder {
    fn create() -> Result<Self, String> {
        let local=std::env::var_os("LOCALAPPDATA").filter(|v|!v.is_empty()).ok_or("LOCALAPPDATA 누락")?;
        let root=crate::private_storage::private_directory(&PathBuf::from(local).join("BANDO-HUB-egui-ocr"))?;
        let path=root.join(format!("work-{}",uuid::Uuid::new_v4()));
        fs::create_dir(&path).map_err(|_|"이미지 분석기 작업 폴더 생성 실패")?;
        let path=crate::private_storage::private_directory(&path)?;
        Ok(Self { path })
    }
}
#[cfg(windows)]
impl Drop for TempFolder {
    fn drop(&mut self) { let _ = fs::remove_dir_all(&self.path); }
}

/// Same 32bit bottom-up BGRA bitmap format as the proven Tauri OCR runner.
#[cfg(windows)]
fn bmp_from_rgba(image: &ClipboardImage) -> Result<Vec<u8>, String> {
    let pixels = image.width.checked_mul(image.height)
        .and_then(|n| n.checked_mul(4)).ok_or("이미지 크기 오류")?;
    if pixels != image.rgba.len() || pixels > 24_000_000
        || image.width > i32::MAX as usize || image.height > i32::MAX as usize
    { return Err("클립보드 이미지 크기가 잘못되었습니다.".into()); }
    let size = 54usize.checked_add(pixels).ok_or("BMP 크기 오류")?;
    let mut out = Vec::with_capacity(size);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&(size as u32).to_le_bytes());
    out.extend_from_slice(&[0u8; 4]);
    out.extend_from_slice(&54u32.to_le_bytes());
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(image.width as i32).to_le_bytes());
    out.extend_from_slice(&(image.height as i32).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(pixels as u32).to_le_bytes());
    out.extend_from_slice(&[0u8; 16]);
    for y in (0..image.height).rev() {
        for x in 0..image.width {
            let i = (y * image.width + x) * 4;
            out.extend_from_slice(&[image.rgba[i + 2], image.rgba[i + 1], image.rgba[i], 255]);
        }
    }
    Ok(out)
}

