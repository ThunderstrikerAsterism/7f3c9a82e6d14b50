//! Native category management rules, port of src/category-tree.ts.
//! UI maps and selections stay React-owned. All candidate state mutations,
//! implicit product category reassignment and revision-safe save inputs are Rust.
use serde_json::{json, Value};
use std::collections::HashSet;
use super::{field,items};

fn category_path(cats:&[Value], id:&str)->Result<Vec<Value>,String>{
    let mut path=Vec::new();
    let mut current=id.to_owned();
    let mut seen=HashSet::new();
    while !current.is_empty(){
        if !seen.insert(current.clone()){return Err("카테고리가 순환합니다.".into())}
        let Some(cat)=cats.iter().find(|cat|field(cat,"id")==current) else {break};
        path.insert(0,cat.clone());
        current=field(cat,"parentId").to_owned();
    }
    Ok(path)
}
fn descendants(cats:&[Value],id:&str)->Result<HashSet<String>,String>{
    let mut result=HashSet::new();
    for cat in cats {
        if category_path(cats,field(cat,"id"))?
            .iter().any(|ancestor|field(ancestor,"id")==id){
            result.insert(field(cat,"id").to_owned());
        }
    }
    Ok(result)
}
fn category_ids(product:&Value)->Vec<String>{
    items(product,"categories").iter().filter_map(Value::as_str)
        .map(str::to_owned).collect()
}
fn parent_id(value:&Value)->Option<&str>{
    value.get("parentId").and_then(Value::as_str).filter(|s|!s.is_empty())
}
pub(super) fn validate_topology(next:&Value)->Result<(),String>{
    let cats=items(next,"categories");
    let mut known=HashSet::new();
    for cat in cats{
        if !known.insert(field(cat,"id")){return Err("카테고리 ID가 중복됩니다.".into())}
    }
    for cat in cats{
        if field(cat,"name").trim().is_empty() ||
            parent_id(cat).is_some_and(|id|!cats.iter().any(|c|field(c,"id")==id)){
            return Err("카테고리 이름과 상위를 확인하세요.".into())
        }
        category_path(cats,field(cat,"id"))?;
    }
    Ok(())
}
pub(super) fn validate(before:Option<&Value>,next:&Value)->Result<(),String>{
    validate_topology(next)?;
    if let Some(before)=before{
        bando_data_access::validate_category_transition(before,next)?;
    }else{
        bando_data_access::validate_catalog_bootstrap(next)?;
    }
    Ok(())
}
/// An explicit ancestor in a legacy stored path is not a direct placement.
fn direct_product_ids(input:&Value,target:&str)->Result<HashSet<String>,String>{
    let cats=items(input,"categories");
    let mut ids=HashSet::new();
    for product in items(input,"products"){
        if bando_data_access::archived_product(product){continue;}
        let memberships=category_ids(product);
        if !memberships.iter().any(|id|id==target){continue;}
        let mut has_deeper=false;
        for id in memberships.iter().filter(|id|id.as_str()!=target){
            if category_path(cats,id)?.iter().any(|node|field(node,"id")==target){
                has_deeper=true;break;
            }
        }
        if !has_deeper{ids.insert(field(product,"id").to_owned());}
    }
    Ok(ids)
}

fn transfer_direct_products(state:&mut Value,affected:&HashSet<String>,source:&str,destination:&str)->Result<(),String>{
    let cats=items(state,"categories").to_vec();
    let products=state["products"].as_array_mut().ok_or("상품 목록 오류")?;
    for product in products.iter_mut().filter(|p|affected.contains(field(p,"id"))){
        let ids=category_ids(product).into_iter().map(|id|
            if id==source{destination.to_owned()}else{id}).collect::<Vec<_>>();
        // Preserve all independent placements, discard redundant path IDs.
        let mut ancestor_ids=HashSet::new();
        for id in &ids{
            for part in category_path(&cats,id)?.iter().filter(|node|field(node,"id")!=id){
                ancestor_ids.insert(field(part,"id").to_owned());
            }
        }
        let mut seen=HashSet::new();
        let leaves=ids.into_iter().filter(|id|!ancestor_ids.contains(id)&&seen.insert(id.clone()))
            .collect::<Vec<_>>();
        product["categories"]=json!(leaves);
        set_product_path(product,&cats)?;
    }
    Ok(())
}

fn set_product_path(product:&mut Value,cats:&[Value])->Result<(),String>{
    let ids=category_ids(product);
    if let Some(last)=ids.last(){
        product["category"]=json!(category_path(cats,last)?
            .iter().map(|part|field(part,"name")).collect::<Vec<_>>().join(" > "));
    }
    Ok(())
}
fn change(input:&Value,id:&str,name:&str,parent:Option<&str>,transfer:bool,
    guard_catalog_move:bool,guard_message:&str)->Result<Value,String>{
    let original_cats=items(input,"categories");
    let original=original_cats.iter().find(|cat|field(cat,"id")==id);
    let moving=original.is_some_and(|cat|parent_id(cat)!=parent);
    if original.is_some()&&bando_data_access::catalog_roots(input).iter().any(|r|field(r,"id")==id){
        return Err("상품군 이름은 상품군 관리에서 변경하세요.".into());
    }
    if original.is_none()||moving{
        let group=parent.and_then(|id|bando_data_access::catalog_group_for_category(input,id));
        if let Some(group)=group{
            if moving&&bando_data_access::catalog_group_for_category(input,id).is_some_and(|key|key!=group){
                return Err(if guard_message.is_empty(){"상품 소속 충돌".into()}else{guard_message.to_owned()});
            }
        }
    }
    if moving{
        let target=parent.ok_or("이동할 상위 분류가 없습니다.")?;
        if !direct_product_ids(input,target)?.is_empty(){
            return Err("이동할 분류에 기존 상품이 있습니다. 상품을 배정할 새 하위 분류를 먼저 지정하세요.".into());
        }
        if bando_data_access::catalog_roots(input).iter().any(|root|field(root,"id")==id)||
            original.is_some_and(|cat|cat["active"]==false)||
            !original_cats.iter().any(|cat|field(cat,"id")==target)||
            descendants(original_cats,id)?.contains(target)||
            category_path(original_cats,target)?.iter().any(|cat|cat["active"]==false||
                !field(cat,"deletedAt").is_empty()){
            return Err("이동할 수 없는 분류입니다.".into());
        }
    }
    // This is the original CategoryManager move check, previously in React.
    // Empty/unknown catalog roots impose no additional restriction, matching
    // catalogFromCategory() + categoryProducts() in the original UI.
    if guard_catalog_move||moving {
        let cats=items(input,"categories");
        let destination_catalog=bando_data_access::catalog_group_for_category(input,parent.unwrap_or(""));
        if let Some(catalog)=destination_catalog {
            let linked=descendants(cats,id)?;
            let mismatch=items(input,"products").iter().any(|p|{
                !bando_data_access::archived_product(p) &&
                category_ids(p).iter().any(|cat|linked.contains(cat)) &&
                !field(p,"catalog").is_empty() && field(p,"catalog")!="DEMO" &&
                field(p,"catalog")!=catalog
            });
            if mismatch {return Err(if guard_message.is_empty(){"상품 소속 충돌".into()}else{guard_message.to_owned()})}
        }
    }
    let mut next=input.clone();
    let mut cats=items(input,"categories").to_vec();
    let name=name.trim();
    if name.is_empty() || cats.iter().any(|c|
        field(c,"id")!=id && parent_id(c)==parent && field(c,"name")==name) {
        return Err("분류 이름을 확인하세요.".into())
    }
    let existing=cats.iter().any(|c|field(c,"id")==id);
    let affected=if !existing{
        if let Some(parent)=parent{direct_product_ids(input,parent)?}else{HashSet::new()}
    }else{HashSet::new()};
    if !affected.is_empty()&&!transfer{
        return Err(format!("기존 상품 {}개 이전 확인이 필요합니다.",affected.len()))
    }
    if !existing {
        cats.push(json!({"id":id,"name":name,"parentId":parent}));
    }else if let Some(c)=cats.iter_mut().find(|cat|field(cat,"id")==id){
        c["name"]=json!(name);
        c["parentId"]=json!(parent);
    }
    let old_ancestors=category_path(items(input,"categories"),id)?
        .into_iter().rev().skip(1)
        .map(|part|field(&part,"id").to_owned()).collect::<HashSet<_>>();
    let moved=descendants(items(input,"categories"),id)?;
    let mut products=items(input,"products").to_vec();
    for product in &mut products{
        let linked=existing&&category_ids(product).iter().any(|part|moved.contains(part));
        if moving&&linked{
            // Only remove redundant old path IDs when they no longer belong
            // to any retained branch. Independent memberships survive.
            let ids=category_ids(product);
            let mut kept=Vec::new();
            for part in &ids{
                if old_ancestors.contains(part){
                    let mut still_needed=false;
                    for leaf in ids.iter().filter(|leaf|!old_ancestors.contains(*leaf)){
                        if category_path(&cats,leaf)?.iter().any(|node|field(node,"id")==part){
                            still_needed=true;break;
                        }
                    }
                    if !still_needed{continue;}
                }
                kept.push(part.clone());
            }
            product["categories"]=json!(kept);
        }
        if linked{
            set_product_path(product,&cats)?;
        }
    }
    next["categories"]=json!(cats);
    next["products"]=json!(products);
    if !affected.is_empty(){
        transfer_direct_products(&mut next,&affected,parent.ok_or("상위 분류 누락")?,id)?;
    }
    validate(Some(input),&next)?;
    Ok(json!({"state":next}))
}

/// One candidate, no intermediate persistence. Reuse the normal category
/// creation reducer (including its product transfer) before the normal move.
fn change_with_product_category(input:&Value,id:&str,name:&str,parent:Option<&str>,
    transfer:bool,guard:bool,message:&str,new_id:&str,new_name:&str)->Result<Value,String>{
    if new_id.is_empty()&&new_name.is_empty(){
        return change(input,id,name,parent,transfer,guard,message);
    }
    let target=parent.ok_or("이동할 상위 분류가 없습니다.")?;
    let cats=items(input,"categories");
    let source=cats.iter().find(|cat|field(cat,"id")==id).ok_or("이동할 분류가 없습니다.")?;
    if parent_id(source)==parent||id==target||new_id.is_empty()||new_name.trim().is_empty()
        ||new_name.trim()==name.trim()||cats.iter().any(|cat|field(cat,"id")==new_id)
        ||direct_product_ids(input,target)?.is_empty(){
        return Err("새 하위 분류 이름 또는 이동 대상을 확인하세요.".into());
    }
    let created=change(input,new_id,new_name,Some(target),true,false,"")?;
    let staged=created.get("state").ok_or("새 하위 분류 생성 결과 누락")?;
    change(staged,id,name,parent,false,guard,message)
}
fn delete(input:&Value,id:&str,destination:&str)->Result<Value,String>{
    if bando_data_access::catalog_roots(input).iter().any(|r|field(r,"id")==id){
        return Err("사업자 최상위 분류는 삭제할 수 없습니다.".into());
    }
    let mut next=input.clone();
    let cats=items(input,"categories");
    if cats.iter().any(|cat|parent_id(cat)==Some(id)){
        return Err("하위 카테고리를 먼저 이동하세요.".into())
    }
    let current=cats.iter().find(|cat|field(cat,"id")==id)
        .ok_or("분류를 찾을 수 없습니다.")?;
    if !destination.is_empty(){
        let target=cats.iter().find(|cat|field(cat,"id")==destination);
        if target.is_none_or(|c|
            field(c,"id")==id ||
            parent_id(c)!=parent_id(current) ||
            c.get("active")==Some(&Value::Bool(false)) ||
            cats.iter().any(|child|parent_id(child)==Some(destination))
        ){
            return Err("같은 상위의 활성 최하위 분류를 선택하세요.".into())
        }
    }
    let updated=cats.iter().filter(|cat|field(cat,"id")!=id)
        .cloned().collect::<Vec<_>>();
    let removed_path=category_path(cats,id)?
        .iter().map(|c|field(c,"id").to_owned()).collect::<HashSet<_>>();
    let mut products=items(input,"products").to_vec();
    for product in &mut products{
        let ids=category_ids(product);
        if !ids.iter().any(|category|category==id){continue}
        let mut new_ids=Vec::new();
        let mut unique=HashSet::new();
        for category in ids.iter().filter(|cat|!removed_path.contains(cat.as_str()))
            .map(String::as_str).chain((!destination.is_empty()).then_some(destination)){
            if unique.insert(category.to_owned()){new_ids.push(category.to_owned());}
        }
        product["categories"]=json!(new_ids);
        if category_ids(product).is_empty(){
            product["category"]=json!("미분류");
        }else{
            set_product_path(product,&updated)?;
        }
    }
    next["categories"]=json!(updated);
    next["products"]=json!(products);
    validate(Some(input),&next)?;
    Ok(json!({"state":next}))
}
/// Match the two lower-volume legacy CategoriesPanel actions without
/// silently switching them to the more opinionated category-tree behavior.
fn legacy_add(input:&Value,id:&str,name:&str,parent:Option<&str>)->Result<Value,String>{
    let mut next=input.clone();
    let cats=items(input,"categories");
    let trimmed=name.trim();
    if trimmed.is_empty(){return Err("분류 이름을 입력하세요.".into())}
    if !name.chars().any(|c|('가'..='힣').contains(&c)) ||
        trimmed=="미분류"||(parent.is_none()&&trimmed=="악세사리"){
        return Err("한글 분류명을 사용하세요. 미분류는 검토 상태이며, 스탠드 악세사리는 별도 대분류를 사용합니다.".into())
    }
    if cats.iter().any(|cat|field(cat,"name")==trimmed&&parent_id(cat)==parent){
        return Err("같은 분류가 있습니다.".into())
    }
    let mut updated=cats.to_vec();
    updated.push(json!({"id":id,"name":trimmed,"parentId":parent}));
    next["categories"]=json!(updated);
    validate(Some(input),&next)?;
    Ok(json!({"state":next}))
}
fn legacy_rename(input:&Value,id:&str,name:&str)->Result<Value,String>{
    if bando_data_access::catalog_roots(input).iter().any(|r|field(r,"id")==id){
        return Err("상품군 이름은 상품군 관리에서 변경하세요.".into());
    }
    let mut next=input.clone();
    let trimmed=name.trim();
    if trimmed.is_empty(){return Err("분류 이름을 입력하세요.".into())}
    let cat=items(input,"categories").iter().find(|c|field(c,"id")==id)
        .ok_or("분류를 찾을 수 없습니다.")?;
    let old_name=field(cat,"name");
    if let Some(categories)=next.get_mut("categories").and_then(Value::as_array_mut){
        if let Some(target)=categories.iter_mut().find(|c|field(c,"id")==id){
            target["name"]=json!(trimmed);
        }
    }
    if let Some(products)=next.get_mut("products").and_then(Value::as_array_mut){
        for product in products.iter_mut(){
            if category_ids(product).iter().any(|category|category==id){
                let current=field(product,"category").to_owned();
                product["category"]=json!(current.replacen(old_name,trimmed,1));
            }
        }
    }
    Ok(json!({"state":next}))
}
pub(super) fn execute(operation:&str,payload:&Value)->Result<Value,String>{
    let state=payload.get("state").ok_or("현재 상태가 없습니다.")?;
    let id=field(payload,"categoryId");
    match operation{
        "change_category"=>change_with_product_category(state,id,field(payload,"name"),
            payload.get("parentId").and_then(Value::as_str),
            payload.get("transfer")==Some(&Value::Bool(true)),
            payload.get("guardCatalogMove")==Some(&Value::Bool(true)),
            field(payload,"guardError"),
            field(payload,"newProductCategoryId"),field(payload,"newProductCategoryName")),
        "delete_category"=>delete(state,id,field(payload,"destination")),
        "legacy_add_category"=>legacy_add(state,id,field(payload,"name"),
            payload.get("parentId").and_then(Value::as_str)),
        "legacy_rename_category"=>legacy_rename(state,id,field(payload,"name")),
        "validate_categories"=>{
            validate(payload.get("before"),state)?;
            Ok(json!({"valid":true}))
        }
        _=>Err(format!("지원하지 않는 카테고리 관리 업무입니다: {operation}"))
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn changing_category_preserves_order_and_product_identity(){
        let state=json!({
            "categories":[{"id":"root","name":"기존","parentId":null}],
            "products":[{"id":"p1","name":"상품","categories":["root"],
                "category":"기존"}],"orders":[{"id":"o1","price":12000}]
        });
        let r=change(&state,"root","변경",None,false,false,"").unwrap();
        assert_eq!(r["state"]["products"][0]["category"],"변경");
        assert_eq!(r["state"]["products"][0]["id"],"p1");
        assert_eq!(r["state"]["orders"][0]["price"],12000);
    }

    #[test]
    fn category_leaf_transfer_requires_explicit_consent_and_preserves_orders(){
        let state=json!({
            "categories":[
                {"id":"catalog-root:BANDOSTAND","name":"반도스탠드","parentId":null},
                {"id":"stand","name":"스탠드","parentId":"catalog-root:BANDOSTAND"}
            ],
            "products":[{"id":"p1","catalog":"BANDOSTAND",
                "categories":["stand"],"category":"반도스탠드 > 스탠드"}],
            "orders":[{"id":"historic","price":12000}]
        });
        let without_consent=change(&state,"leaf","보면대",Some("stand"),
            false,false,"");
        assert!(without_consent.unwrap_err().contains("이전 확인"));
        let result=change(&state,"leaf","보면대",Some("stand"),
            true,false,"").unwrap();
        assert_eq!(result["state"]["products"][0]["categories"],json!(["leaf"]));
        assert_eq!(result["state"]["products"][0]["category"],
            "반도스탠드 > 스탠드 > 보면대");
        assert_eq!(result["state"]["products"][0]["id"],"p1");
        assert_eq!(result["state"]["orders"],state["orders"]);
        assert_eq!(state["products"][0]["categories"],json!(["stand"]));
    }

    #[test]
    fn category_move_preserves_unrelated_products_and_rejects_invalid_destinations(){
        let before=json!({"categories":[
            {"id":"catalog-root:BANDOSTAND","name":"반도스탠드","parentId":null},
            {"id":"a","name":"A","parentId":"catalog-root:BANDOSTAND"},
            {"id":"leaf","name":"L","parentId":"a"},
            {"id":"b","name":"B","parentId":"catalog-root:BANDOSTAND"},
            {"id":"c","name":"C","parentId":"catalog-root:BANDOSTAND","active":false}
        ],"products":[
            {"id":"p","categories":["a","leaf"],"category":"반도스탠드 > A > L"},
            {"id":"other","categories":["b"],"category":"legacy label","defaultColor":"검정"}
        ],"orders":[{"id":"o","price":9000}]});
        assert!(change(&before,"leaf","L",Some("b"),false,false,"").is_err());
        let after=change_with_product_category(&before,"leaf","L",Some("b"),false,false,"","new","기존 상품").unwrap();
        assert_eq!(after["state"]["products"][0]["categories"],json!(["leaf"]));
        assert_eq!(after["state"]["products"][0]["category"],"반도스탠드 > B > L");
        assert_eq!(after["state"]["products"][1]["categories"],json!(["new"]));
        assert_eq!(after["state"]["products"][1]["defaultColor"],before["products"][1]["defaultColor"]);
        assert_eq!(after["state"]["orders"],before["orders"]);
        assert!(change(&before,"a","A",Some("leaf"),false,false,"").is_err());
        assert!(change(&before,"leaf","L",Some("c"),false,false,"").is_err());
        assert!(change(&before,"catalog-root:BANDOSTAND","반도스탠드",Some("b"),false,false,"").is_err());
    }
    #[test]
    fn occupied_destination_requires_named_child_and_preserves_other_memberships(){
        let before=json!({"categories":[
            {"id":"a","name":"이동","parentId":null},
            {"id":"b","name":"목적지","parentId":null},
            {"id":"c","name":"다른 소속","parentId":null}
        ],"products":[
            {"id":"p","categories":["b","c"],"category":"다른 소속","price":3000},
            {"id":"q","categories":["a"],"category":"이동"},
            {"id":"r","categories":["c"],"category":"다른 소속"}
        ],"orders":[{"id":"o"}]});
        assert!(change(&before,"a","이동",Some("b"),false,false,"").is_err());
        assert!(change_with_product_category(&before,"a","이동",Some("b"),false,false,"","new","이동").is_err());
        let next=change_with_product_category(&before,"a","이동",Some("b"),false,false,"","new","기존 상품").unwrap();
        assert_eq!(next["state"]["products"][0]["categories"],json!(["new","c"]));
        assert_eq!(next["state"]["products"][0]["price"],3000);
        assert_eq!(next["state"]["products"][1]["categories"],json!(["a"]));
        assert_eq!(next["state"]["products"][2],before["products"][2]);
        assert_eq!(next["state"]["orders"],before["orders"]);
        assert!(direct_product_ids(&next["state"],"b").unwrap().is_empty());
        assert_eq!(before["products"][0]["categories"],json!(["b","c"]));
    }
    #[test]
    fn category_cross_catalog_move_rejects_existing_product_mismatch(){
        let state=json!({
            "categories":[
                {"id":"catalog-root:BANDOSTAND","name":"반도스탠드","parentId":null},
                {"id":"catalog-root:BANDOMALL","name":"반도몰","parentId":null},
                {"id":"stand","name":"스탠드","parentId":"catalog-root:BANDOSTAND"}
            ],
            "products":[{"id":"p1","catalog":"BANDOSTAND",
                "categories":["stand"],"category":"반도스탠드 > 스탠드"}],
            "orders":[{"id":"historic","price":12000}]
        });
        let rejected=change(&state,"stand","스탠드",
            Some("catalog-root:BANDOMALL"),false,true,"상품 소속 충돌");
        assert_eq!(rejected.unwrap_err(),"상품 소속 충돌");
        assert_eq!(state["products"][0]["categories"],json!(["stand"]));
        assert_eq!(state["orders"][0]["price"],12000);
    }
}
