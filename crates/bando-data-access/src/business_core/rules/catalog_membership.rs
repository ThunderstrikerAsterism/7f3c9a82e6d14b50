//! Pure current-catalog membership and product notice validation.
//! Shared by catalog views, shipping, output and transactional storage.
use serde_json::Value;

/// Fixed historical catalog identities, not defaults for new businesses.
pub const LEGACY_GROUPS:[(&str,&str);2]=[("BANDOSTAND","반도스탠드"),("BANDOMALL","반도몰")];

/// Logical retirement is independent of synthetic catalog and sale state.
pub fn archived_product(p:&Value)->bool{
    !p["deletedAt"].as_str().unwrap_or("").is_empty() ||
    !p["supersededBy"].as_str().unwrap_or("").is_empty()
}

/// Raw record eligibility includes explicitly requested synthetic fixtures.
pub fn active_catalog_record(p:&Value)->bool{
    !archived_product(p) && p.get("active")!=Some(&Value::Bool(false))
}

/// Catalog membership is independent of sale eligibility. Archived and
/// superseded products remain in storage for historical references, but are
/// not registered products for management lists or summary counts.
pub fn registered_product(p:&Value)->bool{
    !archived_product(p) &&
    p["catalog"].as_str().unwrap_or("")!="DEMO" &&
    !p["variants"].as_array().into_iter().flatten().any(|v|v["source"].as_str()==Some("DEMO"))
}

/// Explicit selection permits registered active products with a sale review.
pub fn selectable_product(p:&Value)->bool{
    registered_product(p) && active_catalog_record(p)
}

/// Recommendation eligibility is narrower than catalog membership or explicit
/// product identification. Legacy empty/SELLING/판매 표시 values are shown
/// as 판매중 by the existing sale-status contract.
pub fn recommendable_product(p:&Value)->bool{
    selectable_product(p) &&
    matches!(p["saleStatus"].as_str().unwrap_or(""),""|"판매중"|"SELLING"|"판매 표시")
}

pub fn validate_provisional_product_notices(state: &Value) -> Result<(), String> {
    let Some(config) = state["settings"].get("provisionalProductNotices") else {
        return Ok(());
    };
    let entries = config.as_object().ok_or("잠정 상품 안내문 설정 형식 오류")?;
    if entries.len() > 5000 {
        return Err("잠정 상품 안내문 등록 한도를 초과했습니다.".into());
    }
    let products = state["products"].as_array().ok_or("상품 목록이 누락됐습니다.")?;
    for (product_id, notice) in entries {
        if !products.iter().any(|p| p["id"].as_str() == Some(product_id.as_str())) {
            return Err("등록된 상품에만 잠정 상품 안내문을 연결할 수 있습니다.".into());
        }
        let message = notice.as_str().ok_or("잠정 상품 안내문은 문자여야 합니다.")?;
        if message.trim().is_empty() || message.chars().count() > 2000 {
            return Err("잠정 상품 안내문은 1자 이상 2000자 이하로 입력하세요.".into());
        }
    }
    Ok(())
}

/// Preserve existing notice shape/identity checks for the whole snapshot.
/// Only new or edited notice links require current catalog membership;
/// retained legacy links must not block an unrelated order or settings save.
pub fn validate_provisional_notice_transition(before:&Value,next:&Value)->Result<(),String>{
    validate_provisional_product_notices(next)?;
    let Some(notices)=next["settings"]["provisionalProductNotices"].as_object() else{return Ok(());};
    let prior=&before["settings"]["provisionalProductNotices"];
    for (id,notice) in notices{
        if prior.get(id)==Some(notice){continue;}
        if !next["products"].as_array().into_iter().flatten().any(|p|
            p["id"].as_str()==Some(id.as_str())&&registered_product(p)){
            return Err("등록된 상품에만 잠정 상품 안내문을 연결할 수 있습니다.".into());
        }
    }
    Ok(())
}


#[cfg(test)]
#[test]
fn catalog_status_roles_are_independent(){
    use serde_json::json;
    for (p,archived,registered,selectable,recommendable) in [
        (json!({"saleStatus":"판매중"}),false,true,true,true),
        (json!({"saleStatus":"품절"}),false,true,true,false),
        (json!({"saleStatus":"판매중지"}),false,true,true,false),
        (json!({"active":false}),false,true,false,false),
        (json!({"deletedAt":"old"}),true,false,false,false),
        (json!({"supersededBy":"new"}),true,false,false,false),
        (json!({"catalog":"DEMO"}),false,false,false,false),
        (json!({"variants":[{"source":"DEMO"}]}),false,false,false,false),
        (json!({"deletedAt":"","supersededBy":null}),false,true,true,true)
    ]{
        assert_eq!(archived_product(&p),archived);
        assert_eq!(registered_product(&p),registered);
        assert_eq!(selectable_product(&p),selectable);
        assert_eq!(recommendable_product(&p),recommendable);
    }
}
