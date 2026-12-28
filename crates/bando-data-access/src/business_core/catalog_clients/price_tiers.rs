//! Stable catalog price slots. Only display names and optional registration change.
use serde_json::{json,Value};
pub const IDS:[&str;5]=["wholesale","retail","semi","price4","price5"];
pub const DEFAULT_NAMES:[&str;5]=["도매","소매","가격3","가격4","가격5"];

fn row<'a>(settings:&'a Value,id:&str)->Option<&'a Value>{
    settings["priceTiers"].as_array()?.iter().find(|r|r["id"].as_str()==Some(id))
}
pub fn active(settings:&Value,id:&str)->bool{
    IDS.iter().position(|k|*k==id).is_some_and(|i|i<3||
        row(settings,id).is_some_and(|r|r["active"]==true))
}
pub fn name<'a>(settings:&'a Value,id:&str)->&'a str{
    if id=="special"{return "특수";}
    let Some(i)=IDS.iter().position(|k|*k==id)else{return "미지정";};
    row(settings,id).and_then(|r|r["name"].as_str()).unwrap_or(DEFAULT_NAMES[i])
}
pub fn registered(settings:&Value)->Vec<(&'static str,&str)>{
    IDS.into_iter().filter(|id|active(settings,id)).map(|id|(id,name(settings,id))).collect()
}
pub fn slots(settings:&Value)->Value{
    json!(IDS.into_iter().map(|id|json!({"id":id,"name":name(settings,id),"active":active(settings,id)})).collect::<Vec<_>>())
}
pub fn validate_transition(before:&Value,next:&Value)->Result<(),String>{
    if before["settings"]["priceTiers"]==next["settings"]["priceTiers"]{return Ok(());}
    let settings=&next["settings"];
    let rows=settings["priceTiers"].as_array().ok_or("가격 단계 설정 형식 오류")?;
    if rows.len()!=IDS.len(){return Err("가격 단계 설정 형식 오류".into());}
    let mut names=std::collections::HashSet::new();
    for (i,r) in rows.iter().enumerate(){
        if r["id"].as_str()!=Some(IDS[i])||!r["active"].is_boolean()||(i<3&&r["active"]!=true){
            return Err("가격 단계 식별자 또는 등록 상태 오류".into());
        }
        let label=r["name"].as_str().ok_or("가격 단계 명칭 오류")?;
        if label.trim()!=label||label.is_empty()||label.chars().count()>10||label=="특수"||label.eq_ignore_ascii_case("special"){
            return Err("가격 단계 명칭은 특수를 제외한 1~10자로 입력하세요.".into());
        }
        if r["active"]==true&&!names.insert(label.to_lowercase()){
            return Err("가격 단계 명칭이 중복되었습니다.".into());
        }
        if i>=3&&r["active"]==false{
            if label!=name(&before["settings"],IDS[i]){
                return Err("제거된 가격 단계 명칭은 유지해야 합니다.".into());
            }
            if next["clients"].as_array().into_iter().flatten().any(|c|
                (c["deletedAt"].is_null()||c["deletedAt"]==""||c["deletedAt"]==false)&&c["tier"].as_str()==Some(IDS[i])){
                return Err(format!("{} 가격 단계를 사용하는 거래처가 있습니다.",label));
            }
        }
    }
    Ok(())
}
/// Optional slots never erase a stored price on omission or while removed.
pub fn validate_extra_prices(before:&Value,next:&Value)->Result<(),String>{
    let prior:std::collections::HashMap<&str,&Value>=before["products"].as_array().into_iter().flatten()
        .filter_map(|p|p["id"].as_str().map(|id|(id,p))).collect();
    for p in next["products"].as_array().into_iter().flatten(){
        let old=p["id"].as_str().and_then(|id|prior.get(id)).copied();
        if old==Some(p){continue;}
        for v in p["variants"].as_array().into_iter().flatten(){
            let original=old.and_then(|p|p["variants"].as_array()?.iter().find(|r|r["id"]==v["id"]));
            for id in &IDS[3..]{
                let value=&v[*id];
                let previous=original.map(|r|&r[*id]).unwrap_or(&Value::Null);
                if previous==value{continue;}
                if original.is_some_and(|r|r.get(*id).is_some())&&v.get(*id).is_none(){
                    return Err("기존 추가 가격을 누락할 수 없습니다.".into());
                }
                if !active(&next["settings"],id)||!(value.is_null()||value.as_u64().is_some_and(|n|n<=9_007_199_254_740_991)){
                    return Err("등록된 가격 단계와 가격 금액을 확인하세요.".into());
                }
            }
        }
    }
    Ok(())
}
