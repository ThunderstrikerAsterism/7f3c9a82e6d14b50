//! Pure sales-channel platform identity shared by settings and reception.
use serde_json::Value;

pub fn sales_channel_platform_key(row:&Value)->String{
    let value=row["platform"].as_str().unwrap_or("").trim().to_lowercase();
    match value.as_str(){
        "b2b 접수"|"b2b"=>"b2b".into(),
        "발주서 접수"|"order_document"=>"order_document".into(),
        "카페24"|"cafe24"=>"cafe24".into(),
        "오프라인"|"offline"=>"offline".into(),
        "카카오톡"|"kakao"=>"kakao".into(),
        "네이버"|"네이버 스마트스토어"|"naver"|"smartstore"=>"smartstore".into(),
        "쿠팡"|"coupang"=>"coupang".into(),
        _=>value,
    }
}


/// Current platform choices; historical b2b/kakao identities remain readable.
pub const CURRENT_PLATFORMS:[(&str,&str);6]=[
    ("order_document","발주서 접수"),("offline","오프라인"),("cafe24","카페24"),
    ("smartstore","네이버 스마트스토어"),("coupang","쿠팡"),("other","기타")
];
pub fn platform_allowed_for_transaction(key:&str,transaction:&str)->bool{
    matches!(transaction,"B2B"|"B2C")&&!key.is_empty()&&
        !matches!(key,"b2b"|"kakao")&&
        !(transaction=="B2B"&&matches!(key,"smartstore"|"coupang"))
}

#[cfg(test)]
#[test]
fn current_platform_choices_do_not_reclassify_legacy_sources(){
    use serde_json::json;
    for transaction in ["B2B","B2C"]{
        for (key,label) in CURRENT_PLATFORMS{
            if key!="other"{assert_eq!(sales_channel_platform_key(&json!({"platform":label})),key);}
            assert_eq!(platform_allowed_for_transaction(key,transaction),
                transaction=="B2C"||!matches!(key,"smartstore"|"coupang"));
        }
        assert!(!platform_allowed_for_transaction("b2b",transaction));
        assert!(!platform_allowed_for_transaction("kakao",transaction));
    }
    assert_eq!(sales_channel_platform_key(&json!({"platform":"B2B 접수"})),"b2b");
    assert_eq!(sales_channel_platform_key(&json!({"platform":"카카오톡"})),"kakao");
    assert!(!platform_allowed_for_transaction("order_document",""));
}
