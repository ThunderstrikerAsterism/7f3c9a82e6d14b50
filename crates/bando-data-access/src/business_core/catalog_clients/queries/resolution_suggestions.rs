//! Conservative, all-category suggestions for the *manual* issue resolver.
//! Never sets productId/variantId: exact matching remains recognition::model.
//! A shortened model spelling can nominate several independent SKU choices.
use serde_json::Value;
use std::collections::HashSet;
use bando_data_access::product_text_evidence::ProductTextEvidence;
use super::{recommendable_product,field,natural_cmp};
use bando_data_access::recommendation_evidence::{RecommendationEvidence,SaleOrderCounts,SelectionHistory};
use bando_data_access::{CatalogProduct,recognition_normalize_color,recognition_written_color};

fn distance(a:&str,b:&str)->usize {
    let ac=a.chars().collect::<Vec<_>>();
    let bc=b.chars().collect::<Vec<_>>();
    let mut row=(0..=bc.len()).collect::<Vec<_>>();
    for (i,left) in ac.iter().enumerate(){
        let mut next=vec![i+1];
        for (j,right) in bc.iter().enumerate(){
            next.push((next[j]+1).min(row[j+1]+1)
                .min(row[j]+usize::from(left!=right)));
        }
        row=next;
    }
    row[bc.len()]
}
fn code_points(input:&[String],candidates:&[String])->i32{
    let mut best=0;
    for token in input {
        for model in candidates {
            if token==model { best=best.max(180);continue; }
            // Short model names (Z4, SS-B, GT-U, 705) are too similar to
            // unrelated inventory to use edit-distance matching.
            let len=token.chars().count().min(model.chars().count());
            if len<4 {continue;}
            let d=distance(token,model);
            if d==1 {best=best.max(78);}
            else if d==2 && len>=6 {best=best.max(52);}
        }
    }
    best
}
// Category membership and supplementary product-description evidence are
// separate. Description tokens are derived from the registered text.
fn semantic_points(tokens:&HashSet<String>,categories:&HashSet<String>,product:&CatalogProduct<'_>)->(i32,usize){
    let category_match=usize::from(!categories.is_disjoint(&product.categories));
    let descriptors=tokens.iter().filter(|w|product.description.contains(w.as_str())).count();
    let matched=category_match+descriptors;
    (matched.min(4) as i32*30,matched)
}
pub(super) struct RecommendationContext<'a>{
    pub(super) catalog:bando_data_access::CatalogIndex<'a>,
    pub(super) history:SelectionHistory,
    pub(super) sold:SaleOrderCounts,
}
impl<'a> RecommendationContext<'a>{
    pub(super) fn new(state:&'a Value,client:&str)->Self{
        Self::with_evidence(state,RecommendationEvidence::from_state(state,client))
    }
    pub(super) fn with_evidence(state:&'a Value,evidence:RecommendationEvidence)->Self{
        Self{catalog:bando_data_access::CatalogIndex::for_registered_products(state),
            history:evidence.history,sold:evidence.sold}
    }
}
pub(super) fn candidates(state:&Value,raw:&str,client:&str)->Vec<String>{
    candidates_filtered(state,raw,client,|_|true)
}
pub(super) fn candidates_filtered(state:&Value,raw:&str,client:&str,
    selectable:impl Fn(&Value)->bool)->Vec<String>{
    candidates_with_evidence(state,raw,client,selectable,&[],None)
}
pub(super) fn candidates_with_evidence(state:&Value,raw:&str,client:&str,
    selectable:impl Fn(&Value)->bool,recognized:&[Value],recognized_color:Option<&str>)->Vec<String>{
    let context=RecommendationContext::new(state,client);
    let evidence=ProductTextEvidence::new(raw,&context.catalog.category);
    candidates_prepared(&context,raw,&evidence,selectable,recognized,recognized_color,false)
}
pub(super) fn candidates_prepared(context:&RecommendationContext<'_>,raw:&str,evidence:&ProductTextEvidence,
    selectable:impl Fn(&Value)->bool,recognized:&[Value],recognized_color:Option<&str>,
    confirmed_conflict:bool)->Vec<String>{

    let history=context.history.for_text(raw);
    // Operational review already carries the parser's explicit color,
    // including protected full codes and model-associated color abbreviations.
    let hint=match recognized_color{
        Some(color) if matches!(color,""|"색상 미표기"|"단일")=>None,
        Some(color)=>Some(recognition_normalize_color(color)),
        None=>recognition_written_color(raw),
    };
    let recognized=recognized.iter().filter_map(Value::as_str).collect::<HashSet<_>>();
    let mut scored=Vec::new();
    for prepared in context.catalog.products.iter().filter(|p|recommendable_product(p.product)&&selectable(p.product)) {
        let p=prepared.product;
        let code=code_points(&evidence.codes,&prepared.codes);
        let (semantic,matched)=semantic_points(&evidence.descriptors,&evidence.categories,prepared);
        let previous=history.and_then(|h|h.get(field(p,"id"))).copied().unwrap_or(0);
        let known=recognized.contains(field(p,"id"));
        // A parser-confirmed conflict is independent identity evidence.
        // Brand-only/category candidate lists are not identity evidence.
        let proven=known&&confirmed_conflict;
        // Without a model or verified past selection, a single generic word
        // such as "가방" cannot nominate dozens of unrelated catalog items.
        if !proven && code==0 && previous==0 && matched<2 {continue;}
        let mut score=code+semantic+if previous>0 {115+12*previous.min(3) as i32} else {0};
        if let Some(desired)=hint.as_ref(){
            if prepared.colors.contains(desired) {score+=28;}
            else if !prepared.colors.is_empty() {score-=70;}
        }
        // A weak edit alone is insufficient unless the category also fits.
        if !proven && (score<55 || (code>0 && code<100 && matched==0 && previous==0)){continue;}
        scored.push((p,score,code,matched,previous,known,proven));
    }
    scored.sort_by(|a,b|b.6.cmp(&a.6).then_with(||b.1.cmp(&a.1))
        .then_with(||b.2.cmp(&a.2))
        .then_with(||b.3.cmp(&a.3))
        .then_with(||b.4.cmp(&a.4))
        .then_with(||b.5.cmp(&a.5))
        // Popularity breaks ties only: it cannot admit a weak candidate or
        // overturn stronger model, category, color or selection evidence.
        .then_with(||context.sold.rank(field(b.0,"id")).cmp(&context.sold.rank(field(a.0,"id"))))
        .then_with(||natural_cmp(field(a.0,"name"),field(b.0,"name"))));
    scored.into_iter().take(8).map(|(p,_,_,_,_,_,_)|field(p,"id").to_owned()).collect()
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn seed()->Value {
        serde_json::from_str(include_str!("../../../../../../crates/bando-data-access/resources/state-seed.json")).unwrap()
    }
    #[test]
    fn ssb_abbreviation_suggests_registered_speaker_case_first(){
        let state=seed();
        let ids=candidates(&state,"반도 SSB 가방    2EA","");
        assert_eq!(ids.first().map(String::as_str),Some("bando-site-315"),"{ids:?}");
        assert!(!ids.iter().any(|id|id=="bando-site-193"),"SS-2 is not SS-B");
    }
    #[test]
    fn all_families_and_short_model_ambiguities_are_supported(){
        let state=seed();
        assert_eq!(candidates(&state,"MICB 가방 1EA","").first().map(String::as_str),
            Some("bando-site-258"));
        assert_eq!(candidates(&state,"GT150H 기타 스탠드 1EA","").first().map(String::as_str),
            Some("bando-site-169"));
        let z4=candidates(&state,"BD Z4 1EA","");
        assert_eq!(z4.iter().filter(|id|id.starts_with("sku:bando-site-138:")).count(),4,
            "Independent Z-4 surface sizes must all remain selectable: {z4:?}");
        assert!(candidates(&state,"가방 1EA","").is_empty(),
            "Generic accessory term alone cannot guess a particular SKU");
        let speaker_bag=candidates(&state,"스피커 스탠드 가방 2EA","");
        assert_eq!(speaker_bag.first().map(String::as_str),Some("bando-site-315"),
            "Two independent product-use cues should find the speaker case: {speaker_bag:?}");
        assert!(!candidates(&state,"반도 705 보면대 1EA","").is_empty(),
            "A numeric three-digit model must remain searchable");
    }
    #[test]
    fn recommendation_reuses_recognized_color_and_candidate_evidence(){
        let state=json!({"products":[
            {"id":"a","name":"BD 709 / A","variants":[{"id":"va","color":"Black"}]},
            {"id":"b","name":"BD 709 / B","variants":[{"id":"vb","color":"White"}]},
            {"id":"c","name":"BD 709 / C","variants":[{"id":"vc","color":"Gold"}]},
            {"id":"unrelated","name":"ZZ-111","variants":[{"id":"vu","color":"White"}]}
        ]});
        let ids=candidates_with_evidence(&state,"709","",|_|true,&[json!("b"),json!("unrelated")],Some(""));
        assert_eq!(ids.first().map(String::as_str),Some("b"));
        assert!(!ids.iter().any(|id|id=="unrelated"));
        let ids=candidates_with_evidence(&state,"709","",|_|true,&[json!("b")],Some("골드"));
        assert_eq!(ids.first().map(String::as_str),Some("c"));
        assert_eq!(candidates(&state,"709 골드","").first().map(String::as_str),Some("c"));
    }
    #[test]
    fn history_only_comes_from_confirmed_client_selected_evidence(){
        let mut state=json!({"products":[{"id":"p1","name":"Custom / 가나다 특수품","active":true,
            "category":"기타","variants":[{"id":"v1","color":"색상 미표기"}]}],"orders":[]});
        let snapshot=json!({"id":"o1","clientId":"c1","confirmedAt":"2026-01-01",
            "confirmationSnapshot":{"recipients":[{"items":[{
                "productId":"p1","variantId":"v1","selectionEvidence":{
                    "expression":"특수 주문 2EA","productId":"p1","variantId":"v1"}
            }]}]}});
        state["orders"]=json!([snapshot]);
        assert_eq!(candidates(&state,"특수 주문 2EA","c1"),vec!["p1"]);
        assert!(candidates(&state,"특수 주문 2EA","c2").is_empty());
        state["orders"][0]["confirmedAt"]=Value::Null;
        assert!(candidates(&state,"특수 주문 2EA","c1").is_empty());
    }
    #[test]
    fn no_cross_family_matches_for_unrelated_short_codes(){
        let state=seed();
        let ids=candidates(&state,"반도 SSB 가방 2EA","");
        assert!(!ids.contains(&"bando-site-258".to_owned()),
            "A microphone case must not be presented as the speaker case");
        assert!(candidates(&state,"택배 선불","").is_empty());
    }
}

#[cfg(test)]
mod sales_balance_tests{
    use super::*;
    use serde_json::json;
    #[test]
    fn popularity_breaks_evidence_ties_without_overriding_identity(){
        let mut state=json!({"products":[
            {"id":"a","name":"GT150H / 기타 스탠드 A","saleStatus":"판매중"},
            {"id":"b","name":"GT150H / 기타 스탠드 B","saleStatus":"판매중"},
            {"id":"weak","name":"GT150X / 기타 스탠드","saleStatus":"판매중"},
            {"id":"unrelated","name":"ZZ9900 / 가방","saleStatus":"판매중"},
            {"id":"soldout","name":"GT150H / 기타 스탠드 C","saleStatus":"품절"}
        ],"orders":[],"workflow":{"shipments":[],"groups":[]}});
        let day=super::super::sale_order_counts::today().to_string();
        let mut add=|id:&str,client:&str,product:&str,qty:u64|{
            state["orders"].as_array_mut().unwrap().push(json!({
                "id":id,"clientId":client,"confirmedAt":day,"recipients":[{"id":"r",
                    "items":[{"productId":product,"quantity":qty}]}]}));
            state["workflow"]["shipments"].as_array_mut().unwrap().push(json!({
                "orderId":id,"recipientId":"r","step":1}));
        };
        add("a1","c","a",10000);
        add("b1","c","b",1);
        add("b2","c","b",1);
        for i in 0..100{
            add(&format!("weak{i}"),"c","weak",1);
            add(&format!("unrelated{i}"),"c","unrelated",1);
            add(&format!("soldout{i}"),"c","soldout",1);
        }
        let ranked=candidates(&state,"GT150H 기타 스탠드 1EA","c");
        assert_eq!(ranked,vec!["b","a","weak"]);
    }
}
