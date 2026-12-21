//! Explicit user address search. No recognition, learning or business writes.
use crate::address_service::{compact,db_error,digits,edit_distance,jamo,meta,normalize,
    normalized_candidate_keys,open_read,PROVINCE_ALIASES,set_meta};
use rusqlite::{Connection,Transaction};
use serde_json::{json,Value};
use std::collections::{BTreeMap,BTreeSet};
use std::sync::OnceLock;

const VERSION:&str="3";
const VERSION_KEY:&str="userAddressSearchVersion";
const MAX_ROUTE:usize=2048;
const MAX_CANDIDATES:usize=8192;
const MAX_NAMES:usize=128;
const ROAD_NAME:&str="lower(substr(replace(road,' ',''),length(replace(province||district||CASE WHEN substr(town,-1) IN ('읍','면') THEN town ELSE '' END,' ',''))+1,length(replace(road,' ',''))-length(replace(province||district||CASE WHEN substr(town,-1) IN ('읍','면') THEN town ELSE '' END,' ',''))-length(CASE level WHEN 1 THEN '지하' WHEN 2 THEN '공중' WHEN 3 THEN '수상' ELSE '' END||main||CASE WHEN sub=0 THEN '' ELSE '-'||sub END)))";
const LOT_NUMBER:&str="substr(jibun,length(rtrim(jibun,'0123456789-'))+1)";
const BUILDING:&str="lower(replace(building,' ',''))";

// Official lot strings contain a space before the number or mountain marker.
// json_quote keeps embedded quotes/backslashes valid while splitting on spaces.
// The last locality is indexed; the complete written region is checked later.
fn lot_name()->String{
    let base="trim(rtrim(jibun,'0123456789-'))";
    let region=format!("CASE WHEN substr({base},-2)=' 산' THEN substr({base},1,length({base})-2) ELSE {base} END");
    format!("lower(json_extract('['||replace(json_quote({region}),' ','\",\"')||']','$[#-1]'))")
}
pub(crate) fn ready(conn:&Connection)->Result<bool,String>{
    Ok(meta(conn,VERSION_KEY)?.as_deref()==Some(VERSION))
}
pub(crate) fn install_indexes(tx:&Transaction<'_>)->Result<(),String>{
    if ready(tx)?{return Ok(())}
    let lot=lot_name();
    tx.execute_batch(&format!(
        "CREATE INDEX IF NOT EXISTS user_address_road ON addresses({ROAD_NAME},main,sub) WHERE active=1;
         CREATE INDEX IF NOT EXISTS user_address_lot ON addresses({lot},{LOT_NUMBER}) WHERE active=1;
         CREATE INDEX IF NOT EXISTS user_related_lot ON related_lots({lot},main,sub) WHERE active=1;
         CREATE INDEX IF NOT EXISTS user_address_building ON addresses({BUILDING}) WHERE active=1 AND building<>'';
         CREATE INDEX IF NOT EXISTS user_address_postcode ON addresses(postcode) WHERE active=1;"))
        .map_err(db_error)?;
    let rebuild=meta(tx,VERSION_KEY)?.as_deref()!=Some("2");
    install_name_index(tx,rebuild)?;
    set_meta(tx,VERSION_KEY,VERSION)
}

// Derived distinct names only. The existing indexes resolve actual addresses.
fn install_name_index(tx:&Transaction<'_>,rebuild:bool)->Result<(),String>{
    tx.execute_batch("CREATE TABLE IF NOT EXISTS user_address_names(
        kind INTEGER NOT NULL,name TEXT NOT NULL,PRIMARY KEY(kind,name)) WITHOUT ROWID;")
        .map_err(db_error)?;
    static COLUMNS:OnceLock<regex::Regex>=OnceLock::new();
    let columns=COLUMNS.get_or_init(||regex::Regex::new(
        r"\b(?:road|province|district|town|level|main|sub|jibun|building)\b").expect("name expression columns"));
    for source in [Source::Road,Source::Lot,Source::Related,Source::Building]{
        let kind=source.kind();
        let table=if source.related(){"related_lots"}else{"addresses"};
        let expr=source.name();
        let active=source.active();
        // Qualify trusted, fixed expression columns, never user input.
        let qualified=|row:&str|columns.replace_all(&expr,|c:&regex::Captures<'_>|
            format!("{row}.{}",&c[0])).into_owned();
        let old=qualified("OLD");
        let new=qualified("NEW");
        let old_active=if source==Source::Building{"OLD.active=1 AND OLD.building<>''"}else{"OLD.active=1"};
        let new_active=if source==Source::Building{"NEW.active=1 AND NEW.building<>''"}else{"NEW.active=1"};
        let add=format!("INSERT INTO user_address_names(kind,name)
            SELECT {kind},{new} WHERE {new_active} AND {new}<>'' ON CONFLICT(kind,name) DO NOTHING;");
        let remove=format!("DELETE FROM user_address_names WHERE kind={kind} AND name={old}
            AND {old_active} AND NOT EXISTS(SELECT 1 FROM {table} WHERE {active} AND {expr}={old});");
        let columns=match source{
            Source::Road=>"road,province,district,town,level,main,sub",
            Source::Lot|Source::Related=>"jibun",
            Source::Building=>"building",
            Source::Postcode=>unreachable!(),
        };
        let changed=columns.split(',').map(|c|format!("OLD.{c} IS NOT NEW.{c}"))
            .collect::<Vec<_>>().join(" OR ");
        let seed=if rebuild{format!("DELETE FROM user_address_names WHERE kind={kind};
            INSERT INTO user_address_names(kind,name)
                SELECT DISTINCT {kind},{expr} FROM {table} WHERE {active} AND {expr}<>'';")}else{String::new()};
        // CASE guarantees that unrelated changes never evaluate the name
        // expressions. The v2 migration replaces only trigger definitions.
        tx.execute_batch(&format!(
            "DROP TRIGGER IF EXISTS user_names_{kind}_insert;
             DROP TRIGGER IF EXISTS user_names_{kind}_update;
             DROP TRIGGER IF EXISTS user_names_{kind}_delete;
             {seed}
             CREATE TRIGGER user_names_{kind}_insert AFTER INSERT ON {table}
                WHEN {new_active} BEGIN {add} END;
             CREATE TRIGGER user_names_{kind}_delete AFTER DELETE ON {table}
                WHEN {old_active} BEGIN {remove} END;
             CREATE TRIGGER user_names_{kind}_update AFTER UPDATE ON {table}
                WHEN CASE WHEN OLD.active IS NOT NEW.active THEN 1
                    WHEN {changed} THEN ({old}) IS NOT ({new}) ELSE 0 END
                BEGIN {remove} {add} END;"))
            .map_err(db_error)?;
    }
    Ok(())
}
// Only the optional user-search schema may be discarded during recovery.
pub(crate) fn installed_objects(conn:&Connection)->Result<bool,String>{
    Ok(matches!(meta(conn,VERSION_KEY)?.as_deref(),Some("1"|"2"|"3")))
}
pub(crate) fn recoverable_write_error(error:&rusqlite::Error)->bool{
    // No guessing from the public, translated error. Limit the retry to
    // SQL/constraint errors naming one of our objects or the JSON expression
    // used solely by user lot-name indexes. System errors never qualify.
    let rusqlite::Error::SqliteFailure(code,Some(message))=error else{return false};
    let primary=code.extended_code&255;
    (primary==1||primary==19)&&(
        message.contains("user_address_")||message.contains("user_related_lot")||
        message.contains("user_names_")||(primary==1&&message=="malformed JSON"))
}
pub(crate) fn remove_optional_objects(tx:&Transaction<'_>)->Result<(),String>{
    for kind in 0..4{
        for event in ["insert","update","delete"]{
            tx.execute_batch(&format!("DROP TRIGGER IF EXISTS user_names_{kind}_{event};")).map_err(db_error)?;
        }
    }
    tx.execute_batch("DROP INDEX IF EXISTS user_address_road;
        DROP INDEX IF EXISTS user_address_lot;
        DROP INDEX IF EXISTS user_related_lot;
        DROP INDEX IF EXISTS user_address_building;
        DROP INDEX IF EXISTS user_address_postcode;
        DROP TABLE IF EXISTS user_address_names;").map_err(db_error)?;
    tx.execute("DELETE FROM metadata WHERE key=?1",[VERSION_KEY]).map_err(db_error)?;
    Ok(())
}
// Match SQLite's built-in lower() (ASCII case folding).
fn key(s:&str)->String{let mut value=compact(s);value.make_ascii_lowercase();value}
// Same ASCII digit-run boundaries as the shared numeric_runs, without a Vec.
fn digit_runs(s:&str)->impl Iterator<Item=&str>{
    s.split(|c:char|!c.is_ascii_digit()).filter(|v|!v.is_empty())
}
fn road_word(s:&str)->bool{s.ends_with(['로','길'])}
fn lot_word(s:&str)->bool{s.ends_with(['동','리','읍','면'])}
fn number(s:&str)->Option<(u32,u32)>{
    let (a,b)=s.split_once('-').unwrap_or((s,"0"));
    if !digits(a)||!digits(b){return None}
    Some((a.parse().ok()?,b.parse().ok()?))
}
fn numbered(a:u32,b:u32)->String{if b==0{a.to_string()}else{format!("{a}-{b}")}}
fn province(s:&str)->Option<&'static str>{
    PROVINCE_ALIASES.iter().find(|(name,aliases)|*name==s||aliases.contains(&s)).map(|(name,_)|*name)
}

// A written hyphen may separate the main and sub number even when the
// employee inserts spaces. Only the final basic-address number is eligible.
fn spaced_number(base:&str)->Option<(String,(u32,u32))>{
    let (left,right)=base.split_once('-')?;
    if right.contains('-'){return None}
    let a=left.trim_end();
    let b=right.trim_start();
    if a.len()==left.len()&&b.len()==right.len(){return None}
    let main_start=a.trim_end_matches(|c:char|c.is_ascii_digit()).len();
    let main=&a[main_start..];
    if !digits(main)||!digits(b){return None}
    let pair=number(&format!("{main}-{b}"))?;
    let joined=format!("{a}-{b}");
    if !digit_runs(base).eq(digit_runs(&joined)){return None}
    Some((joined,pair))
}

// A separated administrative suffix is a hypothesis, not a verified region.
// Keep the original spelling; the selected address source must prove it.
fn region_suffix(s:&str)->bool{
    matches!(s,"시"|"군"|"구"|"읍"|"면"|"동"|"리"|"도"|"특별시"|"광역시"|"특별자치시"|"특별자치도")
}
fn joined_regions(terms_base:&str)->Option<(String,BTreeSet<String>,u16)>{
    let tokens=terms_base.split_whitespace().collect::<Vec<_>>();
    if tokens.len()<2||tokens.len()>16||!tokens.iter().skip(1).any(|s|region_suffix(s)){return None}
    let mut terms=Vec::new();
    let mut regions=BTreeSet::new();
    let mut protected=0u16;
    let mut i=0;
    while i<tokens.len(){
        let stem=tokens[i];
        if let Some(&suffix)=tokens.get(i+1).filter(|s|region_suffix(s)){
            if stem.chars().count()>=2&&stem.chars().all(|c|('가'..='힣').contains(&c))&&
                !region_suffix(stem)&&!road_word(stem)&&
                !matches!(stem,"지하"|"공중"|"수상"|"산")&&
                (!region_word(stem)||province(stem).is_some()){
                let joined=format!("{stem}{suffix}");
                let province_form=matches!(suffix,"도"|"특별시"|"광역시"|"특별자치시"|"특별자치도");
                if (!province_form||province(&joined).is_some())&&
                    (province(stem).is_none()||province(&joined).is_some()){
                    // Do not silently collapse a competing third suffix.
                    if tokens.get(i+2).is_some_and(|s|region_suffix(s)){return None}
                    regions.insert(joined.clone());
                    protected|=3u16<<i;
                    terms.push(joined);
                    i+=2;
                    continue
                }
            }
        }
        terms.push(stem.to_owned());
        i+=1;
    }
    if regions.is_empty()||regions.len()>8{return None}
    let joined=terms.join(" ");
    digit_runs(terms_base).eq(digit_runs(&joined)).then_some((joined,regions,protected))
}

fn attached_number()->&'static regex::Regex{
    static ATTACHED:OnceLock<regex::Regex>=OnceLock::new();
    ATTACHED.get_or_init(||regex::Regex::new(r"^(.+(?:로|길|동|리|읍|면))(?:(지하|공중|수상|산))?([0-9]+(?:-[0-9]+)?)$").expect("search number"))
}
fn road_token<'a>(token:&'a str,attached:&regex::Regex)->Option<&'a str>{
    if road_word(token){return Some(token)}
    let c=attached.captures(token)?;
    let name=c.get(1)?.as_str();
    road_word(name).then_some(name)
}
struct RoadJoin{
    name:String,start:usize,end:usize,
    raw:Option<String>,corrected:Option<String>,
}
struct RoadJoins{
    base:String,detail:String,candidates:Vec<RoadJoin>,standalone:BTreeSet<String>,keys:BTreeSet<String>,
    spaced_number:Option<(u32,u32)>,
}
impl RoadJoins{
    // Only contiguous token boundaries, never arbitrary substrings. Keep
    // explicit regions, independent address numbers and level markers intact.
    fn prepare(base:&str,detail:&str,terms_base:&str,attached:&regex::Regex,
        spaced_number:Option<(u32,u32)>)->Option<Self>{
        if base.split_whitespace().count()>16{return None}
        let mut joins=Self{base:base.to_owned(),detail:detail.to_owned(),
            candidates:Vec::new(),standalone:BTreeSet::new(),keys:BTreeSet::new(),spaced_number};
        // A terminal number correction must not suppress a valid raw road join.
        // Both spellings share one candidate/lookup budget.
        if spaced_number.is_some(){joins.add_spelling(terms_base,attached,true)?;}
        joins.add_spelling(base,attached,false)?;
        (!joins.candidates.is_empty()).then_some(joins)
    }
    fn add_spelling(&mut self,terms_base:&str,attached:&regex::Regex,corrected:bool)->Option<()>{
        let tokens=terms_base.split_whitespace().collect::<Vec<_>>();
        if tokens.len()<2||tokens.len()>16{return Some(())}
        let roads=tokens.iter().map(|t|road_token(t,attached)).collect::<Vec<_>>();
        for name in roads.iter().flatten(){
            let name=key(name);
            self.standalone.insert(name.clone());
            self.keys.insert(name);
            if self.keys.len()>MAX_NAMES{return None}
        }
        let regional=joined_regions(terms_base);
        let protected=regional.as_ref().map_or(0,|(_,_,mask)|*mask);
        for (end,end_name) in roads.iter().enumerate(){
            let Some(end_name)=*end_name else{continue};
            for start in (0..end).rev(){
                let part=tokens[start];
                if region_word(part)||matches!(part,"지하"|"공중"|"수상"|"산")||
                    attached.is_match(part)||number(part).is_some()&&!digits(part){break}
                if (start..=end).any(|i|protected&(1u16<<i)!=0){continue}
                if digits(part){continue}
                if roads[..start].iter().chain(&roads[end+1..]).any(Option::is_some){continue}
                let name=tokens[start..end].iter().copied().chain(std::iter::once(end_name)).collect::<String>();
                let combined=format!("{name}{}",&tokens[end][end_name.len()..]);
                let joined=tokens[..start].iter().copied().chain(std::iter::once(combined.as_str()))
                    .chain(tokens[end+1..].iter().copied()).collect::<Vec<_>>().join(" ");
                if !digit_runs(&self.base).eq(digit_runs(&joined)){continue}
                // Preserve each original pair and reject newly changed region names.
                if regional.as_ref().is_some_and(|(_,expected,_)|
                    joined_regions(&joined).is_none_or(|(_,remaining,_)|remaining!=*expected)){continue}
                let name=key(&name);
                self.keys.insert(name.clone());
                if self.keys.len()>MAX_NAMES{return None}
                if let Some(existing)=self.candidates.iter_mut().find(|c|
                    c.start==start&&c.end==end&&c.name==name){
                    if corrected{existing.corrected=Some(joined)}else{existing.raw=Some(joined)}
                }else{
                    if self.candidates.len()>=MAX_NAMES{return None}
                    let (raw,corrected)=if corrected{(None,Some(joined))}else{(Some(joined),None)};
                    self.candidates.push(RoadJoin{name,start,end,raw,corrected});
                }
            }
        }
        Some(())
    }

    fn resolve(self,tx:&Transaction<'_>,original:&Result<Query,ParseFailure>)->Result<Option<Query>,String>{
        let bindings=(1..=self.keys.len()).map(|n|format!("?{n}")).collect::<Vec<_>>().join(",");
        let mut stmt=tx.prepare(&format!(
            "SELECT name FROM user_address_names WHERE kind=0 AND name IN ({bindings})")).map_err(db_error)?;
        let found=stmt.query_map(rusqlite::params_from_iter(self.keys.iter()),|row|row.get::<_,String>(0))
            .map_err(db_error)?.collect::<rusqlite::Result<BTreeSet<_>>>().map_err(db_error)?;
        let known=self.standalone.intersection(&found).count();
        // A valid independent road condition or multiple distinct official
        // names is not permission to swallow adjacent search terms.
        if known>1||known==1&&original.as_ref().is_ok_and(|q|
            q.terms.iter().filter(|t|road_word(t)).count()==1){return Ok(None)}
        let mut matching=self.candidates.into_iter().filter(|c|found.contains(&c.name));
        let Some(candidate)=matching.next() else{return Ok(None)};
        if matching.next().is_some(){return Ok(None)}
        for (spelling,pair) in [(candidate.corrected.as_deref(),self.spaced_number),
            (candidate.raw.as_deref(),None)]{
            let Some(spelling)=spelling else{continue};
            let Ok(mut q)=Query::from_search_terms(&self.base,&self.detail,spelling,attached_number()) else{continue};
            if q.terms.iter().filter(|t|road_word(t)).count()!=1||!q.terms.contains(&candidate.name)||
                q.level.as_deref()==Some("산")||!self.detail.is_empty()&&q.number_parts.is_none()||
                pair.is_some_and(|n|!q.accepts_spaced_number(n)){continue}
            q.confirmed_road=Some(candidate.name.clone());
            return Ok(Some(q))
        }
        Ok(None)
    }
}

const QUERY_LIMIT_ERROR:&str="주소 번호 또는 검색어를 더 구체적으로 입력하세요.";
enum ParseFailure{MultipleNumbers,Other(String)}
impl From<&str> for ParseFailure{
    fn from(s:&str)->Self{Self::Other(s.to_owned())}
}
impl ParseFailure{
    fn message(self)->String{
        match self{Self::MultipleNumbers=>QUERY_LIMIT_ERROR.into(),Self::Other(s)=>s}
    }
}

// A whole written building name may have numbers or address-like endings.
// Never relax a written address number, level, detail or input limit here.
fn building_literal(base:&str,detail:&str)->bool{
    if !detail.is_empty()||base.split_whitespace().count()>8||
        !base.chars().any(char::is_alphabetic)||
        digit_runs(base).any(|n|n.parse::<u32>().is_err()){return false}
    let mut possible=false;
    for t in base.split_whitespace(){
        if matches!(t,"지하"|"공중"|"수상"|"산")||
            attached_number().is_match(t)||
            ["지하","공중","수상","산"].iter().any(|m|t.strip_prefix(*m).is_some_and(|n|number(n).is_some())){
            return false
        }
        possible|=road_word(t)||lot_word(t)||t.bytes().any(|b|b.is_ascii_digit());
    }
    possible
}
fn numbered_address_terms(base:&str)->bool{
    base.split_whitespace().any(|t|road_word(t)||lot_word(t)||region_word(t))
}

struct Query{
    base:String,detail:String,terms:Vec<String>,number:Option<String>,
    number_parts:Option<(u32,u32)>,level:Option<String>,
    postal:bool,postcode_hint:Option<String>,confirmed_road:Option<String>,
    joined_regions:BTreeSet<String>,
}
impl Query{
    fn parse(raw:&str)->Result<(Result<Self,ParseFailure>,Option<RoadJoins>,Option<String>),String>{
        if raw.chars().count()>160||raw.chars().any(char::is_control){return Err("검색어를 확인하세요.".into())}
        let input=raw.trim_start();
        if input.trim().is_empty(){return Err("주소 검색어를 입력하세요.".into())}
        static DETAIL:OnceLock<regex::Regex>=OnceLock::new();
        let detail_re=DETAIL.get_or_init(||regex::Regex::new(r"(?P<detail>(?:\s+[0-9]+(?:-[0-9]+)?\s*(?:동|층|호))+\s*)$").expect("search detail"));
        let attached=attached_number();
        let (mut base,mut detail)=(input.trim_end(),"");
        if let Some(m)=detail_re.find(input){
            let before=input[..m.start()].trim_end();
            if before.split_whitespace().any(|w|number(w).is_some()||attached.is_match(w)){
                base=before;detail=m.as_str().trim_start();
            }
        }
        let normalized=normalize(base);
        let base=normalized.as_str();
        let spaced=spaced_number(base);
        let original=if let Some((joined,pair))=&spaced{
            match Self::from_search_terms(base,detail,joined,attached){
                Ok(q) if q.accepts_spaced_number(*pair)=>Ok(q),
                _=>Self::from_search_terms(base,detail,base,attached),
            }
        }else{Self::from_search_terms(base,detail,base,attached)};
        let (terms_base,pair)=spaced.as_ref().map_or((base,None),|(joined,pair)|
            (joined.as_str(),Some(*pair)));
        // Only a deferred multiple-number failure needs its own original base.
        // A successful final query already owns it.
        let literal=(matches!(&original,Err(ParseFailure::MultipleNumbers))&&
            !numbered_address_terms(base)&&building_literal(base,detail)).then(||base.to_owned());
        if let Some(joins)=RoadJoins::prepare(base,detail,terms_base,attached,pair){
            return Ok((original,Some(joins),literal))
        }
        match original{
            Ok(q)=>Ok((Ok(q),None,None)),
            Err(ParseFailure::MultipleNumbers) if literal.is_some()=>
                Ok((Err(ParseFailure::MultipleNumbers),None,literal)),
            Err(e)=>Err(e.message()),
        }
    }

    fn from_search_terms(base:&str,detail:&str,terms_base:&str,attached:&regex::Regex)->Result<Self,ParseFailure>{
        if let Some((joined,regions,_))=joined_regions(terms_base){
            if let Ok(mut q)=Self::from_base(base,detail,&joined,attached){
                if q.number_parts.is_some()&&q.explicit_address_context()&&
                    regions.iter().all(|t|q.terms.contains(t)){
                    q.joined_regions=regions;
                    return Ok(q)
                }
            }
        }
        Self::from_base(base,detail,terms_base,attached)
    }

    // No free-text building-name or independent extra number is consumed.
    // A split road name can qualify only after the existing dictionary join.
    fn accepts_spaced_number(&self,pair:(u32,u32))->bool{
        self.number_parts==Some(pair)&&self.explicit_address_context()
    }

    fn explicit_address_context(&self)->bool{
        if self.postal||!self.terms.iter().all(|t|road_word(t)||region_word(t)){return false}
        let roads=self.terms.iter().filter(|t|road_word(t)).count();
        if roads==1{return self.level.as_deref()!=Some("산")}
        roads==0&&self.terms.iter().any(|t|lot_word(t)&&province(t).is_none())&&
            !matches!(self.level.as_deref(),Some("지하"|"공중"|"수상"))
    }

    fn from_base(base:&str,detail:&str,terms_base:&str,attached:&regex::Regex)->Result<Self,ParseFailure>{
        let postal=base.len()==5&&digits(base);
        let mut terms=Vec::new();
        let mut numbers=Vec::new();
        let mut level=None;
        if !postal{
            for token in terms_base.split_whitespace(){
                if matches!(token,"지하"|"공중"|"수상"|"산"){
                    if level.replace(token.to_owned()).is_some(){return Err("주소 구분을 확인하세요.".into())}
                }else if let Some(n)=number(token){
                    numbers.push(n);
                }else if let Some(c)=attached.captures(token){
                    terms.push(key(c.get(1).unwrap().as_str()));
                    if let Some(m)=c.get(2){
                        if level.replace(m.as_str().to_owned()).is_some(){return Err("주소 구분을 확인하세요.".into())}
                    }
                    let n=number(c.get(3).unwrap().as_str()).ok_or("주소 번호를 확인하세요.")?;
                    numbers.push(n);
                }else if let Some((mark,n))=["지하","공중","수상","산"].into_iter().find_map(|m|
                    token.strip_prefix(m).and_then(number).map(|n|(m,n))){
                    if level.replace(mark.to_owned()).is_some(){return Err("주소 구분을 확인하세요.".into())}
                    numbers.push(n);
                }else{
                    terms.push(key(token));
                }
            }
        }
        if terms.len()>8{return Err(QUERY_LIMIT_ERROR.into())}
        if numbers.len()>1{return Err(ParseFailure::MultipleNumbers)}
        terms.sort();terms.dedup();
        let number_parts=numbers.pop();
        let number=number_parts.map(|(main,sub)|numbered(main,sub));
        Ok(Self{base:base.to_owned(),detail:detail.to_owned(),terms,number,number_parts,level,postal,postcode_hint:None,confirmed_road:None,joined_regions:BTreeSet::new()})
    }
}
#[derive(Clone,Eq,PartialEq,Ord,PartialOrd)]
struct AddressKey(String,String,i64,i64,i64);
pub(crate) struct Candidate{
    id:AddressKey,
    pub(crate) road:String,pub(crate) jibun:String,pub(crate) postcode:String,pub(crate) building:String,
    province:String,district:String,town:String,village:String,legal_code:String,
    pub(crate) related:String,
}
impl Candidate{
    #[cfg(test)]
    pub(crate) fn ui_test_fixture()->Self{
        Self{id:AddressKey("synthetic".into(),"synthetic".into(),0,54,0),
            road:"경기도 의정부시 경의로75번길 54".into(),jibun:"경기도 의정부시 의정부동 54".into(),
            postcode:"11652".into(),building:"재훈빌라".into(),
            province:"경기도".into(),district:"의정부시".into(),town:String::new(),
            village:String::new(),legal_code:String::new(),related:String::new()}
    }
    fn from_row(r:&rusqlite::Row<'_>)->rusqlite::Result<Self>{
        Ok(Self{id:AddressKey(r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?),
            road:r.get(5)?,jibun:r.get(6)?,postcode:r.get(7)?,building:r.get(8)?,
            province:r.get(9)?,district:r.get(10)?,town:r.get(11)?,village:r.get(12)?,
            legal_code:r.get(13)?,related:r.get(14)?})
    }
    fn road_name(&self)->&str{
        let Some(rest)=self.road.strip_prefix(self.province.as_str())else{return ""};
        let rest=rest.trim_start();
        let Some(rest)=rest.strip_prefix(self.district.as_str())else{return ""};
        let rest=rest.trim_start();
        let rest=if self.town.ends_with(['읍','면']){
            let Some(tail)=rest.strip_prefix(self.town.as_str())else{return ""};
            tail.trim_start()
        }else{rest};
        let Some((base,number))=rest.rsplit_once(' ')else{return ""};
        if self::number(number)!=Some((self.id.3 as u32,self.id.4 as u32)){return ""}
        let base=base.trim_end();
        match self.id.2{
            1=>base.strip_suffix(" 지하").unwrap_or(base),
            2=>base.strip_suffix(" 공중").unwrap_or(base),
            3=>base.strip_suffix(" 수상").unwrap_or(base),
            _=>base,
        }
    }
    fn lot(&self)->&str{if self.related.is_empty(){&self.jibun}else{&self.related}}
    fn lot_name(&self)->&str{lot_regions(self.lot()).next_back().unwrap_or("")}
    fn lot_number(&self)->&str{lot_number(self.lot())}
    fn lot_mountain(&self)->bool{lot_mountain(self.lot())}
    pub(crate) fn json(&self,rank:u8)->Value{
        json!({"key":{"id":self.id.0,"roadCode":self.id.1,"level":self.id.2,"main":self.id.3,"sub":self.id.4},
            "roadAddress":self.road,"jibunAddress":self.jibun,"matchedJibun":self.related,
            "postcode":self.postcode,"buildingName":self.building,"administrativeCode":self.legal_code,
            "matchType":match rank{0=>"EXACT",1=>"NORMALIZED",2=>"NUMBER",3=>"BUILDING",
                4=>"TOKENS",5=>"PARTIAL",_=>"NEAR"}})
    }
}
#[derive(Clone,Copy,Eq,PartialEq,Ord,PartialOrd)]
enum Source{Road,Lot,Related,Building,Postcode}
impl Source{
    fn related(self)->bool{self==Self::Related}
    fn kind(self)->u8{match self{Self::Road=>0,Self::Lot=>1,Self::Related=>2,Self::Building=>3,Self::Postcode=>4}}
    fn active(self)->&'static str{if self==Self::Building{"active=1 AND building<>''"}else{"active=1"}}
    fn name(self)->String{match self{Self::Road=>ROAD_NAME.into(),
        Self::Lot|Self::Related=>lot_name(),Self::Building=>BUILDING.into(),Self::Postcode=>"postcode".into()}}
    fn address(self,compact:bool)->String{
        let col=if self==Self::Road{"road"}else{"jibun"};
        if compact{format!("replace({col},' ','')")}else{col.into()}
    }
}
const COLS:&str="a.id,a.road_code,a.level,a.main,a.sub,a.road,a.jibun,a.postcode,a.building,a.province,a.district,a.town,a.village,a.legal_code";
struct Search<'a,'b>{
    tx:&'a Transaction<'b>,query:&'a Query,
    exact_keys:&'a BTreeSet<String>,base_key:&'a str,
    candidates:BTreeMap<(AddressKey,String),(Candidate,Option<u8>)>,refine:bool,
}
impl Search<'_,'_>{
    fn probe(&mut self,source:Source,predicate:&str,args:&[String])->Result<(),String>{
        self.probe_filtered(source,predicate,args,&[])
    }
    fn probe_filtered(&mut self,source:Source,predicate:&str,args:&[String],terms:&[String])->Result<(),String>{
        let found=Self::fetch(self.tx,source,predicate,args,terms,MAX_ROUTE+1)?;
        if found.len()>MAX_ROUTE||self.candidates.len()+found.iter().filter(|c|
            !self.candidates.contains_key(&(c.id.clone(),c.related.clone()))).count()>MAX_CANDIDATES{
            self.refine=true;return Ok(())
        }
        let q=self.query;
        let (exact_keys,base_key)=(self.exact_keys,self.base_key);
        for c in found{
            self.candidates.entry((c.id.clone(),c.related.clone())).or_insert_with(||{
                let score=rank(&c,q,exact_keys,base_key);
                (c,score)
            });
        }
        Ok(())
    }
    fn fetch(tx:&Transaction<'_>,source:Source,predicate:&str,args:&[String],terms:&[String],limit:usize)->Result<Vec<Candidate>,String>{
        let mut args=args.to_vec();
        let mut filter=String::new();
        let related=if source.related(){"||' '||l.jibun"}else{""};
        let hay=format!("lower(replace(a.road||' '||a.jibun||' '||a.building||' '||a.province||' '||a.district||' '||a.town||' '||a.village{related},' ',''))");
        for term in terms{
            // A province abbreviation can also be a city name (광주).
            // Let the source-aware rank resolve it; never rewrite it here.
            if road_word(term)||lot_word(term)||province(term).is_some(){continue}
            args.push(term.to_owned());
            filter.push_str(&format!(" AND instr({hay},?{})>0",args.len()));
        }
        // For related lots the predicate is evaluated on the indexed source
        // before the original composite-key join. Both records must be active.
        let sql=if source.related(){
            format!("SELECT {COLS},l.jibun FROM
                (SELECT * FROM related_lots WHERE active=1 AND ({predicate})) l
                JOIN addresses a ON a.id=l.id AND a.road_code=l.road_code AND a.level=l.level
                    AND a.main=l.road_main AND a.sub=l.road_sub WHERE a.active=1{filter} LIMIT {limit}")
        }else{
            let building=if source==Source::Building{" AND building<>''"}else{""};
            format!("SELECT {COLS},'' FROM addresses a WHERE active=1{building} AND ({predicate}){filter} LIMIT {limit}")
        };
        let mut stmt=tx.prepare(&sql).map_err(db_error)?;
        let found=stmt.query_map(rusqlite::params_from_iter(args.iter()),Candidate::from_row)
            .map_err(db_error)?.collect::<rusqlite::Result<Vec<_>>>().map_err(db_error)?;
        Ok(found)
    }
    // One indexed IN probe for the discovered spellings.
    fn names(&self,source:Source,names:&[String],number:Option<&str>,filters:&[String],limit:usize)->Result<Vec<Candidate>,String>{
        if names.is_empty(){return Ok(Vec::new())}
        let mut args=names.to_vec();
        let expr=source.name();
        let bindings=(1..=args.len()).map(|i|format!("?{i}")).collect::<Vec<_>>().join(",");
        let mut predicate=format!("{expr} IN ({bindings})");
        if let Some(n)=number{
            if matches!(source,Source::Road|Source::Related){
                let (main,sub)=self::number(n).ok_or("주소 번호 오류")?;
                args.push(main.to_string());predicate.push_str(&format!(" AND main=?{}",args.len()));
                args.push(sub.to_string());predicate.push_str(&format!(" AND sub=?{}",args.len()));
            }else if source==Source::Lot{
                args.push(n.to_owned());predicate.push_str(&format!(" AND {LOT_NUMBER}=?{}",args.len()));
            }
        }
        Self::fetch(self.tx,source,&predicate,&args,filters,limit)
    }
    fn prefix(&mut self,source:Source,expr:&str,term:&str,number:Option<&str>,exact:bool)->Result<(),String>{
        self.prefix_filtered(source,expr,term,number,exact,&[])
    }
    fn prefix_filtered(&mut self,source:Source,expr:&str,term:&str,number:Option<&str>,exact:bool,
        filters:&[String])->Result<(),String>{
        if term.is_empty(){return Ok(())}
        let mut args=vec![term.to_owned()];
        let mut predicate=if exact{format!("{expr}=?1")}else{
            args.push(format!("{term}\u{10ffff}"));format!("{expr}>=?1 AND {expr}<?2")
        };
        if let Some(n)=number{
            if matches!(source,Source::Road|Source::Related){
                let (main,sub)=self::number(n).ok_or("주소 번호 오류")?;
                args.push(main.to_string());predicate.push_str(&format!(" AND main=?{}",args.len()));
                args.push(sub.to_string());predicate.push_str(&format!(" AND sub=?{}",args.len()));
            }else if source==Source::Lot{
                args.push(n.to_owned());predicate.push_str(&format!(" AND {LOT_NUMBER}=?{}",args.len()));
            }
        }
        self.probe_filtered(source,&predicate,&args,filters)
    }
}
// Region conditions belong to the address spelling being searched. Do not
// combine the locality of a related lot with the number of the main road.
fn lot_regions(lot:&str)->std::str::SplitWhitespace<'_>{
    let base=lot.trim_end_matches(|x:char|x.is_ascii_digit()||x=='-').trim_end();
    base.strip_suffix(" 산").unwrap_or(base).split_whitespace()
}
fn lot_number(lot:&str)->&str{
    let base=lot.trim_end_matches(|x:char|x.is_ascii_digit()||x=='-');
    &lot[base.len()..]
}
fn lot_mountain(lot:&str)->bool{
    lot.trim_end_matches(|x:char|x.is_ascii_digit()||x=='-').ends_with(" 산")
}
fn regions(c:&Candidate,road:bool)->Vec<&str>{
    if road{
        [&c.province,&c.district,&c.town,&c.village].into_iter()
            .flat_map(|s|s.split_whitespace()).collect()
    }else{
        lot_regions(c.lot()).collect()
    }
}
fn region_word(s:&str)->bool{
    s.ends_with(['시','군','구','읍','면','동','리'])||province(s).is_some()
}
fn aliases(s:&str)->Vec<&str>{
    if let Some((official,variants))=PROVINCE_ALIASES.iter().find(|(p,_)|*p==s){
        let mut out=vec![*official];out.extend(variants.iter().copied());return out
    }
    let short=s.trim_end_matches(['시','군','구','읍','면','동','리']);
    if short.chars().count()>=2&&short!=s{vec![s,short]}else{vec![s]}
}
fn region_match(c:&Candidate,t:&str,road:bool)->bool{
    region_match_fields(regions(c,road),t)
}
fn region_match_fields<'a>(fields:impl IntoIterator<Item=&'a str>,t:&str)->bool{
    // Match complete official administrative tokens or aliases in order,
    // optionally omitting tokens. No arbitrary substring across boundaries.
    let mut states=BTreeSet::from([0usize]);
    for field in fields{
        let mut next=states.clone();
        let variants=aliases(field);
        for &offset in &states{
            for &variant in &variants{
                if t[offset..].starts_with(variant){next.insert(offset+variant.len());}
            }
        }
        states=next;
    }
    states.contains(&t.len())
}
fn name_match(c:&Candidate,t:&str,road:bool,name:&str)->bool{
    if name.is_empty(){return false}
    if name==t{return true}
    t.strip_suffix(name).is_some_and(|prefix|
        !prefix.is_empty()&&region_match(c,prefix,road))
}
fn single_region_match(c:&Candidate,t:&str,road:bool)->bool{
    regions(c,road).into_iter().any(|field|aliases(field).contains(&t))
}
fn term_match_on(c:&Candidate,q:&Query,t:&str,road:bool,name:&str,building:&str)->bool{
    if q.joined_regions.contains(t){return single_region_match(c,t,road)}
    if region_match(c,t,road)||name_match(c,t,road,name){return true}
    // A written region or full road name is a condition, not a substring
    // of another building/address. Partial free-text still works.
    if region_word(t)||road_word(t){return false}
    name.contains(t)||building.contains(t)||
        regions(c,road).iter().any(|r|key(r).contains(t))
}
fn number_matches(c:&Candidate,q:&Query)->(bool,bool){
    let r=match q.level.as_deref(){Some("산")=>false,Some("지하")=>c.id.2==1,
        Some("공중")=>c.id.2==2,Some("수상")=>c.id.2==3,_=>true};
    let l=match q.level.as_deref(){Some("산")=>c.lot_mountain(),
        Some("지하"|"공중"|"수상")=>false,_=>true};
    (r&&q.number_parts.is_none_or(|n|n==(c.id.3 as u32,c.id.4 as u32)),
     l&&q.number.as_ref().is_none_or(|n|n==c.lot_number()))
}
fn rank(c:&Candidate,q:&Query,exact_keys:&BTreeSet<String>,base_key:&str)->Option<u8>{
    if q.postal{return (c.postcode==q.base).then_some(2)}
    if q.postcode_hint.as_deref().is_some_and(|code|code!=c.postcode){return None}
    // An official road join is a condition on every result, including exact
    // address spellings. A lot spelling alone cannot establish that road.
    let confirmed_numbers=if let Some(confirmed)=q.confirmed_road.as_deref(){
        let numbers=number_matches(c,q);
        if !numbers.0||key(c.road_name())!=confirmed{return None}
        Some(numbers)
    }else{None};
    // Preserve the original exact/compact keys. A new regional hypothesis
    // still has to match the same spelling's official locality.
    let exact_regions=|v:&str,road:bool|q.joined_regions.is_empty()||
        if road{q.joined_regions.iter().all(|t|single_region_match(c,t,true))}
        else if v==c.lot(){q.joined_regions.iter().all(|t|single_region_match(c,t,false))}
        else{
            let base=v.trim_end_matches(|x:char|x.is_ascii_digit()||x=='-').trim_end();
            let base=base.strip_suffix(" 산").unwrap_or(base);
            q.joined_regions.iter().all(|t|base.split_whitespace().any(|field|aliases(field).contains(&t.as_str())))
        };
    for (v,road) in [(&c.road,true),(&c.jibun,false),(&c.related,false)]{
        if (road||q.confirmed_road.is_none())&&*v==q.base&&exact_regions(v,road){return Some(0)}
    }
    for (v,road) in [(&c.road,true),(&c.jibun,false),(&c.related,false)]{
        if (road||q.confirmed_road.is_none())&&exact_keys.contains(&compact(v))&&digit_runs(&q.base).eq(digit_runs(v))&&exact_regions(v,road){return Some(1)}
    }
    let (r,l)=confirmed_numbers.unwrap_or_else(||number_matches(c,q));
    let has_road=q.terms.iter().any(|t|road_word(t));
    let has_lot=!has_road&&q.terms.iter().any(|t|lot_word(t)&&province(t).is_none());
    // Numeric tokens can also belong to the official building name.
    // Permit this interpretation only with literal name evidence, never
    // by ignoring the number on a road or lot query.
    let building=key(&c.building);
    if q.joined_regions.is_empty()&&!has_road&&!has_lot&&q.level.is_none()&&q.number.is_some()&&
        building.starts_with(base_key)&&
        digit_runs(&q.base).all(|n|digit_runs(&c.building).any(|v|v==n)){return Some(3)}
    // Keep normalized names only for this evaluation, not in stored rows.
    let road_name=r.then(||key(c.road_name()));
    let lot_name=(l&&!has_road).then(||key(c.lot_name()));
    let road_ok=road_name.as_deref().is_some_and(|name|
        q.terms.iter().all(|t|term_match_on(c,q,t,true,name,&building))&&
        (!has_road||q.terms.iter().filter(|t|road_word(t)).all(|t|name_match(c,t,true,name))));
    let lot_ok=lot_name.as_deref().is_some_and(|name|
        q.terms.iter().all(|t|term_match_on(c,q,t,false,name,&building))&&
        (!has_lot||q.terms.iter().filter(|t|lot_word(t)&&province(t).is_none())
            .any(|t|name_match(c,t,false,name))));
    if !(if has_lot&&q.number.is_some(){lot_ok}else{road_ok||lot_ok}){return None}
    if q.number.is_some(){return Some(2)}
    if q.terms.iter().any(|t|building==*t){return Some(3)}
    let prefix_ok=|road,name:&str|q.terms.iter().all(|t|region_match(c,t,road)||name_match(c,t,road,name)||
        name.starts_with(t)||building.starts_with(t));
    Some(if (road_ok&&road_name.as_deref().is_some_and(|name|prefix_ok(true,name)))||
        (lot_ok&&lot_name.as_deref().is_some_and(|name|prefix_ok(false,name))){4}else{5})
}
fn one_edit(a:&str,b:&str)->bool{
    if a==b||a.chars().count()<3||a.chars().count()>40||b.chars().count()>41||
        !digit_runs(a).eq(digit_runs(b)){return false}
    if !a.chars().filter(|x|!('가'..='힣').contains(x))
        .eq(b.chars().filter(|x|!('가'..='힣').contains(x))){return false}
    let x=a.chars().map(|v|v as u32).collect::<Vec<_>>();
    let y=b.chars().map(|v|v as u32).collect::<Vec<_>>();
    edit_distance(&x,&y)==1&&edit_distance(&jamo(a),&jamo(b))<=2
}
// Names are read in key order, in batches, without treating the batch
// size as the total number of matches. Work is capped separately.
fn vocabulary(tx:&Transaction<'_>,source:Source,term:&str,near:bool,after:&str,limit:usize)->Result<Vec<String>,String>{
    let len=term.chars().count();
    let sql=if near{"SELECT name FROM user_address_names WHERE kind=?1 AND name>?2 AND
        length(name) BETWEEN ?3 AND ?4 AND (substr(name,1,1)=?5 OR substr(name,-1)=?6)
        ORDER BY name LIMIT ?7"}
        else{"SELECT name FROM user_address_names WHERE kind=?1 AND name>?2 AND instr(name,?3)>0 ORDER BY name LIMIT ?4"};
    let mut stmt=tx.prepare(sql).map_err(db_error)?;
    let mut rows=if near{
        let first=term.chars().next().ok_or("검색어 오류")?.to_string();
        let last=term.chars().next_back().ok_or("검색어 오류")?.to_string();
        stmt.query(rusqlite::params![source.kind(),after,len.saturating_sub(1) as i64,(len+1) as i64,first,last,limit as i64])
    }else{stmt.query(rusqlite::params![source.kind(),after,term,limit as i64])}.map_err(db_error)?;
    let mut names=Vec::new();
    while let Some(row)=rows.next().map_err(db_error)?{names.push(row.get(0).map_err(db_error)?);}
    Ok(names)
}
fn candidate_name(c:&Candidate,source:Source)->String{
    key(match source{Source::Road=>c.road_name(),Source::Lot|Source::Related=>c.lot_name(),
        Source::Building=>&c.building,Source::Postcode=>""})
}
fn expanded_rank(c:&Candidate,q:&Query,source:Source,index:usize,near:bool)->Option<u8>{
    if q.joined_regions.contains(&q.terms[index])||
        q.postcode_hint.as_deref().is_some_and(|code|code!=c.postcode){return None}
    let score=if near{6}else{5};
    // The name has already passed the partial or edit-distance check.
    let road=source==Source::Road;
    if source==Source::Building{
        if q.number.is_some()||q.level.is_some(){return None}
    }else{
        let (r,l)=number_matches(c,q);
        if !(if road{r}else{l}){return None}
        if source==Source::Related&&c.related.is_empty(){return None}
        if source==Source::Lot&&!c.related.is_empty(){return None}
    }
    let building=key(&c.building);
    let other=|road|{
        let name=key(if road{c.road_name()}else{c.lot_name()});
        q.terms.iter().enumerate().all(|(i,w)|i==index||term_match_on(c,q,w,road,&name,&building))
    };
    (if source==Source::Building{other(true)||other(false)}else{other(road)}).then_some(score)
}
fn merge_ranked(ranked:&mut BTreeMap<AddressKey,(u8,Candidate)>,score:u8,c:Candidate)->bool{
    if !ranked.contains_key(&c.id)&&ranked.len()>=MAX_CANDIDATES{return false}
    let better=ranked.get(&c.id).is_none_or(|(r,old)|
        (score,c.related.is_empty(),&c.related)<(*r,old.related.is_empty(),&old.related));
    if better{ranked.insert(c.id.clone(),(score,c));}
    true
}
fn expanded_search(search:&mut Search<'_,'_>,q:&Query,near:bool,
    ranked:&mut BTreeMap<AddressKey,(u8,Candidate)>,work:&mut usize)->Result<(),String>{
    let explicit_road=q.terms.iter().any(|t|road_word(t));
    for (i,t) in q.terms.iter().enumerate(){
        if q.confirmed_road.as_ref()==Some(t)||q.joined_regions.contains(t){continue}
        let len=t.chars().count();
        if province(t).is_some()||t.ends_with(['시','군','구'])||len<(if near{3}else{2})||len>40{continue}
        if explicit_road&&!road_word(t){continue}
        let filters=q.terms.iter().enumerate().filter(|(j,_)|*j!=i)
            .map(|(_,w)|w.clone()).collect::<Vec<_>>();
        for source in [Source::Road,Source::Lot,Source::Related,Source::Building]{
            if explicit_road&&source!=Source::Road{continue}
            if q.number.is_some()&&source==Source::Building{continue}
            if near&&source!=Source::Building&&q.number.is_none(){continue}
            if near&&lot_word(t)&&source==Source::Road{continue}
            // Try bounded regional candidates first. The supplied other
            // term must match a real administrative token, not a typo.
            let mut scoped=BTreeMap::new();
            let mut prefixes=BTreeSet::new();
            for term in &filters{
                if term.chars().count()<2||road_word(term){continue}
                // Without a number, a broad region scan would discard the
                // very candidate set the dictionary can retrieve cheaply.
                if q.number.is_none(){continue}
                prefixes.extend(normalized_candidate_keys(term));
            }
            let scope_source=if source==Source::Building{Source::Road}else{source};
            let scoped_end=(*work+MAX_ROUTE).min(MAX_CANDIDATES);
            for p in prefixes{
                if *work>=scoped_end{search.refine=true;break}
                let col=if scope_source==Source::Road{"road"}else{"jibun"};
                let expr=scope_source.address(true);
                let mut args=vec![p.clone(),format!("{p}\u{10ffff}")];
                let mut predicate=format!("{expr}>=?1 AND {expr}<?2");
                if let Some(n)=q.number.as_deref(){
                    args.push(n.to_owned());
                    predicate.push_str(&format!(" AND substr({col},length(rtrim({col},'0123456789-'))+1)=?3"));
                }
                let limit=scoped_end-*work+1;
                let found=Search::fetch(search.tx,scope_source,&predicate,&args,&filters,limit)?;
                if found.len()>=limit{
                    search.refine=true;
                    *work=scoped_end;
                    break
                }
                *work+=found.len();
                for c in found{
                    if filters.iter().any(|w|region_match(&c,w,scope_source==Source::Road)){
                        scoped.entry((c.id.clone(),c.related.clone())).or_insert(c);
                    }
                }
            }
            // One similarity decision per distinct name in this scoped route.
            let mut checked=BTreeMap::<String,bool>::new();
            let mut scoped_match=false;
            for c in scoped.into_values(){
                let name=candidate_name(&c,source);
                let accepted=*checked.entry(name.clone()).or_insert_with(||
                    name!=*t&&!name.is_empty()&&(if near{one_edit(t,&name)}else{name.contains(t)}));
                if accepted{
                    if let Some(score)=expanded_rank(&c,q,source,i,near){
                        scoped_match=true;
                        if !merge_ranked(ranked,score,c){search.refine=true;return Ok(())}
                    }
                }
            }
            // A scoped hit is useful, but does not prove that all alternate
            // regional spellings were covered. Keep the limitation explicit.
            if scoped_match{search.refine=true;continue}
            let mut after=String::new();
            loop{
                if *work>=MAX_CANDIDATES{search.refine=true;return Ok(())}
                let batch=(MAX_CANDIDATES-*work).min(MAX_NAMES);
                let names=vocabulary(search.tx,source,t,near,&after,batch)?;
                let n=names.len();
                if n==0{break}
                after=names.last().unwrap().clone();
                *work+=n;
                let names=names.into_iter().filter(|name|name!=t&&
                    *checked.entry(name.clone()).or_insert_with(||!near||one_edit(t,name))).collect::<Vec<_>>();
                if !names.is_empty(){
                    let limit=MAX_CANDIDATES-*work+1;
                    let found=search.names(source,&names,q.number.as_deref(),&filters,limit)?;
                    if found.len()>=limit{
                        search.refine=true;
                        *work=(*work+found.len()).min(MAX_CANDIDATES);
                    }else{
                        *work+=found.len();
                        for c in found{
                            if names.binary_search(&candidate_name(&c,source)).is_err(){continue}
                            if let Some(score)=expanded_rank(&c,q,source,i,near){
                                if !merge_ranked(ranked,score,c){
                                    search.refine=true;return Ok(())
                                }
                            }
                        }
                    }
                }
                if n<batch{break}
            }
        }
    }
    Ok(())
}

pub(crate) fn original_search_url(original:&str)->Option<reqwest::Url>{
    if original.trim().is_empty()||original.chars().count()>255
        ||original.chars().any(char::is_control){return None;}
    let mut url=reqwest::Url::parse("https://search.naver.com/search.naver").ok()?;
    url.query_pairs_mut().append_pair("query",original);
    Some(url)
}
// Building-name matches can suggest a route, but cannot certify a delivery
// address. In particular a complex can have several road numbers.
pub(crate) struct BuildingAddressHint<'a>{
    regions:Vec<&'a str>,
    root:String,
    name:String,
    section:Option<String>,
    dong:Option<&'a str>,
}
fn building_name_key(name:&str)->String{
    name.chars().filter(|c|c.is_alphanumeric())
        .flat_map(char::to_lowercase).collect::<String>()
        .replace("ipark","아이파크").replace("아파트","").replace("아이파크","")
}
pub(crate) fn building_address_hint(address:&str)->Option<BuildingAddressHint<'_>>{
    use std::sync::OnceLock;
    static REGION:OnceLock<regex::Regex>=OnceLock::new();
    static NUMBERED:OnceLock<regex::Regex>=OnceLock::new();
    static DETAIL:OnceLock<regex::Regex>=OnceLock::new();
    static SECTION:OnceLock<regex::Regex>=OnceLock::new();
    static MARKER:OnceLock<regex::Regex>=OnceLock::new();
    let address=address.trim();
    if address.is_empty()||address.chars().count()>240||address.chars().any(char::is_control){return None;}
    let region=REGION.get_or_init(||regex::Regex::new(r"^[가-힣]{2,}(?:시|군|구|읍|면|동|리)$").unwrap());
    let numbered=NUMBERED.get_or_init(||regex::Regex::new(
        r"(?:대로|로|길|동|리|읍|면)\s*(?:(?:지하|공중|수상|산)\s*)?[0-9]+(?:-[0-9]+)?(?:\s|$)"
    ).unwrap());
    if numbered.is_match(address){return None;}
    let mut regions=Vec::new();
    let mut name=address;
    while let Some((token,rest))=name.split_once(char::is_whitespace){
        if province(token).is_none()&&!region.is_match(token){break;}
        regions.push(token);
        name=rest.trim_start();
    }
    if !regions.iter().any(|region|region.ends_with(['시','군','구']))
        && !regions.iter().any(|region|province(region).is_some_and(|name|name=="세종특별자치시")){
        return None;
    }
    let detail=DETAIL.get_or_init(||regex::Regex::new(
        r"(?:^|\s+)(?:([0-9]+)\s*동)?\s*(?:[0-9]+\s*층\s*)?(?:[0-9]+\s*호)?\s*$").unwrap());
    let cap=detail.captures(name).filter(|m|m.get(0).is_some_and(|v|!v.as_str().trim().is_empty()));
    let dong=cap.as_ref().and_then(|c|c.get(1)).map(|m|m.as_str());
    let name=cap.as_ref().and_then(|c|c.get(0)).map_or(name,|m|name[..m.start()].trim_end());
    let marker=MARKER.get_or_init(||regex::Regex::new(r"(?i)아파트|단지|i[\s-]?park|아이파크|빌라|빌딩|오피스텔|타워|주공").unwrap());
    if name.is_empty()||(!marker.is_match(name)&&cap.is_none()){return None;}
    let section_re=SECTION.get_or_init(||regex::Regex::new(r"[0-9]+단지").unwrap());
    let name=building_name_key(name);
    let section=section_re.find(&name).map(|m|m.as_str().to_owned());
    let root=section_re.find(&name).map_or(name.as_str(),|m|&name[..m.start()]).to_owned();
    if root.chars().filter(|c|('가'..='힣').contains(c)).count()<2{return None;}
    Some(BuildingAddressHint{regions,root,name,section,dong})
}

pub(crate) fn fragmented_building_candidates(tx:&Transaction<'_>,hint:&BuildingAddressHint<'_>,
    postcode:&str)->Result<Vec<Value>,String>{
    const LIMIT:usize=256;
    // Use the name-prefix index without a postcode, and narrow a postcode
    // probe by the same name before counting the bounded set of records.
    let prefix=key(&hint.root);
    let upper=format!("{prefix}\u{10ffff}");
    let range=format!("{BUILDING}>=?1 AND {BUILDING}<?2");
    let found=if postcode.is_empty(){
        Search::fetch(tx,Source::Building,&range,&[prefix,upper],&[],LIMIT+1)?
    }else if postcode.len()==5&&digits(postcode){
        Search::fetch(tx,Source::Postcode,&format!("{range} AND postcode=?3"),
            &[prefix,upper,postcode.to_owned()],&[],LIMIT+1)?
    }else{return Ok(Vec::new());};
    if found.len()>LIMIT{return Ok(Vec::new());}
    let section_re=regex::Regex::new(r"[0-9]+단지").expect("building section");
    let dong_re=regex::Regex::new(r"(?:^|[^0-9])([0-9]+)\s*동(?:$|[^0-9])").expect("official building dong");
    let mut ranked=BTreeMap::new();
    for c in found{
        if c.road.is_empty()||c.building.is_empty()||!hint.regions.iter().all(|r|
            single_region_match(&c,r,true)||single_region_match(&c,r,false)){continue;}
        let official=building_name_key(&c.building);
        let section=section_re.find(&official).map(|m|m.as_str());
        if hint.section.as_deref().zip(section).is_some_and(|(a,b)|a!=b){continue;}
        let numbers=dong_re.captures_iter(&c.building).filter_map(|m|m.get(1).map(|m|m.as_str()))
            .collect::<Vec<_>>();
        let dong_confirmed=hint.dong.is_some_and(|dong|numbers.contains(&dong));
        if hint.dong.is_some()&&!numbers.is_empty()&&!dong_confirmed{continue;}
        let without_dong=if let Some(m)=dong_re.captures(&c.building).and_then(|m|m.get(1)){
            building_name_key(&c.building[..m.start()])
        }else{official};
        let same=without_dong==hint.name;
        // A short official alias is acceptable only inside already matched
        // geography. Do not promote unrelated compounds with the same prefix.
        if !same&&without_dong!=hint.root{continue;}
        let proposed=json!({"road":c.road,"jibun":c.jibun,"postcode":c.postcode,"dongMatched":dong_confirmed});
        ranked.insert((!dong_confirmed,!same,c.road,c.jibun,c.postcode),proposed);
    }
    let mut seen=BTreeSet::new();
    Ok(ranked.into_iter().filter_map(|((_,_,road,lot,code),choice)|
        seen.insert((road,lot,code)).then_some(choice)).take(4).collect())
}

// Keep the same indexed expression for candidate and conflict queries.
fn exact_buildings(tx:&Transaction<'_>,base:&str)->Result<(Vec<Candidate>,bool),String>{
    let name=key(base);
    let mut found=Search::fetch(tx,Source::Building,&format!("{BUILDING}=?1"),
        std::slice::from_ref(&name),&[],MAX_ROUTE+1)?;
    if found.len()>MAX_ROUTE{return Ok((Vec::new(),true))}
    found.retain(|c|literal_name_matches(base,&name,&c.building));
    Ok((found,false))
}
fn literal_name_matches(base:&str,name:&str,building:&str)->bool{
    key(building)==name&&digit_runs(base).eq(digit_runs(building))
}
// Only a conflict decision is needed, never full address candidates.
fn building_conflict(tx:&Transaction<'_>,base:&str)->Result<bool,String>{
    let name=key(base);
    let mut stmt=tx.prepare(&format!(
        "SELECT building FROM addresses WHERE active=1 AND building<>'' AND ({BUILDING}=?1) LIMIT ?2"))
        .map_err(db_error)?;
    let mut rows=stmt.query(rusqlite::params![name,(MAX_ROUTE+1) as i64]).map_err(db_error)?;
    let mut count=0;
    while let Some(row)=rows.next().map_err(db_error)?{
        count+=1;
        if count>MAX_ROUTE{return Ok(true)}
        let building:String=row.get(0).map_err(db_error)?;
        if literal_name_matches(base,&name,&building){return Ok(true)}
    }
    Ok(false)
}
fn collect_building_literal(tx:&Transaction<'_>,base:&str,postcode:Option<&str>,
    ranked:&mut BTreeMap<AddressKey,(u8,Candidate)>,refine:&mut bool)->Result<(),String>{
    let (found,limited)=exact_buildings(tx,base)?;
    if limited{*refine=true;return Ok(())}
    for c in found{
        if !c.road.is_empty()&&postcode.is_none_or(|code|code==c.postcode){
            if !merge_ranked(ranked,3,c){*refine=true;break}
        }
    }
    Ok(())
}

fn collect(tx:&Transaction<'_>,q:Option<&Query>,literal:Option<&str>,postcode:Option<&str>)->Result<(Vec<(u8,Candidate)>,bool),String>{
    let mut ranked=BTreeMap::<AddressKey,(u8,Candidate)>::new();
    let mut refine=false;
    if let Some(q)=q{
    // Exact keys depend on the original base, not on alternative term parses.
    let exact_keys=if q.postal{BTreeSet::new()}else{normalized_candidate_keys(&q.base).into_iter().collect()};
    let base_key=if q.postal{String::new()}else{key(&q.base)};
    let mut search=Search{tx,query:q,exact_keys:&exact_keys,base_key:&base_key,candidates:BTreeMap::new(),refine:false};
    if q.postal{
        search.prefix(Source::Postcode,"postcode",&q.base,None,true)?;
    }else{
        // Existing complete address indexes: equality probes only, no
        // change to the verification service's single-match contract.
        let args=exact_keys.iter().cloned().collect::<Vec<_>>();
        let bindings=(1..=args.len()).map(|n|format!("?{n}")).collect::<Vec<_>>().join(",");
        for source in [Source::Road,Source::Lot,Source::Related]{
            search.prefix(source,&source.address(false),&q.base,None,true)?;
            search.probe(source,&format!("{} IN ({bindings})",source.address(true)),&args)?;
        }
        // A complete exact-address match needs no broad name/region
        // probes. All three exact and compact sources have been checked.
        let exact_found=!search.refine&&search.candidates.values().any(|(_,score)|score.is_some_and(|r|r<=1));
        if !exact_found&&!q.terms.is_empty(){
            let has_road=q.terms.iter().any(|t|road_word(t));
            for t in &q.terms{
                if t.chars().count()<2{continue}
                if province(t).is_some()&&q.terms.len()==1{continue}
                if has_road&&!road_word(t){continue}
                let filters=q.terms.iter().filter(|w|*w!=t).cloned().collect::<Vec<_>>();
                for source in [Source::Road,Source::Lot,Source::Related,Source::Building]{
                    if has_road&&source!=Source::Road{continue}
                    let n=if source==Source::Building{None}else{q.number.as_deref()};
                    // Equality on the leading name enables the composite
                    // number key. Use prefix for genuinely partial names.
                    let exact=source==Source::Road&&road_word(t)||
                        matches!(source,Source::Lot|Source::Related)&&lot_word(t);
                    search.prefix_filtered(source,&source.name(),t,n,exact,&filters)?;
                }
            }
            // Compact suffix probes are only a fallback. Ordinary written
            // road/lot names never need a probe at every character.
            if !search.candidates.values().any(|(_,score)|score.is_some()){
                for t in &q.terms{
                    if !(road_word(t)||lot_word(t)){continue}
                    let filters=q.terms.iter().filter(|w|*w!=t).cloned().collect::<Vec<_>>();
                    for (offset,_) in t.char_indices().skip(1).take(24){
                        let suffix=&t[offset..];if suffix.chars().count()<2{break}
                        for source in [Source::Road,Source::Lot,Source::Related]{
                            if (source==Source::Road&&!road_word(t))||
                                (source!=Source::Road&&!lot_word(t)){continue}
                            search.prefix_filtered(source,&source.name(),suffix,q.number.as_deref(),true,&filters)?;
                        }
                    }
                }
            }
            // A bounded region probe is a fallback, not a second nationwide
            // search after an already useful name/number match.
            if !search.candidates.values().any(|(_,score)|score.is_some()){
                let explicit=q.terms.iter().find_map(|t|province(t));
                let region_terms=q.terms.iter().filter(|t|province(t).is_none()&&
                    !road_word(t)&&!lot_word(t)&&t.chars().count()>=2).count();
                let terms=q.terms.iter().filter(|t|t.chars().count()>=2&&
                    !road_word(t)&&!lot_word(t)&&province(t).is_none()).take(2).collect::<Vec<_>>();
                let mut prefixes=BTreeSet::new();
                if terms.is_empty(){
                    // Province alone is not a useful nationwide address list.
                    // A supplied number still gives the existing index a key.
                    if let Some(p)=explicit{
                        if q.number.is_some(){prefixes.insert(p.to_owned());}else{search.refine=true;}
                    }
                }else{
                    for term in terms{
                        if let Some(p)=explicit{prefixes.insert(format!("{p}{term}"));}
                        else{prefixes.extend(normalized_candidate_keys(term));}
                    }
                }
                if region_terms>2{search.refine=true;}
                for p in prefixes{
                    for source in [Source::Road,Source::Lot,Source::Related]{
                        if has_road&&source!=Source::Road{continue}
                        let mut args=vec![p.clone(),format!("{p}\u{10ffff}")];
                        let col=if source==Source::Road{"road"}else{"jibun"};
                        let expr=source.address(true);
                        let mut predicate=format!("{expr}>=?1 AND {expr}<?2");
                        if let Some(n)=q.number.as_deref(){
                            args.push(n.to_owned());
                            predicate.push_str(&format!(" AND substr({col},length(rtrim({col},'0123456789-'))+1)=?3"));
                        }
                        search.probe_filtered(source,&predicate,&args,&q.terms)?;
                    }
                }
            }
        }else if !exact_found{search.refine=true}
    }
    // Move accepted candidates out of the bounded probe map. Normal
    // candidates already obey MAX_CANDIDATES, as do expanded matches.
    for (c,score) in std::mem::take(&mut search.candidates).into_values(){
        if let Some(score)=score{
            if !merge_ranked(&mut ranked,score,c){search.refine=true;break}
        }
    }
    if ranked.is_empty()&&!search.refine{
        if let Some(base)=literal{
            collect_building_literal(tx,base,postcode,&mut ranked,&mut search.refine)?;
        }
    }
    let mut work=0;
    if ranked.is_empty()&&!q.postal{
        expanded_search(&mut search,q,false,&mut ranked,&mut work)?;
    }
    if ranked.is_empty()&&!q.postal&&work<MAX_CANDIDATES{
        expanded_search(&mut search,q,true,&mut ranked,&mut work)?;
    }
    refine=search.refine;
    }else if let Some(base)=literal{
        collect_building_literal(tx,base,postcode,&mut ranked,&mut refine)?;
    }
    let mut out=ranked.into_values().collect::<Vec<_>>();
    out.sort_by(|(ar,a),(br,b)| (ar,&a.province,&a.district,a.road_name(),a.id.3,a.id.4,&a.id)
        .cmp(&(br,&b.province,&b.district,b.road_name(),b.id.3,b.id.4,&b.id)));
    Ok((out,refine))
}

// Verify the number at the written base boundary, not a number inside a name.
fn written_base_number(q:&Query)->bool{
    let spaced=spaced_number(&q.base);
    let base=spaced.as_ref().map_or(q.base.as_str(),|(joined,_)|joined.as_str());
    let Some(tail)=base.split_whitespace().next_back()else{return false};
    let pair=number(tail).or_else(||
        attached_number().captures(tail).and_then(|c|number(c.get(3)?.as_str())))
        .or_else(||["지하","공중","수상","산"].into_iter().find_map(|m|tail.strip_prefix(m).and_then(number)));
    pair.is_some()&&pair==q.number_parts
}
fn detail_lot_matches(q:&Query,lot:&str)->bool{
    if lot.is_empty()||q.number.as_deref()!=Some(lot_number(lot))||
        lot_mountain(lot)!=(q.level.as_deref()==Some("산")){return false}
    let Some(last)=lot_regions(lot).next_back()else{return false};
    let name=key(last);
    if name.is_empty(){return false}
    let region=|t:&str|region_match_fields(lot_regions(lot),t);
    let name_matches=|t:&str|t==name.as_str()||t.strip_suffix(name.as_str())
        .is_some_and(|prefix|!prefix.is_empty()&&region(prefix));
    q.terms.iter().any(|t|lot_word(t)&&province(t).is_none()&&name_matches(t))&&
        q.terms.iter().all(|t|if q.joined_regions.contains(t){
            lot_regions(lot).any(|f|aliases(f).contains(&t.as_str()))
        }else{region(t)||name_matches(t)})
}
fn detail_base_matches(c:&Candidate,q:&Query)->bool{
    if !q.explicit_address_context()||q.number_parts.is_none()||!written_base_number(q){return false}
    if q.terms.iter().any(|t|road_word(t)){
        let (road_ok,_)=number_matches(c,q);
        let name=key(c.road_name());
        if !road_ok||name.is_empty()||q.level.is_none()&&c.id.2!=0||
            q.confirmed_road.as_deref().is_some_and(|n|n!=name.as_str()){return false}
        q.terms.iter().all(|t|if q.joined_regions.contains(t){
            single_region_match(c,t,true)
        }else if road_word(t){
            name_match(c,t,true,&name)
        }else{
            region_match(c,t,true)
        })
    }else{
        // Each lot spelling supplies its own number, mountain flag and regions.
        [&c.jibun,&c.related].into_iter().any(|lot|detail_lot_matches(q,lot))
    }
}
fn resolve_detail(tx:&Transaction<'_>,raw:&str,q:&Query,rows:&[(u8,Candidate)],refine:bool)
    ->Result<(String,bool),String>{
    if q.detail.is_empty(){return Ok((String::new(),false))}
    let [(score,c)]=rows else{return Ok((String::new(),true))};
    if refine||*score>2||!detail_base_matches(c,q){return Ok((String::new(),true))}
    if building_conflict(tx,raw.trim())?{return Ok((String::new(),true))}
    Ok((q.detail.clone(),false))
}

/// One bounded, sorted result owned by the current chooser. Moving the
/// existing vector avoids serializing every candidate or rerunning the query.
pub(crate) struct SearchResult{
    pub(crate) rows:Vec<(u8,Candidate)>,
    pub(crate) data_date:String,
    pub(crate) archive_chain:String,
    pub(crate) detail_address:String,
    pub(crate) detail_pending:bool,
    pub(crate) refine:bool,
}

fn search_snapshot(tx:&Transaction<'_>)->Result<(String,String),String>{
    if !ready(tx)?{return Err("주소 검색 인덱스를 준비하고 있습니다.".into())}
    let date=meta(tx,"date")?.filter(|s|!s.is_empty()).ok_or("주소 자료 기준일 누락")?;
    let chain=meta(tx,"archiveChain")?.filter(|s|!s.is_empty()).ok_or("주소 자료 식별 정보 누락")?;
    Ok((date,chain))
}

// A leading five-digit marker is separate from the building or lot number.
fn split_search_postcode(raw:&str)->(Option<&str>,&str){
    let input=raw.trim_start();
    let marker=match input.as_bytes().first(){
        Some(b'(')=>input[1..].split_once(')'),
        Some(b'[')=>input[1..].split_once(']'),
        _=>input.split_once(char::is_whitespace),
    };
    if let Some((code,rest))=marker{
        let rest=rest.trim_start();
        if code.len()==5&&digits(code)&&rest.chars().next().is_some_and(char::is_alphabetic){
            return (Some(code),rest);
        }
    }
    (None,raw)
}

/// Called by the shared chooser's existing read-job mechanism, not paint.
pub(crate) fn search(raw:&str)->Result<SearchResult,String>{
    let mut conn=open_read()?;
    let tx=conn.transaction().map_err(db_error)?;
    search_in_snapshot(&tx,raw)
}
pub(super) fn search_in_snapshot(tx:&Transaction<'_>,raw:&str)->Result<SearchResult,String>{
    if raw.chars().count()>160||raw.chars().any(char::is_control){
        return Err("검색어를 확인하세요.".into());
    }
    let (postcode,input)=split_search_postcode(raw);
    let (original,joins,literal)=Query::parse(input)?;
    let (data_date,archive_chain)=search_snapshot(tx)?;
    let resolved=match joins{Some(joins)=>joins.resolve(tx,&original)?,None=>None};
    let parsed=match resolved{Some(q)=>Ok(q),None=>original};
    let (q,failed_literal)=match parsed{
        Ok(mut q)=>{q.postcode_hint=postcode.map(str::to_owned);(Some(q),None)},
        Err(ParseFailure::MultipleNumbers) if literal.is_some()=>(None,literal),
        Err(e)=>return Err(e.message()),
    };
    let literal=if let Some(q)=q.as_ref(){
        let permitted=!q.postal&&q.level.is_none()&&q.confirmed_road.is_none()&&
            q.joined_regions.is_empty()&&
            !(q.number_parts.is_some()&&q.terms.iter().any(|t|road_word(t)||lot_word(t)||region_word(t)));
        (permitted&&building_literal(&q.base,&q.detail)).then_some(q.base.as_str())
    }else{failed_literal.as_deref()};
    let (mut rows,refine)=collect(tx,q.as_ref(),literal,postcode)?;
    if q.is_none()&&rows.is_empty()&&!refine{return Err(ParseFailure::MultipleNumbers.message())}
    // Keep the existing scope limitation: a short fragment with no hit
    // is not proof that no address exists.
    let refine=refine||q.as_ref().is_some_and(|q|!q.postal&&rows.is_empty()&&q.terms.iter().any(|t|t.chars().count()<2));
    // The chooser previously discarded rows without an official road.
    rows.retain(|(_,c)|!c.road.is_empty());
    let (detail_address,detail_pending)=match q.as_ref(){
        Some(q)=>resolve_detail(tx,input,q,&rows,refine)?,
        None=>(String::new(),false),
    };
    Ok(SearchResult{rows,data_date,archive_chain,detail_address,detail_pending,refine})
}

/// Re-read the selected official identity in one current snapshot. The
/// search result is a choice, not evidence for an automatic analysis.
pub(crate) fn verify_selection(candidate:&Value,date:&str,chain:&str,form:&str,detail:&str)->Result<Value,String>{
    let k=&candidate["key"];
    let id=k["id"].as_str().filter(|s|!s.is_empty()).ok_or("주소 식별 정보 누락")?;
    let road=k["roadCode"].as_str().ok_or("도로 식별 정보 누락")?;
    let level=k["level"].as_i64().ok_or("주소 구분 누락")?;
    let main=k["main"].as_i64().ok_or("주소 본번 누락")?;
    let sub=k["sub"].as_i64().ok_or("주소 부번 누락")?;
    let mut conn=open_read()?;
    let tx=conn.transaction().map_err(db_error)?;
    if meta(&tx,"date")?.as_deref()!=Some(date)||meta(&tx,"archiveChain")?.as_deref()!=Some(chain){
        return Err("주소 자료가 변경되었습니다. 다시 검색하세요.".into())
    }
    let c=tx.query_row(&format!("SELECT {COLS},'' FROM addresses a WHERE a.id=?1 AND a.road_code=?2 AND a.level=?3 AND a.main=?4 AND a.sub=?5 AND a.active=1"),
        rusqlite::params![id,road,level,main,sub],Candidate::from_row).map_err(db_error)?;
    let base=match form{
        "ROAD"=>c.road.clone(),
        "LOT"=>c.jibun.clone(),
        "RELATED"=>{
            let lot=candidate["matchedJibun"].as_str().filter(|s|!s.is_empty()).ok_or("관련 지번 누락")?;
            if !related_matches(&tx,&c,lot)?{return Err("관련 지번이 변경되었습니다. 다시 검색하세요.".into())}
            lot.to_owned()
        }
        _=>return Err("주소 표기를 확인하세요.".into()),
    };
    selection_result(&c,&base,detail,date)
}

fn related_matches(tx:&Transaction<'_>,c:&Candidate,lot:&str)->Result<bool,String>{
    tx.query_row("SELECT EXISTS(SELECT 1 FROM related_lots WHERE id=?1 AND road_code=?2 AND level=?3 AND road_main=?4 AND road_sub=?5 AND jibun=?6 AND active=1)",
        rusqlite::params![c.id.0,c.id.1,c.id.2,c.id.3,c.id.4,lot],|r|r.get(0)).map_err(db_error)
}

pub(crate) fn combined_address(base:&str,detail:&str)->String{
    if detail.trim().is_empty(){base.to_owned()}else{format!("{base} {}",detail.trim())}
}

fn selection_result(c:&Candidate,base:&str,detail:&str,date:&str)->Result<Value,String>{
    if base.is_empty(){return Err("선택한 기본주소가 없습니다.".into())}
    let combined=combined_address(base,detail);
    let code=if c.postcode.len()==5&&digits(&c.postcode){c.postcode.clone()}else{String::new()};
    let official=if code.is_empty(){Value::Null}else{json!({
        "roadAddressManagementNo":c.id.0,"roadAddress":c.road,"jibunAddress":c.jibun,
        "postcode":code,"administrativeCode":c.legal_code,"roadCode":c.id.1,
        "buildingName":c.building,"province":c.province,"district":c.district,
        "town":c.town,"village":c.village,"matchedAddress":base,
        "detailAddress":detail.trim(),"verifiedAddress":combined,
        "verifiedAt":chrono::Utc::now().to_rfc3339(),"dataDate":date
    })};
    Ok(json!({"baseAddress":base,"detailAddress":detail.trim(),"normalizedAddress":combined,
        "postcode":code,"officialAddress":official}))
}

/// Deferred master save: re-read the chosen official identity, not a search
/// over the employee's address string. Existing evidence stores the road
/// identity and exact official road spelling, not all five PK components.
pub(crate) fn recheck_selected_address(info:&Value,address:&str,postcode:&str)->Result<Value,String>{
    let id=info["roadAddressManagementNo"].as_str().filter(|s|!s.is_empty()).ok_or("주소 식별 정보 누락")?;
    let road=info["roadCode"].as_str().filter(|s|!s.is_empty()).ok_or("도로 식별 정보 누락")?;
    let official_road=info["roadAddress"].as_str().filter(|s|!s.is_empty()).ok_or("공식 도로명주소 누락")?;
    let base=info["matchedAddress"].as_str().filter(|s|!s.is_empty()).ok_or("선택한 기본주소 누락")?;
    let detail=info["detailAddress"].as_str().unwrap_or("");
    let mut conn=open_read()?;
    let tx=conn.transaction().map_err(db_error)?;
    let date=meta(&tx,"date")?.ok_or("주소 자료 기준일 누락")?;
    let mut stmt=tx.prepare(&format!("SELECT {COLS},'' FROM addresses a WHERE a.id=?1 AND a.road_code=?2 AND a.road=?3 AND a.active=1 LIMIT 2")).map_err(db_error)?;
    let mut rows=stmt.query(rusqlite::params![id,road,official_road]).map_err(db_error)?;
    let c=Candidate::from_row(rows.next().map_err(db_error)?.ok_or("선택한 공식 주소가 변경되었습니다. 다시 검색하세요.")?).map_err(db_error)?;
    if rows.next().map_err(db_error)?.is_some(){return Err("선택한 공식 주소를 하나로 확인할 수 없습니다. 다시 검색하세요.".into())}
    if base!=c.road&&base!=c.jibun&&!related_matches(&tx,&c,base)?{
        return Err("선택한 기본주소가 변경되었습니다. 다시 검색하세요.".into())
    }
    let result=selection_result(&c,base,detail,&date)?;
    if result["normalizedAddress"].as_str()!=Some(address)||result["postcode"].as_str()!=Some(postcode)
        ||result["officialAddress"].is_null(){
        return Err("선택한 주소 또는 우편번호가 변경되었습니다. 다시 검색하세요.".into())
    }
    Ok(result["officialAddress"].clone())
}
