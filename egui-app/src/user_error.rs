//! User-facing presentation boundary for legacy String errors.
//! Never use translated text for business decisions, persistence or retry logic.
use std::{borrow::Cow, collections::{VecDeque,hash_map::DefaultHasher}, hash::{Hash,Hasher}, sync::{Mutex,OnceLock}};
const RECENT_LIMIT:usize=64;
static RECENT:OnceLock<Mutex<VecDeque<u64>>>=OnceLock::new();

fn diagnostic(context:&str,raw:&str){
    // Use the existing local diagnostic stream. No new files or network
    // transmission. Deduplicate persistent errors rendered every frame.
    let mut hasher=DefaultHasher::new();
    context.hash(&mut hasher);
    raw.hash(&mut hasher);
    let key=hasher.finish();
    let Ok(mut recent)=RECENT.get_or_init(||Mutex::new(VecDeque::new())).lock() else{return};
    if recent.contains(&key){return;}
    if recent.len()>=RECENT_LIMIT{recent.pop_front();}
    recent.push_back(key);
    drop(recent);
    // Raw errors can contain order data, paths or credentials. Keep only the
    // internal operation label and use the raw error solely for local dedup.
    eprintln!("[Asterism] UI diagnostic context={context:?}");
}
fn technical(raw:&str)->bool{
    let lower=raw.to_ascii_lowercase();
    if lower.split(|ch:char|!ch.is_ascii_alphanumeric()&&ch!='_').any(|word|matches!(word,
        "rust"|"sqlite"|"sqlite3"|"egui"|"tauri"|"react"|"typescript"|
        "revision"|"json"|"schema"|"transaction"|"rollback"|"rusqlite"|
        "serde"|"serde_json"|"panic"|"backtrace"|"stacktrace"|"sql"|
        "db"|"api"|"http"|"https"|"gateway"|"unwrap"|"errno"|"oserror"|
        "appdata"|"debug"|"release"|"localhost"|"cas"|"sha256")){
        return true;
    }
    if ["식별자","저장 도우미","작업본 리비전","리비전","스냅샷","트랜잭션","마이그레이션","스키마","직렬화","역직렬화",
        "게이트웨이","롤백","개발자 모드","개발용 db","내부 id","배정 id","파일 시스템 오류",
        "접수 id","거래처 id","상품 id","주문 id","발주서 id","판매경로 id","송하인 id","주문 묶음 id","발송 건 id","배송 건 id","스냅샷","운임 계산 필드",
        "authorityrevision","recipientid","shipmentid","workingsource",
        "회신 원본 id","파일 해시","폴더 리디렉션","절대 경로여야",
        "database is locked","database is busy","sqlite_busy","sqlite_locked","database disk image","constraint failed","no such table",
        "no such column","permission denied","access is denied","os error",
        "thread '","failed to","connection refused","unexpected eof","syntax error",
        "src/","src\\",".rs:",".sqlite","\\users\\","/home/"]
        .iter().any(|term|lower.contains(term)){
        return true;
    }
    let trimmed=raw.trim();
    trimmed.starts_with('{')||trimmed.starts_with("[{")||
        lower.as_bytes().windows(3).any(|w|w[0].is_ascii_alphabetic()&&w[1]==b':'&&matches!(w[2],b'\\'|b'/'))||
        (!trimmed.is_empty()&&!trimmed.chars().any(|c|matches!(c,'\u{ac00}'..='\u{d7a3}'|'\u{1100}'..='\u{11ff}'|'\u{3130}'..='\u{318f}')))
}
fn fallback(context:&str)->&'static str{
    if context=="clipboard.copy"{"클립보드에 기록하지 못했습니다. 다시 시도해 주세요."}
    else if context.starts_with("aliases."){"별칭을 저장하지 못했습니다. 입력한 별칭을 확인해 주세요."}
    else if context.starts_with("brands."){"브랜드 정보를 처리하지 못했습니다. 브랜드 이름과 별칭을 확인해 주세요."}
    else if context.starts_with("category."){"분류를 옮기지 못했습니다. 이동할 위치를 확인해 주세요."}
    else if context.starts_with("reception.folder"){"발주 이미지를 처리하지 못했습니다. 수신 폴더와 파일을 확인해 주세요."}
    else if context=="manual_workspace_error"{"입력 내용을 처리하지 못했습니다. 입력한 상품과 배송 정보를 확인해 주세요."}
    else if context=="workflow_board_read_error"{"최신 주문 상태를 불러오지 못했습니다. 잠시 후 주문을 다시 확인해 주세요."}
    else if context.starts_with("reception.client_chooser"){"거래처를 불러오지 못했습니다. 잠시 후 다시 검색해 주세요."}
    else if context.starts_with("clients.automatic.message"){"자동 메시지 설정을 처리하지 못했습니다. 저장된 설정을 확인해 주세요."}
    else if context.starts_with("products.model"){"모델군 정보를 처리하지 못했습니다. 모델군을 다시 조회해 주세요."}
    else if context=="ocr_learning_error"||context.starts_with("reception.ocr_learning"){"이미지 인식 수정 내용을 기록하지 못했습니다. 수정한 내용을 확인해 주세요."}
    else if context.starts_with("settings.business.lookup"){"사업자 정보를 조회하지 못했습니다. 사업자등록번호를 확인하고 다시 조회해 주세요."}
    else if context.starts_with("settings.business.apply"){"사업자 정보를 저장하지 못했습니다. 상호와 사업자등록번호를 확인해 주세요."}
    else if context.starts_with("settings.channel.apply"){"판매 경로를 저장하지 못했습니다. 선택한 사업자와 판매 설정을 확인해 주세요."}
    else if context.starts_with("settings.backup"){"백업 결과를 확인할 수 없습니다. 저장 위치와 백업 파일을 확인해 주세요."}
    else if context.starts_with("reception.preview"){"주문 미리보기를 불러오지 못했습니다. 주문을 다시 선택해 주세요."}
    else if context=="reception.workflow.autosave"{"발주서 변경사항을 자동저장하지 못했습니다. 다시 시도해 주세요."}
    else if context.starts_with("reception.workflow.read"){"최신 주문 상태를 불러오지 못했습니다. 주문 상태를 다시 확인해 주세요."}
    else if context.starts_with("reception.workflow.message"){"복사용 메시지를 만들지 못했습니다. 주문 정보와 메시지 설정을 확인해 주세요."}
    else if context.starts_with("reception.review"){"확인할 내용을 불러오지 못했습니다. 다시 시도해 주세요."}
    else if context.starts_with("reception.remote"){"도서/산간 여부를 확인하지 못했습니다. 주소를 확인해 주세요."}
    else if context.starts_with("reception.manual"){"수동 분류를 처리하지 못했습니다. 입력 내용을 확인하고 다시 시도해 주세요."}
    else if context.starts_with("reception.item")||context.starts_with("reception.product"){"상품 정보를 처리하지 못했습니다. 다시 시도해 주세요."}
    else if context.starts_with("reception"){"발주서를 처리하지 못했습니다. 다시 시도해 주세요."}
    else if context=="products.excel"||context=="clients.excel"{"엑셀 작업을 완료하지 못했습니다. 파일과 처리 내역을 확인해 주세요."}
    else if context.starts_with("excel.reply"){"공장 회신을 처리하지 못했습니다. 회신 파일을 확인해 주세요."}
    else if context.starts_with("excel"){"엑셀 작업을 완료하지 못했습니다. 다시 시도해 주세요."}
    else if context.starts_with("products.price"){"상품 가격 작업을 완료하지 못했습니다. 상품을 다시 조회해 저장된 가격을 확인해 주세요."}
    else if context.starts_with("history.quick-phone"){"기사 연락처를 저장하지 못했습니다. 연락처를 확인하고 다시 저장해 주세요."}
    else if context.starts_with("product"){"상품 정보를 처리하지 못했습니다. 다시 시도해 주세요."}
    else if context.starts_with("client"){"거래처 정보를 처리하지 못했습니다. 다시 시도해 주세요."}
    else if context.starts_with("freight"){"운임 정보를 처리하지 못했습니다. 다시 시도해 주세요."}
    else if context.starts_with("history"){"주문내역을 처리하지 못했습니다. 다시 시도해 주세요."}
    else if context.starts_with("settlement"){"결산 정보를 불러오지 못했습니다. 다시 시도해 주세요."}
    else if context.starts_with("settings"){"설정 또는 데이터 관리 작업을 완료하지 못했습니다. 다시 시도해 주세요."}
    else{"작업을 완료하지 못했습니다. 다시 시도해 주세요."}
}
fn translated(context:&str,raw:&str)->&'static str{
    let lower=raw.to_ascii_lowercase();
    if context.starts_with("excel.reply") && ["폴더 리디렉션","절대 경로여야"].iter().any(|term|raw.contains(term)){
        "공장 회신 폴더를 열 수 없습니다. 설정에서 회신 수신 폴더를 다시 선택해 주세요."
    }else if context=="reception.workflow.autosave" && ["접수 id","운임 계산 필드"].iter().any(|term|lower.contains(term)){
        "발주서 초안을 자동으로 저장하지 못했습니다. 창을 닫기 전에 발주 원문과 수정 내용을 따로 보관해 주세요."
    }else if ["revision","리비전","cas"].iter().any(|term|lower.contains(term))&&
       ["충돌","변경","불일치","stale","conflict","mismatch"].iter().any(|term|lower.contains(term)){
        "다른 작업에서 정보가 변경되었습니다. 최신 정보를 불러온 뒤 다시 시도해 주세요."
    }else if ["database is locked","database is busy","sqlite_busy","sqlite_locked"].iter().any(|term|lower.contains(term)){
        "다른 작업에서 데이터를 사용 중입니다. 잠시 후 다시 시도해 주세요."
    }else if ["disk full","database or disk is full","no space left","디스크 공간 부족"].iter().any(|term|lower.contains(term)){
        "저장 공간이 부족합니다. 공간을 확보한 뒤 다시 시도해 주세요."
    }else if ["permission denied","access is denied","read-only","readonly","읽기 전용","권한"].iter().any(|term|lower.contains(term)){
        "이 작업에 필요한 권한이 없습니다. 저장 위치와 사용 권한을 확인해 주세요."
    }else if ["database disk image is malformed","file is not a database","데이터베이스 손상","db 손상"].iter().any(|term|lower.contains(term)){
        "저장된 데이터를 읽을 수 없습니다. 기존 데이터는 그대로 두고 백업 및 복구 상태를 확인해 주세요."
    }else{fallback(context)}
}
pub fn display<'a>(context:&str,raw:&'a str)->Cow<'a,str>{
    if context.starts_with("excel.reply") && raw.starts_with("회신 DB 저장 완료, 보관함 복사 실패:"){
        diagnostic(context,raw);
        return Cow::Borrowed("공장 회신은 반영했지만 원본을 보관함에 복사하지 못했습니다. 회신 파일은 그대로 두고 보관함 폴더를 확인해 주세요.");
    }
    if !technical(raw)&&!raw.lines().any(technical){return Cow::Borrowed(raw);}
    diagnostic(context,raw);
    let lower=raw.to_ascii_lowercase();
    // Do not echo continuation lines from raw structured payloads or traces.
    if raw.trim_start().starts_with('{')||raw.trim_start().starts_with("[{")||
        lower.contains("stacktrace")||lower.contains("backtrace")||lower.contains("thread '"){
        return Cow::Borrowed(translated(context,raw));
    }
    let mut lines:Vec<&str>=Vec::new();
    for line in raw.lines().filter(|l|!l.trim().is_empty()){
        let visible=if technical(line){translated(context,line)}else{line};
        if !lines.contains(&visible){lines.push(visible);}
    }
    if lines.is_empty(){Cow::Borrowed(translated(context,raw))}
    else{Cow::Owned(lines.join("\n"))}
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn business_guidance_survives_unchanged(){
        for raw in ["배송 운임을 확인하세요","수취인 전화번호를 입력하세요.","입금액이 부족합니다.",
            "운임구분은 010(선불) 또는 020(착불)이어야 합니다.",
            "대리발송 송하인의 상호, 주소, 연락처가 누락되었습니다.",
            "부가세율을 확인하세요.\n상품 수량을 확인하세요."]{
            assert_eq!(display("reception.workflow",raw).as_ref(),raw);
        }
    }
    #[test]
    fn technical_failures_use_context_and_known_recovery(){
        assert_eq!(display("reception.workflow","Rust 주문 변경 결과의 JSON 형식 오류").as_ref(),
            "발주서를 처리하지 못했습니다. 다시 시도해 주세요.");
        assert_eq!(display("excel.reply","SQLite: database is locked").as_ref(),
            "다른 작업에서 데이터를 사용 중입니다. 잠시 후 다시 시도해 주세요.");
        assert!(display("settings","DB revision 충돌").contains("최신 정보"));
        assert!(display("products","permission denied").contains("권한"));
        assert!(display("settlement.query","unexpected EOF").contains("결산"));
    }
    #[test]
    fn review_failures_identify_the_failed_operation(){
        for (context,expected) in [
            ("reception.preview","주문 미리보기"),
            ("reception.workflow.read","최신 주문 상태"),
            ("reception.workflow.autosave","자동저장하지 못했습니다"),
            ("reception.workflow.message","복사용 메시지"),
        ]{
            let shown=display(context,"Rust JSON 형식 오류");
            assert!(shown.contains(expected));
            assert!(!shown.contains("JSON"));
            assert_eq!(display(context,"배송 운임을 확인하세요").as_ref(),"배송 운임을 확인하세요");
        }
    }
    #[test]
    fn mixed_lists_keep_business_blockers_without_technical_details(){
        let raw="배송 운임을 확인하세요.\nSQLite: no such table: core_orders\n상품 수량을 확인하세요.";
        let result=display("reception.workflow",raw);
        assert!(result.contains("배송 운임을 확인하세요."));
        assert!(result.contains("상품 수량을 확인하세요."));
        assert!(!result.contains("SQLite"));
        assert!(!result.contains("core_orders"));
        assert_eq!(display("status",result.as_ref()).as_ref(),result.as_ref());
        assert!(!display("status","배송 운임을 확인하세요.\nSomething went wrong").contains("Something"));
    }
    #[test]
    fn korean_internal_draft_diagnostics_never_ask_staff_to_fix_an_id_or_field(){
        for raw in ["활성 접수 ID가 없습니다.","허용되지 않은 운임 계산 필드입니다."]{
            let shown=display("reception.workflow.autosave",raw);
            assert!(shown.contains("초안을 자동으로 저장하지 못했습니다"));
            assert!(shown.contains("창을 닫기 전에"));
            assert!(!shown.contains("ID")&&!shown.contains("필드"));
        }
        let mixed=display("reception.workflow","상품 수량을 확인해 주세요.\n발송 건 ID가 없습니다.");
        assert!(mixed.contains("상품 수량을 확인해 주세요."));
        assert!(!mixed.contains("ID"));
    }

    #[test]
    fn toast_errors_explain_the_task_without_internal_keys(){
        for (source,subject) in [
            ("workflow_board_read_error","최신 주문"),("ocr_learning_error","이미지 인식"),
            ("manual_workspace_error","입력"),("products.model","모델군"),
            ("clients.automatic.message","자동 메시지"),("reception.client_chooser","거래처"),
            ("aliases.save","별칭"),("brands.save","브랜드"),
            ("category.folder.move","분류"),("reception.folder","수신 폴더"),
            ("reception.ocr_learning","이미지 인식"),("settings.business.lookup","사업자"),
            ("settings.business.apply","사업자"),("settings.channel.apply","판매 경로"),
            ("products.price","상품 가격"),("history.quick-phone.save","기사 연락처"),
            ("settings.backup","백업"),("products.excel","엑셀"),("clients.excel","엑셀"),
        ]{
            let shown=display(source,"상품 ID를 확인할 수 없습니다.");
            assert!(shown.contains(subject)&&shown.contains("주세요"),"{source}: {shown}");
            assert!(!shown.contains("ID"));
        }
        let mixed=display("reception.workflow","발주서는 삭제했지만 이미지를 돌려놓지 못했습니다.\nSQLite: database is locked");
        assert!(mixed.starts_with("발주서는 삭제했지만"));
        assert!(!mixed.contains("SQLite"));
    }
    #[test]
    fn factory_reply_archive_warning_keeps_the_successful_import(){
        let shown=display("excel.reply","회신 DB 저장 완료, 보관함 복사 실패: permission denied");
        assert!(shown.contains("회신은 반영")&&shown.contains("보관함 폴더"));
        assert!(!shown.contains("DB")&&!shown.contains("permission"));
        for raw in ["회신 원본 ID 불일치","회신 원본 파일 해시 불일치"]{
            assert_eq!(display("excel.reply",raw).as_ref(),"공장 회신을 처리하지 못했습니다. 회신 파일을 확인해 주세요.");
        }
    }
    #[test]
    fn reply_folder_diagnostics_point_to_folder_settings(){
        for raw in ["출고지 회신 폴더 리디렉션 금지","공장 회신 폴더는 절대 경로여야 합니다."]{
            let shown=display("excel.reply",raw);
            assert!(shown.contains("설정에서 회신 수신 폴더"));
            assert!(!shown.contains("절대 경로")&&!shown.contains("리디렉션"));
        }
    }
    #[test]
    fn raw_debug_and_path_details_are_not_echoed(){
        for raw in ["{\"secret\":\"내부 자료\"}","panic: backtrace\n내부 자료","파일 접근 실패 C:\\Users\\name\\data.sqlite",
            "called Result::unwrap() on an Err value"]{
            assert_eq!(display("status",raw).as_ref(),"작업을 완료하지 못했습니다. 다시 시도해 주세요.");
        }
    }
}
