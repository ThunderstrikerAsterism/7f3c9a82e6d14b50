//! Temporary 2026-12-05 Bando directory handoff. Remove after the store upgrade is verified.
use super::*;
use serde_json::json;

const SOURCES:[&str;6]=["kakao","sms","phone","in_person","paper","email"];
const METHODS:[&str;3]=["clipboard","file","direct"];

/// This exception applies only to the first legacy Bando store upgrade.
pub(super) fn omit_unlinked_mall_route(before:&Value,settings:&Value,id:&str,refs:&HashSet<String>)->bool{
    if !first_upgrade_candidate(before,settings){return false;}
    use crate::rules::sales_channel_policy::{LEGACY_DIRECT_ROUTE,legacy_scoped_intake_id};
    let stand_ids=[legacy_scoped_intake_id("BANDOSTAND","AGENCY").unwrap_or_default(),
        legacy_scoped_intake_id("BANDOSTAND","DEALER").unwrap_or_default(),
        legacy_intake_id(LEGACY_DIRECT_ROUTE)];
    !stand_ids.iter().any(|stand|stand.is_empty()||legacy_route_has_receipts(before,stand,refs))&&
        !legacy_route_has_receipts(before,id,refs)&&channel_usage_counts(before,id,&[])==[0,0]
}

fn first_upgrade_candidate(before:&Value,settings:&Value)->bool{
    let old=&before["settings"];
    if old.get("salesChannels").is_some()||old.get("businessProfiles").is_some()||
        old["legacySalesRoutesMigrated"]==true||legacy_bando_stand_owner(settings).is_none(){return false;}
    let locations=dispatch_rows(settings);
    ["FACTORY","STORE"].iter().all(|id|locations.iter().any(|row|
        row["id"]==*id&&row["active"]!=false&&
        crate::rules::sales_channel_policy::dispatch_supports_fulfillment(row,"PARCEL")))
}

/// Run only while creating the Bando store routes from the old directory.
/// Never rewrite a route from a previously upgraded or explicitly configured DB.
pub(super) fn apply_first_upgrade(before:&Value,next:&mut Value,refs:&HashSet<String>)->Result<(),String>{
    use crate::rules::sales_channel_policy::{LEGACY_DIRECT_ROUTE,legacy_scoped_intake_id,
        project_channel_location_methods,read_channel_policy,current_legacy_template_policy};
    let settings=&next["settings"];
    if !first_upgrade_candidate(before,settings){return Ok(());}
    let Some(owner)=legacy_bando_stand_owner(settings)else{return Ok(());};
    let locations=dispatch_rows(settings);
    let route_ids=[
        (legacy_scoped_intake_id("BANDOSTAND","AGENCY").unwrap_or_default(),"AGENCY","대리발송"),
        (legacy_scoped_intake_id("BANDOSTAND","DEALER").unwrap_or_default(),"DEALER","대리점 납품"),
        (legacy_intake_id(LEGACY_DIRECT_ROUTE),LEGACY_DIRECT_ROUTE,"직접발송"),
    ];
    let mut rows=dispatch_list(&settings["salesChannels"]).to_vec();
    // Do not claim or rename an unrelated existing route.
    if route_ids.iter().any(|(id,_,name)|id.is_empty()||
        !rows.iter().any(|row|row["id"]==id.as_str()&&row["businessId"]==owner)||
        rows.iter().any(|row|row["id"]!=id.as_str()&&row["name"]==*name)||
        legacy_route_has_receipts(before,id,refs)){return Ok(());}
    let sender=crate::rules::sender_profile::selectable_legacy_sender_id(settings);
    for (id,slot,name) in route_ids{
        let row=rows.iter_mut().find(|r|r["id"]==id).expect("checked route");
        let retail=slot==LEGACY_DIRECT_ROUTE;
        row["name"]=json!(name);
        row["customerDisplayName"]=json!("반도스탠드");
        row["intakeSources"]=json!(SOURCES);
        row["registrationMethods"]=json!(METHODS);
        row["platform"]=json!("order_document");
        row["dispatchLocationIds"]=json!(["FACTORY","STORE"]);
        row["defaultDispatchLocationId"]=json!("FACTORY");
        row["policy"]=current_legacy_template_policy(slot)?.to_value()?;
        row["policy"]["orderType"]=json!(if retail{"RETAIL"}else{slot});
        row["policy"]["pricing"]=json!({"kind":"REGISTERED_TIER","tierId":if retail{"retail"}else{"wholesale"}});
        row["policy"]["vat"]=json!({"enabled":retail,"rateBps":1000,"lineRules":{
            "itemInputIncluded":retail,"freightInputIncluded":retail,
            "itemDefaultIncluded":retail,"freightDefaultIncluded":retail,"chargeByTradeMode":true}});
        row["policy"]["freight"]=if retail{
            json!({"kind":"DELIVERY_GROUP_WITH_FREE_PARCEL","minimum":80_000})
        }else{json!("DELIVERY_GROUP")};
        if slot!="AGENCY"{
            if let Some(sender)=sender{row["senderId"]=json!(sender);}
        }
        if retail&&dispatch_text(row,"accountId").is_empty(){
            if let Some(account)=unambiguous_legacy_direct_account(settings){
                row["accountId"]=json!(account);
            }else{
                row["decemberBandoAccountReview"]=json!(true);
            }
        }
        project_channel_location_methods(row,&locations)?;
        read_channel_policy(row)?;
        row["active"]=json!(slot=="AGENCY"||sender.is_some());
        if row["active"]==true{validate_channel_policy_refs(settings,row)?;}
    }
    next["settings"]["salesChannels"]=json!(rows);
    Ok(())
}

pub(super) fn clear_resolved_account_review(settings:&mut Value){
    let resolved=settings["salesChannels"].as_array().into_iter().flatten().filter(|row|
        row["decemberBandoAccountReview"]==true&&row["legacyIntakeRoute"]=="DIRECT_SHIPMENT_V1"&&
        dispatch_list(&settings["accounts"]).iter().any(|account|
            account["id"]==row["accountId"]&&account["id"].is_string()&&account["active"]!=false&&
            account_identity(account).is_some()&&!dispatch_text(account,"holder").trim().is_empty()))
        .filter_map(|row|row["id"].as_str().map(str::to_owned)).collect::<HashSet<_>>();
    for row in settings["salesChannels"].as_array_mut().into_iter().flatten(){
        if resolved.contains(dispatch_text(row,"id")){if let Some(row)=row.as_object_mut(){row.remove("decemberBandoAccountReview");}}
    }
}

pub(super) fn pending_account_route(settings:&Value)->Option<&Value>{
    let mut rows=dispatch_list(&settings["salesChannels"]).iter().filter(|row|
        row["decemberBandoAccountReview"]==true&&row["legacyIntakeRoute"]=="DIRECT_SHIPMENT_V1"&&
        !dispatch_text(row,"id").is_empty()&&dispatch_text(row,"accountId").is_empty());
    let row=rows.next()?;
    rows.next().is_none().then_some(row)
}


/// Historical reporting attribution is not the policy-bearing order salesChannelId.
pub(crate) const HISTORICAL_CHANNELS:&str="decemberBandoHistoricalOrderChannels";

fn reporting_routes(settings:&Value)->Option<(&str,[&str;3])>{
    use crate::rules::sales_channel_policy::{legacy_scoped_intake_id,LEGACY_DIRECT_ROUTE};
    let owner=legacy_bando_stand_owner(settings)?;
    let channels=dispatch_list(&settings["salesChannels"]);
    let find=|slot:&str,kind:&str,caption:&str|{
        let basic=legacy_intake_id(slot);
        let scoped=legacy_scoped_intake_id("BANDOSTAND",slot);
        let mut matching=channels.iter().filter(|row|{
            let id=dispatch_text(row,"id");
            (id==basic||scoped.as_deref()==Some(id))&&row["legacyIntakeRoute"]==slot&&
                row["policy"]["orderType"]==kind&&row["name"]==caption
        });
        let row=matching.next()?;
        if matching.next().is_some()||row["businessId"]!=owner{return None;}
        Some(dispatch_text(row,"id"))
    };
    Some((owner,[find("AGENCY","AGENCY","대리발송")?,
        find("DEALER","DEALER","대리점 납품")?,
        find(LEGACY_DIRECT_ROUTE,"RETAIL","직접발송")?]))
}

pub(super) fn historical_channel_upgrade_needed(settings:&Value)->bool{
    settings.get(HISTORICAL_CHANNELS).is_none()&&reporting_routes(settings).is_some()
}

pub(crate) fn historical_channel_upgrade(settings:&Value,orders:&Value)->Option<Value>{
    if !historical_channel_upgrade_needed(settings){return None;}
    let (owner,ids)=reporting_routes(settings)?;
    let mut linked=serde_json::Map::new();
    for order in dispatch_list(orders){
        if !dispatch_text(order,"salesChannelId").trim().is_empty()||
            !dispatch_text(order,"salesChannelName").trim().is_empty()||
            dispatch_text(order,"confirmedAt").is_empty()||!order["deletedAt"].is_null()||
            order.pointer("/confirmationSnapshot/data/salesChannelId").and_then(Value::as_str)
                .is_some_and(|id|!id.trim().is_empty())||
            order.pointer("/confirmationSnapshot/salesChannelTerms").is_some(){
            continue;
        }
        let business=dispatch_text(order,"businessId").trim();
        if !business.is_empty()&&business!=owner{continue;}
        // No old marketplace receipts are inferred from the transaction type.
        let channel=dispatch_text(order,"channel").trim();
        if !matches!(channel,""|"카카오톡"|"문자"|"전화"|"대면"|"종이 발주서"|"이메일"){continue;}
        let index=match dispatch_text(order,"orderType"){
            "AGENCY"=>0,"DEALER"=>1,
            "RETAIL" if order["directShipmentVersion"]==1=>2,
            _=>continue,
        };
        let id=dispatch_text(order,"id");
        if !id.is_empty(){linked.insert(id.to_owned(),json!(ids[index]));}
    }
    Some(Value::Object(linked))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(ambiguous:bool)->Value {
        let mut old=json!({"settings":{
            "senderName":"반도스탠드","senderAddress":"가상로 1","senderPhone":"02-123-4567",
            "accounts":[{"id":"old","bank":"국민은행","number":"123456","holder":"테스트"},
                {"id":"other","bank":"하나은행","number":"789000","holder":"테스트"}],
            "defaultAccountId":"old","brandAccounts":{"BANDOSTAND":"old"}},
            "products":[{"id":"p","catalog":"BANDOSTAND","modelKey":"X","name":"테스트","active":true,"origin":"FACTORY","categories":[],"variants":[]}],
            "clients":[{"id":"c","preferredAccountId":"other","payment":"POSTPAID"}],
            "orders":[{"id":"closed","senderSnapshot":{"address":"보존 주소"}}],"shipping":{}});
        if ambiguous{old["settings"]["brandAccounts"]["BANDOMALL"]=json!("other");}
        repair_legacy_location_capabilities(&mut old).unwrap();
        old
    }

    #[test]
    fn historical_report_attribution_leaves_order_evidence_and_unknowns_intact(){
        let old=fixture(false);
        let next=prepare_legacy_sales_routes(&old).unwrap().unwrap();
        let mut settings=next["settings"].clone();
        let orders=json!([
            {"id":"agency","confirmedAt":"2026-12-04","channel":"카카오톡","orderType":"AGENCY","total":12500},
            {"id":"dealer","confirmedAt":"2026-12-04","orderType":"DEALER","accountId":"other"},
            {"id":"draft","orderType":"AGENCY"},
            {"id":"deleted","confirmedAt":"2026-12-04","deletedAt":"2026-12-05","orderType":"AGENCY"},
            {"id":"mall","confirmedAt":"2026-12-04","channel":"반도몰","orderType":"AGENCY"},
            {"id":"assigned","confirmedAt":"2026-12-04","salesChannelId":"already","orderType":"AGENCY"},
            {"id":"frozen","confirmedAt":"2026-12-04","confirmationSnapshot":{"salesChannelTerms":{}},"orderType":"AGENCY"}
        ]);
        let untouched=orders.clone();
        let index=historical_channel_upgrade(&settings,&orders).unwrap();
        assert_eq!(index,json!({"agency":"legacy-intake:BANDOSTAND:AGENCY","dealer":"legacy-intake:BANDOSTAND:DEALER"}));
        settings[HISTORICAL_CHANNELS]=index;
        assert!(historical_channel_upgrade(&settings,&orders).is_none());
        assert_eq!(orders,untouched);
    }

    #[test]
    fn december_bando_upgrade_does_not_create_unused_mall_routes(){
        let mut old=fixture(true);
        // The legacy deployment seed has the mall category even with zero mall products.
        old["categories"]=json!([{"id":"catalog-root:BANDOMALL","name":"Mall","parentId":null}]);
        let next=prepare_legacy_sales_routes(&old).unwrap().unwrap();
        let settings=&next["settings"];
        let routes=dispatch_list(&settings["salesChannels"]);
        assert_eq!(routes.len(),3,"{routes:?}");
        assert!(routes.iter().all(|row|!dispatch_text(row,"id").contains("BANDOMALL")));
        assert!(dispatch_list(&settings["businessProfiles"]).iter().any(|r|r["legacyCatalogKey"]=="BANDOMALL"));
        assert_eq!(settings["brandAccounts"],old["settings"]["brandAccounts"]);
        assert_eq!(settings["accounts"],old["settings"]["accounts"]);
        assert_eq!(next["categories"],old["categories"]);
        assert_eq!(next["orders"],old["orders"]);
        assert!(pending_account_route(settings).is_some());
        assert!(prepare_legacy_sales_routes(&next).unwrap().is_none());
    }

    #[test]
    fn december_bando_upgrade_does_not_drop_explicit_mall_links(){
        let mut old=fixture(true);
        old["categories"]=json!([{"id":"catalog-root:BANDOMALL","name":"Mall","parentId":null}]);
        let mall="legacy-intake:BANDOMALL:AGENCY";
        old["products"][0]["salesChannelIds"]=json!([mall]);
        let next=prepare_legacy_sales_routes(&old).unwrap().unwrap();
        let routes=dispatch_list(&next["settings"]["salesChannels"]);
        assert!(routes.iter().any(|row|row["id"]==mall));
        assert!(!routes.iter().any(|row|row["id"]=="legacy-intake:BANDOMALL:DEALER"));
        assert_eq!(next["products"][0],old["products"][0]);
    }

    #[test]
    fn december_bando_upgrade_preserves_accounts_orders_and_each_price_rule(){
        use crate::rules::pricing::reception_managed_vat_preview_line;
        let old=fixture(false);
        let next=prepare_legacy_sales_routes(&old).unwrap().unwrap();
        let settings=&next["settings"];
        assert_eq!(old["orders"],next["orders"]);
        assert_eq!(old["clients"],next["clients"]);
        assert_eq!(old["settings"]["accounts"],settings["accounts"]);
        assert_eq!(settings["senderProfiles"].as_array().unwrap().len(),1);
        assert_eq!(settings["senderProfiles"][0]["address"],old["settings"]["senderAddress"]);
        assert!(settings["senderProfiles"][0]["officialAddress"].is_null());
        assert_eq!(dispatch_list(&settings["salesChannels"]).iter().filter(|row|row["active"]==true&&row["showInReception"]==true).count(),3);
        for (name,retail) in [("대리발송",false),("대리점 납품",false),("직접발송",true)]{
            let row=dispatch_list(&settings["salesChannels"]).iter().find(|row|row["name"]==name)
                .unwrap_or_else(||panic!("missing {name}: {}",settings["salesChannels"]));
            assert_eq!(row["active"],true);
            assert_eq!(row["customerDisplayName"],"반도스탠드");
            assert_eq!(row["intakeSources"],json!(SOURCES));
            assert_eq!(row["registrationMethods"],json!(METHODS));
            assert_eq!(row["dispatchLocationIds"],json!(["FACTORY","STORE"]));
            assert_eq!(row["defaultDispatchLocationId"],"FACTORY");
            assert_eq!(row["accountId"],"old");
            assert_eq!(row["senderId"].is_string(),name!="대리발송");
            let policy=&row["policy"];
            assert_eq!(policy["pricing"]["tierId"],if retail{"retail"}else{"wholesale"});
            assert_eq!(policy["freight"],if retail{json!({"kind":"DELIVERY_GROUP_WITH_FREE_PARCEL","minimum":80_000})}else{json!("DELIVERY_GROUP")});
            let vat=&policy["vat"];
            let mut taxable=0;
            let mut total=(0,0,0);
            for (input,charge) in [("itemInputIncluded","itemDefaultIncluded"),("freightInputIncluded","freightDefaultIncluded")]{
                let parts=reception_managed_vat_preview_line(3000,vat["rateBps"].as_i64().unwrap(),
                    vat["lineRules"][charge].as_bool().unwrap(),vat["lineRules"][input].as_bool(),&mut taxable).unwrap();
                assert_eq!(parts,if retail{(2727,273,3000)}else{(3000,0,3000)});
                total=(total.0+parts.0,total.1+parts.1,total.2+parts.2);
            }
            assert_eq!(total,if retail{(5454,546,6000)}else{(6000,0,6000)});
        }
        assert!(pending_account_route(settings).is_none());
        assert!(prepare_legacy_sales_routes(&next).unwrap().is_none());
    }

    #[test]
    fn december_bando_upgrade_quotes_live_direct_order_and_parcel_boundary(){
        let mut old=fixture(false);
        old["products"][0]["variants"]=json!([{"id":"v","retail":3000,"wholesale":2500}]);
        old["products"][0]["shippingGroupId"]=json!("g");
        old["shipping"]=json!({"epoch":1,"groups":[{"id":"g","dispatchLocationId":"FACTORY",
            "current":{"version":"v1","fees":{"1":3000}}}]});
        let next=prepare_legacy_sales_routes(&old).unwrap().unwrap();
        let route=dispatch_list(&next["settings"]["salesChannels"]).iter()
            .find(|r|r["name"]=="직접발송").unwrap();
        let mut order=json!({"id":"q","orderType":"RETAIL","directShipmentVersion":1,"salesChannelId":route["id"],
            "recipients":[{"id":"r","dispatchOrigin":"FACTORY","freightCode":"010","items":[
                {"id":"i","productId":"p","variantId":"v","quantity":1,"origin":"FACTORY","manualUnitPrice":3000}]}]});
        let quote=|order:&Value|crate::rules::execute("calculate_reception_quote",
            json!({"state":next,"order":order,"client":{}})).unwrap();
        let initial=quote(&order);
        for row in [&initial["linePrices"][0],&initial["freightLines"][0]]{
            assert_eq!(row["supplyAmount"],2727,"{initial}");
            assert_eq!(row["displayVatAmount"],273);
            assert_eq!(row["chargeAmount"],3000);
        }
        for (amount,billed) in [(79_999,3000),(80_000,0),(80_001,0)]{
            order["recipients"][0]["items"][0]["manualUnitPrice"]=json!(amount);
            assert_eq!(quote(&order)["freightLines"][0]["billableCharge"],billed);
        }
        order["recipients"][0]["quickDelivery"]=json!(true);
        order["recipients"][0]["fulfillmentMethod"]=json!("QUICK");
        order["recipients"][0]["shippingCharges"]=json!({"FACTORY":3500});
        assert_eq!(quote(&order)["freightLines"][0]["billableCharge"],3500);
    }

    #[test]
    fn december_bando_upgrade_retains_unresolved_direct_account_until_saved(){
        let old=fixture(true);
        let next=prepare_legacy_sales_routes(&old).unwrap().unwrap();
        let settings=&next["settings"];
        let pending=pending_account_route(settings).unwrap();
        let original=&settings["salesChannels"];
        let mut rows=original.clone();
        let row=rows.as_array_mut().unwrap().iter_mut().find(|row|row["id"]==pending["id"]).unwrap();
        row["accountId"]=json!("old");
        row.as_object_mut().unwrap().remove("decemberBandoAccountReview");
        let changed=apply_settings_changes_with_working_refs(next.clone(),true,
            &json!({"salesChannels":rows}),&json!({"salesChannels":original}),&[]).unwrap();
        assert!(pending_account_route(&changed["settings"]).is_none());
        assert_eq!(changed["settings"]["accounts"],settings["accounts"]);
    }
}
