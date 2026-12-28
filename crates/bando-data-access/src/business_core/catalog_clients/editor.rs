//! Original TS ProductManager.save candidate assembly before upsert_product.
use serde_json::{json,Value};
use super::{field,items,normalized_color,product_key,upsert,validate_product};
fn prepare(state:&Value,product:&Value,updated_at:&str)->Result<Value,String>{
    let mut p=product.clone();
    if let Some(name)=p.get("name").and_then(Value::as_str){
        p["name"]=json!(name.trim());
    }
    if field(&p,"code").is_empty(){
        p["code"]=json!(field(&p,"id"));
    }
    if items(&p,"variants").len()!=1{
        return Err("상품은 한 가지 판매 구성으로만 등록할 수 있습니다. 기존 복수 구성은 각각 별도 상품으로 전환하세요.".into());
    }
    p["saleUnit"]=json!(true);
    if p.get("familyKey").is_none_or(Value::is_null){
        p["familyKey"]=json!(field(&p,"id"));
    }
    let prior=items(state,"products").iter().find(|r|field(r,"id")==field(&p,"id"));
    if let Some(old)=prior{
        if old.get("catalog")!=p.get("catalog"){return Err("기존 상품군은 변경할 수 없습니다.".into());}
        if let Some(key)=old.get("modelKey"){p["modelKey"]=key.clone();}
        else{p["modelKey"]=json!(product_key(&p));}
    }else{
        let group=bando_data_access::resolve_catalog_group(state,field(&p,"catalog"))?;
        p["catalog"]=json!(group);
        p["modelKey"]=json!(product_key(&p));
    }
    if prior.is_none_or(|old|old.get("categories")!=p.get("categories")){
        for id in items(&p,"categories").iter().filter_map(Value::as_str){
            if prior.is_some_and(|old|items(old,"categories").iter().any(|v|v.as_str()==Some(id))){continue;}
            if bando_data_access::catalog_group_for_category(state,id).is_some_and(|key|key!=bando_data_access::product_catalog_key(&p)){
                return Err("상품군과 선택한 카테고리가 일치하지 않습니다.".into());
            }
        }
    }
    if let Some(variants)=p.get_mut("variants").and_then(Value::as_array_mut){
        for variant in variants {
            variant["color"]=json!(normalized_color(field(variant,"color")));
        }
    }
    p["defaultColor"]=json!(normalized_color(field(&p,"defaultColor")));
    if updated_at.is_empty(){return Err("상품 수정 시각이 없습니다.".into())}
    p["updatedAt"]=json!(updated_at);
    Ok(p)
}
pub(super) fn execute(payload:&Value)->Result<Value,String>{
    let state=payload.get("state").ok_or("현재 상태가 없습니다.")?;
    let product=payload.get("product").ok_or("상품 정보가 없습니다.")?;
    let prepared=prepare(state,product,field(payload,"updatedAt"))?;
    validate_product(state,&prepared)?;
    upsert(state,&prepared,"products")
}
#[cfg(test)]
mod tests{
    use super::prepare;
    use serde_json::json;
    #[test]
    fn normalize_price_history_product_and_source_with_no_auto_family_merge(){
        let mut state=json!({"categories":[{"id":"leaf","name":"상품","parentId":"catalog-root:BANDOMALL"}]});
        let p=json!({"id":"p","name":" 상품 ","code":"","catalog":"BANDOSTAND",
            "familyKey":null,"categories":["leaf"],"defaultColor":"블랙",
            "variants":[{"id":"v1","color":"검정"}]});
        state["products"]=json!([p.clone()]);
        state["products"][0]["modelKey"]=json!("BANDOSTAND|P|sale:v1");
        let out=prepare(&state,&p,"2026-11-13T00:00:00Z").unwrap();
        assert_eq!(out["modelKey"],"BANDOSTAND|P|sale:v1");
        assert_eq!(out["catalog"],"BANDOSTAND");
        assert_eq!(out["variants"][0]["color"],"Black");
        assert_eq!(out["familyKey"],"p");
    }
}
