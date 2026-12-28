//! Shared Rust business core. Business operations compute JSON results;
//! persistence, revision checks, and transactional application remain native
//! Tauri command responsibilities, never implied by a successful calculation.
pub mod recognition;
pub mod rules;
pub mod output;
pub mod catalog_clients;

use serde_json::Value;

/// Single, pure dispatcher used by the native Tauri bridge and integration tests.
/// Recognition: analysis/product selection; rules: pricing, freight and workflow
/// state computations; output: Excel preparation, messages and settlement.
pub fn execute(domain: &str, operation: &str, payload: Value) -> Result<Value, String> {
    match domain {
        "recognition" => recognition::execute(operation, payload),
        "rules" => rules::execute(operation, payload),
        "output" => output::execute(operation, payload),
        "catalog_clients" => catalog_clients::execute(operation, payload),
        _ => Err(format!("지원하지 않는 Rust 업무 영역입니다: {domain}")),
    }
}

#[cfg(test)]
mod integrated_contracts {
    use super::execute;
    use serde_json::json;

    #[test]
    fn recognition_dispatches_a_real_catalog_lookup() {
        let response=execute("recognition","match_products",json!({
            "text":"BD TEST-2",
            "state":{"products":[{
                "id":"p1","name":"BD TEST-2 / 마이크 스탠드",
                "category":"마이크","active":true,
                "variants":[{"id":"v1","color":"Black","wholesale":12000}]
            }],"aliases":[]}
        })).expect("recognition must execute");
        assert_eq!(response["productId"],"p1");
    }

    #[test]
    fn rules_dispatches_actual_price_resolution() {
        let response=execute("rules","resolve_unit_price",json!({
            "product":{"variants":[{"id":"v1","wholesale":12000}]},
            "variantId":"v1",
            "client":{"id":"buyer","tier":"wholesale","overrides":{}}
        })).expect("rules must execute");
        assert_eq!(response["unitPrice"],12000);
    }

    /// One representative parcel and one pickup route through the actual
    /// three-domain dispatcher. Active v2 is a synthetic input only:
    /// this does not change the settings activation gate or write a DB.
    #[test]
    fn current_channel_reception_to_payment_and_fulfillment(){
        use serde_json::Value;
        let run=|domain:&str,operation:&str,payload:Value|
            execute(domain,operation,payload).unwrap_or_else(|e|panic!("{domain}/{operation}: {e}"));
        let rules=|operation:&str,payload:Value|run("rules",operation,payload);
        let at="2026-12-14T10:00:00+09:00";
        for (transaction,method) in [("B2C","PARCEL"),("B2B","PICKUP")]{
            let consumer=transaction=="B2C";
            let client=json!({"id":"buyer","name":"가상 거래처","tier":"wholesale",
                "active":true,"payment":"PREPAID","defaultApplyVat":false,"shippingFeeExcluded":false,
                "address":"서울특별시 강남구 테헤란로 123","phone":"02-1234-5678",
                "preferredAccountId":"a","overrides":{}});
            let mut state=json!({
                "settings":{"accounts":[{"id":"a","bank":"가상 은행","number":"123","holder":"가상 사업자"}],
                    "businessProfiles":[{"id":"b","name":"가상 사업자","active":true,"accountId":"a"}],
                    "salesChannels":[{"id":"c","name":"가상 판매","platform":"오프라인","active":true,
                        "businessId":"b","accountId":"a","senderId":if consumer{"s"}else{""},
                        "defaultDispatchLocationId":"STORE",
                        "policy":{"version":2,"transactionType":transaction,"fulfillmentMethod":method,
                            "pricing":if consumer{json!({"kind":"REGISTERED_TIER","tierId":"retail"})}else{json!("CLIENT_TIER")},
                            "sender":if consumer{json!("REGISTERED_SENDER")}else{Value::Null},
                            "freight":if consumer{json!({"kind":"REGISTERED_TARIFF","tariffId":"tariff"})}else{Value::Null},
                            "vat":{"enabled":false,"rateBps":1000}}}],
                    "senderProfiles":[{"id":"s","active":true,"name":"가상 송하인","address":"가상로 1","phone":"02-1234-5678"}],
                    "dispatchLocations":[{"id":"STORE","name":"매장","active":true,"mode":"DIRECT",
                        "fulfillmentMethods":["PARCEL","PICKUP"]}]},
                "clients":[client],"orders":[],"aliases":[],"queue":[],"exports":[],
                "products":[{"id":"p1","name":"BD TEST-2 / 마이크 스탠드","category":"마이크","active":true,
                    "origin":"STORE","salesChannelIds":["other"],"variants":[{"id":"v1","color":"Black",
                        "retail":1000,"wholesale":800}]}],
                "shipping":{"epoch":1,"groups":[],"combinations":[],"productRules":{},
                    "amountTariffs":[{"id":"tariff","active":true,"current":{"version":"tariff-v1","baseFee":300,
                        "freeThreshold":10000}}]},
                "workflow":{"sources":[],"groups":[],"shipments":[],"payments":[],"confirmations":[],
                    "queue":[],"deliveries":[],"changeRequests":[],"events":[]}
            });
            let buyer=if consumer{super::rules::direct_shipment_party(&state)}else{client.clone()};
            let before=state.clone();
            let recognized=run("recognition","match_products",json!({"state":state,"text":"BD TEST-2"}));
            assert_eq!(recognized["productId"],"p1");
            let created=rules("apply_reception_action",json!({"action":"new_reception","id":"order",
                "now":at,"clientId":buyer["id"],"orderType":if consumer{"RETAIL"}else{"DEALER"},
                "directShipment":consumer}));
            let mut draft=created["order"].clone();
            draft["salesChannelId"]=json!("c");
            draft["businessId"]=json!("b");
            draft["clientSnapshot"]=buyer.clone();
            draft["recipients"]=json!([{"id":"r","name":"가상 수취인",
                "address":if consumer{"서울특별시 강남구 테헤란로 123, 4층"}else{""},
                "addressStatus":if consumer{"COMPLETE"}else{"INCOMPLETE"},"phone":"010-1234-5678",
                "mobile":"","dispatchOrigin":"STORE","freightCode":"010",
                "items":[{"id":"i","productId":recognized["productId"],"variantId":"v1","name":"BD TEST-2",
                    "color":"Black","quantity":1,"quantityConfirmed":true,"origin":"STORE"}]}]);
            let quote=rules("calculate_reception_quote",json!({"state":state,"order":draft,"client":buyer}));
            let expected=if consumer{1300}else{800};
            assert_eq!(quote["totals"]["total"],expected,"{transaction}/{method}");
            let event_ids=(0..256).map(|i|format!("reconcile:{i}")).collect::<Vec<_>>();
            state=rules("reconcile_workflow",json!({"state":state,"draft":quote["order"],"now":at,
                "eventIds":event_ids}))["state"].clone();
            let gid=state["workflow"]["groups"][0]["id"].clone();
            let sid=state["workflow"]["shipments"][0]["id"].clone();
            assert_eq!(state["workflow"]["shipments"][0]["step"],0);
            let action=|s:&Value,name:&str,event:&str,extra:Value|{
                let mut payload=json!({"state":s,"action":name,"groupId":gid,"shipmentId":sid,
                    "eventId":event,"now":at,"actor":"검증"});
                for (k,v) in extra.as_object().unwrap(){payload[k]=v.clone();}
                rules("apply_workflow_action",payload)["state"].clone()
            };
            state=action(&state,"advance_group","confirm",json!({}));
            assert_eq!(state["orders"][0]["confirmationSnapshot"]["salesChannelTerms"]["transactionType"],transaction);
            assert_eq!(state["orders"][0]["confirmationSnapshot"]["salesChannelTerms"]["fulfillmentMethod"],method);
            rules("validate_reception_boundary",json!({"before":before,"state":state}));
            rules("validate_workflow",json!({"before":before,"state":state}));
            let frozen=state["orders"][0]["confirmationSnapshot"].clone();
            state=action(&state,"advance_group","freight",json!({}));
            if consumer {
                // Exercise the same settings reducer used by the native
                // greeting editor before consuming its result in real output.
                let mut configured=state.clone();
                configured["settings"]["dispatchLocations"].as_array_mut().unwrap().push(
                    json!({"id":"FACTORY","name":"공장","active":true,"mode":"REQUEST",
                        "fulfillmentMethods":["PARCEL"]}));
                let patch=|s:&Value,channels:Value,templates:Value|{
                    bando_data_access::apply_settings_changes(s.clone(),true,
                        &json!({"salesChannels":channels,"automaticMessageTemplates":templates}),
                        &json!({"salesChannels":s["settings"]["salesChannels"],
                            "automaticMessageTemplates":s["settings"]["automaticMessageTemplates"]})).unwrap()
                };
                let mut channels=configured["settings"]["salesChannels"].clone();
                channels[0]["customerDisplayName"]=json!("별무리상사");
                let templates=json!({"paymentGreeting":"공통 인사말입니다."});
                configured=patch(&configured,channels.clone(),templates.clone());
                let preview=|s:&Value|run("output","render_automatic_message",json!({
                    "state":s,"groupId":gid,"includeLinks":false,"includeCopyStatus":true}));
                let full=|s:&Value|run("output","render_payment_notice",json!({"state":s,"groupId":gid}));
                let body=preview(&configured)["text"].clone();
                let verify=|s:&Value,greeting:&str|{
                    let p=preview(s);
                    assert_eq!(p["phase"],"payment");
                    assert_eq!(p["copyGreeting"],greeting);
                    assert_eq!(p["text"],body,"greeting must not change the payment body");
                    let copy=run("output","decorate_automatic_copy",json!({"text":p["text"],
                        "greeting":p["copyGreeting"],"includeGreeting":true}));
                    assert_eq!(copy["text"],format!("{greeting}\n\n{}",body.as_str().unwrap()));
                    assert_eq!(full(s)["payment"],copy["text"]);
                    assert_eq!(run("output","decorate_automatic_copy",json!({"text":p["text"],
                        "greeting":p["copyGreeting"],"includeGreeting":false}))["text"],body);
                    p
                };
                let display=verify(&configured,"안녕하세요 별무리상사입니다.");
                channels[0]["greeting"]=json!("판매경로 전용 인사입니다.");
                let updated=patch(&configured,channels.clone(),templates.clone());
                let custom=verify(&updated,"판매경로 전용 인사입니다.");
                assert_ne!(display["signature"],custom["signature"]);
                assert!(bando_data_access::apply_settings_changes(updated.clone(),true,
                    &json!({"salesChannels":configured["settings"]["salesChannels"]}),
                    &json!({"salesChannels":configured["settings"]["salesChannels"]})).is_err());
                channels[0].as_object_mut().unwrap().remove("greeting");
                channels[0].as_object_mut().unwrap().remove("customerDisplayName");
                let common=patch(&updated,channels,templates);
                verify(&common,"공통 인사말입니다.");
                assert_eq!(common["orders"],state["orders"]);
                assert_eq!(common["workflow"],state["workflow"]);
            }
            let notice=run("output","render_payment_notice",json!({"state":state,"groupId":gid}));
            state=action(&state,"advance_group","notice",json!({"noticeId":"notice-id","paymentMessage":notice["payment"]}));
            assert_eq!(state["workflow"]["shipments"][0]["step"],3);
            assert!(execute("rules","apply_workflow_action",json!({"state":state,"action":"advance_group",
                "groupId":gid,"eventId":"unpaid","now":at})).is_err());
            if consumer{
                // The history editor must unlock the current freight approval,
                // then propagate new quantity and price to the actual notice,
                // approval, dispatch data and settlement, without rewriting receipt evidence.
                let edit=|s:&Value,field:&str,value:Value,seed:&str|execute("rules","order_edit_rules",json!({
                    "state":s,"action":"edit_confirmed_recipient","groupId":gid,"shipmentId":sid,
                    "now":at,"eventSeed":seed,"change":{"recipientId":"r","itemId":"i","field":field,"value":value}
                }));
                assert!(edit(&state,"quantity",json!("2"),"locked-edit").is_err());
                let mut edited=action(&state,"undo_group","edit-undo-notice",json!({}));
                edited=action(&edited,"undo_group","edit-undo-freight",json!({}));
                assert_eq!(edited["workflow"]["shipments"][0]["step"],1);
                edited=edit(&edited,"quantity",json!("2"),"edit-quantity").unwrap()["state"].clone();
                let amounts=|s:&Value|rules("calculate_shipment_totals",json!({"state":s,"shipmentId":sid}));
                assert_eq!(amounts(&edited)["subtotal"],2000);
                assert_eq!(edited["orders"][0]["recipients"][0]["items"][0]["unitPrice"],1000);
                edited=edit(&edited,"unitPrice",json!(1500),"edit-price").unwrap()["state"].clone();
                assert_eq!(edited["orders"][0]["recipients"][0]["items"][0]["quantity"],2);
                assert_eq!(amounts(&edited)["subtotal"],3000);
                assert_eq!(edited["orders"][0]["confirmationSnapshot"],frozen);
                assert_eq!(edited["orders"][0]["receipt"],state["orders"][0]["receipt"]);
                assert_eq!(edited["workflow"]["groups"][0]["needsNotice"],true);
                // Re-run the existing confirmation workflow, rather than marking stages directly.
                let stage=edited["workflow"]["shipments"][0]["step"].as_u64().unwrap();
                assert!(stage<=1);
                for step in stage..2{
                    edited=action(&edited,"advance_group",&format!("edit-recheck-{step}"),json!({}));
                }
                assert_eq!(amounts(&edited)["shipping"],300);
                assert_eq!(amounts(&edited)["total"],3300);
                let new_notice=run("output","render_payment_notice",json!({"state":edited,"groupId":gid}));
                let body=new_notice["payment"].as_str().unwrap();
                assert!(body.contains("2개 : 3,000원"),"{new_notice}");
                assert!(body.contains("운임 : 300원"),"{new_notice}");
                assert!(body.contains("3,300원"),"{new_notice}");
                let preview=run("output","render_automatic_message",json!({"state":edited,"groupId":gid}));
                let copy=run("output","decorate_automatic_copy",json!({"text":preview["text"],
                    "greeting":preview["copyGreeting"],"includeGreeting":true}));
                assert_eq!(copy["text"],new_notice["payment"]);
                edited=action(&edited,"advance_group","edit-notice",json!({"noticeId":"edited-notice","paymentMessage":new_notice["payment"]}));
                edited=action(&edited,"confirm_group_payment","edited-approval",json!({"confirmationId":"edited-confirmation"}));
                assert_eq!(edited["workflow"]["confirmations"][0]["allocations"],json!([{"shipmentId":sid,"amount":3300}]));
                edited=action(&edited,"process_group","edit-transfer",json!({}));
                let revised_queue=&edited["workflow"]["queue"][0];
                assert_eq!(revised_queue["snapshot"]["total"],3300);
                let revised_export=run("output","prepare_store_export",json!({"state":edited,"ids":[revised_queue["id"]]}));
                assert!(revised_export["rows"][0]["values"][8].as_str().unwrap().contains("2개"),"{revised_export}");
                let history=rules("list_order_history",json!({"state":edited,"query":"","date":"2026-12-14"}));
                let settlement=run("output","prepare_settlement",json!({"state":edited,"historyRows":history,"date":"2026-12-14"}));
                assert_eq!(settlement["approvedPaymentKnown"],3300);
                assert_eq!(settlement["outstandingKnown"],0);
                assert_eq!(edited["orders"][0]["confirmationSnapshot"],frozen);
                rules("validate_workflow",json!({"before":state,"state":edited}));

                // The actual egui confirmation button records approval, not
                // a bank receipt. Check its separate path on the same stage-3
                // state without replacing the explicit bank-payment regression.
                let approved=action(&state,"confirm_group_payment","button-approval",json!({
                    "confirmationId":"button-confirmation"
                }));
                assert_eq!(approved["workflow"]["shipments"][0]["step"],4);
                assert_eq!(approved["workflow"]["payments"],json!([]));
                assert_eq!(approved["workflow"]["confirmations"][0]["allocations"],
                    json!([{"shipmentId":sid,"amount":expected}]));
                let transferred=action(&approved,"process_group","button-transfer",json!({}));
                assert_eq!(transferred["workflow"]["queue"].as_array().unwrap().len(),1);
                rules("validate_workflow",json!({"before":state,"state":transferred}));
                let history=rules("list_order_history",json!({"state":transferred,"query":"","date":"2026-12-14"}));
                let report=run("output","prepare_settlement",json!({"state":transferred,"date":"2026-12-14","historyRows":history}));
                assert_eq!(report["approvedPaymentKnown"],expected);
                assert_eq!(report["paidCash"],0);
                assert_eq!(report["outstandingKnown"],0);
                assert_eq!(transferred["orders"][0]["confirmationSnapshot"],frozen);
                let mut two=state.clone();
                let mut other=two["orders"][0].clone();
                other["id"]=json!("another-order");
                other["recipients"][0]["id"]=json!("another-recipient");
                two["orders"].as_array_mut().unwrap().push(other);
                let mut group=two["workflow"]["groups"][0].clone();
                group["id"]=json!("another-group");
                two["workflow"]["groups"].as_array_mut().unwrap().push(group);
                let mut ship=two["workflow"]["shipments"][0].clone();
                ship["id"]=json!("another-shipment");
                ship["orderId"]=json!("another-order");
                ship["recipientId"]=json!("another-recipient");
                ship["groupId"]=json!("another-group");
                two["workflow"]["shipments"].as_array_mut().unwrap().push(ship);
                let error=execute("rules","apply_workflow_action",json!({"state":two,"action":"record_payment",
                    "groupId":gid,"paidAt":at,"paidAmount":expected,"paymentId":"wrong",
                    "allocationIds":["wrong"],"allocations":[{"shipmentId":"another-shipment","amount":expected}],
                    "eventId":"wrong","now":at})).unwrap_err();
                assert!(error.contains("다른 거래처 / 계좌"),"{error}");
            }
            state=action(&state,"record_payment","paid",json!({"paidAt":at,"paidAmount":expected,
                "paymentId":"payment","allocationIds":["allocation"],"allocations":[{"shipmentId":sid,"amount":expected}]}));
            state=action(&state,"advance_group","approval",json!({}));
            assert_eq!(state["workflow"]["shipments"][0]["step"],4);
            state=action(&state,"process_group","transfer",json!({}));
            assert_eq!(state["workflow"]["shipments"][0]["transferred"],true);
            if consumer{
                let queue=&state["workflow"]["queue"];
                assert_eq!(queue.as_array().unwrap().len(),1);
                let export=run("output","prepare_store_export",json!({"state":state,"ids":[queue[0]["id"]]}));
                assert_eq!(export["rows"][0]["values"][11],"가상 송하인");
            }else{
                assert_eq!(state["workflow"]["queue"],json!([]));
                state=action(&state,"complete_delivery","handover",json!({"value":{"handoverConfirmed":true}}));
                assert_eq!(state["workflow"]["shipments"][0]["delivery"]["fulfillmentMethod"],"PICKUP");
            }
            rules("validate_workflow",json!({"before":before,"state":state}));
            assert_eq!(state["orders"][0]["confirmationSnapshot"],frozen);
            let history=rules("list_order_history",json!({"state":state,"query":"","date":"2026-12-14"}));
            let report=run("output","prepare_settlement",json!({"state":state,"date":"2026-12-14","historyRows":history}));
            assert_eq!(report["paidCash"],expected);
            assert_eq!(report["outstandingKnown"],0);
        }
    }

    /// Contact alternatives must survive admission, confirmation and the
    /// actual parcel export, without copying a number into the other column.
    #[test]
    fn registered_sender_and_recipient_contact_alternatives_reach_parcel_export(){
        use serde_json::Value;
        let at="2026-12-14T10:00:00+09:00";
        let rules=|operation:&str,payload:Value|execute("rules",operation,payload);
        let initial=json!({
            "settings":{"accounts":[{"id":"a","bank":"가상 은행","number":"123","holder":"가상 사업자"}],
                "businessProfiles":[{"id":"b","name":"가상 사업자","active":true,"accountId":"a"}],
                "salesChannels":[{"id":"c","name":"가상 판매","platform":"오프라인","active":true,
                    "businessId":"b","accountId":"a","senderId":"s","defaultDispatchLocationId":"STORE",
                    "policy":{"version":2,"transactionType":"B2C","fulfillmentMethod":"PARCEL",
                        "pricing":{"kind":"REGISTERED_TIER","tierId":"retail"},"sender":"REGISTERED_SENDER",
                        "freight":{"kind":"REGISTERED_TARIFF","tariffId":"tariff"},
                        "vat":{"enabled":false,"rateBps":1000}}}],
                "senderProfiles":[{"id":"s","active":true,"name":"가상 송하인","address":"가상로 1",
                    "phone":"02-1234-5678","mobile":""}],
                "dispatchLocations":[{"id":"STORE","name":"매장","active":true,"mode":"DIRECT","fulfillmentMethods":["PARCEL"]},
                    {"id":"FACTORY","name":"공장","active":true,"mode":"REQUEST","fulfillmentMethods":["PARCEL"]}]},
            "clients":[],"orders":[],"aliases":[],"queue":[],"exports":[],
            "products":[{"id":"p1","name":"가상 상품","category":"스탠드","active":true,"origin":"STORE",
                "variants":[{"id":"v1","color":"단일","retail":1000}]}],
            "shipping":{"epoch":1,"groups":[],"combinations":[],"productRules":{},
                "amountTariffs":[{"id":"tariff","active":true,"current":{"version":"tariff-v1","baseFee":300,"freeThreshold":10000}}]},
            "workflow":{"sources":[],"groups":[],"shipments":[],"payments":[],"confirmations":[],
                "queue":[],"deliveries":[],"changeRequests":[],"events":[]}
        });
        let patch_sender=|phone:&str,mobile:&str|{
            let mut profiles=initial["settings"]["senderProfiles"].clone();
            profiles[0]["phone"]=json!(phone);
            profiles[0]["mobile"]=json!(mobile);
            bando_data_access::apply_settings_changes(initial.clone(),true,
                &json!({"senderProfiles":profiles}),
                &json!({"senderProfiles":initial["settings"]["senderProfiles"]}))
        };
        let missing=patch_sender("","").unwrap_err();
        assert!(missing.contains("연락처"),"{missing}");
        for (sender_phone,sender_mobile,phone,mobile) in [
            ("02-1234-5678","","","010-1234-9876"),
            ("","010-1234-5678","02-9876-5432",""),
        ]{
            let before=patch_sender(sender_phone,sender_mobile).unwrap();
            let buyer=super::rules::direct_shipment_party(&before);
            let mut draft=rules("apply_reception_action",json!({"action":"new_reception","id":"order",
                "now":at,"clientId":buyer["id"],"orderType":"RETAIL","directShipment":true})).unwrap()["order"].clone();
            draft["salesChannelId"]=json!("c");
            draft["clientSnapshot"]=buyer.clone();
            draft["recipients"]=json!([{"id":"r","name":"가상 수취인",
                "address":"서울특별시 강남구 테헤란로 123","addressStatus":"COMPLETE",
                "phone":"","mobile":"","dispatchOrigin":"STORE","freightCode":"010",
                "items":[{"id":"i","productId":"p1","variantId":"v1","name":"가상 상품","color":"단일",
                    "quantity":1,"quantityConfirmed":true,"origin":"STORE"}]}]);
            let project=|d:&Value|rules("delivery_requirements",json!({"rows":d["recipients"]})).unwrap();
            assert_eq!(project(&draft)["results"][0]["contact"],false);
            let reconcile=|d:&Value|{
                let quote=rules("calculate_reception_quote",json!({"state":before,"order":d,"client":buyer})).unwrap();
                assert_eq!(quote["totals"]["total"],1300);
                let ids=(0..256).map(|i|format!("reconcile:{i}")).collect::<Vec<_>>();
                rules("reconcile_workflow",json!({"state":before,"draft":quote["order"],"now":at,"eventIds":ids})).unwrap()["state"].clone()
            };
            let action=|state:&Value,name:&str,event:&str,extra:Value|{
                let mut payload=json!({"state":state,"action":name,"groupId":state["workflow"]["groups"][0]["id"],
                    "shipmentId":state["workflow"]["shipments"][0]["id"],"eventId":event,"now":at,"actor":"검증"});
                for (k,v) in extra.as_object().unwrap(){payload[k]=v.clone();}
                rules("apply_workflow_action",payload).map(|r|r["state"].clone())
            };
            let invalid=reconcile(&draft);
            let error=action(&invalid,"advance_group","invalid",json!({})).unwrap_err();
            assert!(error.contains("연락처"),"{error}");
            draft["recipients"][0]["phone"]=json!(phone);
            draft["recipients"][0]["mobile"]=json!(mobile);
            assert_eq!(project(&draft)["results"][0]["contact"],true);
            let mut state=action(&reconcile(&draft),"advance_group","confirm",json!({})).unwrap();
            rules("validate_reception_boundary",json!({"before":before,"state":state})).unwrap();
            let frozen=state["orders"][0]["confirmationSnapshot"].clone();
            state=action(&state,"advance_group","freight",json!({})).unwrap();
            let notice=execute("output","render_payment_notice",json!({"state":state,"groupId":state["workflow"]["groups"][0]["id"]})).unwrap();
            state=action(&state,"advance_group","notice",json!({"noticeId":"notice","paymentMessage":notice["payment"]})).unwrap();
            state=action(&state,"confirm_group_payment","approval",json!({"confirmationId":"approval"})).unwrap();
            state=action(&state,"process_group","transfer",json!({})).unwrap();
            let id=state["workflow"]["queue"][0]["id"].clone();
            let export=execute("output","prepare_store_export",json!({"state":state,"ids":[id]})).unwrap();
            let values=&export["rows"][0]["values"];
            assert_eq!(values[3],phone);
            assert_eq!(values[4],mobile);
            assert_eq!(values[11],"가상 송하인");
            assert_eq!(values[14],sender_phone);
            assert_eq!(values[15],sender_mobile);
            assert_eq!(state["orders"][0]["confirmationSnapshot"],frozen);
            rules("validate_workflow",json!({"before":before,"state":state})).unwrap();
        }
    }

    // Equal recipient names must not cross-wire distinct original addresses,
    // products, quantities, charges or the final dispatch rows.
    #[test]
    fn same_name_recipients_keep_distinct_po_goods_and_factory_rows(){
        use serde_json::Value;
        let at="2026-12-14T10:00:00+09:00";
        let run=|domain:&str,op:&str,payload:Value|execute(domain,op,payload)
            .unwrap_or_else(|e|panic!("{domain}/{op}: {e}"));
        let rules=|op:&str,payload:Value|run("rules",op,payload);
        let client=json!({"id":"buyer","name":"가상 거래처","tier":"wholesale","active":true,
            "payment":"PREPAID","defaultApplyVat":false,"shippingFeeExcluded":false,"preferredAccountId":"a",
            "address":"서울특별시 종로구 세종대로 175","phone":"02-1234-5678","overrides":{}});
        let before=json!({
            "settings":{"accounts":[{"id":"a","bank":"가상 은행","number":"123","holder":"가상 거래처"}],
                "businessProfiles":[{"id":"b","name":"가상 사업자","active":true,"accountId":"a"}],
                "salesChannels":[{"id":"c","name":"가상 대리발송","platform":"발주서 접수","active":true,
                    "businessId":"b","accountId":"a","defaultDispatchLocationId":"FACTORY",
                    "policy":{"version":2,"transactionType":"B2B","fulfillmentMethod":"PARCEL",
                        "pricing":"CLIENT_TIER","sender":"RECOGNIZED_CLIENT","freight":"DELIVERY_GROUP",
                        "vat":{"enabled":false,"rateBps":1000}}}],
                "dispatchLocations":[{"id":"FACTORY","name":"공장","active":true,"mode":"REQUEST","fulfillmentMethods":["PARCEL"]},
                    {"id":"STORE","name":"매장","active":true,"mode":"DIRECT","fulfillmentMethods":["PARCEL"]}]},
            "clients":[client],"orders":[],"aliases":[],"queue":[],"exports":[],
            "products":[{"id":"p709","code":"709","name":"709 / 타공 상판","category":"보면대",
                "origin":"FACTORY","active":true,"variants":[{"id":"v709","color":"Black","wholesale":1000}]},
                {"id":"pgt","code":"GT-1","name":"GT-1 / 기타 스탠드","category":"기타",
                "origin":"FACTORY","active":true,"variants":[{"id":"vgt","color":"Black","wholesale":2000}]}],
            "shipping":{"epoch":1,"groups":[],"combinations":[],"productRules":{}},
            "workflow":{"sources":[],"groups":[],"shipments":[],"payments":[],"confirmations":[],
                "queue":[],"deliveries":[],"changeRequests":[],"events":[]}
        });
        let raw=concat!("수취인: 김가상\n주소: 서울특별시 마포구 월드컵로 20\n010-1234-5678\n709 블랙 2개\n\n",
            "수취인: 김가상\n주소: 부산광역시 해운대구 센텀로 10\n010-2345-6789\nGT-1 블랙 3개");
        let mut draft=rules("apply_reception_action",json!({"action":"new_reception","id":"egui-multi",
            "now":at,"clientId":"buyer","orderType":"AGENCY"}))["order"].clone();
        draft["businessId"]=json!("b");
        draft["salesChannelId"]=json!("c");
        draft["salesChannelSelection"]=json!("MANUAL");
        draft["clientSnapshot"]=client.clone();
        let evidence=run("recognition","analyze_order",json!({"raw":raw,"state":before,"client":client}));
        draft=rules("merge_reception_analysis",json!({"previous":draft,"evidence":evidence,
            "raw":raw,"clientId":"buyer","client":client,"state":before,"at":at}))["order"].clone();
        let specs=[
            ("010-1234-5678","서울특별시 마포구 월드컵로 20","p709","v709",2,1000,3000,"709 / 타공 상판"),
            ("010-2345-6789","부산광역시 해운대구 센텀로 10","pgt","vgt",3,2000,5000,"GT-1 / 기타 스탠드")
        ];
        let rows=draft["recipients"].as_array_mut().unwrap();
        assert_eq!(rows.len(),2);
        for (mobile,address,pid,vid,qty,_,charge,_) in specs{
            let row=rows.iter_mut().find(|r|r["mobile"]==mobile).unwrap();
            assert_eq!(row["name"],"김가상");
            assert_eq!(row["address"],address);
            assert_eq!(row["items"].as_array().unwrap().len(),1);
            assert_eq!(row["items"][0]["productId"],pid);
            assert_eq!(row["items"][0]["variantId"],vid);
            assert_eq!(row["items"][0]["quantity"],qty);
            assert_eq!(row["items"][0]["quantityConfirmed"],true);
            // Explicit employee freight inputs are independent of recognition.
            row["freightCode"]=json!("010");
            row["shippingCharges"]=json!({"FACTORY":charge});
        }
        assert_ne!(rows[0]["id"],rows[1]["id"]);
        assert_ne!(rows[0]["items"][0]["id"],rows[1]["items"][0]["id"]);
        let quote=rules("calculate_reception_quote",json!({"state":before,"order":draft,"client":client}));
        assert_eq!(quote["totals"]["subtotal"],8000);
        assert_eq!(quote["totals"]["shipping"],8000);
        assert_eq!(quote["totals"]["total"],16000);
        let ids=(0..256).map(|i|format!("reconcile:{i}")).collect::<Vec<_>>();
        let mut state=rules("reconcile_workflow",json!({"state":before,"draft":quote["order"],
            "now":at,"eventIds":ids}))["state"].clone();
        assert_eq!(state["workflow"]["shipments"].as_array().unwrap().len(),2);
        let gid=state["workflow"]["groups"][0]["id"].clone();
        let action=|s:&Value,name:&str,event:&str,extra:Value|{
            let mut payload=json!({"state":s,"action":name,"groupId":gid,"eventId":event,"now":at,"actor":"검증"});
            for (k,v) in extra.as_object().unwrap(){payload[k]=v.clone();}
            rules("apply_workflow_action",payload)["state"].clone()
        };
        state=action(&state,"advance_group","confirm",json!({}));
        rules("validate_reception_boundary",json!({"before":before,"state":state}));
        let frozen=state["orders"][0]["confirmationSnapshot"].clone();
        // The confirmed-order freight selector is per recipient. Switching
        // prepaid -> collect -> prepaid must preserve the base charge and
        // must reach billing, notices, approval, export and settlement.
        let first=state["orders"][0]["recipients"].as_array().unwrap().iter()
            .find(|r|r["mobile"]=="010-1234-5678").unwrap();
        let sid=state["workflow"]["shipments"].as_array().unwrap().iter()
            .find(|s|s["recipientId"]==first["id"]).unwrap()["id"].clone();
        let other=state["workflow"]["shipments"].as_array().unwrap().iter()
            .find(|s|s["id"]!=sid).unwrap().clone();
        let amount=|s:&Value|rules("calculate_shipment_totals",json!({"state":s,"shipmentId":sid}));
        let set_code=|s:&Value,code:&str,event:&str|action(s,"set_shipment_freight",event,
            json!({"shipmentId":sid,"origin":"FACTORY","freightCode":code}));
        assert_eq!(amount(&state)["shipping"],3000);
        let mut collect=set_code(&state,"020","collect");
        assert_eq!(amount(&collect)["shipping"],0);
        assert_eq!(amount(&collect)["total"],2000);
        assert_eq!(collect["workflow"]["shipments"].as_array().unwrap().iter()
            .find(|s|s["id"]==sid).unwrap()["charges"]["FACTORY"],3000);
        assert_eq!(collect["workflow"]["shipments"].as_array().unwrap().iter()
            .find(|s|s["id"]==other["id"]).unwrap(),&other);
        assert!(execute("rules","apply_workflow_action",json!({"state":collect,
            "action":"set_shipment_freight","shipmentId":sid,"groupId":gid,"origin":"FACTORY",
            "appliedCharge":4000,"eventId":"collect-edit","now":at})).unwrap_err().contains("착불"));
        let prepaid=set_code(&collect,"010","prepaid");
        assert_eq!(amount(&prepaid)["shipping"],3000);
        assert_eq!(amount(&prepaid)["total"],5000);
        collect=set_code(&prepaid,"020","collect-again");
        collect=action(&collect,"advance_group","collect-freight",json!({}));
        let message=run("output","render_payment_notice",json!({"state":collect,"groupId":gid}));
        let body=message["payment"].as_str().unwrap();
        assert!(body.contains("운임 : 착불")&&body.contains("운임 : 5,000원"),"{message}");
        assert!(body.contains("13,000원")&&!body.contains("16,000원"),"{message}");
        collect=action(&collect,"advance_group","collect-notice",json!({"noticeId":"collect-notice","paymentMessage":message["payment"]}));
        collect=action(&collect,"confirm_group_payment","collect-approval",json!({"confirmationId":"collect-approval"}));
        collect=action(&collect,"process_group","collect-transfer",json!({}));
        let q=collect["workflow"]["queue"].as_array().unwrap();
        let export=run("output","prepare_factory_export",json!({"state":collect,
            "ids":q.iter().map(|q|q["id"].clone()).collect::<Vec<_>>()}));
        assert_eq!(export["rows"].as_array().unwrap().len(),2);
        for (mobile,code,charge,total) in [("010-1234-5678","020",0,2000),("010-2345-6789","010",5000,11000)]{
            let row=export["rows"].as_array().unwrap().iter().find(|r|r["values"][4]==mobile).unwrap();
            assert_eq!(row["values"][7],code,"{row}");
            let entry=q.iter().find(|q|q["id"]==row["queueId"]).unwrap();
            assert_eq!(entry["snapshot"]["total"],total);
            assert_eq!(entry["snapshot"]["shipping"],charge);
        }
        let history=rules("list_order_history",json!({"state":collect,"query":"","date":"2026-12-14"}));
        let settlement=run("output","prepare_settlement",json!({"state":collect,"historyRows":history,"date":"2026-12-14"}));
        assert_eq!(settlement["shippingKnown"],5000);
        assert_eq!(settlement["approvedPaymentKnown"],13000);
        assert_eq!(settlement["outstandingKnown"],0);
        assert_eq!(collect["orders"][0]["confirmationSnapshot"],frozen);
        rules("validate_workflow",json!({"before":state,"state":collect}));

        state=action(&state,"advance_group","freight",json!({}));
        let notice=run("output","render_payment_notice",json!({"state":state,"groupId":gid}));
        assert!(notice["payment"].as_str().unwrap().contains("16,000원"));
        state=action(&state,"advance_group","notice",json!({"noticeId":"notice","paymentMessage":notice["payment"]}));
        state=action(&state,"confirm_group_payment","approval",json!({"confirmationId":"approval"}));
        state=action(&state,"process_group","transfer",json!({}));
        let queue=state["workflow"]["queue"].as_array().unwrap();
        assert_eq!(queue.len(),2);
        let ids=queue.iter().map(|q|q["id"].clone()).collect::<Vec<_>>();
        let export=run("output","prepare_factory_export",json!({"state":state,"ids":ids}));
        assert_eq!(export["rows"].as_array().unwrap().len(),2);
        for (mobile,address,pid,vid,qty,price,charge,name) in specs{
            let row=export["rows"].as_array().unwrap().iter().find(|r|r["values"][4]==mobile).unwrap();
            assert_eq!(row["values"][0],"김가상");
            assert_eq!(row["values"][2],address);
            assert_eq!(row["values"][8],format!("◆ {name} {qty}개"));
            assert_eq!(row["values"][11],"가상 거래처");
            let ship=state["workflow"]["shipments"].as_array().unwrap().iter()
                .find(|s|s["id"]==row["shipmentId"]).unwrap();
            let recipient=state["orders"][0]["recipients"].as_array().unwrap().iter()
                .find(|r|r["id"]==ship["recipientId"]).unwrap();
            assert_eq!(recipient["mobile"],mobile);
            assert_eq!(recipient["items"][0]["productId"],pid);
            assert_eq!(recipient["items"][0]["variantId"],vid);
            assert_eq!(recipient["items"][0]["unitPrice"],price);
            assert_eq!(ship["charges"]["FACTORY"],charge);
            let totals=rules("calculate_shipment_totals",json!({"state":state,"shipmentId":ship["id"]}));
            assert_eq!(totals["subtotal"],price*qty);
            assert_eq!(totals["shipping"],charge);
            assert_eq!(totals["total"],price*qty+charge);
            let entry=queue.iter().find(|q|q["id"]==row["queueId"]).unwrap();
            assert_eq!(entry["snapshot"]["total"],price*qty+charge);
        }
        assert_eq!(state["orders"][0]["confirmationSnapshot"],frozen);
        let history=rules("list_order_history",json!({"state":state,"query":"","date":"2026-12-14"}));
        let report=run("output","prepare_settlement",json!({"state":state,"date":"2026-12-14","historyRows":history}));
        assert_eq!(report["approvedPaymentKnown"],16000);
        assert_eq!(report["outstandingKnown"],0);
        rules("validate_workflow",json!({"before":before,"state":state}));
    }

    #[test]
    fn output_does_not_dispatch_other_domain_operations() {
        let error=execute("output","resolve_unit_price",json!({}))
            .expect_err("output must not own rules operations");
        assert!(error.contains("지원하지 않는 출력 업무"));
    }

    #[test]
    fn unknown_domain_is_rejected() {
        assert!(execute("other","analyze_order",json!({})).is_err());
    }
}
