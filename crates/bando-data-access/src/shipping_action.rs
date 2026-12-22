//! Identical freight command normalization for Tauri and egui.
//! Shipping policy is still executed by the original business_core/rules module.

use serde_json::{json,Map,Value};
use std::time::{SystemTime,UNIX_EPOCH};
fn err<E:std::fmt::Display>(e:E)->String{e.to_string()}

fn required<'a>(value: &'a Value, key: &str) -> Result<&'a str, String> {
    value.get(key).and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| format!("{key} 입력값이 없습니다."))
}
fn unique(tag: &str, index: usize) -> Result<String, String> {
    let nanos=SystemTime::now().duration_since(UNIX_EPOCH)
        .map_err(err)?.as_nanos();
    Ok(format!("egui-freight-{tag}-{}-{nanos}-{index}",std::process::id()))
}
/// Explicit safety ceiling for editable freight worksheets; shared by UI and command validation.
pub const MAX_BUNDLE_QUANTITY:i64=1000;

pub(crate) fn validate_rate_input(rule:&Value)->Result<(),String>{
    if !rule["maxBundle"].is_null() &&
        !rule["maxBundle"].as_i64().is_some_and(|v|(1..=MAX_BUNDLE_QUANTITY).contains(&v)){
        return Err(format!("최대 묶음 수량은 1~{MAX_BUNDLE_QUANTITY}개까지 입력할 수 있습니다."));
    }
    let fees=rule["fees"].as_object().ok_or("수량별 운임표 형식 오류")?;
    for (quantity,amount) in fees {
        if quantity.parse::<i64>().ok().is_none_or(|n|!(1..=MAX_BUNDLE_QUANTITY).contains(&n)){
            return Err("운임 구간 수량이 올바르지 않습니다.".into());
        }
        if !amount.is_null() &&
            !amount.as_i64().is_some_and(|n|(0..=9_007_199_254_740_991).contains(&n)){
            return Err("올바른 운임을 입력하세요.".into());
        }
    }
    Ok(())
}
pub fn action_payload(action: &str, data: &Value, before: &Value) -> Result<Value, String> {
    let shipping=before.get("shipping").filter(|v|v.is_object())
        .ok_or("운영 운임 기준이 없습니다.")?;
    let now=chrono::Utc::now().to_rfc3339();
    let mut payload=json!({"action":action,"state":before,"shipping":shipping,"now":now});
    match action {
        "create_group" => {
            payload["name"]=json!(required(data,"name")?);
            if let Some(scope)=data["dispatchLocationId"].as_str().filter(|id|!id.is_empty()){
                if !crate::registered_dispatch_location(before,scope)
                    || before["settings"]["dispatchLocations"].as_array().is_some_and(|rows|
                        rows.iter().any(|r|r["id"].as_str()==Some(scope)&&r["active"]==false)){
                    return Err("사용 중인 출고지를 선택하세요.".into());
                }
                payload["dispatchLocationId"]=json!(scope);
            }
            payload["groupId"]=json!(unique("group",0)?);
            payload["versionId"]=json!(unique("version",0)?);
        }
        "rename_group" => {
            payload["groupId"]=json!(required(data,"groupId")?);
            payload["name"]=json!(required(data,"name")?);
        }
        "delete_group" => {
            payload["groupId"]=json!(required(data,"groupId")?);
            payload["detach"]=json!(data["detach"].as_bool().unwrap_or(false));
        }
        "assign_products" => {
            let assignments=data.get("assignments").and_then(Value::as_object)
                .ok_or("배송 그룹 변경 목록이 없습니다.")?;
            if assignments.is_empty() || assignments.len()>5_000 {
                return Err("배송 그룹 변경 건수가 올바르지 않습니다.".into());
            }
            let existing=before["products"].as_array().ok_or("상품 목록이 없습니다.")?;
            let groups=shipping["groups"].as_array().ok_or("배송 그룹 목록이 없습니다.")?;
            let scope=data["dispatchLocationId"].as_str().unwrap_or("");
            if !scope.is_empty(){
                if !crate::active_dispatch_location(before,scope){return Err("사용 중인 출고지를 선택하세요.".into());}
                payload["dispatchLocationId"]=json!(scope);
            }
            let mut versions=Map::new();
            for (index,(product_id,target)) in assignments.iter().enumerate() {
                if !existing.iter().any(|product|product["id"].as_str()==Some(product_id.as_str())
                    && crate::registered_product(product)) {
                    return Err(format!("등록된 상품을 찾지 못했습니다: {product_id}"));
                }
                let group_id=target.as_str().ok_or("배송 그룹 지정값 형식 오류")?;
                if !group_id.is_empty(){
                    let group=groups.iter().find(|g|g["id"].as_str()==Some(group_id)&&g["deletedAt"].is_null())
                        .ok_or("현재 존재하는 배송 그룹만 지정할 수 있습니다.")?;
                    let product=existing.iter().find(|p|p["id"].as_str()==Some(product_id.as_str()))
                        .ok_or("등록된 상품을 확인하세요.")?;
                    let origin=if scope.is_empty(){
                        product["origin"].as_str().filter(|id|!id.is_empty()).unwrap_or("FACTORY")
                    }else{scope};
                    if crate::shipping_group_origin(group)!=origin{
                        return Err("상품과 배송 그룹의 출고지가 다릅니다.".into());
                    }
                }
                if group_id.is_empty(){
                    versions.insert(product_id.clone(),json!(unique("unassign",index)?));
                }
            }
            payload["assignments"]=Value::Object(assignments.clone());
            payload["versionIds"]=Value::Object(versions);
        }
        "create_amount_tariff" => {
            let name=required(data,"name")?.trim();
            let rule=data.get("rule").ok_or("금액별 운임 설정을 입력하세요.")?;
            crate::rules::amount_freight::AmountTariff::parse(rule)?;
            payload["name"]=json!(name);
            payload["tariffId"]=json!(unique("amount-tariff",0)?);
            payload["rule"]=rule.clone();
            payload["versionId"]=json!(unique("amount-rate",0)?);
        }
        "set_amount_tariff_active"|"delete_amount_tariff" => {
            payload["tariffId"]=json!(required(data,"tariffId")?);
            if action=="set_amount_tariff_active"{
                payload["active"]=json!(data["active"].as_bool().ok_or("금액별 운임 사용 상태 오류")?);
            }
        }
        "save_amount_tariff" => {
            if data.get("tariffId").is_some(){
                payload["tariffId"]=json!(required(data,"tariffId")?);
                if data.get("rule").is_none(){return Err("금액별 운임 설정을 입력하세요.".into());}
            }
            if let Some(rule)=data.get("rule"){
                crate::rules::amount_freight::AmountTariff::parse(rule)?;
                payload["rule"]=rule.clone();
            }
            payload["versionId"]=json!(unique("amount-rate",0)?);
        }
        "save_group_rule" => {
            payload["groupId"]=json!(required(data,"groupId")?);
            let rule=data.get("rule").filter(|v|v.is_object())
                .ok_or("운임표 수정 내용이 없습니다.")?;
            validate_rate_input(rule)?;
            payload["rule"]=rule.clone();
            payload["versionId"]=json!(unique("rate",0)?);
        }
        "save_product_rule" | "reset_product_freight_rule" => {
            let product_id=required(data,"productId")?;
            let products=before["products"].as_array().ok_or("상품 목록 오류")?;
            let product=products.iter().find(|p|
                p["id"].as_str()==Some(product_id) &&
                crate::selectable_product(p)
            ).ok_or("등록된 상품을 찾을 수 없습니다.")?;
            let group_id=crate::shipping_group_id_at(product,shipping,product["origin"].as_str().unwrap_or(""));
            if action=="save_product_rule" && shipping["groups"].as_array()
                .is_some_and(|groups|groups.iter().any(|g|
                    g["id"].as_str()==Some(group_id) && g["deletedAt"].is_null())){
                return Err("배송 그룹 소속 상품은 그룹 운임표에서 수정하세요.".into());
            }
            payload["productId"]=json!(product_id);
            payload["versionId"]=json!(unique("product-rate",0)?);
            if action=="save_product_rule"{
                let rule=data.get("rule").filter(|v|v.is_object())
                    .ok_or("기본 운임 입력이 없습니다.")?;
                validate_rate_input(rule)?;
                payload["rule"]=rule.clone();
            }
        }
        "copy_group_rule" => {
            let group_id=required(data,"groupId")?;
            let group=shipping["groups"].as_array().and_then(|groups|
                groups.iter().find(|g|g["id"].as_str()==Some(group_id)
                    && g["deletedAt"].is_null())
            ).ok_or("확인된 배송 그룹을 선택하세요.")?;
            let source=group["current"].as_object()
                .ok_or("복사할 그룹 운임 기준이 없습니다.")?;
            if !source.contains_key("fees"){
                return Err("복사할 그룹 운임 기준이 없습니다.".into());
            }
            let ids=data["productIds"].as_array()
                .filter(|ids|!ids.is_empty() && ids.len()<=5_000)
                .ok_or("기준을 복사할 상품을 선택하세요.")?;
            let products=before["products"].as_array().ok_or("상품 목록 오류")?;
            let mut version_ids=Map::new();
            for (index,id) in ids.iter().enumerate(){
                let pid=id.as_str().ok_or("상품 식별자 형식 오류")?;
                let product=products.iter().find(|p|p["id"].as_str()==Some(pid)&&crate::selectable_product(p))
                    .ok_or("등록된 상품을 찾을 수 없습니다.")?;
                if !crate::dispatch_tariff_matches(group,product["origin"].as_str().unwrap_or("")){
                    return Err("다른 출고지의 운임을 복사할 수 없습니다.".into());
                }
                if version_ids.insert(pid.to_owned(),json!(unique("copy",index)?))
                    .is_some(){
                    return Err("상품 선택이 중복되었습니다.".into());
                }
            }
            payload["groupId"]=json!(group_id);
            payload["productIds"]=Value::Array(ids.clone());
            payload["versionIds"]=Value::Object(version_ids);
        }
        "create_dispatch_basis" | "apply_dispatch_basis" => {
            let origin=required(data,"dispatchLocationId")?;
            if !crate::active_dispatch_location(before,origin){return Err("사용 중인 출고지를 선택하세요.".into());}
            payload["dispatchLocationId"]=json!(origin);
            if action=="apply_dispatch_basis"{
                payload["basisId"]=json!(data["basisId"].as_i64().filter(|v|*v>0)
                    .ok_or("운임 기준을 선택하세요.")?);
            }
        }
        "change_basis" => {
            let target=data.get("groupId").and_then(Value::as_str)
                .filter(|s|!s.is_empty());
            if let Some(id)=target {payload["groupId"]=json!(id);}
            let groups=shipping["groups"].as_array().ok_or("배송 그룹 목록 오류")?;
            let mut group_versions=Map::new();
            for (i,g) in groups.iter().enumerate() {
                if g["deletedAt"].is_null() && target.is_none_or(|id|g["id"].as_str()==Some(id)) {
                    let id=g["id"].as_str().ok_or("배송 그룹 ID 오류")?;
                    group_versions.insert(id.to_owned(),json!(unique("basis",i)?));
                }
            }
            if target.is_some_and(|id|!group_versions.contains_key(id)){
                return Err("현재 배송 그룹을 선택하세요.".into());
            }
            payload["groupVersions"]=Value::Object(group_versions);
            if target.is_none(){
                let mut product_versions=Map::new();
                if let Some(rules)=shipping["productRules"].as_object(){
                    for (i,id) in rules.keys().enumerate(){
                        if before["products"].as_array().into_iter().flatten().any(|p|
                            p["id"].as_str()==Some(id.as_str()) && crate::registered_product(p)){
                            product_versions.insert(id.clone(),json!(unique("product",i)?));
                        }
                    }
                }
                payload["productVersions"]=Value::Object(product_versions);
            }
        }
        "revise_combination" => {
            payload["combinationId"]=json!(required(data,"combinationId")?);
            payload["charge"]=data.get("charge").and_then(Value::as_i64)
                .filter(|v|(0..=9_007_199_254_740_991).contains(v)).map(|v|json!(v))
                .ok_or("올바른 청구 운임을 입력하세요.")?;
            payload["newId"]=json!(unique("combination",0)?);
        }
        _=>return Err("허용되지 않은 운임 변경 명령입니다.".into())
    }
    Ok(payload)
}


#[cfg(test)]
#[test]
fn rate_input_supports_more_than_ten_quantities_and_rejects_out_of_bounds(){
    assert!(validate_rate_input(&json!({"maxBundle":12,"fees":{"1":2900,"11":null,"12":9000}})).is_ok());
    assert!(validate_rate_input(&json!({"maxBundle":MAX_BUNDLE_QUANTITY+1,"fees":{}})).is_err());
    assert!(validate_rate_input(&json!({"maxBundle":12,"fees":{"0":3000}})).is_err());
}

#[cfg(test)]
#[test]
fn dispatch_basis_uses_production_sqlite_transaction_and_cas(){
    let mut conn=rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE core_schema(key TEXT,version INTEGER);
        INSERT INTO core_schema VALUES ('business-core',2);
        CREATE TABLE app_state(id INTEGER PRIMARY KEY,payload TEXT);
        CREATE TABLE core_products(id TEXT PRIMARY KEY,position INTEGER,code TEXT,name TEXT,payload TEXT);
        CREATE TABLE core_product_prices(product_id TEXT PRIMARY KEY,price_record_id TEXT,color TEXT,wholesale INTEGER,semi INTEGER,retail INTEGER,payload TEXT);
        CREATE TABLE core_clients(id TEXT PRIMARY KEY,position INTEGER,payload TEXT);
        CREATE TABLE core_orders(id TEXT PRIMARY KEY,position INTEGER,payload TEXT);
        CREATE TABLE core_recipients(id TEXT PRIMARY KEY,order_id TEXT,position INTEGER,payload TEXT);
        CREATE TABLE core_items(id TEXT PRIMARY KEY,recipient_id TEXT,position INTEGER,payload TEXT); CREATE TABLE product_index(id TEXT PRIMARY KEY,code TEXT,name TEXT,payload TEXT);").unwrap();
    let root=json!({"revision":7,"settings":{"accounts":[],"dispatchLocations":[
        {"id":"FACTORY","name":"공장","mode":"REQUEST","active":true},
        {"id":"STORE","name":"매장","mode":"DIRECT","active":true}]},
        "shipping":{"epoch":1,"groups":[
            {"id":"gf","dispatchLocationId":"FACTORY","current":{"version":"vf","fees":{"1":3100}}},
            {"id":"gs","dispatchLocationId":"STORE","current":{"version":"vs","fees":{"1":4100}}}
        ],"combinations":[],"productRules":{},"productHistory":{}},
        "aliases":[],"queue":[],"exports":[],"workflow":{"shipments":[]}});
    conn.execute("INSERT INTO app_state VALUES (1,?1)",[root.to_string()]).unwrap();
    for (position,pid,origin,group) in [(0,"f","FACTORY","gf"),(1,"s","STORE","gs")]{
        let product=json!({"id":pid,"code":pid,"name":pid,"origin":origin,
            "shippingGroupId":group,"defaultColor":"Black","active":true});
        conn.execute("INSERT INTO core_products VALUES (?1,?2,?1,?1,?3)",
            rusqlite::params![pid,position,product.to_string()]).unwrap();
        let variant=json!({"id":format!("{pid}-v"),"color":"Black","source":"MANUAL","wholesale":30000});
        conn.execute("INSERT INTO core_product_prices VALUES (?1,?2,'Black',30000,NULL,NULL,?3)",
            rusqlite::params![pid,variant["id"].as_str().unwrap(),variant.to_string()]).unwrap();
    }
    let order=|pid:&str,origin:&str|json!({"orderType":"AGENCY","freightCode":"010",
        "recipients":[{"id":"r","items":[{"productId":pid,"variantId":format!("{pid}-v"),"origin":origin,"quantity":1}]}]});
    let factory=order("f","FACTORY");
    let store=order("s","STORE");
    let recommend=|state:&Value,order:&Value|
        crate::rules::execute("calculate_shipping",json!({"state":state,"order":order})).unwrap();
    // Seed previously observed combinations using the real shipping reducer.
    let mut seed=crate::read_v2_snapshot(&conn).unwrap();
    for (order,id,charge) in [(&factory,"cf",3500),(&store,"cs",4500)]{
        let quote=recommend(&seed,order);
        seed["shipping"]=crate::rules::execute("apply_shipping_action",json!({
            "action":"save_combination","shipping":seed["shipping"],"bundle":quote["bundles"][0],
            "charge":charge,"actual":charge,"combinationId":id,"now":"2026-12-05T09:00:00+09:00"
        })).unwrap()["shipping"].clone();
    }
    let mut envelope=root.clone();
    envelope["shipping"]=seed["shipping"].clone();
    conn.execute("UPDATE app_state SET payload=?1 WHERE id=1",[envelope.to_string()]).unwrap();
    let before=crate::read_v2_snapshot(&conn).unwrap();
    // Read the saved SQLite state through the production projection, not an
    // independently edited quote. Historical observations remain intact.
    let check=|conn:&rusqlite::Connection,factory_fee:i64,basis:i64|{
        let persisted=crate::read_v2_snapshot(conn).unwrap();
        let f=recommend(&persisted,&factory);
        assert_eq!(f["total"],factory_fee);
        assert_eq!(f["bundles"][0]["dispatchBasis"].as_i64().unwrap_or(1),basis);
        assert_eq!(recommend(&persisted,&store)["total"],4500);
        assert_eq!(persisted["shipping"]["combinations"],before["shipping"]["combinations"],
            "switching a basis must retain the previous actual observations");
    };
    check(&conn,3500,1);
    let run=|conn:&mut rusqlite::Connection,revision:u64,action:&str,location:&str,id:i64|{
        crate::update_v2_snapshot(conn,revision,true,|state|{
            let data=json!({"dispatchLocationId":location,"basisId":id});
            let payload=action_payload(action,&data,state)?;
            let saved=crate::rules::execute("apply_shipping_action",payload)?;
            let mut next=state.clone();
            next["shipping"]=saved["shipping"].clone();
            Ok(next)
        })
    };
    let created=run(&mut conn,7,"create_dispatch_basis","FACTORY",0).unwrap();
    assert_eq!(crate::dispatch_basis(&created["shipping"],"FACTORY"),1);
    check(&conn,3500,1);
    assert!(run(&mut conn,7,"apply_dispatch_basis","FACTORY",2).is_err());
    assert!(run(&mut conn,8,"apply_dispatch_basis","STORE",2).is_err());
    let active=run(&mut conn,8,"apply_dispatch_basis","FACTORY",2).unwrap();
    assert_eq!(crate::dispatch_basis(&active["shipping"],"FACTORY"),2);
    assert_eq!(crate::dispatch_basis(&active["shipping"],"STORE"),1);
    check(&conn,3100,2);
    let restored=run(&mut conn,9,"apply_dispatch_basis","FACTORY",1).unwrap();
    assert_eq!(restored,crate::read_v2_snapshot(&conn).unwrap());
    check(&conn,3500,1);
    assert_eq!(crate::dispatch_basis_rows(&restored["shipping"],"FACTORY")[0]["periods"]
        .as_array().unwrap().len(),2);
    for key in ["orders","workflow","settings"]{assert_eq!(restored[key],before[key]);}
    assert!(crate::update_v2_snapshot(&mut conn,10,true,|state|{
        let mut next=state.clone();
        next["shipping"]["dispatchBases"]["FACTORY"]["rows"][0]["periods"][0]["from"]=
            json!("2026-01-01T00:00:00+09:00");
        Ok(next)
    }).is_err(),"basis dates may not be rewritten");
    assert_eq!(restored,crate::read_v2_snapshot(&conn).unwrap());
}

#[cfg(test)]
#[test]
fn freight_write_uses_current_catalog_membership(){
    let base=json!({"products":[{"id":"live","deletedAt":"","supersededBy":""},
        {"id":"archived","deletedAt":"2026-11-30"},{"id":"replaced","supersededBy":"live"},
        {"id":"demo","catalog":"DEMO"}],"shipping":{"groups":[{"id":"g","current":{"fees":{"1":3000}}}],
        "productRules":{"live":{},"archived":{},"replaced":{},"demo":{}}}});
    let rule=json!({"fees":{"1":3000},"maxBundle":1});
    for id in ["live","archived","replaced","demo"]{
        let expected=id=="live";
        let mut assignments=Map::new();assignments.insert(id.to_owned(),json!("g"));
        assert_eq!(action_payload("assign_products",&json!({"assignments":assignments}),&base).is_ok(),expected);
        assert_eq!(action_payload("save_product_rule",&json!({"productId":id,"rule":rule}),&base).is_ok(),expected);
        assert_eq!(action_payload("reset_product_freight_rule",&json!({"productId":id}),&base).is_ok(),expected);
        assert_eq!(action_payload("copy_group_rule",&json!({"groupId":"g","productIds":[id]}),&base).is_ok(),expected);
    }
    let payload=action_payload("change_basis",&json!({}),&base).unwrap();
    assert_eq!(payload["productVersions"].as_object().unwrap().len(),1);
    assert!(payload["productVersions"]["live"].is_string());
}
