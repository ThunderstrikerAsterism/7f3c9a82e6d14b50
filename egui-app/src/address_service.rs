//! Local official Korean road-address TXT data. The database is replaceable
//! public reference data, never the business DB or part of its backups.
use chrono::NaiveDate;
use rusqlite::{params,Connection,OpenFlags,OptionalExtension,Transaction};
use serde_json::{json,Value};
use std::{collections::{BTreeMap,BTreeSet},fs::{self,File},io::{BufRead,BufReader,Read,Write},path::{Path,PathBuf},sync::{Mutex,OnceLock},time::Duration};

const SCHEMA:&str="
CREATE TABLE IF NOT EXISTS metadata(key TEXT PRIMARY KEY,value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS addresses(
 id TEXT NOT NULL,road_code TEXT NOT NULL,level INTEGER NOT NULL,main INTEGER NOT NULL,sub INTEGER NOT NULL,
 road TEXT NOT NULL,jibun TEXT NOT NULL,postcode TEXT NOT NULL,legal_code TEXT NOT NULL,
 province TEXT NOT NULL,district TEXT NOT NULL,town TEXT NOT NULL,village TEXT NOT NULL,
 building TEXT NOT NULL,active INTEGER NOT NULL,
 PRIMARY KEY(id,road_code,level,main,sub));
CREATE TABLE IF NOT EXISTS related_lots(
 id TEXT NOT NULL,legal_code TEXT NOT NULL,mountain INTEGER NOT NULL,main INTEGER NOT NULL,sub INTEGER NOT NULL,
 road_code TEXT NOT NULL,level INTEGER NOT NULL,road_main INTEGER NOT NULL,road_sub INTEGER NOT NULL,
 jibun TEXT NOT NULL,active INTEGER NOT NULL,
 PRIMARY KEY(id,legal_code,mountain,main,sub));
CREATE INDEX IF NOT EXISTS addresses_road ON addresses(road,active);
CREATE INDEX IF NOT EXISTS addresses_jibun ON addresses(jibun,active);
CREATE INDEX IF NOT EXISTS related_jibun ON related_lots(jibun,active);";
pub(super) fn db_error(_:rusqlite::Error)->String{"주소 DB 처리에 실패했습니다. 기존 정상 데이터는 유지됩니다.".into()}
fn io_error(_:std::io::Error)->String{"공식 주소 자료를 읽거나 저장하지 못했습니다.".into()}
fn directory()->Result<PathBuf,String>{
    if cfg!(test){return Err("자동 검증 환경에서는 주소 DB를 사용하지 않습니다.".into());}
    let root=std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
        .ok_or("주소 DB 저장 경로를 확인할 수 없습니다.")?;
    // Interactive developer launches use a separate public reference database.
    // Never access the operating address DB from the isolated workspace.
    let name=if crate::business_state::test_launch(){"BANDO-HUB-address-data-developer-test"}else{"BANDO-HUB-address-data"};
    crate::private_storage::private_directory(&root.join(name))
}
// Two local slots keep the live database intact while a full archive is built.
// The small selector is published only after the replacement is committed.
// Legacy installations without a selector continue using address.sqlite3.
const PRIMARY_DB:&str="address.sqlite3";
const SECONDARY_DB:&str="address-next.sqlite3";
const SELECTOR:&str="address-current.txt";
fn path()->Result<PathBuf,String>{
    let dir=directory()?;
    let selector=dir.join(SELECTOR);
    let name=match fs::read_to_string(&selector){
        Ok(name)=>{
            if name!=PRIMARY_DB&&name!=SECONDARY_DB{return Err("주소 DB 선택 정보 오류".into());}
            name
        },
        Err(e) if e.kind()==std::io::ErrorKind::NotFound=>PRIMARY_DB.to_owned(),
        Err(e)=>return Err(io_error(e)),
    };
    let path=dir.join(name);
    if path.exists(){crate::private_storage::protect_file(&path)?;}
    Ok(path)
}
pub(super) fn open_read()->Result<Connection,String>{
    let path=path()?;
    if !path.is_file(){return Err("주소 데이터를 먼저 설치하세요.".into());}
    let conn=Connection::open_with_flags(path,OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(db_error)?;
    conn.busy_timeout(Duration::from_secs(5)).map_err(db_error)?;
    Ok(conn)
}
fn open_write_at(path:&Path)->Result<Connection,String>{
    let conn=Connection::open(path).map_err(db_error)?;
    crate::private_storage::protect_file(path)?;
    conn.busy_timeout(Duration::from_secs(5)).map_err(db_error)?;
    Ok(conn)
}
fn enable_wal(conn:&Connection)->Result<(),String>{
    // Existing installations migrate once; WAL lets readers keep the last
    // committed snapshot while daily rows and indexes are being written.
    let mode:String=conn.query_row("PRAGMA journal_mode=WAL",[],|r|r.get(0)).map_err(db_error)?;
    if !mode.eq_ignore_ascii_case("wal"){return Err("주소 DB 동시 읽기 모드를 설정하지 못했습니다.".into());}
    Ok(())
}
fn open_write()->Result<Connection,String>{
    let conn=open_write_at(&path()?)?;
    enable_wal(&conn)?;
    Ok(conn)
}
fn reset_inactive_slot(path:&Path)->Result<(),String>{
    // Windows refuses deletion while an older SQLite reader still has the
    // file open. Abort this replacement rather than disturb that reader.
    for suffix in ["","-wal","-shm","-journal"]{
        let mut name=path.as_os_str().to_os_string();name.push(suffix);
        match fs::remove_file(PathBuf::from(name)){
            Ok(())=>{},
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{},
            Err(e)=>return Err(io_error(e)),
        }
    }
    Ok(())
}
pub(super) fn meta(conn:&Connection,key:&str)->Result<Option<String>,String>{
    conn.query_row("SELECT value FROM metadata WHERE key=?1",[key],|r|r.get(0))
        .optional().map_err(db_error)
}
pub(super) fn set_meta(tx:&Transaction<'_>,key:&str,value:&str)->Result<(),String>{
    tx.execute("INSERT INTO metadata VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value WHERE metadata.value<>excluded.value",params![key,value]).map_err(db_error)?;
    Ok(())
}
fn date(value:&str)->Result<NaiveDate,String>{
    if value.len()!=8||!value.bytes().all(|b|b.is_ascii_digit()){return Err("자료 기준일은 YYYYMMDD 형식이어야 합니다.".into());}
    NaiveDate::parse_from_str(value,"%Y%m%d").map_err(|_|"자료 기준일이 올바르지 않습니다.".into())
}
pub(super) fn normalize(s:&str)->String{s.split_whitespace().collect::<Vec<_>>().join(" ")}
// Only formatting and explicit administrative aliases are equivalent.
// Numeric runs must remain separate: "1 00" must never become "100".
pub(super) fn compact(s:&str)->String{s.chars().filter(|c|!c.is_whitespace()).collect()}
pub(super) fn numeric_runs(s:&str)->Vec<&str>{
    s.split(|c:char|!c.is_ascii_digit()).filter(|v|!v.is_empty()).collect()
}
pub(super) const PROVINCE_ALIASES:&[(&str,&[&str])]=&[
        ("서울특별시",&["서울시","서울"]),
        ("부산광역시",&["부산시","부산"]),
        ("대구광역시",&["대구시","대구"]),
        ("인천광역시",&["인천시","인천"]),
        ("광주광역시",&["광주시","광주"]),
        ("대전광역시",&["대전시","대전"]),
        ("울산광역시",&["울산시","울산"]),
        ("세종특별자치시",&["세종시","세종"]),
        ("경기도",&["경기"]),
        ("강원특별자치도",&["강원도","강원"]),
        ("충청북도",&["충북"]),
        ("충청남도",&["충남"]),
        ("전북특별자치도",&["전라북도","전북"]),
        ("전라남도",&["전남"]),
        ("경상북도",&["경북"]),
        ("경상남도",&["경남"]),
        ("제주특별자치도",&["제주도","제주"]),
];
fn province_key(key:&str)->String{
    if PROVINCE_ALIASES.iter().any(|(official,_)|key.starts_with(*official)){return key.to_owned();}
    for &(official,aliases) in PROVINCE_ALIASES{
        for &alias in aliases{
            if let Some(tail)=key.strip_prefix(alias){
                if !tail.is_empty(){return format!("{official}{tail}");}
            }
        }
    }
    key.to_owned()
}
// An omitted province is restored only by prefixing the entire entered
// base, not by removing or changing any supplied administrative component.
// Each key is an equality probe using the existing compact indexes.
pub(super) fn normalized_candidate_keys(query:&str)->Vec<String>{
    let key=compact(query);
    let mut keys=BTreeSet::from([key.clone(),province_key(&key)]);
    if !PROVINCE_ALIASES.iter().any(|(official,_)|key.starts_with(*official)){
        for &(official,_) in PROVINCE_ALIASES{
            keys.insert(format!("{official}{key}"));
        }
    }
    keys.into_iter().collect()
}
fn is_supported_candidate(query:&str,matched:&str)->bool{
    if numeric_runs(query)!=numeric_runs(matched){return false;}
    let key=compact(query);
    let matched_key=compact(matched);
    if matched_key==key||matched_key==province_key(&key){return true;}
    // Require a retained administrative component at a real official
    // token boundary. In particular, a bare road in a city with no
    // district must not be treated as a safely completed province.
    let Some((province,rest))=matched.split_once(' ')else{return false;};
    if !PROVINCE_ALIASES.iter().any(|(official,_)|*official==province){return false;}
    let Some(first)=rest.split_whitespace().next()else{return false;};
    first.chars().count()>=2&&
        first.ends_with(['시','군','구','읍','면','동','리'])&&
        compact(rest)==key
}
// Map the entered base back to the original byte boundary. The suffix is
// never normalized or reclassified, including its original whitespace.
fn base_boundary(keyword:&str,address:&str)->Option<usize>{
    let mut expected=keyword.chars().filter(|c|!c.is_whitespace());
    let mut want=expected.next()?;
    for (start,c) in address.char_indices(){
        if c.is_whitespace(){continue;}
        if c!=want{return None;}
        match expected.next(){
            Some(next)=>want=next,
            None=>{
                let end=start+c.len_utf8();
                if address[end..].chars().next().is_some_and(|c|!c.is_whitespace()){return None;}
                return (numeric_runs(keyword)==numeric_runs(&address[..end])).then_some(end);
            }
        }
    }
    None
}
pub(super) fn digits(s:&str)->bool{!s.is_empty()&&s.bytes().all(|b|b.is_ascii_digit())}
fn postal(s:&str)->bool{s.len()==5&&digits(s)}
fn number(s:&str)->Result<u32,String>{
    if !digits(s){return Err("공식 주소 번호 형식 오류".into());}
    s.parse::<u32>().map_err(|_|"공식 주소 번호 범위 오류".into())
}
fn numbered(main:u32,sub:u32)->String{if sub==0{main.to_string()}else{format!("{main}-{sub}")}}
fn road_text(f:&[&str],level:u32,main:u32,sub:u32)->Result<String,String>{
    let town=if f[4].ends_with('읍')||f[4].ends_with('면'){f[4]}else{""};
    let floor=match level{0=>"",1=>"지하 ",2=>"공중 ",3=>"수상 ",_=>return Err(format!("공식 주소 지상/지하 구분 오류 (코드: {level})"))};
    Ok(normalize(&format!("{} {} {} {} {}{}",f[2],f[3],town,f[10],floor,numbered(main,sub))))
}
fn lot_text(f:&[&str],mountain:u32,main:u32,sub:u32)->Result<String,String>{
    let prefix=match mountain{0=>"",1=>"산",_=>return Err("공식 주소 산여부 오류".into())};
    Ok(normalize(&format!("{} {} {} {} {}{}",f[2],f[3],f[4],f[5],prefix,numbered(main,sub))))
}
fn decode(bytes:&[u8],utf8:bool)->Result<String,String>{
    if utf8{return std::str::from_utf8(bytes).map(str::to_owned).map_err(|_|"공식 주소 UTF-8 인코딩 오류".into());}
    #[cfg(windows)]
    {
        use windows_sys::Win32::Globalization::{MultiByteToWideChar,MB_ERR_INVALID_CHARS};
        let len=i32::try_from(bytes.len()).map_err(|_|"공식 주소 행 길이 오류")?;
        unsafe{
            let count=MultiByteToWideChar(949,MB_ERR_INVALID_CHARS,bytes.as_ptr(),len,std::ptr::null_mut(),0);
            if count<=0{return Err("공식 주소 CP949 인코딩 오류".into());}
            let mut wide=vec![0u16;count as usize];
            if MultiByteToWideChar(949,MB_ERR_INVALID_CHARS,bytes.as_ptr(),len,wide.as_mut_ptr(),count)!=count{
                return Err("공식 주소 CP949 변환 실패".into());
            }
            String::from_utf16(&wide).map_err(|_|"공식 주소 문자 변환 실패".into())
        }
    }
    #[cfg(not(windows))]
    Err("이 환경에서는 CP949 원본 변환을 지원하지 않습니다.".into())
}
// Report completed TXT records and actual consumed bytes, without a second full scan.
struct ImportProgress{records:u64,bytes:u64,total:u64,search_write_error:Option<String>}
impl ImportProgress{
    fn report(&self){
        let percent=(self.bytes.saturating_mul(100)/self.total.max(1)).min(99);
        show_status(format!("주소 데이터베이스 반영 중 / 주소와 관련 지번 {}건 처리 / 원본 읽기 {}%",self.records,percent));
    }
}
fn rows(file:&Path,width:usize,progress:&mut ImportProgress,mut consume:impl FnMut(&[&str],&mut Option<String>)->Result<(),String>)->Result<u64,String>{
    let mut reader=BufReader::new(File::open(file).map_err(io_error)?);
    let mut bytes=Vec::new();let mut count=0;
    // The official raw TXT uses CP949; UTF-8 is accepted with a BOM.
    // Never switch character encodings between rows in the same file.
    let mut utf8=cfg!(not(windows));let mut first=true;
    loop{
        bytes.clear();
        let read=reader.read_until(b'\n',&mut bytes).map_err(io_error)?;
        if read==0{break;}
        progress.bytes+=read as u64;
        if bytes.len()>16384{return Err("공식 주소 자료 행 길이 초과".into());}
        while matches!(bytes.last(),Some(b'\r'|b'\n')){bytes.pop();}
        if bytes.is_empty(){continue;}
        if first{first=false;if bytes.starts_with(&[0xef,0xbb,0xbf]){utf8=true;}}
        let line=decode(&bytes,utf8)?;
        let mut fields:Vec<_>=line.trim_start_matches('\u{feff}').split('|').collect();
        if fields.len()==width+1&&fields.last()==Some(&""){fields.pop();}
        if fields.len()!=width{return Err("공식 주소 TXT 필드 수가 일치하지 않습니다.".into());}
        consume(&fields,&mut progress.search_write_error)?;count+=1;progress.records+=1;
        if progress.records%10_000==0{progress.report();}
    }
    progress.report();
    Ok(count)
}
fn active(code:&str,full:bool)->Result<i32,String>{
    match code{"" if full=>Ok(1),"31"|"34"=>Ok(1),"63" if !full=>Ok(0),_=>Err("공식 주소 이동사유코드를 확인하세요.".into())}
}
fn address_write_error(error:rusqlite::Error,slot:&mut Option<String>)->String{
    if crate::address_search::recoverable_write_error(&error){*slot=Some(error.to_string());}
    db_error(error)
}
fn addresses(tx:&Transaction<'_>,file:&Path,full:bool,progress:&mut ImportProgress)->Result<(u64,i64),String>{
    let mut stmt=tx.prepare_cached("INSERT INTO addresses VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15)
      ON CONFLICT(id,road_code,level,main,sub) DO UPDATE SET road=excluded.road,jibun=excluded.jibun,
      postcode=excluded.postcode,legal_code=excluded.legal_code,province=excluded.province,district=excluded.district,
      town=excluded.town,village=excluded.village,building=excluded.building,active=excluded.active
      WHERE (addresses.road,addresses.jibun,addresses.postcode,addresses.legal_code,addresses.province,addresses.district,
      addresses.town,addresses.village,addresses.building,addresses.active) IS NOT
      (excluded.road,excluded.jibun,excluded.postcode,excluded.legal_code,excluded.province,excluded.district,
      excluded.town,excluded.village,excluded.building,excluded.active)").map_err(|e|address_write_error(e,&mut progress.search_write_error))?;
    let mut retire=tx.prepare_cached("UPDATE addresses SET active=0 WHERE id=?1 AND road_code=?2 AND level=?3 AND main=?4 AND sub=?5 AND active=1").map_err(|e|address_write_error(e,&mut progress.search_write_error))?;
    let mut prior=tx.prepare_cached("SELECT 1 FROM addresses WHERE id=?1 AND road_code=?2 AND level=?3 AND main=?4 AND sub=?5 AND active=1").map_err(db_error)?;
    let mut delta=0i64;
    let count=rows(file,24,progress,|f,write_error|{
        if !digits(f[0])||f[0].len()>26||f[9].len()!=12||!digits(f[9]){return Err("도로명주소 식별키 오류".into());}
        let level=number(f[11])?;let main=number(f[12])?;let sub=number(f[13])?;
        let state=active(f[20],full)?;
        if state==0{
            delta-=retire.execute(params![f[0],f[9],level,main,sub]).map_err(|e|address_write_error(e,write_error))? as i64;
            return Ok(());
        }
        if f[1].len()!=10||!digits(f[1])||f[2].is_empty()||f[10].is_empty()||(!f[16].is_empty()&&!postal(f[16])){
            return Err("도로명주소 필수 속성 형식 오류".into());
        }
        let road=road_text(f,level,main,sub)?;
        let jibun=lot_text(f,number(f[6])?,number(f[7])?,number(f[8])?)?;
        let building=if f[22].is_empty(){f[21]}else{f[22]};
        if !full&&prior.query_row(params![f[0],f[9],level,main,sub],|r|r.get::<_,i32>(0)).optional().map_err(db_error)?.is_none(){delta+=1;}
        stmt.execute(params![f[0],f[9],level,main,sub,road,jibun,f[16],f[1],f[2],f[3],f[4],f[5],building,state]).map_err(|e|address_write_error(e,write_error))?;
        Ok(())
    })?;
    Ok((count,delta))
}
fn related(tx:&Transaction<'_>,file:&Path,full:bool,progress:&mut ImportProgress)->Result<u64,String>{
    let mut stmt=tx.prepare_cached("INSERT INTO related_lots VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)
      ON CONFLICT(id,legal_code,mountain,main,sub) DO UPDATE SET road_code=excluded.road_code,
      level=excluded.level,road_main=excluded.road_main,road_sub=excluded.road_sub,jibun=excluded.jibun,active=excluded.active
      WHERE (related_lots.road_code,related_lots.level,related_lots.road_main,related_lots.road_sub,related_lots.jibun,related_lots.active)
      IS NOT (excluded.road_code,excluded.level,excluded.road_main,excluded.road_sub,excluded.jibun,excluded.active)").map_err(|e|address_write_error(e,&mut progress.search_write_error))?;
    let mut retire=tx.prepare_cached("UPDATE related_lots SET active=0 WHERE id=?1 AND legal_code=?2 AND mountain=?3 AND main=?4 AND sub=?5 AND active=1").map_err(|e|address_write_error(e,&mut progress.search_write_error))?;
    rows(file,14,progress,|f,write_error|{
        if !digits(f[0])||f[0].len()>26||f[1].len()!=10||!digits(f[1]){return Err("관련지번 식별키 오류".into());}
        let mountain=number(f[6])?;let main=number(f[7])?;let sub=number(f[8])?;
        let state=active(f[13],full)?;
        if state==0{
            retire.execute(params![f[0],f[1],mountain,main,sub]).map_err(|e|address_write_error(e,write_error))?;
            return Ok(());
        }
        if f[9].len()!=12||!digits(f[9]){return Err("관련지번 도로명코드 오류".into());}
        let jibun=lot_text(f,mountain,main,sub)?;
        stmt.execute(params![f[0],f[1],mountain,main,sub,f[9],number(f[10])?,number(f[11])?,number(f[12])?,jibun,state]).map_err(|e|address_write_error(e,write_error))?;
        Ok(())
    })
}
type Pair=(Option<PathBuf>,Option<PathBuf>);
fn files(folder:&Path,full:bool)->Result<BTreeMap<String,Pair>,String>{
    let mut pairs:BTreeMap<String,Pair>=BTreeMap::new();
    for entry in fs::read_dir(folder).map_err(io_error)?{
        let entry=entry.map_err(io_error)?;
        if !entry.file_type().map_err(io_error)?.is_file(){continue;}
        let name=entry.file_name().to_string_lossy().to_ascii_lowercase();
        let Some(stem)=name.strip_suffix(".txt")else{continue};
        let (key,lot)=if full{
            if let Some(region)=stem.strip_prefix("jibun_rnaddrkor_"){(region.to_owned(),true)}
            else if let Some(region)=stem.strip_prefix("rnaddrkor_"){(region.to_owned(),false)}
            else{continue}
        }else{
            let Some(rest)=stem.strip_prefix("alterd.jusukr.")else{continue};
            if let Some(day)=rest.strip_suffix(".th_sgco_rnadr_mst"){(day.to_owned(),false)}
            else if let Some(day)=rest.strip_suffix(".th_sgco_rnadr_lnbr"){(day.to_owned(),true)}
            else{continue}
        };
        if key.is_empty()||key=="mod"{return Err("전체분과 변동분을 구분하여 선택하세요.".into());}
        let pair=pairs.entry(key).or_default();
        let slot=if lot{&mut pair.1}else{&mut pair.0};
        if slot.replace(entry.path()).is_some(){return Err("동일한 공식 자료가 중복되었습니다.".into());}
    }
    if pairs.is_empty()||pairs.values().any(|(a,b)|a.is_none()||b.is_none()){
        return Err("도로명주소 및 관련지번 TXT 전체 쌍이 필요합니다.".into());
    }
    Ok(pairs)
}
fn install_full(tx:&Transaction<'_>,folder:&Path,day:&str,progress:&mut ImportProgress)->Result<(),String>{
    let _=date(day)?;
    let pairs=files(folder,true)?;
    // Whole-country files are expected, not an individual province. Do not
    // claim completeness from a filename alone; require the full regional set.
    if pairs.len()<16{return Err("전국 전체분의 시도별 주소와 관련 지번 파일을 모두 준비하세요.".into());}
    tx.execute_batch(SCHEMA).map_err(db_error)?;
    tx.execute_batch("DELETE FROM related_lots; DELETE FROM addresses;").map_err(db_error)?;
    let mut count=0;
    let mut provinces=BTreeSet::new();
    for (a,b) in pairs.values(){
        let (n,_)=addresses(&tx,a.as_ref().unwrap(),true,progress)?;
        if n==0{return Err("비어 있는 전국 주소 전체분이 있습니다.".into());}
        count+=n;
        related(&tx,b.as_ref().unwrap(),true,progress)?;
    }
    {
        let mut stmt=tx.prepare("SELECT DISTINCT province FROM addresses").map_err(db_error)?;
        let names=stmt.query_map([],|r|r.get::<_,String>(0)).map_err(db_error)?;
        for name in names{provinces.insert(name.map_err(db_error)?);}
    }
    if provinces.len()<16||count<1_000_000{return Err("전국 주소 전체분의 범위가 부족합니다.".into());}
    set_meta(&tx,"regions",&provinces.len().to_string())?;
    set_meta(&tx,"date",day)?;
    set_meta(&tx,"source","juso-rnaddrkor-v1")?;
    // A full import counts actual unique active keys once, not raw TXT rows.
    let count:i64=tx.query_row("SELECT COUNT(*) FROM addresses WHERE active=1",[],|r|r.get(0)).map_err(db_error)?;
    set_meta(tx,"addressCount",&count.to_string())?;
    Ok(())
}
fn apply_daily(tx:&Transaction<'_>,folder:&Path,progress:&mut ImportProgress)->Result<(),String>{
    let pairs=files(folder,false)?;
    if meta(&tx,"source")?.as_deref()!=Some("juso-rnaddrkor-v1"){return Err("주소 전체분을 먼저 설치하세요.".into());}
    let mut last=date(&meta(&tx,"date")?.ok_or("주소 전체분 기준일이 없습니다.")?)?;
    let mut count=match meta(tx,"addressCount")?{
        Some(value)=>value.parse::<i64>().ok().filter(|n|*n>=0).ok_or("주소 DB 활성 건수 오류")?,
        // Only a legacy database without metadata needs a one-time baseline.
        None=>tx.query_row("SELECT COUNT(*) FROM addresses WHERE active=1",[],|r|r.get(0)).map_err(db_error)?,
    };
    for (day,(a,b)) in pairs{
        let next=date(&day)?;
        if Some(next)!=last.succ_opt(){
            return Err("일변동분 날짜가 연속되지 않습니다. 누락분을 준비하세요. 과거 정정 자료는 최신 전체분으로 재설치해야 합니다.".into());
        }
        let (_,delta)=addresses(&tx,a.as_ref().unwrap(),false,progress)?;
        count=count.checked_add(delta).filter(|n|*n>=0).ok_or("주소 DB 활성 건수 오류")?;
        related(&tx,b.as_ref().unwrap(),false,progress)?;
        set_meta(&tx,"date",&day)?;
        last=next;
    }
    set_meta(tx,"addressCount",&count.to_string())?;
    Ok(())
}
const NORMALIZED_INDEXES:&str="
CREATE INDEX IF NOT EXISTS addresses_road_compact ON addresses(replace(road,' ','')) WHERE active=1;
CREATE INDEX IF NOT EXISTS addresses_jibun_compact ON addresses(replace(jibun,' ','')) WHERE active=1;
CREATE INDEX IF NOT EXISTS related_jibun_compact ON related_lots(replace(jibun,' ','')) WHERE active=1;";
const FUZZY_INDEXES:&str="
CREATE INDEX IF NOT EXISTS addresses_road_number_region ON addresses(substr(road,length(rtrim(road,'0123456789-'))+1),replace(road,' ','')) WHERE active=1;
CREATE INDEX IF NOT EXISTS addresses_jibun_number_region ON addresses(substr(jibun,length(rtrim(jibun,'0123456789-'))+1),replace(jibun,' ','')) WHERE active=1;
CREATE INDEX IF NOT EXISTS related_jibun_number_region ON related_lots(substr(jibun,length(rtrim(jibun,'0123456789-'))+1),replace(jibun,' ','')) WHERE active=1;";
fn search_ready(conn:&Connection)->Result<bool,String>{
    Ok(matches!(meta(conn,"addressSearchVersion")?.as_deref(),Some("1"|"2")))
}
fn fuzzy_ready(conn:&Connection)->Result<bool,String>{
    Ok(meta(conn,"addressSearchVersion")?.as_deref()==Some("2"))
}
fn ensure_search_indexes(tx:&Transaction<'_>)->Result<(),String>{
    if fuzzy_ready(tx)?{return Ok(());}
    show_status("주소 정규화 검색 인덱스 구성 중".into());
    if !search_ready(tx)?{tx.execute_batch(NORMALIZED_INDEXES).map_err(db_error)?;}
    tx.execute_batch(FUZZY_INDEXES).map_err(db_error)?;
    set_meta(tx,"addressSearchVersion","2")
}
fn upgrade_search_indexes()->Result<(),String>{
    // An unchanged manifest with current indexes requires no write connection.
    if fuzzy_ready(&open_read()?)?{return Ok(());}
    let mut conn=open_write()?;
    let tx=conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(db_error)?;
    ensure_search_indexes(&tx)?;
    tx.commit().map_err(db_error)
}
// Independent, optional user-search indexes. Keep the original address
// verification upgrade and official data commit intact even if this fails.
// Caller owns the existing SYNC_LOCK; daily DML maintains installed indexes.
fn upgrade_user_search_indexes()->Result<(),String>{
    if crate::address_search::ready(&open_read()?)?{return Ok(())}
    show_status("사용자 주소 검색 인덱스 구성 중".into());
    let mut conn=open_write()?;
    let tx=conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(db_error)?;
    crate::address_search::install_indexes(&tx)?;
    tx.commit().map_err(db_error)
}
fn status()->Result<String,String>{
    if !path()?.is_file(){return Ok("주소 데이터 미설치".into());}
    let conn=open_read()?;
    let Some(day)=meta(&conn,"date")? else{return Ok("주소 데이터 미설치".into())};
    let count=meta(&conn,"addressCount")?.unwrap_or_else(||"미확인".into());
    let regions=meta(&conn,"regions")?.unwrap_or_else(||"미확인".into());
    Ok(installed_data_summary(&day,&regions,&count))
}
fn installed_data_summary(day:&str,regions:&str,count:&str)->String{
    let day=date(day).map(|value|value.format("%Y-%m-%d").to_string()).unwrap_or_else(|_|day.to_owned());
    let regions=regions.parse::<u32>().ok().map(|value|format!("{value}개 시도")).unwrap_or_else(||"시도 수 미확인".into());
    let count=count.parse::<i64>().ok().filter(|value|*value>=0)
        .map(|value|format!("{}건",crate::display_format::display_money_number(value))).unwrap_or_else(||"미확인".into());
    format!("기준일 {day}  / {regions}  / 사용 가능 주소 {count}")
}

#[test]
fn installed_data_summary_formats_date_and_counts(){
    assert_eq!(installed_data_summary("20261215","16","6428955"),
        "기준일 2026-12-15  / 16개 시도  / 사용 가능 주소 6,428,955건");
    assert!(!installed_data_summary("20261215","미확인","미확인").contains("미확인건"));
}

fn field<'a>(v:&'a Value,key:&str)->&'a str{v[key].as_str().unwrap_or("")}
// Reuse the same active composite-key join for exact and formatting-equivalent
// searches. Include the matched spelling (also for related lots) in the union.
fn address_matches(tx:&Transaction<'_>,keys:&[String],normalized:bool)->Result<Vec<Value>,String>{
    // At most 17 provinces plus the entered and alias keys. Numbered
    // parameters are reused across all three indexed address sources.
    if keys.is_empty()||keys.len()>PROVINCE_ALIASES.len()+2{return Err("주소 검색 범위를 확인하세요.".into());}
    let placeholders=(1..=keys.len()).map(|n|format!("?{n}")).collect::<Vec<_>>().join(",");
    let road=if normalized{"replace(road,' ','')"}else{"road"};
    let lot=if normalized{"replace(jibun,' ','')"}else{"jibun"};
    let sql=format!("WITH matches AS (
        SELECT id,road_code,level,main,sub,road AS matched FROM addresses WHERE {road} IN ({placeholders}) AND active=1
        UNION SELECT id,road_code,level,main,sub,jibun FROM addresses WHERE {lot} IN ({placeholders}) AND active=1
        UNION SELECT id,road_code,level,road_main,road_sub,jibun FROM related_lots WHERE {lot} IN ({placeholders}) AND active=1
      ) SELECT a.id,a.road,a.jibun,a.postcode,a.legal_code,a.road_code,a.building,a.province,a.district,a.town,a.village,m.matched
      FROM matches m JOIN addresses a USING(id,road_code,level,main,sub) WHERE a.active=1 LIMIT 2");
    let mut stmt=tx.prepare(&sql).map_err(db_error)?;
    let rows=stmt.query_map(rusqlite::params_from_iter(keys.iter()),|r|Ok(json!({
        "roadAddressManagementNo":r.get::<_,String>(0)?,"roadAddress":r.get::<_,String>(1)?,
        "jibunAddress":r.get::<_,String>(2)?,"postcode":r.get::<_,String>(3)?,
        "administrativeCode":r.get::<_,String>(4)?,"roadCode":r.get::<_,String>(5)?,
        "buildingName":r.get::<_,String>(6)?,"province":r.get::<_,String>(7)?,
        "district":r.get::<_,String>(8)?,"town":r.get::<_,String>(9)?,"village":r.get::<_,String>(10)?,
        "matchedAddress":r.get::<_,String>(11)?
    }))).map_err(db_error)?.collect::<rusqlite::Result<Vec<_>>>().map_err(db_error)?;
    Ok(rows)
}
pub(crate) fn lookup_exact_address(keyword:&str,address:&str,existing_postcode:&str)->Result<Value,String>{
    let query=normalize(keyword);
    if query.is_empty()||query.chars().count()>160||keyword.chars().any(char::is_control){return Err("검색할 기본 주소를 확인하세요.".into());}
    let end=base_boundary(&query,address).ok_or("입력한 기본 주소가 현재 주소와 일치하지 않습니다.")?;
    let mut conn=open_read()?;
    let tx=conn.transaction().map_err(db_error)?;
    lookup_in_snapshot(&tx,&query,address,end,existing_postcode)
}
// Only an explicit selection reaches this read-only recheck. Reject a
// candidate from another revision of the official data rather than editing
// an address on the basis of an obsolete search result.
pub(crate) fn verify_review_candidate(row:&Value,request:&Value)->Result<Value,String>{
    let review=&row["addressReview"];
    let candidate=&request["candidate"];
    if !matches!(review["kind"].as_str(),Some("NEAR_ADDRESS"|"POSTCODE_CONFLICT"))||review!=&request["review"]||
        review["sourceAddress"]!=row["address"]||field(review,"sourcePostcode")!=field(row,"postcode")||
        !review["candidates"].as_array().is_some_and(|v|v.contains(candidate)){
        return Err("주소 보정 후보가 변경되었습니다.".into());
    }
    let base=field(candidate,"baseAddress");
    let address=field(candidate,"address");
    let code=field(candidate,"postcode");
    let mut result=lookup_exact_address(base,address,code)?;
    if result["normalizedAddress"]!=candidate["address"]||result["postcode"]!=candidate["postcode"]||
        result["officialAddress"]["dataDate"]!=review["dataDate"]||
        numeric_runs(field(row,"address"))!=numeric_runs(address){
        return Err("공식 주소 또는 자료 기준일이 변경되었습니다. 주소를 다시 확인하세요.".into());
    }
    result["officialAddress"]["verifiedAddress"]=json!(address);
    Ok(result)
}
const NO_ADDRESS_MATCH:&str="공식 주소가 정확히 한 건 일치하지 않습니다.";
const AMBIGUOUS_ADDRESS_MATCH:&str="공식 주소 후보가 여러 건입니다. 행정구역을 포함한 기본 주소를 확인하세요.";
const UNSUPPORTED_ADDRESS_MATCH:&str="입력한 행정구역과 주소 번호를 유지하는 공식 주소를 확인할 수 없습니다.";
fn directory_match(tx:&Transaction<'_>,query:&str)->Result<Value,String>{
    let mut rows=address_matches(tx,&[query.to_owned()],false)?;
    // Exact matches take precedence. If normalization is required, consider
    // all allowed keys together so an ambiguous provincial alias cannot
    // hide another address reached by restoring an omitted province.
    if rows.is_empty(){
        if !search_ready(tx)?{return Err("주소 정규화 검색 인덱스 준비 중입니다. 시스템에서 주소 데이터를 업데이트하세요.".into());}
        let keys=normalized_candidate_keys(query);
        rows=address_matches(tx,&keys,true)?;
    }
    // Two results suffice to prove ambiguity; never choose the first one.
    if rows.len()>1{return Err(AMBIGUOUS_ADDRESS_MATCH.into());}
    let info=rows.pop().ok_or(NO_ADDRESS_MATCH)?;
    if !is_supported_candidate(query,field(&info,"matchedAddress")){
        return Err(UNSUPPORTED_ADDRESS_MATCH.into());
    }
    if !postal(field(&info,"postcode")){return Err("공식 우편번호가 확인되지 않았습니다.".into());}
    Ok(info)
}
// The directory record is shared only within one read snapshot. The
// suffix and verified address still belong to the individual row.
fn address_match_result(mut info:Value,address:&str,end:usize,verified_at:&str,data_date:&str)->Value{
    let matched=field(&info,"matchedAddress");
    let code=field(&info,"postcode").to_owned();
    let normalized_address=format!("{matched}{}",&address[end..]);
    info["detailAddress"]=json!(address[end..].trim_start());
    // The lookup alone does not edit any saved or confirmed address.
    info["verifiedAddress"]=json!(address);
    info["verifiedAt"]=json!(verified_at);
    info["dataDate"]=json!(data_date);
    json!({"postcode":code,"officialAddress":info,"normalizedAddress":normalized_address})
}
fn lookup_in_snapshot(tx:&Transaction<'_>,query:&str,address:&str,end:usize,existing_postcode:&str)->Result<Value,String>{
    let info=directory_match(tx,query)?;
    if !existing_postcode.trim().is_empty()&&existing_postcode.trim()!=field(&info,"postcode"){
        return Err("기존 우편번호와 공식 우편번호가 다릅니다.".into());
    }
    let verified_at=chrono::Utc::now().to_rfc3339();
    let data_date=meta(tx,"date")?.ok_or("주소 DB 기준일 누락")?;
    Ok(address_match_result(info,address,end,&verified_at,&data_date))
}


// Bounded lexical probes only: never classify the role of a source address.
fn source_administrative_token(word:&str)->bool{
    PROVINCE_ALIASES.iter().any(|(official,aliases)|*official==word||aliases.contains(&word))
        ||(word.chars().count()>=2&&word.chars().all(|c|('가'..='힣').contains(&c))
            &&word.ends_with(['시','군','구','읍','면','동','리']))
}
const SOURCE_ADDRESS_LIMIT:usize=256;
fn source_address_spans(raw:&str)->Option<Vec<(usize,usize)>>{
    static TERMINAL:OnceLock<regex::Regex>=OnceLock::new();
    let pattern=TERMINAL.get_or_init(||regex::Regex::new(
        r"[가-힣A-Za-z0-9\x{00B7}.]+(?:대로|로|길|동|리|읍|면)[ \t]*(?:(?:지하|공중|수상|산)[ \t]*)?[0-9]+(?:-[0-9]+)?"
    ).expect("source address terminal"));
    // One intact written token may contain the administrative hierarchy
    // and road/lot name. Probe that token, never enumerate its substrings.
    static COMPACT_ADMIN:OnceLock<regex::Regex>=OnceLock::new();
    let compact_admin=COMPACT_ADMIN.get_or_init(||regex::Regex::new(
        r"^[가-힣]{2,}(?:시|군|구|읍|면|동|리)[가-힣]"
    ).expect("compact administrative token"));
    let mut spans=Vec::new();
    let mut offset=0;
    let mut previous_admin=None;
    for physical in raw.split_inclusive('\n'){
        let line=physical.trim_end_matches(['\r','\n']);
        for terminal in pattern.find_iter(line){
            if line[..terminal.start()].chars().next_back().is_some_and(|c|
                !c.is_whitespace()&&!matches!(c,':'|'：'|'|'|';'|'；'|'['|']'|'('|')'|','))
                ||line[terminal.end()..].chars().next().is_some_and(|c|c.is_alphanumeric()||c=='-'){continue;}
            let prefix=line[..terminal.start()].rsplit(|c|matches!(c,':'|'：'|'|'|';'|'；'|'['|']'|'('|')'|',')).next().unwrap_or("");
            let mut start=terminal.start();
            let mut count=0;
            for word in prefix.split_whitespace().rev(){
                if !source_administrative_token(word){break;}
                count+=1;
                if count>6{break;}
                start=word.as_ptr() as usize-line.as_ptr() as usize;
            }
            let compact_start=count==0&&(compact_admin.is_match(terminal.as_str())
                ||PROVINCE_ALIASES.iter().any(|(official,aliases)|
                    std::iter::once(*official).chain(aliases.iter().copied())
                        .any(|prefix|terminal.as_str().strip_prefix(prefix)
                            .is_some_and(|tail|tail.chars().next().is_some_and(|c|('가'..='힣').contains(&c))))));
            // An adjacent administrative-only line and a bare road/lot
            // number at the start of this line can be queried as one
            // original span. The core treats it as review-only, never as
            // a synthesized single-line field or a delivery owner.
            let absolute_start=if count==0&&!compact_start{
                if !line[..terminal.start()].trim().is_empty(){continue;}
                let Some(previous)=previous_admin else{continue;};
                previous
            }else{offset+start};
            let absolute_end=offset+terminal.end();
            if count>6||raw[absolute_start..absolute_end].chars().count()>160
                ||spans.last().is_some_and(|&(_,end)|end>absolute_start){continue;}
            if spans.len()==SOURCE_ADDRESS_LIMIT{return None;}
            spans.push((absolute_start,absolute_end));
        }
        let admin=line.trim();
        let count=admin.split_whitespace().count();
        previous_admin=(count>0&&count<=6&&admin.split_whitespace().all(source_administrative_token))
            .then(||offset+line.len()-line.trim_start().len());
        offset+=physical.len();
    }
    Some(spans)
}

// ADDR-03B: immutable observation, not a selected candidate, recipient
// assignment, or employee-confirmed learning fact. No replay/remote DB IO.
pub(crate) fn official_source_evidence(raw:&str)->Option<Value>{
    if cfg!(test)||!cfg!(windows){return None;}
    let spans=source_address_spans(raw)?;
    if spans.is_empty(){return None;}
    let mut conn=open_read().ok()?;
    conn.busy_timeout(Duration::ZERO).ok()?;
    let tx=conn.transaction().ok()?;
    let data_date=meta(&tx,"date").ok().flatten()?;
    let mut cache=BTreeMap::<String,Option<Value>>::new();
    let mut candidates=Vec::new();
    // Spans are ordered and nonoverlapping: convert the physical byte
    // boundaries to the existing UTF-16 wire coordinates in one pass.
    let (mut last_byte,mut last_utf16)=(0,0);
    for (start,end) in spans{
        if start<last_byte{return None;}
        let source=&raw[start..end];
        let query=normalize(source);
        if !cache.contains_key(&query){
            let observation=match lookup_in_snapshot(&tx,&query,&query,query.len(),""){
                Ok(result)=>{
                    let info=&result["officialAddress"];
                    Some(json!({
                        "kind":if field(info,"matchedAddress")==query{"EXACT"}else{"NORMALIZED"},
                        "roadAddressManagementNo":info["roadAddressManagementNo"],
                        "roadCode":info["roadCode"],"matchedAddress":info["matchedAddress"],
                        "postcode":result["postcode"]
                    }))
                }
                Err(error) if error==AMBIGUOUS_ADDRESS_MATCH=>Some(json!({"kind":"AMBIGUOUS"})),
                Err(error) if error==NO_ADDRESS_MATCH||error==UNSUPPORTED_ADDRESS_MATCH=>None,
                Err(_)=>return None,
            };
            cache.insert(query.clone(),observation);
        }
        let from=last_utf16+raw[last_byte..start].encode_utf16().count();
        let to=from+source.encode_utf16().count();
        last_byte=end;
        last_utf16=to;
        if let Some(mut observation)=cache.get(&query).and_then(|v|v.clone()){
            observation["start"]=json!(from);
            observation["end"]=json!(to);
            observation["sourceText"]=json!(source);
            candidates.push(observation);
        }
    }
    (!candidates.is_empty()).then(||json!({"dataDate":data_date,"candidates":candidates}))
}

// Near matches are advisory only. Require a written province and a retained
// city/district (or Sejong locality), with a single final road/lot name.
struct NearBase<'a>{region:String,name:&'a str,kind:&'static str,level:&'a str,number:&'a str}
fn near_base(base:&str)->Option<NearBase<'_>>{
    static RE:OnceLock<regex::Regex>=OnceLock::new();
    let re=RE.get_or_init(||regex::Regex::new(r"^(.+?)\s+([가-힣A-Za-z0-9\x{00B7}.]+(?:대로|로|길|동|리|읍|면))\s*(?:(지하|공중|수상|산)\s*)?([0-9]+(?:-[0-9]+)?)$").expect("near address"));
    let caps=re.captures(base)?;
    let mut admin=caps.get(1)?.as_str().split_whitespace();
    let entered=admin.next()?;
    let province=PROVINCE_ALIASES.iter().find(|(official,aliases)|*official==entered||aliases.contains(&entered))?.0;
    let rest=admin.collect::<Vec<_>>();
    if rest.is_empty()||!rest.iter().all(|s|s.chars().count()>=2&&s.ends_with(['시','군','구','읍','면','동','리'])){return None;}
    if !rest[0].ends_with(['시','군','구'])&&province!="세종특별자치시"{return None;}
    let name=caps.get(2)?.as_str();
    let kind=if name.ends_with(['로','길']){"ROAD"}else{"LOT"};
    let level=caps.get(3).map_or("",|m|m.as_str());
    if (kind=="ROAD"&&level=="산")||(kind=="LOT"&&!matches!(level,""|"산")){return None;}
    Some(NearBase{region:format!("{province} {}",rest.join(" ")),name,kind,level,number:caps.get(4)?.as_str()})
}
pub(super) fn jamo(s:&str)->Vec<u32>{
    let mut out=Vec::new();
    for c in s.chars(){
        let n=c as u32;
        if (0xac00..=0xd7a3).contains(&n){
            let h=n-0xac00;
            out.extend([0x1100+h/588,0x1161+(h%588)/28]);
            if h%28!=0{out.push(0x11a7+h%28);}
        }else{out.push(n);}
    }
    out
}
pub(super) fn edit_distance(a:&[u32],b:&[u32])->usize{
    let mut row=(0..=b.len()).collect::<Vec<_>>();
    for (i,x) in a.iter().enumerate(){
        let mut diagonal=row[0];row[0]=i+1;
        for (j,y) in b.iter().enumerate(){
            let above=row[j+1];
            row[j+1]=(above+1).min(row[j]+1).min(diagonal+usize::from(x!=y));
            diagonal=above;
        }
    }
    row[b.len()]
}
fn near_score(a:&str,b:&str)->Option<(usize,usize)>{
    // Do not change numbers, Latin letters, punctuation, or the road/lot suffix.
    let suffix=|s:&str|s.chars().last();
    if suffix(a)!=suffix(b)||a==b||a.chars().count()<3||b.chars().count()<3
        ||a.chars().count()>40||b.chars().count()>40{return None;}
    let non_hangul=|s:&str|s.chars().filter(|c|!('가'..='힣').contains(c)).collect::<String>();
    if non_hangul(a)!=non_hangul(b)||numeric_runs(a)!=numeric_runs(b){return None;}
    let x=a.chars().map(|c|c as u32).collect::<Vec<_>>();
    let y=b.chars().map(|c|c as u32).collect::<Vec<_>>();
    let syllables=edit_distance(&x,&y);
    let parts=edit_distance(&jamo(a),&jamo(b));
    (syllables==1||(syllables<=2&&parts<=2)).then_some((syllables,parts))
}
fn near_address_review(tx:&Transaction<'_>,base:&str,address:&str,end:usize,postcode:&str)->Result<Option<Value>,String>{
    if !fuzzy_ready(tx)?{return Ok(None);}
    let Some(input)=near_base(base)else{return Ok(None);};
    let prefix=compact(&input.region);
    let upper=format!("{prefix}\u{10ffff}");
    // Equality on the terminal number and a range on the same indexed
    // region prefix. Never scan a nationwide table or rank a truncated set.
    let road="SELECT road AS matched,postcode FROM addresses
        WHERE active=1 AND substr(road,length(rtrim(road,'0123456789-'))+1)=?1
        AND replace(road,' ','')>=?2 AND replace(road,' ','')<?3 LIMIT 257";
    let lot="SELECT matched,postcode FROM (
        SELECT jibun AS matched,postcode FROM addresses
        WHERE active=1 AND substr(jibun,length(rtrim(jibun,'0123456789-'))+1)=?1
        AND replace(jibun,' ','')>=?2 AND replace(jibun,' ','')<?3
        UNION ALL SELECT l.jibun,a.postcode FROM related_lots l
        JOIN addresses a ON a.id=l.id AND a.road_code=l.road_code AND a.level=l.level
        AND a.main=l.road_main AND a.sub=l.road_sub
        WHERE l.active=1 AND a.active=1 AND substr(l.jibun,length(rtrim(l.jibun,'0123456789-'))+1)=?1
        AND replace(l.jibun,' ','')>=?2 AND replace(l.jibun,' ','')<?3
        ) LIMIT 257";
    let mut stmt=tx.prepare(if input.kind=="ROAD"{road}else{lot}).map_err(db_error)?;
    let rows=stmt.query_map([input.number,prefix.as_str(),upper.as_str()],|r|
        Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).map_err(db_error)?
        .collect::<rusqlite::Result<Vec<_>>>().map_err(db_error)?;
    if rows.len()>256{return Ok(None);}
    let mut ranked=BTreeMap::new();
    for (matched,code) in rows{
        let Some(candidate)=near_base(&matched)else{continue;};
        if candidate.region!=input.region||candidate.kind!=input.kind||candidate.level!=input.level
            ||candidate.number!=input.number||numeric_runs(base)!=numeric_runs(&matched)
            ||!postal(&code)||(!postcode.trim().is_empty()&&postcode.trim()!=code){continue;}
        let Some(score)=near_score(input.name,candidate.name)else{continue;};
        let proposed=format!("{matched}{}",&address[end..]);
        ranked.insert((score,proposed.clone(),code.clone()),json!({
            "address":proposed,"baseAddress":matched,"postcode":code,
            "syllableDistance":score.0,"jamoDistance":score.1
        }));
    }
    let total=ranked.len();
    if total==0{return Ok(None);}
    let candidates=ranked.into_values().take(5).collect::<Vec<_>>();
    Ok(Some(json!({"kind":"NEAR_ADDRESS","sourceAddress":address,"sourcePostcode":postcode,
        "dataDate":meta(tx,"date")?,"candidateCount":total,"candidates":candidates})))
}

// The existing recognizer owns the address and recipient relationship.
// Only an independently assigned single address is eligible for enrichment.
fn unconfirmed_recognized_address(row:&Value)->bool{
    let address=field(row,"address");
    !address.trim().is_empty()&&address.chars().count()<=240&&!address.chars().any(char::is_control)
        &&!row["confirmedFields"].as_array().is_some_and(|v|v.iter().any(|f|f=="address"||f=="postcode"))
        &&!row["officialAddress"].is_object()&&row["remoteDelivery"]["manual"]!=true
}
fn recognition_address_eligible(row:&Value)->bool{
    unconfirmed_recognized_address(row)
        &&!matches!(row["sourceMaterialStates"]["address"].as_str(),
            Some("MISSING"|"UNASSIGNED"|"UNRESOLVED"|"INCOMPLETE"))
}
fn single_recognized_address_source(row:&Value)->Option<&Value>{
    let address=field(row,"address");
    let mut candidates=row["candidates"].as_array()?.iter().filter(|c|c["field"]=="address");
    let candidate=candidates.next()?;
    if candidates.next().is_some()||normalize(field(candidate,"value"))!=normalize(address){return None;}
    let mut sources=row["sources"].as_array()?.iter().filter(|s|s["field"]=="address");
    let source=sources.next()?;
    if sources.next().is_some()||source["recipientId"]!=row["id"]
        ||source["start"].as_u64().zip(source["end"].as_u64()).is_none_or(|(a,b)|a>=b){return None;}
    Some(source)
}
fn recognized_base(row:&Value)->Option<(&str,usize)>{
    if !recognition_address_eligible(row){return None;}
    single_recognized_address_source(row)?;
    address_base(row)
}
// A local core proof is an already selected base/detail relationship,
// not a new ownership decision. Check its original-coordinate references
// and the exact projected address before using it for directory lookup.
fn recognized_multiline_base<'a>(row:&'a Value,proof:&Value,recognition:&Value,raw:&str)->Option<(&'a str,usize)>{
    if !recognition_address_eligible(row)||proof["recipientId"]!=row["id"]||proof["postcodeConflict"]!=false{return None;}
    let owner=field(row,"id");
    if owner.is_empty(){return None;}
    let details=proof["details"].as_array().filter(|v|!v.is_empty())?;
    let candidates=row["candidates"].as_array()?;
    let sources=row["sources"].as_array()?;
    let all=recognition["candidates"].as_array()?;
    let count=details.len().checked_add(1)?;
    if candidates.iter().filter(|v|v["field"]=="address").count()!=count
        ||sources.iter().filter(|v|v["field"]=="address").count()!=count
        ||all.iter().filter(|v|v["kind"]=="address"&&v["recipientId"]==row["id"]).count()!=count{return None;}
    let mut values=Vec::with_capacity(count);
    let mut units=raw.encode_utf16();
    let mut last_end=0usize;
    for reference in std::iter::once(&proof["base"]).chain(details){
        let id=reference["id"].as_str().filter(|s|!s.is_empty())?;
        let unique=|v:&Value|v["id"].as_str()==Some(id);
        let mut matches=candidates.iter().filter(|v|unique(v)&&v["field"]=="address");
        let candidate=matches.next()?;
        if matches.next().is_some(){return None;}
        let start=usize::try_from(candidate["start"].as_u64()?).ok()?;
        let end=usize::try_from(candidate["end"].as_u64()?).ok()?;
        if start<last_end||end<=start{return None;}
        let mut matches=all.iter().filter(|v|unique(v));
        let original=matches.next()?;
        if matches.next().is_some()||original["kind"]!="address"||original["recipientId"]!=row["id"]
            ||original["start"]!=candidate["start"]||original["end"]!=candidate["end"]
            ||original["value"]!=candidate["value"]{return None;}
        let mut matches=sources.iter().filter(|v|v["field"]=="address"&&
            v["start"]==candidate["start"]&&v["end"]==candidate["end"]);
        let source=matches.next()?;
        if matches.next().is_some()||source["recipientId"]!=row["id"]||source["targetId"]!=row["id"]
            ||source["text"]!=original["text"]{return None;}
        let text=source["text"].as_str()?;
        let value=candidate["value"].as_str().filter(|v|!v.trim().is_empty())?;
        // Preserve the exact original range (including supplementary
        // Unicode characters); advance once through the ordered UTF-16
        // spans, with no second geometry index.
        if text.encode_utf16().count()!=end-start||
            !units.by_ref().skip(start-last_end).take(end-start).eq(text.encode_utf16())
            ||value!=text{return None;}
        last_end=end;
        values.push(value);
    }
    let address=field(row,"address");
    if values.join(" ")!=address{return None;}
    let detail=field(&row["addressParts"],"detail");
    if detail.is_empty(){return None;}
    let base=address.strip_suffix(detail)?.trim_end();
    let end=base_boundary(base,address)?;
    let first=*values.first()?;
    // The first selected source must contain the whole base. Its inline
    // suffix (if any) still passes the existing conservative boundary
    // checks; only the separately proven detail rows may bypass the
    // legacy heuristic about a lot-looking numeric unit.
    let inline=first.strip_prefix(base)?.trim_start();
    let first_row=json!({"address":first,"addressParts":{"detail":inline}});
    let (checked,checked_end)=address_base(&first_row)?;
    if checked!=base||checked_end!=end{return None;}
    Some((base,end))
}
// Share the same conservative base/detail boundary for recognized and
// explicitly edited delivery addresses. Ownership is decided by the caller.
fn address_base(row:&Value)->Option<(&str,usize)>{
    let address=field(row,"address");
    if address.trim().is_empty()||address.chars().count()>240||address.chars().any(char::is_control){return None;}
    // A split is allowed only at an address number boundary. If the original
    // recognizer supplied a detail suffix, preserve that exact suffix.
    static BASE:OnceLock<regex::Regex>=OnceLock::new();
    let pattern=BASE.get_or_init(||regex::Regex::new(r"(?:대로|로|길|동|리|읍|면)\s*(?:(?:지하|공중|수상|산)\s*)?[0-9]+(?:-[0-9]+)?").expect("address number"));
    let detail=field(&row["addressParts"],"detail");
    let base=if detail.is_empty(){address.trim_end()}else{
        address.strip_suffix(detail)?.trim_end()
    };
    let mut matches=pattern.find_iter(base);
    let found=matches.next()?;
    if matches.next().is_some()||found.end()!=base.len(){return None;}
    if !detail.is_empty(){
        // Do not fold a second possible destination into the detail suffix.
        // A detail beginning with a numeric building/floor/unit is safe;
        // otherwise require no independent road/lot-number pattern.
        static UNIT:OnceLock<regex::Regex>=OnceLock::new();
        let unit=UNIT.get_or_init(||regex::Regex::new(r"^[0-9]+(?:-[0-9]+)?\s*(?:동|층|호)(?:\s|$|[0-9])").expect("detail unit"));
        if pattern.is_match(detail)&&!unit.is_match(detail){return None;}
        static ROAD:OnceLock<regex::Regex>=OnceLock::new();
        let road=ROAD.get_or_init(||regex::Regex::new(r"(?:대로|로|길)\s*(?:(?:지하|공중|수상)\s*)?[0-9]+").expect("detail road"));
        if road.is_match(detail){return None;}
    }
    let end=base_boundary(base,address)?;
    Some((base,end))
}
// Both single-row saves and reviewed reconciliation use the same base
// boundary and indexed lookup. Do not change the stored address spelling.
fn master_address_base(address:&str)->Result<Option<(String,usize)>,String>{
    let assessment=crate::gateway::rules::execute("assess_delivery_address",json!({"value":address}))?;
    let candidate=json!({"address":address,"addressParts":assessment["addressParts"]});
    Ok(address_base(&candidate).map(|(base,end)|(base.to_owned(),end)))
}
#[cfg(windows)]
fn master_address_bound(row:&Value)->bool{
    let info=&row["officialAddress"];
    let code=field(row,"postcode");
    postal(code)&&field(info,"verifiedAddress")==field(row,"address")
        &&field(info,"postcode")==code
        &&!field(info,"roadAddressManagementNo").is_empty()
        &&!field(info,"roadCode").is_empty()
        &&!field(info,"matchedAddress").is_empty()
        &&!field(info,"verifiedAt").is_empty()
        &&NaiveDate::parse_from_str(field(info,"dataDate"),"%Y%m%d").is_ok()
}
// Cache only identical original address/number pairs inside one read snapshot.
fn master_address_observation(tx:&Transaction<'_>,address:&str,postcode:&str)->Result<Value,String>{
    let (base,end)=master_address_base(address)?.ok_or("공식 기본주소를 확인하지 못했습니다.")?;
    lookup_in_snapshot(tx,&normalize(&base),address,end,postcode)
        .map(|result|result["officialAddress"].clone())
}

/// Explicitly requested read-only review, never a startup or daily job.
/// Limit approved updates to the existing review table's visible 500 rows.
#[cfg(windows)]
pub(crate) fn preview_client_addresses(clients:&[Value])->Result<Value,String>{
    let mut conn=open_read()?;
    conn.busy_timeout(Duration::ZERO).map_err(db_error)?;
    let tx=conn.transaction().map_err(db_error)?;
    let date=meta(&tx,"date")?.ok_or("주소 DB 기준일 누락")?;
    let mut cache=BTreeMap::<(String,String),Result<Value,String>>::new();
    let mut updates=Vec::new();
    let mut skipped=Vec::new();
    for row in clients{
        let id=field(row,"id");
        let address=field(row,"address");
        let postcode=field(row,"postcode");
        if id.is_empty()||address.trim().is_empty()||master_address_bound(row)
            ||!matches!(row.get("deletedAt"),None|Some(Value::Null))
                &&row["deletedAt"]!=false&&row["deletedAt"]!=""{continue;}
        let key=(address.to_owned(),postcode.to_owned());
        let observation=cache.entry(key).or_insert_with(||master_address_observation(&tx,address,postcode));
        let mut entry=json!({"id":id,"address":address,"postcode":postcode});
        match observation{
            Ok(info) if updates.len()<500=>{
                entry["officialAddress"]=info.clone();
                updates.push(entry);
            }
            Ok(_)=>{
                entry["reason"]=json!("이번 검토의 500건 한도 초과 — 다음 정리에서 확인");
                skipped.push(entry);
            }
            Err(reason)=>{
                entry["reason"]=json!(reason);
                skipped.push(entry);
            }
        }
    }
    updates.extend(skipped);
    Ok(json!({"dataDate":date,"observations":updates}))
}

/// Approval rechecks the exact observed records, not a fresh selection of
/// additional rows. Keep the reviewed timestamp; only compare directory facts.
pub(crate) fn recheck_client_addresses(review:&Value)->Result<(),String>{
    let mut conn=open_read()?;
    conn.busy_timeout(Duration::ZERO).map_err(db_error)?;
    let tx=conn.transaction().map_err(db_error)?;
    let date=meta(&tx,"date")?.ok_or("주소 DB 기준일 누락")?;
    if review["dataDate"].as_str()!=Some(date.as_str()){
        return Err("공식 주소 자료가 갱신되었습니다. 거래처 주소 정리를 다시 검토하세요.".into());
    }
    let observations=review["observations"].as_array().ok_or("주소 검토 근거 누락")?;
    let mut cache=BTreeMap::<(String,String),Value>::new();
    for entry in observations{
        let Some(expected)=entry.get("officialAddress")else{continue;};
        let address=field(entry,"address");
        let postcode=field(entry,"postcode");
        let key=(address.to_owned(),postcode.to_owned());
        if !cache.contains_key(&key){
            cache.insert(key.clone(),master_address_observation(&tx,address,postcode)?);
        }
        let mut actual=cache.get(&key).ok_or("주소 검토 근거 누락")?.clone();
        actual["verifiedAt"]=expected["verifiedAt"].clone();
        if &actual!=expected{
            return Err("공식 주소 검토 내용이 달라졌습니다. 다시 검토하세요.".into());
        }
    }
    Ok(())
}

// Master-data saves have explicit ownership already. Reuse the existing
// base/detail assessment and indexed exact lookup, without OCR proposals,
// replacing the typed address, or mutating any historical delivery.
pub(crate) fn verify_master_address(previous:&Value,next:&mut Value)->Result<Option<String>,String>{
    let address=field(next,"address").to_owned();
    let changed=address!=field(previous,"address");
    let code_changed=field(next,"postcode")!=field(previous,"postcode");
    let evidence=&next["officialAddress"];
    // A newly selected, bound official record has already resolved any
    // ambiguity in the typed address. Recheck that identity before saving,
    // instead of discarding the selection and doing a new text search.
    if !cfg!(test)&&cfg!(windows)&&evidence.is_object()&&evidence!=&previous["officialAddress"]{
        if field(evidence,"verifiedAddress")!=address||field(evidence,"postcode")!=field(next,"postcode"){
            return Err("공식 주소 정보와 입력 주소 또는 우편번호가 일치하지 않습니다.".into());
        }
        let verified=crate::address_search::recheck_selected_address(evidence,&address,field(next,"postcode"))?;
        next["officialAddress"]=verified;
        return Ok(None);
    }
    if !changed&&!code_changed{return Ok(None);}
    // An inherited postcode must not follow a different street address.
    if changed&&!code_changed{
        next.as_object_mut().ok_or("주소 등록 정보 오류")?.remove("postcode");
    }
    next.as_object_mut().ok_or("주소 등록 정보 오류")?.remove("officialAddress");
    if address.trim().is_empty()||cfg!(test)||!cfg!(windows){return Ok(None);}
    let Some((base,end))=master_address_base(&address)?else{
        return Ok(Some("공식 기본주소를 확인하지 못했습니다. 입력 주소를 유지합니다.".into()));
    };
    let lookup=(||->Result<Value,String>{
        let mut conn=open_read()?;
        conn.busy_timeout(Duration::ZERO).map_err(db_error)?;
        let tx=conn.transaction().map_err(db_error)?;
        lookup_in_snapshot(&tx,&normalize(&base),&address,end,"")
    })();
    let result=match lookup{
        Ok(result)=>result,
        Err(error)=>return Ok(Some(format!("공식 주소 미확인: {error} 입력 주소를 유지합니다."))),
    };
    let code=field(&result,"postcode");
    let written=field(next,"postcode");
    if !written.trim().is_empty()&&written.trim()!=code{
        return Err(format!("기존 우편번호({written})와 공식 우편번호({code})가 다릅니다. 주소와 우편번호를 확인하세요."));
    }
    next["postcode"]=result["postcode"].clone();
    next["officialAddress"]=result["officialAddress"].clone();
    Ok(None)
}

// The fragment path has no write or certification capability. The original
// UTF-16 span is checked before it becomes a user-initiated search query.
fn fragment_source<'a>(row:&'a Value,raw:&str)->Option<&'a str>{
    if !unconfirmed_recognized_address(row)||!row["addressReview"].is_null()
        ||matches!(row["sourceMaterialStates"]["address"].as_str(),
            Some("MISSING"|"UNASSIGNED"|"UNRESOLVED")){return None;}
    let source=single_recognized_address_source(row)?;
    let start=usize::try_from(source["start"].as_u64()?).ok()?;
    let end=usize::try_from(source["end"].as_u64()?).ok()?;
    let original=source["text"].as_str()?.trim();
    if original.is_empty()||normalize(original)!=normalize(field(row,"address"))
        ||end-start!=field(source,"text").encode_utf16().count()
        ||!raw.encode_utf16().skip(start).take(end-start).eq(field(source,"text").encode_utf16()){
        return None;
    }
    Some(original)
}
fn fragment_review(row:&Value,original:&str,tx:Option<&Transaction<'_>>)->Option<Value>{
    let address=field(row,"address");
    let postcode=field(row,"postcode");
    let hint=crate::address_search::building_address_hint(address)?;
    let lookup=tx.and_then(|tx|meta(tx,"date").ok().flatten().and_then(|date|
        crate::address_search::fragmented_building_candidates(tx,&hint,postcode).ok().map(|rows|(date,rows))));
    let available=lookup.is_some();
    let (date,suggestions)=lookup.unwrap_or_default();
    Some(json!({"kind":"BASE_UNVERIFIED","sourceAddress":address,"sourcePostcode":postcode,
        "sourceAddressSpan":original,"incompleteBuildingAddress":true,"directoryAvailable":available,
        "dataDate":date,"suggestions":suggestions,"candidates":[]}))
}

// The caller is already on a reception worker. Reuse one read transaction
// and bounded indexed lookups on the last committed database snapshot.
pub(crate) fn enrich_recognition(recognition:&mut Value,raw:&str,proofs:Option<&Value>)->bool{
    if cfg!(test)||!cfg!(windows)||recognition["recognitionComplete"]==false{return false;}
    // Store offsets into the unchanged row values, not a second address
    // copy. All eligibility checks finish before opening the snapshot.
    let mut bases=BTreeMap::<String,usize>::new();
    let mut postcode_reviews=Vec::new();
    let mut fragments=Vec::new();
    for (index,row) in recognition["recipients"].as_array().into_iter().flatten().enumerate(){
        let id=field(row,"id");
        if id.is_empty(){continue;}
        let proof=if let Some(proofs)=proofs{
            let mut matching=proofs.as_array().into_iter().flatten()
                .filter(|p|p["recipientId"]==row["id"]);
            let Some(proof)=matching.next()else{continue;};
            if matching.next().is_some(){continue;}
            if proof["postcodeConflict"]==true{
                // A source conflict is already known before opening the DB.
                // Never turn it into a directory match or choose one code.
                if let Some(codes)=proof["sourcePostcodes"].as_array().filter(|codes|
                    codes.len()>1&&codes.iter().all(|code|code.as_str().is_some_and(postal))
                    &&codes.windows(2).all(|pair|pair[0].as_str()<pair[1].as_str())){
                    if !field(row,"address").trim().is_empty()&&field(row,"postcode").is_empty()
                        &&!row["officialAddress"].is_object()&&row["addressReview"].is_null()
                        &&!row["confirmedFields"].as_array().is_some_and(|v|v.iter().any(|f|f=="address"||f=="postcode")){
                        postcode_reviews.push((index,json!({"kind":"POSTCODE_SOURCE_CONFLICT",
                            "sourceAddress":row["address"],"sourcePostcode":"","sourcePostcodes":codes,
                            "candidates":[]})));
                    }
                }
                continue;
            }
            if proof["postcodeConflict"]!=false{continue;}
            Some(proof)
        }else{None};
        let base=recognized_base(row).or_else(||proof.and_then(|p|
            recognized_multiline_base(row,p,recognition,raw)));
        if let Some((_,end))=base{bases.insert(id.to_owned(),end);}
        else if crate::address_search::building_address_hint(field(row,"address")).is_some(){
            if let Some(original)=fragment_source(row,raw){fragments.push((index,original.to_owned()));}
        }
    }
    if bases.is_empty()&&postcode_reviews.is_empty()&&fragments.is_empty(){return false;}
    let Some(rows)=recognition.get_mut("recipients").and_then(Value::as_array_mut)else{return false;};
    let mut changed=!postcode_reviews.is_empty();
    if !fragments.is_empty(){
        let mut conn=open_read().ok().filter(|c|c.busy_timeout(Duration::ZERO).is_ok());
        let tx=conn.as_mut().and_then(|c|c.transaction().ok());
        for (index,original) in fragments{
            if let Some(review)=fragment_review(&rows[index],&original,tx.as_ref()){
                rows[index]["addressReview"]=review;
                changed=true;
            }
        }
    }
    for (index,review) in postcode_reviews{
        rows[index]["addressReview"]=review;
    }
    // Always run eligible directory checks for the other recipients.
    let enriched=!bases.is_empty()&&enrich_rows(rows,None,Some(&bases));
    changed||enriched
}

// The edit reducer has already invalidated the previous address metadata.
// Only changed, explicitly edited rows are eligible, not other OCR rows.
pub(crate) fn enrich_manual_edits(order:&Value,previous:&Value,next:&mut Value){
    if cfg!(test)||!cfg!(windows)||!order["confirmedAt"].is_null()||!order["deletedAt"].is_null()
        ||order["pricesLocked"]==true||order["status"]=="EXPORTED"{return;}
    let Some(rows)=next.get_mut("rows").and_then(Value::as_array_mut)else{return;};
    let changed=rows.iter().filter(|row|{
        let id=field(row,"id");
        !id.is_empty()&&row["confirmedFields"].as_array().is_some_and(|v|v.iter().any(|f|f=="address"))&&
            previous["rows"].as_array().into_iter().flatten().find(|old|field(old,"id")==id)
                .is_none_or(|old|field(old,"address")!=field(row,"address")||field(old,"postcode")!=field(row,"postcode"))
    }).map(|row|field(row,"id").to_owned()).collect::<std::collections::BTreeSet<_>>();
    if !changed.is_empty(){enrich_rows(rows,Some(&changed),None);}
}

fn enrich_rows(rows:&mut [Value],manual_ids:Option<&std::collections::BTreeSet<String>>,
    auto_bases:Option<&BTreeMap<String,usize>>)->bool{
    let base_for=|row:&Value|manual_ids.is_none_or(|ids|ids.contains(field(row,"id")));
    if auto_bases.is_none()&&!rows.iter().any(|row|base_for(row)&&address_base(row).is_some()){return false;}
    let Ok(mut conn)=open_read()else{return false;};
    if conn.busy_timeout(Duration::ZERO).is_err(){return false;}
    let Ok(tx)=conn.transaction()else{return false;};
    let Ok(Some(data_date))=meta(&tx,"date")else{return false;};
    let mut cache:BTreeMap<String,Result<(Value,String),String>>=BTreeMap::new();
    let mut near_cache:BTreeMap<(String,String,String),Option<Value>>=BTreeMap::new();
    let mut changed=false;
    for row in rows{
        if !base_for(row){continue;}
        let base=if manual_ids.is_some(){address_base(row)}else{
            auto_bases.and_then(|bases|bases.get(field(row,"id"))).and_then(|&end|
                field(row,"address").get(..end).map(|base|(base,end)))
        };
        let Some((base,end))=base else{continue;};
        let address=field(row,"address");
        let postcode=field(row,"postcode");
        let query=normalize(base);
        // Exact lookup depends on the normalized query, not the row's
        // detail suffix or written postcode. Preserve its observation time.
        let result=cache.entry(query.clone()).or_insert_with(||directory_match(&tx,&query)
            .map(|info|(info,chrono::Utc::now().to_rfc3339())));
        let result=match result.as_ref(){
            Ok((info,verified_at))=>address_match_result(info.clone(),address,end,verified_at,&data_date),
            Err(error)=>{
                let kind=if error==AMBIGUOUS_ADDRESS_MATCH{"AMBIGUOUS_ADDRESS"}
                    else if error==NO_ADDRESS_MATCH||error==UNSUPPORTED_ADDRESS_MATCH{"BASE_UNVERIFIED"}
                    else{continue;}; // I/O or index failure is not address evidence.
                let near=if error==NO_ADDRESS_MATCH{
                    let key=(base.to_owned(),address.to_owned(),postcode.to_owned());
                    near_cache.entry(key).or_insert_with(||
                        near_address_review(&tx,&query,address,end,postcode).ok().flatten()).as_ref()
                }else{None};
                let review=near.cloned().unwrap_or_else(||json!({
                    "kind":kind,"sourceAddress":address,"sourcePostcode":postcode,
                    "dataDate":data_date,"candidates":[]
                }));
                row["addressReview"]=review;
                if manual_ids.is_some(){row["addressReview"]["inputKind"]=json!("MANUAL");}
                changed=true;
                continue;
            }
        };
        let result=&result;
        let code=field(result,"postcode");
        if !postcode.trim().is_empty()&&postcode.trim()!=code{
            let proposed=field(result,"normalizedAddress");
            // The existing exact lookup preserves the written number and
            // detail suffix. The existing explicit-selection path rechecks
            // the same official record before applying either value.
            let candidates=if numeric_runs(address)==numeric_runs(proposed){
                vec![json!({"address":proposed,
                    "baseAddress":result["officialAddress"]["matchedAddress"],"postcode":code})]
            }else{Vec::new()};
            row["addressReview"]=json!({"kind":"POSTCODE_CONFLICT",
                "sourceAddress":address,"sourcePostcode":postcode,"officialPostcode":code,
                "dataDate":data_date,"candidateCount":candidates.len(),"candidates":candidates});
            if manual_ids.is_some(){row["addressReview"]["inputKind"]=json!("MANUAL");}
            changed=true;
            continue;
        }
        let normalized=field(result,"normalizedAddress");
        if normalized.is_empty(){continue;}
        let Ok(assessment)=crate::gateway::rules::execute("assess_delivery_address",json!({"value":normalized}))else{continue;};
        // A directory match does not by itself override the existing
        // completeness rules or approve a source/material ambiguity.
        if assessment["valid"]!=true{continue;}
        let mut official=result["officialAddress"].clone();
        // An employee correction is already a learning-relevant value.
        // Do not replace that text with directory formatting automatically.
        if manual_ids.is_some(){
            official["verifiedAddress"]=json!(address);
        }else{
            // Keep the existing whole-address completeness gate. Parse
            // administrative parts only from the confirmed base so a
            // selected detail cannot introduce a second town or number.
            let matched=field(&official,"matchedAddress");
            let suffix=&address[end..];
            let parts=if !suffix.trim().is_empty(){
                if normalized.strip_prefix(matched)!=Some(suffix)
                    ||field(&official,"detailAddress")!=suffix.trim_start(){continue;}
                let Ok(base_assessment)=crate::gateway::rules::execute("assess_delivery_address",json!({"value":matched}))else{continue;};
                let mut parts=base_assessment["addressParts"].clone();
                let number=field(&parts,"building");
                let component=if official["matchedAddress"]==official["roadAddress"]{"road"}else{"town"};
                if base_assessment["valid"]!=true||!parts.is_object()
                    ||!field(&parts,"detail").is_empty()||field(&parts,component).is_empty()
                    ||number.is_empty()||!matched.strip_suffix(number).is_some_and(|prefix|
                        prefix.chars().next_back().is_some_and(char::is_whitespace)){continue;}
                parts["detail"]=json!(suffix.trim_start());
                parts
            }else{assessment["addressParts"].clone()};
            official["verifiedAddress"]=json!(normalized);
            row["address"]=json!(normalized);
            row["addressParts"]=parts;
            row["addressStatus"]=assessment["addressStatus"].clone();
        }
        row["postcode"]=result["postcode"].clone();
        row["officialAddress"]=official;
        row["addressKind"]=json!(if result["officialAddress"]["matchedAddress"]==result["officialAddress"]["roadAddress"]{"ROAD"}else{"LOT"});
        changed=true;
    }
    changed
}

#[cfg(test)]
mod fragment_tests{
    use super::*;

    #[test]
    fn delivery_address_search_separates_leading_postcode_from_building_number(){
        let mut db=Connection::open_in_memory().unwrap();
        db.execute_batch(SCHEMA).unwrap();
        let tx=db.transaction().unwrap();
        set_meta(&tx,"date","20261220").unwrap();
        set_meta(&tx,"archiveChain","fixture").unwrap();
        tx.execute("INSERT INTO addresses VALUES('sample','road',0,51,0,
            '인천광역시 남동구 구월말로 51','인천광역시 남동구 구월동 1259-15',
            '21534','legal','인천광역시','남동구','구월동','','늘사랑교회',1)",[]).unwrap();
        ensure_search_indexes(&tx).unwrap();
        crate::address_search::install_indexes(&tx).unwrap();
        for raw in ["인천 남동구 구월말로 51","(21534) 인천 남동구 구월말로 51",
            "[21534]인천 남동구 구월말로 51","21534 인천 남동구 구월말로 51","21534"]{
            let result=crate::address_search::search_in_snapshot(&tx,raw).unwrap();
            assert_eq!(result.rows.len(),1,"{raw}");
            let selected=result.rows[0].1.json(result.rows[0].0);
            assert_eq!(selected["postcode"],"21534","{raw}: {selected}");
        }
        let wrong=crate::address_search::search_in_snapshot(&tx,"(00001) 인천 남동구 구월말로 51").unwrap();
        assert!(wrong.rows.is_empty());
        let detail=crate::address_search::search_in_snapshot(&tx,"(21534) 인천 남동구 구월말로 51 202호").unwrap();
        assert_eq!(detail.detail_address,"202호");
    }

    #[test]
    fn delivery_address_analysis_separates_reported_postcode_and_office_detail(){
        let base="인천 남동구 구월말로 51";
        for prefix in ["","(21534) "] {
            let raw=format!("수령자: 김가상\n휴대전화: 010-0000-0000\n주소: {prefix}{base} 늘사랑교회 늘사랑교회 사무실");
            let out=crate::gateway::analyze_learning_for_test(&raw,&json!({"products":[],"aliases":[],"clients":[]})).unwrap();
            let row=&out["recipients"][0];
            assert_eq!(row["address"],format!("{base} 늘사랑교회 늘사랑교회 사무실"),"{row}");
            if !prefix.is_empty(){assert_eq!(row["postcode"],"21534","{row}");}
            assert_eq!(recognized_base(row).map(|(b,_)|b),Some(base),"{row}");
        }
    }

    #[test]
    fn address_fragment_recognizer_keeps_source_and_only_suggests_directory_rows(){
        let original="경기도 의정부시 민락동 한빛아파트4단지I-PARK 410동 804호";
        let raw=format!("수령자: 김가상\n휴대전화 : 010-0000-0000\n주소 : (11806) {original}");
        let recognition=crate::gateway::analyze_learning_for_test(&raw,&json!({"products":[],"aliases":[],"clients":[]})).unwrap();
        let row=recognition["recipients"].as_array().unwrap().iter()
            .find(|row|field(row,"address")==original).expect(&recognition.to_string());
        let source=fragment_source(row,&raw).expect(&row.to_string());
        assert_eq!(source,original);
        assert!(recognized_base(row).is_none());
        let mut db=Connection::open_in_memory().unwrap();
        db.execute_batch(SCHEMA).unwrap();
        let tx=db.transaction().unwrap();
        set_meta(&tx,"date","2026-01-01").unwrap();
        for (id,num,name,locality) in [
            ("a",168,"한빛아파트4단지","민락동"),("b",170,"한빛아파트4단지 아이파크 410동","민락동"),
            ("c",172,"한빛아파트4단지 아이파크 411동","민락동"),("d",174,"한빛아파트4단지","용현동"),
            ("e",176,"한빛아파트3단지","민락동")]{
            tx.execute("INSERT INTO addresses VALUES(?1,'road',0,?2,0,?3,?4,'11806','legal','경기도','의정부시',?5,'',?6,1)",
                params![id,num,format!("경기도 의정부시 솔빛로 {num}"),format!("경기도 의정부시 {locality} 820-1"),locality,name]).unwrap();
        }
        let review=fragment_review(row,source,Some(&tx)).unwrap();
        assert_eq!(review["suggestions"].as_array().unwrap().len(),2,"{review}");
        assert_eq!(review["suggestions"][0]["dongMatched"],true);
        assert_eq!(review["suggestions"][0]["road"],"경기도 의정부시 솔빛로 170");
        assert_eq!(review["sourceAddress"],original);
        assert_eq!(review["sourcePostcode"],"11806");
        assert_eq!(review["candidates"],json!([]));
        assert!(row["officialAddress"].is_null());
        assert_eq!(fragment_review(row,source,None).unwrap()["directoryAvailable"],false);
        let wrong=raw.replace("한빛","온빛");
        assert!(fragment_source(row,&wrong).is_none());
        assert!(crate::address_search::building_address_hint("경기도 의정부시 솔빛로 170 410동 804호").is_none());
    }
}

// Distribution contract: a developer-published, immutable full archive and
// ordered daily archives. The manifest is published last. No user credentials,
// no arbitrary download URL, and no assumption that an asset already exists.
const RELEASE:&str="https://github.com/ThunderstrikerAsterism/asterism-public-data/releases/download/address-data-v1/";
const MAX_ARCHIVE:u64=2_000_000_000;
const MAX_EXTRACT:u64=8_000_000_000;
static SYNC_LOCK:Mutex<()>=Mutex::new(());
static STATUS:OnceLock<Mutex<String>>=OnceLock::new();
fn show_status(text:String){if let Ok(mut state)=STATUS.get_or_init(||Mutex::new("주소 데이터 확인 중".into())).lock(){*state=text;}}
pub(crate) fn display_status()->String{
    STATUS.get_or_init(||Mutex::new("주소 데이터 확인 중".into())).lock()
        .map(|v|v.clone()).unwrap_or_else(|_|"주소 데이터 상태 확인 실패".into())
}
pub(crate) fn syncing()->bool{SYNC_LOCK.try_lock().is_err()}
fn http()->Result<reqwest::blocking::Client,String>{
    reqwest::blocking::Client::builder().https_only(true)
        .connect_timeout(Duration::from_secs(15)).timeout(Duration::from_secs(1800))
        .redirect(reqwest::redirect::Policy::custom(|attempt|{
            if attempt.previous().len()<5&&attempt.url().scheme()=="https"&&
               matches!(attempt.url().host_str(),Some("github.com"|"release-assets.githubusercontent.com"|"objects.githubusercontent.com")){
                attempt.follow()
            }else{attempt.stop()}
        })).build().map_err(|_|"주소 데이터 다운로드 준비 실패".into())
}
#[derive(Clone)]
struct Asset{day:String,name:String,hash:String,size:u64}
fn asset(v:&Value,kind:&str)->Result<Asset,String>{
    let day=v["date"].as_str().ok_or("배포 자료 기준일 누락")?.to_owned();
    date(&day)?;
    let hash=v["sha256"].as_str().ok_or("배포 자료 해시 누락")?.to_owned();
    if hash.len()!=64||!hash.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b)){return Err("배포 자료 해시 오류".into());}
    let name=format!("{kind}-{day}-{hash}.zip");
    if v["name"].as_str()!=Some(name.as_str()){return Err("배포 자료 이름 오류".into());}
    let limit=if kind=="full"{MAX_ARCHIVE}else{128*1024*1024};
    let size=v["size"].as_u64().filter(|n|*n>0&&*n<=limit).ok_or("배포 자료 크기 오류")?;
    Ok(Asset{day,name,hash,size})
}
fn manifest(client:&reqwest::blocking::Client)->Result<Vec<Asset>,String>{
    let response=client.get(format!("{RELEASE}manifest.json")).send()
        .map_err(|_|"주소 데이터 배포 서버 연결 실패")?;
    if !response.status().is_success(){return Err("공식 주소 데이터 배포본이 아직 준비되지 않았거나 일시적으로 사용할 수 없습니다.".into());}
    let mut raw=Vec::new();
    response.take(1024*1024+1).read_to_end(&mut raw).map_err(io_error)?;
    if raw.len()>1024*1024{return Err("주소 배포 목록 크기 오류".into());}
    let v:Value=serde_json::from_slice(&raw).map_err(|_|"주소 배포 목록 형식 오류")?;
    if v["schemaVersion"]!=1||v["source"]!="MOIS-JUSO-RNADDRKOR"{return Err("지원하지 않는 주소 배포 규격".into());}
    let mut list=vec![asset(&v["full"],"full")?];
    let daily=v["daily"].as_array().filter(|a|a.len()<=400).ok_or("주소 변동자료 목록 오류")?;
    let mut prev=date(&list[0].day)?;
    for item in daily{
        let next=asset(item,"daily")?;
        let d=date(&next.day)?;
        if prev.succ_opt()!=Some(d){return Err("주소 배포 목록에 누락된 변동일이 있습니다.".into());}
        list.push(next);prev=d;
    }
    let today=(chrono::Utc::now()+chrono::Duration::hours(9)).date_naive();
    if prev>today{return Err("주소 배포 자료 기준일 오류".into());}
    Ok(list)
}
fn chain(list:&[Asset])->String{
    use sha2::{Digest,Sha256};
    let mut hash=Sha256::new();
    for a in list{hash.update(a.day.as_bytes());hash.update(a.hash.as_bytes());}
    format!("{:x}",hash.finalize())
}
struct Stage(PathBuf);
impl Drop for Stage{fn drop(&mut self){let _=fs::remove_dir_all(&self.0);}}
fn fetch_archive(client:&reqwest::blocking::Client,asset:&Asset,folder:&Path,full:bool)->Result<u64,String>{
    use sha2::{Digest,Sha256};
    fs::create_dir(folder).map_err(io_error)?;
    let zip_path=folder.join("download.zip");
    let mut response=client.get(format!("{RELEASE}{}",asset.name)).send().map_err(|_|"주소 자료 다운로드 실패")?;
    if !response.status().is_success(){return Err("주소 자료 배포 파일을 찾을 수 없습니다.".into());}
    let mut out=File::create(&zip_path).map_err(io_error)?;
    let mut hash=Sha256::new();let mut total=0u64;let mut buf=[0u8;65536];
    loop{
        let n=response.read(&mut buf).map_err(io_error)?;if n==0{break;}
        total+=n as u64;
        if total>asset.size{return Err("주소 자료 다운로드 크기 불일치".into());}
        hash.update(&buf[..n]);out.write_all(&buf[..n]).map_err(io_error)?;
    }
    drop(out);
    if total!=asset.size||format!("{:x}",hash.finalize())!=asset.hash{return Err("주소 자료 다운로드 무결성 오류".into());}
    let mut archive=zip::ZipArchive::new(File::open(&zip_path).map_err(io_error)?).map_err(|_|"주소 자료 ZIP 오류")?;
    let mut extracted=0u64;let mut names=BTreeSet::new();
    for i in 0..archive.len(){
        let mut entry=archive.by_index(i).map_err(|_|"주소 자료 ZIP 항목 오류")?;
        if entry.is_dir(){continue;}
        let name=entry.name().map_err(|_|"주소 자료 ZIP 파일명 오류")?.rsplit(['/', '\\']).next().unwrap_or("").to_ascii_lowercase();
        let keep=if full{
            name.starts_with("rnaddrkor_")||name.starts_with("jibun_rnaddrkor_")
        }else{name.starts_with(&format!("alterd.jusukr.{}.",asset.day))};
        if !keep||!name.ends_with(".txt"){continue;}
        if !name.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'_'|b'-'|b'.'))||!names.insert(name.clone()){
            return Err("주소 자료 ZIP 파일명 오류 또는 중복".into());
        }
        let size=entry.size();
        let limit=if full{MAX_EXTRACT}else{256*1024*1024};
        extracted=extracted.checked_add(size).filter(|n|*n<=limit).ok_or("주소 자료 압축 해제 크기 초과")?;
        let mut target=File::create(folder.join(name)).map_err(io_error)?;
        let copied=std::io::copy(&mut entry.by_ref().take(size+1),&mut target).map_err(io_error)?;
        if copied!=size{return Err("주소 자료 압축 해제 크기 오류".into());}
    }
    drop(archive);fs::remove_file(zip_path).map_err(io_error)?;
    // Use the same format and pairing rules as the existing importer.
    let pairs=files(folder,full)?;
    if !full&&(pairs.len()!=1||!pairs.contains_key(&asset.day)){return Err("일변동자료 기준일 불일치".into());}
    let mut total=0u64;
    for (a,b) in pairs.values(){
        for path in [a.as_ref().unwrap(),b.as_ref().unwrap()]{
            total+=fs::metadata(path).map_err(io_error)?.len();
        }
    }
    Ok(total)
}
fn installed()->Option<(String,String)>{
    let conn=open_read().ok()?;
    Some((meta(&conn,"date").ok()??,meta(&conn,"archiveChain").ok().flatten().unwrap_or_default()))
}
fn synchronize_inner(allow_install:bool)->Result<Option<String>,String>{
    let current=installed();
    if current.is_none()&&!allow_install{return Ok(None);}
    let client=http()?;let assets=manifest(&client)?;
    let latest=assets.last().ok_or("주소 배포 자료 없음")?;
    if let Some((day,_))=&current{
        if day.as_str()>latest.day.as_str(){return Err("현재 주소 DB보다 오래된 배포 자료는 적용하지 않습니다.".into());}
    }
    let start=current.as_ref().and_then(|(day,old_chain)|{
        assets.iter().position(|a|&a.day==day).filter(|i|chain(&assets[..=*i])==*old_chain).map(|i|i+1)
    }).unwrap_or(0);
    if start==assets.len(){upgrade_search_indexes()?;return Ok(None);}
    let db=path()?;let parent=db.parent().ok_or("주소 DB 경로 오류")?;
    let stage_path=parent.join(format!("stage-{}",uuid::Uuid::new_v4()));
    fs::create_dir(&stage_path).map_err(io_error)?;
    let stage=Stage(stage_path);
    let mut progress=ImportProgress{records:0,bytes:0,total:0,search_write_error:None};
    for (i,item) in assets.iter().enumerate().skip(start){
        show_status(format!("주소 자료 다운로드 및 압축 해제 중 ({}/{})",i-start+1,assets.len()-start));
        progress.total+=fetch_archive(&client,item,&stage.0.join(i.to_string()),i==0)?;
    }
    progress.report();
    let replacement=if start==0{
        let slot=if db.file_name().and_then(|n|n.to_str())==Some(PRIMARY_DB){SECONDARY_DB}else{PRIMARY_DB};
        let target=parent.join(slot);
        reset_inactive_slot(&target)?;
        Some(target)
    }else{None};
    let mut conn=match replacement.as_ref(){
        Some(target)=>open_write_at(target)?,
        None=>open_write()?,
    };
    let optional_installed=replacement.is_none()&&crate::address_search::installed_objects(&conn)?;
    // Reuse the existing import path and already downloaded archives.
    let apply=|tx:&Transaction<'_>,progress:&mut ImportProgress|->Result<(),String>{
        for (i,item) in assets.iter().enumerate().skip(start){
            let folder=stage.0.join(i.to_string());
            if i==0{install_full(tx,&folder,&item.day,progress)?;}else{apply_daily(tx,&folder,progress)?;}
        }
        ensure_search_indexes(tx)?;
        show_status(format!("주소 데이터베이스 최종 저장 중 / 주소와 관련 지번 {}건 처리",progress.records));
        set_meta(tx,"archiveChain",&chain(&assets))
    };
    let tx=conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(db_error)?;
    let recovered=match apply(&tx,&mut progress){
        Ok(())=>{tx.commit().map_err(db_error)?;None}
        Err(original)=>{
            let cause=progress.search_write_error.take();
            tx.rollback().map_err(|e|format!("{original} / 롤백 실패: {}",db_error(e)))?;
            let Some(cause)=cause.filter(|_|optional_installed)else{return Err(original)};
            show_status("사용자 주소 검색 구조 오류 / 공식 주소 자료 재반영 중".into());
            progress.records=0;progress.bytes=0;
            let retry=(||->Result<(),String>{
                let tx=conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(db_error)?;
                crate::address_search::remove_optional_objects(&tx)?;
                apply(&tx,&mut progress)?;
                tx.commit().map_err(db_error)
            })();
            if let Err(error)=retry{
                return Err(format!("{original} / 검색 구조 오류: {cause} / 공식 주소 재반영 실패: {error}"))
            }
            Some(format!("공식 주소 갱신 완료 / 사용자 주소 검색 복구 필요: {cause}"))
        }
    };
    if let Some(target)=replacement{
        // The active slot is untouched until every archive and index has
        // committed. Enable concurrent reads before publishing the selector.
        enable_wal(&conn)?;
        drop(conn);
        let name=target.file_name().and_then(|n|n.to_str()).ok_or("주소 DB 경로 오류")?;
        crate::window_state::write_atomic(&parent.join(SELECTOR),name.as_bytes()).map_err(io_error)?;
        // Retain the former slot until the next full replacement; existing
        // readers can finish without file rename or deletion underneath them.
    }
    Ok(recovered)
}
pub(crate) fn synchronize(allow_install:bool)->Result<String,String>{
    let _guard=SYNC_LOCK.try_lock().map_err(|_|"주소 데이터 작업이 이미 진행 중입니다.")?;
    if cfg!(test){return Err("자동 검증 환경에서는 주소 DB를 사용하지 않습니다.".into());}
    show_status("주소 데이터 배포 상태 확인 중".into());
    let result=synchronize_inner(allow_install);
    let search_error=if matches!(&result,Ok(None))&&installed().is_some(){upgrade_user_search_indexes().err()}else{None};
    let local=status().unwrap_or_else(|_|"정상 설치된 주소 데이터 없음".into());
    match result{
        Ok(recovered)=>{
            let local=match (recovered,search_error){
                (Some(note),_)=>format!("{local} / {note}"),
                (_,Some(error))=>format!("{local} / 사용자 주소 검색 준비 실패: {error}"),
                _=>local,
            };
            show_status(local.clone());Ok(local)
        },
        Err(error)=>{show_status(format!("{local} / {error}"));Err(error)}
    }
}
pub(crate) fn initialize(ctx:&eframe::egui::Context){
    if cfg!(test)||!cfg!(windows){return;}
    let ctx=ctx.clone();
    std::thread::spawn(move||{
        show_status(status().unwrap_or_else(|_|"주소 데이터 미설치 또는 읽기 오류".into()));
        ctx.request_repaint();
        if installed().is_none(){return;}
        // Upgrade installed databases once, independently of the daily network
        // stamp. Manual synchronization uses the same lock and migration.
        if let Ok(_guard)=SYNC_LOCK.try_lock(){
            let needs_upgrade=open_read().and_then(|conn|fuzzy_ready(&conn).map(|ready|!ready));
            match needs_upgrade{
                Ok(true)=>{
                    if let Err(error)=upgrade_search_indexes(){
                        show_status(error);ctx.request_repaint();return;
                    }
                    show_status(status().unwrap_or_else(|_|"주소 데이터 상태 확인 실패".into()));
                    ctx.request_repaint();
                }
                Ok(false)=>{}
                Err(error)=>{show_status(error);ctx.request_repaint();return;}
            }
            // A failed optional migration must not prevent normal address
            // synchronization or invalidate the existing verification indexes.
            match upgrade_user_search_indexes(){
                Ok(())=>show_status(status().unwrap_or_else(|_|"주소 데이터 상태 확인 실패".into())),
                Err(error)=>show_status(format!("{} / 사용자 주소 검색 준비 실패: {error}",
                    status().unwrap_or_else(|_|"주소 데이터 상태 확인 실패".into()))),
            }
            ctx.request_repaint();
        }
        let Some(stamp)=crate::window_state::ui_state_path("address-update-attempt.txt")else{return};
        let day=(chrono::Utc::now()+chrono::Duration::hours(9)).date_naive().format("%Y%m%d").to_string();
        if fs::read_to_string(&stamp).ok().as_deref()==Some(day.as_str()){return;}
        if crate::window_state::write_atomic(&stamp,day.as_bytes()).is_err(){return;}
        let _=synchronize(false);
        ctx.request_repaint();
    });
}
