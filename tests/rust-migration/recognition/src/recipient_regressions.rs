//! Native recognition regressions retained from the historical TS comparison suite.
use crate::recognition;
use serde_json::{json,Value};

fn seed() -> Value {
    serde_json::from_str(include_str!(
        "../../../../crates/bando-data-access/resources/state-seed.json"
    )).expect("committed products")
}
fn corrected_state() -> (Value,Vec<Value>) {
    let mut state=seed();
    let m:Value=serde_json::from_str(include_str!(
        "../catalog-color-corrections-15.json"
    )).expect("reviewed color corrections");
    let corrections=m["corrections"].as_array().unwrap().clone();
    assert_eq!(corrections.len(),15);
    for c in &corrections {
        let id=c["productId"].as_str().unwrap();
        let p=state["products"].as_array_mut().unwrap().iter_mut()
            .find(|p|p["id"]==id).expect("correct SKU");
        assert_eq!(p["active"],true);
        assert_eq!(p["name"],c["expectedName"]);
        assert_eq!(p["defaultColor"],c["expectedDefaultColor"]);
        assert_eq!(p["variants"].as_array().unwrap().len(),1);
        assert_eq!(p["variants"][0]["id"],c["variantId"]);
        assert_eq!(p["variants"][0]["color"],c["expectedVariantColor"]);
        assert_eq!(p["variants"][0]["url"],c["registeredSourceUrl"]);
        p["defaultColor"]=c["color"].clone();
        p["variants"][0]["color"]=c["color"].clone();
    }
    (state,corrections)
}
fn original_samples()->Vec<Value>{
    serde_json::from_str(include_str!("../operational-order-samples.json"))
        .expect("the same 20 committed order inputs")
}

fn recipient_client() -> Value {
    json!({"id":"ci-dealer","name":"가상거래처","tier":"wholesale",
        "overrides":{},"active":true,"payment":"PREPAID",
        "contact":"","identifiers":"","shippingFeeExcluded":false})
}
fn recipient_cases() -> Vec<Value> {
    let fixture=original_samples();
    assert_eq!(fixture.len(),20);
    let mut cases:Vec<Value>=fixture.iter().map(|x| json!({
        "id":format!("original-{:02}",x["id"].as_u64().unwrap()),
        "raw":x["raw"]
    })).collect();
    let (state,corrections)=corrected_state();
    assert_eq!(state["products"].as_array().unwrap().len(),360);
    for (i,c) in corrections.iter().enumerate() {
        let name=c["expectedName"].as_str().expect("product name");
        cases.push(json!({"id":format!("color-{:02}",i+1),
            "raw":format!("{name} 2개\n김가상\n서울특별시 용산구 한강대로 100")}));
    }
    // Nine independent, business-oriented real order documents. Use
    // original TS and Rust, never a simulated recipient parser.
    for (id,raw) in [
        ("recipient-two","BD Floor-BTS / 블랙 / 높이 27cm 2개\n김가상\n서울특별시 용산구 한강대로 100\n010-1234-5678\nBD Desk-BTS / 블랙 / 높이 27cm 1개\n박가상\n경기도 의정부시 시민로 20\n010-2345-6789"),
        ("recipient-name-contact","수취인: 김가상\n연락처: 010-1234-5678\n배송지: 서울특별시 마포구 월드컵로 20\n709 민판 2개"),
        ("recipient-note","김가상\n서울특별시 서대문구 연희로 100\n010-1234-5678\n배송 요청사항: 현관 앞 부탁드립니다\nBD 709 1개"),
        ("recipient-inline","BD 709 민판 한개 이가상 010-1234-5678\n서울특별시 마포구 월드컵로 20"),
        ("recipient-address-detail","박가상\n010-2345-6789\n서울특별시 성북구 길음로 11\n  101동 1102호\n709 1개"),
        ("recipient-shipping","김가상\n경기도 의정부시 시민로 100\n010-1234-5678\nBD 950 3개\n메시지: 부재 시 문 앞"),
        ("recipient-unnamed","서울특별시 용산구 한강대로 100\nBD 709 2개"),
        ("recipient-duplicate-name","김가상\n서울특별시 용산구 한강대로 100\nBD 709 1개\n김가상\n경기도 의정부시 시민로 20\nBD 950 1개"),
        ("recipient-common","BD 709 2개 공통\n김가상\n서울특별시 용산구 한강대로 100\n박가상\n경기도 의정부시 시민로 20"),
    ] {
        cases.push(json!({"id":id,"raw":raw}));
    }
    assert_eq!(cases.len(),44);
    cases
}

// The prior JS comparison also independently validated Rust evidence links.
#[test]
fn native_recipient_and_item_source_links_remain_valid(){
    let (mut state,_)=corrected_state();
    let client=recipient_client();
    state["clients"]=json!([client.clone()]);
    for case in recipient_cases(){
        let raw=case["raw"].as_str().expect("case raw");
        let rust=recognition::execute("analyze_order",json!({
            "raw":raw,"state":state,"client":client
        })).expect("real Rust recipient parser");
        for recipient in rust["recipients"].as_array().expect("recipients"){
            let rid=&recipient["id"];
            for source in recipient["sources"].as_array().into_iter().flatten(){
                assert_eq!(&source["targetId"],rid,"case {}",case["id"]);
                if let Some(owner)=source.get("recipientId"){
                    assert_eq!(owner,rid,"case {}",case["id"]);
                }
            }
            for item in recipient["items"].as_array().into_iter().flatten(){
                for source in item["sources"].as_array().into_iter().flatten(){
                    assert_eq!(source["targetId"],item["id"],"case {}",case["id"]);
                    if let Some(owner)=source.get("recipientId"){
                        assert_eq!(owner,rid,"case {}",case["id"]);
                    }
                }
            }
        }
    }
}

#[test]
fn protect_true_recipients_and_address_details_against_legacy_ts_false_positives() {
    let (state,_)=corrected_state();
    let client=recipient_client();
    let cases=recipient_cases();
    for id in ["original-19","original-20","recipient-name-contact",
        "recipient-inline","recipient-address-detail"] {
        let case=cases.iter().find(|c|c["id"]==id).expect("fixture");
        let raw=case["raw"].as_str().expect("literal original order");
        let rust=recognition::execute("analyze_order",json!({
            "raw":raw,"state":state,"client":client
        })).expect("production Rust");
        let recipients=rust["recipients"].as_array().expect("deliveries");
        assert_eq!(recipients.len(),1,
            "{id}: no phantom deliveries from order dates or model options");
        let actual=&recipients[0];
        match id {
            "original-19"=>{
                assert_eq!(actual["name"],"여가상");
                assert_ne!(actual["name"],"연주용의자");
                assert_eq!(actual["items"][0]["quantity"],1);
            }
            "original-20"=>{
                assert_eq!(actual["name"],"이가상 선생님");
                assert_eq!(actual["phone"],"053-123-4567");
                assert_eq!(actual["mobile"],"010-1234-5678");
                assert!(actual["address"].as_str().unwrap_or("").contains("경북 경산시"));
                assert_eq!(actual["items"][0]["quantity"],1);
            }
            "recipient-name-contact"=>{
                assert_eq!(actual["name"],"김가상");
                assert_ne!(actual["name"],"민판");
                assert_eq!(actual["mobile"],"010-1234-5678");
            }
            "recipient-inline"=>{
                assert_eq!(actual["name"],"이가상",
                    "explicit recipient after product quantity must not disappear");
                assert_eq!(actual["mobile"],"010-1234-5678");
            }
            "recipient-address-detail"=>{
                assert_eq!(actual["name"],"박가상");
                assert!(actual["address"].as_str().unwrap_or("")
                    .contains("101동 1102호"),
                    "indented apartment number belongs in shipping address");
                assert!(!rust["candidates"].as_array().unwrap().iter()
                    .any(|c|c["kind"]=="product" && c["text"]=="101"),
                    "apartment building must not become an unknown product SKU");
            }
            _=>unreachable!()
        }
        assert!(recipients.iter().all(|r|
            r["id"].as_str().map_or(false,|s|!s.is_empty())));
    }
}

#[test]
fn preserve_secondary_contact_and_show_unassigned_quantity_evidence() {
    let (state,_)=corrected_state();
    let client=recipient_client();
    let cases=recipient_cases();
    for id in ["original-01","original-03","recipient-common"] {
        let raw=cases.iter().find(|c|c["id"]==id).unwrap()["raw"]
            .as_str().unwrap().to_owned();
        let response=recognition::execute("analyze_order",json!({
            "raw":raw,"state":state,"client":client
        })).expect("real Rust");
        let row=&response["recipients"][0];
        match id {
            "original-01"=>{
                let sources=row["sources"].as_array().unwrap();
                assert!(sources.iter().any(|s|
                    s["field"]=="mobile" && s["text"]=="010-1234-5678"));
                assert!(sources.iter().any(|s|
                    s["field"]=="phone" && s["text"]=="010-1111-2222"));
                assert_eq!(row["mobile"],"010-1234-5678");
                assert_eq!(row["phone"],"010-1111-2222");
            }
            "original-03"|"recipient-common"=>{
                let evidence=response["candidates"].as_array().unwrap();
                let unassigned=response["unassigned"].as_array().unwrap();
                assert!(evidence.iter().any(|e|e["kind"]=="quantity" && e["recipientId"].is_null() && unassigned.contains(&e["id"])),
                    "{id}: unassigned quantity evidence must not silently disappear");
            }
            _=>unreachable!()
        }
    }
}

// Independent expectations transcribed from the existing anonymized 18
// text orders and the pinned catalog, NOT generated from parser output.
// Address anchors are partial truth; unspecified or unavailable SKU
// identities are not counted as correct automatically. Never emit PII.
#[test]
fn operational_field_truth_report(){
    let results=operational_field_truth(None);
    println!("RECOGNITION_FIELD_TRUTH {}",json!({"schemaVersion":1,"fixtureCount":18,
        "fullAddressTruth":false,"patternTruth":false,"fixtures":results}));
}
// Keep exactly the same independent expectations for every profile and
// the pinned-main measurement. The experiment operation is test-only.
fn operational_field_truth(profile:Option<&str>)->Vec<Value>{
    operational_field_truth_view(profile,None)
}
// The original independent annotations and check conditions are shared.
// Only the diagnostic view adds a known synthetic sender to each order.
fn operational_field_truth_view(profile:Option<&str>,sender_trial:Option<[i64;3]>)->Vec<Value>{
    operational_field_truth_layout(profile,sender_trial,1,None)
}
// 0: no injected sender; 1: original alternating placement and blank
// separator; 2: opposite placement; 3: original placement, no blank.
// Only the diagnosis calls alternative layouts. Original checks unchanged.
fn operational_field_truth_layout(profile:Option<&str>,sender_trial:Option<[i64;3]>,
    layout:u8,mut audit:Option<&mut Vec<Value>>)->Vec<Value>{
    struct Row<'a>{
        name:&'a str, address:&'a str, contacts:&'a [&'a str],
        items:&'a [(Option<&'a str>,Option<i64>)],
    }
    let truth:Vec<Vec<Row<'_>>>=vec![
        vec![Row{name:"가상고등학교",address:"동창로 207",contacts:&["010-1234-5678","010-1111-2222"],items:&[(Some("sku:bando-site-50:bando-50-P00000BX000C"),Some(30)),(Some("bando-site-63"),Some(1)),(Some("bando-site-83"),Some(2))]}],
        vec![Row{name:"김가상 예수아님",address:"한강대로104라길 13",contacts:&["0504-1234-5678"],items:&[(Some("bando-site-290"),Some(2))]}],
        vec![Row{name:"박가상",address:"구월말로 51",contacts:&["010-1234-5678"],items:&[(Some("bando-site-107"),Some(2))]}],
        vec![Row{name:"가상월드",address:"소래로 41번길 66-73",contacts:&["031-123-4567"],items:&[(Some("bando-site-87"),Some(1))]}],
        vec![Row{name:"정가상 목사",address:"석촌호수로 162",contacts:&["010-1234-5678"],items:&[(None,Some(1))]}],
        vec![Row{name:"남가상",address:"함양여중길 18-9",contacts:&["010-1234-5678"],items:&[(None,None)]}],
        vec![Row{name:"청소년활동팀(1층)(김가상)",address:"문화로 120",contacts:&["010-1234-5678"],items:&[(Some("bando-site-130"),Some(1))]}],
        vec![Row{name:"임가상",address:"구율2길 19",contacts:&["010-1234-5678"],items:&[(Some("bando-site-290"),Some(6))]}],
        vec![Row{name:"이가상",address:"안청남로 40",contacts:&["010-1234-5678"],items:&[(Some("bando-site-176"),Some(2))]}],
        vec![Row{name:"심가상",address:"410동 804호",contacts:&["0502-1234-5678"],items:&[(Some("sku:bando-site-48:bando-48-P00000BV000B"),Some(1))]}],
        vec![Row{name:"상가상",address:"도봉로133길 50",contacts:&["010-1234-5678"],items:&[(Some("bando-site-202"),Some(1))]}],
        vec![Row{name:"배가상",address:"석정로461번길 7",contacts:&["010-1234-5678"],items:&[(Some("sku:bando-site-48:bando-48-P00000BV000B"),Some(3))]}],
        vec![Row{name:"장가상",address:"월곡동 538-1",contacts:&["0502-1234-5678"],items:&[(None,Some(2))]},
             Row{name:"정가상",address:"하늘달빛로 113",contacts:&["0502-2345-6789"],items:&[(Some("sku:bando-site-23:bando-23-P000000W000F"),Some(1))]}],
        vec![Row{name:"김가상",address:"에듀시티로 23",contacts:&["010-1234-5678"],items:&[(Some("bando-site-150"),Some(1))]}],
        vec![Row{name:"김가상",address:"안양천서로 177",contacts:&["010-1234-5678"],items:&[(Some("bando-site-70"),Some(3))]}],
        vec![Row{name:"배가상",address:"백운길 199",contacts:&["0502-1234-5678"],items:&[(Some("bando-site-63"),Some(1))]}],
        vec![Row{name:"김가상",address:"가곡길 39",contacts:&["010-1234-5678"],items:&[(Some("sku:bando-site-48:bando-48-P00000BV000B"),Some(4))]},
             Row{name:"박가상",address:"팔마1길 25",contacts:&["010-2345-6789"],items:&[(Some("sku:bando-site-237:bando-237-P00000JC000J"),Some(1))]}],
        vec![Row{name:"이가상",address:"동탄역로 196",contacts:&["010-1234-5678"],items:&[(Some("sku:bando-site-48:bando-48-P00000BV000C"),Some(1))]}],
    ];
    let fixtures=original_samples();
    let mut state=seed();
    let mut client=recipient_client();
    if sender_trial.is_some(){
        client["id"]=json!("ci-direction-sender");
        client["orderType"]=json!("AGENCY");
        client["name"]=json!("가상방향성악기사");
        client["address"]=json!("강원특별자치도 원주시 가상검증로 876");
        client["phone"]=json!("033-987-6543");
        state["clients"]=json!([client.clone()]);
    }
    let mut results=Vec::new();
    assert_eq!(truth.len(),18);
    for (i,expected) in truth.iter().enumerate(){
        let case=&fixtures[i];
        let raw=case["raw"].as_str().unwrap();
        assert_eq!(case["id"],json!(i+1));
        assert_eq!(expected.len(),case["expectedRecipients"].as_u64().unwrap() as usize);
        // Check the independent annotations actually refer to this input.
        for e in expected{
            assert!(raw.contains(e.name)&&raw.contains(e.address),"fixture {} label source",i+1);
            for contact in e.contacts{assert!(raw.contains(contact),"fixture {} contact source",i+1);}
            for (id,_) in e.items{
                if let Some(id)=id{assert!(state["products"].as_array().unwrap().iter().any(|p|p["id"]==*id),"fixture {} catalog identity",i+1);}
            }
        }
        let injected=format!("{}\n{}\n{}",client["name"].as_str().unwrap_or(""),
            client["address"].as_str().unwrap_or(""),client["phone"].as_str().unwrap_or(""));
        let inject=sender_trial.is_some()&&layout!=0;
        let sender_first=(i%2==0)^(layout==2);
        let separator=if layout==3{"\n"}else{"\n\n"};
        let augmented=if sender_first{format!("{injected}{separator}{raw}")}else{format!("{raw}{separator}{injected}")};
        let raw=if inject{augmented.as_str()}else{raw};
        let parsed=recognition::execute(
            if sender_trial.is_some(){"analyze_sender_direction_trial"}
            else if profile.is_some(){"analyze_order_weight_experiment"}else{"analyze_order"},
            json!({"raw":raw,"state":state,"client":client,"profile":profile,"points":sender_trial}))
            .unwrap_or_else(|_|panic!("field evaluation failed at fixture {}",i+1));
        let rows=parsed["recipients"].as_array().unwrap();
        let units=raw.encode_utf16().collect::<Vec<_>>();
        let span_ok=|s:&Value|{
            let Some(a)=s["start"].as_u64().map(|v|v as usize)else{return false;};
            let Some(b)=s["end"].as_u64().map(|v|v as usize)else{return false;};
            a<b&&units.get(a..b).and_then(|x|String::from_utf16(x).ok())
                .is_some_and(|x|s["text"].as_str()==Some(x.as_str()))
        };
        let mut checks=Vec::new();
        for (j,e) in expected.iter().enumerate(){
            // Recipient order is part of the expectation, not a sorted bag.
            let row=rows.get(j).unwrap_or(&Value::Null);
            let mut contacts=[row["phone"].as_str().unwrap_or(""),row["mobile"].as_str().unwrap_or("")]
                .into_iter().filter(|v|!v.is_empty()).collect::<Vec<_>>();
            contacts.sort_unstable();
            let mut want=e.contacts.to_vec();want.sort_unstable();
            let items=row["items"].as_array().map(Vec::as_slice).unwrap_or(&[]);
            let item_checks=e.items.iter().enumerate().map(|(k,(pid,qty))|{
                let item=items.get(k).unwrap_or(&Value::Null);
                json!({"sku":pid.map(|id|!item.is_null()&&item["productId"]==id),
                    "quantity":!item.is_null()&&item["quantity"]==json!(qty),
                    "quantityConfirmed":!item.is_null()&&item["quantityConfirmed"]==qty.is_some()})
            }).collect::<Vec<_>>();
            checks.push(json!({"name":row["name"]==e.name,
                "addressAnchor":row["address"].as_str().is_some_and(|a|a.contains(e.address)),
                "contacts":contacts==want,"itemCount":items.len()==e.items.len(),
                "items":item_checks}));
        }
        let links=rows.iter().all(|r|{
            r["sources"].as_array().into_iter().flatten().all(|s|
                span_ok(s)&&s["recipientId"]==r["id"]&&s["targetId"]==r["id"])&&
            r["items"].as_array().into_iter().flatten().all(|it|
                it["sources"].as_array().into_iter().flatten().all(|s|
                    span_ok(s)&&s["recipientId"]==r["id"]&&s["targetId"]==it["id"]))
        })&&parsed["candidates"].as_array().into_iter().flatten().all(span_ok);
        let mut result=json!({"fixtureId":i+1,"recipientCount":rows.len()==expected.len(),
            "sourceLinks":links,"recipients":checks});
        if profile.is_some(){
            result["weightExperiment"]=parsed["weightExperiment"].clone();
        }
        if inject{
            let start=if sender_first{0}else{raw.len()-injected.len()};
            let line_spans=|start:usize,written:&str|{
                let mut cursor=raw[..start].encode_utf16().count();
                written.lines().map(|line|{
                    let end=cursor+line.encode_utf16().count();
                    let span=json!({"start":cursor,"end":end});
                    cursor=end+1;
                    span
                }).collect::<Vec<_>>()
            };
            let expected=line_spans(start,&injected);
            let groups=parsed["senderReview"]["groups"].as_array().map(Vec::as_slice).unwrap_or(&[]);
            let registered=groups.iter().filter(|g|g["origin"]=="registeredDealer").collect::<Vec<_>>();
            let dealer=registered.first().copied().unwrap_or(&Value::Null);
            // Fixture 09 independently contains an explicit third-party sender.
            // Injection does not replace that source or authorize mixing identities.
            let explicit=groups.iter().filter(|g|g["origin"]=="explicitSender").collect::<Vec<_>>();
            let mut all_spans=expected.clone();
            let mut explicit_fields_ok=[true;3];
            let mut explicit_spans_ok=explicit.is_empty()&&groups.len()==1;
            if i==8{
                let written="보내는분 : 가상오디오\n연락처 : 02-123-4567\n보내는곳 : 서울시 마곡중앙4로 22\n          가상빌딩 B동 913호";
                let at=raw.find(written).expect("independent explicit sender annotation");
                let wanted=line_spans(at,written);
                all_spans.extend(wanted.iter().cloned());
                let g=explicit.first().copied().unwrap_or(&Value::Null);
                explicit_fields_ok=[g["fields"]["name"]=="가상오디오",
                    g["fields"]["address"]=="서울시 마곡중앙4로 22 가상빌딩 B동 913호",
                    g["fields"]["phone"]=="02-123-4567"];
                let dispatch=&parsed["senderReview"]["dispatch"];
                explicit_spans_ok=explicit.len()==1&&groups.len()==2&&g["spans"]==json!(wanted)&&
                    parsed["senderReview"]["fields"]==json!({})&&dispatch["status"]=="explicit"&&
                    dispatch["groupIndex"].as_u64().and_then(|n|groups.get(n as usize))==Some(g);
            }
            all_spans.sort_by_key(|v|v["start"].as_u64().unwrap());
            let evidence_ok=groups.iter().all(|g|g["fieldEvidence"].as_array().is_some_and(|facts|
                !facts.is_empty()&&facts.iter().all(|f|span_ok(f)&&g["spans"].as_array().is_some_and(|spans|
                    spans.iter().any(|s|s["start"].as_u64()<=f["start"].as_u64()&&
                        f["end"].as_u64()<=s["end"].as_u64())))));
            result["senderTruth"]=json!({
                "name":registered.len()==1&&dealer["fields"]["name"]==client["name"]&&explicit_fields_ok[0],
                "address":dealer["fields"]["address"]==client["address"]&&explicit_fields_ok[1],
                "phone":dealer["fields"]["phone"]==client["phone"]&&explicit_fields_ok[2],
                "spans":dealer["spans"]==json!(expected)&&explicit_spans_ok&&evidence_ok&&
                    parsed["senderIsolationSpans"]==json!(all_spans)
            });
        }
        if let Some(audit)=audit.as_deref_mut(){
            let mut source_mismatches=[0usize;4];
            for row in rows{
                for source in row["sources"].as_array().into_iter().flatten(){
                    source_mismatches[0]+=usize::from(!span_ok(source));
                    source_mismatches[1]+=usize::from(source["recipientId"]!=row["id"]);
                    source_mismatches[2]+=usize::from(source["targetId"]!=row["id"]);
                }
                for item in row["items"].as_array().into_iter().flatten(){
                    for source in item["sources"].as_array().into_iter().flatten(){
                        source_mismatches[0]+=usize::from(!span_ok(source));
                        source_mismatches[1]+=usize::from(source["recipientId"]!=row["id"]);
                        source_mismatches[2]+=usize::from(source["targetId"]!=item["id"]);
                    }
                }
            }
            source_mismatches[3]=parsed["candidates"].as_array().into_iter().flatten()
                .filter(|s|!span_ok(s)).count();
            let value_kind=|v:&Value|if v.is_null(){0}else if v.as_str().is_some_and(str::is_empty){0}else{1};
            let row_shapes=expected.iter().enumerate().map(|(j,e)|{
                let row=rows.get(j).unwrap_or(&Value::Null);
                json!({"rowPresent":!row.is_null(),
                    "namePresent":value_kind(&row["name"]),"addressPresent":value_kind(&row["address"]),
                    "contactCount":([&row["phone"],&row["mobile"]].iter().filter(|v|value_kind(v)>0).count()),
                    "expectedContactCount":e.contacts.len(),
                    "itemCount":row["items"].as_array().map_or(0,Vec::len),
                    "expectedItemCount":e.items.len(),
                    "itemShapes":e.items.iter().enumerate().map(|(k,_)|{
                        let it=&row["items"][k];
                        json!({"present":!it.is_null(),"skuPresent":value_kind(&it["productId"]),
                            "quantityPresent":!it["quantity"].is_null()})
                    }).collect::<Vec<_>>()})
            }).collect::<Vec<_>>();
            audit.push(json!({"fixtureId":i+1,"senderFirst":sender_first,
                "senderApplied":parsed["senderContext"]["hypothesisApplied"]==true,
                "senderSpanCount":parsed["senderIsolationSpans"].as_array().map_or(0,Vec::len),
                "recipientCount":rows.len(),"expectedRecipientCount":expected.len(),
                "sourceMismatchCounts":source_mismatches,"rowShapes":row_shapes}));
        }
        results.push(result);
    }
    results
}

// Aggregate only booleans from independent field truth, never parser
// predictions as truth, source text, addresses, contacts or customer IDs.
#[derive(Clone,Copy,Default,Debug)]
struct Accuracy{correct:usize,total:usize}
impl Accuracy{
    fn add(&mut self,other:Self){self.correct+=other.correct;self.total+=other.total;}
    fn value(self)->f64{if self.total==0{0.0}else{self.correct as f64/self.total as f64}}
    fn json(self)->Value{json!({"correct":self.correct,"total":self.total,"accuracy":self.value()})}
}
fn checks(value:&Value)->Accuracy{
    let mut result=Accuracy::default();
    match value{
        Value::Bool(v)=>{result.total=1;result.correct=usize::from(*v);}
        Value::Array(xs)=>for x in xs{result.add(checks(x));},
        Value::Object(xs)=>for (key,x) in xs{
            if key!="weightExperiment"{result.add(checks(x));}
        },
        _=>{}
    }
    result
}
fn dimensions(row:&Value)->[Accuracy;3]{
    // Information type, recipient/item ownership & SKU, and quantity
    // linkage have distinct metrics in addition to overall accuracy.
    let mut result=[Accuracy::default();3];
    result[0].add(checks(&row["recipientCount"]));
    result[1].add(checks(&row["sourceLinks"]));
    for r in row["recipients"].as_array().into_iter().flatten(){
        for k in ["name","addressAnchor","contacts"]{result[0].add(checks(&r[k]));}
        result[1].add(checks(&r["itemCount"]));
        for item in r["items"].as_array().into_iter().flatten(){
            result[1].add(checks(&item["sku"]));
            result[2].add(checks(&item["quantity"]));
            result[2].add(checks(&item["quantityConfirmed"]));
        }
    }
    result
}
type PatternScores=std::collections::BTreeMap<String,Accuracy>;
fn balanced(groups:&PatternScores,exclude:Option<&str>)->(Accuracy,f64){
    let mut micro=Accuracy::default();
    let mut sum=0.0;
    let mut count=0;
    for (key,accuracy) in groups{
        if exclude==Some(key.as_str()){continue;}
        micro.add(*accuracy);sum+=accuracy.value();count+=1;
    }
    (micro,if count==0{0.0}else{sum/count as f64})
}
fn group_scores(rows:&[Value])->PatternScores{
    let mut groups=PatternScores::new();
    for row in rows{
        let metadata=&row["weightExperiment"];
        // Unknown/truncated pattern is not an independently learned group.
        if metadata["complete"]!=true||metadata["pattern"].is_null(){continue;}
        let key=metadata["pattern"].to_string();
        groups.entry(key).or_default().add(checks(row));
    }
    groups
}
fn preserves_checks(before:&Value,after:&Value)->bool{
    match (before,after){
        (Value::Bool(true),Value::Bool(false))=>false,
        (Value::Bool(true),v)=>v==&Value::Bool(true),
        (Value::Array(a),Value::Array(b))=>a.len()==b.len()&&a.iter().zip(b).all(|(x,y)|preserves_checks(x,y)),
        (Value::Object(a),Value::Object(b))=>a.iter().filter(|(k,_)|k.as_str()!="weightExperiment")
            .all(|(k,x)|b.get(k).is_some_and(|y|preserves_checks(x,y))),
        _=>true
    }
}
// One independently specified holdout document; do not use the test's
// answers when choosing a profile. Synthetic data are not evidence of
// unseen real-world forms, and are reported separately.
fn holdout(profile:&str,training:&PatternScores)->Value{
    let state=seed();
    let client=recipient_client();
    let mut aggregate=Accuracy::default();
    let mut unseen=Accuracy::default();
    let mut unseen_count=0;
    type Expected<'a>=(&'a str,&'a str,&'a str,i64);
    let cases:[(&str,&[Expected<'_>]);5]=[
        ("수취인: 김가상\n주소: 서울특별시 마포구 월드컵로 20\n연락처: 010-1234-5678\nBD 950 2개",
            &[("김가상","월드컵로 20","010-1234-5678",2)]),
        ("BD 950 3개\n연락처: 010-2345-6789\n주소: 경기도 의정부시 시민로 20\n수취인: 이가상",
            &[("이가상","시민로 20","010-2345-6789",3)]),
        ("배송 요청사항: 문 앞\n주소: 서울특별시 중구 테스트로 1\n수취인: 박가상\n연락처: 010-3456-7890\nBD 950 1개",
            &[("박가상","테스트로 1","010-3456-7890",1)]),
        ("BD 950 2개\n수취인: 김가상\n연락처: 010-1234-5678\n주소: 서울특별시 마포구 월드컵로 20\n\nBD 950 3개\n수취인: 이가상\n연락처: 010-2345-6789\n주소: 경기도 의정부시 시민로 20",
            &[("김가상","월드컵로 20","010-1234-5678",2),("이가상","시민로 20","010-2345-6789",3)]),
        ("수취인: 김가상\n주소: 서울특별시 마포구 월드컵로 20\n연락처: 010-1234-5678\nBD 950 2개\n\n수취인: 이가상\n주소: 경기도 의정부시 시민로 20\n연락처: 010-2345-6789\nBD 950 3개",
            &[("김가상","월드컵로 20","010-1234-5678",2),("이가상","시민로 20","010-2345-6789",3)]),
    ];
    for (raw,expected) in cases{
        let result=recognition::execute("analyze_order_weight_experiment",json!({
            "raw":raw,"state":state,"client":client,"profile":profile})).expect("holdout experiment");
        let mut score=checks(&json!(result["recipients"].as_array().is_some_and(|v|v.len()==expected.len())));
        for (index,&(name,address,contact,qty)) in expected.iter().enumerate(){
            let row=&result["recipients"][index];
            score.add(checks(&json!({
                "name":row["name"]==name,"address":row["address"].as_str().is_some_and(|v|v.contains(address)),
                "contact":row["phone"]==contact||row["mobile"]==contact,
                "itemCount":row["items"].as_array().is_some_and(|v|v.len()==1),
                "sku":row["items"][0]["productId"]=="bando-site-290",
                "quantity":row["items"][0]["quantity"]==qty,"quantityConfirmed":row["items"][0]["quantityConfirmed"]==true})));
        }
        aggregate.add(score);
        let metadata=&result["weightExperiment"];
        if metadata["complete"]==true&&!metadata["pattern"].is_null()
            &&!training.contains_key(&metadata["pattern"].to_string()){
            unseen.add(score);unseen_count+=1;
        }
    }
    json!({"syntheticCount":cases.len(),"all":aggregate.json(),"unseenCount":unseen_count,"unseen":unseen.json()})
}
#[test]
fn baseline_weight_experiment_report(){
    let ids=["baseline-v1","linear-v1","reciprocal-v1","exponential-v1"];
    let reports=ids.iter().map(|&id|operational_field_truth(Some(id))).collect::<Vec<_>>();
    let groups=reports.iter().map(|r|group_scores(r)).collect::<Vec<_>>();
    let normal=operational_field_truth(None);
    for (a,b) in normal.iter().zip(&reports[0]){
        let mut actual=b.clone();actual.as_object_mut().unwrap().remove("weightExperiment");
        assert_eq!(a,&actual,"baseline profile must preserve actual field results");
    }
    // Pattern identity must not change with experimental confidence.
    for report in &reports{
        assert_eq!(report.len(),18);
        for (a,b) in reports[0].iter().zip(report){
            assert_eq!(a["weightExperiment"]["pattern"],b["weightExperiment"]["pattern"]);
        }
    }
    let mut metrics=Vec::new();
    for (i,id) in ids.iter().enumerate(){
        let (pattern_micro,macro_accuracy)=balanced(&groups[i],None);
        let mut micro=Accuracy::default();
        let mut per_dimension=[Accuracy::default();3];
        for row in &reports[i]{
            micro.add(checks(row));
            for (total,part) in per_dimension.iter_mut().zip(dimensions(row)){total.add(part);}
        }
        metrics.push(json!({"id":id,"micro":micro.json(),"macro":macro_accuracy,"patternCount":groups[i].len(),
            "patternCoverage":pattern_micro.total,"totalFieldChecks":micro.total,
            "type":per_dimension[0].json(),"ownershipAndSku":per_dimension[1].json(),"quantityLink":per_dimension[2].json(),
            "regressionFree":reports[0].iter().zip(&reports[i]).all(|(a,b)|preserves_checks(a,b))}));
    }
    // Select on training patterns only, then evaluate the excluded
    // pattern. Prefer macro accuracy, then micro, then existing baseline.
    let choose=|exclude:Option<&str>|{
        let mut best=0;
        for i in 1..ids.len(){
            let eligible=reports[0].iter().zip(&reports[i]).filter(|(a,_)|
                exclude.is_none_or(|key|a["weightExperiment"]["pattern"].to_string()!=key))
                .all(|(a,b)|preserves_checks(a,b))
                &&groups[i].keys().eq(groups[0].keys());
            let (micro,macro_acc)=balanced(&groups[i],exclude);
            let (best_micro,best_macro)=balanced(&groups[best],exclude);
            if eligible&&(macro_acc,micro.value())>(best_macro,best_micro.value()){best=i;}
        }
        best
    };
    let mut fold_micro=Accuracy::default();let mut fold_macro=0.0;
    let mut folds=0;
    if groups[0].len()>1{
        for key in groups[0].keys(){
            let selected=choose(Some(key));
            let score=groups[selected][key];
            fold_micro.add(score);fold_macro+=score.value();folds+=1;
        }
    }
    let winner=choose(None);
    let held=holdout(ids[winner],&groups[0]);
    println!("RECOGNITION_WEIGHT_EXPERIMENT {}",json!({
        "schemaVersion":1,"realFixtureCount":18,"fullAddressTruth":false,"independentPatternTruth":false,
        "profiles":metrics,"trainingCandidate":ids[winner],
        "leaveOnePatternOut":{"folds":folds,"micro":fold_micro.json(),"macro":if folds==0{0.0}else{fold_macro/folds as f64}},
        "syntheticHoldout":held,"activeProfile":"baseline-v1","approved":false,
        "approvalBlocker":"real independent unseen-pattern evidence and full field truth are insufficient"
    }));
}

// Diagnostic only. Compare the same truth annotations and independently
// specified synthetic sender edge cases. No candidate is promoted here.
fn direction_sender_cases(points:[i64;3])->Vec<Value>{
    let mut state=seed();
    let mut client=recipient_client();
    client["id"]=json!("ci-direction-sender");
    client["orderType"]=json!("AGENCY");
    client["name"]=json!("가상방향성악기사");
    client["address"]=json!("강원특별자치도 원주시 가상검증로 876");
    client["phone"]=json!("033-987-6543");
    state["clients"]=json!([client.clone()]);
    let dealer="가상방향성악기사\n강원특별자치도 원주시 가상검증로 876\n033-987-6543";
    let address="서울특별시 마포구 월드컵로 20";
    let cases=[
        (format!("{dealer}\n수취인: 김가상\n{address}\nBD 950 1개"),true,address,""),
        (format!("{dealer}\n수취인: 김가상\n{address}\n010-2345-6789\nBD 950 1개"),true,address,"010-2345-6789"),
        (format!("{dealer}\n{address}\n010-2345-6789\n수취인: 김가상\nBD 950 1개"),true,address,"010-2345-6789"),
        (format!("수취인: 김가상\n{address}\n010-2345-6789\nBD 950 1개\n\n{dealer}"),true,address,"010-2345-6789"),
        (format!("수취인: 김가상\n{address}\nBD 950 1개\n\n{dealer}"),true,address,""),
        (format!("{dealer}\n김가상\n010-2345-6789\n{address}\nBD 950 1개"),true,address,"010-2345-6789"),
        (format!("수취인: 김가상 연락처: 033-987-6543\n{address}\nBD 950 1개"),false,address,"033-987-6543"),
        ("수취인: 김가상\n강원특별자치도 원주시 가상검증로 876\nBD 950 1개".to_owned(),false,"강원특별자치도 원주시 가상검증로 876",""),
    ];
    cases.into_iter().enumerate().map(|(i,(raw,has_sender,address,contact))|{
        let out=recognition::execute("analyze_sender_direction_trial",json!({
            "raw":raw,"state":state,"client":client,"points":points})).expect("direction trial");
        let row=&out["recipients"][0];
        let sender_ok=if has_sender{
            out["senderReview"]["fields"]["name"]==client["name"]&&
            out["senderReview"]["fields"]["address"]==client["address"]&&
            out["senderReview"]["fields"]["phone"]==client["phone"]&&
            out["senderIsolationSpans"].as_array().is_some_and(|s|s.len()==3)
        }else{out["senderIsolationSpans"].is_null()};
        let contacts=[row["phone"].as_str().unwrap_or(""),row["mobile"].as_str().unwrap_or("")]
            .into_iter().filter(|v|!v.is_empty()).collect::<Vec<_>>();
        json!({"case":i+1,"sender":sender_ok,"count":out["recipients"].as_array().is_some_and(|r|r.len()==1),
            "name":row["name"]=="김가상","address":row["address"]==address,
            "contact":if contact.is_empty(){contacts.is_empty()}else{contacts==vec![contact]},
            "sku":row["items"][0]["productId"]=="bando-site-290","quantity":row["items"][0]["quantity"]==1})
    }).collect()
}
#[test]
fn sender_direction_weight_grid_report(){
    // Prior and observed direction are independent axes. Include the
    // empirical candidates, zero and the active baseline; use the same
    // distance, paragraph, dealer match and other coefficients.
    let mut trials=vec![[1000,1000,1000]];
    for prior in [0,632,1000]{
        for address in [0,632,1000]{
            for contact in [0,947,1000]{
                let p=[prior,address,contact];
                if !trials.contains(&p){trials.push(p);}
            }
        }
    }
    let real=trials.iter().map(|&p|operational_field_truth_view(None,Some(p))).collect::<Vec<_>>();
    let synthetic=trials.iter().map(|&p|direction_sender_cases(p)).collect::<Vec<_>>();
    let metrics=|rows:&[Value]|{
        let mut a=Accuracy::default();
        for row in rows{a.add(checks(row));}
        a
    };
    let mut report=Vec::new();
    let mut best=(0usize,0usize);
    let mut winners=Vec::new();
    for (i,&points) in trials.iter().enumerate(){
        let a=metrics(&real[i]);
        let b=metrics(&synthetic[i]);
        let preserves=real[0].iter().zip(&real[i]).all(|(a,b)|preserves_checks(a,b))
            &&synthetic[0].iter().zip(&synthetic[i]).all(|(a,b)|preserves_checks(a,b));
        let score=(a.correct,b.correct);
        if preserves{
            if score>best{best=score;winners.clear();}
            if score==best{winners.push(points);}
        }
        report.push(json!({"points":points,"augmentedOrders":a.json(),"synthetic":b.json(),"preservesBaseline":preserves}));
    }
    // Existing fixture annotations are independent, but injected senders
    // and challenge cases are synthetic. This is a finite-grid comparison,
    // not a validated optimum or an operating-weight approval.
    println!("SENDER_DIRECTION_GRID {}",json!({"schemaVersion":1,"active":[1000,1000,1000],
        "annotatedOrders":18,"syntheticCases":8,"profiles":report,"bestPreservingCandidates":winners,
        "approved":false}));
}

// Keep raw source, addresses, product identities, contacts and parser
// assertion values out of logs. A failure is a path to a false independent
// truth check; -1 means the comparison condition is not applicable.
fn false_check_paths(v:&Value,path:&str,out:&mut Vec<String>){
    match v{
        Value::Bool(false)=>out.push(path.to_owned()),
        Value::Array(xs)=>for (i,x) in xs.iter().enumerate(){
            false_check_paths(x,&format!("{path}/{i}"),out);
        },
        Value::Object(xs)=>for (k,x) in xs{
            if k!="weightExperiment"{false_check_paths(x,&format!("{path}/{k}"),out);}
        },
        _=>{}
    }
}
#[test]
fn sender_direction_failure_audit_report(){
    let points=[1000,1000,1000];
    let original=operational_field_truth_view(None,None);
    let same_client=operational_field_truth_layout(None,Some(points),0,None);
    let mut details=Vec::new();
    let augmented=operational_field_truth_layout(None,Some(points),1,Some(&mut details));
    let swapped=operational_field_truth_layout(None,Some(points),2,None);
    let no_blank=operational_field_truth_layout(None,Some(points),3,None);
    let mut failures=Vec::new();
    let mut cases=Vec::new();
    let status=|row:&Value,path:&str|row.pointer(path).and_then(Value::as_bool)
        .map_or(-1,|v|if v{1}else{0});
    for (i,row) in augmented.iter().enumerate(){
        let mut paths=Vec::new();
        false_check_paths(row,"",&mut paths);
        if paths.is_empty(){continue;}
        cases.push(details[i].clone());
        for path in paths{
            failures.push(json!({"fixtureId":i+1,"check":path,
                "original":status(&original[i],&path),
                "sameClient":status(&same_client[i],&path),
                "oppositePlacement":status(&swapped[i],&path),
                "withoutBlank":status(&no_blank[i],&path)}));
        }
    }
    println!("SENDER_DIRECTION_FAILURE_AUDIT {}",json!({"schemaVersion":1,"points":points,
        "failureCount":failures.len(),"failures":failures,"cases":cases}));
}
