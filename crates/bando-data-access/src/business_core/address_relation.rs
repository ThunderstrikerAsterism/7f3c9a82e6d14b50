//! Shared textual address grammar and relationship; not address directory validation.
use regex::Regex;
use serde_json::{json,Value};
pub(crate) fn normalize(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn extends(short: &str, long: &str) -> bool {
    let short = normalize(short);
    let long = normalize(long);
    !short.is_empty() && long.strip_prefix(short.as_str()).is_some_and(|tail|
        tail.is_empty() || tail.starts_with(' ') || tail.starts_with('('))
}

// One lexical number boundary for format and parts. This is not directory
// validation or a decision that the surrounding record is an address.
pub(crate) fn address_number(value:&str)->Option<(&'static str,regex::Captures<'_>)>{
    static ROAD:std::sync::OnceLock<Regex>=std::sync::OnceLock::new();
    static LOT:std::sync::OnceLock<Regex>=std::sync::OnceLock::new();
    let bounded=|m:regex::Match<'_>|value[m.end()..].chars().next()
        .is_none_or(|c|c.is_whitespace()||matches!(c,'('|')'|'['|']'|','|';'|'；'|'|'|'#'|'@'));
    let road=ROAD.get_or_init(||Regex::new(r"(?:^|[\s,:：])([가-힣A-Za-z0-9\x{00B7}.\-]+(?:대로|로|길)(?:[ \t]+[0-9]+(?:번길|길))?)\s*(?:(?:지하|공중|수상)\s*)?([0-9]+(?:-[0-9]+)?)")
        .expect("road number"));
    let road_match=road.captures_iter(value).find(|c|bounded(c.get(2).expect("number")));
    // An earlier numbered lot is a distinct base, not a prefix of a
    // later road. Inspect only the prefix before a recognized road.
    let lot_end=road_match.as_ref().and_then(|c|c.get(1)).map_or(value.len(),|m|m.start());
    let lot=LOT.get_or_init(||Regex::new(r"(?:^|\s)([가-힣][가-힣0-9]*(?:읍|면|동|리))\s+(?:산\s*)?([0-9]+(?:-[0-9]+)?)")
        .expect("lot number"));
    if let Some(c)=lot.captures_iter(&value[..lot_end]).find(|c|bounded(c.get(2).expect("number"))){
        return Some(("LOT",c));
    }
    road_match.map(|c|("ROAD",c))
}
pub(crate) fn address_format(value:&str)->&'static str{
    address_number(value).map_or("UNKNOWN",|(kind,_)|kind)
}
pub(crate) fn address_completeness(value:&str,format:&str)->&'static str{
    if format!="UNKNOWN"&&!value.contains('#')&&!value.contains('@'){"COMPLETE"}else{"INCOMPLETE"}
}
pub(crate) fn address_info(value: &str) -> (String, String, Value) {
    static PROVINCE:std::sync::OnceLock<Regex>=std::sync::OnceLock::new();
    static ADMIN:std::sync::OnceLock<[Regex;3]>=std::sync::OnceLock::new();
    let number=address_number(value);
    let kind=number.as_ref().map_or("UNKNOWN",|(kind,_)|*kind);
    let status=address_completeness(value,kind);
    // Administrative parts belong to the base, not an apartment, office
    // or numeric unit in the suffix.
    let base_end=number.as_ref().and_then(|(_,c)|c.get(2)).map_or(value.len(),|m|m.end());
    let base=&value[..base_end];
    let province=PROVINCE.get_or_init(||Regex::new(r"^(?:서울특별시|서울|부산광역시|부산|대구광역시|대구|인천광역시|인천|광주광역시|광주|대전광역시|대전|울산광역시|울산|세종특별자치시|세종|경기도|경기|강원특별자치도|강원도|강원|충청북도|충청남도|전북특별자치도|전라북도|전라남도|경상북도|경상남도|제주특별자치도|제주도|제주|충북|충남|전북|전남|경북|경남)")
        .expect("province")).find(base)
        .filter(|m|base[m.end()..].chars().next().is_none_or(char::is_whitespace));
    let mut parts=json!({});
    let rest=if let Some(p)=province{
        parts["province"]=json!(p.as_str());
        base[p.end()..].trim()
    }else{base};
    let patterns=ADMIN.get_or_init(||[
        Regex::new(r"(?:^|\s)([가-힣]+(?:시|군))(?:\s|$)").expect("city"),
        Regex::new(r"(?:^|\s)([가-힣]+구)(?:\s|$)").expect("district"),
        Regex::new(r"(?:^|\s)([가-힣0-9]+(?:읍|면|동|리))(?:\s|$)").expect("town"),
    ]);
    for (field,pattern) in ["city","district","town"].into_iter().zip(patterns){
        if let Some(m)=pattern.captures(rest).and_then(|c|c.get(1)){parts[field]=json!(m.as_str());}
    }
    if let Some((kind,c))=number{
        parts[if kind=="ROAD"{"road"}else{"town"}]=json!(&c[1]);
        parts["building"]=json!(&c[2]);
        let detail=value[base_end..].trim();
        if !detail.is_empty(){parts["detail"]=json!(detail);}
    }
    (kind.into(),status.into(),parts)
}

// Recognize independently bounded unit/section text, not arbitrary
// words or numbers. A catalogue collision remains a competing role.
pub(crate) fn detail_unit_text(text:&str)->bool{
    static UNIT:std::sync::OnceLock<Regex>=std::sync::OnceLock::new();
    UNIT.get_or_init(||Regex::new(r"^(?:(?:본관|별관|신관|구관|[가-힣A-Za-z0-9\x{00B7}.\-]+(?:빌딩|아파트|타워|센터|건물))[ \t]+)?(?:(?:[0-9]+(?:-[0-9]+)?[ \t]*동|[A-Za-z가-힣][ \t]*동|(?:지하[ \t]*|[Bb])?[0-9]+[ \t]*층|[0-9]+(?:-[0-9]+)?[ \t]*호)[ \t]*)+(?:[가-힣A-Za-z0-9\x{00B7}.\-]+(?:실|팀|부서))?$|^(?:본관|별관|신관|구관)$")
        .expect("bounded address detail units")).is_match(text.trim())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn road_number_accepts_a_space_before_a_numbered_side_street(){
        for road in ["소래로 41번길","소래로41번길","소래로 41길"]{
            let (kind,status,parts)=address_info(&format!("경기 김포시 대곶면 {road} 66-73"));
            assert_eq!(kind,"ROAD");
            assert_eq!(status,"COMPLETE");
            assert_eq!(parts["road"],road);
            assert_eq!(parts["building"],"66-73");
            assert!(parts.get("detail").is_none());
        }
        for incomplete in ["경기 김포시 대곶면 소래로 41번길","경기 김포시 대곶면 소래로 41길"]{
            assert_eq!(address_format(incomplete),"UNKNOWN");
        }
    }
    #[test]
    fn address_extension_respects_word_boundaries_and_spacing() {
        assert!(extends("서울시 가상로  20", "서울시 가상로 20 301호"));
        assert!(extends("서울시 가상로 20", "서울시 가상로 20(가상동)"));
        assert!(!extends("서울시 가상로 20", "서울시 가상로 201"));
        assert!(!extends("서울시 가상로 20", "서울시 다른로 20"));
    }
}
