//! Native freight display and editor projections, original oracle:
 //! src/shipping.ts::{effectiveShippingRule, combinationCurrent, editableShippingRule}.
 //! Shipping calculations and history remain in rules::shipping; this is read-only.
use serde_json::{json,Value};
use super::{field,rows,str_field};
fn list<'a>(value:&'a Value,key:&str)->&'a [Value]{
    rows(field(value,key))
}


fn edit_rule(rule:&Value)->Value {
    let mut edited=rule.clone();
    let per_item=field(rule,"perItem").as_i64();
    if let Some(price)=per_item.filter(|p| (0..=9_007_199_254_740_991).contains(p)) {
        if !field(&edited,"fees").is_object(){edited["fees"]=json!({});}
        edited["fees"]["1"]=json!(price);
        edited["perItem"]=Value::Null;
        edited["maxBundle"]=json!(1);
        edited["maxConfirmed"]=json!(true);
    }
    edited
}
pub(super) fn project(payload:&Value)->Result<Value,String>{
    let state=payload.get("state").ok_or("운임 상태가 없습니다.")?;
    let shipping=field(state,"shipping");
    let mut effective=Vec::new();
    for product in list(state,"products").iter().filter(|p|super::catalog_membership::registered_product(p)){
        let pid=str_field(product,"id");
        if pid.is_empty(){continue;}
        let (group,rule)=super::shipping::rule_for(shipping,product);
        let rule=rule.filter(|r|!r.is_null());
        effective.push(json!({
            "productId":pid,
            "group":group.cloned(),
            "rule":rule.cloned(),
            "editableRule":rule.filter(|v|v.is_object()).map(edit_rule)
        }));
    }
    let groups=list(shipping,"groups").iter().map(|group|
        json!({"id":field(group,"id"),
            "editableRule":edit_rule(field(group,"current"))})
    ).collect::<Vec<_>>();
    let combinations=list(shipping,"combinations").iter().map(|combination|
        json!({"id":field(combination,"id"),
            "current":super::shipping::current_combination(combination,state,shipping)})
    ).collect::<Vec<_>>();
    Ok(json!({"effective":effective,"groups":groups,"combinations":combinations}))
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn per_item_shipping_edit_and_assignment_revision(){
        let s=json!({"products":[{"id":"p1","shippingGroupId":"g1"},
            {"id":"p2"}],"shipping":{"epoch":3,
            "groups":[{"id":"g1","current":{"version":"v1",
                "perItem":3000,"maxBundle":4,"maxConfirmed":false,"fees":{}}}],
            "productRules":{"p2":{"version":"v2","fees":{"1":2500}}},
            "combinations":[{"id":"c1","active":true,"epoch":3,
                "versions":{"group:g1":"v1","assignment:p1":"g1"}}]}});
        let r=project(&json!({"state":s})).unwrap();
        assert_eq!(r["effective"][0]["editableRule"]["fees"]["1"],3000);
        assert_eq!(r["effective"][0]["editableRule"]["maxBundle"],1);
        assert_eq!(r["effective"][1]["rule"]["version"],"v2");
        assert_eq!(r["combinations"][0]["current"],true);
    }
}

#[cfg(test)]
#[test]
fn current_freight_projections_exclude_retired_catalog_identities(){
    let state=json!({"products":[{"id":"live"},{"id":"deleted","deletedAt":"2026-11-30"},
        {"id":"replaced","supersededBy":"live"},{"id":"demo","catalog":"DEMO"}],
        "shipping":{"groups":[],"productRules":{}}});
    let projected=project(&json!({"state":state})).unwrap();
    assert_eq!(projected["effective"].as_array().unwrap().len(),1);
    assert_eq!(projected["effective"][0]["productId"],"live");
    let views=super::shipping::shipping_action(&json!({"action":"product_freight_view","state":state})).unwrap();
    assert_eq!(views["views"].as_object().unwrap().len(),1);
    assert!(views["views"].get("live").is_some());
}
