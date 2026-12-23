//! End-to-end native workflow lifecycle against the app's REAL SQLite
//! initializer and v2 relational core, not a mocked data store or in-memory
//! JSON-only test. Uses a unique temporary directory; never production data.
use super::*;
use std::time::{SystemTime, UNIX_EPOCH};

struct IsolatedDatabase {
    root: PathBuf,
}
impl IsolatedDatabase {
    fn open() -> (Self, Connection) {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH)
            .unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!(
            "bando-native-workflow-e2e-{}-{stamp}", std::process::id()
        ));
        fs::create_dir_all(&root).unwrap();
        let conn = initialize_database(&root.join("state.sqlite"))
            .expect("real production SQLite initializer must succeed");
        (Self { root }, conn)
    }
}
impl Drop for IsolatedDatabase {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}
fn rust(operation: &str, payload: Value) -> Result<Value, String> {
    business_core::execute("rules", operation, payload)
}

fn stage_three(base: &Value, payment: &str) -> Value {
    assert!(base["orders"].as_array().unwrap().is_empty());
    let mut state = base.clone();
    let product = &base["products"][0];
    let product_id = product["id"].as_str().unwrap().to_owned();
    let variant_id = product["variants"][0]["id"].as_str().unwrap().to_owned();
    let client = json!({
        "id":"synthetic-workflow-client", "name":"합성 테스트 거래처",
        "tier":"wholesale", "payment":payment, "shippingFeeExcluded":false,
        "address":"서울특별시 강남구 테헤란로 123", "phone":"02-1234-5678",
        "mobile":"", "preferredAccountId":"synthetic-account", "overrides":{}
    });
    state["settings"]["accounts"] = json!([{
        "id":"synthetic-account", "bank":"가상은행",
        "number":"123-456", "holder":"합성 계좌"
    }]);
    state["settings"]["operatorName"] = json!("검증 담당자");
    state["settings"]["businessProfiles"]=json!([{"id":"business:synthetic","name":"합성 사업자","active":true,"accountId":"synthetic-account"}]);
    state["settings"]["salesChannels"]=json!([{"id":"channel:synthetic","name":"합성 B2B","platform":"b2b","businessId":"business:synthetic","active":true}]);
    state["products"][0]["salesChannelIds"]=json!(["channel:synthetic"]);
    state["clients"].as_array_mut().unwrap().push(client.clone());

    let at = "2026-11-13T12:00:00+09:00";
    let raw = "합성 상품 1개 수취인 김테스트";
    let recipients = json!([{
        "id":"recipient:synthetic", "name":"김테스트",
        "address":"서울특별시 강남구 테헤란로 123, 4층",
        "phone":"010-1234-5678", "mobile":"",
        "vatDefault":true, "note":"",
        "items":[{
            "id":"item:synthetic","productId":product_id,
            "variantId":variant_id,"name":"합성 상품", "color":"색상 미표기",
            "quantity":1,"unitPrice":30000,"origin":"FACTORY"
        }]
    }]);
    let mut order = json!({
        "id":"order:synthetic","receptionVersion":1,
        "businessId":"business:synthetic","businessName":"합성 사업자","salesChannelId":"channel:synthetic",
        "clientId":"synthetic-workflow-client","orderType":"AGENCY",
        "raw":raw,"createdAt":at,"updatedAt":at,"confirmedAt":at,
        "status":"STATEMENT","recipients":recipients,
        "applyVat":true,"freightCode":"010","shippingFee":3000,
        "pricesLocked":true,"vatAmount":null,
        "clientSnapshot":client,"senderSnapshot":client,
        "receipt":{
            "original":raw,"at":at,"actor":"검증 담당자",
            "clientId":"synthetic-workflow-client","legacy":false
        },"rawCorrections":[]
    });
    order["confirmationSnapshot"] = json!({
        "at":at,"raw":raw,"client":client,
        "recipients":recipients,"data":order
    });
    state["orders"].as_array_mut().unwrap().push(order);
    state["workflow"] = json!({
        "sources":[{
            "id":"source:synthetic","orderId":"order:synthetic",
            "dealerId":"synthetic-workflow-client","number":1
        }],
        "groups":[{
            "id":"group:synthetic","sourceId":"source:synthetic",
            "dealerId":"synthetic-workflow-client",
            "notices":[],"needsNotice":false
        }],
        "shipments":[{
            "id":"shipment:synthetic","sourceId":"source:synthetic",
            "orderId":"order:synthetic","recipientId":"recipient:synthetic",
            "groupId":"group:synthetic","step":3,
            "completedAt":{"1":at,"2":at,"3":at},
            "charges":{"FACTORY":3000},"chargeMode":"MANUAL",
            "freightVersion":"v1","infoSignature":"stable",
            "transferred":false
        }],
        "payments":[],"confirmations":[],"queue":[],"deliveries":[],
        "changeRequests":[],
        "events":[{
            "id":"event:confirmation","at":at,"actor":"검증 담당자",
            "action":"주문 확인 완료","shipmentIds":["shipment:synthetic"],
            "groupId":"group:synthetic"
        }]
    });
    state
}

/// Exercise the actual undo reducer, including preservation of historical
/// completion evidence. The approved edit boundary is stage 1 (freight) or
/// stage 0 (client), not the old stage-3 direct-edit bypass.
fn undo_to(mut state:Value,target:i64,seed:&str)->Value{
    while let Some(step)=state["workflow"]["shipments"][0]["step"].as_i64(){
        if step<=target{break;}
        let next=rust("apply_workflow_action",json!({
            "state":state,"action":"undo_group","groupId":"group:synthetic",
            "eventId":format!("{seed}:{step}"),"now":"2026-11-26T08:55:00+09:00","actor":"검증 담당자"
        })).expect("explicit stage undo");
        assert!(next["state"]["workflow"]["shipments"][0]["step"].as_i64().unwrap()<step);
        state=next["state"].clone();
    }
    state
}
fn unlock_saved(conn:&mut Connection,saved:Value,target:i64,seed:&str)->Value{
    let revision=saved["revision"].as_u64().unwrap();
    let next=undo_to(saved.clone(),target,seed);
    if next==saved{return saved;}
    write_snapshot(conn,next,revision,true).expect("persist actual undo")
}

#[test]
fn native_draft_preview_and_reconcile_are_read_only_against_relational_sqlite() {
    let (isolated, mut conn) = IsolatedDatabase::open();
    let before = get_snapshot(&conn).unwrap();
    assert!(relational_store::active(&conn).unwrap());
    let source = stage_three(&before, "POSTPAID");
    let saved = write_snapshot(&mut conn, source, 0, true)
        .expect("confirmed order must persist through the real SQLite transaction");
    let persisted_event_count = saved["workflow"]["events"].as_array().unwrap().len();

    let board = rust("preview_workflow", json!({"state":saved})).unwrap();
    assert_eq!(board["groups"][0]["groupId"], "group:synthetic");
    assert_eq!(board["groups"][0]["step"], 3);
    assert_eq!(board["groups"][0]["totals"]["total"], 36300);
    let detail = rust("preview_order", json!({
        "state": saved, "draft": saved["orders"][0],
        "orderId":"order:synthetic"
    })).unwrap();
    assert_eq!(detail["total"], 36300);
    assert_eq!(detail["shipmentCount"], 1);

    let mut edit = saved["orders"][0].clone();
    edit["recipients"][0]["note"] = json!("미저장 작업자 수정");
    let event_ids = (0..256).map(|index|format!("transient-audit-{index}"))
        .collect::<Vec<_>>();
    let preview = rust("reconcile_workflow", json!({
        "state":saved,"draft":edit,
        "now":"2026-11-13T12:15:00+09:00","eventIds":event_ids
    })).expect("native reconciliation must return an unsaved preview");
    assert_eq!(preview["state"]["orders"][0]["recipients"][0]["note"],
        "미저장 작업자 수정");
    assert_eq!(get_snapshot(&conn).unwrap(), saved);
    assert_eq!(saved["workflow"]["events"].as_array().unwrap().len(),
        persisted_event_count);
    assert_eq!(saved["revision"], 1);
    drop(conn);

    let reopened = initialize_database(&isolated.root.join("state.sqlite")).unwrap();
    assert_eq!(get_snapshot(&reopened).unwrap(), saved);
    let count:i64 = reopened.query_row(
        "SELECT COUNT(*) FROM core_orders WHERE id='order:synthetic'",
        [], |row| row.get(0)
    ).unwrap();
    assert_eq!(count, 1);
    drop(reopened);
}

#[test]
fn native_unconfirmed_draft_first_stage_confirmation_commits_as_one_order() {
    receipt_lifecycle_sqlite(None,"PARCEL",false,false);
}

#[test]
fn existing_database_upgrade_registers_legacy_routes_once_with_backup(){
    let (isolated,mut conn)=IsolatedDatabase::open();
    let initial=get_snapshot(&conn).unwrap();
    assert_eq!(initial["settings"]["legacySalesRoutesMigrated"],true);
    assert!(bando_data_access::prepare_legacy_sales_routes(&initial).unwrap().is_none(),
        "a newly initialized seed is not a legacy deployment");
    let mut fixture=stage_three(&initial,"POSTPAID");
    assert!(bando_data_access::prepare_legacy_sales_routes(&fixture).unwrap().is_none(),
        "a new DB must remain excluded after data is entered");
    // Reproduce a deployment that predates this one-time migration.
    fixture["settings"].as_object_mut().unwrap().remove("legacySalesRoutesMigrated");
    fixture["settings"]["defaultBusinessId"]=json!("business:synthetic");
    fixture["settings"]["businessProfiles"][0]["legacyCatalogKey"]=json!("BANDOSTAND");
    fixture["settings"]["brandAccounts"]=json!({"BANDOSTAND":"synthetic-account"});
    fixture["settings"]["senderProfiles"]=json!([{
        "id":"sender:upgrade","name":"합성 기존 송하인","active":true,
        "legacyDefault":true,"address":"가상로 1","phone":"02-1234-5678"
    }]);
    let before=write_snapshot(&mut conn,fixture,0,true).unwrap();
    assert!(bando_data_access::migrate_legacy_sales_routes(&mut conn,&isolated.root).unwrap());
    let saved=get_snapshot(&conn).unwrap();
    let mut exact=before.clone();
    exact["revision"]=json!(before["revision"].as_u64().unwrap()+1);
    exact["settings"]["legacySalesRoutesMigrated"]=json!(true);
    exact["settings"]["dispatchLocations"]=json!([
        {"id":"STORE","name":"매장","mode":"DIRECT","active":true,"fulfillmentMethods":["PARCEL","QUICK"]},
        {"id":"FACTORY","name":"공장","mode":"REQUEST","active":true,"fulfillmentMethods":["PARCEL","QUICK"]}
    ]);
    exact["settings"]["priceTiers"]=json!([
        {"id":"wholesale","name":"도매","active":true},
        {"id":"retail","name":"소매","active":true},
        {"id":"semi","name":"반도매","active":true},
        {"id":"price4","name":"가격4","active":false},
        {"id":"price5","name":"가격5","active":false}
    ]);
    let tariff=&saved["shipping"]["amountTariffs"][0];
    assert_eq!(tariff["id"],"legacy-direct-amount");
    assert_eq!(tariff["name"],"기본 소매 운임");
    assert_eq!(tariff["current"]["freeThreshold"],80000);
    assert_eq!(tariff["current"]["baseFee"],3000);
    assert_eq!(tariff["history"],json!([]));
    assert!(tariff["current"]["version"].as_str().is_some_and(|v|!v.is_empty()));
    assert!(chrono::DateTime::parse_from_rfc3339(tariff["current"]["at"].as_str().unwrap()).is_ok());
    exact["shipping"]["amountTariffs"]=json!([tariff]);
    exact["settings"]["businessProfiles"].as_array_mut().unwrap().push(
        json!({"id":"legacy-intake:business:BANDOMALL","name":"반도몰","active":true,"legacyCatalogKey":"BANDOMALL"}));
    exact["settings"]["salesChannels"].as_array_mut().unwrap().extend([
        json!({"id":"legacy-intake:BANDOSTAND:AGENCY","name":"반도스탠드 대리발송","active":false,"showInReception":true,
            "legacyIntakeRoute":"AGENCY","businessId":"business:synthetic","platform":"발주서 접수"}),
        json!({"id":"legacy-intake:BANDOMALL:AGENCY","name":"반도몰 대리발송","active":false,"showInReception":true,
            "legacyIntakeRoute":"AGENCY","businessId":"legacy-intake:business:BANDOMALL","platform":"발주서 접수"}),
        json!({"id":"legacy-intake:BANDOSTAND:DEALER","name":"반도스탠드 대리점 납품","active":false,"showInReception":true,
            "legacyIntakeRoute":"DEALER","businessId":"business:synthetic","platform":"발주서 접수","senderId":"sender:upgrade"}),
        json!({"id":"legacy-intake:BANDOMALL:DEALER","name":"반도몰 대리점 납품","active":false,"showInReception":true,
            "legacyIntakeRoute":"DEALER","businessId":"legacy-intake:business:BANDOMALL","platform":"발주서 접수","senderId":"sender:upgrade"}),
        json!({"id":"legacy-intake:DIRECT_SHIPMENT_V1","name":"직접발송","active":false,"showInReception":true,
            "legacyIntakeRoute":"DIRECT_SHIPMENT_V1","platform":"발주서 접수","senderId":"sender:upgrade"})
    ]);
    for index in 1..=4{
        let sender=if index<=2{"RECOGNIZED_CLIENT"}else{"REGISTERED_SENDER"};
        let mut policy=json!({"version":2,"transactionType":"B2B",
            "pricing":"CLIENT_TIER","sender":sender,"freight":"DELIVERY_GROUP","vat":{"enabled":false,"rateBps":1000}});
        if index<=2{policy["fulfillmentMethod"]=json!("PARCEL_QUICK");}
        else{policy["fulfillmentMethods"]=json!(["PARCEL","QUICK","DIRECT_HANDOVER"]);}
        exact["settings"]["salesChannels"][index]["policy"]=policy;
        exact["settings"]["salesChannels"][index]["active"]=json!(true);
    }
    let direct=&mut exact["settings"]["salesChannels"][5];
    direct["businessId"]=json!("business:synthetic");
    direct["active"]=json!(true);
    direct["policy"]=json!({"version":2,"transactionType":"B2C","fulfillmentMethod":"PARCEL_QUICK",
        "pricing":"RETAIL_PRICE","sender":"REGISTERED_SENDER",
        "freight":{"kind":"REGISTERED_TARIFF","tariffId":"legacy-direct-amount"},
        "vat":{"enabled":true,"rateBps":0}});
    let mut linked=0;
    for row in exact["products"].as_array_mut().unwrap(){
        if row["catalog"]=="BANDOSTAND"&&bando_data_access::registered_product(row)&&row.get("salesChannelIds").is_none(){
            row["salesChannelIds"]=json!(["legacy-intake:BANDOSTAND:AGENCY","legacy-intake:BANDOSTAND:DEALER"]);
            linked+=1;
        }
    }
    assert!(linked>0,"the actual seed contains legacy products with no links");
    assert_eq!(exact["products"][0]["salesChannelIds"],before["products"][0]["salesChannelIds"]);
    assert_eq!(saved,exact);
    assert_eq!(bando_data_access::backup_service::list_backups(&isolated.root).unwrap().len(),1);
    drop(conn);
    let mut reopened=initialize_database(&isolated.root.join("state.sqlite")).unwrap();
    assert_eq!(get_snapshot(&reopened).unwrap(),exact);
    assert!(!bando_data_access::migrate_legacy_sales_routes(&mut reopened,&isolated.root).unwrap());
    assert_eq!(get_snapshot(&reopened).unwrap(),exact);
    let expected=json!({"salesChannels":exact["settings"]["salesChannels"]});
    let mut invalid=expected.clone();
    invalid["salesChannels"][1]["active"]=json!(true);
    invalid["salesChannels"][1].as_object_mut().unwrap().remove("legacyIntakeRoute");
    invalid["salesChannels"][1]["platform"]=json!("B2B 접수");
    assert!(bando_data_access::patch_settings_v2(&mut reopened,true,&invalid,&expected).is_err());
    assert_eq!(get_snapshot(&reopened).unwrap(),exact);
    let mut complete=expected.clone();
    complete["salesChannels"][5]["platform"]=json!("발주서 접수");
    complete["salesChannels"][5]["businessId"]=json!("business:synthetic");
    complete["salesChannels"][5]["policy"]=json!({"version":2,"transactionType":"B2C",
        "fulfillmentMethod":"PARCEL_QUICK","pricing":"RETAIL_PRICE","sender":"REGISTERED_SENDER",
        "freight":{"kind":"REGISTERED_TARIFF","tariffId":"legacy-direct-amount"},
        "vat":{"enabled":true,"rateBps":0}});
    let finished=bando_data_access::patch_settings_v2(&mut reopened,true,&complete,&expected).unwrap();
    assert_eq!(finished["settings"]["salesChannels"][5],complete["salesChannels"][5]);
    assert_eq!(finished["orders"],before["orders"]);
    assert_eq!(finished["workflow"],before["workflow"]);
    // Migration identity must not become a hidden editor restriction.
    let expected=json!({"salesChannels":finished["settings"]["salesChannels"]});
    let mut edited=expected.clone();
    edited["salesChannels"][5]["policy"]["fulfillmentMethod"]=json!("DIRECT_HANDOVER");
    edited["salesChannels"][5]["policy"]["sender"]=Value::Null;
    edited["salesChannels"][5]["policy"]["freight"]=Value::Null;
    edited["salesChannels"][5]["senderId"]=json!("");
    let saved=bando_data_access::patch_settings_v2(&mut reopened,true,&edited,&expected).unwrap();
    assert_eq!(saved["settings"]["salesChannels"][5]["legacyIntakeRoute"],"DIRECT_SHIPMENT_V1");
    assert_eq!(saved["settings"]["salesChannels"][5],edited["salesChannels"][5]);
    assert_eq!(saved["orders"],before["orders"]);
    assert_eq!(saved["workflow"],before["workflow"]);
    drop(reopened);
    let reopened=initialize_database(&isolated.root.join("state.sqlite")).unwrap();
    assert_eq!(get_snapshot(&reopened).unwrap(),saved);
}

#[test]
fn direct_handover_consolidates_live_settings_without_changing_history(){
    let (isolated,mut conn)=IsolatedDatabase::open();
    let initial=get_snapshot(&conn).unwrap();
    let mut fixture=stage_three(&initial,"POSTPAID");
    fixture["settings"]["dispatchLocations"]=json!([
        {"id":"STORE","name":"매장","mode":"DIRECT","active":true,"fulfillmentMethods":["PARCEL","SELF_DELIVERY","PICKUP","QUICK"]},
        {"id":"FACTORY","name":"공장","mode":"REQUEST","active":true,"fulfillmentMethods":["PICKUP","PARCEL"]}
    ]);
    fixture["settings"]["salesChannels"].as_array_mut().unwrap().push(json!({
        "id":"direct-handover-test","name":"합성 인계","businessId":"business:synthetic","platform":"발주서 접수",
        "active":false,"showInReception":false,"defaultDispatchLocationId":"STORE",
        "policy":{"version":2,"transactionType":"B2B","fulfillmentMethods":["PICKUP","SELF_DELIVERY"],
            "pricing":"CLIENT_TIER","sender":null,"freight":null,"vat":{"enabled":false,"rateBps":1000}}
    }));
    let before=write_snapshot(&mut conn,fixture,initial["revision"].as_u64().unwrap(),true).unwrap();
    assert!(bando_data_access::legacy_directory_upgrade_needed(&before["settings"]));
    assert!(bando_data_access::migrate_legacy_sales_routes(&mut conn,&isolated.root).unwrap());
    let after=get_snapshot(&conn).unwrap();
    let mut expected=before.clone();
    expected["revision"]=json!(before["revision"].as_u64().unwrap()+1);
    expected["settings"]["dispatchLocations"][0]["fulfillmentMethods"]=json!(["PARCEL","DIRECT_HANDOVER","QUICK"]);
    expected["settings"]["dispatchLocations"][1]["fulfillmentMethods"]=json!(["DIRECT_HANDOVER","PARCEL"]);
    expected["settings"]["salesChannels"][1]["policy"]["fulfillmentMethods"]=json!(["DIRECT_HANDOVER"]);
    assert_eq!(after,expected);
    assert!(!bando_data_access::migrate_legacy_sales_routes(&mut conn,&isolated.root).unwrap());
    assert_eq!(bando_data_access::backup_service::list_backups(&isolated.root).unwrap().len(),1);
    drop(conn);
    let reopened=initialize_database(&isolated.root.join("state.sqlite")).unwrap();
    assert_eq!(get_snapshot(&reopened).unwrap(),expected);
}

#[test]
fn existing_dispatch_capabilities_upgrade_even_after_sales_route_marker(){
    let (isolated,mut conn)=IsolatedDatabase::open();
    let initial=get_snapshot(&conn).unwrap();
    let mut fixture=initial.clone();
    fixture["settings"]["dispatchLocations"]=json!([
        {"id":"STORE","name":"기존 매장","mode":"DIRECT","active":true,"address":"합성 주소"},
        {"id":"FACTORY","name":"기존 공장","mode":"REQUEST","active":true},
        {"id":"custom","name":"별도 창고","mode":"DIRECT","active":true}
    ]);
    fixture["settings"]["businessProfiles"]=json!([{"id":"b","name":"합성 사업자","active":true}]);
    let before=write_snapshot(&mut conn,fixture,initial["revision"].as_u64().unwrap(),true).unwrap();
    assert_eq!(before["settings"]["legacySalesRoutesMigrated"],true);
    assert!(bando_data_access::legacy_directory_upgrade_needed(&before["settings"]));
    assert!(bando_data_access::migrate_legacy_sales_routes(&mut conn,&isolated.root).unwrap());
    let saved=get_snapshot(&conn).unwrap();
    let mut expected=before.clone();
    expected["revision"]=json!(before["revision"].as_u64().unwrap()+1);
    for i in 0..2{expected["settings"]["dispatchLocations"][i]["fulfillmentMethods"]=json!(["PARCEL","QUICK"]);}
    assert_eq!(saved,expected);
    // Same predicate used by the settings dropdown and the save boundary.
    let policy=json!({"version":2,"transactionType":"B2B","fulfillmentMethods":["PARCEL","QUICK","DIRECT_HANDOVER"],
        "pricing":"CLIENT_TIER","sender":"RECOGNIZED_CLIENT","freight":"DELIVERY_GROUP","vat":{"enabled":false,"rateBps":1000}});
    for id in ["STORE","FACTORY"]{
        let channel=json!({"id":"c","name":"합성 경로","businessId":"b","platform":"발주서 접수",
            "defaultDispatchLocationId":id,"policy":policy});
        assert!(bando_data_access::validate_channel_policy_refs(&saved["settings"],&channel).is_ok());
    }
    assert_eq!(bando_data_access::backup_service::list_backups(&isolated.root).unwrap().len(),1);
    drop(conn);
    let mut conn=initialize_database(&isolated.root.join("state.sqlite")).unwrap();
    assert_eq!(get_snapshot(&conn).unwrap(),expected);
    assert!(!bando_data_access::legacy_directory_upgrade_needed(&expected["settings"]));
    assert!(!bando_data_access::migrate_legacy_sales_routes(&mut conn,&isolated.root).unwrap());
    // A later explicit selection on a reserved origin is never overwritten.
    let mut edited=saved.clone();
    edited["settings"]["dispatchLocations"][0]["fulfillmentMethods"]=json!(["DIRECT_HANDOVER"]);
    let edited=write_snapshot(&mut conn,edited,saved["revision"].as_u64().unwrap(),true).unwrap();
    assert!(!bando_data_access::migrate_legacy_sales_routes(&mut conn,&isolated.root).unwrap());
    assert_eq!(get_snapshot(&conn).unwrap(),edited);
}

#[test]
fn existing_pending_direct_route_recovers_missing_tariff_with_backup(){
    let (isolated,mut conn)=IsolatedDatabase::open();
    let initial=get_snapshot(&conn).unwrap();
    let mut fixture=stage_three(&initial,"POSTPAID");
    fixture["settings"]["dispatchLocations"]=json!([
        {"id":"STORE","name":"매장","mode":"DIRECT","active":true,"fulfillmentMethods":["PARCEL","QUICK"]},
        {"id":"FACTORY","name":"공장","mode":"REQUEST","active":true,"fulfillmentMethods":["PARCEL","QUICK"]}
    ]);
    fixture["settings"]["senderProfiles"]=json!([{
        "id":"sender:upgrade","name":"합성 기존 송하인","active":true,
        "legacyDefault":true,"address":"가상로 1","phone":"02-1234-5678"
    }]);
    fixture["settings"]["salesChannels"].as_array_mut().unwrap().push(json!({
        "id":"legacy-intake:DIRECT_SHIPMENT_V1","name":"직접발송","active":false,
        "showInReception":true,"legacyIntakeRoute":"DIRECT_SHIPMENT_V1",
        "businessId":"business:synthetic","senderId":"sender:upgrade","platform":"발주서 접수"
    }));
    fixture["shipping"]["amountTariffs"]=json!([{
        "id":"other-amount","name":"별도 운임","current":{"version":"other-v","at":"2026-12-14T00:00:00Z","freeThreshold":50000,"baseFee":2500},"history":[]
    }]);
    let before=write_snapshot(&mut conn,fixture,initial["revision"].as_u64().unwrap(),true).unwrap();
    assert_eq!(before["settings"]["legacySalesRoutesMigrated"],true);
    let metadata=bando_data_access::read_v2_settings_snapshot(&conn).unwrap();
    assert!(bando_data_access::legacy_directory_upgrade_needed(&metadata["settings"]));
    assert!(bando_data_access::migrate_legacy_sales_routes(&mut conn,&isolated.root).unwrap());
    let saved=get_snapshot(&conn).unwrap();
    let tariff=&saved["shipping"]["amountTariffs"][1];
    assert_eq!(tariff["id"],"legacy-direct-amount");
    assert_eq!(tariff["name"],"기본 소매 운임");
    assert_eq!(tariff["current"]["freeThreshold"],80000);
    assert_eq!(tariff["current"]["baseFee"],3000);
    assert_eq!(tariff["history"],json!([]));
    let mut expected=before.clone();
    expected["revision"]=json!(before["revision"].as_u64().unwrap()+1);
    expected["shipping"]["amountTariffs"].as_array_mut().unwrap().push(tariff.clone());
    expected["settings"]["salesChannels"][1]["policy"]=json!({
        "version":2,"transactionType":"B2C","fulfillmentMethod":"PARCEL_QUICK",
        "pricing":"RETAIL_PRICE","sender":"REGISTERED_SENDER",
        "freight":{"kind":"REGISTERED_TARIFF","tariffId":"legacy-direct-amount"},
        "vat":{"enabled":true,"rateBps":0}
    });
    expected["settings"]["salesChannels"][1]["active"]=json!(true);
    assert_eq!(saved,expected);
    assert_eq!(bando_data_access::backup_service::list_backups(&isolated.root).unwrap().len(),1);
    drop(conn);
    let mut conn=initialize_database(&isolated.root.join("state.sqlite")).unwrap();
    assert_eq!(get_snapshot(&conn).unwrap(),saved);
    assert!(!bando_data_access::migrate_legacy_sales_routes(&mut conn,&isolated.root).unwrap());
    assert_eq!(get_snapshot(&conn).unwrap(),saved);
    assert_eq!(bando_data_access::backup_service::list_backups(&isolated.root).unwrap().len(),1);
}

#[test]
fn legacy_directory_upgrade_preserves_auxiliary_receptions_and_unrelated_product_fields(){
    let (isolated,mut conn)=IsolatedDatabase::open();
    let initial=get_snapshot(&conn).unwrap();
    let mut fixture=stage_three(&initial,"POSTPAID");
    fixture["settings"]["defaultBusinessId"]=json!("business:synthetic");
    fixture["settings"]["dispatchLocations"]=json!([
        {"id":"STORE","name":"매장","mode":"DIRECT","active":true},
        {"id":"FACTORY","name":"공장","mode":"REQUEST","active":true,"fulfillmentMethods":["PARCEL","QUICK"]}
    ]);
    fixture["settings"]["senderProfiles"]=json!([{
        "id":"sender:upgrade","name":"합성 기존 송하인","active":true,
        "legacyDefault":true,"address":"가상로 1","phone":"02-1234-5678"
    }]);
    for (key,name) in [("AGENCY","기존 대리발송"),("DEALER","기존 대리점 납품"),
        ("DIRECT_SHIPMENT_V1","기존 직접발송")]{
        fixture["settings"]["salesChannels"].as_array_mut().unwrap().push(json!({
            "id":format!("legacy-intake:{key}"),"name":name,"active":false,
            "showInReception":true,"legacyIntakeRoute":key,"platform":"발주서 접수"
        }));
    }
    let persisted=write_snapshot(&mut conn,fixture,initial["revision"].as_u64().unwrap(),true).unwrap();
    // Reproduce a raw older deployment color, bypassing the current generic
    // writer's maintenance. Directory migration must not clear this value.
    let product_id=persisted["products"][0]["id"].as_str().unwrap();
    for table in ["core_products","product_index"]{
        conn.execute(&format!("UPDATE {table} SET payload=json_set(payload,'$.defaultColor','색상 미표기') WHERE id=?1"),
            [product_id]).unwrap();
    }
    let before=get_snapshot(&conn).unwrap();
    let mut draft=before["orders"][0].clone();
    draft["id"]=json!("auxiliary-draft");
    draft["salesChannelId"]=json!("legacy-intake:AGENCY");
    draft["confirmedAt"]=Value::Null;
    let draft_raw=draft.to_string();
    conn.execute("INSERT INTO reception_working_orders(id,changed_at,payload) VALUES (?1,?2,?3)",
        rusqlite::params!["auxiliary-draft","2026-12-15",draft_raw]).unwrap();
    let base=before["orders"][0].to_string();
    let mut edit=before["orders"][0].clone();
    edit["salesChannelId"]=json!("legacy-intake:DEALER");
    let edit_raw=edit.to_string();
    conn.execute("INSERT INTO reception_confirmed_edits(id,changed_at,base_payload,payload) VALUES (?1,?2,?3,?4)",
        rusqlite::params!["order:synthetic","2026-12-15",base,edit_raw]).unwrap();
    let archive=json!({"snapshot":{"salesChannelIds":["legacy-intake:DIRECT_SHIPMENT_V1"]}}).to_string();
    conn.execute("INSERT INTO receipt_archive(id,order_id,record) VALUES (?1,?2,?3)",
        rusqlite::params!["audit:auxiliary-legacy","order:synthetic",archive]).unwrap();
    assert!(bando_data_access::migrate_legacy_sales_routes(&mut conn,&isolated.root).unwrap());
    let mut expected=before.clone();
    expected["revision"]=json!(before["revision"].as_u64().unwrap()+1);
    expected["settings"]["dispatchLocations"][0]["fulfillmentMethods"]=json!(["PARCEL","QUICK"]);
    assert_eq!(get_snapshot(&conn).unwrap(),expected);
    // Preserve all auxiliary payloads, including the edit baseline, exactly.
    let actual_draft:String=conn.query_row("SELECT payload FROM reception_working_orders WHERE id='auxiliary-draft'",[],|r|r.get(0)).unwrap();
    let actual_edit:(String,String)=conn.query_row("SELECT base_payload,payload FROM reception_confirmed_edits WHERE id='order:synthetic'",[],|r|Ok((r.get(0)?,r.get(1)?))).unwrap();
    let actual_archive:String=conn.query_row("SELECT record FROM receipt_archive WHERE id='audit:auxiliary-legacy'",[],|r|r.get(0)).unwrap();
    assert_eq!(actual_draft,draft_raw);
    assert_eq!(actual_edit,(base,edit_raw));
    assert_eq!(actual_archive,archive);
    assert!(!bando_data_access::migrate_legacy_sales_routes(&mut conn,&isolated.root).unwrap());
    assert_eq!(get_snapshot(&conn).unwrap(),expected);
    assert_eq!(bando_data_access::backup_service::list_backups(&isolated.root).unwrap().len(),1);
}

#[test]
fn blocked_legacy_route_startup_does_not_hydrate_unrelated_tables(){
    let (isolated,mut conn)=IsolatedDatabase::open();
    let initial=get_snapshot(&conn).unwrap();
    let mut fixture=stage_three(&initial,"POSTPAID");
    fixture["settings"]["legacySalesRoutesMigrated"]=json!(true);
    fixture["settings"]["dispatchLocations"]=json!([
        {"id":"STORE","name":"매장","mode":"DIRECT","active":true,"fulfillmentMethods":["PARCEL","QUICK"]},
        {"id":"FACTORY","name":"공장","mode":"REQUEST","active":true,"fulfillmentMethods":["PARCEL","QUICK"]}
    ]);
    fixture["settings"]["salesChannels"].as_array_mut().unwrap().push(json!({
        "id":"legacy-intake:DIRECT_SHIPMENT_V1","name":"직접발송","active":false,
        "showInReception":true,"legacyIntakeRoute":"DIRECT_SHIPMENT_V1","platform":"발주서 접수"
    }));
    fixture["shipping"]["amountTariffs"]=json!([{
        "id":"legacy-direct-amount","name":"기본 소매 운임","active":true,
        "current":{"version":"legacy-v","at":"2026-12-14T00:00:00Z","freeThreshold":80000,"baseFee":3000},"history":[]
    }]);
    let before=write_snapshot(&mut conn,fixture,initial["revision"].as_u64().unwrap(),true).unwrap();
    assert!(bando_data_access::legacy_directory_upgrade_needed(&before["settings"]));
    assert!(!bando_data_access::migrate_legacy_sales_routes(&mut conn,&isolated.root).unwrap());
    assert_eq!(get_snapshot(&conn).unwrap(),before);
    // The old full snapshot requires core_orders. A blocked route without
    // seller/default sender and with an existing tariff does not.
    conn.execute_batch("PRAGMA foreign_keys=OFF; DROP TABLE core_orders;").unwrap();
    assert!(get_snapshot(&conn).is_err());
    assert!(!bando_data_access::migrate_legacy_sales_routes(&mut conn,&isolated.root).unwrap());
    assert!(bando_data_access::backup_service::list_backups(&isolated.root).unwrap().is_empty());
}

#[test]
fn corrected_legacy_sender_is_registered_by_normal_settings_save(){
    let (isolated,mut conn)=IsolatedDatabase::open();
    let initial=get_snapshot(&conn).unwrap();
    let mut fixture=stage_three(&initial,"POSTPAID");
    fixture["settings"]["senderName"]=json!("합성 기존 송하인");
    fixture["settings"]["senderAddress"]=json!("가상로 1");
    fixture["settings"]["senderPostcode"]=json!("12345");
    fixture["settings"]["senderPhone"]=json!("");
    fixture["settings"]["senderMobile"]=json!("");
    fixture["settings"]["senderProfiles"]=json!([]);
    let before=write_snapshot(&mut conn,fixture,initial["revision"].as_u64().unwrap(),true).unwrap();
    let mut row=bando_data_access::native_rules::sender_profile::legacy_sender_row(&before["settings"]);
    row["phone"]=json!("02-1234-5678");
    let draft=bando_data_access::prepare_legacy_sender_correction(&before["settings"],&row).unwrap();
    assert_eq!(draft["senderProfiles"],before["settings"]["senderProfiles"]);
    let mut changes=json!({});let mut expected=json!({});
    for key in ["senderName","senderAddress","senderPostcode","senderPhone","senderMobile","senderOfficialAddress","senderProfiles"]{
        changes[key]=draft[key].clone();expected[key]=before["settings"][key].clone();
    }
    let mut stale=expected.clone();stale["senderAddress"]=json!("다른 주소");
    // Force an actual address edit in the stale request; CAS may accept an
    // already-applied identical field, but never a third differing value.
    let mut stale_changes=changes.clone();stale_changes["senderAddress"]=json!("새 주소");
    assert!(bando_data_access::patch_settings_v2(&mut conn,true,&stale_changes,&stale).is_err());
    assert_eq!(get_snapshot(&conn).unwrap(),before);
    let saved=bando_data_access::patch_settings_v2(&mut conn,true,&changes,&expected).unwrap();
    assert_eq!(saved["settings"]["senderProfiles"].as_array().unwrap().len(),1);
    assert_eq!(saved["settings"]["senderProfiles"][0]["legacyDefault"],true);
    assert_eq!(saved["settings"]["senderProfiles"][0]["phone"],"02-1234-5678");
    assert_eq!(saved["settings"]["senderPhone"],"02-1234-5678");
    assert_eq!(saved["orders"],before["orders"]);
    assert_eq!(saved["workflow"],before["workflow"]);
    assert_eq!(saved["shipping"],before["shipping"]);
    drop(conn);
    let conn=initialize_database(&isolated.root.join("state.sqlite")).unwrap();
    assert_eq!(get_snapshot(&conn).unwrap(),saved);
}

#[test]
fn pending_bando_routes_use_configured_sender_and_reopen_without_manual_migration(){
    let (isolated,mut conn)=IsolatedDatabase::open();
    let initial=get_snapshot(&conn).unwrap();
    let mut fixture=stage_three(&initial,"POSTPAID");
    fixture["settings"]["legacySalesRoutesMigrated"]=json!(true);
    fixture["settings"]["defaultBusinessId"]=json!("business:synthetic");
    fixture["settings"]["businessProfiles"][0]["legacyCatalogKey"]=json!("BANDOSTAND");
    fixture["settings"]["businessProfiles"][0]["senderId"]=json!("sender:current");
    fixture["settings"]["senderProfiles"]=json!([{"id":"sender:current","name":"반도 발송처",
        "address":"가상로 1","phone":"02-1111-0000","active":true}]);
    let pending=[
        ("AGENCY","대리발송"),("DEALER","대리점 납품"),("DIRECT_SHIPMENT_V1","직접발송")
    ].map(|(key,name)|json!({"id":format!("legacy-intake:{key}"),"legacyIntakeRoute":key,
        "name":name,"active":false,"showInReception":true,"platform":"발주서 접수","businessId":"business:synthetic"}));
    fixture["settings"]["salesChannels"].as_array_mut().unwrap().extend(pending);
    let before=write_snapshot(&mut conn,fixture,initial["revision"].as_u64().unwrap(),true).unwrap();
    let metadata=bando_data_access::read_v2_settings_snapshot(&conn).unwrap();
    assert!(bando_data_access::legacy_directory_upgrade_needed(&metadata["settings"]));
    assert!(bando_data_access::migrate_legacy_sales_routes(&mut conn,&isolated.root).unwrap());
    let saved=get_snapshot(&conn).unwrap();
    let routes=saved["settings"]["salesChannels"].as_array().unwrap();
    assert_eq!(routes.len(),4);
    assert_eq!(routes[0],before["settings"]["salesChannels"][0]);
    for row in &routes[1..]{
        assert_eq!(row["active"],true,"{}",row["name"]);
        assert_eq!(row["showInReception"],true);
        assert_eq!(row["policy"]["version"],2);
        if row["legacyIntakeRoute"]!="AGENCY"{assert_eq!(row["senderId"],"sender:current");}
    }
    assert_eq!(saved["orders"],before["orders"]);
    assert_eq!(saved["workflow"],before["workflow"]);
    drop(conn);
    let mut conn=initialize_database(&isolated.root.join("state.sqlite")).unwrap();
    assert_eq!(get_snapshot(&conn).unwrap(),saved);
    assert!(!bando_data_access::migrate_legacy_sales_routes(&mut conn,&isolated.root).unwrap());
}

#[test]
fn legacy_sender_fields_upgrade_and_reopen_independently_of_sales_route_marker(){
    for (already_migrated,reuse,stored_name) in [
        (false,false,Some("합성 기존 송하인")),(true,false,Some("합성 기존 송하인")),
        (true,true,Some("합성 기존 송하인")),(false,false,Some("")),
        (true,false,None),(true,true,Some("   "))
    ]{
        let effective_name=stored_name.filter(|name|!name.trim().is_empty()).unwrap_or("반도스탠드");
        let (isolated,mut conn)=IsolatedDatabase::open();
        let initial=get_snapshot(&conn).unwrap();
        let mut fixture=stage_three(&initial,"POSTPAID");
        if !already_migrated{fixture["settings"].as_object_mut().unwrap().remove("legacySalesRoutesMigrated");}
        fixture["settings"]["dispatchLocations"]=json!([
            {"id":"STORE","name":"매장","mode":"DIRECT","active":true,"fulfillmentMethods":["PARCEL","QUICK"]},
            {"id":"FACTORY","name":"공장","mode":"REQUEST","active":true,"fulfillmentMethods":["PARCEL","QUICK"]}
        ]);
        let proof=json!({"postcode":"12345","verifiedAddress":"가상로 1 101호","matchedAddress":"가상로 1",
            "roadAddress":"가상로 1","detailAddress":"101호","roadAddressManagementNo":"synthetic-road",
            "verifiedAt":"2026-12-15T00:00:00Z"});
        let fields=json!({"senderAddress":"가상로 1 101호",
            "senderPostcode":"12345","senderPhone":"02-1234-5678","senderMobile":"010-1234-5678",
            "senderOfficialAddress":proof});
        for (key,value) in fields.as_object().unwrap(){fixture["settings"][key]=value.clone();}
        if let Some(name)=stored_name{fixture["settings"]["senderName"]=json!(name);}
        else{fixture["settings"].as_object_mut().unwrap().remove("senderName");}
        let unrelated=json!({"id":"unrelated","name":"별도 송하인","active":true,"address":"가상로 2","phone":"02-1111-2222"});
        fixture["settings"]["senderProfiles"]=json!([unrelated]);
        if reuse{
            fixture["settings"]["senderProfiles"].as_array_mut().unwrap().push(json!({
                "id":"existing-sender","alias":"기존 별칭","name":effective_name,"address":"가상로 1 101호",
                "postcode":"12345","phone":"02-1234-5678","mobile":"010-1234-5678","active":true
            }));
        }
        let before=write_snapshot(&mut conn,fixture,initial["revision"].as_u64().unwrap(),true).unwrap();
        let metadata=bando_data_access::read_v2_settings_snapshot(&conn).unwrap();
        assert!(bando_data_access::legacy_directory_upgrade_needed(&metadata["settings"]));
        assert!(bando_data_access::migrate_legacy_sales_routes(&mut conn,&isolated.root).unwrap());
        let saved=get_snapshot(&conn).unwrap();
        let mut expected_sender=json!({"id":if reuse{"existing-sender"}else{"legacy-intake:sender"},
            "name":effective_name,"address":"가상로 1 101호","postcode":"12345",
            "phone":"02-1234-5678","mobile":"010-1234-5678","officialAddress":proof,
            "legacyDefault":true,"active":true});
        if reuse{expected_sender["alias"]=json!("기존 별칭");}
        assert_eq!(saved["settings"]["senderProfiles"],json!([unrelated,expected_sender]));
        for (key,value) in fields.as_object().unwrap(){assert_eq!(&saved["settings"][key],value);}
        assert_eq!(saved["settings"].get("senderName"),before["settings"].get("senderName"));
        assert_eq!(saved["orders"],before["orders"]);
        assert_eq!(saved["workflow"],before["workflow"]);
        assert_eq!(saved["clients"],before["clients"]);
        assert_eq!(saved["settings"]["legacySalesRoutesMigrated"],true);
        if already_migrated{
            let mut expected=before.clone();
            expected["revision"]=json!(before["revision"].as_u64().unwrap()+1);
            expected["settings"]["senderProfiles"]=json!([unrelated,expected_sender]);
            assert_eq!(saved,expected,"sender-only recovery must not change other settings or data");
        }
        assert_eq!(bando_data_access::backup_service::list_backups(&isolated.root).unwrap().len(),1);
        drop(conn);
        let mut conn=initialize_database(&isolated.root.join("state.sqlite")).unwrap();
        assert_eq!(get_snapshot(&conn).unwrap(),saved);
        assert!(!bando_data_access::migrate_legacy_sales_routes(&mut conn,&isolated.root).unwrap());
        assert_eq!(get_snapshot(&conn).unwrap(),saved);
        assert_eq!(bando_data_access::backup_service::list_backups(&isolated.root).unwrap().len(),1);
        // A registered sender edited through the existing settings writer
        // remains the single identity on the following startup.
        let expected=json!({"senderProfiles":saved["settings"]["senderProfiles"]});
        let mut changed=expected.clone();
        changed["senderProfiles"][1]["phone"]=json!("02-2222-3333");
        let edited=bando_data_access::patch_settings_v2(&mut conn,true,&changed,&expected).unwrap();
        assert_eq!(edited["settings"]["senderProfiles"][1]["phone"],"02-2222-3333");
        assert_eq!(edited["settings"]["senderPhone"],saved["settings"]["senderPhone"],
            "ordinary profile edits must not rewrite the preserved import evidence");
        assert_eq!(edited["orders"],saved["orders"]);
        assert!(!bando_data_access::migrate_legacy_sales_routes(&mut conn,&isolated.root).unwrap());
        assert_eq!(get_snapshot(&conn).unwrap(),edited);
    }
}

#[test]
fn legacy_sender_recovery_keeps_incomplete_or_conflicting_values_for_review(){
    let base=json!({"settings":{"legacySalesRoutesMigrated":true,"senderName":"합성 기존 송하인",
        "senderAddress":"가상로 1","senderPostcode":"12345","senderPhone":"02-1234-5678",
        "senderProfiles":[]}});
    let row=json!({"id":"match","name":"합성 기존 송하인","address":"가상로 1","postcode":"12345",
        "phone":"02-1234-5678","active":true});
    let mut inactive=base.clone();
    inactive["settings"]["senderProfiles"]=json!([row]);
    inactive["settings"]["senderProfiles"][0]["active"]=json!(false);
    let mut ambiguous=base.clone();
    ambiguous["settings"]["senderProfiles"]=json!([row,row]);
    ambiguous["settings"]["senderProfiles"][1]["id"]=json!("second");
    let mut partial=base.clone();
    partial["settings"]["senderPhone"]=json!("");
    let mut invalid_proof=base.clone();
    invalid_proof["settings"]["senderOfficialAddress"]=json!({"postcode":"99999"});
    let mut occupied=base.clone();
    occupied["settings"]["senderProfiles"]=json!([{"id":"legacy-intake:sender","name":"다른 송하인"}]);
    let empty=json!({"settings":{"legacySalesRoutesMigrated":true,"senderName":"","senderAddress":"","senderPhone":""}});
    let mut blank_without_contact=partial.clone();
    blank_without_contact["settings"]["senderName"]=json!("");
    let mut blank_without_address=base.clone();
    blank_without_address["settings"]["senderName"]=json!("");
    blank_without_address["settings"]["senderAddress"]=json!("");
    for state in [inactive,ambiguous,partial,invalid_proof,occupied,empty,blank_without_contact,blank_without_address]{
        assert!(bando_data_access::prepare_legacy_sales_routes(&state).unwrap().is_none());
    }
}

#[test]
fn first_upgrade_backup_recovers_omitted_catalog_membership_and_price_tiers(){
    // Membership-only omission must reach recovery without the price-tier
    // preflight shortcut; a later revision still must reject stale proof.
    for (stale_proof,missing_price) in [(false,true),(false,false),(true,false)]{
        let (isolated,mut conn)=IsolatedDatabase::open();
        let initial=get_snapshot(&conn).unwrap();
        let mut fixture=stage_three(&initial,"POSTPAID");
        fixture["settings"].as_object_mut().unwrap().remove("legacySalesRoutesMigrated");
        fixture["settings"].as_object_mut().unwrap().remove("priceTiers");
        fixture["settings"]["dispatchLocations"]=json!([
            {"id":"STORE","name":"매장","mode":"DIRECT","active":true,"fulfillmentMethods":["PARCEL","QUICK"]},
            {"id":"FACTORY","name":"공장","mode":"REQUEST","active":true,"fulfillmentMethods":["PARCEL","QUICK"]}
        ]);
        fixture["settings"]["businessProfiles"][0]["legacyCatalogKey"]=json!("BANDOSTAND");
        fixture["settings"]["senderProfiles"]=json!([{
            "id":"sender:upgrade","name":"합성 기존 송하인","active":true,
            "legacyDefault":true,"address":"가상로 1","phone":"02-1234-5678"
        }]);
        let empty_index=fixture["products"].as_array().unwrap().iter().position(|row|
            row["catalog"]=="BANDOSTAND"&&bando_data_access::registered_product(row)&&row.get("salesChannelIds").is_none()).unwrap();
        fixture["products"][empty_index]["salesChannelIds"]=json!([]);
        let before=write_snapshot(&mut conn,fixture,initial["revision"].as_u64().unwrap(),true).unwrap();
        let complete=bando_data_access::prepare_legacy_sales_routes(&before).unwrap().unwrap();
        let mut old=complete.clone();
        if missing_price{old["settings"].as_object_mut().unwrap().remove("priceTiers");}
        let mut omitted=0;
        for (row,prior) in old["products"].as_array_mut().unwrap().iter_mut().zip(before["products"].as_array().unwrap()){
            if prior.get("salesChannelIds").is_none()&&row.get("salesChannelIds").is_some(){
                row.as_object_mut().unwrap().remove("salesChannelIds");
                omitted+=1;
            }
        }
        assert!(omitted>0);
        bando_data_access::backup_service::manual_backup(&conn,&isolated.root).unwrap();
        let mut old=write_snapshot(&mut conn,old,before["revision"].as_u64().unwrap(),true).unwrap();
        if stale_proof{
            let mut later=old.clone();
            later["settings"]["operatorName"]=json!("이관 후 변경");
            old=write_snapshot(&mut conn,later,old["revision"].as_u64().unwrap(),true).unwrap();
        }
        assert!(bando_data_access::legacy_directory_upgrade_needed(&old["settings"]));
        assert_eq!(bando_data_access::migrate_legacy_sales_routes(&mut conn,&isolated.root).unwrap(),!stale_proof);
        let saved=get_snapshot(&conn).unwrap();
        if stale_proof{assert_eq!(saved,old);}
        else{
            let mut expected=old.clone();
            expected["revision"]=json!(old["revision"].as_u64().unwrap()+1);
            expected["settings"]["priceTiers"]=complete["settings"]["priceTiers"].clone();
            expected["products"]=complete["products"].clone();
            assert_eq!(saved,expected);
            assert_eq!(saved["settings"]["priceTiers"][2]["name"],"반도매");
            assert_eq!(saved["products"][empty_index]["salesChannelIds"],json!([]));
        }
        assert_eq!(bando_data_access::backup_service::list_backups(&isolated.root).unwrap().len(),if stale_proof{1}else{2});
        drop(conn);
        let mut conn=initialize_database(&isolated.root.join("state.sqlite")).unwrap();
        assert_eq!(get_snapshot(&conn).unwrap(),saved);
        assert!(!bando_data_access::migrate_legacy_sales_routes(&mut conn,&isolated.root).unwrap());
        assert_eq!(get_snapshot(&conn).unwrap(),saved);
    }
}

#[test]
fn first_upgrade_backup_proves_untouched_inactive_dealer_but_not_later_user_edits(){
    let (isolated,mut conn)=IsolatedDatabase::open();
    let initial=get_snapshot(&conn).unwrap();
    let mut fixture=stage_three(&initial,"POSTPAID");
    fixture["settings"].as_object_mut().unwrap().remove("legacySalesRoutesMigrated");
    fixture["settings"]["defaultBusinessId"]=json!("business:synthetic");
    fixture["settings"]["businessProfiles"][0]["legacyCatalogKey"]=json!("BANDOSTAND");
    fixture["settings"]["senderProfiles"]=json!([{
        "id":"sender:upgrade","name":"합성 기존 송하인","active":true,
        "legacyDefault":true,"address":"가상로 1","phone":"02-1234-5678"
    }]);
    let before=write_snapshot(&mut conn,fixture,0,true).unwrap();
    let mut old=bando_data_access::prepare_legacy_sales_routes(&before).unwrap().unwrap();
    for row in old["settings"]["salesChannels"].as_array_mut().unwrap(){
        if matches!(row["legacyIntakeRoute"].as_str(),Some("AGENCY"|"DEALER"))&&row["policy"]["version"]==2{
            row["active"]=json!(false);
            if row["legacyIntakeRoute"]=="DEALER"{
                row["policy"].as_object_mut().unwrap().remove("fulfillmentMethods");
                row["policy"]["fulfillmentMethod"]=json!("PARCEL_QUICK");
            }
        }
    }
    bando_data_access::backup_service::manual_backup(&conn,&isolated.root).unwrap();
    let old=write_snapshot(&mut conn,old,before["revision"].as_u64().unwrap(),true).unwrap();
    assert!(bando_data_access::migrate_legacy_sales_routes(&mut conn,&isolated.root).unwrap());
    let repaired=get_snapshot(&conn).unwrap();
    for row in repaired["settings"]["salesChannels"].as_array().unwrap(){
        if row["legacyIntakeRoute"]=="DEALER"{
            assert_eq!(row["active"],true);
            assert_eq!(row["policy"]["fulfillmentMethods"],json!(["PARCEL","QUICK","DIRECT_HANDOVER"]));
        }
    }
    assert_eq!(repaired["orders"],old["orders"]);
    assert_eq!(repaired["products"],old["products"]);
    assert_eq!(repaired["workflow"],old["workflow"]);
    assert!(!bando_data_access::migrate_legacy_sales_routes(&mut conn,&isolated.root).unwrap());
    let mut edited=repaired.clone();
    let row=edited["settings"]["salesChannels"].as_array_mut().unwrap().iter_mut()
        .find(|row|row["legacyIntakeRoute"]=="DEALER").unwrap();
    row["active"]=json!(false);
    row["policy"].as_object_mut().unwrap().remove("fulfillmentMethods");
    row["policy"]["fulfillmentMethod"]=json!("PARCEL_QUICK");
    let edited=write_snapshot(&mut conn,edited,repaired["revision"].as_u64().unwrap(),true).unwrap();
    drop(conn);
    let mut conn=initialize_database(&isolated.root.join("state.sqlite")).unwrap();
    assert!(!bando_data_access::migrate_legacy_sales_routes(&mut conn,&isolated.root).unwrap());
    assert_eq!(get_snapshot(&conn).unwrap(),edited);
}

#[test]
fn upgrade_with_unresolved_or_existing_route_preserves_names_and_never_guesses_owner(){
    let untouched=json!({"settings":{"senderName":"","brandAccounts":{"BANDOSTAND":"","BANDOMALL":""}},"shipping":{}});
    assert!(bando_data_access::prepare_legacy_sales_routes(&untouched).unwrap().is_none());
    // Historical seed had a populated catalog/mapping and a freight epoch;
    // these alone must not make a blank directory an operational upgrade.
    let mut seed_only=untouched.clone();
    seed_only["products"]=json!([{"id":"seed","catalog":"BANDOSTAND"}]);
    seed_only["productMappings"]=json!({"old":"seed"});
    seed_only["shipping"]=json!({"epoch":1,"basisStartedAtByEpoch":{"1":"old"}});
    assert!(bando_data_access::prepare_legacy_sales_routes(&seed_only).unwrap().is_none());
    // A saved alias or freight group is independent proof of legacy use.
    // Both must survive intact; the modern initialization marker still
    // excludes newly created databases even after activity.
    for (domain,key,records) in [
        ("root","aliases",json!([{"id":"alias:old","alias":"합성 별칭","productId":"seed"}])),
        ("shipping","groups",json!([{"id":"group:old","name":"합성 운임 그룹"}])),
    ]{
        let mut used=seed_only.clone();
        if domain=="root"{used[key]=records.clone();}else{used[domain][key]=records.clone();}
        let migrated=bando_data_access::prepare_legacy_sales_routes(&used).unwrap().unwrap();
        assert_eq!(migrated["settings"]["legacySalesRoutesMigrated"],true);
        if domain=="root"{assert_eq!(migrated[key],records);}else{assert_eq!(migrated[domain][key],records);}
        assert_eq!(migrated["productMappings"],used["productMappings"]);
        assert!(bando_data_access::prepare_legacy_sales_routes(&migrated).unwrap().is_none());
        used["settings"]["legacySalesRoutesMigrated"]=json!(true);
        assert!(bando_data_access::prepare_legacy_sales_routes(&used).unwrap().is_none());
    }
    let mut configured=untouched.clone();
    configured["settings"]["excelDirectory"]=json!("synthetic-existing-directory");
    assert!(bando_data_access::prepare_legacy_sales_routes(&configured).unwrap().is_some());
    let before=json!({"settings":{"accounts":[{"id":"existing-account"}],
        "salesChannels":[{"id":"old","name":"대리발송","active":false}]},
        "orders":[],"clients":[],"shipping":{}});
    let next=bando_data_access::prepare_legacy_sales_routes(&before).unwrap().unwrap();
    assert_eq!(next["settings"]["salesChannels"].as_array().unwrap().len(),3);
    assert_eq!(next["settings"]["salesChannels"][0],before["settings"]["salesChannels"][0]);
    for row in &next["settings"]["salesChannels"].as_array().unwrap()[1..]{
        assert!(row.get("businessId").is_none()&&row.get("senderId").is_none()&&row.get("policy").is_none());
        assert_eq!(row["active"],false);
    }
    assert!(bando_data_access::prepare_legacy_sales_routes(&next).unwrap().is_none());
    let before=json!({"settings":{"senderName":"합성 기존 송하인","senderAddress":"가상로 1",
        "senderPostcode":"","senderPhone":"02-1234-5678","senderMobile":""},"shipping":{}});
    let next=bando_data_access::prepare_legacy_sales_routes(&before).unwrap().unwrap();
    let sender=&next["settings"]["senderProfiles"][0];
    assert_eq!(sender["legacyDefault"],true);
    assert_eq!(sender["id"],"legacy-intake:sender");
    assert_eq!(next["settings"]["salesChannels"][1]["senderId"],sender["id"]);
    assert_eq!(next["settings"]["salesChannels"][2]["senderId"],sender["id"]);
    for key in ["senderName","senderAddress","senderPostcode","senderPhone","senderMobile"]{
        assert_eq!(next["settings"][key],before["settings"][key]);
    }
}

#[test]
fn upgrade_repairs_only_existing_pending_routes_without_resetting_marker(){
    let before=json!({"settings":{
        "legacySalesRoutesMigrated":true,"defaultBusinessId":"b",
        "businessProfiles":[{"id":"b","name":"가상 사업자","legacyCatalogKey":"BANDOSTAND","active":true}],
        "accounts":[{"id":"a","bank":"가상 은행","number":"111","holder":"합성"}],
        "brandAccounts":{"BANDOSTAND":"a"},
        "senderProfiles":[{"id":"s","name":"합성 송하인","address":"가상로 1","phone":"02-1234-5678","legacyDefault":true,"active":true}],
        "salesChannels":[
            {"id":"legacy-intake:AGENCY","name":"수정된 기존 대리발송","active":false,"showInReception":false,"legacyIntakeRoute":"AGENCY","platform":"발주서 접수"},
            {"id":"legacy-intake:DEALER","name":"기존 납품","active":false,"legacyIntakeRoute":"DEALER","platform":"발주서 접수"},
            {"id":"legacy-intake:DIRECT_SHIPMENT_V1","name":"기존 직접발송","active":false,"legacyIntakeRoute":"DIRECT_SHIPMENT_V1","platform":"발주서 접수"},
            {"id":"custom","name":"다른 경로","active":false}
        ]},
        "products":[{"id":"p","salesChannelIds":["legacy-intake:AGENCY"]}],
        "orders":[],"workflow":{"shipments":[]},"shipping":{"amountTariffs":[
            {"id":"legacy-direct-amount","name":"기본 소매 운임","active":true,"current":{"version":"v","freeThreshold":80000,"baseFee":3000},"history":[]}
        ]}});
    let repaired=bando_data_access::prepare_legacy_sales_routes(&before).unwrap().unwrap();
    let rows=repaired["settings"]["salesChannels"].as_array().unwrap();
    assert_eq!(rows.len(),4);
    assert_eq!(rows[0]["policy"],json!({"version":2,"transactionType":"B2B","fulfillmentMethod":"PARCEL_QUICK",
        "pricing":"CLIENT_TIER","sender":"RECOGNIZED_CLIENT","freight":"DELIVERY_GROUP","vat":{"enabled":false,"rateBps":1000}}));
    assert_eq!(rows[0]["businessId"],"b");
    assert_eq!(rows[0]["accountId"],"a");
    assert_eq!(rows[0]["showInReception"],false);
    assert_eq!(rows[1]["businessId"],"b");
    assert_eq!(rows[1]["senderId"],"s");
    assert_eq!(rows[1]["accountId"],"a");
    assert_eq!(rows[1]["policy"],json!({"version":2,"transactionType":"B2B",
        "fulfillmentMethods":["PARCEL","QUICK","DIRECT_HANDOVER"],"pricing":"CLIENT_TIER",
        "sender":"REGISTERED_SENDER","freight":"DELIVERY_GROUP","vat":{"enabled":false,"rateBps":1000}}));
    assert_eq!(rows[2]["policy"],json!({"version":2,"transactionType":"B2C","fulfillmentMethod":"PARCEL_QUICK",
        "pricing":"RETAIL_PRICE","sender":"REGISTERED_SENDER","freight":{"kind":"REGISTERED_TARIFF","tariffId":"legacy-direct-amount"},
        "vat":{"enabled":true,"rateBps":0}}));
    assert_eq!(rows[2]["senderId"],"s");
    for (old,new) in before["settings"]["salesChannels"].as_array().unwrap().iter().zip(rows){
        for (key,value) in old.as_object().unwrap(){assert_eq!(&new[key],value);}
    }
    assert_eq!(rows[3],before["settings"]["salesChannels"][3]);
    for key in ["products","orders","workflow","shipping"]{assert_eq!(repaired[key],before[key]);}
    assert_eq!(repaired["settings"]["legacySalesRoutesMigrated"],true);
    assert!(bando_data_access::prepare_legacy_sales_routes(&repaired).unwrap().is_none());
    // Recover the old effective default and link the existing matching
    // registration before completing either company-sender route.
    let mut blank_name=before.clone();
    blank_name["settings"]["senderName"]=json!("");
    blank_name["settings"]["senderAddress"]=json!("가상로 1");
    blank_name["settings"]["senderPhone"]=json!("02-1234-5678");
    blank_name["settings"]["senderProfiles"][0]["name"]=json!("반도스탠드");
    blank_name["settings"]["senderProfiles"][0].as_object_mut().unwrap().remove("legacyDefault");
    let recovered=bando_data_access::prepare_legacy_sales_routes(&blank_name).unwrap().unwrap();
    assert_eq!(recovered["settings"]["senderProfiles"].as_array().unwrap().len(),1);
    assert_eq!(recovered["settings"]["senderProfiles"][0]["name"],"반도스탠드");
    assert_eq!(recovered["settings"]["senderProfiles"][0]["legacyDefault"],true);
    assert_eq!(recovered["settings"]["senderName"],"");
    assert_eq!(recovered["settings"]["salesChannels"],repaired["settings"]["salesChannels"]);
    assert!(bando_data_access::prepare_legacy_sales_routes(&recovered).unwrap().is_none());
    // Earlier settings saves may represent an unfilled account as an
    // explicit empty string. Repair it using the same rule as first upgrade.
    let mut blank_account=before.clone();
    blank_account["settings"]["salesChannels"][0]["accountId"]=json!("");
    blank_account["settings"]["salesChannels"][1]["accountId"]=json!("");
    let next=bando_data_access::prepare_legacy_sales_routes(&blank_account).unwrap().unwrap();
    assert_eq!(next["settings"]["salesChannels"][0]["accountId"],"a");
    assert_eq!(next["settings"]["salesChannels"][1]["accountId"],"a");
    assert!(bando_data_access::prepare_legacy_sales_routes(&next).unwrap().is_none());
    // A nonempty, independently registered account remains the operator's choice.
    let mut explicit_account=blank_account.clone();
    explicit_account["settings"]["accounts"].as_array_mut().unwrap().push(
        json!({"id":"other-account","bank":"가상 은행","number":"222","holder":"합성"}));
    explicit_account["settings"]["salesChannels"][0]["accountId"]=json!("other-account");
    let next=bando_data_access::prepare_legacy_sales_routes(&explicit_account).unwrap().unwrap();
    assert_eq!(next["settings"]["salesChannels"][0]["accountId"],"other-account");
    assert_eq!(next["settings"]["salesChannels"][1]["accountId"],"a");
    // Invalid explicitly persisted values are not missing strings that the
    // automatic repair can overwrite. Leave them for the existing validator.
    for (index,field) in [(0,"businessId"),(1,"senderId")]{
        let mut malformed=before.clone();
        malformed["settings"]["salesChannels"][index][field]=Value::Null;
        assert!(bando_data_access::prepare_legacy_sales_routes(&malformed).is_err());
    }
    let mut used=before.clone();
    used["orders"]=json!([{"id":"old","salesChannelId":"legacy-intake:AGENCY","confirmedAt":"2026-11-01"}]);
    let next=bando_data_access::prepare_legacy_sales_routes(&used).unwrap().unwrap();
    assert_eq!(next["settings"]["salesChannels"][0],used["settings"]["salesChannels"][0]);
    let mut edited=before.clone();
    edited["shipping"]["amountTariffs"][0]["current"]["baseFee"]=json!(4000);
    let next=bando_data_access::prepare_legacy_sales_routes(&edited).unwrap().unwrap();
    assert!(next["settings"]["salesChannels"][2].get("policy").is_none());
    assert_eq!(next["shipping"],edited["shipping"]);
    let mut inactive=before.clone();
    inactive["shipping"]["amountTariffs"][0]["active"]=json!(false);
    let next=bando_data_access::prepare_legacy_sales_routes(&inactive).unwrap().unwrap();
    assert!(next["settings"]["salesChannels"][2].get("policy").is_none());
    assert_eq!(next["shipping"],inactive["shipping"]);
    let mut collision=before.clone();
    collision["shipping"]["amountTariffs"][0]["id"]=json!("user-amount");
    let next=bando_data_access::prepare_legacy_sales_routes(&collision).unwrap().unwrap();
    assert!(next["settings"]["salesChannels"][2].get("policy").is_none());
    assert_eq!(next["shipping"],collision["shipping"]);
    let mut used_direct=before.clone();
    used_direct["shipping"]["amountTariffs"]=json!([]);
    used_direct["orders"]=json!([{"id":"old-direct","salesChannelId":"legacy-intake:DIRECT_SHIPMENT_V1","confirmedAt":"2026-11-01"}]);
    let next=bando_data_access::prepare_legacy_sales_routes(&used_direct).unwrap().unwrap();
    assert_eq!(next["settings"]["salesChannels"][2],used_direct["settings"]["salesChannels"][2]);
    assert_eq!(next["shipping"],used_direct["shipping"]);
    let mut deleted=before.clone();
    deleted["shipping"]["amountTariffs"]=json!([]);
    deleted["settings"]["salesChannels"].as_array_mut().unwrap().remove(2);
    let next=bando_data_access::prepare_legacy_sales_routes(&deleted).unwrap().unwrap();
    assert_eq!(next["shipping"],deleted["shipping"]);
    assert_eq!(next["settings"]["salesChannels"].as_array().unwrap().len(),3);
    let mut ambiguous=before.clone();
    ambiguous["settings"]["businessProfiles"][0].as_object_mut().unwrap().remove("legacyCatalogKey");
    ambiguous["settings"]["businessProfiles"].as_array_mut().unwrap().push(
        json!({"id":"other","name":"다른 사업자","active":true}));
    assert!(bando_data_access::prepare_legacy_sales_routes(&ambiguous).unwrap().is_none(),
        "an ambiguous owner must leave the already migrated snapshot unchanged");
}

#[test]
fn bando_pending_routes_complete_without_overwriting_manual_or_foreign_settings(){
    use bando_data_access::prepare_legacy_sales_routes as plan;
    let mut before=json!({"settings":{
        "legacySalesRoutesMigrated":true,"defaultBusinessId":"mall",
        "brandAccounts":{"BANDOSTAND":"old-account"},
        "accounts":[{"id":"old-account","bank":"합성은행","number":"123","holder":"합성"}],
        "businessProfiles":[{"id":"stand","name":"반도스탠드"},{"id":"mall","name":"반도몰"}],
        "salesChannels":[
            {"id":"legacy-intake:AGENCY","name":"대리발송","active":false,"showInReception":true,"legacyIntakeRoute":"AGENCY"},
            {"id":"legacy-intake:DEALER","name":"대리점 납품","active":false,"showInReception":true,"legacyIntakeRoute":"DEALER"},
            {"id":"legacy-intake:DIRECT_SHIPMENT_V1","name":"직접발송","active":false,"showInReception":true,"legacyIntakeRoute":"DIRECT_SHIPMENT_V1","platform":""},
            {"id":"manual","name":"일반 경로","active":false,"showInReception":false}
        ]},"orders":[{"id":"history","salesChannelId":"manual"}],"shipping":{"amountTariffs":[
            {"id":"legacy-direct-amount","name":"기본 소매 운임","active":true,"current":{"version":"v","freeThreshold":80000,"baseFee":3000},"history":[]}
        ]}});
    let blocked=plan(&before).unwrap().unwrap();
    let rows=&blocked["settings"]["salesChannels"];
    for index in 0..3{
        assert_eq!(rows[index]["businessId"],"stand");
        assert_eq!(rows[index]["platform"],"발주서 접수");
    }
    assert_eq!(rows[0]["active"],true);
    assert_eq!(rows[0]["policy"]["sender"],"RECOGNIZED_CLIENT");
    for index in 0..2{assert_eq!(rows[index]["accountId"],"old-account");}
    assert!(rows[2].get("accountId").is_none());
    for index in 1..3{
        assert_eq!(rows[index]["active"],false);
        assert!(rows[index].get("policy").is_none(),"no sender may be invented");
    }
    assert_eq!(rows[3],before["settings"]["salesChannels"][3]);
    assert_eq!(blocked["orders"],before["orders"]);
    // An existing, authorized sender is available in the old deployment.
    before["settings"]["senderProfiles"]=json!([{"id":"s","name":"합성 송하인",
        "address":"합성로 1","phone":"02-1234-5678","legacyDefault":true}]);
    let done=plan(&before).unwrap().unwrap();
    let rows=&done["settings"]["salesChannels"];
    for index in 0..3{assert_eq!(rows[index]["active"],true);}
    assert_eq!(rows[1]["senderId"],"s");
    assert_eq!(rows[2]["senderId"],"s");
    assert_eq!(rows[2]["policy"]["transactionType"],"B2C");
    assert_eq!(rows[2]["policy"]["freight"]["tariffId"],"legacy-direct-amount");
    assert_eq!(done["settings"]["defaultBusinessId"],"mall");
    assert!(plan(&done).unwrap().is_none());
    let recovered=plan(&blocked).unwrap();
    assert!(recovered.is_none(),"do not rewrite an unchanged incomplete row");
    let mut manual=before.clone();
    manual["settings"]["salesChannels"][0]=rows[0].clone();
    manual["settings"]["salesChannels"][0]["showInReception"]=json!(false);
    manual["settings"]["salesChannels"][2]["businessId"]=json!("mall");
    manual["settings"]["salesChannels"][2]["platform"]=json!("발주서 접수");
    let repaired=plan(&manual).unwrap().unwrap();
    assert_eq!(repaired["settings"]["salesChannels"][0],manual["settings"]["salesChannels"][0]);
    assert_eq!(repaired["settings"]["salesChannels"][2]["businessId"],"mall");
    let mut foreign=before.clone();
    foreign["settings"]["brandAccounts"]=json!({});
    assert!(plan(&foreign).unwrap().is_none(),
        "without evidence of the Bando deployment, do not change this snapshot");
    let mut new_install=before.clone();
    new_install["settings"]["salesChannels"]=json!([before["settings"]["salesChannels"][3]]);
    assert!(plan(&new_install).unwrap().is_none());
}

#[test]
fn upgrade_registers_two_legacy_sellers_and_four_distinct_b2b_routes(){
    let before=json!({"settings":{
        "senderName":"반도스탠드","senderAddress":"가상로 1","senderPhone":"02-1234-5678",
        "accounts":[{"id":"a","bank":"가상은행","number":"111","holder":"합성 계좌"},
            {"id":"b","bank":"가상은행","number":"222","holder":"합성 계좌"}],
        "brandAccounts":{"BANDOSTAND":"a","BANDOMALL":"b"}},
        "categories":[{"id":"catalog-root:BANDOSTAND","name":"반도스탠드","parentId":null},
            {"id":"catalog-root:BANDOMALL","name":"반도몰","parentId":null}],
        "products":[],"orders":[],"clients":[],"shipping":{}});
    let saved=bando_data_access::prepare_legacy_sales_routes(&before).unwrap().unwrap();
    let businesses=saved["settings"]["businessProfiles"].as_array().unwrap();
    let channels=saved["settings"]["salesChannels"].as_array().unwrap();
    assert_eq!(businesses.len(),2);
    assert_eq!(channels.len(),5);
    let sender=&saved["settings"]["senderProfiles"][0]["id"];
    for (key,name,account) in [("BANDOSTAND","반도스탠드","a"),("BANDOMALL","반도몰","b")]{
        let owner=businesses.iter().find(|b|b["legacyCatalogKey"]==key).unwrap();
        assert_eq!(owner["name"],name);
        assert!(owner.get("registrationNo").is_none());
        for (slot,label) in [("AGENCY","대리발송"),("DEALER","대리점 납품")]{
            let row=channels.iter().find(|r|r["id"]==format!("legacy-intake:{key}:{slot}")).unwrap();
            assert_eq!(row["name"],format!("{name} {label}"));
            assert_eq!(row["businessId"],owner["id"]);
            assert_eq!(row["accountId"],account);
            assert_eq!(row["legacyIntakeRoute"],slot);
            assert_eq!(row["platform"],"발주서 접수");
            assert_eq!(row["active"],true);
            let expected_sender=if slot=="DEALER"{"REGISTERED_SENDER"}else{"RECOGNIZED_CLIENT"};
            let mut policy=json!({"version":2,"transactionType":"B2B",
                "pricing":"CLIENT_TIER","sender":expected_sender,"freight":"DELIVERY_GROUP","vat":{"enabled":false,"rateBps":1000}});
            if slot=="DEALER"{policy["fulfillmentMethods"]=json!(["PARCEL","QUICK","DIRECT_HANDOVER"]);}
            else{policy["fulfillmentMethod"]=json!("PARCEL_QUICK");}
            assert_eq!(row["policy"],policy);
            if slot=="DEALER"{assert_eq!(&row["senderId"],sender);}
            else{assert!(row.get("senderId").is_none());}
        }
    }
    let direct=channels.iter().find(|r|r["id"]=="legacy-intake:DIRECT_SHIPMENT_V1").unwrap();
    assert_eq!(direct["businessId"],"legacy-intake:business:BANDOSTAND");
    assert!(direct.get("accountId").is_none());
    assert_eq!(direct["active"],true);
    assert_eq!(direct["policy"]["transactionType"],"B2C");
    assert_eq!(&direct["senderId"],sender);
    for key in ["products","categories","orders","clients"]{assert_eq!(saved[key],before[key]);}
    for key in ["accounts","brandAccounts","senderName","senderAddress","senderPhone"]{
        assert_eq!(saved["settings"][key],before["settings"][key]);
    }
    assert!(bando_data_access::prepare_legacy_sales_routes(&saved).unwrap().is_none());
    // A missing reserved ID already carried by a historical receipt must
    // not be recreated with a different meaning in the initial upgrade.
    let mut orphan=before.clone();
    orphan["orders"]=json!([{"id":"historical","confirmationSnapshot":{"data":{"salesChannelId":"legacy-intake:BANDOSTAND:AGENCY"}}}]);
    let next=bando_data_access::prepare_legacy_sales_routes(&orphan).unwrap().unwrap();
    assert!(!next["settings"]["salesChannels"].as_array().unwrap().iter()
        .any(|r|r["id"]=="legacy-intake:BANDOSTAND:AGENCY"));
    assert_eq!(next["orders"],orphan["orders"]);
    // An intentionally disabled configured route must never be reactivated on reopen.
    let mut disabled=saved.clone();
    disabled["settings"]["salesChannels"][0]["active"]=json!(false);
    assert!(bando_data_access::prepare_legacy_sales_routes(&disabled).unwrap().is_none());
    // An arbitrary configured ID carrying old provenance is not a reserved
    // recovery identity. It remains independent of the startup repair.
    let mut unrelated=disabled.clone();
    unrelated["settings"]["salesChannels"][0]["id"]=json!("custom-agency");
    assert!(bando_data_access::prepare_legacy_sales_routes(&unrelated).unwrap().is_none());
    let mut no_sender=before.clone();
    no_sender["settings"]["senderAddress"]=json!("");
    let next=bando_data_access::prepare_legacy_sales_routes(&no_sender).unwrap().unwrap();
    for row in next["settings"]["salesChannels"].as_array().unwrap(){
        if row["legacyIntakeRoute"]=="AGENCY"{
            assert_eq!(row["policy"]["sender"],"RECOGNIZED_CLIENT");
            assert_eq!(row["active"],true);
        }else{
            assert!(row.get("policy").is_none());
            assert_eq!(row["active"],false);
        }
    }
    let mut partial=saved.clone();
    partial["settings"]["senderProfiles"][0].as_object_mut().unwrap().remove("legacyDefault");
    for row in partial["settings"]["salesChannels"].as_array_mut().unwrap(){
        if row["legacyIntakeRoute"]=="DEALER"{
            row["active"]=json!(false);
            row.as_object_mut().unwrap().remove("policy");
            if row["id"]=="legacy-intake:BANDOMALL:DEALER"{row.as_object_mut().unwrap().remove("senderId");}
        }
    }
    fn dealer<'a>(state:&'a serde_json::Value,id:&str)->&'a serde_json::Value{
        let mut rows=state["settings"]["salesChannels"].as_array().unwrap().iter()
            .filter(|row|row["id"]==id);
        let row=rows.next().unwrap();
        assert!(rows.next().is_none());
        row
    }
    let stand="legacy-intake:BANDOSTAND:DEALER";
    let mall="legacy-intake:BANDOMALL:DEALER";
    // A unique exact match restores the default and both pending routes in one pass.
    let automatic=bando_data_access::prepare_legacy_sales_routes(&partial).unwrap().unwrap();
    assert_eq!(automatic["settings"]["senderProfiles"],saved["settings"]["senderProfiles"]);
    for id in [stand,mall]{
        assert_eq!(dealer(&automatic,id),dealer(&saved,id));
    }
    assert!(bando_data_access::prepare_legacy_sales_routes(&automatic).unwrap().is_none());

    // Incomplete historical data cannot supply a missing sender ID.
    partial["settings"]["senderAddress"]=json!("");
    let mut first=bando_data_access::prepare_legacy_sales_routes(&partial).unwrap().unwrap();
    assert_eq!(first["settings"]["senderProfiles"],partial["settings"]["senderProfiles"]);
    assert_eq!(dealer(&first,stand),dealer(&saved,stand));
    assert_eq!(dealer(&first,mall)["active"],false);
    assert!(dealer(&first,mall).get("policy").is_none());
    assert!(dealer(&first,mall).get("senderId").is_none());
    assert!(bando_data_access::prepare_legacy_sales_routes(&first).unwrap().is_none());
    first["settings"]["senderAddress"]=saved["settings"]["senderAddress"].clone();
    let second=bando_data_access::prepare_legacy_sales_routes(&first).unwrap().unwrap();
    assert_eq!(dealer(&second,stand),dealer(&first,stand));
    assert_eq!(dealer(&second,mall),dealer(&saved,mall));
    assert_eq!(second["settings"]["senderProfiles"],saved["settings"]["senderProfiles"]);
    assert!(bando_data_access::prepare_legacy_sales_routes(&second).unwrap().is_none());
    let mut conflict=before.clone();
    conflict["settings"]["businessProfiles"]=json!([{"id":"unverified","name":"반도스탠드","active":true}]);
    let next=bando_data_access::prepare_legacy_sales_routes(&conflict).unwrap().unwrap();
    assert_eq!(next["settings"]["businessProfiles"][0],conflict["settings"]["businessProfiles"][0]);
    assert_eq!(next["settings"]["businessProfiles"].as_array().unwrap().len(),2);
    assert!(!next["settings"]["salesChannels"].as_array().unwrap().iter()
        .any(|r|r["id"].as_str().is_some_and(|id|id.starts_with("legacy-intake:BANDOSTAND:"))));
}

#[test]
fn upgrade_stages_only_unconfigured_legacy_product_membership(){
    let before=json!({"settings":{"operatorName":"합성 담당자",
        "salesChannels":[{"id":"existing","name":"기존 경로","active":true}]},
        "categories":[{"id":"catalog-root:BANDOSTAND","name":"반도스탠드"},
            {"id":"catalog-root:BANDOMALL","name":"반도몰"}],
        "products":[
            {"id":"stand","catalog":"BANDOSTAND","origin":"STORE","updatedAt":"old","variants":[{"id":"v","retail":1000}]},
            {"id":"mall","catalog":"BANDOMALL","origin":"FACTORY","active":false,"saleStatus":"판매중지"},
            {"id":"linked","catalog":"BANDOSTAND","salesChannelIds":["existing"]},
            {"id":"explicit-empty","catalog":"BANDOMALL","salesChannelIds":[]},
            {"id":"deleted","catalog":"BANDOSTAND","deletedAt":"old"},
            {"id":"replaced","catalog":"BANDOMALL","supersededBy":"mall"},
            {"id":"demo","catalog":"BANDOSTAND","variants":[{"source":"DEMO"}]},
            {"id":"other","catalog":"other"},
            {"id":"unknown"},
            {"id":"malformed","catalog":"BANDOMALL","salesChannelIds":null}],
        "shipping":{},"orders":[],"clients":[]});
    let next=bando_data_access::prepare_legacy_sales_routes(&before).unwrap().unwrap();
    let mut expected=before["products"].clone();
    expected[0]["salesChannelIds"]=json!(["legacy-intake:BANDOSTAND:AGENCY","legacy-intake:BANDOSTAND:DEALER"]);
    expected[1]["salesChannelIds"]=json!(["legacy-intake:BANDOMALL:AGENCY","legacy-intake:BANDOMALL:DEALER"]);
    assert_eq!(next["products"],expected);
    assert!(bando_data_access::prepare_legacy_sales_routes(&next).unwrap().is_none());
    let mut collision=before.clone();
    collision["settings"]["salesChannels"].as_array_mut().unwrap().push(
        json!({"id":"unrelated","name":"반도스탠드 대리발송","active":false}));
    let next=bando_data_access::prepare_legacy_sales_routes(&collision).unwrap().unwrap();
    assert_eq!(next["products"][0]["salesChannelIds"],json!(["legacy-intake:BANDOSTAND:DEALER"]));
    assert_eq!(next["products"][1],expected[1]);
}

#[test]
fn upgrade_reuses_only_explicit_unique_b2b_accounts_and_preserves_registered_masters(){
    let policy=json!({"version":2,"transactionType":"B2B","fulfillmentMethod":"PARCEL_QUICK",
        "pricing":"CLIENT_TIER","sender":"RECOGNIZED_CLIENT","freight":"DELIVERY_GROUP",
        "vat":{"enabled":false,"rateBps":1000}});
    let before=json!({"settings":{
        "accounts":[{"id":"a","bank":"가상은행","number":"111","holder":"합성 계좌"},
            {"id":"b","bank":"가상은행","number":"222","holder":"합성 계좌"}],
        "brandAccounts":{"BANDOSTAND":"a","BANDOMALL":"b"},"defaultAccountId":"b",
        "businessProfiles":[{"id":"stand","name":"합성 사업자 1","legacyCatalogKey":"BANDOSTAND"},
            {"id":"mall","name":"합성 사업자 2","legacyCatalogKey":"BANDOMALL"}],
        "salesChannels":[{"id":"s1","name":"합성 B2B 1","businessId":"stand","active":false,"policy":policy},
            {"id":"s2","name":"합성 B2B 2","businessId":"mall","active":false,"policy":policy}],
        "priceTiers":[{"id":"wholesale","name":"도매","active":true},
            {"id":"retail","name":"소매","active":true},{"id":"semi","name":"사용자 가격","active":true},
            {"id":"price4","name":"가격4","active":false},{"id":"price5","name":"가격5","active":false}]},
        "shipping":{"amountTariffs":[{"id":"legacy-direct-amount","name":"기본 소매 운임",
            "current":{"version":"existing","at":"2026-12-01","freeThreshold":90000,"baseFee":3500},
            "history":[]}]}});
    let next=bando_data_access::prepare_legacy_sales_routes(&before).unwrap().unwrap();
    assert!(next["settings"]["salesChannels"][0].get("accountId").is_none());
    assert!(next["settings"]["salesChannels"][1].get("accountId").is_none());
    for row in next["settings"]["salesChannels"].as_array().unwrap().iter().skip(2){
        if row["legacyIntakeRoute"]=="DIRECT_SHIPMENT_V1"{
            assert!(row.get("accountId").is_none());
            continue;
        }
        if row["businessId"]=="stand"{assert_eq!(row["accountId"],"a");}
        if row["businessId"]=="mall"{assert_eq!(row["accountId"],"b");}
    }
    for key in ["accounts","brandAccounts","defaultAccountId","priceTiers","businessProfiles"]{
        assert_eq!(next["settings"][key],before["settings"][key]);
    }
    assert_eq!(next["shipping"],before["shipping"]);
    let mut ambiguous=before.clone();
    let mut duplicate=ambiguous["settings"]["salesChannels"][0].clone();
    duplicate["id"]=json!("another");duplicate["name"]=json!("다른 B2B");
    ambiguous["settings"]["salesChannels"].as_array_mut().unwrap().push(duplicate);
    ambiguous["settings"]["salesChannels"][1]["accountId"]=json!("a");
    let next=bando_data_access::prepare_legacy_sales_routes(&ambiguous).unwrap().unwrap();
    assert!(next["settings"]["salesChannels"][0].get("accountId").is_none());
    assert!(next["settings"]["salesChannels"][2].get("accountId").is_none());
    assert_eq!(next["settings"]["salesChannels"][1]["accountId"],"a");
    let mut fallback=before.clone();
    fallback["settings"]["brandAccounts"]=json!({"BANDOSTAND":"","BANDOMALL":""});
    let next=bando_data_access::prepare_legacy_sales_routes(&fallback).unwrap().unwrap();
    for row in next["settings"]["salesChannels"].as_array().unwrap(){
        if row["id"].as_str().is_some_and(|id|id.starts_with("legacy-intake:BANDOSTAND:")){
            assert_eq!(row["accountId"],"b");
        }
        if row["businessId"]=="mall"{assert!(row.get("accountId").is_none(),
            "the historical automatic mall payment message had no common fallback");}
    }
    let mut explicit=before.clone();
    explicit["settings"]["salesChannels"][0]["legacyIntakeRoute"]=json!("AGENCY");
    let mut dealer=explicit["settings"]["salesChannels"][0].clone();
    dealer["id"]=json!("dealer");dealer["name"]=json!("합성 납품");
    dealer["legacyIntakeRoute"]=json!("DEALER");
    explicit["settings"]["salesChannels"].as_array_mut().unwrap().push(dealer);
    let next=bando_data_access::prepare_legacy_sales_routes(&explicit).unwrap().unwrap();
    assert_eq!(next["settings"]["salesChannels"][0]["accountId"],"a");
    assert_eq!(next["settings"]["salesChannels"][2]["accountId"],"a");
    let mut explicitly_empty=explicit.clone();
    explicitly_empty["settings"]["salesChannels"][0]["accountId"]=json!("");
    let next=bando_data_access::prepare_legacy_sales_routes(&explicitly_empty).unwrap().unwrap();
    assert_eq!(next["settings"]["salesChannels"][0],explicitly_empty["settings"]["salesChannels"][0]);
    let mut history=explicit.clone();
    history["orders"]=json!([{"confirmationSnapshot":{"data":{"salesChannelId":"s1"}}}]);
    let next=bando_data_access::prepare_legacy_sales_routes(&history).unwrap().unwrap();
    assert!(next["settings"]["salesChannels"][0].get("accountId").is_none());
    assert_eq!(next["settings"]["salesChannels"][2]["accountId"],"a");
    let mut inherited=before.clone();
    inherited["settings"]["businessProfiles"][0]["accountId"]=json!("b");
    inherited["settings"]["brandAccounts"]["BANDOMALL"]=json!("missing");
    let next=bando_data_access::prepare_legacy_sales_routes(&inherited).unwrap().unwrap();
    assert!(next["settings"]["salesChannels"][0].get("accountId").is_none());
    assert!(next["settings"]["salesChannels"][1].get("accountId").is_none());
    let mut collision=before.clone();
    collision["shipping"]["amountTariffs"][0]["id"]=json!("other-tariff");
    let next=bando_data_access::prepare_legacy_sales_routes(&collision).unwrap().unwrap();
    assert_eq!(next["shipping"],collision["shipping"]);
}

#[test]
fn existing_three_sales_routes_register_through_settings_cas_and_reopen(){
    let (isolated,mut conn)=IsolatedDatabase::open();
    let initial=get_snapshot(&conn).unwrap();
    // Keep a real, previously confirmed legacy order and its master links.
    // Only the test fixture supplies the actual selected references.
    let mut fixture=stage_three(&initial,"POSTPAID");
    fixture["settings"]["senderProfiles"]=json!([{
        "id":"sender:registration","name":"합성 등록 송하인","active":true,
        "address":"가상로 1","phone":"02-1234-5678"
    }]);
    let records=&mut fixture["shipping"]["amountTariffs"];
    if records.is_null(){*records=json!([]);}
    let records=records.as_array_mut().unwrap();
    if !records.iter().any(|r|r["id"]=="legacy-direct-amount"){
        records.push(json!({"id":"legacy-direct-amount","name":"기본 소매 운임","active":true,
            "current":{"version":"registration-direct-tariff","at":"2026-11-25",
                "freeThreshold":80000,"baseFee":3000},"history":[]}));
    }
    let before=write_snapshot(&mut conn,fixture,0,true).unwrap();
    let mut channels=before["settings"]["salesChannels"].as_array().unwrap().clone();
    for (key,label,consumer,registered_sender) in [
        ("AGENCY","대리발송",false,false),
        ("DEALER","대리점 납품",false,true),
        ("DIRECT_SHIPMENT_V1","직접발송",true,true),
    ]{
        let mut row=json!({
            "id":format!("registration:{key}"),"name":label,
            "legacyIntakeRoute":key,"active":false,"showInReception":true,
            "businessId":"business:synthetic",
            "platform":"발주서 접수",
            "policy":{"version":2,"transactionType":if consumer{"B2C"}else{"B2B"},
                "fulfillmentMethod":"PARCEL_QUICK",
                "pricing":if consumer{"RETAIL_PRICE"}else{"CLIENT_TIER"},
                "sender":if registered_sender{"REGISTERED_SENDER"}else{"RECOGNIZED_CLIENT"},
                "freight":if consumer{json!({"kind":"REGISTERED_TARIFF","tariffId":"legacy-direct-amount"})}else{json!("DELIVERY_GROUP")},
                "vat":{"enabled":consumer,"rateBps":if consumer{0}else{1000}}}
        });
        if registered_sender{row["senderId"]=json!("sender:registration");}
        channels.push(row);
    }
    let changes=json!({"salesChannels":channels});
    let expected=json!({"salesChannels":before["settings"]["salesChannels"]});
    // This is the ordinary production settings mutation.
    let saved=bando_data_access::patch_settings_v2(&mut conn,true,&changes,&expected)
        .expect("three explicitly mapped inactive sales routes can be registered");
    let mut exact=before.clone();
    exact["revision"]=json!(before["revision"].as_u64().unwrap()+1);
    exact["settings"]["salesChannels"]=changes["salesChannels"].clone();
    assert_eq!(saved,exact);
    drop(conn);
    let mut reopened=initialize_database(&isolated.root.join("state.sqlite")).unwrap();
    assert_eq!(get_snapshot(&reopened).unwrap(),exact);
    let expected=json!({"salesChannels":exact["settings"]["salesChannels"]});
    let mut activated=expected.clone();
    for row in activated["salesChannels"].as_array_mut().unwrap().iter_mut().filter(|r|
        r["id"].as_str().is_some_and(|id|id.starts_with("registration:"))){
        row["active"]=json!(true);
    }
    let active=bando_data_access::patch_settings_v2(&mut reopened,true,&activated,&expected).unwrap();
    assert_eq!(active["settings"]["salesChannels"],activated["salesChannels"]);
    assert_eq!(active["revision"],exact["revision"].as_u64().unwrap()+1);
    assert_eq!(active["orders"],exact["orders"]);
    assert_eq!(active["workflow"],exact["workflow"]);
    assert_eq!(get_snapshot(&reopened).unwrap(),active);
    let expected=activated;
    let mut duplicate=expected.clone();
    let mut row=duplicate["salesChannels"][1].clone();
    row["id"]=json!("registration:duplicate");row["name"]=json!("중복 연결 검증");
    duplicate["salesChannels"].as_array_mut().unwrap().push(row);
    assert!(bando_data_access::patch_settings_v2(&mut reopened,true,&duplicate,&expected).is_err());
    let mut unlinked=expected.clone();
    unlinked["salesChannels"][2]["senderId"]=json!("missing-sender");
    assert!(bando_data_access::patch_settings_v2(&mut reopened,true,&unlinked,&expected).is_err());
    assert_eq!(get_snapshot(&reopened).unwrap(),active,
        "duplicate slot or missing master must not modify stored orders or settings");
}

#[test]
fn current_sales_channel_receipts_commit_and_reopen_through_existing_lifecycle(){
    receipt_lifecycle_sqlite(Some("B2B"),"PARCEL",false,false);
    receipt_lifecycle_sqlite(Some("B2C"),"PARCEL",false,false);
    // The missing existing dealer-delivery equivalent uses the registered
    // sender and the real confirmation-button action, not a bank receipt.
    receipt_lifecycle_sqlite(Some("B2B"),"PARCEL",true,false);
    receipt_lifecycle_sqlite(Some("B2B"),"PARCEL_QUICK",false,false);
    receipt_lifecycle_sqlite(Some("B2B"),"PARCEL_QUICK",true,false);
    receipt_lifecycle_sqlite(Some("B2C"),"PARCEL_QUICK",false,false);
    // Same mixed direct-shipment lifecycle, but an explicitly verified
    // already-paid order with no registered bank account.
    receipt_lifecycle_sqlite(Some("B2C"),"PARCEL_QUICK",false,true);
}

// Reuse the existing full native SQLite lifecycle rather than construct a
// separate persistence engine or duplicate the legacy workflow assertions.
fn receipt_lifecycle_sqlite(transaction:Option<&str>,method:&str,dealer_delivery:bool,external_payment:bool){
    receipt_lifecycle_with_freight_terms(transaction,method,dealer_delivery,external_payment,false,false,false,false,false);
}

#[test]
fn native_client_freight_waiver_preserves_factory_cost_through_settlement(){
    receipt_lifecycle_with_freight_terms(Some("B2B"),"PARCEL",false,false,true,false,false,false,false);
}

#[test]
fn native_corrected_official_address_reaches_factory_export_and_reopen(){
    receipt_lifecycle_with_freight_terms(Some("B2B"),"PARCEL",false,false,false,true,false,false,false);
}

#[test]
fn native_client_special_price_save_remove_and_frozen_billing(){
    receipt_lifecycle_with_freight_terms(Some("B2B"),"PARCEL",false,false,false,false,true,false,false);
}

#[test]
fn native_po_sender_precedence_reaches_factory_export_after_client_change(){
    receipt_lifecycle_with_freight_terms(Some("B2B"),"PARCEL",false,false,false,false,false,true,false);
}

#[test]
fn native_amount_tariff_threshold_reaches_receipt_notice_and_settlement(){
    receipt_lifecycle_with_freight_terms(Some("B2C"),"PARCEL",false,false,false,false,false,false,true);
}

fn receipt_lifecycle_with_freight_terms(transaction:Option<&str>,method:&str,dealer_delivery:bool,external_payment:bool,waived:bool,correct_address:bool,verify_special:bool,verify_sender:bool,verify_tariff:bool){
    let current=transaction.is_some();
    let consumer=transaction==Some("B2C");
    let pickup=matches!(method,"PICKUP"|"DIRECT_HANDOVER");
    let mixed=method=="PARCEL_QUICK";
    let button_payment=dealer_delivery||mixed;
    let prepaid=consumer||button_payment;
    let registered_sender=consumer||dealer_delivery;
    let charge=if pickup||verify_tariff{0}else{3000};
    let verify_vat=transaction==Some("B2B")&&method=="PARCEL"&&dealer_delivery;
    let vat=if verify_vat{3000}else{0};
    let billed_charge=if waived{0}else{charge};
    let total=30000+billed_charge+vat;
    let verify_customer_tier=transaction==Some("B2B")&&method=="PARCEL"&&!dealer_delivery&&!waived&&!verify_special&&!verify_sender;
    let (isolated,mut conn)=IsolatedDatabase::open();
    let mut initial=get_snapshot(&conn).expect("initial relational SQLite snapshot");
    let product_id=initial["products"][0]["id"].as_str().unwrap().to_owned();
    let variant_id=initial["products"][0]["variants"][0]["id"].as_str().unwrap().to_owned();
    let product_name=initial["products"][0]["name"].as_str().unwrap().to_owned();
    let product_color=initial["products"][0]["variants"][0]["color"].as_str().unwrap().to_owned();
    assert_eq!(initial["products"][0]["variants"].as_array().unwrap().len(),1);
    // The seed is intentionally catalog-only. Give this isolated fixture one
    // valid priced variant and one existing operational client.
    initial["products"][0]["variants"][0]["wholesale"]=json!(if verify_customer_tier||verify_special{21000}else{30000});
    initial["products"][0]["variants"][0]["retail"]=json!(30000);
    // Reproduce a retail-price dealer requesting AGENCY shipment, with
    // no house sender information registered anywhere in settings.
    for key in ["senderAddress","senderPhone","senderMobile","senderPostcode"]{
        initial["settings"][key]=json!("");
    }
    let client=json!({
        "id":"client:unconfirmed-draft",
        "name":"합성 미확정 거래처",
        "tier":"retail",
        "payment":if button_payment{"PREPAID"}else{"POSTPAID"},
        "shippingFeeExcluded":waived,
        "defaultApplyVat":if verify_vat{Value::Null}else{json!(false)},
        "address":"서울특별시 강남구 테헤란로 123",
        "phone":"02-1234-5678",
        "mobile":"",
        "preferredAccountId":if external_payment{""}else{"account:lifecycle"},
        "overrides":{},
        "active":true
    });
    initial["clients"].as_array_mut().unwrap().push(client.clone());
    initial["settings"]["accounts"]=if external_payment{json!([])}else{
        json!([{"id":"account:lifecycle","bank":"가상은행","holder":"합성 계좌","number":"123-456"}])
    };
    if verify_customer_tier{
        initial["settings"]["accounts"].as_array_mut().unwrap().extend([
            json!({"id":"account:route","bank":"Route Bank","holder":"Route Holder","number":"937-001"}),
            json!({"id":"account:new-client","bank":"Updated Bank","holder":"Updated Holder","number":"937-002"})
        ]);
    }
    // The approved B2B confirmation contract requires an explicitly linked
    // active channel. Keep the original lifecycle and sender assertions.
    initial["settings"]["businessProfiles"]=json!([{"id":"business:lifecycle","name":"합성 사업자","active":true,
        "accountId":if external_payment{""}else{"account:lifecycle"}}]);
    let channel_base=json!({"id":"channel:lifecycle","name":"합성 판매 경로","platform":"B2B 접수",
        "businessId":"business:lifecycle","active":true});
    initial["settings"]["salesChannels"]=if current{json!([])}else{json!([channel_base.clone()])};
    // Explicit current reception must also support products not registered
    // for the selected channel, as approved. Old AUTO remains linked.
    initial["products"][0]["salesChannelIds"]=if current{json!([])}else{json!(["channel:lifecycle"])};
    if current{
        initial["settings"]["dispatchLocations"]=json!([
            {"id":"STORE","name":"매장","active":true,"mode":"DIRECT","fulfillmentMethods":["PARCEL"]},
            {"id":"FACTORY","name":"공장","active":true,"mode":"REQUEST","fulfillmentMethods":if method=="DIRECT_HANDOVER"{json!(["PARCEL","DIRECT_HANDOVER"])}else if mixed{json!(["PARCEL","PICKUP","QUICK"])}else{json!(["PARCEL","PICKUP"])}}
        ]);
        initial["settings"]["senderProfiles"]=json!([{"id":"sender:lifecycle","active":true,
            "name":if dealer_delivery{json!("합성 등록 송하인")}else{client["name"].clone()},
            "address":client["address"],"phone":client["phone"]}]);
    }
    if consumer&&(mixed||verify_tariff){
        // Use the existing direct-shipment tariff, not a new parcel-group
        // tariff. The isolated fixture is never a production registration.
        let records=&mut initial["shipping"]["amountTariffs"];
        if records.is_null(){*records=json!([]);}
        let records=records.as_array_mut().unwrap();
        if !records.iter().any(|r|r["id"]=="legacy-direct-amount"){
            records.push(json!({"id":"legacy-direct-amount","name":"기본 소매 운임","active":true,
                "current":{"version":"lifecycle-direct-tariff","at":"2026-11-25","freeThreshold":80000,"baseFee":3000},"history":[]}));
        }
    }
    let mut saved=write_snapshot(&mut conn,initial,0,true)
        .expect("synthetic client and price fixture must persist");
    if let Some(transaction)=transaction{
        let mut channel=channel_base;
        // Intake uses the sales path account, not the tax invoice business profile.
        if !external_payment{channel["accountId"]=json!(if verify_customer_tier{"account:route"}else{"account:lifecycle"});}
        channel["active"]=json!(false);
        channel["showInReception"]=json!(true);
        channel["policy"]=json!({"version":2,"transactionType":transaction,"fulfillmentMethod":method,
            "pricing":if consumer{json!({"kind":"REGISTERED_TIER","tierId":"retail"})}else if verify_customer_tier||verify_special{json!({"kind":"REGISTERED_TIER","tierId":"wholesale"})}else{json!("CLIENT_TIER")},
            "sender":if pickup{Value::Null}else if registered_sender{json!("REGISTERED_SENDER")}else{json!("RECOGNIZED_CLIENT")},
            "freight":if pickup{Value::Null}else if consumer&&(mixed||verify_tariff){
                json!({"kind":"REGISTERED_TARIFF","tariffId":"legacy-direct-amount"})
            }else{json!("DELIVERY_GROUP")},
            "vat":{"enabled":consumer&&mixed,"rateBps":if consumer&&mixed{0}else{1000}}});
        if verify_vat{
            channel["policy"]["vat"]["lineRules"]=json!({
                "itemInputIncluded":false,"freightInputIncluded":false,
                "itemDefaultIncluded":true,"freightDefaultIncluded":false,"chargeByTradeMode":true});
        }
        // Every current-policy lifecycle uses an admitted current platform;
        // only the historical baseline retains the legacy B2B identity.
        channel["platform"]=json!("발주서 접수");
        channel["defaultDispatchLocationId"]=json!("FACTORY");
        if registered_sender&&!pickup{channel["senderId"]=json!("sender:lifecycle");}
        // Register each actual lifecycle policy through the production
        // settings CAS, not through a synthetic whole-row SQL injection.
        let prior=saved.clone();
        let expected=json!({"salesChannels":prior["settings"]["salesChannels"]});
        let changes=json!({"salesChannels":[channel.clone()]});
        let staged=bando_data_access::patch_settings_v2(&mut conn,true,&changes,&expected)
            .expect("current lifecycle settings must be valid at the real registration boundary");
        assert_eq!(staged["settings"]["salesChannels"],changes["salesChannels"]);
        assert_eq!(staged["orders"],prior["orders"]);
        assert_eq!(staged["workflow"],prior["workflow"]);
        assert_eq!(staged["revision"],prior["revision"].as_u64().unwrap()+1);
        assert_eq!(get_snapshot(&conn).unwrap(),staged);
        // Exercise the same production settings transaction for activation.
        let expected=json!({"salesChannels":staged["settings"]["salesChannels"]});
        let mut activated=expected.clone();
        activated["salesChannels"][0]["active"]=json!(true);
        saved=bando_data_access::patch_settings_v2(&mut conn,true,&activated,&expected)
            .expect("registered current policy must activate through settings CAS");
        assert_eq!(saved["revision"],staged["revision"].as_u64().unwrap()+1);
        assert_eq!(saved["workflow"],staged["workflow"]);
        assert_eq!(saved["orders"],staged["orders"]);
        assert_eq!(get_snapshot(&conn).unwrap(),saved);
        assert_eq!(saved["settings"]["salesChannels"],activated["salesChannels"]);
        assert_eq!(saved["settings"]["salesChannels"][0]["policy"]["version"],2);
        assert!(saved["orders"].as_array().unwrap().is_empty());
    }

    let at="2026-11-25T10:00:00+09:00";
    let raw=if verify_sender{
        "송하인: 가상악기사 연락처: 02-7777-8888
보내는곳: 서울특별시 마포구 월드컵로 20
수취인: 김테스트
서울특별시 강남구 테헤란로 123, 4층
010-1234-5678"
    }else{"합성 상품 1개 수취인 김테스트"};
    let po_sender=json!({"name":"가상악기사","address":"서울특별시 마포구 월드컵로 20","phone":"02-7777-8888"});
    let mut draft=json!({
        "id":"order:unconfirmed-draft",
        "businessId":"business:lifecycle",
        "salesChannelId":"channel:lifecycle",
        "salesChannelSelection":"AUTO",
        "receptionVersion":1,
        "clientId":client["id"],
        "orderType":"AGENCY",
        "raw":raw,
        "createdAt":at,
        "updatedAt":at,
        "confirmedAt":null,
        "status":"REVIEW",
        "recipients":[{
            "id":"recipient:unconfirmed-draft",
            "name":"김테스트",
            "address":"서울특별시 강남구 테헤란로 123, 4층",
            "addressStatus":"COMPLETE",
            "phone":"010-1234-5678",
            "mobile":"",
            "note":"",
            "freightCode":"010",
            "dispatchOrigin":"FACTORY",
            "vatDefault":false,
            "vatOverride":false,
            "items":[{
                "id":"item:unconfirmed-draft",
                "productId":product_id,
                "variantId":variant_id,
                "name":product_name,
                "color":product_color,
                "quantity":1,
                "quantityConfirmed":true,
                "unitPrice":30000,
                "manualUnitPrice":30000,
                "origin":"FACTORY"
            }]
        }],
        "applyVat":false,
        "freightCode":"010",
        "shippingFee":0,
        "shippingVersion":null,
        "vatAmount":null,
        "pricesLocked":false,
        "clientSnapshot":null,
        "senderSnapshot":null,
        "receipt":null,
        "confirmationSnapshot":null,
        "rawCorrections":[]
    });
    if current{
        draft["salesChannelSelection"]=json!("MANUAL");
        // Use the explicit selected route rather than the legacy AUTO inference.
        if dealer_delivery{draft["orderType"]=json!("DEALER");}
        if consumer{
            draft["orderType"]=json!("RETAIL");
            draft["directShipmentVersion"]=json!(1);
            draft["clientId"]=json!("");
            draft["clientSnapshot"]=business_core::rules::direct_shipment_party(&saved);
        }
        let mut buyer=if consumer{draft["clientSnapshot"].clone()}else{client.clone()};
        if pickup{
            draft["recipients"][0]["address"]=json!("");
            draft["recipients"][0]["addressStatus"]=json!("INCOMPLETE");
            if method=="DIRECT_HANDOVER"{
                draft["recipients"][0]["fulfillmentMethod"]=json!("PICKUP");
                draft["recipients"][0]["freightCode"]=json!("020");
            }
        }else{draft["recipients"][0]["shippingCharges"]=json!({"FACTORY":charge});}
        if mixed{
            let mut quick=draft["recipients"][0].clone();
            quick["id"]=json!("recipient:unconfirmed-draft-quick");
            quick["name"]=json!("합성 퀵 수취인");
            quick["items"][0]["id"]=json!("item:unconfirmed-draft-quick");
            quick["quickDelivery"]=json!(true);
            quick["shippingCharges"]=json!({"FACTORY":25000});
            draft["recipients"].as_array_mut().unwrap().push(quick);
        }
        if consumer&&mixed{
            // Compare the unconfirmed old direct-shipment quote on the same
            // inputs, with no v2 policy or manual parcel freight override.
            // No historical or production record is modified.
            draft["recipients"][0].as_object_mut().unwrap().remove("shippingCharges");
            let mut legacy_state=saved.clone();
            legacy_state["settings"]["salesChannels"][0].as_object_mut().unwrap().remove("policy");
            let old=rust("calculate_reception_quote",json!({"state":legacy_state,"order":draft,"client":buyer}))
                .expect("legacy direct shipment must retain mixed quote");
            assert_eq!(old["totals"]["total"],88000);
            assert_eq!(old["freightLines"][0]["appliedCharge"],3000);
            assert_eq!(old["freightLines"][1]["appliedCharge"],25000);
        }
        if verify_tariff{
            // Remove the manual charge: this is the automatic retail tariff.
            draft["recipients"][0].as_object_mut().unwrap().remove("shippingCharges");
            let quote=|state:&Value,charge:i64|{
                let q=rust("calculate_reception_quote",json!({"state":state,"order":draft,"client":buyer})).unwrap();
                assert_eq!(q["totals"]["subtotal"],30000);
                assert_eq!(q["freightLines"][0]["appliedCharge"],charge);
                assert_eq!(q["totals"]["total"],30000+charge);
            };
            quote(&saved,3000);
            // The same shared native payload builder, rule and checked
            // transaction as the freight management Save button.
            for (threshold,expected) in [(30000,0),(30001,3000),(30000,0)]{
                let previous=saved.clone();
                saved=bando_data_access::update_v2_entity_if_changed(&mut conn,true,|before|{
                    let input=json!({"tariffId":"legacy-direct-amount","rule":{"freeThreshold":threshold,"baseFee":3000}});
                    let payload=bando_data_access::shipping_action::action_payload("save_amount_tariff",&input,before)?;
                    let result=rust("apply_shipping_action",payload)?;
                    let mut next=before.clone();
                    next["shipping"]=result["shipping"].clone();
                    Ok(Some(next))
                }).unwrap();
                let tariff=|state:&Value|state["shipping"]["amountTariffs"].as_array().unwrap().iter().find(|t|t["id"]=="legacy-direct-amount").unwrap().clone();
                assert_eq!(tariff(&saved)["current"]["freeThreshold"],threshold);
                assert_eq!(tariff(&saved)["history"].as_array().unwrap().last(),Some(&tariff(&previous)["current"]));
                assert_eq!(saved["settings"],previous["settings"]);
                assert_eq!(saved["orders"],previous["orders"]);
                assert_eq!(saved["workflow"],previous["workflow"]);
                assert_eq!(get_snapshot(&conn).unwrap(),saved);
                quote(&saved,expected);
                drop(conn);
                conn=initialize_database(&isolated.root.join("state.sqlite")).unwrap();
                assert_eq!(get_snapshot(&conn).unwrap(),saved);
                quote(&get_snapshot(&conn).unwrap(),expected);
            }
        }
        if verify_sender{
            let preview=|state:&Value,order:&Value,party:&Value|rust("calculate_reception_quote",
                json!({"state":state,"order":order,"client":party})).unwrap()["freightLines"][0]["senderPreview"].clone();
            assert_eq!(preview(&saved,&draft,&buyer)["name"],client["name"]);
            let prior=saved["clients"].as_array().unwrap().iter().find(|c|c["id"]==client["id"]).unwrap().clone();
            let mut edited=prior.clone();
            let registered=json!({"id":"sender:client","name":"합성 등록 송하인",
                "address":"서울특별시 종로구 세종대로 175","phone":"02-2222-3333"});
            edited["dispatchSenders"]=json!([registered]);
            saved=bando_data_access::mutate_client_checked_v2(&mut conn,&prior,"upsert_client",&edited).unwrap();
            buyer=saved["clients"].as_array().unwrap().iter().find(|c|c["id"]==client["id"]).unwrap().clone();
            let selected=preview(&saved,&draft,&buyer);
            for key in ["name","address","phone"]{assert_eq!(selected[key],registered[key]);}
            let analysis=business_core::execute("recognition","analyze_order",
                json!({"state":saved,"raw":raw,"client":{"id":buyer["id"],"orderType":draft["orderType"],"explicitSalesSelection":true}})).expect("native PO sender recognition");
            assert_eq!(analysis["senderReview"]["dispatch"]["status"],"explicit","{analysis}");
            assert_eq!(analysis["senderReview"]["clientId"],client["id"]);
            draft["senderReview"]=analysis["senderReview"].clone();
            draft["analysisRaw"]=json!(raw);
            let explicit=preview(&saved,&draft,&buyer);
            for key in ["name","address","phone"]{assert_eq!(explicit[key],po_sender[key]);}
            let mut released=draft.clone();
            released["senderReview"]["released"]=json!(true);
            assert_eq!(preview(&saved,&released,&buyer)["name"],registered["name"]);
        }
        if verify_special{
            // Change only the employee's per-variant exception via the same
            // checked SQLite client writer as the client-management screen.
            draft["recipients"][0]["items"][0].as_object_mut().unwrap().remove("manualUnitPrice");
            draft["recipients"][0]["items"][0]["unitPrice"]=Value::Null;
            for (exception,expected) in [(None,21000),(Some(30000),30000),(None,21000),(Some(30000),30000)]{
                let prior=saved["clients"].as_array().unwrap().iter().find(|c|c["id"]==client["id"]).unwrap().clone();
                let mut edited=prior.clone();
                edited["tier"]=json!("special");
                edited["overrides"]=json!({});
                if let Some(price)=exception{edited["overrides"][variant_id.as_str()]=json!(price);}
                saved=bando_data_access::mutate_client_checked_v2(&mut conn,&prior,"upsert_client",&edited)
                    .expect("save or remove a special price through the production client writer");
                assert_eq!(saved,get_snapshot(&conn).unwrap());
                buyer=saved["clients"].as_array().unwrap().iter().find(|c|c["id"]==client["id"]).unwrap().clone();
                assert_eq!(buyer["tier"],"special");
                assert_eq!(buyer["overrides"],edited["overrides"]);
                let quote=rust("calculate_reception_quote",json!({"state":saved,"order":draft,"client":buyer})).unwrap();
                assert_eq!(quote["order"]["recipients"][0]["items"][0]["unitPrice"],expected);
                assert_eq!(quote["totals"]["total"],expected+3000);
            }
        }
        if verify_vat{
            draft["recipients"][0].as_object_mut().unwrap().remove("vatOverride");
            let mut opposite=saved.clone();
            let rule=&mut opposite["settings"]["salesChannels"][0]["policy"]["vat"]["lineRules"];
            rule["itemDefaultIncluded"]=json!(false);
            rule["freightDefaultIncluded"]=json!(true);
            for (state,item_tax,freight_tax) in [(&saved,3000,0),(&opposite,0,300)]{
                let quote=rust("calculate_reception_quote",json!({"state":state,"order":draft,"client":buyer}))
                    .expect("same order with independent goods and freight VAT defaults");
                for (line,supply,tax) in [(&quote["linePrices"][0],30000,item_tax),(&quote["freightLines"][0],3000,freight_tax)]{
                    assert_eq!(line["supplyAmount"],supply);
                    assert_eq!(line["displayVatAmount"],tax);
                    assert_eq!(line["chargeAmount"],supply+tax);
                }
                assert_eq!(quote["totals"]["total"],33000+item_tax+freight_tax);
            }
        }
        if verify_customer_tier{
            let stored_client=get_snapshot(&conn).unwrap()["clients"].as_array().unwrap().iter()
                .find(|c|c["id"]==client["id"]).unwrap().clone();
            assert_eq!(stored_client["tier"],"retail");
            draft["recipients"][0]["items"][0].as_object_mut().unwrap().remove("manualUnitPrice");
            draft["recipients"][0]["items"][0]["unitPrice"]=Value::Null;
            for (tier,expected) in [("wholesale",21000),("",21000),("retail",30000)]{
                let mut selected=stored_client.clone();
                selected["tier"]=json!(tier);
                let quote=rust("calculate_reception_quote",json!({"state":saved,"order":draft,"client":selected}))
                    .expect("same route and SKU, different customer grade");
                assert_eq!(quote["order"]["salesChannelId"],"channel:lifecycle");
                assert_eq!(quote["order"]["recipients"][0]["items"][0]["unitPrice"],expected);
                assert_eq!(quote["totals"]["total"],expected+3000);
            }
        }
        if waived{
            let mut charged=buyer.clone();
            charged["shippingFeeExcluded"]=json!(false);
            for (customer,fee) in [(&charged,3000),(&buyer,0)]{
                let quote=rust("calculate_reception_quote",json!({"state":saved,"order":draft,"client":customer})).unwrap();
                assert_eq!(quote["freightLines"][0]["appliedCharge"],3000);
                assert_eq!(quote["freightLines"][0]["billableCharge"],fee);
                assert_eq!(quote["totals"]["shipping"],fee);
                assert_eq!(quote["totals"]["total"],30000+fee);
            }
        }
        if transaction==Some("B2B")&&method=="PARCEL"&&!dealer_delivery&&!waived{
            // Same paid parcel and address: only change the employee's
            // choice via the reception reducer. Stored base must not double.
            let checked_case=|incoming:&Value,checked:bool,applied:i64|{
                let edited=rust("apply_manual_classification",json!({
                    "action":"set_manual_delivery_option","state":saved,"order":incoming,
                    "model":{"rows":incoming["recipients"],"assignments":{}},
                    "cell":{"recipientId":"recipient:unconfirmed-draft","field":"remoteDelivery"},
                    "value":checked
                })).expect("native reception checkbox edit");
                let mut order=incoming.clone();
                order["recipients"]=edited["model"]["rows"].clone();
                assert_eq!(order["recipients"][0]["remoteDelivery"]["checked"],checked);
                let quote=rust("calculate_reception_quote",json!({"state":saved,"order":order,"client":buyer}))
                    .expect("paid parcel quote after remote-delivery edit");
                assert_eq!(quote["freightLines"][0]["appliedCharge"],applied);
                assert_eq!(quote["totals"]["total"],30000+applied);
                assert_eq!(quote["order"]["recipients"][0]["shippingCharges"]["FACTORY"],3000);
                quote["order"].clone()
            };
            let ordinary=checked_case(&draft,false,3000);
            let remote=checked_case(&ordinary,true,6000);
            let still_remote=checked_case(&remote,true,6000);
            draft=checked_case(&still_remote,false,3000);
        }
        let quote=rust("calculate_reception_quote",json!({"state":saved,"order":draft,"client":buyer}))
            .expect("selected current route must quote before entering the operational ledger");
        assert_eq!(quote["totals"]["total"],total+if mixed{55000}else{0});
        if mixed{
            assert_eq!(quote["freightLines"][0]["fulfillmentMethod"],"PARCEL");
            assert_eq!(quote["freightLines"][1]["fulfillmentMethod"],"QUICK");
            assert_eq!(quote["freightLines"][1]["appliedCharge"],25000);
            if consumer{
                assert_eq!(quote["freightLines"][0]["appliedCharge"],3000);
                assert_eq!(quote["totals"]["vat"],0);
            }
        }
        draft=quote["order"].clone();
    }
    let corrected_address="서울특별시 종로구 세종대로 175, 3층";
    if correct_address{
        // An unverified source postcode conflicts with a checked candidate.
        // Supply synthetic lookup evidence, then exercise the same native
        // address-review and manual-preview commands as the reception screen.
        let recipient=&mut draft["recipients"][0];
        recipient["postcode"]=json!("99999");
        let candidate=json!({"address":corrected_address,"postcode":"03172",
            "baseAddress":"서울특별시 종로구 세종대로 175"});
        let review=json!({"kind":"POSTCODE_CONFLICT","sourceAddress":recipient["address"],
            "sourcePostcode":"99999","officialPostcode":"03172","dataDate":"2026-11-25",
            "candidates":[candidate]});
        recipient["addressReview"]=review.clone();
        let official=json!({"verifiedAddress":corrected_address,"postcode":"03172",
            "matchedAddress":candidate["baseAddress"],"roadAddress":candidate["baseAddress"],
            "detailAddress":"3층","dataDate":"2026-11-25"});
        let mut request=json!({"action":"resolve_address_review","order":draft,
            "model":{"rows":draft["recipients"],"blocks":[],"assignments":{}},
            "cell":{"recipientId":"recipient:unconfirmed-draft","field":"address"},
            "value":{"candidate":candidate,"review":review},
            "verifiedAddress":{"normalizedAddress":corrected_address,"postcode":"03172","officialAddress":official}});
        request["verifiedAddress"]["postcode"]=json!("99999");
        assert!(rust("apply_manual_classification",request.clone()).is_err());
        request["verifiedAddress"]["postcode"]=json!("03172");
        let applied=rust("apply_manual_classification",request).expect("verified address correction");
        let projected=rust("apply_manual_classification",json!({"action":"preview_manual",
            "state":saved,"order":draft,"model":applied["model"],"assignmentOrder":[]}))
            .expect("native manual draft projection");
        draft=projected["order"].clone();
        assert_eq!(draft["recipients"][0]["address"],corrected_address);
        assert_eq!(draft["recipients"][0]["postcode"],"03172");
        assert_eq!(draft["recipients"][0]["officialAddress"]["verifiedAddress"],corrected_address);
    }
    let reconcile_ids=(0..256).map(|i|format!("draft-reconcile-{i}"))
        .collect::<Vec<_>>();
    let preview=rust("reconcile_workflow",json!({
        "state":saved,"draft":draft,"now":at,"eventIds":reconcile_ids
    })).expect("native reconciliation must project the selected dealer draft");
    let prepared=preview["state"].clone();
    assert_eq!(prepared["orders"].as_array().unwrap().len(),1);
    assert!(prepared["orders"][0]["confirmedAt"].is_null(),
        "dealer selection and pricing alone must not confirm the order");
    assert_eq!(prepared["workflow"]["groups"][0]["id"],"group:order:unconfirmed-draft");
    assert_eq!(prepared["workflow"]["shipments"][0]["step"],0);

    let audit_ids=(0..2048).map(|i|format!("draft-confirm-audit-{i}"))
        .collect::<Vec<_>>();
    let first_confirmation_request=|state:&Value|json!({
        "state":state,
        "action":"advance_group",
        "groupId":"group:order:unconfirmed-draft",
        "eventId":"event:unconfirmed-draft-confirmation",
        "now":at,
        "actor":"검증 담당자",
        "auditEventIds":audit_ids,
        "newGroupId":"group:unused-new",
        "confirmationId":"confirmation:unconfirmed-draft",
        "noticeId":"notice:unconfirmed-draft"
    });
    let mut prepared=prepared;
    if verify_customer_tier&&!correct_address{
        // The selected sales path was active at quote time. An employee
        // cannot confirm a locally prepared order after that path is stopped.
        // Save the setting through the actual registry writer, then use the
        // same pending order and the new authoritative settings/revision.
        let active=json!({"salesChannels":saved["settings"]["salesChannels"]});
        let mut stopped=active.clone();
        stopped["salesChannels"][0]["active"]=json!(false);
        let disabled=bando_data_access::patch_settings_v2(&mut conn,true,&stopped,&active)
            .expect("stop the only route while no order is persisted");
        assert_eq!(disabled["settings"]["salesChannels"],stopped["salesChannels"]);
        assert!(disabled["orders"].as_array().unwrap().is_empty());
        let error=rust("calculate_reception_quote",json!({"state":disabled,"order":draft,"client":client}))
            .expect_err("the sole stopped route must not produce a new reception quote");
        assert!(error.contains("판매 경로"),"{error}");
        let mut stale=prepared.clone();
        stale["settings"]=disabled["settings"].clone();
        stale["revision"]=disabled["revision"].clone();
        let error=rust("apply_workflow_action",first_confirmation_request(&stale))
            .expect_err("a stopped sales route must not admit a new order");
        assert!(error.contains("판매 경로"),"{error}");
        assert_eq!(get_snapshot(&conn).unwrap(),disabled);
        // Reactivation restores the very same selected route; do not
        // silently assign a different one or alter the customer/order.
        saved=bando_data_access::patch_settings_v2(&mut conn,true,&active,&stopped)
            .expect("reactivate the same route");
        prepared["settings"]=saved["settings"].clone();
        prepared["revision"]=saved["revision"].clone();
        assert_eq!(get_snapshot(&conn).unwrap(),saved);
    }
    let decision=rust("apply_workflow_action",first_confirmation_request(&prepared))
        .expect("only the explicit first-stage action confirms the draft");
    let confirmed=decision["state"].clone();
    assert_eq!(decision["step"],1);
    assert_eq!(confirmed["orders"][0]["confirmedAt"],at);
    assert_eq!(confirmed["orders"][0]["pricesLocked"],true);
    assert_eq!(confirmed["orders"][0]["clientSnapshot"]["id"],if consumer{json!("")}else{client["id"].clone()});
    assert_eq!(confirmed["orders"][0]["orderType"],if consumer{"RETAIL"}else if dealer_delivery{"DEALER"}else{"AGENCY"});
    if pickup{
        if method=="DIRECT_HANDOVER"{
            assert_eq!(confirmed["orders"][0]["recipients"][0]["fulfillmentMethod"],method);
            assert_eq!(confirmed["orders"][0]["recipients"][0]["freightCode"],"010");
        }
        assert_eq!(confirmed["orders"][0]["senderSnapshot"],json!({}));
        assert!(confirmed["orders"][0].get("senderSnapshotsByRecipient").is_none());
    }else if verify_sender{
        for key in ["name","address","phone"]{
            assert_eq!(confirmed["orders"][0]["senderSnapshot"][key],po_sender[key]);
            assert_eq!(confirmed["orders"][0]["senderSnapshotsByRecipient"]["recipient:unconfirmed-draft"]["FACTORY"][key],po_sender[key]);
        }
    }else{
        assert_eq!(confirmed["orders"][0]["senderSnapshot"]["id"],if registered_sender{json!("sender:lifecycle")}else{client["id"].clone()});
        if dealer_delivery{assert_eq!(confirmed["orders"][0]["senderSnapshot"]["name"],"합성 등록 송하인");}
        assert_eq!(confirmed["orders"][0]["senderSnapshot"]["address"],client["address"]);
        assert_eq!(confirmed["orders"][0]["senderSnapshot"]["phone"],client["phone"]);
    }
    if let Some(transaction)=transaction{
        assert_eq!(confirmed["orders"][0]["confirmationSnapshot"]["salesChannelTerms"]["transactionType"],transaction);
        assert_eq!(confirmed["orders"][0]["confirmationSnapshot"]["salesChannelTerms"]["fulfillmentMethod"],method);
        assert_eq!(confirmed["orders"][0]["clientSnapshot"]["payment"],if prepaid{"PREPAID"}else{"POSTPAID"});
    }
    assert_eq!(confirmed["orders"][0]["receipt"]["original"],raw);
    assert_eq!(confirmed["workflow"]["shipments"][0]["step"],1);
    assert_eq!(confirmed["workflow"]["shipments"][0]["transferred"],false,
        "first-stage confirmation must not transfer the shipment to the Excel queue");
    assert_eq!(confirmed["workflow"]["groups"][0]["id"],
        "group:order:unconfirmed-draft",
        "first-stage confirmation must keep the order in its existing workflow group");
    assert!(confirmed["workflow"]["groups"][0]["deletedAt"].is_null(),
        "first-stage confirmation must not archive or delete the workflow group");
    rust("validate_workflow",json!({
        "state":confirmed,"before":saved
    })).expect("first-stage confirmation and audit must validate");

    if current{
        for field in ["senderSnapshot","senderSnapshotsByRecipient"]{
            let mut invalid=confirmed.clone();
            invalid["orders"][0][field]=json!({"name":"불일치 송하인"});
            let error=write_snapshot(&mut conn,invalid,saved["revision"].as_u64().unwrap(),true)
                .expect_err("sender mismatch must roll back the entire confirmation");
            assert!(error.contains("송하인"),"{field}: {error}");
            assert_eq!(get_snapshot(&conn).unwrap(),saved);
        }
        // The writer must independently reject a missing frozen policy.
        for wrong in ["missing","method","payment"]{
            let mut invalid=confirmed.clone();
            let order=&mut invalid["orders"][0];
            match wrong{
                "missing"=>{order["confirmationSnapshot"].as_object_mut().unwrap().remove("salesChannelTerms");}
                "method"=>{order["confirmationSnapshot"]["salesChannelTerms"]["fulfillmentMethod"]=json!(if pickup{"PARCEL"}else{"PICKUP"});}
                _=>{order["clientSnapshot"]["payment"]=json!(if prepaid{"POSTPAID"}else{"PREPAID"});}
            }
            let error=write_snapshot(&mut conn,invalid,saved["revision"].as_u64().unwrap(),true)
                .expect_err("invalid first confirmation must not enter SQLite");
            assert!(error.contains(if wrong=="payment"{"최초 확정 결제 조건"}else{"최초 확정 판매 경로"}),"{wrong}: {error}");
            assert_eq!(get_snapshot(&conn).unwrap(),saved);
        }
    }
    let committed=write_snapshot(
        &mut conn,confirmed,saved["revision"].as_u64().unwrap(),true
    ).expect("confirmed order and first workflow stage must commit atomically");
    assert_eq!(committed["revision"],saved["revision"].as_u64().unwrap()+1);
    assert_eq!(committed["workflow"]["shipments"][0]["transferred"],false);
    assert_eq!(committed["workflow"]["groups"][0]["id"],
        "group:order:unconfirmed-draft");
    assert_eq!(get_snapshot(&conn).unwrap(),committed);
    let count:i64=conn.query_row(
        "SELECT COUNT(*) FROM core_orders WHERE id='order:unconfirmed-draft'",
        [],|row|row.get(0)
    ).unwrap();
    assert_eq!(count,1);
    drop(conn);
    let mut reopened=initialize_database(&isolated.root.join("state.sqlite")).unwrap();
    assert_eq!(get_snapshot(&reopened).unwrap(),committed);
    assert_eq!(committed["workflow"]["shipments"][0]["step"],1);
    if verify_customer_tier{
        let reloaded=get_snapshot(&reopened).unwrap();
        let order=&reloaded["orders"][0];
        assert_eq!(order["salesChannelId"],"channel:lifecycle");
        assert_eq!(order["clientSnapshot"]["tier"],"retail");
        assert_eq!(order["recipients"][0]["items"][0]["unitPrice"],30000);
    }
    let first_confirmation=committed["orders"][0]["confirmationSnapshot"].clone();

    // Continue the exact same order, recipient and shipment through billing,
    // real bank evidence, export finalization, reply and daily settlement.
    let shipment_id=committed["workflow"]["shipments"][0]["id"].clone();
    let group_id=committed["workflow"]["groups"][0]["id"].clone();
    let persist=|conn:&mut Connection, before:&Value, next:Value| {
        rust("validate_workflow",json!({"state":next,"before":before}))
            .expect("each lifecycle transition must preserve workflow invariants");
        let revision=before["revision"].as_u64().unwrap();
        let saved=write_snapshot(conn,next,revision,true).unwrap();
        assert_eq!(saved["revision"],revision+1);
        assert_eq!(get_snapshot(conn).unwrap(),saved);
        assert_eq!(saved["orders"].as_array().unwrap().len(),1);
        assert_eq!(saved["orders"][0]["id"],"order:unconfirmed-draft");
        assert_eq!(saved["orders"][0]["recipients"][0]["id"],"recipient:unconfirmed-draft");
        assert_eq!(saved["workflow"]["shipments"][0]["id"],shipment_id);
        assert_eq!(saved["orders"][0]["confirmationSnapshot"],first_confirmation);
        saved
    };
    let output=|operation:&str,payload:Value| {
        business_core::execute("output",operation,payload)
            .unwrap_or_else(|error|panic!("{operation}: {error}"))
    };
    let action=|payload:Value| rust("apply_workflow_action",payload)
        .unwrap_or_else(|error|panic!("lifecycle workflow action: {error}"));

    if verify_tariff{
        let totals=rust("calculate_shipment_totals",json!({"state":committed,"shipmentId":shipment_id})).unwrap();
        assert_eq!(totals["shipping"],0);
        assert_eq!(totals["total"],30000);
    }
    let mut saved=if pickup{committed.clone()}else{
        let freight=action(json!({"state":committed,"action":"set_shipment_freight",
            "shipmentId":shipment_id,"origin":"FACTORY","value":charge,
            "eventId":"lifecycle:freight","now":at,"actor":"검증 담당자"}));
        persist(&mut reopened,&committed,freight["state"].clone())
    };
    if verify_sender{
        let prior=saved["clients"].as_array().unwrap().iter().find(|c|c["id"]==client["id"]).unwrap().clone();
        let mut edited=prior.clone();
        edited["dispatchSenders"][0]["name"]=json!("변경된 등록 송하인");
        edited["dispatchSenders"][0]["phone"]=json!("02-4444-5555");
        let frozen=saved["orders"][0].clone();
        saved=bando_data_access::mutate_client_checked_v2(&mut reopened,&prior,"upsert_client",&edited).unwrap();
        assert_eq!(saved["orders"][0],frozen);
    }
    let quick_id=if mixed{
        let quick=saved["workflow"]["shipments"].as_array().unwrap().iter()
            .find(|s|s["recipientId"]=="recipient:unconfirmed-draft-quick").unwrap()["id"].clone();
        let freight=action(json!({"state":saved,"action":"set_shipment_freight",
            "shipmentId":quick,"origin":"FACTORY","appliedCharge":26000,
            "eventId":"lifecycle:quick-freight","now":at,"actor":"검증 담당자"}));
        saved=persist(&mut reopened,&saved,freight["state"].clone());
        let totals=rust("calculate_shipment_totals",json!({"state":saved,"shipmentId":quick})).unwrap();
        assert_eq!(totals["shipping"],26000);
        assert_eq!(totals["total"],56000);
        quick
    }else{Value::Null};
    for step in 2..=if external_payment{2}else{3} {
        if verify_customer_tier&&step==3{
            let render=|state:&Value|output("render_payment_notice",json!({"state":state,"groupId":group_id}))["payment"].as_str().unwrap().to_owned();
            let before=render(&saved);
            assert!(before.contains("123-456"),"preferred account must outrank the route: {before}");
            assert!(!before.contains("937-001"));
            let mut changed=saved.clone();
            changed["clients"].as_array_mut().unwrap().iter_mut().find(|c|c["id"]==client["id"]).unwrap()["preferredAccountId"]=json!("account:new-client");
            saved=persist(&mut reopened,&saved,changed);
            assert_eq!(saved["orders"][0]["clientSnapshot"]["preferredAccountId"],"account:lifecycle");
            assert_eq!(render(&saved),before,"changing the directory must not change a confirmed notice");
            let select=|state:&Value,account:Value,id:&str|action(json!({"state":state,
                "action":"set_group_account","groupId":group_id,"accountId":account,"eventId":id,"now":at}));
            let manual=select(&saved,json!("account:route"),"lifecycle:manual-account");
            saved=persist(&mut reopened,&saved,manual["state"].clone());
            let selected=render(&saved);
            assert!(selected.contains("937-001"));
            assert!(!selected.contains("123-456"));
            let automatic=select(&saved,Value::Null,"lifecycle:auto-account");
            saved=persist(&mut reopened,&saved,automatic["state"].clone());
            assert_eq!(render(&saved),before);
        }
        let generated=if verify_special&&step==3{
            let render=|state:&Value|output("render_payment_notice",json!({"state":state,"groupId":group_id}))["payment"].as_str().unwrap().to_owned();
            let before=render(&saved);
            assert!(before.contains("33,000"),"special price payment total: {before}");
            let prior=saved["clients"].as_array().unwrap().iter().find(|c|c["id"]==client["id"]).unwrap().clone();
            let mut edited=prior.clone();
            edited["overrides"][variant_id.as_str()]=json!(18000);
            let frozen=saved["orders"][0].clone();
            saved=bando_data_access::mutate_client_checked_v2(&mut reopened,&prior,"upsert_client",&edited).unwrap();
            assert_eq!(saved["orders"][0],frozen);
            assert_eq!(saved["orders"][0]["recipients"][0]["items"][0]["unitPrice"],30000);
            assert_eq!(render(&saved),before,"confirmed notice must preserve the original exception");
            Some(before)
        }else if verify_tariff&&step==3{
            let message=output("render_payment_notice",json!({"state":saved,"groupId":group_id}));
            let text=message["payment"].as_str().unwrap();
            assert!(text.contains("30,000"),"{text}");
            assert!(!text.contains("33,000"),"{text}");
            Some(text.to_owned())
        }else if waived&&step==3{
            let message=output("render_payment_notice",json!({"state":saved,"groupId":group_id}));
            let text=message["payment"].as_str().unwrap();
            assert!(text.contains("\u{BA74}\u{C81C}"),"waived freight notice: {text}");
            assert!(text.contains("30,000"),"waived freight total: {text}");
            assert!(!text.contains("33,000"));
            Some(text.to_owned())
        }else if verify_vat&&step==3{
            let message=output("render_payment_notice",json!({"state":saved,"groupId":group_id}));
            let text=message["payment"].as_str().unwrap();
            assert!(text.contains("36,000"),"payment copy total: {text}");
            assert!(text.lines().any(|line|line.contains("\u{BD80}\u{AC00}\u{C138}")&&line.contains("3,000")),"expected the VAT line to show 3,000: {text}");
            assert!(!text.contains("33,300"),"alternate route VAT leaked into payment copy: {text}");
            Some(text.to_owned())
        }else{None};
        let result=action(json!({"state":saved,"action":"advance_group","groupId":group_id,
            "eventId":format!("lifecycle:step:{step}"),"now":at,"actor":"검증 담당자",
            "noticeId":"lifecycle:notice","paymentMessage":generated.as_deref().unwrap_or("Synthetic payment notice")}));
        assert_eq!(result["step"],step);
        saved=persist(&mut reopened,&saved,result["state"].clone());
    }
    let totals=rust("calculate_shipment_totals",json!({"state":saved,"shipmentId":shipment_id})).unwrap();
    assert_eq!(totals["subtotal"],30000);
    assert_eq!(totals["shipping"],billed_charge);
    assert_eq!(totals["vat"],vat);
    assert_eq!(totals["total"],total);
    if prepaid{
        assert!(rust("apply_workflow_action",json!({"state":saved,"action":"advance_group","groupId":group_id,
            "eventId":"lifecycle:unpaid","now":at,"actor":"검증 담당자"})).is_err());
        assert_eq!(get_snapshot(&reopened).unwrap(),saved);
    }
    let approval=if external_payment{
        let amount=total+56000;
        let projection=rust("preview_workflow",json!({"state":saved})).unwrap();
        assert_eq!(projection["groups"][0]["externalPaymentAmount"],amount);
        let request=|state:&Value,id:&str,confirmed:i64,ack:bool|json!({
            "state":state,"action":"confirm_group_payment","groupId":group_id,
            "confirmationId":id,"eventId":format!("{id}:event"),"now":at,"actor":"검증 담당자",
            "alreadyPaidAmount":confirmed,"ack":ack});
        for (confirmed,ack) in [(amount-1,true),(amount,false)]{
            assert!(rust("apply_workflow_action",request(&saved,"external:rejected",confirmed,ack)).is_err());
            assert_eq!(get_snapshot(&reopened).unwrap(),saved);
        }
        assert!(rust("apply_workflow_action",json!({"state":saved,"action":"process_group",
            "groupId":group_id,"eventId":"external:unpaid","now":at})).is_err());
        let approved=action(request(&saved,"external:approval",amount,true));
        assert_eq!(approved["step"],4);
        saved=persist(&mut reopened,&saved,approved["state"].clone());
        assert_eq!(saved["workflow"]["groups"][0]["notices"],json!([]));
        assert_eq!(saved["workflow"]["payments"],json!([]));
        assert_eq!(saved["workflow"]["confirmations"][0]["announcedAccount"],Value::Null);
        assert_eq!(saved["workflow"]["confirmations"][0]["externalPayment"],true);
        assert_eq!(saved["workflow"]["confirmations"][0]["amount"],amount);
        assert!(business_core::execute("output","render_payment_notice",json!({"state":saved,"groupId":group_id})).is_err());
        assert!(rust("apply_workflow_action",request(&saved,"external:duplicate",amount,true)).is_err());

        // Moving a paid shipment changes only its management group. The
        // original approval, shipment ID, source and amount remain intact.
        let original_approval=saved["workflow"]["confirmations"].clone();
        let original_shipments=saved["workflow"]["shipments"].clone();
        let detached_id="group:external-detached";
        let split=action(json!({"state":saved,"action":"detach_shipment",
            "shipmentId":quick_id,"groupId":group_id,"newGroupId":detached_id,
            "eventId":"external:detach","now":at,"actor":"검증 담당자"}));
        saved=persist(&mut reopened,&saved,split["state"].clone());
        assert_eq!(saved["workflow"]["confirmations"],original_approval);
        let mut expected=original_shipments.clone();
        expected.as_array_mut().unwrap().iter_mut().find(|s|s["id"]==quick_id)
            .unwrap()["groupId"]=json!(detached_id);
        assert_eq!(saved["workflow"]["shipments"],expected);
        let board=rust("preview_workflow",json!({"state":saved})).unwrap();
        assert_eq!(board["groups"].as_array().unwrap().len(),2);
        for g in board["groups"].as_array().unwrap(){
            assert_eq!(g["step"],4);
            assert_eq!(g["needsNotice"],false);
            assert!(g["externalPaymentAmount"].is_null());
            assert!(business_core::execute("output","render_payment_notice",
                json!({"state":saved,"groupId":g["groupId"]})).is_err());
        }
        assert!(rust("apply_workflow_action",json!({"state":saved,"action":"regroup_shipment",
            "shipmentId":quick_id,"targetGroupId":group_id,"eventId":"external:regroup-rejected",
            "now":at,"actor":"검증 담당자","ack":false})).is_err());
        let merged=action(json!({"state":saved,"action":"regroup_shipment",
            "shipmentId":quick_id,"targetGroupId":group_id,"eventId":"external:regroup",
            "now":at,"actor":"검증 담당자","ack":true}));
        saved=persist(&mut reopened,&saved,merged["state"].clone());
        assert_eq!(saved["workflow"]["confirmations"],original_approval);
        assert_eq!(saved["workflow"]["shipments"],original_shipments);
        let board=rust("preview_workflow",json!({"state":saved})).unwrap();
        assert_eq!(board["groups"].as_array().unwrap().len(),1);
        assert_eq!(board["groups"][0]["step"],4);
        assert_eq!(board["groups"][0]["needsNotice"],false);

        let undone=action(json!({"state":saved,"action":"undo_group","groupId":group_id,
            "eventId":"external:undo","now":at,"actor":"검증 담당자"}));
        assert_eq!(undone["step"],2);
        saved=persist(&mut reopened,&saved,undone["state"].clone());
        assert_eq!(saved["workflow"]["confirmations"].as_array().unwrap().len(),1);
        assert!(saved["workflow"]["events"].as_array().unwrap().iter().any(|e|
            e["action"]=="입금 승인 재확인 필요"&&e["before"]=="external:approval"));
        assert!(rust("apply_workflow_action",json!({"state":saved,"action":"process_group",
            "groupId":group_id,"eventId":"external:undone","now":at})).is_err());
        let reapproved=action(request(&saved,"external:reapproved",amount,true));
        saved=persist(&mut reopened,&saved,reapproved["state"].clone());

        // Exercise the native reconciliation of a changed amount on only
        // one recipient. The other shipment's frozen approval must survive.
        let mut changed=saved["orders"][0].clone();
        let row=changed["recipients"].as_array_mut().unwrap().iter_mut()
            .find(|r|r["id"]=="recipient:unconfirmed-draft-quick").unwrap();
        row["items"][0]["unitPrice"]=json!(31000);
        row["items"][0]["manualUnitPrice"]=json!(31000);
        let rechecked=rust("reconcile_workflow",json!({"state":saved,"draft":changed,
            "now":at,"eventIds":(0..128).map(|i|format!("external:partial-recheck:{i}")).collect::<Vec<_>>()
        })).unwrap();
        saved=persist(&mut reopened,&saved,rechecked["state"].clone());
        let parcel=saved["workflow"]["shipments"].as_array().unwrap().iter()
            .find(|s|s["id"]==shipment_id).unwrap();
        assert_eq!(parcel["step"],4);
        let quick=saved["workflow"]["shipments"].as_array().unwrap().iter()
            .find(|s|s["id"]==quick_id).unwrap();
        assert_eq!(quick["step"],2);
        assert_eq!(rust("preview_workflow",json!({"state":saved})).unwrap()
            ["groups"][0]["externalPaymentAmount"],57000);
        assert!(rust("apply_workflow_action",request(&saved,"external:whole-group-duplicate",90000,true)).is_err());
        assert!(rust("apply_workflow_action",json!({"state":saved,"action":"process_group",
            "groupId":group_id,"eventId":"external:partial-unpaid","now":at})).is_err());
        assert_eq!(get_snapshot(&reopened).unwrap(),saved);

        // The existing bank workflow is the alternate choice, with its
        // own notice and approval limited to the uncovered shipment.
        let mut bank=saved.clone();
        bank["settings"]["accounts"]=json!([{"id":"account:partial","bank":"가상은행",
            "holder":"합성 계좌","number":"123-456"}]);
        let bank=action(json!({"state":bank,"action":"set_group_account","groupId":group_id,
            "accountId":"account:partial","eventId":"external:partial-account","now":at,
            "actor":"검증 담당자"}))["state"].clone();
        assert_eq!(bank["workflow"]["shipments"].as_array().unwrap().iter()
            .find(|s|s["id"]==shipment_id).unwrap()["step"],4);
        let message=output("render_payment_notice",json!({"state":bank,"groupId":group_id}));
        assert!(message["payment"].as_str().unwrap().contains("57,000원"));
        assert!(!message["payment"].as_str().unwrap().contains("90,000원"));
        let notice=action(json!({"state":bank,"action":"advance_group","groupId":group_id,
            "noticeId":"external:partial-notice","eventId":"external:partial-notice-event",
            "paymentMessage":message["payment"],"now":at,"actor":"검증 담당자"}));
        assert_eq!(notice["step"],3);
        assert_eq!(notice["state"]["workflow"]["groups"][0]["notices"][0]["shipmentIds"],json!([quick_id]));
        assert_eq!(notice["state"]["workflow"]["groups"][0]["notices"][0]["total"],57000);
        let bank_approved=action(json!({"state":notice["state"],"action":"confirm_group_payment",
            "groupId":group_id,"confirmationId":"external:partial-bank-approval",
            "eventId":"external:partial-bank-event","now":at,"actor":"검증 담당자"}));
        assert_eq!(bank_approved["step"],4);
        rust("validate_workflow",json!({"state":bank_approved["state"],"before":notice["state"]})).unwrap();

        let partial=action(request(&saved,"external:partial-approval",57000,true));
        assert_eq!(partial["step"],4);
        let records=partial["state"]["workflow"]["confirmations"].as_array().unwrap();
        assert_eq!(records.len(),3);
        assert_eq!(records[2]["shipmentIds"],json!([quick_id]));
        assert_eq!(records[2]["allocations"],json!([{"shipmentId":quick_id,"amount":57000}]));
        assert_eq!(records[1],saved["workflow"]["confirmations"][1]);
        partial
    }else if button_payment{
        action(json!({"state":saved,"action":"confirm_group_payment","groupId":group_id,
            "confirmationId":"lifecycle:button-confirmation",
            "eventId":"lifecycle:approval","now":at,"actor":"검증 담당자"}))
    }else{
        let payment=action(json!({"state":saved,"action":"record_payment","groupId":group_id,
            "paidAmount":total,"paidAt":at,"allocations":[{"shipmentId":shipment_id,"amount":total}],
            "allocationIds":["lifecycle:allocation"],"paymentId":"lifecycle:payment",
            "eventId":"lifecycle:cash","now":at,"actor":"검증 담당자"}));
        saved=persist(&mut reopened,&saved,payment["state"].clone());
        action(json!({"state":saved,"action":"advance_group","groupId":group_id,
            "eventId":"lifecycle:approval","now":at,"actor":"검증 담당자"}))
    };
    assert_eq!(approval["step"],4);
    saved=persist(&mut reopened,&saved,approval["state"].clone());
    let queued=action(json!({"state":saved,"action":"process_group","groupId":group_id,
        "eventId":"lifecycle:queue","now":at,"actor":"검증 담당자"}));
    saved=persist(&mut reopened,&saved,queued["state"].clone());
    if pickup{
        // The previous handover fixture tried to save a new order without
        // receptionVersion. Use the actual first approval and transfer above.
        assert_eq!(saved["workflow"]["queue"],json!([]));
        assert_eq!(saved["workflow"]["shipments"][0]["fulfillmentSnapshot"]["method"],method);
        // History and settlement use separate read projections: completion
        // unlocks copy text, but zero incurred freight needs its own record.
        let history=|state:&Value| {
            let result=rust("list_order_history_view",json!({"state":state,"query":"",
                "dateFrom":"2026-11-25","dateTo":"2026-11-25",
                "dateBasis":"RECEPTION","trackingOrder":[]})).unwrap();
            assert_eq!(result.as_array().unwrap().len(),1);
            assert_eq!(result[0]["shipmentIds"],json!([shipment_id]));
            result
        };
        let label=if method=="PICKUP"{"방문 수령"}else{"직접 인계"};
        let pending_text=format!("김테스트 {label} 인계 대기");
        let completed_text=format!("김테스트 {label} 인계 완료");
        let check_history=|state:&Value,complete:bool,cost_known:bool| {
            let rows=history(state);
            let message=if complete{&completed_text}else{&pending_text};
            assert_eq!(rows[0]["status"],if complete{"상품 인계 완료"}else{"상품 인계 대기"});
            assert_eq!(rows[0]["display"]["trackingCopyReady"],complete);
            assert_eq!(rows[0]["display"]["trackingMessage"],message.as_str());
            assert_eq!(rows[0]["display"]["trackingCopyEntries"],json!([{
                "label":message,"message":if complete{message.as_str()}else{""}
            }]));
            let report=output("prepare_settlement",json!({"state":state,"date":"2026-11-25","historyRows":rows}));
            assert_eq!(report["orderRows"].as_array().unwrap().len(),1);
            assert_eq!(report["billedKnown"],total);
            assert_eq!(report["shippingKnown"],0);
            assert_eq!(report["orderRows"][0]["freightComplete"],cost_known);
            assert_eq!(report["orderRows"][0]["freightCost"],if cost_known{json!(0)}else{Value::Null});
            assert_eq!(report["freightUnknown"],if cost_known{0}else{1});
            assert_eq!(report["actualFreightKnown"],0);
        };
        check_history(&saved,false,false);
        let call=|s:&Value,name:&str,event:&str,value:Value|json!({
            "state":s,"action":name,"groupId":group_id,"shipmentId":shipment_id,
            "origin":"FACTORY","eventId":event,"now":at,"actor":"검증 담당자","value":value});
        assert!(rust("apply_workflow_action",call(&saved,"complete_delivery","reject",Value::Null)).is_err());
        assert_eq!(get_snapshot(&reopened).unwrap(),saved);
        let prior=saved.clone();
        let result=action(call(&saved,"complete_delivery","handover",json!({"handoverConfirmed":true})));
        saved=persist(&mut reopened,&saved,result["state"].clone());
        assert_eq!(saved["workflow"]["shipments"][0]["delivery"]["fulfillmentMethod"],method);
        assert!(saved["workflow"]["shipments"][0]["actualFreight"].is_null());
        check_history(&saved,true,false);
        assert_eq!(saved["workflow"]["queue"],json!([]));
        assert!(write_snapshot(&mut reopened,prior.clone(),prior["revision"].as_u64().unwrap(),true).is_err());
        assert!(rust("apply_workflow_action",call(&saved,"restore_shipment","restore",Value::Null)).is_err());
        let result=action(call(&saved,"record_actual_freight","cost",json!(0)));
        saved=persist(&mut reopened,&saved,result["state"].clone());
        assert_eq!(saved["workflow"]["shipments"][0]["actualFreight"]["FACTORY"],0);
        assert!(saved["workflow"]["shipments"][0]["delivery"]["actual"]["FACTORY"].is_null());
        check_history(&saved,true,true);
        drop(reopened);
        let final_reopen=initialize_database(&isolated.root.join("state.sqlite")).unwrap();
        let final_state=get_snapshot(&final_reopen).unwrap();
        assert_eq!(final_state,saved);
        check_history(&final_state,true,true);
        assert_eq!(saved["orders"][0]["confirmationSnapshot"],first_confirmation);
        return;
    }
    assert_eq!(queued["entries"].as_array().unwrap().len(),1);
    let queue_id=queued["entries"][0]["id"].clone();
    if mixed{
        assert_eq!(queued["entries"][0]["shipmentId"],shipment_id);
        assert_eq!(saved["workflow"]["queue"].as_array().unwrap().len(),1);
        let quick=saved["workflow"]["shipments"].as_array().unwrap().iter().find(|s|s["id"]==quick_id).unwrap();
        assert_eq!(quick["transferred"],true);
        assert_eq!(quick["quickSnapshot"]["recipient"]["quickDelivery"],true);
        assert_eq!(quick["quickSnapshot"]["sender"],json!({}));
        assert_eq!(quick["quickSnapshot"]["shipping"],26000);
        assert_eq!(saved["workflow"]["payments"],json!([]));
        let allocations=saved["workflow"]["confirmations"][0]["allocations"].as_array().unwrap();
        assert_eq!(allocations.len(),2);
        assert!(allocations.iter().any(|a|a["shipmentId"]==quick_id&&a["amount"]==56000));
        assert!(allocations.iter().any(|a|a["shipmentId"]==shipment_id&&a["amount"]==33000));
        if external_payment {
            // The original approval remains historical; only the latest
            // valid allocation for each shipment belongs in settlement.
            let latest=&saved["workflow"]["confirmations"][2];
            assert_eq!(latest["id"],"external:partial-approval");
            assert_eq!(latest["allocations"],json!([{"shipmentId":quick_id,"amount":57000}]));
        }
    }
    let preview=output("prepare_factory_export",json!({"state":saved,"ids":[queue_id]}));
    assert_eq!(preview["rows"][0]["values"][11],
        if verify_sender{po_sender["name"].clone()}else if dealer_delivery{json!("합성 등록 송하인")}else{client["name"].clone()});
    assert_eq!(preview["rows"][0]["values"][13],if verify_sender{po_sender["address"].clone()}else{client["address"].clone()});
    if correct_address{
        assert_eq!(preview["rows"][0]["values"][1],"03172");
        assert_eq!(preview["rows"][0]["values"][2],corrected_address);
        assert_eq!(saved["orders"][0]["recipients"][0]["postcode"],"03172");
        assert_eq!(saved["orders"][0]["recipients"][0]["address"],corrected_address);
    }
    assert_eq!(preview["rows"][0]["values"][14],if verify_sender{po_sender["phone"].clone()}else{client["phone"].clone()});
    assert_eq!(get_snapshot(&reopened).unwrap(),saved);
    // This tests the native export ledger boundary, not XLSX file bytes.
    let exported=output("finalize_export",json!({"state":saved,"preview":preview,
        "origin":"FACTORY","savedPath":"C:/synthetic/lifecycle.xlsx","now":at,
        "exportId":"lifecycle:export","eventId":"lifecycle:export-event"}));
    saved=persist(&mut reopened,&saved,exported["next"].clone());
    assert_eq!(saved["workflow"]["queue"][0]["status"],"EXPORTED");
    if mixed{
        let quick=action(json!({"state":saved,"action":"save_quick_driver_phone",
            "shipmentId":quick_id,"phone":"010-9876-5432","eventId":"lifecycle:quick-driver",
            "now":at,"actor":"검증 담당자"}));
        saved=persist(&mut reopened,&saved,quick["state"].clone());
        let quick=saved["workflow"]["shipments"].as_array().unwrap().iter().find(|s|s["id"]==quick_id).unwrap();
        assert_eq!(quick["quickDriverPhone"],"010-9876-5432");
        assert_eq!(quick["quickDispatchedAt"],at);
        assert_eq!(quick["actualFreight"]["FACTORY"],26000);
        assert_eq!(saved["workflow"]["queue"].as_array().unwrap().len(),1);
        drop(reopened);
        let final_reopen=initialize_database(&isolated.root.join("state.sqlite")).unwrap();
        let reopened_state=get_snapshot(&final_reopen).unwrap();
        assert_eq!(reopened_state,saved);
        assert_eq!(saved["orders"][0]["confirmationSnapshot"],first_confirmation);
        if external_payment {
            let history=rust("list_order_history",json!({"state":reopened_state,"query":"","date":"2026-11-25"})).unwrap();
            assert_eq!(history.as_array().unwrap().len(),1);
            let report=output("prepare_settlement",json!({"state":reopened_state,"date":"2026-11-25","historyRows":history}));
            assert_eq!(report["orderRows"].as_array().unwrap().len(),1);
            assert_eq!(report["billedKnown"],90000);
            assert_eq!(report["approvedPaymentKnown"],90000);
            assert_eq!(report["orderRows"][0]["paymentApproved"],90000);
            assert_eq!(report["orderRows"][0]["outstanding"],0);
            assert_eq!(report["paidCash"],0);
            assert_eq!(report["allocatedCash"],0);
            assert_eq!(report["paymentRows"],json!([]));
        }
        return;
    }
    let report=|state:&Value| {
        let history=rust("list_order_history",json!({"state":state,"query":"","date":"2026-11-25"})).unwrap();
        assert_eq!(history.as_array().unwrap().len(),1);
        assert_eq!(history[0]["shipmentIds"],json!([shipment_id]));
        (output("prepare_settlement",json!({"state":state,"date":"2026-11-25","historyRows":history})),history)
    };
    // Actual order-history copy projection: no number before a committed
    // reply, then the exact recipient and the text (including leading zeros).
    let tracking_copy=|state:&Value,registered:bool|{
        let tracking_order=state["workflow"]["shipments"].as_array().unwrap().iter().map(|ship|{
            let keys=ship["tracking"].as_object().map(|values|
                values.keys().cloned().collect::<Vec<_>>()).unwrap_or_default();
            json!({"shipmentId":ship["id"],"keys":keys})
        }).collect::<Vec<_>>();
        let rows=rust("list_order_history_view",json!({"state":state,"query":"",
            "dateFrom":"2026-11-25","dateTo":"2026-11-25","dateBasis":"RECEPTION",
            "trackingOrder":tracking_order})).unwrap();
        assert_eq!(rows[0]["shipmentIds"],json!([shipment_id]));
        let display=&rows[0]["display"];
        assert_eq!(display["trackingCopyReady"],registered);
        let text=if registered{"김테스트 001234567890"}else{"김테스트 운송장 미등록"};
        assert_eq!(display["trackingMessage"],text);
        assert_eq!(display["trackingCopyEntries"],json!([{
            "label":if registered{"김테스트 택배배송 001234567890"}else{"김테스트 택배배송 운송장 미등록"},
            "message":if registered{text}else{""}
        }]));
    };
    tracking_copy(&saved,false);
    let (before_reply,history)=report(&saved);
    assert_eq!(history[0]["status"],"엑셀 추출 완료");
    assert_eq!(before_reply["freightUnknown"],1);
    assert!(before_reply["orderRows"][0]["freightCost"].is_null());
    let reply=rust("analyze_factory_reply",json!({"state":saved,"sourceRowCount":1,"sourceRows":[{
        "row":2,"name":"김테스트","address":if correct_address{corrected_address}else{"서울특별시 강남구 테헤란로 123, 4층"},
        "phone":"010-1234-5678","mobile":"","rawFreight":"4,000","tracking":"001234567890",
        "trackingNumeric":false,"reservedJ":false,"extraAfterQ":false}],
        "id":"lifecycle:reply","filename":"reply.xlsx","businessDate":"2026-11-25",
        "at":at,"actor":"검증 담당자"})).unwrap();
    assert_eq!(reply["applied"],1);
    assert_eq!(get_snapshot(&reopened).unwrap(),saved);
    let replied=rust("apply_factory_reply",json!({"state":saved,"preview":reply,"freightAt":at,
        "freightEventIds":["lifecycle:actual"],"replyEventIds":["lifecycle:reply-event"]})).unwrap();
    assert_eq!(replied["applied"],1);
    assert_eq!(replied["held"],0);
    saved=persist(&mut reopened,&saved,replied["next"].clone());
    assert_eq!(saved["workflow"]["shipments"][0]["charges"]["FACTORY"],if verify_tariff{0}else{3000});
    assert_eq!(saved["workflow"]["shipments"][0]["actualFreight"]["FACTORY"],4000);
    assert_eq!(saved["workflow"]["shipments"][0]["tracking"]["FACTORY"],"001234567890");
    tracking_copy(&saved,true);
    if dealer_delivery{
        assert_eq!(saved["workflow"]["payments"],json!([]));
        assert_eq!(saved["workflow"]["confirmations"][0]["allocations"],
            json!([{"shipmentId":shipment_id,"amount":total}]));
    }else{
        assert_eq!(saved["workflow"]["payments"][0]["amount"],total);
    }
    let (settled,history)=report(&saved);
    assert_eq!(history[0]["status"],"공장 회신 완료");
    assert_eq!(settled["billedKnown"],total);
    assert_eq!(settled["vatKnown"],vat);
    assert_eq!(settled["shippingKnown"],billed_charge);
    assert_eq!(settled["paidCash"],if dealer_delivery{0}else{total});
    if dealer_delivery{assert_eq!(settled["approvedPaymentKnown"],total);}
    assert_eq!(settled["outstandingKnown"],0);
    assert_eq!(settled["actualFreightKnown"],4000);
    assert_eq!(settled["freightUnknown"],0);
    assert_eq!(get_snapshot(&reopened).unwrap(),saved);
    drop(reopened);
    let final_reopen=initialize_database(&isolated.root.join("state.sqlite")).unwrap();
    let final_state=get_snapshot(&final_reopen).unwrap();
    assert_eq!(final_state,saved);
    assert_eq!(report(&final_state).0,settled);
    tracking_copy(&final_state,true);
    if verify_sender{
        for key in ["name","address","phone"]{
            assert_eq!(final_state["orders"][0]["senderSnapshot"][key],po_sender[key]);
        }
    }
    if verify_special{
        let order=&final_state["orders"][0];
        let live=final_state["clients"].as_array().unwrap().iter().find(|c|c["id"]==client["id"]).unwrap();
        assert_eq!(live["overrides"][variant_id.as_str()],18000);
        assert_eq!(order["clientSnapshot"]["overrides"][variant_id.as_str()],30000);
        assert_eq!(order["recipients"][0]["items"][0]["unitPrice"],30000);
        assert_eq!(settled["billedKnown"],33000);
    }
    if waived{
        assert_eq!(final_state["orders"][0]["clientSnapshot"]["shippingFeeExcluded"],true);
        assert_eq!(settled["shippingKnown"],0);
        assert_eq!(settled["actualFreightKnown"],4000);
        assert_eq!(settled["billedKnown"],30000);
    }
    if verify_customer_tier{
        let notice=&final_state["workflow"]["groups"][0]["notices"][0];
        assert_eq!(notice["account"]["id"],"account:lifecycle");
        assert_eq!(notice["account"]["number"],"123-456");
        let live=final_state["clients"].as_array().unwrap().iter().find(|c|c["id"]==client["id"]).unwrap();
        assert_eq!(live["preferredAccountId"],"account:new-client");
    }
    assert_eq!(final_state["orders"][0]["confirmationSnapshot"],first_confirmation);
    drop(final_reopen);
}

#[test]
fn native_postpaid_stage_approval_audit_and_revision_survive_sqlite_reopen() {
    let (isolated, mut conn) = IsolatedDatabase::open();
    let source = stage_three(&get_snapshot(&conn).unwrap(), "POSTPAID");
    let saved = write_snapshot(&mut conn, source, 0, true).unwrap();
    let decision = rust("apply_workflow_action", json!({
        "state":saved,"action":"advance_group","groupId":"group:synthetic",
        "eventId":"event:postpaid-approval",
        "now":"2026-11-13T12:30:00+09:00","actor":"검증 담당자"
    })).expect("postpaid order should be able to approve stage 4");
    assert_eq!(decision["step"], 4);
    let approved = decision["state"].clone();
    assert_eq!(approved["workflow"]["shipments"][0]["step"], 4);
    rust("validate_workflow", json!({
        "state":approved,"before":saved
    })).expect("native audit and workflow must validate before SQLite commit");
    let committed = write_snapshot(&mut conn, approved, 1, true)
        .expect("approved transition must persist atomically");
    assert_eq!(committed["revision"], 2);
    assert!(committed["workflow"]["events"].as_array().unwrap().iter()
        .any(|event| event["id"]=="event:postpaid-approval"
            && event["action"]=="후불 출고 승인"));
    let stale = write_snapshot(&mut conn, saved.clone(), 1, true)
        .expect_err("stale workspace must not overwrite approved workflow");
    assert!(stale.contains("다른 작업"));
    assert_eq!(get_snapshot(&conn).unwrap(), committed);
    let count:i64 = conn.query_row(
        "SELECT COUNT(*) FROM core_recipients WHERE order_id='order:synthetic'",
        [], |row|row.get(0)
    ).unwrap();
    assert_eq!(count, 1);
    drop(conn);
    let reopened = initialize_database(&isolated.root.join("state.sqlite")).unwrap();
    assert_eq!(get_snapshot(&reopened).unwrap(), committed);
    assert_eq!(committed["workflow"]["shipments"][0]["step"], 4);
    drop(reopened);
}

#[test]
fn full_staff_stage_sequence_reuses_same_native_ids_and_persists_each_step() {
    let (isolated, mut conn) = IsolatedDatabase::open();
    let mut staged = stage_three(&get_snapshot(&conn).unwrap(), "POSTPAID");
    staged["workflow"]["shipments"][0]["step"] = json!(1);
    staged["workflow"]["shipments"][0]["completedAt"] =
        json!({"1":"2026-11-13T12:00:00+09:00"});
    let mut saved = write_snapshot(&mut conn, staged, 0, true).unwrap();
    let id = saved["workflow"]["shipments"][0]["id"].clone();

    for step in 2..=4 {
        let at = format!("2026-11-13T12:{}:00+09:00", step * 10);
        let mut args = json!({
            "state":saved, "action":"advance_group",
            "groupId":"group:synthetic",
            "eventId":format!("event:advance-to-{step}"),
            "now":at, "actor":"검증 담당자"
        });
        if step == 3 {
            args["noticeId"] = json!("notice:synthetic");
            args["paymentMessage"] = json!("가상 거래처 안내: 결제정보 검증용");
        }
        let result = rust("apply_workflow_action", args)
            .unwrap_or_else(|reason|panic!("step {step} native action failed: {reason}"));
        assert_eq!(result["step"], step);
        assert_eq!(result["state"]["workflow"]["shipments"][0]["id"],id);
        assert_eq!(result["state"]["workflow"]["shipments"][0]["step"],step);
        rust("validate_workflow",json!({
            "state":result["state"],"before":saved
        })).unwrap_or_else(|reason|panic!("step {step} audit failed: {reason}"));
        let revision = saved["revision"].as_u64().unwrap();
        saved = write_snapshot(&mut conn,result["state"].clone(),revision,true)
            .unwrap_or_else(|reason|panic!("step {step} SQLite failed: {reason}"));
        assert_eq!(saved["revision"], revision+1);
        assert_eq!(get_snapshot(&conn).unwrap(),saved);
        let board = rust("preview_workflow",json!({"state":saved})).unwrap();
        assert_eq!(board["groups"][0]["step"],step);
    }
    assert_eq!(saved["revision"],4);
    assert_eq!(saved["workflow"]["groups"][0]["notices"].as_array().unwrap().len(),1);
    assert_eq!(saved["workflow"]["groups"][0]["notices"][0]["id"],"notice:synthetic");
    assert!(saved["workflow"]["events"].as_array().unwrap().iter()
        .any(|event|event["action"]=="후불 출고 승인"));
    drop(conn);
    let reopened = initialize_database(&isolated.root.join("state.sqlite")).unwrap();
    assert_eq!(get_snapshot(&reopened).unwrap(),saved);
    drop(reopened);
}

/// The visible automatic-message editor persists the template map via the
/// shared settings CAS. The real copying/notice projection must consume it.
#[test]
fn native_payment_item_template_save_reaches_notice_and_copy_text(){
    let (isolated,mut conn)=IsolatedDatabase::open();
    let mut state=stage_three(&get_snapshot(&conn).unwrap(),"POSTPAID");
    let default_text="{상품명} * {수량}개 : {금액}";
    state["settings"]["automaticMessageTemplates"]=json!({
        "paymentItem":default_text,"paymentGreeting":"QA greeting"
    });
    let saved=write_snapshot(&mut conn,state,0,true).unwrap();
    let render=|s:&Value|business_core::execute("output","render_automatic_message",json!({
        "state":s,"groupId":"group:synthetic","includeLinks":false,"includeCopyStatus":true
    })).unwrap();
    let notice=|s:&Value|business_core::execute("output","render_payment_notice",json!({
        "state":s,"groupId":"group:synthetic"
    })).unwrap()["payment"].as_str().unwrap().to_owned();
    let copy=|p:&Value|business_core::execute("output","decorate_automatic_copy",json!({
        "text":p["text"],"greeting":p["copyGreeting"],"includeGreeting":true
    })).unwrap()["text"].as_str().unwrap().to_owned();
    let before=render(&saved);
    assert_eq!(before["phase"],"payment");
    assert_eq!(before["copied"],false);
    let original=notice(&saved);
    assert_eq!(copy(&before),original);
    let line=original.lines().find(|line|line.contains(" * 1개 : ")).unwrap();
    let (product,amount)=line.split_once(" * 1개 : ").unwrap();
    assert!(!product.is_empty());
    assert_eq!(amount,"30,000원");
    assert!(original.contains("36,300원"));
    let record=rust("record_message_copy",json!({
        "state":saved,"groupId":"group:synthetic","copyType":"PAYMENT",
        "token":"template-baseline-copy","signature":before["signature"],
        "eventId":"event:template-baseline","now":"2026-11-13T12:40:00+09:00"
    })).unwrap()["state"].clone();
    let committed=write_snapshot(&mut conn,record,saved["revision"].as_u64().unwrap(),true).unwrap();
    assert_eq!(render(&committed)["copied"],true);
    let expected=json!({"automaticMessageTemplates":committed["settings"]["automaticMessageTemplates"]});
    let mut changed=expected.clone();
    changed["automaticMessageTemplates"]["paymentItem"]=json!("QA [{상품명}] x {수량} = {금액}");
    let mut invalid=changed.clone();
    invalid["automaticMessageTemplates"]["paymentItem"]=json!("QA {상품명} {수량}");
    assert!(bando_data_access::patch_settings_v2(&mut conn,true,&invalid,&expected).is_err());
    assert_eq!(get_snapshot(&conn).unwrap(),committed);
    rust("validate_automatic_templates",json!({
        "edits":changed["automaticMessageTemplates"],"orderedKeys":["paymentItem","paymentGreeting"]
    })).unwrap();
    bando_data_access::patch_settings_v2(&mut conn,true,&changed,&expected).unwrap();
    let edited=get_snapshot(&conn).unwrap();
    assert_eq!(edited["settings"]["automaticMessageTemplates"],changed["automaticMessageTemplates"]);
    for key in ["orders","workflow","clients","products","shipping"]{
        assert_eq!(edited[key],committed[key],"template cannot modify {key}");
    }
    let expected_notice=original.replace(line,&format!("QA [{product}] x 1 = {amount}"));
    let verify=|s:&Value|{
        let p=render(s);
        assert_eq!(p["phase"],"payment");
        assert_eq!(p["copyGreeting"],before["copyGreeting"]);
        assert_ne!(p["signature"],before["signature"]);
        assert_eq!(p["copied"],false,"old message copy must not certify new text");
        assert_eq!(notice(s),expected_notice);
        assert_eq!(copy(&p),expected_notice);
        assert!(p["text"].as_str().unwrap().contains("36,300원"));
    };
    verify(&edited);
    assert!(bando_data_access::patch_settings_v2(&mut conn,true,&expected,&expected).is_err());
    assert_eq!(get_snapshot(&conn).unwrap(),edited);
    drop(conn);
    let mut reopened=initialize_database(&isolated.root.join("state.sqlite")).unwrap();
    let fresh=get_snapshot(&reopened).unwrap();
    assert_eq!(fresh,edited);
    verify(&fresh);
    bando_data_access::patch_settings_v2(&mut reopened,true,&expected,&changed).unwrap();
    let restored=get_snapshot(&reopened).unwrap();
    assert_eq!(notice(&restored),original);
    assert_eq!(copy(&render(&restored)),original);
    assert_eq!(restored["orders"],committed["orders"]);
    assert_eq!(restored["workflow"],committed["workflow"]);
}

#[test]
fn payment_copy_evidence_survives_sqlite_reopen_and_rejects_changed_account(){
    let (isolated,mut conn)=IsolatedDatabase::open();
    let state=stage_three(&get_snapshot(&conn).unwrap(),"POSTPAID");
    let saved=write_snapshot(&mut conn,state,0,true).unwrap();
    let status=|state:&Value|{
        business_core::execute("output","payment_copy_status",json!({
            "state":state,"groupId":"group:synthetic","mode":"payment_copy_status"
        })).unwrap()["copied"].as_bool().unwrap()
    };
    assert!(!status(&saved));
    let message=business_core::execute("output","render_automatic_message",json!({
        "state":&saved,"groupId":"group:synthetic","includeLinks":false
    })).unwrap();
    let signature=message["signature"].as_str().filter(|s|!s.is_empty()).unwrap();
    let record=|state:&Value,copy_type:&str,token:&str,event_id:&str|{
        rust("record_message_copy",json!({
            "state":state,"groupId":"group:synthetic","copyType":copy_type,
            "token":token,"signature":signature,"eventId":event_id,
            "now":"2026-11-13T12:40:00+09:00"
        })).unwrap()["state"].clone()
    };
    let request=record(&saved,"REQUEST","request-token","event:request-copy");
    assert!(!status(&request),"request copy must not count as payment copy");
    let copied=record(&request,"PAYMENT","payment-token","event:payment-copy");
    assert!(status(&copied));
    let copy_event=copied["workflow"]["events"].as_array().unwrap().last().unwrap();
    assert!(copy_event["after"]["billing"]["total"].as_i64().is_some());
    let notice=|state:&Value|{
        rust("workflow_issues",json!({"state":state,"groupId":"group:synthetic"}))
            .unwrap()["issues"].as_array().unwrap().iter()
            .any(|issue|issue["kind"]=="NOTICE")
    };
    let mut flagged=copied.clone();
    flagged["workflow"]["groups"][0]["needsNotice"]=json!(true);
    assert!(!notice(&flagged),"unchanged copied amount/account must not show a notice");
    let mut changed_account=flagged.clone();
    changed_account["settings"]["accounts"][0]["number"]=json!("987-654");
    assert!(notice(&changed_account),"copied account change must show a notice");
    assert_eq!(record(&copied,"PAYMENT","payment-token","event:duplicate-copy"),copied,
        "one clipboard transaction must create only one audit event");
    assert_eq!(copied["workflow"]["shipments"],saved["workflow"]["shipments"]);
    assert_eq!(copied["orders"],saved["orders"]);
    rust("validate_workflow",json!({"state":&copied,"before":&saved})).unwrap();
    let committed=write_snapshot(&mut conn,copied,1,true).unwrap();
    drop(conn);
    let reopened=initialize_database(&isolated.root.join("state.sqlite")).unwrap();
    let mut fresh=get_snapshot(&reopened).unwrap();
    assert_eq!(fresh,committed);
    assert!(status(&fresh));
    fresh["settings"]["accounts"][0]["number"]=json!("987-654");
    assert!(!status(&fresh),"different payment account must require fresh copy evidence");
    drop(reopened);
}

#[test]
fn native_prepaid_stage_rejection_leaves_sqlite_order_and_audit_untouched() {
    let (isolated, mut conn) = IsolatedDatabase::open();
    let source = stage_three(&get_snapshot(&conn).unwrap(), "PREPAID");
    let saved = write_snapshot(&mut conn, source, 0, true).unwrap();
    let count = saved["workflow"]["events"].as_array().unwrap().len();
    let issue = rust("apply_workflow_action", json!({
        "state":saved,"action":"advance_group","groupId":"group:synthetic",
        "eventId":"event:unpaid-approval",
        "now":"2026-11-13T12:30:00+09:00","actor":"검증 담당자"
    })).expect_err("a prepaid shipment cannot advance without a payment");
    assert!(issue.contains("입금") || issue.contains("부족"),
        "must explain the missing payment: {issue}");
    assert_eq!(get_snapshot(&conn).unwrap(), saved);
    assert_eq!(saved["workflow"]["events"].as_array().unwrap().len(),count);
    assert_eq!(saved["revision"],1);
    drop(conn);
    let reopened = initialize_database(&isolated.root.join("state.sqlite")).unwrap();
    assert_eq!(get_snapshot(&reopened).unwrap(),saved);
    drop(reopened);
}


/// The egui model-family editor saves through this exact Tauri settings_patch
/// function. Use the REAL v2 relational SQLite initializer and disk reopen,
/// not an in-memory mock or an operational database.
/// Native model group editor writes a representative product, and the
/// reception review reads a compact SQLite projection, not the editor draft.
#[test]
fn native_model_group_representative_reaches_reception_review(){
    let (isolated,mut conn)=IsolatedDatabase::open();
    let mut initial=stage_three(&get_snapshot(&conn).unwrap(),"POSTPAID");
    let seed=initial["products"].as_array().unwrap().iter()
        .find(|p|bando_data_access::recommendable_product(p)&&
            p["variants"].as_array().is_some_and(|v|v.len()==1)&&p["requiresOption"]!=true)
        .unwrap().clone();
    for (id,variant,color,suffix) in [
        ("qa-model-a","qa-model-var-a","Black","검정"),
        ("qa-model-b","qa-model-var-b","White","흰색")
    ]{
        let mut product=seed.clone();
        product["id"]=json!(id);
        product["name"]=json!(format!("QAMG721 / {suffix}"));
        product["variants"][0]["id"]=json!(variant);
        product["variants"][0]["color"]=json!(color);
        product["category"]=json!("보면대");
        product["requiresOption"]=json!(false);
        initial["products"].as_array_mut().unwrap().push(product);
    }
    let base=write_snapshot(&mut conn,initial,0,true).unwrap();
    let baseline=base["settings"]["colorGuidanceGroups"].clone();
    let group="qa-model-group";
    let client="synthetic-workflow-client";
    let recommend=|conn:&Connection,raw:&str|{
        let snapshot=bando_data_access::read_v2_recommendation_snapshot(conn,client).unwrap();
        bando_data_access::native_catalog_recommendations::review_prepared_recommendations(
            snapshot,&json!({"clientId":client,"requests":[{
                "kind":"MODEL_CHOICE","text":raw,"matchKind":"CATEGORY","candidateIds":[],
                "color":"","refreshRecognition":true
            }]})).unwrap()[0].as_array().unwrap().clone()
    };
    let no_group=|rows:&[Value]|rows.iter().all(|p|p.get("representativeGroupId").is_none());
    let raw="QAMG721 보면대 3개";
    let first=recommend(&conn,raw);
    assert!(first.iter().any(|p|p["productId"]=="qa-model-a"),"{first:?}");
    assert!(first.iter().any(|p|p["productId"]=="qa-model-b"),"{first:?}");
    assert!(no_group(&first));
    let mut registered=Value::Object(baseline.as_object().cloned().unwrap_or_default());
    registered[group]=json!({"name":"QA model family","productIds":["qa-model-a","qa-model-b"],
        "representativeProductId":"qa-model-b"});
    let verify=|conn:&Connection,pid:&str,vid:&str|{
        let rows=recommend(conn,raw);
        assert_eq!(rows[0]["productId"],pid,"{rows:?}");
        assert_eq!(rows[0]["variantId"],vid);
        assert_eq!(rows[0]["representativeGroupId"],group);
        assert_eq!(rows.iter().filter(|p|p["productId"]==pid).count(),1);
        assert!(no_group(&recommend(conn,"QAMG721 블랙 3개")),"explicit color is not a representative suggestion");
    };
    bando_data_access::patch_model_groups_v2(&mut conn,&registered,&baseline).unwrap();
    verify(&conn,"qa-model-b","qa-model-var-b");
    let mut edited=registered.clone();
    edited[group]["representativeProductId"]=json!("qa-model-a");
    bando_data_access::patch_model_groups_v2(&mut conn,&edited,&registered).unwrap();
    verify(&conn,"qa-model-a","qa-model-var-a");
    let committed=get_snapshot(&conn).unwrap();
    let mut invalid=edited.clone();
    invalid[group]["representativeProductId"]=json!("not-a-member");
    assert!(bando_data_access::patch_model_groups_v2(&mut conn,&invalid,&edited).is_err());
    assert!(bando_data_access::patch_model_groups_v2(&mut conn,&registered,&baseline).is_err());
    assert_eq!(get_snapshot(&conn).unwrap(),committed);
    drop(conn);
    let mut reopened=initialize_database(&isolated.root.join("state.sqlite")).unwrap();
    verify(&reopened,"qa-model-a","qa-model-var-a");
    let mut removed=edited.clone();
    removed.as_object_mut().unwrap().remove(group);
    bando_data_access::patch_model_groups_v2(&mut reopened,&removed,&edited).unwrap();
    let after=get_snapshot(&reopened).unwrap();
    let rows=recommend(&reopened,raw);
    assert!(no_group(&rows));
    assert!(rows.iter().any(|p|p["productId"]=="qa-model-a"));
    assert!(rows.iter().any(|p|p["productId"]=="qa-model-b"));
    for key in ["products","orders","workflow","clients","shipping","aliases"]{
        assert_eq!(after[key],base[key],"model group must not rewrite {key}");
    }
    drop(reopened);
    let final_conn=initialize_database(&isolated.root.join("state.sqlite")).unwrap();
    assert!(no_group(&recommend(&final_conn,raw)));
    assert_eq!(get_snapshot(&final_conn).unwrap(),after);
}

#[test]
fn native_product_sale_status_save_reaches_reception_recommendations_and_review(){
    let (isolated,mut conn)=IsolatedDatabase::open();
    let mut initial=stage_three(&get_snapshot(&conn).unwrap(),"POSTPAID");
    initial["settings"]["catalogGroups"]=json!([
        {"id":"BANDOSTAND","name":"반도스탠드"},
        {"id":"BANDOMALL","name":"반도몰"},
        {"id":"business:synthetic","name":"합성 사업자"}
    ]);
    let mut product=initial["products"].as_array().unwrap().iter()
        .find(|p|bando_data_access::recommendable_product(p)&&
            p["variants"].as_array().is_some_and(|v|v.len()==1)&&p["requiresOption"]!=true)
        .unwrap().clone();
    product["id"]=json!("qa-status-product");
    product["name"]=json!("QAST831 / 보면대");
    product["active"]=json!(true);
    product["saleStatus"]=json!("판매중");
    product["category"]=json!("보면대");
    product["variants"][0]["id"]=json!("qa-status-variant");
    initial["products"].as_array_mut().unwrap().push(product);
    let base=write_snapshot(&mut conn,initial,0,true).unwrap();
    let pid="qa-status-product";
    let draft=json!({"id":"qa-status-reception","clientId":"synthetic-workflow-client",
        "salesChannelId":"channel:synthetic","recipients":[{"id":"qa-status-recipient",
            "name":"QA recipient","items":[{"id":"qa-status-item","productId":pid,
                "variantId":"qa-status-variant","name":"QAST831","quantity":1,
                "quantityConfirmed":true}]}]});
    let check=|conn:&Connection,selling:bool|{
        let catalog=bando_data_access::read_v2_catalog_snapshot(conn).unwrap();
        let listed=business_core::execute("catalog_clients","management_products",
            json!({"state":catalog,"query":"QAST831"})).unwrap();
        assert!(listed.as_array().unwrap().contains(&json!(pid)),"registered item must remain manageable");
        let snapshot=bando_data_access::read_v2_recommendation_snapshot(conn,"synthetic-workflow-client").unwrap();
        let rows=bando_data_access::native_catalog_recommendations::review_prepared_recommendations(
            snapshot,&json!({"clientId":"synthetic-workflow-client","requests":[{
                "kind":"MODEL_CHOICE","text":"QAST831 보면대 3개","matchKind":"CATEGORY",
                "candidateIds":[],"color":"","refreshRecognition":true
            }]})).unwrap();
        assert_eq!(rows[0].as_array().unwrap().iter().any(|p|p["productId"]==pid&&
            p["variantId"]=="qa-status-variant"),selling,"{rows:?}");
        let review=rust("order_issues_with_actions",json!({"state":catalog,"order":draft})).unwrap();
        let issues=review["issues"].as_array().unwrap();
        let sale=issues.iter().find(|i|i["kind"]=="SALE_STATUS"&&i["itemId"]=="qa-status-item");
        assert_eq!(sale.is_none(),selling,"{review:?}");
        if let Some(issue)=sale{
            assert_eq!(issue["canApproveCurrent"],true);
            assert!(issue["detail"].as_str().unwrap().contains("판매중지"));
        }
    };
    check(&conn,true);
    let mut current=base.clone();
    for (status,selling) in [("판매중지",false),("판매중",true)]{
        let original=current["products"].as_array().unwrap().iter()
            .find(|p|p["id"]==pid).unwrap().clone();
        let mut edited=original.clone();
        // The real detail status selector keeps the registered product active.
        edited["saleStatus"]=json!(status);
        edited["active"]=json!(true);
        let request=json!({"expectedRevision":current["revision"],"action":"upsert_product",
            "data":{"product":edited,"expectedEntity":original}});
        bando_data_access::patch_product_v2(&mut conn,&request).unwrap();
        let saved=get_snapshot(&conn).unwrap();
        let updated=saved["products"].as_array().unwrap().iter().find(|p|p["id"]==pid).unwrap();
        assert_eq!(updated["saleStatus"],status);
        assert_eq!(updated["variants"],original["variants"]);
        for key in ["orders","workflow","clients","shipping","settings"]{
            assert_eq!(saved[key],base[key],"status change must not rewrite {key}");
        }
        assert!(bando_data_access::patch_product_v2(&mut conn,&request).is_err());
        assert_eq!(get_snapshot(&conn).unwrap(),saved);
        check(&conn,selling);
        drop(conn);
        conn=initialize_database(&isolated.root.join("state.sqlite")).unwrap();
        assert_eq!(get_snapshot(&conn).unwrap(),saved);
        check(&conn,selling);
        current=saved;
    }
}

#[test]
fn native_model_group_sqlite_roundtrip_and_stale_editor_conflict() {
    let (isolated, mut conn) = IsolatedDatabase::open();
    let before = get_snapshot(&conn).expect("initial real SQLite snapshot");
    let product_ids: Vec<String> = before["products"].as_array().unwrap().iter()
        .filter(|p| {
            p["active"] != false &&
            p.get("deletedAt").is_none_or(Value::is_null) &&
            p.get("supersededBy").is_none_or(Value::is_null) &&
            p["catalog"] != "DEMO" &&
            p["variants"].as_array().is_some_and(|v| v.len() == 1
                && v.iter().all(|unit|unit["source"] != "DEMO"))
        })
        .filter_map(|p|p["id"].as_str().map(str::to_owned))
        .take(2).collect();
    assert_eq!(product_ids.len(), 2,
        "the real product seed must include two independent registered SKUs");

    let baseline = before["settings"].get("colorGuidanceGroups")
        .cloned().unwrap_or(Value::Null);
    let mut proposed = baseline.as_object().cloned().unwrap_or_default();
    let group_id = "synthetic-model-group-sqlite-roundtrip";
    assert!(!proposed.contains_key(group_id));
    proposed.insert(group_id.into(),json!({
        "name": "합성 모델군 / 타공 / 민판",
        "productIds": product_ids,
        "representativeProductId": product_ids[0]
    }));
    let proposed=Value::Object(proposed);

    // React's actual save order: validate, backup, per-key settings CAS.
    let mut candidate=before.clone();
    candidate["settings"]["colorGuidanceGroups"]=proposed.clone();
    assert_eq!(business_core::catalog_clients::execute(
        "validate_model_groups",json!({"state":candidate})).unwrap()["valid"],true);
    let backup=backup_manager::manual_backup(&conn,&isolated.root)
        .expect("create a full SQLite backup before changing a model group");
    let backup_conn=Connection::open_with_flags(
        &backup,rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    assert_eq!(get_snapshot(&backup_conn).unwrap(),before,
        "pre-save backup must contain the unchanged source snapshot");
    drop(backup_conn);

    let committed=apply_settings_patch(&mut conn,true,
        &json!({"colorGuidanceGroups":proposed}),
        &json!({"colorGuidanceGroups":baseline}))
        .expect("persist the valid family via Tauri's settings patch");
    assert_eq!(committed["settings"]["colorGuidanceGroups"],proposed);
    assert_eq!(committed["revision"].as_u64(),
        before["revision"].as_u64().map(|n|n+1));
    for field in ["products","orders","clients","aliases","queue","exports"] {
        assert_eq!(committed[field],before[field],
            "family edits must not change {field}");
    }
    drop(conn);

    // A fresh connection must hydrate precisely what the UI will reload.
    let mut reopened=initialize_database(&isolated.root.join("state.sqlite")).unwrap();
    assert_eq!(get_snapshot(&reopened).unwrap(),committed);

    // Unrelated setting edits advance the global revision but must NOT
    // invalidate a model-family draft: CAS is per settings key.
    let earlier_operator=committed["settings"].get("operatorName")
        .cloned().unwrap_or(Value::Null);
    let unrelated=apply_settings_patch(&mut reopened,true,
        &json!({"operatorName":"동시 편집 B"}),
        &json!({"operatorName":earlier_operator})).unwrap();
    assert_eq!(unrelated["settings"]["colorGuidanceGroups"],proposed);

    // Editor A can save from its original group baseline despite that change.
    let mut from_a=proposed.clone();
    from_a[group_id]["name"]=json!("모델군 A의 저장값");
    let winner=apply_settings_patch(&mut reopened,true,
        &json!({"colorGuidanceGroups":from_a}),
        &json!({"colorGuidanceGroups":proposed}))
        .expect("independent settings key must not block this save");
    assert_eq!(winner["settings"]["operatorName"],"동시 편집 B");

    // Editor B submits a conflicting change using the STALE group baseline.
    let mut from_b=proposed.clone();
    from_b[group_id]["representativeProductId"]=json!(product_ids[1]);
    let error=apply_settings_patch(&mut reopened,true,
        &json!({"colorGuidanceGroups":from_b}),
        &json!({"colorGuidanceGroups":proposed}))
        .expect_err("stale group editor must be rejected");
    assert_eq!(error,"다른 화면에서 colorGuidanceGroups 설정이 변경됐습니다. 다시 불러온 뒤 저장하세요.",
        "reject the stale field without overwriting editor A: {error}");
    assert_eq!(get_snapshot(&reopened).unwrap(),winner,
        "stale save cannot increment revision or mutate any rows");

    // Delete the saved group, then reopen SQLite one more time.
    let mut after_delete=from_a.clone();
    after_delete.as_object_mut().unwrap().remove(group_id);
    let removed=apply_settings_patch(&mut reopened,true,
        &json!({"colorGuidanceGroups":after_delete}),
        &json!({"colorGuidanceGroups":from_a})).unwrap();
    assert!(removed["settings"]["colorGuidanceGroups"].get(group_id).is_none());
    assert_eq!(removed["products"],before["products"]);
    assert_eq!(removed["orders"],before["orders"]);
    drop(reopened);
    let final_conn=initialize_database(&isolated.root.join("state.sqlite")).unwrap();
    assert_eq!(get_snapshot(&final_conn).unwrap(),removed);
    drop(final_conn);
}


/// Persist price history through real SQLite and rehydrate the same catalog
/// projection used by egui after a restart. No operating DB is accessed.
#[test]
fn native_product_price_history_cell_detail_reopen_and_stale_guard(){
    fn find<'a>(state:&'a Value,id:&str)->&'a Value{
        state["products"].as_array().unwrap().iter()
            .find(|p|p["id"].as_str()==Some(id)).unwrap()
    }
    let (isolated,mut conn)=IsolatedDatabase::open();
    let before=get_snapshot(&conn).unwrap();
    let product=before["products"].as_array().unwrap().iter()
        .find(|p|p["active"]!=false&&p.get("deletedAt").is_none_or(Value::is_null)
            &&p.get("supersededBy").is_none_or(Value::is_null)&&p["catalog"]!="DEMO"
            &&p["variants"].as_array().is_some_and(|v|v.len()==1))
        .expect("editable independent product");
    let id=product["id"].as_str().unwrap();
    let vid=product["variants"][0]["id"].as_str().unwrap();
    let old=product["variants"][0]["wholesale"].clone();
    let first=old.as_i64().unwrap_or(0)+137;
    let previous=product["priceHistory"].as_array().cloned().unwrap_or_default();
    let request=json!({"expectedRevision":before["revision"],"action":"set_price",
        "data":{"productId":id,"variantId":vid,"tier":"wholesale",
            "price":first,"expected":old}});
    bando_data_access::patch_product_v2(&mut conn,&request).expect("cell price save");
    let cell=get_snapshot(&conn).unwrap();
    let history=find(&cell,id)["priceHistory"].as_array().unwrap();
    assert_eq!(history.len(),previous.len()+1);
    assert_eq!(&history[..previous.len()],previous.as_slice());
    let entry=history.last().unwrap();
    assert_eq!(entry["field"],format!("{vid}.wholesale"));
    assert_eq!(entry["before"],old);
    assert_eq!(entry["after"],first);
    assert_eq!(entry["source"],"MANUAL");
    assert!(chrono::DateTime::parse_from_rfc3339(entry["at"].as_str().unwrap()).is_ok());

    let mut draft=find(&cell,id).clone();
    draft["variants"][0]["wholesale"]=json!(first+137);
    let old_retail=draft["variants"][0]["retail"].clone();
    let retail=old_retail.as_i64().unwrap_or(0)+139;
    draft["variants"][0]["retail"]=json!(retail);
    let detail=json!({"expectedRevision":cell["revision"],"action":"upsert_product",
        "data":{"product":draft}});
    bando_data_access::patch_product_v2(&mut conn,&detail).expect("detail price save");
    let saved=get_snapshot(&conn).unwrap();
    let history=find(&saved,id)["priceHistory"].as_array().unwrap();
    assert_eq!(history.len(),previous.len()+3);
    assert_eq!(&history[..previous.len()+1],
        find(&cell,id)["priceHistory"].as_array().unwrap().as_slice());
    assert_eq!(history[previous.len()+1]["before"],first);
    assert_eq!(history[previous.len()+1]["after"],first+137);
    assert_eq!(history[previous.len()+2]["field"],format!("{vid}.retail"));
    assert_eq!(history[previous.len()+2]["before"],old_retail);
    assert_eq!(history[previous.len()+2]["after"],retail);
    assert!(bando_data_access::patch_product_v2(&mut conn,&request).is_err());
    assert_eq!(get_snapshot(&conn).unwrap(),saved);

    let same=json!({"expectedRevision":saved["revision"],"action":"set_price",
        "data":{"productId":id,"variantId":vid,"tier":"wholesale",
            "price":first+137,"expected":first+137}});
    bando_data_access::patch_product_v2(&mut conn,&same).expect("same price save");
    let unchanged=get_snapshot(&conn).unwrap();
    assert_eq!(find(&unchanged,id)["priceHistory"],find(&saved,id)["priceHistory"]);
    for key in ["orders","clients","workflow","aliases","shipping"]{
        assert_eq!(unchanged[key],before[key],"unrelated {key} must stay unchanged");
    }
    drop(conn);
    let reopened=initialize_database(&isolated.root.join("state.sqlite")).unwrap();
    assert_eq!(get_snapshot(&reopened).unwrap(),unchanged);
    let catalog=bando_data_access::read_v2_catalog_snapshot(&reopened).unwrap();
    assert_eq!(find(&catalog,id)["priceHistory"],find(&saved,id)["priceHistory"]);
    assert_eq!(find(&catalog,id)["variants"],find(&saved,id)["variants"]);
}

/// Product Excel UI -> native workbook preview -> manual SQLite backup ->
/// direct Rust CAS writer. Uses ONLY a fresh isolated on-disk v2 database.
#[test]
fn native_product_excel_backup_commit_reopen_and_stale_revision_guard() {
    let (isolated,mut conn)=IsolatedDatabase::open();
    let before=get_snapshot(&conn).expect("real initial v2 SQLite state");
    let product=before["products"].as_array().unwrap().iter()
        .find(|p|p["active"]!=false&&
            p.get("deletedAt").is_none_or(Value::is_null)&&
            p.get("supersededBy").is_none_or(Value::is_null)&&
            p["catalog"]!="DEMO"&&
            p["variants"].as_array().is_some_and(|v|v.len()==1))
        .expect("real catalog must have an editable independent SKU");
    let variant=&product["variants"][0];
    let id=product["id"].as_str().unwrap();
    let vid=variant["id"].as_str().unwrap();
    let original_price=variant["wholesale"].as_i64().unwrap_or(0);
    let revised_price=original_price+137;
    let original_count=before["products"].as_array().unwrap().len();
    let category=product["categories"].as_array().map(|items|items.iter()
        .filter_map(Value::as_str).collect::<Vec<_>>().join(" / "))
        .unwrap_or_default();
    let value=|v:&Value,key:&str|v[key].as_str().unwrap_or("").to_owned();
    let group=if product["catalog"]=="BANDOMALL"{"반도몰"}else{"반도스탠드"};
    let origin=if product["origin"]=="STORE"{"매장"}else{"공장"};
    let price=|key:&str|variant[key].as_i64().map(|n|n.to_string())
        .unwrap_or_default();
    let source=json!({
        "revision":before["revision"],
        "products":[{"row":2,"cells":[
            id,"",value(product,"name"),value(product,"subtitle"),
            "",group,origin,category,value(product,"brandId"),
            value(product,"specification"),value(product,"sellingUnit"),
            value(product,"defaultColor"),
            if product["active"]==false{"중지"}else{"사용"},"정상"
        ]}],
        "options":[{"row":2,"cells":[
            id,"",vid,value(variant,"color"),value(variant,"option"),
            revised_price.to_string(),price("semi"),price("retail"),
            value(variant,"source"),value(variant,"siteOptionId")
        ]}]
    });
    let preview=bando_data_access::preview_unified_product_workbook(
        &before,&source
    ).expect("use authoritative native Rust preview for parsed Excel rows");
    assert!(preview["rows"].as_array().unwrap().iter().all(|r|
        r["status"]!="ERROR"&&r["status"]!="HOLD"),
        "valid price edit must not be rejected: {}",preview["rows"]);
    assert_eq!(preview["updatedProducts"],1);
    assert_eq!(get_snapshot(&conn).unwrap(),before,
        "preview cannot modify any SQLite rows");
    // Exact backup contract from React: backup before the product writer.
    let backup=backup_manager::manual_backup(&conn,&isolated.root)
        .expect("full manual SQLite backup must succeed");
    let backed=Connection::open_with_flags(
        &backup,rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    assert_eq!(get_snapshot(&backed).unwrap(),before);
    drop(backed);
    let req=json!({
        "expectedRevision":before["revision"],
        "action":"apply_product_workbook",
        "data":{"preview":preview}
    });
    let saved=bando_data_access::patch_product_v2(&mut conn,&req)
        .expect("write approved Excel through same native Rust CAS");
    assert_eq!(saved["revision"].as_u64(),
        before["revision"].as_u64().map(|n|n+1));
    let after=get_snapshot(&conn).unwrap();
    assert_eq!(after["products"].as_array().unwrap().len(),original_count,
        "Excel must preserve other products absent from the workbook");
    for key in ["orders","clients","workflow","aliases","shipping"]{
        assert_eq!(after[key],before[key],
            "product Excel cannot modify unrelated {key}");
    }
    let edited=after["products"].as_array().unwrap().iter()
        .find(|p|p["id"]==id).unwrap();
    assert_eq!(edited["variants"][0]["id"],vid);
    assert_eq!(edited["variants"][0]["wholesale"],revised_price);
    let previous=product["priceHistory"].as_array().cloned().unwrap_or_default();
    let history=edited["priceHistory"].as_array().expect("Excel price history");
    assert_eq!(history.len(),previous.len()+1,"no duplicate preview entry");
    assert_eq!(&history[..previous.len()],previous.as_slice());
    let entry=history.last().unwrap();
    assert_eq!(entry["field"],format!("{vid}.wholesale"));
    assert_eq!(entry["before"],variant["wholesale"]);
    assert_eq!(entry["after"],revised_price);
    assert_eq!(entry["source"],"MANUAL_EXCEL");
    assert!(chrono::DateTime::parse_from_rfc3339(entry["at"].as_str().unwrap()).is_ok());
    let stale=bando_data_access::patch_product_v2(&mut conn,&req)
        .expect_err("stale XLSX approval must not overwrite latest database");
    assert!(stale.contains("리비전")||stale.contains("새로고침"),
        "unexpected stale-write error: {stale}");
    assert_eq!(get_snapshot(&conn).unwrap(),after);
    drop(conn);
    let reopened=initialize_database(&isolated.root.join("state.sqlite"))
        .expect("open the same isolated v2 SQLite after commit");
    assert_eq!(get_snapshot(&reopened).unwrap(),after);
    let catalog=bando_data_access::read_v2_catalog_snapshot(&reopened).unwrap();
    let restored=catalog["products"].as_array().unwrap().iter()
        .find(|p|p["id"]==id).unwrap();
    assert_eq!(restored["priceHistory"],edited["priceHistory"]);
}

/// The settings catalog-group editor changes a name, not product identity
/// or the already confirmed order that refers to it.
#[test]
fn native_catalog_group_rename_preserves_confirmed_order_and_billing(){
    let (isolated,mut conn)=IsolatedDatabase::open();
    let source=stage_three(&get_snapshot(&conn).unwrap(),"POSTPAID");
    let before=write_snapshot(&mut conn,source,0,true).unwrap();
    let product=&before["products"][0];
    let group=bando_data_access::product_catalog_key(product).to_owned();
    let old=bando_data_access::catalog_group_name(&before,&group).to_owned();
    let totals=|state:&Value|rust("calculate_shipment_totals",json!({
        "state":state,"shipmentId":"shipment:synthetic"})).unwrap();
    let notice=|state:&Value|business_core::execute("output","render_payment_notice",json!({
        "state":state,"groupId":"group:synthetic"})).unwrap();
    let history=|state:&Value|rust("list_order_history",json!({
        "state":state,"query":"","date":"2026-11-13"})).unwrap();
    let original=totals(&before);
    assert_eq!(original["total"],36300);
    let payment=notice(&before);
    assert!(payment["payment"].as_str().unwrap().contains("36,300"));
    let prior_history=history(&before);
    assert_eq!(prior_history.as_array().unwrap().len(),1);

    let rename=json!({"expectedRevision":before["revision"],"action":"change_category","data":{
        "catalogGroup":true,"categoryId":bando_data_access::category_root_id(&group),
        "name":"Synthetic Renamed Catalog","expectedScope":bando_data_access::management_scope_token(&before,"categories")
    }});
    bando_data_access::patch_product_v2(&mut conn,&rename).expect("actual settings catalog editor write");
    let after=get_snapshot(&conn).unwrap();
    assert_ne!(old,"Synthetic Renamed Catalog");
    assert_eq!(bando_data_access::resolve_catalog_group(&after,"Synthetic Renamed Catalog").unwrap(),group);
    assert_eq!(after["revision"],before["revision"].as_u64().unwrap()+1);
    for key in ["products","orders","workflow","clients","shipping","aliases"]{
        assert_eq!(after[key],before[key],"rename must not rewrite {key}");
    }
    for key in ["businessProfiles","salesChannels","accounts"]{
        assert_eq!(after["settings"][key],before["settings"][key],"rename must not rewrite {key}");
    }
    let mut stale=rename;
    stale["data"]["name"]=json!("Obsolete Editor Name");
    assert!(bando_data_access::patch_product_v2(&mut conn,&stale).is_err());
    assert_eq!(get_snapshot(&conn).unwrap(),after);
    drop(conn);
    let reopened=initialize_database(&isolated.root.join("state.sqlite")).unwrap();
    let restored=get_snapshot(&reopened).unwrap();
    assert_eq!(restored,after);
    let catalog=bando_data_access::read_v2_catalog_snapshot(&reopened).unwrap();
    assert_eq!(bando_data_access::catalog_group_name(&catalog,&group),"Synthetic Renamed Catalog");
    assert_eq!(catalog["products"],before["products"]);
    assert_eq!(totals(&restored),original);
    assert_eq!(notice(&restored),payment);
    assert_eq!(history(&restored),prior_history);
}

/// A product management bulk edit must reach a freshly quoted order, not
/// retroactively change the previously confirmed shipment.
#[test]
fn native_product_dispatch_assignment_reaches_new_receipt_and_preserves_history(){
    let (isolated,mut conn)=IsolatedDatabase::open();
    let mut base=stage_three(&get_snapshot(&conn).unwrap(),"POSTPAID");
    base["products"][0]["origin"]=json!("FACTORY");
    base["products"][0]["variants"][0]["wholesale"]=json!(30000);
    base["settings"]["dispatchLocations"]=json!([
        {"id":"FACTORY","name":"공장","active":true,"mode":"REQUEST","fulfillmentMethods":["PARCEL"]},
        {"id":"STORE","name":"매장","active":true,"mode":"DIRECT","fulfillmentMethods":["PARCEL"]}
    ]);
    // Existing order stays with its historical route. The new route
    // permits either location and defaults to the factory.
    base["settings"]["salesChannels"].as_array_mut().unwrap().push(json!({
        "id":"channel:dispatch-test","name":"합성 출고지 경로","platform":"발주서 접수","active":true,
        "businessId":"business:synthetic","defaultDispatchLocationId":"FACTORY",
        "dispatchLocationIds":["FACTORY","STORE"],"accountId":"synthetic-account",
        "policy":{"version":2,"transactionType":"B2B","fulfillmentMethods":["PARCEL"],
            "pricing":"CLIENT_TIER","sender":"RECOGNIZED_CLIENT","freight":"DELIVERY_GROUP",
            "vat":{"enabled":false,"rateBps":1000}}
    }));
    let mut saved=write_snapshot(&mut conn,base,0,true).unwrap();
    let initial=saved.clone();
    let product=&initial["products"][0];
    let client=&initial["clients"][0];
    let draft=json!({"id":"order:new-dispatch","orderType":"AGENCY","salesChannelId":"channel:dispatch-test",
        "businessId":"business:synthetic","salesChannelSelection":"MANUAL","clientId":client["id"],
        "recipients":[{"id":"recipient:new-dispatch","name":"합성 수취인",
            "address":"서울특별시 강남구 테헤란로 123","freightCode":"010",
            "shippingCharges":{"FACTORY":3000,"STORE":2500},
            "items":[{"id":"item:new-dispatch","productId":product["id"],"variantId":product["variants"][0]["id"],
                "quantity":1,"quantityConfirmed":true}]}]});
    let quote=|state:&Value,order:&Value,origin:&str,charge:i64|{
        let q=rust("calculate_reception_quote",json!({"state":state,"order":order,"client":client})).unwrap();
        assert_eq!(q["order"]["recipients"][0]["dispatchOrigin"],origin);
        assert_eq!(q["order"]["recipients"][0]["items"][0]["origin"],origin);
        assert_eq!(q["freightLines"].as_array().unwrap().len(),1);
        assert_eq!(q["freightLines"][0]["origin"],origin);
        assert_eq!(q["freightLines"][0]["appliedCharge"],charge);
        assert_eq!(q["totals"]["subtotal"],30000);
        assert_eq!(q["totals"]["total"],30000+charge);
    };
    quote(&saved,&draft,"FACTORY",3000);
    for (from,to,effective,charge) in [("FACTORY","STORE","STORE",2500),("STORE","","FACTORY",3000)]{
        let req=json!({"expectedRevision":saved["revision"],"action":"change_product_dispatch_location","data":{
            "dispatchLocationId":to,"products":[{"productId":product["id"],"expectedOrigin":from}]
        }});
        let reply=bando_data_access::patch_product_v2(&mut conn,&req).expect("product management bulk save");
        assert_eq!(reply["productDispatchLocationResult"]["changed"],1);
        saved=get_snapshot(&conn).unwrap();
        assert_eq!(saved["products"][0]["origin"],to);
        assert_eq!(saved["products"][0]["variants"],product["variants"]);
        for field in ["orders","workflow","shipping","clients","settings"]{
            assert_eq!(saved[field],initial[field],"{field} must remain unchanged");
        }
        quote(&saved,&draft,effective,charge);
        if to=="STORE"{
            // A manual shipment selection is not silently overwritten by
            // the product default. Only new automatic orders follow it.
            let mut manual=draft.clone();
            manual["recipients"][0]["dispatchOrigin"]=json!("FACTORY");
            manual["recipients"][0]["dispatchOriginSource"]=json!("MANUAL");
            quote(&saved,&manual,"FACTORY",3000);
        }
        drop(conn);
        conn=initialize_database(&isolated.root.join("state.sqlite")).unwrap();
        assert_eq!(get_snapshot(&conn).unwrap(),saved);
        quote(&get_snapshot(&conn).unwrap(),&draft,effective,charge);
    }
}

/// The currently approved product-channel membership is a management filter,
/// not a sales permission. Test the real bulk edit and current explicit quote.
#[test]
fn native_bulk_product_channel_membership_updates_filter_without_blocking_current_receipt(){
    let (isolated,mut conn)=IsolatedDatabase::open();
    let mut base=stage_three(&get_snapshot(&conn).unwrap(),"POSTPAID");
    base["products"][0]["origin"]=json!("FACTORY");
    base["products"][0]["variants"][0]["wholesale"]=json!(30000);
    base["settings"]["dispatchLocations"]=json!([
        {"id":"FACTORY","name":"QA factory","active":true,"mode":"REQUEST","fulfillmentMethods":["PARCEL"]}
    ]);
    let channel="channel:membership-test";
    base["settings"]["salesChannels"].as_array_mut().unwrap().push(json!({
        "id":channel,"name":"QA product membership","platform":"발주서 접수","active":true,
        "businessId":"business:synthetic","defaultDispatchLocationId":"FACTORY",
        "dispatchLocationIds":["FACTORY"],"accountId":"synthetic-account",
        "policy":{"version":2,"transactionType":"B2B","fulfillmentMethods":["PARCEL"],
            "pricing":"CLIENT_TIER","sender":"RECOGNIZED_CLIENT","freight":"DELIVERY_GROUP",
            "vat":{"enabled":false,"rateBps":1000}}
    }));
    let old=write_snapshot(&mut conn,base,0,true).unwrap();
    let product=&old["products"][0];
    let pid=product["id"].clone();
    let client=&old["clients"][0];
    let draft=json!({"id":"order:new-membership","orderType":"AGENCY","salesChannelId":channel,
        "businessId":"business:synthetic","salesChannelSelection":"MANUAL","clientId":client["id"],
        "recipients":[{"id":"recipient:new-membership","name":"QA recipient",
            "address":"서울특별시 종로구 대학로 123","freightCode":"010","shippingCharges":{"FACTORY":3000},
            "items":[{"id":"item:new-membership","productId":pid,"variantId":product["variants"][0]["id"],
                "quantity":1,"quantityConfirmed":true}]}]});
    let filter=|conn:&Connection,id:&str|{
        let catalog=bando_data_access::read_v2_catalog_snapshot(conn).unwrap();
        let products=business_core::execute("catalog_clients","management_products",json!({
            "state":catalog,"query":"","salesChannelFilter":id
        })).unwrap();
        products.as_array().unwrap().contains(&pid)
    };
    let quote=|state:&Value|{
        let q=rust("calculate_reception_quote",json!({"state":state,"order":draft,"client":client})).unwrap();
        assert_eq!(q["order"]["salesChannelId"],channel);
        assert_eq!(q["order"]["recipients"][0]["items"][0]["productId"],pid);
        assert_eq!(q["totals"]["subtotal"],30000);
        assert_eq!(q["totals"]["total"],33000);
    };
    let request=|prior:&Value,target:&str,op:&str,linked:bool|json!({
        "expectedRevision":prior["revision"],"action":"change_product_sales_channels","data":{
            "salesChannelId":target,"operation":op,
            "products":[{"productId":pid,"expectedLinked":linked}]
        }
    });
    assert!(filter(&conn,"channel:synthetic"));
    assert!(!filter(&conn,channel));
    assert!(!filter(&conn,""));
    quote(&old);
    let mut invalid=request(&old,channel,"add",false);
    invalid["data"]["products"].as_array_mut().unwrap().push(json!({"productId":"missing","expectedLinked":false}));
    assert!(bando_data_access::patch_product_v2(&mut conn,&invalid).is_err());
    assert_eq!(get_snapshot(&conn).unwrap(),old);
    let mut current=old.clone();
    for (target,op,prev,links,a,b,unassigned) in [
        (channel,"add",false,json!(["channel:synthetic",channel]),true,true,false),
        ("channel:synthetic","remove",true,json!([channel]),false,true,false),
        (channel,"remove",true,json!([]),false,false,true),
        ("channel:synthetic","add",false,json!(["channel:synthetic"]),true,false,false)
    ]{
        let reply=bando_data_access::patch_product_v2(&mut conn,&request(&current,target,op,prev)).unwrap();
        assert_eq!(reply["productSalesChannelResult"]["changed"],1);
        current=get_snapshot(&conn).unwrap();
        assert_eq!(current["products"][0]["salesChannelIds"],links);
        assert_eq!(filter(&conn,"channel:synthetic"),a);
        assert_eq!(filter(&conn,channel),b);
        assert_eq!(filter(&conn,""),unassigned);
        quote(&current);
        let mut expected=product.clone();
        expected["salesChannelIds"]=links;
        expected["updatedAt"]=current["products"][0]["updatedAt"].clone();
        assert_eq!(current["products"][0],expected);
        for key in ["orders","workflow","settings","clients","shipping"]{
            assert_eq!(current[key],old[key],"{key} remains independent of membership");
        }
    }
    drop(conn);
    let reopened=initialize_database(&isolated.root.join("state.sqlite")).unwrap();
    assert_eq!(get_snapshot(&reopened).unwrap(),current);
    assert!(filter(&reopened,"channel:synthetic"));
    assert!(!filter(&reopened,channel));
    quote(&current);
}

/// Changing a product's group in Freight Manager must change the next
/// receipt's automatic parcel charge, independently for each dispatch location.
#[test]
fn native_scoped_shipping_group_assignment_reaches_receipt_quote(){
    let (isolated,mut conn)=IsolatedDatabase::open();
    let mut base=stage_three(&get_snapshot(&conn).unwrap(),"POSTPAID");
    base["products"][0]["origin"]=json!("FACTORY");
    base["products"][0]["variants"][0]["wholesale"]=json!(30000);
    base["settings"]["dispatchLocations"]=json!([
        {"id":"FACTORY","name":"QA factory","active":true,"mode":"REQUEST","fulfillmentMethods":["PARCEL"]},
        {"id":"STORE","name":"QA store","active":true,"mode":"DIRECT","fulfillmentMethods":["PARCEL"]}
    ]);
    base["settings"]["salesChannels"].as_array_mut().unwrap().push(json!({
        "id":"channel:shipping-test","name":"QA shipping group","platform":"b2b","active":true,
        "businessId":"business:synthetic","defaultDispatchLocationId":"FACTORY",
        "dispatchLocationIds":["FACTORY","STORE"],"accountId":"synthetic-account",
        "policy":{"version":2,"transactionType":"B2B","fulfillmentMethods":["PARCEL"],
            "pricing":"CLIENT_TIER","sender":"RECOGNIZED_CLIENT","freight":"DELIVERY_GROUP",
            "vat":{"enabled":false,"rateBps":1000}}
    }));
    let pid=base["products"][0]["id"].as_str().unwrap().to_owned();
    base["products"][0].as_object_mut().unwrap().remove("shippingGroupId");
    base["products"][0].as_object_mut().unwrap().remove("shippingGroupIdsByDispatchLocation");
    if let Some(rules)=base["shipping"]["productRules"].as_object_mut(){rules.remove(&pid);}
    let initial=write_snapshot(&mut conn,base,0,true).unwrap();
    let write=|conn:&mut Connection,action:&str,data:Value|{
        // Same normalization, reducer and relational transaction as LocalGateway.
        bando_data_access::update_v2_entity_if_changed(conn,true,|before|{
            let payload=bando_data_access::shipping_action::action_payload(action,&data,before)?;
            let result=rust("apply_shipping_action",payload)?;
            let mut next=if let Some(state)=result.get("state"){state.clone()}else{
                let mut s=before.clone();s["shipping"]=result["shipping"].clone();s
            };
            next["revision"]=before["revision"].clone();
            Ok((next!=*before).then_some(next))
        })
    };
    let mut groups=Vec::new();
    for (name,origin,fee) in [("QA package A","FACTORY",3000),("QA package B","FACTORY",5500),("QA store package","STORE",4200)]{
        let created=write(&mut conn,"create_group",json!({"name":name,"dispatchLocationId":origin})).unwrap();
        let id=created["shipping"]["groups"].as_array().unwrap().iter()
            .find(|g|g["name"]==name).unwrap()["id"].as_str().unwrap().to_owned();
        write(&mut conn,"save_group_rule",json!({"groupId":id,"rule":{"fees":{"1":fee},"maxBundle":1}})).unwrap();
        groups.push(id);
    }
    let assign=|conn:&mut Connection,origin:&str,group:&str|write(conn,"assign_products",
        json!({"dispatchLocationId":origin,"assignments":{(&pid):group}}));
    assign(&mut conn,"FACTORY",&groups[0]).unwrap();
    let a=assign(&mut conn,"STORE",&groups[2]).unwrap();
    assert_eq!(bando_data_access::shipping_group_id_at(&a["products"][0],&a["shipping"],"FACTORY"),groups[0]);
    let draft=json!({"id":"order:qa-shipping","orderType":"AGENCY","salesChannelId":"channel:shipping-test",
        "businessId":"business:synthetic","salesChannelSelection":"MANUAL","clientId":initial["clients"][0]["id"],
        "recipients":[{"id":"recipient:qa-shipping","name":"QA recipient","address":"QA address","freightCode":"010",
            "items":[{"id":"item:qa-shipping","productId":pid,"variantId":initial["products"][0]["variants"][0]["id"],
                "quantity":1,"quantityConfirmed":true}]}]});
    let quote=|state:&Value,origin:&str,manual:Option<i64>,fee:Option<i64>|{
        let mut order=draft.clone();
        order["recipients"][0]["dispatchOrigin"]=json!(origin);
        order["recipients"][0]["dispatchOriginSource"]=json!("MANUAL");
        if let Some(amount)=manual{order["recipients"][0]["shippingCharges"]=json!({(origin):amount});}
        let q=rust("calculate_reception_quote",json!({"state":state,"order":order,"client":initial["clients"][0]})).unwrap();
        assert_eq!(q["freightLines"].as_array().unwrap().len(),1);
        assert_eq!(q["freightLines"][0]["origin"],origin);
        assert_eq!(q["freightLines"][0]["appliedCharge"],json!(fee),"{q}");
        assert_eq!(q["totals"]["total"],json!(fee.map(|n|30000+n)));
    };
    quote(&a,"FACTORY",None,Some(3000));
    quote(&a,"STORE",None,Some(4200));
    let invalid=assign(&mut conn,"FACTORY",&groups[2]);
    assert!(invalid.is_err());
    assert_eq!(get_snapshot(&conn).unwrap(),a);
    for (group,amount) in [(&groups[1],Some(5500)),(&String::new(),None),(&groups[0],Some(3000))]{
        let saved=assign(&mut conn,"FACTORY",group).unwrap();
        assert_eq!(bando_data_access::shipping_group_id_at(&saved["products"][0],&saved["shipping"],"FACTORY"),group);
        assert_eq!(bando_data_access::shipping_group_id_at(&saved["products"][0],&saved["shipping"],"STORE"),groups[2]);
        for field in ["orders","workflow","clients","settings"]{assert_eq!(saved[field],initial[field]);}
        assert_eq!(saved["products"][0]["variants"],initial["products"][0]["variants"]);
        assert_eq!(saved["shipping"],a["shipping"]);
        quote(&saved,"FACTORY",None,amount);
        quote(&saved,"FACTORY",Some(1700),Some(1700));
        quote(&saved,"STORE",None,Some(4200));
        drop(conn);
        conn=initialize_database(&isolated.root.join("state.sqlite")).unwrap();
        assert_eq!(get_snapshot(&conn).unwrap(),saved);
        quote(&get_snapshot(&conn).unwrap(),"FACTORY",None,amount);
    }
}

/// Client editor search chips are persisted on shortNames/identifiers.
/// Both client management and the reception's native matching must consume them.
#[test]
fn native_client_search_tag_save_change_remove_reaches_reception_matching(){
    let (isolated,mut conn)=IsolatedDatabase::open();
    let mut initial=stage_three(&get_snapshot(&conn).unwrap(),"POSTPAID");
    initial["clients"][0]["identifiers"]=json!("QALEGACYID935");
    initial["clients"][0]["shortNames"]=json!("QAKEEP935");
    initial["clients"][0]["active"]=json!(true);
    let before=write_snapshot(&mut conn,initial,0,true).unwrap();
    let id=before["clients"][0]["id"].clone();
    let get_client=|state:&Value|state["clients"].as_array().unwrap().iter()
        .find(|c|c["id"]==id).unwrap().clone();
    let check=|state:&Value,term:&str,expected:bool|{
        let found=business_core::execute("catalog_clients","client_candidates",json!({
            "state":state,"query":term,"raw":term
        })).unwrap();
        assert_eq!(found["ids"].as_array().unwrap().contains(&id),expected);
        assert_eq!(found["suggestedIds"].as_array().unwrap().contains(&id),expected);
        let input=json!({"state":state,"windows":[{"kind":"CHAT","handle":"qa-chat-935","title":term}],
            "activeChatHandle":"qa-chat-935","raw":"QA shipment 1"});
        let auto=business_core::execute("catalog_clients","auto_match_reception_client",input.clone()).unwrap();
        let candidates=business_core::execute("catalog_clients","reception_client_candidates",input).unwrap();
        assert_eq!(candidates["candidates"].as_array().unwrap().iter().any(|c|c["clientId"]==id),expected);
        if expected {
            assert_eq!(auto["clientId"],id);
            assert_eq!(auto["source"],"KAKAO_TITLE");
            assert_eq!(auto["clientName"],get_client(state)["name"]);
        }else{
            assert!(auto["clientId"].is_null());
            assert_eq!(auto["source"],"NONE");
        }
    };
    let old="QATAGOLD935";let new="QATAGNEW935";
    check(&before,old,false);check(&before,new,false);
    check(&before,"QALEGACYID935",true);check(&before,"QAKEEP935",true);
    let mut current=before.clone();
    for (tags,old_present,new_present) in [
        ("QAKEEP935, QATAGOLD935",true,false),
        ("QAKEEP935, QATAGNEW935",false,true),
        ("QAKEEP935",false,false)
    ]{
        let prior=get_client(&current);
        let mut edited=prior.clone();
        edited["shortNames"]=json!(tags);
        current=bando_data_access::mutate_client_checked_v2(&mut conn,&prior,"upsert_client",&edited).unwrap();
        assert_eq!(get_client(&current)["shortNames"],tags);
        assert_eq!(get_client(&current)["identifiers"],"QALEGACYID935");
        check(&current,old,old_present);
        check(&current,new,new_present);
        check(&current,"QAKEEP935",true);
        check(&current,"QALEGACYID935",true);
        for key in ["orders","workflow","products","aliases","settings"]{
            assert_eq!(current[key],before[key],"{key} must not be rewritten by search tag edits");
        }
        let mut stale=prior.clone();
        stale["shortNames"]=json!("obsolete tag");
        assert!(bando_data_access::mutate_client_checked_v2(&mut conn,&prior,"upsert_client",&stale).is_err());
        assert_eq!(get_snapshot(&conn).unwrap(),current);
        drop(conn);
        conn=initialize_database(&isolated.root.join("state.sqlite")).unwrap();
        let reopened=get_snapshot(&conn).unwrap();
        assert_eq!(reopened,current);
        check(&reopened,old,old_present);
        check(&reopened,new,new_present);
        check(&reopened,"QALEGACYID935",true);
    }
}

/// Alias UI -> shared Rust patch_product_v2 -> original catalog_clients::save_alias
/// -> revision-checked SQLite writer. No fake backend or operating DB mutation.
#[test]
fn native_alias_sqlite_save_correction_and_stale_editor_rejection() {
    let (isolated,mut conn)=IsolatedDatabase::open();
    let before=get_snapshot(&conn).expect("production SQLite initial snapshot");
    let p=before["products"].as_array().unwrap().iter()
        .find(|p|p["active"]!=false&&
            p["variants"].as_array().is_some_and(|v|v.len()==1))
        .expect("registered seeded product");
    let pid=p["id"].as_str().unwrap();
    let revision=before["revision"].as_u64().unwrap();
    // Analyze the same order text before and after the real alias writer.
    // Inspect actual product identity and quantity, not assignment candidates.
    let recognize=|state:&Value,alias:&str| {
        let raw=format!("수취인: 김가상
{alias} 2개 서울특별시 마포구 월드컵로 20
010-2345-6789");
        let output=business_core::execute("recognition","analyze_order",
            json!({"state":state,"raw":raw,"client":Value::Null})).unwrap();
        output["recipients"].as_array().unwrap().iter()
            .flat_map(|row|row["items"].as_array().into_iter().flatten())
            .filter(|item|item["productId"]==pid).cloned().collect::<Vec<_>>()
    };
    let check=|state:&Value,alias:&str,present:bool|{
        let matched=recognize(state,alias);
        if present{
            assert_eq!(matched.len(),1,"{alias} {matched:?}");
            assert_eq!(matched[0]["variantId"],p["variants"][0]["id"]);
            assert_eq!(matched[0]["quantity"],2);
        }else{assert!(matched.is_empty(),"unexpected recognized product for {alias}: {matched:?}");}
    };
    check(&before,"XALIASQZ",false);
    check(&before,"YNEWTEXTKB",false);
    let request=json!({
        "expectedRevision":revision,"action":"save_alias",
        "data":{"record":{
            "id":"","text":"XALIASQZ",
            "productId":pid,"clientId":null
        }}
    });
    let response=bando_data_access::patch_product_v2(&mut conn,&request)
        .expect("the shared Rust product writer must save the alias");
    let first=get_snapshot(&conn).unwrap();
    assert_eq!(response["revision"],json!(revision+1));
    assert_eq!(first["revision"],response["revision"]);
    let record=first["aliases"].as_array().unwrap().iter()
        .find(|v|v["text"]=="XALIASQZ").unwrap();
    let alias_id=record["id"].as_str().unwrap().to_owned();
    assert_eq!(record["productId"],pid);
    assert_eq!(record["variantId"],p["variants"][0]["id"]);
    assert!(record["clientId"].is_null());
    assert!(record["createdAt"].is_string());
    assert_eq!(first["products"],before["products"]);
    assert_eq!(first["orders"],before["orders"]);
    check(&first,"XALIASQZ",true);
    check(&first,"YNEWTEXTKB",false);

    // Edit same alias ID without creating a duplicate row.
    let correction=json!({
        "expectedRevision":revision+1,"action":"save_alias",
        "data":{"record":{
            "id":alias_id,
            "text":"YNEWTEXTKB",
            "productId":pid,"clientId":null
        }}
    });
    bando_data_access::patch_product_v2(&mut conn,&correction).unwrap();
    let corrected=get_snapshot(&conn).unwrap();
    assert_eq!(corrected["aliases"].as_array().unwrap().len(),
        before["aliases"].as_array().unwrap().len()+1);
    assert_eq!(corrected["aliases"].as_array().unwrap()
        .iter().find(|v|v["id"]==alias_id).unwrap()["text"],
        "YNEWTEXTKB");
    check(&corrected,"XALIASQZ",false);
    check(&corrected,"YNEWTEXTKB",true);

    // Another alias editor carrying the obsolete revision is refused.
    let error=bando_data_access::patch_product_v2(&mut conn,&request)
        .expect_err("stale alias editor must never overwrite a newer alias");
    assert!(error.contains("다른 작업에서 상품 데이터가 수정"));
    assert_eq!(get_snapshot(&conn).unwrap(),corrected,
        "failed stale write must leave revisions, aliases and orders untouched");
    drop(conn);

    let mut reopen=initialize_database(&isolated.root.join("state.sqlite")).unwrap();
    let reloaded=get_snapshot(&reopen).unwrap();
    assert_eq!(reloaded,corrected);
    check(&reloaded,"XALIASQZ",false);
    check(&reloaded,"YNEWTEXTKB",true);
    let expected=reloaded["aliases"].as_array().unwrap().iter().find(|v|v["id"]==alias_id).unwrap();
    bando_data_access::patch_product_v2(&mut reopen,&json!({
        "expectedRevision":reloaded["revision"],"action":"delete_alias",
        "data":{"aliasId":alias_id,"expectedEntity":expected}
    })).unwrap();
    let deleted=get_snapshot(&reopen).unwrap();
    assert_eq!(deleted["aliases"],before["aliases"]);
    for key in ["products","orders","clients","workflow"]{assert_eq!(deleted[key],before[key]);}
    check(&deleted,"XALIASQZ",false);
    check(&deleted,"YNEWTEXTKB",false);
    drop(reopen);
    let final_reopen=initialize_database(&isolated.root.join("state.sqlite")).unwrap();
    let final_state=get_snapshot(&final_reopen).unwrap();
    assert_eq!(final_state,deleted);
    check(&final_state,"YNEWTEXTKB",false);
}


/// Brand editor -> shared Rust patch_product_v2 -> original catalog_clients::upsert_brand
/// -> revision CAS -> real v2 SQLite persistence/reopen. No production DB.
#[test]
fn native_brand_sqlite_save_correction_collision_and_reopen() {
    let (isolated,mut conn)=IsolatedDatabase::open();
    let before=get_snapshot(&conn).expect("real SQLite initial snapshot");
    let revision=before["revision"].as_u64().unwrap();
    let request=json!({
        "expectedRevision":revision,
        "action":"upsert_brand",
        "data":{
            "editing":null,
            "name":"SYNTHETIC_BRAND_20261120_ORIGINAL",
            "korean":"검증용 상표",
            "aliases":"검증상표, UNIQUEALIAS77, 검증상표",
            "evidence":"https://example.com/verified-brand"
        }
    });
    let response=bando_data_access::patch_product_v2(&mut conn,&request)
        .expect("save using the actual Rust brand editor and SQLite writer");
    assert_eq!(response["revision"],json!(revision+1));
    let created=get_snapshot(&conn).unwrap();
    assert_eq!(created["brands"].as_array().unwrap().len(),
        before["brands"].as_array().unwrap().len()+1);
    let brand=created["brands"].as_array().unwrap().iter()
        .find(|b|b["name"]=="SYNTHETIC_BRAND_20261120_ORIGINAL").unwrap();
    let id=brand["id"].as_str().unwrap().to_owned();
    assert!(!id.is_empty());
    assert_eq!(brand["korean"],"검증용 상표");
    assert_eq!(brand["aliases"],json!(["검증상표","UNIQUEALIAS77"]));
    assert_eq!(brand["evidenceUrl"],"https://example.com/verified-brand");
    for key in ["products","aliases","orders","clients","settings"]{
        assert_eq!(created[key],before[key],"brand insert must not mutate {key}");
    }
    drop(conn);

    // Fresh process-like connection reads the exact new brand and references.
    let mut reopened=initialize_database(&isolated.root.join("state.sqlite")).unwrap();
    assert_eq!(get_snapshot(&reopened).unwrap(),created);

    let corrected_request=json!({
        "expectedRevision":revision+1,
        "action":"upsert_brand",
        "data":{
            "editing":id,
            "name":"SYNTHETIC_BRAND_20261120_CORRECTED",
            "korean":"수정된 한글명",
            "aliases":"변경 별칭, EXTRAALIAS",
            "evidence":"https://example.com/updated-evidence"
        }
    });
    bando_data_access::patch_product_v2(&mut reopened,&corrected_request)
        .expect("correct existing brand without changing its ID");
    let corrected=get_snapshot(&reopened).unwrap();
    assert_eq!(corrected["brands"].as_array().unwrap().len(),
        created["brands"].as_array().unwrap().len());
    let brand=corrected["brands"].as_array().unwrap().iter()
        .find(|b|b["id"]==id).expect("same id after correction");
    assert_eq!(brand["name"],"SYNTHETIC_BRAND_20261120_CORRECTED");
    assert_eq!(brand["aliases"],json!(["변경 별칭","EXTRAALIAS"]));
    for key in ["products","aliases","orders","clients","settings"]{
        assert_eq!(corrected[key],before[key],"brand edit must not mutate {key}");
    }

    // Invalid evidence and duplicate names are rejected before write_snapshot.
    let invalid=json!({
        "expectedRevision":revision+2,
        "action":"upsert_brand",
        "data":{"editing":id,"name":"SYNTHETIC_BRAND_20261120_CORRECTED",
            "korean":"수정된 한글명","aliases":"변경 별칭",
            "evidence":"http://example.com/not-https"}
    });
    let error=bando_data_access::patch_product_v2(&mut reopened,&invalid)
        .expect_err("brand requires verified HTTPS evidence");
    assert!(error.contains("HTTPS"));
    assert_eq!(get_snapshot(&reopened).unwrap(),corrected);

    let duplicate=json!({
        "expectedRevision":revision+2,
        "action":"upsert_brand",
        "data":{"editing":null,"name":"ANOTHER_NEW_BRAND_20261120",
            "korean":"새 브랜드","aliases":"EXTRAALIAS",
            "evidence":"https://example.com/other"}
    });
    let error=bando_data_access::patch_product_v2(&mut reopened,&duplicate)
        .expect_err("shared alias cannot silently merge two brands");
    assert!(error.contains("중복됩니다"));
    assert_eq!(get_snapshot(&reopened).unwrap(),corrected);

    let stale=bando_data_access::patch_product_v2(&mut reopened,&request)
        .expect_err("stale brand editor must not overwrite newer state");
    assert!(stale.contains("다른 작업에서 상품 데이터가 수정되었습니다"));
    assert_eq!(get_snapshot(&reopened).unwrap(),corrected);
    drop(reopened);
    let after_restart=initialize_database(&isolated.root.join("state.sqlite")).unwrap();
    assert_eq!(get_snapshot(&after_restart).unwrap(),corrected);
}

#[test]
fn native_brand_sqlite_delete_checks_links_stale_entity_and_reopen(){
    let (isolated,mut conn)=IsolatedDatabase::open();
    let before=get_snapshot(&conn).unwrap();
    let created=bando_data_access::patch_product_v2(&mut conn,&json!({
        "expectedRevision":before["revision"],"action":"upsert_brand",
        "data":{"editing":null,"name":"SYNTHETIC_DELETE_BRAND_148",
            "korean":"","aliases":[],"evidence":"https://example.com/delete-brand"}
    })).unwrap();
    let brand=created["brands"].as_array().unwrap().iter()
        .find(|b|b["name"]=="SYNTHETIC_DELETE_BRAND_148").unwrap().clone();
    let id=brand["id"].as_str().unwrap();
    let request=json!({"expectedRevision":created["revision"],"action":"delete_brand",
        "data":{"brandId":id,"expectedEntity":brand,"expectedProductIds":[]}});
    let mut stale=request.clone();
    stale["data"]["expectedEntity"]["name"]=json!("stale");
    assert!(bando_data_access::patch_product_v2(&mut conn,&stale).is_err());
    assert_eq!(get_snapshot(&conn).unwrap(),created);
    let mut linked=stage_three(&created,"POSTPAID");
    linked["products"][0]["brandId"]=json!(id);
    let linked=write_snapshot(&mut conn,linked,created["revision"].as_u64().unwrap(),true).unwrap();
    assert!(bando_data_access::patch_product_v2(&mut conn,&request).unwrap_err().contains("연결 상품 목록이 변경"));
    assert_eq!(get_snapshot(&conn).unwrap(),linked);
    let mut approved=request.clone();
    approved["data"]["expectedProductIds"]=json!([linked["products"][0]["id"]]);
    let deleted=bando_data_access::patch_product_v2(&mut conn,&approved).unwrap();
    let mut expected=linked.clone();
    expected["revision"]=json!(linked["revision"].as_u64().unwrap()+1);
    expected["brands"].as_array_mut().unwrap().retain(|b|b["id"]!=id);
    expected["products"][0]["brandId"]=Value::Null;
    assert_eq!(deleted,expected,"only the selected brand, approved product link and revision may change");
    assert!(bando_data_access::patch_product_v2(&mut conn,&request).is_err());
    assert_eq!(get_snapshot(&conn).unwrap(),deleted);
    drop(conn);
    let reopened=initialize_database(&isolated.root.join("state.sqlite")).unwrap();
    assert_eq!(get_snapshot(&reopened).unwrap(),deleted);
}


/// The real category drag write feeds both the management list and the
/// manual reception product picker; unrelated membership and history survive.
#[test]
fn native_category_drag_updates_management_and_manual_product_picker(){
    let (isolated,mut conn)=IsolatedDatabase::open();
    let initial=stage_three(&get_snapshot(&conn).unwrap(),"POSTPAID");
    let base=write_snapshot(&mut conn,initial,0,true).unwrap();
    let pid=base["products"][0]["id"].clone();
    let group=bando_data_access::product_catalog_key(&base["products"][0]).to_owned();
    let root=bando_data_access::category_root_id(&group);
    let patch=|conn:&mut Connection,prior:&Value,action:&str,data:Value|{
        bando_data_access::patch_product_v2(conn,&json!({
            "expectedRevision":prior["revision"],"action":action,"data":data
        })).unwrap_or_else(|e|panic!("{action}: {e}"))
    };
    let add=|conn:&mut Connection,prior:&Value,name:&str|{
        let next=patch(conn,prior,"change_category",json!({
            "categoryId":"","name":name,"parentId":root,"transfer":true,
            "expectedScope":bando_data_access::management_scope_token(prior,"categories")
        }));
        let id=next["categories"].as_array().unwrap().iter()
            .find(|c|c["name"]==name).unwrap()["id"].as_str().unwrap().to_owned();
        (next,id)
    };
    let (s,from)=add(&mut conn,&base,"QA Move Source 431");
    let (s,to)=add(&mut conn,&s,"QA Move Target 431");
    let (s,keep)=add(&mut conn,&s,"QA Keep Membership 431");
    let product=|state:&Value|state["products"].as_array().unwrap().iter()
        .find(|p|p["id"]==pid).unwrap().clone();
    let mut p=product(&s);
    p["categories"]=json!([from,keep]);
    p["category"]=json!(format!("{} > QA Keep Membership 431",bando_data_access::catalog_group_name(&s,&group)));
    let linked=patch(&mut conn,&s,"upsert_product",json!({"product":p}));
    let p=product(&linked);
    let found=|conn:&Connection,category:&str|{
        let state=bando_data_access::read_v2_catalog_snapshot(conn).unwrap();
        let manage=business_core::execute("catalog_clients","management_products",json!({
            "state":state,"category":category,"query":""
        })).unwrap();
        let picker=business_core::execute("catalog_clients","search_products_with_urls",json!({
            "state":state,"major":category,"query":"","clientId":"synthetic-workflow-client","excludeDemo":true
        })).unwrap();
        (manage.as_array().unwrap().contains(&pid),picker["ids"].as_array().unwrap().contains(&pid))
    };
    assert_eq!(found(&conn,&from),(true,true));
    assert_eq!(found(&conn,&to),(false,false));
    assert_eq!(found(&conn,&keep),(true,true));
    let request=|prior:&Value,source:&str,target:&str,original:&Value|json!({
        "expectedRevision":prior["revision"],"action":"move_products_to_category","data":{
            "expectedScope":bando_data_access::management_scope_token(prior,"categories"),
            "changes":[{"expectedEntity":original,"source":source,"target":target}]
        }
    });
    assert!(bando_data_access::patch_product_v2(&mut conn,&request(&linked,&from,"missing",&p)).is_err());
    assert_eq!(get_snapshot(&conn).unwrap(),linked);
    let move_request=request(&linked,&from,&to,&p);
    let moved=bando_data_access::patch_product_v2(&mut conn,&move_request).unwrap();
    assert_eq!(found(&conn,&from),(false,false));
    assert_eq!(found(&conn,&to),(true,true));
    assert_eq!(found(&conn,&keep),(true,true));
    let mut expected=p.clone();
    expected["categories"]=json!([to,keep]);
    expected["updatedAt"]=product(&moved)["updatedAt"].clone();
    assert_eq!(product(&moved),expected);
    assert_eq!(moved["orders"],base["orders"]);
    assert!(bando_data_access::patch_product_v2(&mut conn,&move_request).is_err());
    assert_eq!(get_snapshot(&conn).unwrap(),moved);
    drop(conn);
    let reopened=initialize_database(&isolated.root.join("state.sqlite")).unwrap();
    assert_eq!(get_snapshot(&reopened).unwrap(),moved);
    assert_eq!(found(&reopened,&from),(false,false));
    assert_eq!(found(&reopened,&to),(true,true));
    assert_eq!(found(&reopened,&keep),(true,true));
}

#[test]
fn native_brand_sqlite_search_follows_registration_rename_and_deletion(){
    let (isolated,mut conn)=IsolatedDatabase::open();
    let initial=stage_three(&get_snapshot(&conn).unwrap(),"POSTPAID");
    let base=write_snapshot(&mut conn,initial,0,true).unwrap();
    let product=base["products"][0].clone();
    let pid=product["id"].clone();
    let patch=|conn:&mut Connection,prior:&Value,action:&str,data:Value|{
        bando_data_access::patch_product_v2(conn,&json!({
            "expectedRevision":prior["revision"],"action":action,"data":data
        })).unwrap_or_else(|e|panic!("{action}: {e}"))
    };
    let query=|conn:&Connection,operation:&str,search:&str,brand:&str|{
        let catalog=bando_data_access::read_v2_catalog_snapshot(conn).unwrap();
        business_core::execute("catalog_clients",operation,json!({
            "state":catalog,"query":search,"brand":brand,"excludeDemo":true
        })).unwrap()
    };
    let search=|conn:&Connection,q:&str|query(conn,"search_products_with_urls",q,"")["ids"].clone();
    let filter=|conn:&Connection,b:&str|query(conn,"management_products","",b);
    let includes=|ids:&Value|ids.as_array().unwrap().contains(&pid);
    assert_eq!(search(&conn,"QAbrandAliasOld927"),json!([]));
    let created=patch(&mut conn,&base,"upsert_brand",json!({
        "editing":null,"name":"QAbrand927","korean":"","aliases":"QAbrandAliasOld927",
        "evidence":"https://example.com/qa-brand"
    }));
    let id=created["brands"].as_array().unwrap().iter()
        .find(|b|b["name"]=="QAbrand927").unwrap()["id"].as_str().unwrap().to_owned();
    assert_eq!(search(&conn,"QAbrandAliasOld927"),json!([]),"brand registration alone does not link a product");
    let mut edited=product.clone();
    edited["brandId"]=json!(id);
    let linked=patch(&mut conn,&created,"upsert_product",json!({"product":edited}));
    assert_eq!(filter(&conn,&id),json!([pid]));
    assert_eq!(search(&conn,"QAbrandAliasOld927"),json!([pid]));
    assert!(!includes(&filter(&conn,"filter:brand-unassigned")));
    let renamed=patch(&mut conn,&linked,"upsert_brand",json!({
        "editing":id,"name":"QAbrandRenamed927","korean":"","aliases":"QAbrandAliasNew927",
        "evidence":"https://example.com/qa-brand"
    }));
    assert_eq!(renamed["products"],linked["products"]);
    assert_eq!(search(&conn,"QAbrandAliasOld927"),json!([]));
    assert_eq!(search(&conn,"QAbrandAliasNew927"),json!([pid]));
    assert_eq!(filter(&conn,&id),json!([pid]));
    drop(conn);
    let mut reopened=initialize_database(&isolated.root.join("state.sqlite")).unwrap();
    let actual=get_snapshot(&reopened).unwrap();
    assert_eq!(actual,renamed);
    assert_eq!(search(&reopened,"QAbrandAliasNew927"),json!([pid]));
    assert_eq!(filter(&reopened,&id),json!([pid]));
    let brand=actual["brands"].as_array().unwrap().iter().find(|b|b["id"]==id).unwrap();
    let mut deletion=json!({"brandId":id,"expectedEntity":brand,"expectedProductIds":[]});
    let request=|data:&Value|json!({"expectedRevision":actual["revision"],"action":"delete_brand","data":data});
    assert!(bando_data_access::patch_product_v2(&mut reopened,&request(&deletion)).is_err());
    assert_eq!(search(&reopened,"QAbrandAliasNew927"),json!([pid]));
    deletion["expectedProductIds"]=json!([pid]);
    let deleted=patch(&mut reopened,&actual,"delete_brand",deletion);
    assert_eq!(search(&reopened,"QAbrandAliasNew927"),json!([]));
    assert_eq!(filter(&reopened,&id),json!([]));
    assert!(includes(&filter(&reopened,"filter:brand-unassigned")));
    assert!(includes(&filter(&reopened,"")),"product remains in management");
    assert!(includes(&search(&reopened,product["name"].as_str().unwrap())),"product remains selectable by its own name");
    assert_eq!(deleted["orders"],base["orders"]);
    let mut expected=actual["products"].clone();
    expected.as_array_mut().unwrap().iter_mut().find(|p|p["id"]==pid).unwrap()["brandId"]=Value::Null;
    assert_eq!(deleted["products"],expected);
    drop(reopened);
    let final_db=initialize_database(&isolated.root.join("state.sqlite")).unwrap();
    assert_eq!(get_snapshot(&final_db).unwrap(),deleted);
    assert_eq!(search(&final_db,"QAbrandAliasNew927"),json!([]));
    assert_eq!(filter(&final_db,&id),json!([]));
    assert!(includes(&filter(&final_db,"filter:brand-unassigned")));
    assert!(includes(&filter(&final_db,"")));
    assert!(includes(&search(&final_db,product["name"].as_str().unwrap())));
}

#[test]
fn native_workflow_freight_edit_normalizes_remote_and_reopens_sqlite(){
    let (isolated,mut conn)=IsolatedDatabase::open();
    let before=get_snapshot(&conn).unwrap();
    let source=stage_three(&before,"POSTPAID");
    let saved=write_snapshot(&mut conn,source,0,true)
        .expect("stage-three workflow fixture must persist");
    let request=|state:&Value|json!({
        "state":state,"action":"set_shipment_freight",
        "groupId":"group:synthetic","shipmentId":"shipment:synthetic",
        "origin":"FACTORY","appliedCharge":6000,"remoteChecked":true,
        "eventId":"event:workflow-freight-edit",
        "now":"2026-11-13T12:45:00+09:00","actor":"검증 담당자"
    });
    assert!(rust("apply_workflow_action",request(&saved)).is_err());
    let saved=unlock_saved(&mut conn,saved,1,"freight-unlock");
    let decision=rust("apply_workflow_action",request(&saved)).expect("native workflow freight edit after undo");
    let changed=decision["state"].clone();
    assert_eq!(changed["workflow"]["shipments"][0]["charges"]["FACTORY"],3000);
    assert_eq!(changed["orders"][0]["recipients"][0]["shippingCharges"]["FACTORY"],3000);
    assert_eq!(changed["orders"][0]["recipients"][0]["remoteDelivery"]["checked"],true);
    assert_eq!(changed["workflow"]["shipments"][0]["step"],1);
    assert_eq!(changed["workflow"]["groups"][0]["needsNotice"],true);
    rust("validate_workflow",json!({
        "state":changed,"before":saved
    })).expect("freight edit, stage rollback and audit must validate");
    let committed=write_snapshot(
        &mut conn,changed,saved["revision"].as_u64().unwrap(),true
    ).expect("freight edit must persist through the authoritative SQLite transaction");
    assert_eq!(get_snapshot(&conn).unwrap(),committed);
    drop(conn);
    let reopened=initialize_database(&isolated.root.join("state.sqlite")).unwrap();
    assert_eq!(get_snapshot(&reopened).unwrap(),committed);
    assert_eq!(committed["workflow"]["shipments"][0]["charges"]["FACTORY"],3000);
    drop(reopened);
}

#[test]
fn native_workflow_confirmed_origin_edit_preserves_first_receipt_and_rechecks(){
    let (isolated,mut conn)=IsolatedDatabase::open();
    let base=get_snapshot(&conn).unwrap();
    let saved=write_snapshot(&mut conn,stage_three(&base,"POSTPAID"),0,true).unwrap();
    let command=|state:&Value,group_id:&str,origin:&str|json!({
        "action":"change_confirmed_dispatch_origin","state":state,
        "shipmentId":"shipment:synthetic","groupId":group_id,"origin":origin,
        "now":"2026-11-26T09:00:00+09:00","eventSeed":"confirmed-origin-test"
    });
    assert!(rust("order_edit_rules",command(&saved,"other-group","STORE")).is_err());
    assert!(rust("order_edit_rules",command(&saved,"group:synthetic","OTHER")).is_err());
    let mut locked=saved.clone();
    locked["workflow"]["shipments"][0]["transferred"]=json!(true);
    assert!(rust("order_edit_rules",command(&locked,"group:synthetic","STORE")).is_err());
    assert!(rust("order_edit_rules",command(&saved,"group:synthetic","STORE")).is_err());
    let saved=unlock_saved(&mut conn,saved,1,"origin-unlock");
    let result=rust("order_edit_rules",command(&saved,"group:synthetic","STORE"))
        .expect("confirmed order origin edit after undo");
    let changed=&result["state"];
    let before=&saved["orders"][0];
    let after=&changed["orders"][0];
    for key in ["raw","confirmedAt","confirmationSnapshot","receipt","senderSnapshot"]{
        assert_eq!(before[key],after[key],"immutable first receipt: {key}");
    }
    assert_eq!(after["recipients"][0]["dispatchOrigin"],"STORE");
    assert_eq!(after["recipients"][0]["items"][0]["origin"],"STORE");
    assert_eq!(after["recipients"][0]["items"][0]["unitPrice"],30000);
    let old=&saved["workflow"]["shipments"][0];
    let ship=&changed["workflow"]["shipments"][0];
    assert_eq!(ship["id"],old["id"]);
    assert_eq!(ship["completedAt"],old["completedAt"]);
    assert_eq!(ship["step"],0);
    assert_eq!(ship["charges"],json!({"STORE":null}));
    assert_eq!(changed["workflow"]["groups"][0]["needsNotice"],true);
    let old_events=saved["workflow"]["events"].as_array().unwrap();
    let events=changed["workflow"]["events"].as_array().unwrap();
    assert_eq!(&events[..old_events.len()],old_events.as_slice());
    assert!(events.iter().any(|e|e["action"]=="발송지 변경"));
    let committed=write_snapshot(&mut conn,changed.clone(),
        saved["revision"].as_u64().unwrap(),true).unwrap();
    drop(conn);
    let reopened=initialize_database(&isolated.root.join("state.sqlite")).unwrap();
    assert_eq!(get_snapshot(&reopened).unwrap(),committed);
}

#[test]
fn native_workflow_confirmed_recipient_item_edit_preserves_receipt_prices_and_ids(){
    let (isolated,mut conn)=IsolatedDatabase::open();
    let mut base=get_snapshot(&conn).unwrap();
    base["products"][0]["variants"][0]["wholesale"]=json!(30000);
    let initial=stage_three(&base,"POSTPAID");
    let saved=write_snapshot(&mut conn,initial,0,true).unwrap();
    let mut current=saved.clone();
    let product_id=current["orders"][0]["recipients"][0]["items"][0]["productId"].clone();
    let variant_id=current["orders"][0]["recipients"][0]["items"][0]["variantId"].clone();
    let command=|state:&Value,field:&str,item:Value,value:Value,seed:&str|json!({
        "action":"edit_confirmed_recipient","state":state,
        "shipmentId":"shipment:synthetic","groupId":"group:synthetic",
        "now":"2026-11-26T09:05:00+09:00","eventSeed":seed,
        "change":{"recipientId":"recipient:synthetic","field":field,"itemId":item,"value":value}
    });
    assert!(rust("order_edit_rules",command(&current,"name",Value::Null,json!("수정 수취인"),"locked")).is_err());
    let saved=unlock_saved(&mut conn,saved,1,"item-unlock");
    current=saved.clone();
    let invalid=command(&current,"quantity",json!("item:synthetic"),json!("0"),"invalid");
    assert!(rust("order_edit_rules",invalid).is_err());
    let mut wrong=command(&current,"name",Value::Null,json!("잘못된 대상"),"invalid");
    wrong["change"]["recipientId"]=json!("wrong");
    assert!(rust("order_edit_rules",wrong).is_err());
    for (index,(field,item,value)) in [
        ("name",Value::Null,json!("수정 수취인")),
        ("note",Value::Null,json!("수정 배송 요청")),
        ("quantity",json!("item:synthetic"),json!("2")),
        ("unitPrice",json!("item:synthetic"),json!(31000)),
        ("addItem",Value::Null,json!({"productId":product_id,"variantId":variant_id})),
    ].into_iter().enumerate(){
        let result=rust("order_edit_rules",command(&current,field,item,value,
            &format!("confirmed-edit-{index}"))).expect("confirmed edit");
        current=write_snapshot(&mut conn,result["state"].clone(),
            current["revision"].as_u64().unwrap(),true).expect("commit exact operational edit");
        for key in ["id","raw","confirmedAt","confirmationSnapshot","receipt","senderSnapshot"]{
            assert_eq!(current["orders"][0][key],saved["orders"][0][key],"immutable {key}");
        }
        assert_eq!(current["workflow"]["shipments"][0]["completedAt"],
            saved["workflow"]["shipments"][0]["completedAt"]);
        if index<3{assert_eq!(current["orders"][0]["recipients"][0]["items"][0]["unitPrice"],30000);}
    }
    let row=&current["orders"][0]["recipients"][0];
    assert_eq!(row["name"],"수정 수취인");
    assert_eq!(row["items"][0]["quantity"],2);
    assert_eq!(row["items"][0]["unitPrice"],31000);
    assert_eq!(row["items"].as_array().unwrap().len(),2);
    let added=row["items"][1]["id"].clone();
    let result=rust("order_edit_rules",command(&current,"removeItem",added,Value::Null,"remove-item")).unwrap();
    current=write_snapshot(&mut conn,result["state"].clone(),current["revision"].as_u64().unwrap(),true).unwrap();
    assert_eq!(current["orders"][0]["recipients"][0]["items"].as_array().unwrap().len(),1);
    assert_eq!(current["workflow"]["shipments"][0]["step"],0);
    assert_eq!(current["workflow"]["groups"][0]["needsNotice"],true);
    assert_eq!(current["workflow"]["events"].as_array().unwrap().iter()
        .filter(|e|e["action"]=="확정 주문 수정").count(),6);
    drop(conn);
    let reopened=initialize_database(&isolated.root.join("state.sqlite")).unwrap();
    assert_eq!(get_snapshot(&reopened).unwrap(),current);
}

#[test]
fn native_confirmed_dealer_and_vat_edits_keep_first_receipt_and_validate_billing(){
    let (_isolated,mut conn)=IsolatedDatabase::open();
    let mut base=get_snapshot(&conn).unwrap();
    base["products"][0]["variants"][0]["wholesale"]=json!(30000);
    base["products"][0]["variants"][0]["retail"]=json!(40000);
    let mut initial=stage_three(&base,"POSTPAID");
    let mut dealer=initial["clients"].as_array().unwrap().iter()
        .find(|c|c["id"]=="synthetic-workflow-client").unwrap().clone();
    dealer["id"]=json!("confirmed-edit-new-client");
    dealer["name"]=json!("변경 거래처");
    dealer["tier"]=json!("retail");
    initial["clients"].as_array_mut().unwrap().push(dealer);
    let saved=write_snapshot(&mut conn,initial,0,true).unwrap();
    let command=|state:&Value,field:&str,value:Value,seed:&str|json!({
        "action":"edit_confirmed_recipient","state":state,
        "shipmentId":"shipment:synthetic","groupId":"group:synthetic",
        "now":"2026-11-26T09:10:00+09:00","eventSeed":seed,
        "change":{"recipientId":"recipient:synthetic","field":field,"value":value}
    });
    let vat_value=json!({"scope":"all","recipientIds":[],"rateBps":750});
    assert!(rust("order_edit_rules",command(&saved,"vatSettings",vat_value.clone(),"vat-locked")).is_err());
    assert!(rust("order_edit_rules",command(&saved,"clientId",json!("confirmed-edit-new-client"),"client-locked")).is_err());
    let saved=unlock_saved(&mut conn,saved,1,"vat-unlock");
    let vat=rust("order_edit_rules",command(&saved,"vatSettings",vat_value,"vat-edit")).unwrap();
    let state=&vat["state"];
    assert_eq!(state["orders"][0]["recipients"][0]["vatRateBps"],750);
    let preview=rust("preview_workflow",json!({"state":state})).unwrap();
    let group=preview["groups"].as_array().unwrap().iter()
        .find(|g|g["groupId"]=="group:synthetic").unwrap();
    assert_eq!(group["totals"]["vat"],2475);
    assert_eq!(group["totals"]["total"],35475);
    let vat_saved=write_snapshot(&mut conn,state.clone(),saved["revision"].as_u64().unwrap(),true).unwrap();
    let mut blocked=vat_saved.clone();
    blocked["workflow"]["shipments"][0]["step"]=json!(4);
    assert!(rust("order_edit_rules",command(&blocked,"clientId",
        json!("confirmed-edit-new-client"),"blocked-dealer")).is_err());
    let vat_saved=unlock_saved(&mut conn,vat_saved,0,"client-unlock");
    let dealer_edit=rust("order_edit_rules",command(&vat_saved,"clientId",
        json!("confirmed-edit-new-client"),"dealer-edit")).unwrap();
    let state=&dealer_edit["state"];
    assert_eq!(state["orders"][0]["clientId"],"confirmed-edit-new-client");
    assert_eq!(state["orders"][0]["recipients"][0]["items"][0]["unitPrice"],40000);
    // The stage-three fixture carries a MANUAL 3,000 won charge.
    // A dealer change refreshes catalog prices, not manually set freight.
    assert_eq!(state["workflow"]["shipments"][0]["charges"]["FACTORY"],3000);
    let edited_preview=rust("preview_workflow",json!({"state":state})).unwrap();
    let edited_group=edited_preview["groups"].as_array().unwrap().iter()
        .find(|g|g["groupId"]=="group:synthetic").unwrap();
    assert_eq!(edited_group["totals"]["vat"],3225);
    assert_eq!(edited_group["totals"]["total"],46225);
    for key in ["id","raw","confirmedAt","confirmationSnapshot","receipt","senderSnapshot"]{
        assert_eq!(state["orders"][0][key],saved["orders"][0][key],"immutable {key}");
    }
    assert_eq!(state["workflow"]["sources"],saved["workflow"]["sources"]);
    assert_eq!(state["workflow"]["shipments"][0]["completedAt"],
        saved["workflow"]["shipments"][0]["completedAt"]);
    let committed=write_snapshot(&mut conn,state.clone(),vat_saved["revision"].as_u64().unwrap(),true).unwrap();
    assert_eq!(get_snapshot(&conn).unwrap(),committed);
}

#[test]
fn scoped_freight_reconciliation_matches_full_for_target_and_preserves_other_order(){
    let (_isolated,conn)=IsolatedDatabase::open();
    let before=get_snapshot(&conn).unwrap();
    let mut input=stage_three(&before,"POSTPAID");
    // A distinct, stale but structurally linked order must not get repaired
    // as a side effect of editing the first order's freight.
    let mut other=input["orders"][0].clone();
    other["id"]=json!("order:other");
    other["recipients"][0]["id"]=json!("recipient:other");
    other["recipients"][0]["items"][0]["id"]=json!("item:other");
    input["orders"].as_array_mut().unwrap().push(other);
    input["workflow"]["sources"].as_array_mut().unwrap().push(json!({
        "id":"source:other","orderId":"order:other","number":2,
        "dealerId":"synthetic-workflow-client"
    }));
    input["workflow"]["groups"].as_array_mut().unwrap().push(json!({
        "id":"group:order:other","sourceId":"source:other",
        "dealerId":"synthetic-workflow-client","notices":[],"needsNotice":false
    }));
    let mut ship=input["workflow"]["shipments"][0].clone();
    ship["id"]=json!("shipment:other");
    ship["orderId"]=json!("order:other");
    ship["recipientId"]=json!("recipient:other");
    ship["sourceId"]=json!("source:other");
    ship["groupId"]=json!("group:order:other");
    input["workflow"]["shipments"].as_array_mut().unwrap().push(ship);

    let at="2026-11-25T08:45:00+09:00";
    let scoped=rust("reconcile_shipment_workflow",json!({
        "state":&input,"shipmentId":"shipment:synthetic",
        "groupId":"group:synthetic","eventSeed":"scoped-test","now":at
    })).expect("scoped reconciliation");
    let full=rust("reconcile_workflow",json!({
        "state":&input,"now":at,
        "eventIds":(0..256).map(|i|format!("scoped-test:reconcile:{i}")).collect::<Vec<_>>()
    })).expect("full reconciliation");
    let next=&scoped["state"];
    assert_eq!(next["orders"][0],full["state"]["orders"][0]);
    assert_eq!(next["workflow"]["shipments"][0],full["state"]["workflow"]["shipments"][0]);
    assert_eq!(next["orders"][1],input["orders"][1]);
    assert_eq!(next["workflow"]["shipments"][1],input["workflow"]["shipments"][1]);
    assert_eq!(next["workflow"]["groups"][1],input["workflow"]["groups"][1]);
    assert_ne!(full["state"]["workflow"]["shipments"][1],input["workflow"]["shipments"][1]);
    let events=next["workflow"]["events"].as_array().unwrap();
    assert!(events.iter().skip(1).all(|event|
        event["id"].as_str().unwrap().starts_with("scoped-test:reconcile:") &&
        event["shipmentIds"].as_array().unwrap().iter().all(|id|id=="shipment:synthetic")));
    assert!(rust("reconcile_shipment_workflow",json!({
        "state":&input,"shipmentId":"shipment:synthetic",
        "groupId":"group:order:other","eventSeed":"bad","now":at
    })).is_err());
    // Compare the scoped native output against the corresponding entries
    // of a full board projection. Both receive the same unfiltered state.
    let full_board=rust("preview_workflow",json!({"state":next})).unwrap();
    let scoped_board=rust("preview_workflow",json!({
        "state":next,"groupIds":["group:synthetic"]
    })).unwrap();
    let expected=full_board["groups"].as_array().unwrap().iter()
        .filter(|row|row["groupId"]=="group:synthetic").cloned().collect::<Vec<_>>();
    assert_eq!(scoped_board["groups"],json!(expected));
    assert_eq!(expected.len(),1);
    let full_shipments=rust("read_shipments",json!({"state":next})).unwrap();
    let scoped_shipments=rust("read_shipments",json!({
        "state":next,"groupIds":["group:synthetic"]
    })).unwrap();
    let expected=full_shipments["shipments"].as_array().unwrap().iter()
        .filter(|row|row["shipmentId"]=="shipment:synthetic").cloned().collect::<Vec<_>>();
    assert_eq!(scoped_shipments["shipments"],json!(expected));
    assert_eq!(expected.len(),1);
    assert_eq!(get_snapshot(&conn).unwrap(),before);

    // Group moves use this same order-scoped reconciliation. A split
    // sibling in another group must be reconciled, but an unrelated order
    // must remain unchanged even when its own stale state is repairable.
    let mut split=input.clone();
    let mut recipient=split["orders"][0]["recipients"][0].clone();
    recipient["id"]=json!("recipient:scope-sibling");
    recipient["items"][0]["id"]=json!("item:scope-sibling");
    split["orders"][0]["recipients"].as_array_mut().unwrap().push(recipient);
    let mut sibling_group=split["workflow"]["groups"][0].clone();
    sibling_group["id"]=json!("group:scope-sibling");
    split["workflow"]["groups"].as_array_mut().unwrap().push(sibling_group);
    let mut sibling=split["workflow"]["shipments"][0].clone();
    sibling["id"]=json!("shipment:scope-sibling");
    sibling["recipientId"]=json!("recipient:scope-sibling");
    sibling["groupId"]=json!("group:scope-sibling");
    split["workflow"]["shipments"].as_array_mut().unwrap().push(sibling);
    let scope=rust("reconcile_shipment_workflow",json!({
        "state":&split,"shipmentId":"shipment:synthetic",
        "groupId":"group:synthetic","eventSeed":"group-scope","now":at
    })).unwrap();
    let all=rust("reconcile_workflow",json!({
        "state":&split,"now":at,
        "eventIds":(0..256).map(|i|format!("group-full:{i}")).collect::<Vec<_>>()
    })).unwrap();
    let scoped=&scope["state"];
    assert_eq!(scoped["orders"][0],all["state"]["orders"][0]);
    for (field,index) in [("shipments",0usize),("shipments",2),("groups",0),("groups",2)]{
        assert_eq!(scoped["workflow"][field][index],all["state"]["workflow"][field][index]);
    }
    assert_eq!(scoped["orders"][1],split["orders"][1]);
    assert_eq!(scoped["workflow"]["shipments"][1],split["workflow"]["shipments"][1]);
    assert_eq!(scoped["workflow"]["groups"][1],split["workflow"]["groups"][1]);
    let moved=rust("apply_workflow_action",json!({
        "state":scoped,"action":"regroup_shipment",
        "shipmentId":"shipment:scope-sibling","groupId":"group:scope-sibling",
        "targetGroupId":"group:synthetic","ack":true,
        "eventId":"group-scope:regroup","now":at
    })).unwrap()["state"].clone();
    assert_eq!(moved["workflow"]["shipments"][2]["groupId"],"group:synthetic");
    assert_eq!(moved["orders"][1],split["orders"][1]);
    assert_eq!(moved["workflow"]["shipments"][1],split["workflow"]["shipments"][1]);
    assert_eq!(moved["workflow"]["groups"][1],split["workflow"]["groups"][1]);
    assert_eq!(get_snapshot(&conn).unwrap(),before);
}

#[test]
fn native_snapshot_update_reuses_authoritative_before_image_and_rolls_back(){
    let (isolated,mut conn)=IsolatedDatabase::open();
    let initial=get_snapshot(&conn).unwrap();
    let fixture=undo_to(stage_three(&initial,"POSTPAID"),1,"transaction-unlock");
    let saved=write_snapshot(&mut conn,fixture,0,true).unwrap();
    let revision=saved["revision"].as_u64().unwrap();
    let mut calls=0;
    let committed=bando_data_access::update_v2_snapshot(&mut conn,revision,true,|current|{
        calls+=1;
        assert_eq!(current,&saved);
        let result=rust("apply_workflow_action",json!({
            "state":current,"action":"set_shipment_freight",
            "groupId":"group:synthetic","shipmentId":"shipment:synthetic",
            "origin":"FACTORY","appliedCharge":4000,
            "eventId":"event:transaction-freight","now":"2026-11-25T09:00:00+09:00",
            "actor":"검증 담당자"
        }))?;
        let changed=result["state"].clone();
        rust("validate_workflow",json!({"state":&changed,"before":current}))?;
        Ok(changed)
    }).expect("transactional freight update");
    assert_eq!(calls,1);
    assert_eq!(committed["revision"],revision+1);
    assert_eq!(committed["workflow"]["shipments"][0]["charges"]["FACTORY"],4000);
    assert_eq!(get_snapshot(&conn).unwrap(),committed);
    let stale=bando_data_access::update_v2_snapshot(&mut conn,revision,true,|_|{
        panic!("stale revision must be rejected before the reducer runs")
    });
    assert!(stale.is_err());
    let rejected=bando_data_access::update_v2_snapshot(&mut conn,revision+1,true,|_|{
        Err("synthetic reducer failure".into())
    });
    assert!(rejected.is_err());
    let invalid=bando_data_access::update_v2_snapshot(&mut conn,revision+1,true,|current|{
        let mut state=current.clone();
        state["orders"]=Value::Null;
        Ok(state)
    });
    assert!(invalid.is_err());
    assert_eq!(get_snapshot(&conn).unwrap(),committed);
    drop(conn);
    let reopened=initialize_database(&isolated.root.join("state.sqlite")).unwrap();
    assert_eq!(get_snapshot(&reopened).unwrap(),committed);
}


#[test]
fn freight_delta_skips_unchanged_sql_rows_and_legacy_indexes(){
    let (isolated,mut conn)=IsolatedDatabase::open();
    let initial=get_snapshot(&conn).unwrap();
    let fixture=stage_three(&initial,"POSTPAID");
    let saved=write_snapshot(&mut conn,fixture,0,true).unwrap();
    let revision=saved["revision"].as_u64().unwrap();
    // BEFORE INSERT fires even for an UPSERT that subsequently takes the
    // no-op WHERE branch. Count attempted SQL row writes, not just changes().
    conn.execute_batch("CREATE TEMP TABLE delta_probe(table_name TEXT,operation TEXT);").unwrap();
    for table in ["core_products","core_product_prices","core_clients","core_orders",
        "core_recipients","core_items","product_index","order_index"]{
        for operation in ["INSERT","UPDATE","DELETE"]{
            conn.execute_batch(&format!(
                "CREATE TEMP TRIGGER probe_{table}_{operation} BEFORE {operation} ON main.{table}
                 BEGIN INSERT INTO delta_probe VALUES ('{table}','{operation}'); END;"
            )).unwrap();
        }
    }
    let committed=bando_data_access::update_v2_snapshot(&mut conn,revision,true,|current|{
        let mut next=current.clone();
        next["orders"][0]["recipients"][0]["shippingCharges"]=json!({"FACTORY":4000});
        next["workflow"]["shipments"][0]["charges"]["FACTORY"]=json!(4000);
        Ok(next)
    }).expect("recipient-only delta");
    assert_eq!(committed["revision"],revision+1);
    assert_eq!(committed["orders"][0]["recipients"][0]["shippingCharges"]["FACTORY"],4000);
    let count:i64=conn.query_row("SELECT COUNT(*) FROM delta_probe WHERE table_name!='core_recipients'",
        [],|row|row.get(0)).unwrap();
    assert_eq!(count,0,"freight-only row edit must not attempt unrelated SQL");
    let count:i64=conn.query_row("SELECT COUNT(*) FROM delta_probe WHERE table_name='core_recipients' AND operation='UPDATE'",
        [],|row|row.get(0)).unwrap();
    assert_eq!(count,1);
    assert_eq!(get_snapshot(&conn).unwrap(),committed);
    drop(conn);
    let reopened=initialize_database(&isolated.root.join("state.sqlite")).unwrap();
    assert_eq!(get_snapshot(&reopened).unwrap(),committed);
}

#[test]
fn scoped_freight_before_read_matches_full_reducer_and_preserves_ledger(){
    let (_isolated,mut conn)=IsolatedDatabase::open();
    let initial=get_snapshot(&conn).unwrap();
    let mut fixture=stage_three(&initial,"POSTPAID");
    // Clone all evidence IDs consistently, not only the mutable order ID.
    let mut other:Value=serde_json::from_str(&fixture.to_string()
        .replace("order:synthetic","order:other")
        .replace("recipient:synthetic","recipient:other")
        .replace("item:synthetic","item:other")
        .replace("source:synthetic","source:other")
        .replace("group:synthetic","group:other")
        .replace("shipment:synthetic","shipment:other")
        .replace("event:confirmation","event:other-confirmation")).unwrap();
    // Put the edited order LAST to exercise restoration of SQL ordering.
    fixture["orders"].as_array_mut().unwrap().insert(0,other["orders"].as_array_mut().unwrap().pop().unwrap());
    for key in ["sources","groups","shipments","events"]{
        let mut row=other["workflow"][key].as_array_mut().unwrap().pop().unwrap();
        if key=="sources"{row["number"]=json!(2);}
        fixture["workflow"][key].as_array_mut().unwrap().push(row);
    }
    let saved=write_snapshot(&mut conn,fixture,0,true).unwrap();
    let revision=saved["revision"].as_u64().unwrap();
    let reduce=|state:&Value|->Result<Value,String>{
        let reconciled=rust("reconcile_shipment_workflow",json!({
            "state":state,"shipmentId":"shipment:synthetic","groupId":"group:synthetic",
            "eventSeed":"before-read-reconcile","now":"2026-11-25T09:00:00+09:00"
        }))?;
        let result=rust("apply_workflow_action",json!({
            "state":reconciled["state"],"action":"set_shipment_freight",
            "shipmentId":"shipment:synthetic","groupId":"group:synthetic",
            "origin":"FACTORY","appliedCharge":4000,
            "eventId":"before-read-edit","now":"2026-11-25T09:00:00+09:00",
            "actor":"검증 담당자"
        }))?;
        Ok(result["state"].clone())
    };
    let mut expected=reduce(&saved).unwrap();
    rust("validate_workflow",json!({"state":&expected,"before":&saved})).unwrap();
    expected["revision"]=json!(revision+1);
    let committed=bando_data_access::update_v2_freight_snapshot(
        &mut conn,revision,"shipment:synthetic","group:synthetic",|projected|{
            assert_eq!(projected["orders"].as_array().unwrap().len(),1);
            assert_eq!(projected["orders"][0]["id"],"order:synthetic");
            assert_eq!(projected["workflow"],saved["workflow"]);
            reduce(projected)
        }).unwrap();
    assert_eq!(committed,expected);
    assert_eq!(committed["orders"][0],saved["orders"][0]);
    assert_eq!(get_snapshot(&conn).unwrap(),committed);
    // Reject stale revision and out-of-scope writes without touching SQLite.
    assert!(bando_data_access::update_v2_freight_snapshot(
        &mut conn,revision,"shipment:synthetic","group:synthetic",|_|panic!("stale reducer")).is_err());
    assert!(bando_data_access::update_v2_freight_snapshot(
        &mut conn,revision+1,"shipment:synthetic","group:synthetic",|projected|{
            let mut next=projected.clone();
            next["settings"]["operatorName"]=json!("invalid scoped mutation");
            Ok(next)
        }).is_err());
    assert_eq!(get_snapshot(&conn).unwrap(),committed);
}

// Timings are diagnostic, never correctness thresholds on a shared CI VM.
#[test]
#[ignore = "explicit SQLite performance run, not a normal regression test"]
fn sqlite_freight_phase_benchmark(){
    use std::time::Instant;
    const SAMPLES:usize=7;
    fn median(values:&mut [f64])->f64{
        values.sort_by(f64::total_cmp);
        values[values.len()/2]
    }
    fn ms(start:Instant)->f64{start.elapsed().as_secs_f64()*1000.0}
    fn fixture(base:&Value,count:usize)->Value{
        let mut state=stage_three(base,"POSTPAID");
        let template=json!({"order":state["orders"][0],"workflow":state["workflow"]});
        for index in 1..count{
            let copy:Value=serde_json::from_str(&template.to_string()
                .replace("order:synthetic",&format!("order:bench-{index}"))
                .replace("recipient:synthetic",&format!("recipient:bench-{index}"))
                .replace("item:synthetic",&format!("item:bench-{index}"))
                .replace("source:synthetic",&format!("source:bench-{index}"))
                .replace("group:synthetic",&format!("group:bench-{index}"))
                .replace("shipment:synthetic",&format!("shipment:bench-{index}"))
                .replace("event:confirmation",&format!("event:bench-{index}"))).unwrap();
            state["orders"].as_array_mut().unwrap().push(copy["order"].clone());
            for key in ["sources","groups","shipments","events"]{
                let mut row=copy["workflow"][key][0].clone();
                if key=="sources"{row["number"]=json!(index+1);}
                state["workflow"][key].as_array_mut().unwrap().push(row);
            }
        }
        state
    }
    fn timed_update(conn:&mut Connection,revision:u64,scoped:bool,index:usize)
        ->(Value,[f64;4]){
        let start=Instant::now();
        let mut phases=[0.0;4];
        let reduce=|state:&Value|->Result<Value,String>{
            phases[0]=ms(start);
            let calc=Instant::now();
            let reconciled=rust("reconcile_shipment_workflow",json!({
                "state":state,"shipmentId":"shipment:synthetic","groupId":"group:synthetic",
                "eventSeed":format!("bench-reconcile-{index}"),"now":"2026-11-25T09:00:00+09:00"
            }))?;
            let result=rust("apply_workflow_action",json!({
                "state":reconciled["state"],"action":"set_shipment_freight",
                "shipmentId":"shipment:synthetic","groupId":"group:synthetic",
                "origin":"FACTORY","appliedCharge":if index%2==0{4000}else{5000},
                "eventId":format!("bench-edit-{index}"),"now":"2026-11-25T09:00:00+09:00",
                "actor":"검증 담당자"
            }))?;
            let next=result["state"].clone();
            phases[1]=ms(calc);
            Ok(next)
        };
        let saved=if scoped{
            bando_data_access::update_v2_freight_snapshot(
                conn,revision,"shipment:synthetic","group:synthetic",reduce).unwrap()
        }else{
            bando_data_access::update_v2_snapshot(conn,revision,true,reduce).unwrap()
        };
        phases[3]=ms(start);
        phases[2]=(phases[3]-phases[0]-phases[1]).max(0.0);
        (saved,phases)
    }
    for count in [1,30,100]{
        let (_full_dir,mut full)=IsolatedDatabase::open();
        let (_scoped_dir,mut scoped)=IsolatedDatabase::open();
        let source=fixture(&get_snapshot(&full).unwrap(),count);
        let initial=write_snapshot(&mut full,source.clone(),0,true).unwrap();
        assert_eq!(write_snapshot(&mut scoped,source,0,true).unwrap(),initial);
        let mut revision=initial["revision"].as_u64().unwrap();
        let mut full_times:[Vec<f64>;4]=std::array::from_fn(|_|Vec::new());
        let mut scoped_times:[Vec<f64>;4]=std::array::from_fn(|_|Vec::new());
        let mut reads=Vec::new();
        let mut validation=Vec::new();
        // Warm both connections once, then alternate measurement order.
        for index in 0..=SAMPLES{
            let ((expected,ft),(actual,st))=if index%2==0{
                let f=timed_update(&mut full,revision,false,index);
                let s=timed_update(&mut scoped,revision,true,index);
                (f,s)
            }else{
                let s=timed_update(&mut scoped,revision,true,index);
                let f=timed_update(&mut full,revision,false,index);
                (f,s)
            };
            assert_eq!(expected,actual,"full and scoped state must match");
            assert_eq!(actual["orders"].as_array().unwrap().len(),count);
            revision+=1;
            assert_eq!(actual["revision"],revision);
            let read_start=Instant::now();
            let readback=get_snapshot(&scoped).unwrap();
            let read_ms=ms(read_start);
            assert_eq!(readback,actual);
            let validation_start=Instant::now();
            rust("validate_workflow",json!({"state":actual,"before":actual})).unwrap();
            let validation_ms=ms(validation_start);
            if index>0{
                for phase in 0..4{
                    full_times[phase].push(ft[phase]);
                    scoped_times[phase].push(st[phase]);
                }
                reads.push(read_ms);
                validation.push(validation_ms);
            }
        }
        let f=full_times.each_mut().map(|v|median(v));
        let s=scoped_times.each_mut().map(|v|median(v));
        eprintln!("[sqlite-bench] orders={count} samples={SAMPLES} profile={} full_read_ms={:.3} full_reducer_ms={:.3} full_write_verify_commit_ms={:.3} full_total_ms={:.3} scoped_read_ms={:.3} scoped_reducer_ms={:.3} scoped_write_verify_commit_ms={:.3} scoped_total_ms={:.3} standalone_full_read_ms={:.3} standalone_validator_dispatch_ms={:.3}",
            if cfg!(debug_assertions){"debug"}else{"release"},
            f[0],f[1],f[2],f[3],s[0],s[1],s[2],s[3],median(&mut reads),median(&mut validation));
    }
}

#[test]
fn stable_freight_precommit_global_validation_rolls_back_unrelated_invalid_link(){
    let (_isolated,mut conn)=IsolatedDatabase::open();
    let initial=get_snapshot(&conn).unwrap();
    let saved=write_snapshot(&mut conn,stage_three(&initial,"POSTPAID"),0,true).unwrap();
    let revision=saved["revision"].as_u64().unwrap();
    // Inject an unrelated broken shipment link in the envelope only. The
    // existing global validator must reject this even though the freight
    // reducer only sees the selected order. No real operational DB is used.
    let raw:String=conn.query_row("SELECT payload FROM app_state WHERE id=1",[],|row|row.get(0)).unwrap();
    let mut envelope:Value=serde_json::from_str(&raw).unwrap();
    let mut broken=envelope["workflow"]["shipments"][0].clone();
    broken["id"]=json!("shipment:broken");
    broken["orderId"]=json!("order:missing");
    envelope["workflow"]["shipments"].as_array_mut().unwrap().push(broken);
    conn.execute("UPDATE app_state SET payload=?1 WHERE id=1",[envelope.to_string()]).unwrap();
    let before=get_snapshot(&conn).unwrap();
    let rejected=bando_data_access::update_v2_freight_snapshot(
        &mut conn,revision,"shipment:synthetic","group:synthetic",|current|{
            let mut next=current.clone();
            next["orders"][0]["recipients"][0]["shippingCharges"]=json!({"FACTORY":4000});
            next["workflow"]["shipments"][0]["charges"]["FACTORY"]=json!(4000);
            Ok(next)
        });
    assert!(rejected.unwrap_err().contains("연결"));
    assert_eq!(get_snapshot(&conn).unwrap(),before);
}

#[test]
fn relational_workflow_event_migration_and_append_preserve_audit(){
    let (isolated,mut conn)=IsolatedDatabase::open();
    let initial=get_snapshot(&conn).unwrap();
    let saved=write_snapshot(&mut conn,undo_to(stage_three(&initial,"POSTPAID"),1,"migration-unlock"),0,true).unwrap();
    let backup=bando_data_access::workflow_events::migrate_with_backup(&mut conn,&isolated.root)
        .unwrap().expect("verified migration backup");
    let backup_conn=bando_data_access::backup_service::read_backup(std::path::Path::new(&backup)).unwrap();
    assert_eq!(get_snapshot(&backup_conn).unwrap(),saved);
    drop(backup_conn);
    let mut expected=saved.clone();
    let revision=saved["revision"].as_u64().unwrap()+1;
    expected["revision"]=json!(revision);
    assert_eq!(get_snapshot(&conn).unwrap(),expected);
    let raw:String=conn.query_row("SELECT payload FROM app_state WHERE id=1",[],|r|r.get(0)).unwrap();
    let physical:Value=serde_json::from_str(&raw).unwrap();
    assert!(physical.is_array());
    let envelope=&physical[0];
    let version:i64=conn.query_row("SELECT version FROM core_schema WHERE key='business-core'",[],|r|r.get(0)).unwrap();
    assert_eq!(version,3);
    assert!(envelope["workflow"].get("events").is_none());
    assert_eq!(envelope["_workflowEventsRelational"],1);
    // Reproduce the old v2 projector: it cannot hydrate a non-object root,
    // and its raw revision query cannot return an apparently valid revision.
    let mut old_projection=physical.clone();
    assert!(bando_data_access::hydrate_v2(&conn,&mut old_projection).is_err());
    let old_revision:Option<i64>=conn.query_row("SELECT json_extract(payload,'$.revision') FROM app_state WHERE id=1",[],|r|r.get(0)).unwrap();
    assert!(old_revision.is_none());
    {
        let tx=conn.transaction().unwrap();
        tx.execute("UPDATE core_schema SET version=2 WHERE key='business-core'",[]).unwrap();
        assert!(get_snapshot(&tx).unwrap_err().contains("DB 버전 불일치"));
        tx.rollback().unwrap();
    }
    assert_eq!(envelope["_workflowEventsCount"],json!(saved["workflow"]["events"].as_array().unwrap().len()));
    assert!(bando_data_access::workflow_events::migrate_with_backup(&mut conn,&isolated.root).unwrap().is_none());
    let committed=bando_data_access::update_v2_freight_snapshot(
        &mut conn,revision,"shipment:synthetic","group:synthetic",|current|{
            let result=rust("apply_workflow_action",json!({
                "state":current,"action":"set_shipment_freight",
                "groupId":"group:synthetic","shipmentId":"shipment:synthetic",
                "origin":"FACTORY","appliedCharge":4000,"eventId":"split-audit",
                "now":"2026-11-25T09:00:00+09:00","actor":"검증 담당자"
            }))?;
            Ok(result["state"].clone())
        }).unwrap();
    assert_eq!(get_snapshot(&conn).unwrap(),committed);
    assert_eq!(committed["workflow"]["events"][0],saved["workflow"]["events"][0]);
    let count:i64=conn.query_row("SELECT COUNT(*) FROM core_workflow_events",[],|r|r.get(0)).unwrap();
    assert_eq!(count as usize,committed["workflow"]["events"].as_array().unwrap().len());
    // A missing final row leaves a contiguous sequence, so the physical
    // manifest count must independently reject tail loss and missing markers.
    {
        let tx=conn.transaction().unwrap();
        tx.execute("DELETE FROM core_workflow_events WHERE sequence=(SELECT MAX(sequence) FROM core_workflow_events)",[]).unwrap();
        assert!(get_snapshot(&tx).unwrap_err().contains("업무 이벤트 저장 개수 불일치"));
        tx.rollback().unwrap();
    }
    {
        let tx=conn.transaction().unwrap();
        tx.execute("UPDATE app_state SET payload=json_remove(payload,'$[0]._workflowEventsCount') WHERE id=1",[]).unwrap();
        assert!(get_snapshot(&tx).unwrap_err().contains("업무 이벤트 저장 개수"));
        tx.rollback().unwrap();
    }
    assert_eq!(get_snapshot(&conn).unwrap(),committed);
    let failed=bando_data_access::update_v2_snapshot(&mut conn,revision+1,true,|state|{
        let mut next=state.clone();
        next["workflow"]["events"][0]["action"]=json!("tampered");
        Ok(next)
    });
    assert!(failed.is_err());
    assert_eq!(get_snapshot(&conn).unwrap(),committed);
    drop(conn);
    let reopened=initialize_database(&isolated.root.join("state.sqlite")).unwrap();
    assert_eq!(get_snapshot(&reopened).unwrap(),committed);
    let mut reopened=reopened;
    let split_backup=bando_data_access::backup_service::manual_backup(&reopened,&isolated.root).unwrap();
    bando_data_access::backup_service::restore_backup(&mut reopened,&isolated.root,&split_backup).unwrap();
    let mut restored=committed.clone();
    restored["revision"]=json!(committed["revision"].as_u64().unwrap()+1);
    assert_eq!(get_snapshot(&reopened).unwrap(),restored);
    // Restore the original pre-migration backup, including its physical
    // schema, rather than merging its JSON into a split database.
    bando_data_access::backup_service::restore_backup(&mut reopened,&isolated.root,&backup).unwrap();
    let mut legacy=saved.clone();
    legacy["revision"]=json!(restored["revision"].as_u64().unwrap()+1);
    assert_eq!(get_snapshot(&reopened).unwrap(),legacy);
    let split_exists:bool=reopened.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='core_workflow_events')",[],|r|r.get(0)).unwrap();
    assert!(!split_exists);
    assert_eq!(reopened.query_row("SELECT version FROM core_schema WHERE key=\'business-core\'",[],|r|r.get::<_,i64>(0)).unwrap(),2);
}

#[test]
fn relational_workflow_state_migration_and_delta_preserve_links(){
    let (isolated,mut conn)=IsolatedDatabase::open();
    let initial=get_snapshot(&conn).unwrap();
    let saved=write_snapshot(&mut conn,undo_to(stage_three(&initial,"POSTPAID"),1,"migration-unlock"),0,true).unwrap();
    assert!(bando_data_access::workflow_state::migrate_with_backup(&mut conn,&isolated.root).is_err());
    bando_data_access::workflow_events::migrate_with_backup(&mut conn,&isolated.root).unwrap();
    let event_split=get_snapshot(&conn).unwrap();
    let backup=bando_data_access::workflow_state::migrate_with_backup(&mut conn,&isolated.root).unwrap().unwrap();
    let backup_conn=bando_data_access::backup_service::read_backup(std::path::Path::new(&backup)).unwrap();
    assert_eq!(get_snapshot(&backup_conn).unwrap(),event_split);
    drop(backup_conn);
    let before=get_snapshot(&conn).unwrap();
    let revision=before["revision"].as_u64().unwrap();
    assert_eq!(before["workflow"],saved["workflow"]);
    let raw:String=conn.query_row("SELECT payload FROM app_state WHERE id=1",[],|r|r.get(0)).unwrap();
    let physical:Value=serde_json::from_str(&raw).unwrap();
    assert!(physical.is_array());
    let envelope=&physical[0];
    let version:i64=conn.query_row("SELECT version FROM core_schema WHERE key='business-core'",[],|r|r.get(0)).unwrap();
    assert_eq!(version,3);
    for key in ["groups","shipments","events"]{assert!(envelope["workflow"].get(key).is_none());}
    assert_eq!(envelope["_workflowStateRelational"]["shipments"],1);
    assert!(bando_data_access::workflow_state::migrate_with_backup(&mut conn,&isolated.root).unwrap().is_none());
    let committed=bando_data_access::update_v2_freight_snapshot(
        &mut conn,revision,"shipment:synthetic","group:synthetic",|current|{
            let result=rust("apply_workflow_action",json!({
                "state":current,"action":"set_shipment_freight",
                "groupId":"group:synthetic","shipmentId":"shipment:synthetic",
                "origin":"FACTORY","appliedCharge":4000,"eventId":"split-state-freight",
                "now":"2026-11-25T09:00:00+09:00","actor":"검증 담당자"
            }))?;
            Ok(result["state"].clone())
        }).unwrap();
    assert_eq!(get_snapshot(&conn).unwrap(),committed);
    assert_eq!(committed["workflow"]["shipments"][0]["charges"]["FACTORY"],4000);
    let payload:String=conn.query_row("SELECT payload FROM core_workflow_shipments WHERE id='shipment:synthetic'",[],|r|r.get(0)).unwrap();
    assert_eq!(serde_json::from_str::<Value>(&payload).unwrap(),committed["workflow"]["shipments"][0]);
    // Reassign to a new group using the normal shared writer; the original
    // order/recipient/source identity and old group notices stay intact.
    let moved=bando_data_access::update_v2_snapshot(&mut conn,revision+1,true,|current|{
        let mut next=current.clone();
        let mut group=next["workflow"]["groups"][0].clone();
        group["id"]=json!("group:split-test");
        group["notices"]=json!([]);
        next["workflow"]["groups"].as_array_mut().unwrap().push(group);
        next["workflow"]["shipments"][0]["groupId"]=json!("group:split-test");
        Ok(next)
    }).unwrap();
    assert_eq!(get_snapshot(&conn).unwrap(),moved);
    assert_eq!(moved["workflow"]["shipments"][0]["orderId"],"order:synthetic");
    let failed=bando_data_access::update_v2_snapshot(&mut conn,revision+2,true,|current|{
        let mut next=current.clone();
        next["workflow"]["shipments"][0]["groupId"]=json!("group:missing");
        Ok(next)
    });
    assert!(failed.is_err());
    assert_eq!(get_snapshot(&conn).unwrap(),moved);
    for table in ["core_workflow_groups","core_workflow_shipments"]{
        let tx=conn.transaction().unwrap();
        tx.execute(&format!("DELETE FROM {table} WHERE position=(SELECT MAX(position) FROM {table})"),[]).unwrap();
        assert!(get_snapshot(&tx).unwrap_err().contains("배송 상태 저장 개수"));
        tx.rollback().unwrap();
    }
    assert_eq!(get_snapshot(&conn).unwrap(),moved);
    let split_backup=bando_data_access::backup_service::manual_backup(&conn,&isolated.root).unwrap();
    bando_data_access::backup_service::restore_backup(&mut conn,&isolated.root,&split_backup).unwrap();
    let mut restored=moved;
    restored["revision"]=json!(revision+3);
    assert_eq!(get_snapshot(&conn).unwrap(),restored);
}

#[test]
fn native_detach_regroup_preserves_shipment_financial_and_audit_records(){
    let (isolated,mut conn)=IsolatedDatabase::open();
    let mut fixture=stage_three(&get_snapshot(&conn).unwrap(),"POSTPAID");
    let at="2026-11-26T08:00:00+09:00";
    let mut recipient=fixture["orders"][0]["recipients"][0].clone();
    recipient["id"]=json!("recipient:second");
    recipient["name"]=json!("두번째 수취인");
    recipient["items"][0]["id"]=json!("item:second");
    fixture["orders"][0]["recipients"].as_array_mut().unwrap().push(recipient);
    // Build the two-recipient fixture before its first persisted confirmation.
    // The immutable receipt snapshot must describe the same original order.
    let order=&mut fixture["orders"][0];
    let raw="합성 상품 1개 수취인 김테스트 / 합성 상품 1개 두번째 수취인";
    order["raw"]=json!(raw);
    order["receipt"]["original"]=json!(raw);
    let recipients=order["recipients"].clone();
    let mut snapshot_data=order.clone();
    snapshot_data.as_object_mut().unwrap().remove("confirmationSnapshot");
    order["confirmationSnapshot"]["raw"]=json!(raw);
    order["confirmationSnapshot"]["recipients"]=recipients;
    order["confirmationSnapshot"]["data"]=snapshot_data;
    let mut ship=fixture["workflow"]["shipments"][0].clone();
    ship["id"]=json!("shipment:second");
    ship["recipientId"]=json!("recipient:second");
    ship["charges"]["FACTORY"]=json!(4000);
    fixture["workflow"]["shipments"].as_array_mut().unwrap().push(ship);
    let account=fixture["settings"]["accounts"][0].clone();
    fixture["workflow"]["groups"][0]["notices"]=json!([{
        "id":"notice:split","at":at,"actor":"검증 담당자",
        "shipmentIds":["shipment:synthetic","shipment:second"],
        "amounts":{"shipment:synthetic":36300,"shipment:second":37400},
        "total":73700,"account":account,"message":"기존 합계 안내"
    }]);
    fixture["workflow"]["payments"]=json!([{
        "id":"payment:split","dealerId":"synthetic-workflow-client",
        "account":account,"amount":10000,"paidAt":at,"recordedAt":at,
        "actor":"검증 담당자","memo":"",
        "allocations":[{"id":"allocation:split","shipmentId":"shipment:second","amount":10000}]
    }]);
    let saved=write_snapshot(&mut conn,fixture,0,true).unwrap();
    let revision=saved["revision"].as_u64().unwrap();
    let change=|state:&Value,action:&str,ack:bool,event:&str|{
        let result=rust("apply_workflow_action",json!({
            "state":state,"action":action,"shipmentId":"shipment:second",
            "groupId":if action=="detach_shipment"{"group:synthetic"}else{"group:detached"},
            "newGroupId":"group:detached","targetGroupId":"group:synthetic",
            "ack":ack,"eventId":event,"now":at,"actor":"검증 담당자"
        }))?;
        let next=result["state"].clone();
        rust("validate_workflow",json!({"state":&next,"before":state}))?;
        Ok::<Value,String>(next)
    };
    let assert_preserved=|next:&Value,group:&str,event_count:usize|{
        assert_eq!(next["orders"],saved["orders"]);
        for key in ["sources","payments","confirmations","queue","deliveries","changeRequests"]{
            assert_eq!(next["workflow"][key],saved["workflow"][key],"{key}");
        }
        let mut expected=saved["workflow"]["shipments"].clone();
        expected[1]["groupId"]=json!(group);
        assert_eq!(next["workflow"]["shipments"],expected);
        assert_eq!(next["workflow"]["groups"][0]["notices"],saved["workflow"]["groups"][0]["notices"]);
        let old_events=saved["workflow"]["events"].as_array().unwrap();
        let events=next["workflow"]["events"].as_array().unwrap();
        assert_eq!(events.len(),old_events.len()+event_count);
        assert_eq!(&events[..old_events.len()],old_events.as_slice());
    };
    let (split,scoped)=bando_data_access::update_v2_shipment_snapshot(
        &mut conn,revision,"shipment:second","group:synthetic",
        |state|change(state,"detach_shipment",false,"event:detach")).unwrap();
    assert!(scoped,"stable split must use the scoped writer");
    assert_preserved(&split,"group:detached",1);
    assert_eq!(split["workflow"]["groups"][0]["needsNotice"],true);
    assert_eq!(split["workflow"]["groups"][1]["needsNotice"],true);
    assert_eq!(split["workflow"]["groups"][1]["accountId"],"synthetic-account");
    assert_eq!(split["workflow"]["groups"][1]["notices"],json!([]));
    // Invalid regroup must not advance the revision or alter persisted data.
    assert!(bando_data_access::update_v2_shipment_snapshot(
        &mut conn,revision+1,"shipment:second","group:detached",
        |state|change(state,"regroup_shipment",false,"event:unapproved")).is_err());
    assert_eq!(get_snapshot(&conn).unwrap(),split);
    for (field,value) in [("step",json!(2)),("transferred",json!(true))]{
        let mut invalid=split.clone();
        invalid["workflow"]["shipments"][0][field]=value;
        assert!(change(&invalid,"regroup_shipment",true,"event:invalid").is_err());
    }
    let mut different=split.clone();
    different["workflow"]["groups"][0]["sourceId"]=json!("source:other");
    assert!(change(&different,"regroup_shipment",true,"event:source").is_err());
    let mut different=split.clone();
    different["workflow"]["groups"][0]["dealerId"]=json!("dealer:other");
    assert!(change(&different,"regroup_shipment",true,"event:dealer").is_err());
    let mut different=split.clone();
    different["settings"]["accounts"].as_array_mut().unwrap().push(json!({
        "id":"other-account","bank":"가상은행","number":"999","holder":"합성 계좌"
    }));
    different["workflow"]["groups"][0]["accountMode"]=json!("MANUAL");
    different["workflow"]["groups"][0]["accountId"]=json!("other-account");
    assert!(change(&different,"regroup_shipment",true,"event:account").is_err());
    let (merged,scoped)=bando_data_access::update_v2_shipment_snapshot(
        &mut conn,revision+1,"shipment:second","group:detached",
        |state|change(state,"regroup_shipment",true,"event:regroup")).unwrap();
    assert!(scoped,"stable regroup must use the scoped writer");
    assert_preserved(&merged,"group:synthetic",2);
    assert_eq!(merged["workflow"]["groups"][0]["needsNotice"],true);
    assert_eq!(get_snapshot(&conn).unwrap(),merged);
    drop(conn);
    let reopened=initialize_database(&isolated.root.join("state.sqlite")).unwrap();
    assert_eq!(get_snapshot(&reopened).unwrap(),merged);
}

#[test]
fn queued_order_restore_undo_lock_and_amount_comparison_survive_sqlite(){
    let (isolated,mut conn)=IsolatedDatabase::open();
    let initial=stage_three(&get_snapshot(&conn).unwrap(),"POSTPAID");
    let mut saved=write_snapshot(&mut conn,initial,0,true).unwrap();
    let call=|s:&Value,action:&str,id:&str|json!({
        "state":s,"action":action,"groupId":"group:synthetic","shipmentId":"shipment:synthetic",
        "eventId":id,"now":"2026-11-26T09:00:00+09:00","actor":"검증 담당자"
    });
    for (action,id) in [("advance_group","approve"),("process_group","queue"),("restore_queued_order","return")]{
        let result=rust("apply_workflow_action",call(&saved,action,id)).unwrap();
        saved=write_snapshot(&mut conn,result["state"].clone(),saved["revision"].as_u64().unwrap(),true).unwrap();
    }
    assert_eq!(saved["workflow"]["queue"][0]["status"],"CANCELLED");
    assert_eq!(saved["workflow"]["shipments"][0]["transferred"],false);
    assert_eq!(saved["workflow"]["shipments"][0]["step"],4);
    let perms=|s:&Value|rust("read_shipments",json!({"state":s})).unwrap()["shipments"][0]["editPermissions"].clone();
    assert_eq!(perms(&saved),json!({"client":false,"recipient":false,"order":false}));
    saved=unlock_saved(&mut conn,saved,1,"return-undo");
    assert_eq!(perms(&saved),json!({"client":false,"recipient":true,"order":true}));
    let change=rust("apply_workflow_action",json!({
        "state":saved,"action":"set_shipment_freight","shipmentId":"shipment:synthetic",
        "groupId":"group:synthetic","origin":"FACTORY","appliedCharge":4000,
        "eventId":"change","now":"2026-11-26T09:05:00+09:00","actor":"검증 담당자"
    })).unwrap();
    saved=write_snapshot(&mut conn,change["state"].clone(),saved["revision"].as_u64().unwrap(),true).unwrap();
    let result=rust("apply_workflow_action",call(&saved,"advance_group","freight-complete")).unwrap();
    saved=write_snapshot(&mut conn,result["state"].clone(),saved["revision"].as_u64().unwrap(),true).unwrap();
    let event=saved["workflow"]["events"].as_array().unwrap().last().unwrap();
    assert_eq!(event["action"],"주문 금액 변경 안내");
    assert_eq!(event["before"],36300);
    assert_eq!(event["after"],37400);
    assert_eq!(perms(&saved),json!({"client":false,"recipient":false,"order":false}));
    saved=unlock_saved(&mut conn,saved,0,"client-again");
    assert_eq!(perms(&saved),json!({"client":true,"recipient":true,"order":true}));
    drop(conn);
    let reopened=initialize_database(&isolated.root.join("state.sqlite")).unwrap();
    assert_eq!(get_snapshot(&reopened).unwrap(),saved);
    assert_eq!(perms(&saved),json!({"client":true,"recipient":true,"order":true}));
}


#[test]
fn queued_order_restore_requeue_exports_only_revised_order_and_settlement(){
    let (isolated,mut conn)=IsolatedDatabase::open();
    let initial=stage_three(&get_snapshot(&conn).unwrap(),"POSTPAID");
    let mut saved=write_snapshot(&mut conn,initial,0,true).unwrap();
    let call=|s:&Value,action:&str,id:&str|json!({
        "state":s,"action":action,"groupId":"group:synthetic","shipmentId":"shipment:synthetic",
        "eventId":id,"now":"2026-11-26T09:00:00+09:00","actor":"QA"
    });
    let output=|op:&str,args:Value|business_core::execute("output",op,args);
    let export=|s:&Value,ids:Value|output("prepare_factory_export",json!({"state":s,"ids":ids}));
    let persist=|conn:&mut Connection,s:&Value,next:Value| {
        rust("validate_workflow",json!({"state":next,"before":s})).unwrap();
        write_snapshot(conn,next,s["revision"].as_u64().unwrap(),true).unwrap()
    };
    for (action,id) in [("advance_group","original-approve"),("process_group","original-queue")]{
        let result=rust("apply_workflow_action",call(&saved,action,id)).unwrap();
        saved=persist(&mut conn,&saved,result["state"].clone());
    }
    let original=saved["workflow"]["queue"][0].clone();
    let old_id=original["id"].clone();
    assert_eq!(original["snapshot"]["total"],36300);
    let old_preview=export(&saved,json!([old_id])).expect("original eligible export");
    assert_eq!(old_preview["rows"].as_array().unwrap().len(),1);
    let returned=rust("apply_workflow_action",call(&saved,"restore_queued_order","return-order")).unwrap();
    saved=persist(&mut conn,&saved,returned["state"].clone());
    assert!(export(&saved,json!([old_id])).is_err(),"returned queue must not export");
    saved=unlock_saved(&mut conn,saved,1,"edit-returned");
    let mut change=call(&saved,"set_shipment_freight","revised-freight");
    change["origin"]=json!("FACTORY");
    change["appliedCharge"]=json!(4000);
    let revised=rust("apply_workflow_action",change).unwrap();
    saved=persist(&mut conn,&saved,revised["state"].clone());
    let freight=rust("apply_workflow_action",call(&saved,"advance_group","revised-freight-complete")).unwrap();
    saved=persist(&mut conn,&saved,freight["state"].clone());
    let notice=output("render_payment_notice",json!({"state":saved,"groupId":"group:synthetic"})).unwrap();
    assert!(notice["payment"].as_str().unwrap().contains("37,400"),"{notice}");
    assert!(!notice["payment"].as_str().unwrap().contains("36,300"),"{notice}");
    let mut request=call(&saved,"advance_group","revised-notice");
    request["noticeId"]=json!("revised-notice-id");
    request["paymentMessage"]=notice["payment"].clone();
    let result=rust("apply_workflow_action",request).unwrap();
    saved=persist(&mut conn,&saved,result["state"].clone());
    let approved=rust("apply_workflow_action",call(&saved,"advance_group","revised-approve")).unwrap();
    saved=persist(&mut conn,&saved,approved["state"].clone());
    let requeued=rust("apply_workflow_action",call(&saved,"process_group","revised-queue")).unwrap();
    saved=persist(&mut conn,&saved,requeued["state"].clone());
    assert_eq!(saved["workflow"]["queue"].as_array().unwrap().len(),2);
    assert_eq!(saved["workflow"]["queue"][0]["status"],"CANCELLED");
    assert_eq!(saved["workflow"]["queue"][0]["snapshot"],original["snapshot"]);
    let new=&saved["workflow"]["queue"][1];
    let new_id=new["id"].clone();
    assert_ne!(old_id,new_id);
    assert_eq!(new["status"],"QUEUED");
    assert_eq!(new["snapshot"]["shipping"],4000);
    assert_eq!(new["snapshot"]["total"],37400);
    // After retransfer, both rows reference a transferred shipment. Reject
    // the stale ID anyway, even when the old preview is no longer on screen.
    assert!(export(&saved,json!([old_id])).is_err());
    assert!(export(&saved,json!([old_id,new_id])).is_err());
    let preview=export(&saved,json!([new_id])).unwrap();
    assert_eq!(preview["rows"].as_array().unwrap().len(),1);
    assert_eq!(preview["rows"][0]["queueId"],new_id);
    assert_eq!(preview["rows"][0]["values"],old_preview["rows"][0]["values"]);
    let history=rust("list_order_history",json!({"state":saved,"query":"","date":"2026-11-13"})).unwrap();
    assert_eq!(history.as_array().unwrap().len(),1);
    let settlement=output("prepare_settlement",json!({"state":saved,"date":"2026-11-13","historyRows":history})).unwrap();
    assert_eq!(settlement["billedKnown"],37400);
    assert_eq!(settlement["orderRows"].as_array().unwrap().len(),1);
    drop(conn);
    let reopened=initialize_database(&isolated.root.join("state.sqlite")).unwrap();
    let actual=get_snapshot(&reopened).unwrap();
    assert_eq!(actual,saved);
    assert!(export(&actual,json!([old_id])).is_err());
    assert_eq!(export(&actual,json!([new_id])).unwrap(),preview);
    let history=rust("list_order_history",json!({"state":actual,"query":"","date":"2026-11-13"})).unwrap();
    assert_eq!(output("prepare_settlement",json!({"state":actual,"date":"2026-11-13","historyRows":history})).unwrap(),settlement);
}

/// A second order for the same customer and account; keep recipient,
/// shipment and audit identities independent.
fn add_second_synthetic_order(initial:&mut Value){
    let mut other=initial["orders"][0].clone();
    other["id"]=json!("order:other");
    other["recipients"][0]["id"]=json!("recipient:other");
    other["recipients"][0]["items"][0]["id"]=json!("item:other");
    other["confirmationSnapshot"]["data"]["id"]=other["id"].clone();
    other["confirmationSnapshot"]["recipients"]=other["recipients"].clone();
    other["confirmationSnapshot"]["data"]["recipients"]=other["recipients"].clone();
    initial["orders"].as_array_mut().unwrap().push(other);
    let mut source=initial["workflow"]["sources"][0].clone();
    source["id"]=json!("source:other");source["orderId"]=json!("order:other");source["number"]=json!(2);
    initial["workflow"]["sources"].as_array_mut().unwrap().push(source);
    let mut group=initial["workflow"]["groups"][0].clone();
    group["id"]=json!("group:other");group["sourceId"]=json!("source:other");
    initial["workflow"]["groups"].as_array_mut().unwrap().push(group);
    let mut ship=initial["workflow"]["shipments"][0].clone();
    ship["id"]=json!("shipment:other");ship["orderId"]=json!("order:other");
    ship["recipientId"]=json!("recipient:other");ship["groupId"]=json!("group:other");ship["sourceId"]=json!("source:other");
    initial["workflow"]["shipments"].as_array_mut().unwrap().push(ship);
    let mut event=initial["workflow"]["events"][0].clone();
    event["id"]=json!("event:other");event["groupId"]=json!("group:other");event["shipmentIds"]=json!(["shipment:other"]);
    initial["workflow"]["events"].as_array_mut().unwrap().push(event);
}

#[test]
fn native_allocated_payment_history_uses_paid_day_not_receipt_or_recorded_day(){
    let (isolated,mut conn)=IsolatedDatabase::open();
    let mut initial=stage_three(&get_snapshot(&conn).unwrap(),"POSTPAID");
    add_second_synthetic_order(&mut initial);
    let before=write_snapshot(&mut conn,initial,0,true).unwrap();
    let ids=|state:&Value,basis:&str,from:&str,to:&str|{
        let result=rust("list_order_history_view",json!({
            "state":state,"query":"","dateFrom":from,"dateTo":to,
            "dateBasis":basis,"trackingOrder":[]
        })).unwrap();
        let mut ids=result.as_array().unwrap().iter()
            .map(|r|r["order"]["id"].as_str().unwrap().to_owned()).collect::<Vec<_>>();
        ids.sort();
        ids
    };
    assert_eq!(ids(&before,"RECEPTION","2026-11-13","2026-11-13"),["order:other","order:synthetic"]);
    assert!(ids(&before,"PAYMENT","","").is_empty());
    // Bank received at 01:30 KST on Nov 14, entered on Nov 15.
    // Only one of two orders with the same client/account receives money.
    let paid=rust("apply_workflow_action",json!({
        "state":before,"action":"record_payment","groupId":"group:synthetic",
        "paidAmount":20000,"paidAt":"2026-11-13T16:30:00Z",
        "now":"2026-11-15T09:00:00+09:00","actor":"검증 담당자",
        "paymentId":"history-payment","eventId":"history-payment-event",
        "allocations":[{"shipmentId":"shipment:synthetic","amount":20000},{"shipmentId":"shipment:other","amount":0}],
        "allocationIds":["history-applied","history-zero"]
    })).expect("actual recorded bank payment with one positive allocation");
    let next=paid["state"].clone();
    assert_eq!(next["workflow"]["payments"][0]["allocations"].as_array().unwrap().len(),1);
    rust("validate_workflow",json!({"state":next,"before":before})).unwrap();
    let saved=write_snapshot(&mut conn,next,before["revision"].as_u64().unwrap(),true).unwrap();
    drop(conn);
    let reopened=initialize_database(&isolated.root.join("state.sqlite")).unwrap();
    let state=get_snapshot(&reopened).unwrap();
    assert_eq!(state,saved);
    assert_eq!(ids(&state,"RECEPTION","2026-11-13","2026-11-13"),["order:other","order:synthetic"]);
    assert!(ids(&state,"RECEPTION","2026-11-14","2026-11-14").is_empty());
    assert!(ids(&state,"PAYMENT","2026-11-13","2026-11-13").is_empty());
    assert_eq!(ids(&state,"PAYMENT","2026-11-14","2026-11-14"),["order:synthetic"]);
    assert!(ids(&state,"PAYMENT","2026-11-15","2026-11-15").is_empty());
    assert_eq!(ids(&state,"PAYMENT","2026-11-13","2026-11-15"),["order:synthetic"]);
    assert_eq!(get_snapshot(&reopened).unwrap(),saved,"date filters must be read-only");
    drop(reopened);
}

#[test]
fn native_split_bank_payments_update_only_allocated_order_balances_and_settlement(){
    let (isolated,mut conn)=IsolatedDatabase::open();
    let mut initial=stage_three(&get_snapshot(&conn).unwrap(),"POSTPAID");
    add_second_synthetic_order(&mut initial);
    let mut saved=write_snapshot(&mut conn,initial,0,true).unwrap();
    let report=|state:&Value,date:&str|{
        let rows=rust("list_order_history",json!({"state":state,"query":"","date":date})).unwrap();
        business_core::execute("output","prepare_settlement",json!({
            "state":state,"date":date,"historyRows":rows
        })).unwrap()
    };
    let balance=|r:&Value,id:&str|{
        let row=r["orderRows"].as_array().unwrap().iter()
            .find(|o|o["orderId"]==id).unwrap();
        (row["paidAllocated"].as_i64().unwrap(),row["outstanding"].as_i64().unwrap())
    };
    let day="2026-11-13";
    let later="2026-11-14";
    let initial_report=report(&saved,day);
    assert_eq!(initial_report["billedKnown"],72600);
    assert_eq!(initial_report["outstandingKnown"],72600);
    assert_eq!(initial_report["paidCash"],0);
    let request=|s:&Value,id:&str,at:&str,received:i64,a:i64,b:i64|json!({
        "state":s,"action":"record_payment","groupId":"group:synthetic",
        "paidAmount":received,"paidAt":at,"now":at,"actor":"QA",
        "paymentId":id,"eventId":format!("event:{id}"),
        "allocations":[{"shipmentId":"shipment:synthetic","amount":a},
                       {"shipmentId":"shipment:other","amount":b}],
        "allocationIds":[format!("{id}:a"),format!("{id}:b")]
    });
    let at="2026-11-13T15:00:00+09:00";
    let next_at="2026-11-14T09:00:00+09:00";
    assert!(rust("apply_workflow_action",request(&saved,"invalid",at,30000,20000,15000)).is_err());
    assert_eq!(get_snapshot(&conn).unwrap(),saved);
    let first=rust("apply_workflow_action",request(&saved,"split-first",at,50000,20000,15000)).unwrap();
    rust("validate_workflow",json!({"state":first["state"],"before":saved})).unwrap();
    saved=write_snapshot(&mut conn,first["state"].clone(),saved["revision"].as_u64().unwrap(),true).unwrap();
    let r=report(&saved,day);
    assert_eq!(balance(&r,"order:synthetic"),(20000,16300));
    assert_eq!(balance(&r,"order:other"),(15000,21300));
    assert_eq!(r["paidCash"],50000);
    assert_eq!(r["allocatedCash"],35000);
    assert_eq!(r["unallocatedCash"],15000);
    assert_eq!(r["outstandingKnown"],37600);
    assert!(rust("apply_workflow_action",request(&saved,"split-first",at,50000,20000,15000)).is_err());
    let second=rust("apply_workflow_action",request(&saved,"split-second",next_at,21300,16300,5000)).unwrap();
    rust("validate_workflow",json!({"state":second["state"],"before":saved})).unwrap();
    saved=write_snapshot(&mut conn,second["state"].clone(),saved["revision"].as_u64().unwrap(),true).unwrap();
    let check=|state:&Value|{
        let r=report(state,day);
        assert_eq!(balance(&r,"order:synthetic"),(36300,0));
        assert_eq!(balance(&r,"order:other"),(20000,16300));
        assert_eq!(r["billedKnown"],72600);
        assert_eq!(r["outstandingKnown"],16300);
        assert_eq!(r["paidCash"],50000);
        assert_eq!(r["allocatedCash"],35000);
        assert_eq!(r["unallocatedCash"],15000);
        assert_eq!(r["paymentRows"].as_array().unwrap().len(),1);
        let r=report(state,later);
        assert_eq!(r["orderRows"].as_array().unwrap().len(),0);
        assert_eq!(r["billedKnown"],0);
        assert_eq!(r["paidCash"],21300);
        assert_eq!(r["allocatedCash"],21300);
        assert_eq!(r["unallocatedCash"],0);
        assert_eq!(r["paymentRows"].as_array().unwrap().len(),1);
    };
    check(&saved);
    drop(conn);
    let reopened=initialize_database(&isolated.root.join("state.sqlite")).unwrap();
    let state=get_snapshot(&reopened).unwrap();
    assert_eq!(state,saved);
    check(&state);
    assert_eq!(get_snapshot(&reopened).unwrap(),saved);
}

#[test]
fn queued_order_deletion_removes_only_linked_payment_and_sales(){
    let (isolated,mut conn)=IsolatedDatabase::open();
    let mut initial=stage_three(&get_snapshot(&conn).unwrap(),"POSTPAID");
    add_second_synthetic_order(&mut initial);
    initial["workflow"]["payments"]=json!([{
        "id":"shared-payment","dealerId":"synthetic-workflow-client","amount":50000,
        "paidAt":"2026-11-13T12:00:00+09:00","account":initial["settings"]["accounts"][0],
        "allocations":[{"shipmentId":"shipment:synthetic","amount":20000},{"shipmentId":"shipment:other","amount":30000}]
    }]);
    let mut saved=write_snapshot(&mut conn,initial,0,true).unwrap();
    let call=|s:&Value,action:&str,id:&str|json!({
        "state":s,"action":action,"groupId":"group:synthetic","shipmentId":"shipment:synthetic",
        "eventId":id,"now":"2026-11-26T09:00:00+09:00","actor":"검증 담당자"
    });
    for (action,id) in [("advance_group","approve"),("process_group","queue")]{
        let result=rust("apply_workflow_action",call(&saved,action,id)).unwrap();
        saved=write_snapshot(&mut conn,result["state"].clone(),saved["revision"].as_u64().unwrap(),true).unwrap();
    }
    let mut sent=saved.clone();
    sent["workflow"]["queue"][0]["status"]=json!("EXPORTED");
    assert!(rust("apply_workflow_action",call(&sent,"delete_queued_order","reject")).is_err());
    assert!(rust("apply_workflow_action",call(&sent,"restore_queued_order","reject")).is_err());
    for status in ["QUEUED","EXPORTED","STORE_SENT"]{
        let mut completed=saved.clone();
        completed["workflow"]["queue"][0]["status"]=json!(status);
        if status!="QUEUED"{
            completed["workflow"]["shipments"][0]["tracking"]=json!({"FACTORY":"001234567890"});
            completed["workflow"]["shipments"][0]["delivery"]=json!({"at":"2026-11-26T09:00:00+09:00"});
            completed["workflow"]["deliveries"]=json!([{"id":"delivery:test","shipmentId":"shipment:synthetic","origin":"FACTORY"}]);
        }
        let mut request=call(&completed,"delete_history_order","history-delete");
        request["value"]=json!({"orderId":completed["orders"][0]["id"]});
        let deleted=rust("apply_workflow_action",request).unwrap()["state"].clone();
        rust("validate_workflow",json!({"state":&deleted,"before":&completed})).unwrap();
        assert_eq!(deleted["workflow"]["queue"][0]["status"],"CANCELLED");
        assert_eq!(deleted["workflow"]["shipments"][0]["tracking"],json!({}));
        assert!(deleted["workflow"]["shipments"][0]["delivery"].is_null());
        assert_eq!(deleted["workflow"]["payments"][0]["amount"],30000);
        assert_eq!(deleted["workflow"]["shipments"][1],completed["workflow"]["shipments"][1]);
        assert!(deleted["orders"][0]["deletedAt"].is_string());
        let mut forged=deleted.clone();
        forged["workflow"]["payments"][0]["amount"]=json!(1);
        assert!(rust("validate_workflow",json!({"state":forged,"before":completed})).is_err());
    }
    let result=rust("apply_workflow_action",call(&saved,"delete_queued_order","delete")).unwrap();
    let next=result["state"].clone();
    assert_eq!(next["workflow"]["payments"][0]["amount"],30000);
    assert_eq!(next["workflow"]["payments"][0]["allocations"],json!([{"shipmentId":"shipment:other","amount":30000}]));
    assert_eq!(next["orders"][1],saved["orders"][1]);
    assert_eq!(next["workflow"]["shipments"][1],saved["workflow"]["shipments"][1]);
    assert_eq!(next["workflow"]["queue"][0]["status"],"CANCELLED");
    assert!(next["orders"][0]["deletedAt"].is_string());
    let mut forged=next.clone();
    forged["workflow"]["payments"][0]["amount"]=json!(1);
    assert!(rust("validate_workflow",json!({"state":forged,"before":saved})).is_err());
    let committed=write_snapshot(&mut conn,next,saved["revision"].as_u64().unwrap(),true).expect("exact queued deletion");
    let history=rust("list_order_history",json!({"state":committed,"query":"","date":"2026-11-13"})).unwrap();
    assert_eq!(history.as_array().unwrap().len(),1);
    assert_eq!(history[0]["order"]["id"],"order:other");
    let settlement=business_core::execute("output","prepare_settlement",json!({
        "state":committed,"date":"2026-11-13","historyRows":history
    })).unwrap();
    assert_eq!(settlement["paidCash"],30000);
    assert_eq!(settlement["allocatedCash"],30000);
    assert_eq!(settlement["billedKnown"],36300);
    assert_eq!(settlement["paymentRows"].as_array().unwrap().len(),1);
    assert_eq!(settlement["orderRows"].as_array().unwrap().len(),1);
    let counts=bando_data_access::recommendation_evidence::SaleOrderCounts::at(&committed,
        "synthetic-workflow-client",chrono::NaiveDate::from_ymd_opt(2026,11,13).unwrap());
    let pid=committed["orders"][1]["recipients"][0]["items"][0]["productId"].as_str().unwrap();
    assert_eq!(counts.rank(pid),(100,100));
    drop(conn);
    let reopened=initialize_database(&isolated.root.join("state.sqlite")).unwrap();
    assert_eq!(get_snapshot(&reopened).unwrap(),committed);
}

// Real first confirmation and persisted handover use the same lifecycle
// as parcel receipts; preserve the original handover/restore/CAS assertions.
#[test]
fn nonparcel_handover_snapshot_and_completion_survive_sqlite_reopen(){
    receipt_lifecycle_sqlite(Some("B2B"),"PICKUP",false,false);
    receipt_lifecycle_sqlite(Some("B2B"),"DIRECT_HANDOVER",false,false);
}
