//! Source-scoped *inputs* to the native pricing and freight rules.
//! This records dependency values only. No monetary calculation occurs here.
//! Unrelated client/product/shipping edits must not invalidate an old quote.

use serde_json::{json,Value};
use std::collections::{BTreeMap,BTreeSet};

pub(crate) const SCHEMA_VERSION:u64=6;

fn value<'a>(row:&'a Value,key:&str)->&'a Value{
    row.get(key).unwrap_or(&Value::Null)
}
fn text<'a>(row:&'a Value,key:&str)->&'a str{
    row.get(key).and_then(Value::as_str).unwrap_or("")
}
fn list<'a>(row:&'a Value,key:&str)->&'a [Value]{
    row.get(key).and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[])
}
fn rule_inputs(rule:&Value)->Value{
    json!({
        "version":value(rule,"version"),"fees":value(rule,"fees"),
        "perItem":value(rule,"perItem"),
        "maxBundle":value(rule,"maxBundle"),
        "maxConfirmed":value(rule,"maxConfirmed"),"dispatchLocationId":value(rule,"dispatchLocationId")
    })
}
/// Retain only the minimal rows used to compute the native quote basis.
/// These are from the quoted Rust Order, not a pre-client OCR projection.
/// Never store the recipient name, address, phone or full product master here.
pub fn order_inputs(order:&Value)->Value{
    json!({"recipients":list(order,"recipients").iter().map(|row|json!({
        "dispatchOrigin":value(row,"dispatchOrigin"),"dispatchOriginSource":value(row,"dispatchOriginSource"),
        "items":list(row,"items").iter().map(|item|{
            let mut input=json!({
                "productId":value(item,"productId"),
                "variantId":value(item,"variantId"),
                "manualUnitPrice":value(item,"manualUnitPrice"),
                "origin":value(item,"origin"),
                "quantity":value(item,"quantity")
            });
            // Preserve the existing price-input shape for resolved items
            // and unused worksheet slots. Only unresolved named items need
            // the presence of a name for the attribution recheck.
            if text(item,"productId").is_empty()&&!text(item,"name").trim().is_empty(){
                input["name"]=value(item,"name").clone();
            }
            input
        }).collect::<Vec<_>>()
    })).collect::<Vec<_>>()})
}
/// Catalog dependency projection for the selected dealer, actual line variants
/// and the shipment combinations used by THIS draft. The client's contact
/// information, other products, other customers and unrelated freight groups
/// never enter this state signature.
pub fn snapshot(state:&Value,client:&Value,order:&Value)->Value{
    let mut resolved=order.clone();
    let decision=crate::gateway::rules::resolve_reception_sales_channel(state,&mut resolved,client)
        .unwrap_or(Value::Null);
    let order=&resolved;
    // Track the exact selected policy and catalog slot for v2 price
    // dependencies, without calculating money in the UI.
    let current=list(value(state,"settings"),"salesChannels").iter().find(|channel|
        !text(order,"salesChannelId").is_empty()&&text(channel,"id")==text(order,"salesChannelId")&&
        channel["policy"]["version"].as_u64()==Some(crate::gateway::rules::sales_channel_policy::CURRENT_VERSION));
    let policy=current.map(|c|&c["policy"]);
    let pricing=policy.map(|p|&p["pricing"]).unwrap_or(&Value::Null);
    let registered=pricing["kind"]=="REGISTERED_TIER";
    let b2b=policy.is_some_and(|p|p["transactionType"]=="B2B");
    let registered_tier=text(pricing,"tierId");
    let tier=if pricing=="RETAIL_PRICE"{"retail"}
        else if registered{
            crate::gateway::rules::effective_registered_reception_price_tier(registered_tier,b2b,
                &state["settings"],client)
        }else{text(client,"tier")};
    let special=tier=="special"||(registered&&crate::gateway::rules::registered_reception_uses_client_special_prices(
        b2b,pricing["respectClientSpecialPrices"].as_bool(),client));
    let products=list(state,"products");
    let shipping=value(state,"shipping");
    let mut used=BTreeMap::<String,BTreeSet<String>>::new();
    let mut combination_keys=BTreeSet::<String>::new();
    let mut product_origins=BTreeMap::<String,BTreeSet<String>>::new();
    let mut catalog_priced=BTreeSet::<(String,String)>::new();
    for recipient in list(order,"recipients"){
        let mut by_origin=BTreeMap::<&str,BTreeMap<String,i64>>::new();
        for item in list(recipient,"items"){
            let pid=text(item,"productId");
            let vid=text(item,"variantId");
            if pid.is_empty()||vid.is_empty(){continue;}
            used.entry(pid.to_owned()).or_default().insert(vid.to_owned());
            if !matches!(crate::gateway::rules::manual_amount(value(item,"manualUnitPrice")),Ok(Some(_))){
                catalog_priced.insert((pid.into(),vid.into()));
            }
            let origin=text(item,"origin");
            if origin.is_empty(){continue;}
            product_origins.entry(pid.to_owned()).or_default().insert(origin.to_owned());
            let count=item.get("quantity").and_then(Value::as_i64).unwrap_or(0);
            let total=by_origin.entry(origin).or_default().entry(format!("{pid}@{vid}")).or_default();
            *total=total.saturating_add(count);
        }
        for (origin,grouped) in by_origin{
            combination_keys.insert(format!("{}|{}",origin,grouped.iter()
                .map(|(key,count)|format!("{key}:{count}")).collect::<Vec<_>>().join("|")));
        }
    }
    let mut chosen_groups=BTreeSet::<String>::new();
    let mut chosen_products=Vec::new();
    for (pid,variants) in used {
        let product=products.iter().find(|p|text(p,"id")==pid);
        let origin=product.map(|p|value(p,"origin")).unwrap_or(&Value::Null);
        let mut origins=product_origins.remove(&pid).unwrap_or_default();
        if origins.is_empty(){origins.insert(origin.as_str().unwrap_or("").to_owned());}
        let assignments=origins.iter().map(|location|{
            let group=product.map(|p|bando_data_access::shipping_group_id_at(p,shipping,location)).unwrap_or("");
            if !group.is_empty(){chosen_groups.insert(group.to_owned());}
            (location.clone(),json!(group))
        }).collect::<serde_json::Map<String,Value>>();
        let mut priced_variants=Vec::new();
        for vid in variants {
            let variant=product.and_then(|p|list(p,"variants").iter()
                .find(|v|text(v,"id")==vid));
            // Mixed manual/automatic lines sharing one variant must still
            // invalidate on changes to the catalog-priced line.
            let manual=!catalog_priced.contains(&(pid.clone(),vid.clone()));
            let aliases=variant.map(|v|value(v,"legacyIds")).unwrap_or(&Value::Null);
            let override_prices=if special && !manual {
                let mut map=serde_json::Map::new();
                map.insert(vid.clone(),value(value(client,"overrides"),&vid).clone());
                for legacy in aliases.as_array().into_iter().flatten(){
                    if let Some(legacy)=legacy.as_str(){
                        map.insert(legacy.into(),
                            value(value(client,"overrides"),legacy).clone());
                    }
                }
                Value::Object(map)
            }else{Value::Null};
            priced_variants.push(json!({
                "variantId":vid,"manual":manual,
                "tierPrice":if manual{Value::Null}else{
                    variant.map(|v|value(v,tier).clone()).unwrap_or(Value::Null)
                },
                "wholesaleFallback":if tier=="special" && !manual {
                    variant.map(|v|value(v,"wholesale").clone()).unwrap_or(Value::Null)
                }else{Value::Null},
                "legacyIds":if (tier=="special"||registered&&special) && !manual {aliases.clone()}
                    else{Value::Null},
                "overrides":override_prices
            }));
        }
        let has_standalone_location=assignments.iter().any(|(location,id)|!list(shipping,"groups").iter().any(|record|
            !text(record,"id").is_empty() && Some(text(record,"id"))==id.as_str() &&
            record.get("deletedAt").is_none_or(Value::is_null)&&
            bando_data_access::shipping_group_origin(record)==if location.is_empty(){"FACTORY"}else{location.as_str()}
        ));
        let standalone_rule=if has_standalone_location||origin.as_str().is_none_or(str::is_empty){
            value(value(shipping,"productRules"),&pid)
        }else{&Value::Null};
        chosen_products.push(json!({
            "id":pid,"origin":origin,"shippingGroupIdsByDispatchLocation":assignments,
            "productRule":rule_inputs(standalone_rule),
            "variants":priced_variants
        }));
    }
    let mut relevant_groups=Vec::new();
    for group_id in chosen_groups{
        let group=list(shipping,"groups").iter()
            .find(|g|text(g,"id")==group_id);
        relevant_groups.push(json!({
            "id":group_id,
            "deletedAt":group.map(|g|value(g,"deletedAt")).unwrap_or(&Value::Null),
            "dispatchLocationId":group.map(|g|value(g,"dispatchLocationId")).unwrap_or(&Value::Null),
            "current":rule_inputs(group.map(|g|value(g,"current")).unwrap_or(&Value::Null))
        }));
    }
    let dispatch_bases=combination_keys.iter().filter_map(|key|key.split_once('|').map(|(origin,_)|origin))
        .filter_map(|origin|{
            let basis=bando_data_access::dispatch_basis(shipping,origin);
            (basis!=1||shipping["dispatchBases"][origin]["restoredVersions"].as_object().is_some_and(|m|!m.is_empty()))
                .then(||(origin.to_owned(),json!(basis)))
        }).collect::<serde_json::Map<_,_>>();
    let combinations=list(shipping,"combinations").iter()
        .filter(|row|combination_keys.contains(text(row,"key")))
        .map(|row|json!({
            "id":value(row,"id"),"key":value(row,"key"),
            "active":value(row,"active"),"epoch":value(row,"epoch"),
            "versions":value(row,"versions"),"charge":value(row,"charge"),
            "basis":value(row,"dispatchBasis"),"at":value(row,"at")
        })).collect::<Vec<_>>();
    let mut basis=json!({
        // Invalidate quotes calculated before the freight billing reason
        // and client exemption were represented consistently per shipment.
        "schema":SCHEMA_VERSION,
        "orderInputs":order_inputs(order),
        "dispatch":crate::gateway::rules::reception_dispatch_basis(state,order),
        "client":{
            "id":value(client,"id"),"tier":value(client,"tier"),
            "shippingFeeExcluded":value(client,"shippingFeeExcluded"),
            "defaultApplyVat":value(client,"defaultApplyVat"),
            "active":value(client,"active"),"deletedAt":value(client,"deletedAt")
        },
        "products":chosen_products,"groups":relevant_groups,
        "combinationEpoch":if combinations.is_empty(){Value::Null}
            else{value(shipping,"epoch").clone()},
        "combinations":combinations
    });
    if !dispatch_bases.is_empty(){basis["dispatchFreightBases"]=Value::Object(dispatch_bases);}
    if !decision.is_null(){basis["salesChannelDecision"]=decision;}
    if let Some(policy)=policy{
        basis["salesChannelPolicy"]=policy.clone();
        // Refresh only drafts whose old route-first result can differ.
        // A matching default or a retail quote needs no upgrade recheck.
        if !crate::gateway::rules::is_direct_shipment(order){
            if let Some(default)=client["defaultApplyVat"].as_bool(){
                if policy["vat"]["enabled"].as_bool().is_some_and(|enabled|enabled!=default){
                    basis["clientVatTakesPriority"]=json!(true);
                }
            }
        }
        if policy["freight"]["kind"]=="REGISTERED_TARIFF"{
            let id=text(&policy["freight"],"tariffId");
            basis["salesChannelAmountTariff"]=list(shipping,"amountTariffs").iter().find(|r|text(r,"id")==id)
                .map(|r|json!({"id":id,"active":value(r,"active"),"current":value(r,"current")}))
                .unwrap_or(Value::Null);
        }
        basis["salesChannelPriceTierActive"]=json!(if registered{
            if tier!=registered_tier{basis["clientPriceTierTakesPriority"]=json!(tier);}
            bando_data_access::price_tiers::active(&state["settings"],tier)
        }else{true});
    }
    basis
}

#[cfg(test)]
mod tests{
    use super::*;

    #[test]
    fn customer_grade_on_wholesale_route_tracks_effective_price_only(){
        let mut state=json!({"settings":{"salesChannels":[{"id":"channel",
            "policy":{"version":2,"transactionType":"B2B","pricing":{"kind":"REGISTERED_TIER","tierId":"wholesale"}}}]},
            "products":[{"id":"p","variants":[{"id":"v","retail":35000,"wholesale":10000,"semi":20000}]}]});
        let order=json!({"orderType":"AGENCY","salesChannelId":"channel","recipients":[
            {"items":[{"productId":"p","variantId":"v","quantity":1}]}]});
        let client=json!({"id":"c","tier":"retail"});
        let original=snapshot(&state,&client,&order);
        assert_eq!(original["clientPriceTierTakesPriority"],"retail");
        assert_eq!(original["products"][0]["variants"][0]["tierPrice"],35000);
        state["products"][0]["variants"][0]["wholesale"]=json!(11111);
        assert_eq!(snapshot(&state,&client,&order),original);
        state["products"][0]["variants"][0]["retail"]=json!(36000);
        assert_ne!(snapshot(&state,&client,&order),original);
        let wholesale=snapshot(&state,&json!({"id":"c","tier":"wholesale"}),&order);
        assert_eq!(wholesale["products"][0]["variants"][0]["tierPrice"],11111);
        assert!(wholesale.get("clientPriceTierTakesPriority").is_none());
        let semi=snapshot(&state,&json!({"id":"c","tier":"semi"}),&order);
        assert_eq!(semi["clientPriceTierTakesPriority"],"semi");
        assert_eq!(semi["products"][0]["variants"][0]["tierPrice"],20000);
        let special=snapshot(&state,&json!({"id":"c","tier":"special","overrides":{"v":15000}}),&order);
        assert_eq!(special["products"][0]["variants"][0]["overrides"]["v"],15000);
        assert_eq!(special["products"][0]["variants"][0]["tierPrice"],11111);
    }

    #[test]
    fn old_route_first_quote_is_stale_only_when_registered_client_vat_differs(){
        let state=json!({"settings":{"salesChannels":[{"id":"channel",
            "policy":{"version":2,"vat":{"enabled":false,"rateBps":1000}}}]}});
        let order=json!({"orderType":"AGENCY","salesChannelId":"channel"});
        let client=json!({"id":"client","defaultApplyVat":true});
        let new=snapshot(&state,&client,&order);
        let mut old=new.clone();
        assert_eq!(old.as_object_mut().unwrap().remove("clientVatTakesPriority"),Some(json!(true)));
        assert_ne!(old,new);
        let aligned=json!({"id":"client","defaultApplyVat":false});
        assert!(snapshot(&state,&aligned,&order).get("clientVatTakesPriority").is_none());
        assert!(snapshot(&state,&json!({"id":"client"}),&order).get("clientVatTakesPriority").is_none());
    }
    #[test]
    fn unrelated_master_changes_do_not_invalidate_receipt_basis(){
        let state=json!({
            "products":[
                {"id":"p1","origin":"FACTORY","shippingGroupId":"g1",
                    "variants":[{"id":"v1","wholesale":12000}]},
                {"id":"p2","origin":"STORE","shippingGroupId":"g2",
                    "variants":[{"id":"v2","wholesale":6000}]}
            ],
            "shipping":{"epoch":1,"productRules":{},"combinations":[],
                "groups":[
                    {"id":"g1","current":{"version":"a","fees":{"1":3000}}},
                    {"id":"g2","current":{"version":"b","fees":{"1":5000}}}
                ]}
        });
        let client=json!({"id":"c1","tier":"wholesale","shippingFeeExcluded":false});
        let order=json!({"recipients":[{"id":"r1","items":[{
            "id":"i1","productId":"p1","variantId":"v1",
            "origin":"FACTORY","quantity":1
        }]}]});
        let saved=snapshot(&state,&client,&order);
        let mut unrelated=state.clone();
        unrelated["products"][1]["variants"][0]["wholesale"]=json!(9999);
        unrelated["shipping"]["groups"][1]["current"]["fees"]["1"]=json!(7000);
        unrelated["shipping"]["epoch"]=json!(2);
        assert_eq!(saved,snapshot(&unrelated,&client,&order));
        let mut changed=state.clone();
        changed["products"][0]["variants"][0]["wholesale"]=json!(13000);
        assert_ne!(saved,snapshot(&changed,&client,&order));
        let mut freight=state.clone();
        freight["shipping"]["groups"][0]["current"]["fees"]["1"]=json!(4500);
        assert_ne!(saved,snapshot(&freight,&client,&order));
    }

    #[test]
    fn explicit_unit_price_does_not_depend_on_changed_catalog_price(){
        let mut state=json!({"products":[{"id":"p",
            "variants":[{"id":"v","wholesale":10000}]}]});
        let client=json!({"id":"c","tier":"wholesale"});
        let order=json!({"recipients":[{"items":[{
            "productId":"p","variantId":"v","quantity":2,
            "manualUnitPrice":8500,"origin":"FACTORY"
        }]}]});
        let saved=snapshot(&state,&client,&order);
        state["products"][0]["variants"][0]["wholesale"]=json!(14000);
        assert_eq!(saved,snapshot(&state,&client,&order));
    }
}
