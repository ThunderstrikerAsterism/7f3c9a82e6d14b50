//! Temporary 2026-12-05 Bando directory handoff. Remove after the store upgrade is verified.
use super::*;
use serde_json::json;

const SOURCES:[&str;6]=["kakao","sms","phone","in_person","paper","email"];
const METHODS:[&str;3]=["clipboard","file","direct"];

/// Run only while creating the Bando store routes from the old directory.
/// Never rewrite a route from a previously upgraded or explicitly configured DB.
pub(super) fn apply_first_upgrade(before:&Value,next:&mut Value,refs:&HashSet<String>)->Result<(),String>{
    use crate::rules::sales_channel_policy::{LEGACY_DIRECT_ROUTE,legacy_scoped_intake_id,
        project_channel_location_methods,read_channel_policy,current_legacy_template_policy};
    let old=&before["settings"];
    if old.get("salesChannels").is_some()||old.get("businessProfiles").is_some()||
        old["legacySalesRoutesMigrated"]==true{return Ok(());}
    let settings=&next["settings"];
    let Some(owner)=legacy_bando_stand_owner(settings)else{return Ok(());};
    let locations=dispatch_rows(settings);
    if !["FACTORY","STORE"].iter().all(|id|locations.iter().any(|row|
        row["id"]==*id&&row["active"]!=false&&
        crate::rules::sales_channel_policy::dispatch_supports_fulfillment(row,"PARCEL"))){return Ok(());}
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
    // The generic upgrade can also synthesize two BandoMall channel buttons
    // from a catalog root. This store uses its three approved buttons. Keep
    // the other catalog's settings and links available without advertising
    // those generated routes in reception; never touch a referenced route.
    for slot in ["AGENCY","DEALER"]{
        let Some(id)=legacy_scoped_intake_id("BANDOMALL",slot)else{continue;};
        if legacy_route_has_receipts(before,&id,refs){continue;}
        if let Some(row)=rows.iter_mut().find(|row|row["id"]==id&&
            row["businessId"]=="legacy-intake:business:BANDOMALL"){
            row["showInReception"]=json!(false);
        }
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
            "clients":[{"id":"c","accountId":"old"}],
            "orders":[{"id":"closed","senderSnapshot":{"address":"보존 주소"}}],"shipping":{}});
        if ambiguous{old["settings"]["brandAccounts"]["BANDOMALL"]=json!("other");}
        repair_legacy_location_capabilities(&mut old).unwrap();
        old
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
