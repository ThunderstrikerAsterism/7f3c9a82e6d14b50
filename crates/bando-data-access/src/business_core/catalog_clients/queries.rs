//! Pure catalog, client and recommendation reads. These are not "just UI":
//! their candidate/ordering decisions are authoritative Rust business rules.
//! Original TS oracles: domain.ts, product-search.ts, product-registry.ts,
//! model-groups.ts and official-links.ts.
use serde_json::{json,Value};
use std::collections::{HashMap,HashSet};
use std::cmp::Ordering;
use regex::Regex;
use url::Url;
use super::{field,items};
#[path = "queries/resolution_suggestions.rs"]
mod resolution_suggestions;
#[cfg(test)]
#[path = "queries/sale_order_counts.rs"]
mod sale_order_counts;
#[cfg(test)]
#[path = "queries/selection_history.rs"]
mod selection_history;

use bando_data_access::{archived_product,active_catalog_record as active,selectable_product};
pub(crate) use bando_data_access::registered_product;
use bando_data_access::recommendable_product;
fn no_whitespace(text:&str)->String {
    text.chars().filter(|c|!c.is_whitespace()).flat_map(char::to_lowercase).collect()
}
fn search_key(text:&str)->String {no_whitespace(text)}
fn ids<'a>(list:impl Iterator<Item=&'a Value>)->Value{
    json!(list.map(|p|field(p,"id").to_owned()).collect::<Vec<_>>())
}
fn client_search(state:&Value,payload:&Value)->Value{
    super::client_search::search(state,payload)
}
fn cats_with_roots(state:&Value)->Vec<Value>{
    bando_data_access::catalog_categories(state)
}
fn parent_id(c:&Value)->&str{field(c,"parentId")}
fn category_path<'a>(cats:&'a[Value],id:&str)->Vec<&'a Value>{
    let mut path=Vec::new();
    let mut seen=HashSet::new();
    let mut cur=id;
    while !cur.is_empty()&&seen.insert(cur.to_owned()){
        let Some(c)=cats.iter().find(|c|field(c,"id")==cur)else{break};
        path.insert(0,c);
        cur=parent_id(c);
    }
    path
}
fn descendants(cats:&[Value],id:&str)->HashSet<String>{
    cats.iter().filter(|c|category_path(cats,field(c,"id"))
        .iter().any(|ancestor|field(ancestor,"id")==id))
        .map(|c|field(c,"id").to_owned()).collect()
}
fn category_ids(state:&Value,major:&str,minor:&str)->HashSet<String>{
    let cats=cats_with_roots(state);
    let selected=cats.iter().filter(|c|if !minor.is_empty(){
        field(c,"id")==minor
    }else{field(c,"id")==major||(!major.is_empty()&&parent_id(c)==major)}).collect::<Vec<_>>();
    let mut ids=descendants(&cats,if minor.is_empty(){major}else{minor});
    for c in &selected{ids.insert(field(c,"id").to_owned());}
    for c in selected{
        let parent=cats.iter().find(|p|field(p,"id")==parent_id(c));
        if field(c,"name")=="악세사리"{
            if let Some(parent)=parent{
                for reversed in cats.iter().filter(|x|field(x,"name")==field(parent,"name")&&
                    cats.iter().any(|p|field(p,"id")==parent_id(x)&&field(p,"name")=="스탠드 악세사리")){
                    ids.insert(field(reversed,"id").to_owned());
                }
            }
        }
        if let Some(parent)=parent {
            if field(parent,"name")=="스탠드 악세사리" {
                for reversed in cats.iter().filter(|x|field(x,"name")=="악세사리"&&
                    cats.iter().any(|p|field(p,"id")==parent_id(x)&&field(p,"name")==field(c,"name"))){
                    ids.insert(field(reversed,"id").to_owned());
                }
            }
        }
    }
    ids
}
// Query-only selector: distinct from the empty string (all brands).
pub(crate) const UNASSIGNED_BRAND_FILTER:&str="filter:brand-unassigned";
fn classified<'a>(state:&'a Value,major:&str,minor:&str,brand:&str)->Vec<&'a Value>{
    let ids=category_ids(state,major,minor);
    items(state,"products").iter().filter(|p|{
        !archived_product(p)&&
        (brand.is_empty()||if brand==UNASSIGNED_BRAND_FILTER{
            field(p,"brandId").trim().is_empty()
        }else{field(p,"brandId")==brand})&&
        (major.is_empty()||items(p,"categories").iter().any(|category|
            category.as_str().is_some_and(|c|ids.contains(c))))
    }).collect()
}
fn product_search<'a>(state:&'a Value,query:&str,client:&str,category:&str)
    ->Vec<&'a Value>{
    let terms=query.split_whitespace().filter(|t|!t.is_empty()).collect::<Vec<_>>();
    items(state,"products").iter().filter(|p|{
        active(p)&&
        (category.is_empty()||
            items(p,"categories").iter().any(|c|c.as_str()==Some(category))||
            field(p,"category")==category)&&
        terms.iter().all(|term|{
            let key=search_key(term);
            let brand=items(state,"brands").iter().find(|b|field(b,"id")==field(p,"brandId"));
            let brand_matches=brand.is_some_and(|b|{
                ["name","korean"].iter().any(|f|search_key(field(b,f)).contains(&key))||
                items(b,"aliases").iter().any(|v|v.as_str().is_some_and(|t|search_key(t).contains(&key)))
            });
            search_key(field(p,"name")).contains(&key)||
                search_key(field(p,"subtitle")).contains(&key)||brand_matches||
                items(state,"aliases").iter().any(|a|
                    field(a,"productId")==field(p,"id")&&
                    (a.get("clientId").is_some_and(Value::is_null)||
                     (!client.is_empty()&&field(a,"clientId")==client))&&
                    search_key(field(a,"text")).contains(&key))
        })
    }).collect()
}
fn natural_cmp(a:&str,b:&str)->Ordering{
    // Korean JavaScript Intl.Collator's numeric option is preserved for
    // mixed name prefixes. Hangul UTF8 codepoint order is already syllabic.
    static NUMBER:std::sync::OnceLock<Regex>=std::sync::OnceLock::new();
    let number=NUMBER.get_or_init(||Regex::new(r"\d+|\D+").unwrap());
    let left=number.find_iter(a).map(|v|v.as_str()).collect::<Vec<_>>();
    let right=number.find_iter(b).map(|v|v.as_str()).collect::<Vec<_>>();
    for (x,y) in left.iter().zip(&right){
        let numeric=x.chars().all(|c|c.is_ascii_digit())&&y.chars().all(|c|c.is_ascii_digit());
        let cmp=if numeric{x.parse::<u128>().unwrap_or(0).cmp(&y.parse::<u128>().unwrap_or(0))}
            else{x.cmp(y)};
        if cmp!=Ordering::Equal{return cmp}
    }
    left.len().cmp(&right.len())
}
fn representative_products(state:&Value,raw:&str,client:&str)->Vec<String>{
    representative_products_filtered(state,raw,client,|_|true)
}
fn representative_products_filtered(state:&Value,raw:&str,client:&str,
    selectable:impl Fn(&Value)->bool)->Vec<String>{
    let context=resolution_suggestions::RecommendationContext::new(state,client);
    let categories=context.catalog.category.matching(raw);
    representative_products_prepared(&context,raw,&categories,selectable)
}
fn representative_products_prepared(context:&resolution_suggestions::RecommendationContext<'_>,
    raw:&str,categories:&HashSet<String>,selectable:impl Fn(&Value)->bool)->Vec<String>{
    if categories.is_empty(){return vec![];}
    let mut pool=context.catalog.products.iter()
        .filter(|p|recommendable_product(p.product)&&selectable(p.product)&&!categories.is_disjoint(&p.categories))
        .collect::<Vec<_>>();
    let history=context.history.for_text(raw);
    let count=|p:&Value|history.and_then(|h|h.get(field(p,"id"))).copied().unwrap_or(0);
    pool.sort_by(|a,b|{
        count(b.product).cmp(&count(a.product))
            .then_with(||context.sold.rank(field(b.product,"id")).cmp(&context.sold.rank(field(a.product,"id"))))
            .then_with(||(b.product.get("isDefaultSale")==Some(&Value::Bool(true))).cmp(
                &(a.product.get("isDefaultSale")==Some(&Value::Bool(true)))))
            .then_with(||natural_cmp(field(a.product,"name"),field(b.product,"name")))
    });
    pool.iter().take(3).map(|p|field(p.product,"id").to_owned()).collect()
}
// Request-local lookup over the same authoritative product rows. Preserve
// source order even for repeated IDs, so each original predicate still finds
// the same first eligible row. No cached product or membership decisions.
struct ProductIdLookup<'a>{
    by_id:HashMap<&'a str,Vec<&'a Value>>,
}
impl<'a> ProductIdLookup<'a>{
    fn new(state:&'a Value)->Self{
        let mut by_id=HashMap::<&str,Vec<&Value>>::new();
        for product in items(state,"products"){
            by_id.entry(field(product,"id")).or_default().push(product);
        }
        Self{by_id}
    }
    fn find(&self,id:&str,predicate:impl Fn(&Value)->bool)->Option<&'a Value>{
        self.by_id.get(id)?.iter().copied().find(|p|predicate(p))
    }
}
fn suggest_group(state:&Value, candidate_ids:&[Value])->Value{
    suggest_group_prepared(state,candidate_ids,&ProductIdLookup::new(state))
}
fn suggest_group_prepared(state:&Value,candidate_ids:&[Value],products:&ProductIdLookup<'_>)->Value{
    let mut unique=Vec::<String>::new();
    for id in candidate_ids.iter().filter_map(Value::as_str){
        if !unique.iter().any(|x|x==id){unique.push(id.to_owned())}
    }
    if unique.len()<2{return Value::Null}
    if unique.iter().any(|id|products.find(id,active).is_none()){
        return Value::Null
    }
    let Some(groups)=state.get("settings").and_then(|s|s.get("colorGuidanceGroups"))
        .and_then(Value::as_object)else{return Value::Null};
    let matching=groups.iter().filter(|(_,group)|{
        let members=items(group,"productIds");
        let rep=field(group,"representativeProductId");
        !rep.is_empty() && unique.iter().all(|id|members.iter().any(|m|m.as_str()==Some(id)))&&
            unique.iter().any(|id|id==rep)
    }).collect::<Vec<_>>();
    if matching.len()!=1{return Value::Null}
    let (group_id,group)=matching[0];
    let members=items(group,"productIds");
    let rep=field(group,"representativeProductId");
    if members.len()<2 || members.iter().filter_map(Value::as_str).collect::<HashSet<_>>().len()!=members.len() ||
        !members.iter().any(|m|m.as_str()==Some(rep)) {return Value::Null}
    for id in members.iter().filter_map(Value::as_str){
        if products.find(id,|p|selectable_product(p)&&items(p,"variants").len()==1).is_none(){return Value::Null}
    }
    let Some(product)=products.find(rep,recommendable_product)else{return Value::Null};
    json!({"groupId":group_id,"productId":rep,"productName":field(product,"name")})
}
// One native read for the review card. Broad category requests and model
// resolution remain distinct evidence paths; no automatic product assignment.
fn review_recommendations(state:&Value,payload:&Value)->Value{
    let client=field(payload,"clientId");
    review_recommendations_with_evidence(state,payload,
        bando_data_access::recommendation_evidence::RecommendationEvidence::from_state(state,client))
}
pub(crate) fn review_recommendations_with_evidence(state:&Value,payload:&Value,
    evidence:bando_data_access::recommendation_evidence::RecommendationEvidence)->Value{
    let client=field(payload,"clientId");
    let context=resolution_suggestions::RecommendationContext::with_evidence(state,evidence);
    let products=ProductIdLookup::new(state);
    if let Some(requests)=payload.get("requests").and_then(Value::as_array){
        return json!(requests.iter().map(|request|review_recommendation_prepared(state,request,&context,client,&products)).collect::<Vec<_>>());
    }
    review_recommendation_prepared(state,payload,&context,client,&products)
}
fn review_recommendation_prepared(state:&Value,payload:&Value,
    context:&resolution_suggestions::RecommendationContext<'_>,client:&str,products:&ProductIdLookup<'_>)->Value{
    let raw=field(payload,"text");
    let kind=field(payload,"kind");
    if !matches!(kind,"MODEL"|"MODEL_CHOICE"|"ALIAS_CONFLICT"|"CATEGORY_CONFLICT"){
        return json!([]);
    }
    use bando_data_access::product_text_evidence::ProductTextEvidence;
    let reused=ProductTextEvidence::from_wire(&payload["textEvidence"],raw,&state["revision"]);
    let recognition=&payload["recognitionContext"];
    let current_client=field(recognition,"clientId")==client;
    let fresh=reused.is_some()&&current_client&&recognition["catalogRevision"]==state["revision"];
    let evidence=reused.unwrap_or_else(||ProductTextEvidence::new(raw,&context.catalog.category));
    let refreshed=if payload["refreshRecognition"]==true&&!fresh{
        Some(context.catalog.match_text(raw,client))
    }else{None};
    let candidate_ids=refreshed.as_ref().map(|v|items(&v["match"],"productIds"))
        .unwrap_or_else(||items(payload,"candidateIds"));
    let match_kind=refreshed.as_ref().map(|v|field(&v["match"],"kind"))
        .unwrap_or_else(||field(payload,"matchKind"));
    let color=refreshed.as_ref().map(|v|field(v,"color"))
        .or_else(||payload.get("color").and_then(Value::as_str));
    let kind=if refreshed.is_some(){match match_kind{
        "CONFLICT"=>"ALIAS_CONFLICT","CATEGORY_CONFLICT"=>"CATEGORY_CONFLICT",
        "CATEGORY"=>"MODEL_CHOICE",_=>"MODEL"
    }}else{kind};
    let broad=kind=="MODEL_CHOICE" && candidate_ids.is_empty()
        && evidence.codes.is_empty() && evidence.generic;
    // Exclude non-selectable records before ranking/capping, not after.
    let selectable=|p:&Value|{
        let variants=items(p,"variants");
        variants.len()==1 && p["requiresOption"]!=true && !field(&variants[0],"id").is_empty()
    };
    let mut ids=if broad {representative_products_prepared(context,raw,&evidence.categories,selectable)}
        else {resolution_suggestions::candidates_prepared(context,raw,&evidence,selectable,
            candidate_ids,color,matches!(match_kind,"CONFLICT"|"CATEGORY_CONFLICT"))};
    // A designated representative is a separate, explicit catalog rule,
    // not a popularity bonus. Never override an explicitly stated color or
    // a model/category/alias conflict using the group default.
    let group=if kind=="MODEL_CHOICE" &&
        matches!(color.unwrap_or(""),""|"색상 미표기"|"단일") {
        suggest_group_prepared(state,candidate_ids,products)
    }else{Value::Null};
    let representative=field(&group,"productId");
    if !representative.is_empty() && products.find(representative,|p|recommendable_product(p) && selectable(p)).is_some(){
        ids.retain(|id|id!=representative);
        ids.insert(0,representative.to_owned());
        ids.truncate(8);
    }
    json!(ids.iter().filter_map(|id|{
        let p=products.find(id,recommendable_product)?;
        let variants=items(p,"variants");
        if variants.len()!=1 || p["requiresOption"]==true ||
            field(&variants[0],"id").is_empty(){return None;}
        let mut row=json!({"productId":id,"variantId":field(&variants[0],"id"),
            "name":field(p,"name"),"color":field(&variants[0],"color")});
        if id==representative{
            row["representativeGroupId"]=group["groupId"].clone();
        }
        Some(row)
    }).collect::<Vec<_>>())
}
fn valid_official(link:&str)->Option<(String,String)>{
    let url=Url::parse(link).ok()?;
    let host=url.host_str()?;
    if url.scheme()!="https"||!["bandostand.com","www.bandostand.com",
        "bandomall.co.kr","www.bandomall.co.kr"].contains(&host)||
        !url.username().is_empty()||url.password().is_some()||url.port().is_some(){
        return None
    }
    let segments=url.path_segments()?.filter(|s|!s.is_empty()).collect::<Vec<_>>();
    let number=if url.path()=="/product/detail.html"{
        let ids=url.query_pairs().filter(|(k,_)|k=="product_no")
            .map(|(_,v)|v.into_owned()).collect::<Vec<_>>();
        if ids.len()!=1{return None}
        ids[0].clone()
    }else{
        if segments.len()<3||segments[0]!="product"||segments[1]=="detail.html"{return None}
        segments[2].to_owned()
    };
    if number.is_empty()||!number.chars().all(|c|c.is_ascii_digit()){return None}
    Some((host.trim_start_matches("www.").to_owned(),number))
}
fn official_links(report:&Value)->Value{
    let mut seen=HashSet::new();
    let mut links=Vec::<Value>::new();
    for p in items(report,"products"){
        let id=field(p,"siteId");
        let name=field(p,"name").trim();
        if id.is_empty()||name.is_empty(){continue}
        let first=items(p,"variants").iter().filter_map(|v|{
            let link=field(v,"url").trim();
            valid_official(link).map(|(host,number)|(link.to_owned(),host,number))
        }).next();
        let Some((link,host,number))=first else{continue};
        if number!=id{continue}
        if !seen.insert(format!("{host}|{number}")){continue}
        links.push(json!({"name":name,"url":link}));
    }
    // URL and duplicate decisions are native. The UI applies the same
    // Korean locale ordering as the original TS display, without changing
    // which official products are included.
    json!(links)
}
fn filtered_product_search<'a>(state: &'a Value,payload:&Value)->Vec<&'a Value>{
    let major=field(payload,"major");
    let brand=field(payload,"brand");
    let permitted=if major.is_empty()&&brand.is_empty(){None}
        else{Some(classified(state,major,"",brand).into_iter()
            .map(|p|field(p,"id").to_owned()).collect::<HashSet<_>>())};
    product_search(state,field(payload,"query"),
        field(payload,"clientId"),field(payload,"category"))
        .into_iter().filter(|p|
            permitted.as_ref().is_none_or(|set|set.contains(field(p,"id"))) &&
            (payload.get("excludeDemo")!=Some(&Value::Bool(true)) ||
             registered_product(p)))
        .collect()
}
pub(crate) fn execute(operation:&str,payload:&Value)->Result<Value,String>{
    let state=payload.get("state").unwrap_or(&Value::Null);
    let result=match operation{
        "client_candidates"=>client_search(state,payload),
        "classified_products"=>ids(classified(state,field(payload,"category"),
            field(payload,"minor"),field(payload,"brand")).into_iter()),
        "category_ids"=>json!(category_ids(state,field(payload,"category"),
            field(payload,"minor")).into_iter().collect::<Vec<_>>()),
        "management_products"=>{
            let category=field(payload,"category");
            let brand=field(payload,"brand");
            let query=no_whitespace(field(payload,"query"));
            let missing=payload.get("missing")==Some(&Value::Bool(true));
            let tiers=if missing{bando_data_access::price_tiers::registered(&state["settings"])}else{Vec::new()};
            let channel=payload["salesChannelFilter"].as_str();
            let root_group=bando_data_access::catalog_roots(state).iter()
                .find(|r|field(r,"id")==category).and_then(|r|field(r,"id").strip_prefix("catalog-root:"))
                .map(str::to_owned);
            let permitted=classified(state,if root_group.is_some(){""}else{category},"",brand).into_iter()
                .filter(|p|root_group.as_ref().is_none_or(|key|bando_data_access::product_catalog_key(p)==key.as_str()))
                .map(|p|field(p,"id").to_owned()).collect::<HashSet<_>>();
            ids(items(state,"products").iter().filter(|p|{
                registered_product(p) &&
                permitted.contains(field(p,"id")) &&
                channel.is_none_or(|id|if id.is_empty(){items(p,"salesChannelIds").is_empty()}
                    else{items(p,"salesChannelIds").iter().any(|v|v.as_str()==Some(id))}) &&
                no_whitespace(&format!("{} {}",field(p,"name"),field(p,"subtitle")))
                    .contains(&query) &&
                (!missing || items(p,"variants").iter().any(|v|
                    tiers.iter().any(|(k,_)|
                        v.get(*k).is_none_or(|price|price.is_null() ||
                            price.as_i64()==Some(0)))))
            }))
        }
        "search_products"=>ids(filtered_product_search(state,payload).into_iter()),
        "search_products_with_urls"=>{
            let candidates=filtered_product_search(state,payload);
            json!({
                "ids": ids(candidates.iter().copied()),
                "detailLinkIds": ids(candidates.iter().copied().filter(|p|
                    items(p,"variants").first().is_some_and(|v|
                        super::product_url_ok(field(v,"url"))))),
            })
        }
        "representative_products"=>json!(representative_products(state,
            field(payload,"text"),field(payload,"clientId"))),
        "resolution_product_candidates"=>json!(resolution_suggestions::candidates(
            state,field(payload,"text"),field(payload,"clientId"))),
        "suggest_group_representative"=>suggest_group(state,items(payload,"candidateIds")),
        "review_product_recommendations"=>review_recommendations(state,payload),
        "official_links"=>official_links(payload.get("report").unwrap_or(&Value::Null)),
        _=>return Err(format!("지원하지 않는 조회 업무입니다: {operation}")),
    };
    Ok(result)
}
#[cfg(test)]
mod tests{
    #[test]
    fn brand_filter_distinguishes_all_unassigned_and_registered(){
        let state=serde_json::json!({"products":[
            {"id":"null","name":"Stand","brandId":null,"categories":["c"]},
            {"id":"absent","name":"Stand","categories":["c"]},
            {"id":"empty","name":"Other","brandId":""},
            {"id":"assigned","name":"Stand","brandId":"b","categories":["c"]},
            {"id":"archived","name":"Stand","brandId":null,"deletedAt":"old"},
            {"id":"demo","name":"Stand","brandId":null,"catalog":"DEMO"}
        ],"brands":[{"id":"b","name":"BANDO"}],"categories":[{"id":"c","name":"Stand"}]});
        let query=|brand:&str,search:&str|super::execute("management_products",
            &serde_json::json!({"state":state,"brand":brand,"query":search})).unwrap();
        assert_eq!(query("",""),serde_json::json!(["null","absent","empty","assigned"]));
        assert_eq!(query(super::UNASSIGNED_BRAND_FILTER,""),serde_json::json!(["null","absent","empty"]));
        assert_eq!(query(super::UNASSIGNED_BRAND_FILTER,"Stand"),serde_json::json!(["null","absent"]));
        assert_eq!(query("b",""),serde_json::json!(["assigned"]));
    }

    use super::*;
    #[test]
    fn product_id_lookup_keeps_original_predicate_and_row_order(){
        let state=json!({"products":[
            {"id":"p","name":"retired","deletedAt":"2026-01-01","variants":[{"id":"old"}]},
            {"id":"p","name":"out","saleStatus":"품절","variants":[{"id":"out"}]},
            {"id":"p","name":"first eligible","variants":[{"id":"v1"}]},
            {"id":"p","name":"second eligible","variants":[{"id":"v2"}]},
            {"id":"q","name":"other","variants":[{"id":"v3"}]}
        ]});
        let lookup=ProductIdLookup::new(&state);
        let predicates:[fn(&Value)->bool;3]=[active,selectable_product,recommendable_product];
        for id in ["p","q","missing",""]{
            for predicate in predicates{
                assert_eq!(lookup.find(id,predicate),
                    items(&state,"products").iter().find(|p|field(p,"id")==id&&predicate(p)));
            }
        }
    }
    #[test]
    fn review_group_representative_uses_designation_not_popularity(){
        let mut state=json!({"products":[
            {"id":"a","name":"BD 709 / 보면대","saleStatus":"판매중","variants":[{"id":"v1","color":"Black"}]},
            {"id":"b","name":"BD 709 / 보면대","saleStatus":"판매중","variants":[{"id":"v2","color":"White"}]},
            {"id":"c","name":"BD 709 / 보면대","saleStatus":"판매중","variants":[{"id":"v3","color":"Brown"}]}
        ],"settings":{"colorGuidanceGroups":{"g":{"productIds":["a","b"],"representativeProductId":"b"}}}});
        let run=|state:&Value,kind:&str,color:&str,candidates:Value|execute("review_product_recommendations",
            &json!({"state":state,"kind":kind,"text":"BD 709 보면대 3개","color":color,"candidateIds":candidates})).unwrap();
        let result=run(&state,"MODEL_CHOICE","",json!(["a","b"]));
        assert_eq!(result[0]["productId"],"b");
        assert_eq!(result[0]["representativeGroupId"],"g");
        assert_eq!(result.as_array().unwrap().iter().filter(|p|p["productId"]=="b").count(),1);
        for (kind,color,ids) in [
            ("MODEL_CHOICE","Black",json!(["a","b"])),
            ("ALIAS_CONFLICT","",json!(["a","b"])),
            ("MODEL_CHOICE","",json!(["a","c"])),
            ("MODEL_CHOICE","",json!(["a"]))
        ]{
            assert!(run(&state,kind,color,ids).as_array().unwrap().iter()
                .all(|row|row.get("representativeGroupId").is_none()));
        }
        state["products"][1]["saleStatus"]=json!("품절");
        let result=run(&state,"MODEL_CHOICE","",json!(["a","b"]));
        assert!(result.as_array().unwrap().iter().all(|row|row["productId"]!="b" &&
            row.get("representativeGroupId").is_none()));
    }
    #[test]
    fn stale_conflict_candidates_are_not_authority_for_current_catalog(){
        let state=json!({"revision":18,"products":[
            {"id":"old","name":"ZZ-111","variants":[{"id":"v1","color":"Black"}]},
            {"id":"current","name":"X100","variants":[{"id":"v2","color":"White"}]},
            {"id":"out","name":"X100","saleStatus":"품절","variants":[{"id":"v3","color":"White"}]}
        ]});
        let result=execute("review_product_recommendations",&json!({"state":state,
            "kind":"ALIAS_CONFLICT","matchKind":"CONFLICT","text":"X100",
            "clientId":"new","recognitionContext":{"catalogRevision":17,"clientId":"old"},
            "candidateIds":["old"],"color":"Black","refreshRecognition":true})).unwrap();
        assert_eq!(result[0]["productId"],"current");
        assert!(result.as_array().unwrap().iter().all(|p|p["productId"]!="old"&&p["productId"]!="out"));
    }
    #[test]
    fn stale_recommendation_recognition_ignores_unregistered_catalog_evidence(){
        let mut state=json!({"revision":18,"categories":[{"id":"c","name":"기타 스탠드"}],
            "products":[{"id":"live","name":"X100","categories":["c"],"variants":[{"id":"v1","color":"Black"}]}]});
        let raw="X100 기타 스탠드";
        let run=|state:&Value|execute("review_product_recommendations",&json!({
            "state":state,"kind":"MODEL","text":raw,"refreshRecognition":true,
            "recognitionContext":{"catalogRevision":17,"clientId":""}
        })).unwrap();
        let expected=run(&state);
        assert_eq!(expected[0]["productId"],"live");
        let clean=bando_data_access::CatalogIndex::for_registered_products(&state).match_text(raw,"");
        for (id,field,value) in [
            ("demo","catalog",json!("DEMO")),
            ("retired","deletedAt",json!("2026-11-30")),
            ("merged","supersededBy",json!("live")),
            ("demo-variant","variants",json!([{"id":"v","color":"White","source":"DEMO"}]))
        ]{
            let mut excluded=json!({"id":id,"name":"X100","categories":["c"],"variants":[{"id":"v","color":"White"}]});
            excluded[field]=value;
            state["products"].as_array_mut().unwrap().push(excluded);
        }
        let index=bando_data_access::CatalogIndex::for_registered_products(&state);
        assert_eq!(index.match_text(raw,""),clean);
        assert_eq!(index.products.len(),1);
        assert_eq!(run(&state),expected);
    }
    #[test]
    fn review_text_evidence_is_reused_only_for_current_catalog_and_source(){
        let mut state=json!({"revision":17,"categories":[{"id":"c","name":"신규 분류"}],
            "products":[{"id":"a","name":"X100","categories":["c"],"variants":[{"id":"v1"}]}]});
        let raw="신규 분류 3개";
        let category=bando_data_access::category_evidence::CategoryEvidence::new(&state);
        let evidence=bando_data_access::product_text_evidence::ProductTextEvidence::new(raw,&category).wire(raw,&state["revision"]);
        let run=|state:&Value,raw:&str,evidence:&Value|execute("review_product_recommendations",
            &json!({"state":state,"kind":"MODEL_CHOICE","text":raw,"textEvidence":evidence})).unwrap();
        assert_eq!(run(&state,raw,&evidence),run(&state,raw,&Value::Null));
        assert!(run(&state,"무관 표현",&evidence).as_array().unwrap().is_empty());
        state["revision"]=json!(18);
        state["categories"][0]["name"]=json!("새 이름");
        assert!(run(&state,raw,&evidence).as_array().unwrap().is_empty());
        assert_eq!(run(&state,"새 이름 3개",&evidence)[0]["productId"],"a");
    }
    #[test]
    fn batch_review_reuses_prepared_catalog_and_keeps_request_identity(){
        let state=json!({"categories":[{"id":"c","name":"신규 분류"}],"products":[
            {"id":"a","name":"X100","categories":["c"],"variants":[{"id":"v1"}]},
            {"id":"b","name":"Y200","variants":[{"id":"v2"}]},
            {"id":"out","name":"Z300","saleStatus":"품절","variants":[{"id":"v3"}]}
        ]});
        let requests=json!([
            {"kind":"MODEL_CHOICE","text":"신규 분류 3개"},
            {"kind":"ALIAS_CONFLICT","text":"미등록 별칭","matchKind":"CONFLICT","candidateIds":["b","out"]},
            {"kind":"MODEL","text":"무관 표현","candidateIds":["b"]}
        ]);
        let batch=execute("review_product_recommendations",&json!({"state":state,"requests":requests})).unwrap();
        assert_eq!(batch[0][0]["productId"],"a");
        assert_eq!(batch[1][0]["productId"],"b");
        assert_eq!(batch[1].as_array().unwrap().len(),1);
        assert_eq!(batch[2],json!([]));
        for (i,request) in requests.as_array().unwrap().iter().enumerate(){
            let mut single=request.clone();
            single["state"]=state.clone();
            assert_eq!(batch[i],execute("review_product_recommendations",&single).unwrap());
        }
    }
    #[test]
    fn category_recommendations_follow_live_ids_and_rename(){
        let mut state=json!({"categories":[{"id":"root","name":"새로운 악기"},
            {"id":"leaf","name":"전자 악기","parentId":"root"},
            {"id":"other","name":"기타 분류"}],
            "products":[
                {"id":"valid","name":"X100","categories":["leaf"],"saleStatus":"판매중","variants":[{"id":"v"}]},
                {"id":"wrong","name":"전자 악기","categories":["other"],"saleStatus":"판매중","variants":[{"id":"w"}]},
                {"id":"out","name":"X200","categories":["leaf"],"saleStatus":"품절","variants":[{"id":"o"}]}
            ]});
        let query=|state:&Value,raw:&str|execute("review_product_recommendations",
            &json!({"state":state,"text":raw,"kind":"MODEL_CHOICE"})).unwrap();
        assert_eq!(query(&state,"전자 악기 3개")[0]["productId"],"valid");
        assert_eq!(query(&state,"새로운 악기 3개").as_array().unwrap().len(),1);
        state["categories"][1]["name"]=json!("새 이름");
        assert_eq!(query(&state,"새 이름 3개")[0]["productId"],"valid");
        assert!(query(&state,"전자 악기 3개").as_array().unwrap().is_empty());
    }
    #[test]
    fn review_recommendations_are_sale_eligible_and_selectable(){
        let state=json!({"categories":[{"id":"music","name":"보면대"}],"products":[
            {"id":"option1","name":"BD 701 / 보면대","categories":["music"],"saleStatus":"판매중","requiresOption":true,"variants":[{"id":"o1"}]},
            {"id":"option2","name":"BD 702 / 보면대","categories":["music"],"saleStatus":"판매중","requiresOption":true,"variants":[{"id":"o2"}]},
            {"id":"option3","name":"BD 703 / 보면대","categories":["music"],"saleStatus":"판매중","requiresOption":true,"variants":[{"id":"o3"}]},
            {"id":"selling","name":"BD 709 / 보면대","categories":["music"],"saleStatus":"판매중","variants":[{"id":"v1","color":"Black"}]},
            {"id":"out","name":"BD 708 / 보면대","categories":["music"],"saleStatus":"품절","variants":[{"id":"v2"}]},
            {"id":"option","name":"BD 707 / 보면대","categories":["music"],"saleStatus":"판매중","requiresOption":true,"variants":[{"id":"v3"}]}
        ]});
        let run=|kind:&str,raw:&str|execute("review_product_recommendations",
            &json!({"state":state,"kind":kind,"text":raw})).unwrap();
        assert_eq!(run("MODEL_CHOICE","보면대 3개"),
            json!([{"productId":"selling","variantId":"v1","name":"BD 709 / 보면대","color":"Black"}]));
        assert_eq!(run("MODEL","BD 709 보면대 3개")[0]["productId"],"selling");
        assert_eq!(run("MODEL_CONFIRM","보면대 3개"),json!([]));
        assert_eq!(run("MODEL_CHOICE","마이크 가방 3개"),json!([]));
    }
    #[test]
    fn recommendations_only_include_selling_registered_products(){
        let mut state=json!({"categories":[{"id":"music","name":"보면대"}],"products":[
            {"id":"selling","name":"BD 709 / 보면대","categories":["music"],"active":true,"saleStatus":"판매중","variants":[{"id":"v1","source":"OFFICIAL"}]},
            {"id":"sold-out","name":"BD 709 / 보면대","categories":["music"],"active":true,"saleStatus":"품절","variants":[{"id":"v2","source":"OFFICIAL"}]},
            {"id":"preparing","name":"BD 709 / 보면대","categories":["music"],"active":true,"saleStatus":"판매준비중","variants":[{"id":"v3","source":"OFFICIAL"}]},
            {"id":"stopped","name":"BD 709 / 보면대","categories":["music"],"active":true,"saleStatus":"판매중지","variants":[{"id":"v4","source":"OFFICIAL"}]},
            {"id":"inactive","name":"BD 709 / 보면대","categories":["music"],"active":false,"saleStatus":"판매중"},
            {"id":"archived","name":"BD 709 / 보면대","categories":["music"],"saleStatus":"판매중","deletedAt":"old"},
            {"id":"superseded","name":"BD 709 / 보면대","categories":["music"],"saleStatus":"판매중","supersededBy":"selling"},
            {"id":"demo","name":"BD 709 / 보면대","categories":["music"],"saleStatus":"판매중","catalog":"DEMO"},
            {"id":"demo-variant","name":"BD 709 / 보면대","categories":["music"],"saleStatus":"판매중","variants":[{"source":"DEMO"}]}
        ],"settings":{"colorGuidanceGroups":{"g":{"productIds":["selling","sold-out"],"representativeProductId":"sold-out"}}}});
        assert_eq!(representative_products(&state,"보면대",""),vec!["selling"]);
        assert_eq!(resolution_suggestions::candidates(&state,"BD 709 보면대",""),vec!["selling"]);
        let ids=[json!("selling"),json!("sold-out")];
        assert!(suggest_group(&state,&ids).is_null());
        state["settings"]["colorGuidanceGroups"]["g"]["representativeProductId"]=json!("selling");
        assert_eq!(suggest_group(&state,&ids)["productId"],"selling");
        let management=execute("management_products",&json!({"state":state})).unwrap();
        assert_eq!(management,json!(["selling","sold-out","preparing","stopped","inactive"]));
        for status in ["","SELLING","판매 표시","판매중"] {
            assert!(recommendable_product(&json!({"active":true,"saleStatus":status})));
        }
        for status in ["품절","판매준비중","등록 대기","판매중지","unknown"] {
            assert!(!recommendable_product(&json!({"active":true,"saleStatus":status})));
        }
        state["products"][0]["saleStatus"]=json!("품절");
        assert!(representative_products(&state,"보면대","").is_empty());
        assert!(resolution_suggestions::candidates(&state,"BD 709 보면대","").is_empty());
        assert!(suggest_group(&state,&ids).is_null());
    }
    #[test]
    fn customers_are_filtered_without_touching_historical_orders(){
        let state=json!({"clients":[{"id":"a","name":"반도 악기","address":"서울"},
            {"id":"b","name":"다른 곳","deletedAt":"2025-01-01"}]});
        let result=client_search(&state,&json!({"query":"반도","raw":"반도 악기 주문"}));
        assert_eq!(result["ids"],json!(["a"]));
        assert_eq!(result["suggestedIds"],json!(["a"]));
    }
}

#[cfg(test)]
mod search_link_projection_tests {
    use super::*;
    #[test]
    fn detailed_search_preserves_order_and_uses_catalog_url_validator() {
        let state=json!({"products":[
            {"id":"p1","name":"보면대 709","variants":[{"url":"https://www.bandostand.com/product/709"}]},
            {"id":"p2","name":"보면대 708","variants":[{"url":"https://untrusted.example/product/708"}]},
            {"id":"p3","name":"보면대 707","variants":[{"url":"http://www.bandostand.com/product/707"}]}
        ]});
        let payload=json!({"state":state,"query":"보면대","excludeDemo":true});
        let original=execute("search_products",&payload).unwrap();
        let detail=execute("search_products_with_urls",&payload).unwrap();
        assert_eq!(detail["ids"],original);
        assert_eq!(detail["detailLinkIds"],json!(["p1","p2"]));
    }
}
