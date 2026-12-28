//! Existing automaticMessage() inquiry phase, without a TypeScript formatter.
//! Input issues are the authoritative native workflow issues; the caller
//! supplies a group-scoped frozen order and current minimum workflow step.
use serde_json::{json,Value};
use std::collections::HashSet;
use super::messages::{
    render,default_color_notice,representative_notice,product_url_ok,validate_templates,
};

fn s<'a>(v:&'a Value,key:&str)->&'a str{
    v.get(key).and_then(Value::as_str).unwrap_or("")
}
fn list<'a>(v:&'a Value,key:&str)->&'a [Value]{
    v.get(key).and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[])
}
fn distinct(values:impl IntoIterator<Item=String>)->Vec<String>{
    let mut seen=HashSet::new();
    values.into_iter().filter(|v|seen.insert(v.clone())).collect()
}
fn custom_key<'a>(kind:&'a str,has_address:bool)->Option<&'static str>{
    match kind {
        "NAME"=>Some("recipientName"),
        "ADDRESS"=>Some(if has_address{"addressDetail"}else{"addressMissing"}),
        "CONTACT"=>Some("contactMissing"),
        "MODEL_CONFIRM"=>Some("modelConfirm"),
        "MODEL"|"MODEL_CHOICE"|"ALIAS_CONFLICT"|"CATEGORY_CONFLICT"|"OPTION"|"ITEM"
            =>Some("modelMissing"),
        _ if kind.contains("QUANTITY")=>Some("quantityMissing"),
        _=>None
    }
}
fn matches_issue(issue:&Value,row:&Value)->bool{
    s(issue,"recipientId")==s(row,"id")&&s(issue,"severity")=="ACTION"&&
    issue.get("blockingStage").and_then(Value::as_i64).is_some_and(|n|n<=1)
}
fn item_name<'a>(row:&'a Value,issue:&Value)->&'a str{
    list(row,"items").iter().find(|i|s(i,"id")==s(issue,"itemId"))
        .map(|i|s(i,"name")).filter(|name|!name.is_empty()).unwrap_or("상품")
}
fn unconfigured_label(row:&Value,issue:&Value)->Option<String>{
    let kind=s(issue,"kind");
    match kind{
        "ADDRESS"=>Some("배송지 주소".into()),
        "CONTACT"=>Some("연락처".into()),
        "NAME"=>Some("수취인명".into()),
        "MODEL"|"MODEL_CHOICE"|"ALIAS_CONFLICT"|"CATEGORY_CONFLICT"|
        "OPTION"|"MODEL_CONFIRM"|"ITEM"=>{
            Some(format!("{} 모델 / 옵션",item_name(row,issue)))
        },
        _ if kind.contains("QUANTITY")=>{
            Some(format!("{} 수량",item_name(row,issue)))
        },
        _=>None,
    }
}
pub(super) fn execute(payload:&Value)->Result<Value,String>{
    let settings=payload.get("settings").ok_or("메시지 설정이 없습니다.")?;
    validate_templates(settings)?;
    let order=payload.get("order").ok_or("메시지용 발주서가 없습니다.")?;
    let issues=list(payload,"issues");
    let step=payload.get("step").and_then(Value::as_i64)
        .ok_or("진행 단계를 확인하세요.")?;
    let mut lines=Vec::new();
    let mut address_requests=Vec::new();
    let mut requires_response=false;
    for row in list(order,"recipients"){
        let mut labels=Vec::new();
        let mut custom=Vec::new();
        let detailed_address_review=issues.iter().any(|i|matches_issue(i,row)&&
            s(i,"kind")=="ADDRESS_REVIEW"&&i["inquiryBasis"].is_object());
        for issue in issues.iter().filter(|issue|matches_issue(issue,row)){
            if s(issue,"kind")=="ADDRESS_REVIEW"&&detailed_address_review{
                let address=s(row,"address").trim();
                if issue["inquiryRequested"]==true&&!address.is_empty(){
                    let postcode=s(row,"postcode").trim();
                    let shown=if !postcode.is_empty()&&!address.contains(postcode){
                        format!("({postcode}) {address}")
                    }else{address.to_owned()};
                    address_requests.push(format!("아래 배송지의 주소 확인 부탁드립니다.\n{shown}"));
                }
                continue;
            }
            // This remains a native address blocker. Do not also add a
            // generic customer line for the same address review.
            if s(issue,"kind")=="ADDRESS"&&detailed_address_review{continue;}
            if s(issue,"kind")=="SALE_STATUS"{
                if issue["inquiryRequested"]==true{
                    let problem=s(&issue["inquiryBasis"],"evidence");
                    if matches!(problem,"판매중지"|"품절"){
                        let who=if s(row,"name").is_empty(){"수취인"}else{s(row,"name")};
                        custom.push(format!("{who}님 주문 상품 '{}'은 현재 {problem} 상태입니다. 주문 변경 여부를 확인 부탁드립니다.",item_name(row,issue)));
                    }
                }
                continue;
            }
            // A failed source relationship is not a missing customer field.
            // Explicit employee inquiries use a neutral confirmation label.
            if issue["internalReviewFirst"]==true{
                if issue["inquiryRequested"]==true{
                    if let Some(label)=unconfigured_label(row,issue){labels.push(label);}
                    else{labels.push(s(issue,"title").to_owned());}
                }
                continue;
            }
            let key=custom_key(s(issue,"kind"),!s(row,"address").trim().is_empty());
            let configured=key.and_then(|k|settings.get("automaticMessageTemplates")
                .and_then(|v|v.get(k)).and_then(Value::as_str))
                .is_some_and(|v|!v.is_empty());
            if let Some(key)=key.filter(|key|configured||matches!(*key,"recipientName"|"quantityMissing")){
                custom.push(render(settings,key,&json!({
                    "수취인":if s(row,"name").is_empty(){"수취인"}else{s(row,"name")},
                    "상품명":item_name(row,issue),
                }))?);
            }else if let Some(label)=unconfigured_label(row,issue){
                labels.push(label);
            }else if issue["inquiryRequested"]==true{
                let label=match s(issue,"kind"){
                    "CANDIDATE_name"=>"수취인명",
                    "CANDIDATE_address"=>"배송지 주소",
                    "CANDIDATE_phone"=>"전화번호",
                    "CANDIDATE_mobile"=>"휴대폰 번호",
                    _=>s(issue,"title")
                };
                labels.push(label.to_owned());
            }
        }
        let notices=list(row,"items").iter().map(|i|{
            Ok::<Vec<String>,String>([
                default_color_notice(settings,i)?,
                representative_notice(settings,i)?,
            ].into_iter().flatten().collect::<Vec<_>>())
        }).collect::<Result<Vec<_>,_>>()?
          .into_iter().flatten().collect::<Vec<_>>();
        if labels.is_empty()&&custom.is_empty()&&notices.is_empty(){continue;}
        if !labels.is_empty()||!custom.is_empty(){requires_response=true;}
        let links=list(row,"items").iter().filter(|i|
            i.get("modelProposal").and_then(|v|v.get("required"))
                .and_then(Value::as_bool)==Some(true) &&
            !issues.iter().any(|issue|s(issue,"kind")=="MODEL_CONFIRM" &&
                s(issue,"recipientId")==s(row,"id") && s(issue,"itemId")==s(i,"id") &&
                s(issue,"resolution")=="USER_APPROVED") &&
            product_url_ok(s(i,"url")))
            .map(|i|format!("{}\n{}",s(i,"name"),s(i,"url")))
            .collect::<Vec<_>>();
        let mut parts=Vec::new();
        if !labels.is_empty(){
            parts.push(render(settings,"requestRecipient",&json!({
                "번호":(lines.len()+1).to_string(),
                "수취인":if s(row,"name").is_empty(){"수취인"}else{s(row,"name")},
                "확인항목":distinct(labels).join(", "),
            }))?);
        }
        parts.extend(distinct(custom));
        parts.extend(distinct(links));
        parts.extend(notices);
        lines.push(parts.join("\n"));
    }
    if list(order,"recipients").is_empty()&&!s(order,"raw").trim().is_empty()&&
        !issues.iter().any(|issue|s(issue,"kind")=="ANALYSIS_INCOMPLETE"&&s(issue,"severity")=="ACTION")&&
        s(order,"analysisRaw")==s(order,"raw")&&issues.iter().any(|issue|
            s(issue,"kind")=="RECIPIENT"&&s(issue,"severity")=="ACTION"){
        lines.push(render(settings,"requestRecipient",&json!({
            "번호":(lines.len()+1).to_string(),"수취인":"발주서",
            "확인항목":"수취인 및 주문 정보"
        }))?);
        requires_response=true;
    }
    if !lines.is_empty()&&requires_response{
        lines.push(render(settings,"requestClosing",&Value::Null)?);
    }
    requires_response|=!address_requests.is_empty();
    lines.extend(distinct(address_requests));
    let phase=if step>=2&&!requires_response{"payment"}else{"request"};
    let request_text=lines.join("\n\n");
    Ok(json!({"phase":phase,"requestText":request_text,
        "requiresCustomerResponse":requires_response}))
}

#[cfg(test)]
mod inquiry_tests{
    use super::*;
    #[test]
    fn explicit_address_advisory_inquiry_only_adds_source_and_approved_prompt(){
        let order=json!({"id":"o","status":"DRAFT","recipients":[{"id":"r","name":"가상 수취인",
            "address":"경기도 의정부시 한빛아파트","postcode":"11806","items":[],
            "addressReview":{"kind":"BASE_UNVERIFIED","sourceAddress":"경기도 의정부시 한빛아파트","sourcePostcode":"11806",
                "incompleteBuildingAddress":true,"suggestions":[{"road":"미확정 후보"}]}}]});
        let rules=|operation:&str,payload|super::super::super::rules::execute(operation,payload).unwrap();
        let issues=rules("order_issues",json!({"order":order}))["issues"].clone();
        let before=execute(&json!({"settings":{},"order":order,"step":0,"issues":issues})).unwrap();
        let issue=issues.as_array().unwrap().iter().find(|i|i["kind"]=="ADDRESS_REVIEW").unwrap();
        assert_eq!(issue["canRequestInquiry"],true);
        let updated=rules("apply_issue_action",json!({"order":order,"action":"request_customer_inquiry",
            "recipientId":"r","issueId":issue["issueId"],"inquiryBasis":issue["inquiryBasis"],
            "now":"2026-12-17T00:00:00Z","actor":"사용자"}))["order"].clone();
        let issues=rules("order_issues",json!({"order":updated}))["issues"].clone();
        let rendered=execute(&json!({"settings":{},"order":updated,"step":0,"issues":issues})).unwrap();
        let original=before["requestText"].as_str().unwrap();
        let request="아래 배송지의 주소 확인 부탁드립니다.\n(11806) 경기도 의정부시 한빛아파트";
        let expected=if original.is_empty(){request.to_owned()}else{format!("{original}\n\n{request}")};
        assert_eq!(rendered["requestText"],expected);
        assert_eq!(rendered["requiresCustomerResponse"],true);
        assert_eq!(updated["recipients"][0]["address"],order["recipients"][0]["address"]);
        assert!(updated["recipients"][0]["officialAddress"].is_null());
    }
    #[test]
    fn approved_customer_templates_preserve_missing_fields_and_exclude_internal_warnings(){
        let order=json!({"recipients":[{"id":"r","name":"","items":[{"id":"i","name":"GT-1"}]}]});
        let issues=json!([
            {"recipientId":"r","kind":"NAME","severity":"ACTION","blockingStage":1},
            {"recipientId":"r","itemId":"i","kind":"QUANTITY_MISSING","severity":"ACTION","blockingStage":1},
            {"recipientId":"r","itemId":"i","kind":"ALIAS_REGISTRATION_WARNING","severity":"INFO","blockingStage":0,
             "title":"별칭 등록 오류"}
        ]);
        let result=execute(&json!({"settings":{},"order":order,"step":0,"issues":issues})).unwrap();
        let message=result["requestText"].as_str().unwrap();
        assert!(message.contains("수취인 이름 누락 확인 부탁드립니다."));
        assert!(message.contains("GT-1 수량을 확인 부탁드립니다."));
        assert!(!message.contains("별칭"));
        assert_eq!(result["requiresCustomerResponse"],true);
    }
    #[test]
    fn incomplete_recognition_is_not_automatically_a_customer_omission(){
        let out=execute(&json!({"settings":{},"step":0,
            "order":{"id":"o","raw":"가상 발주","analysisRaw":"가상 발주","recipients":[]},
            "issues":[{"recipientId":"","kind":"RECIPIENT","severity":"ACTION","blockingStage":1},
                {"recipientId":"","kind":"ANALYSIS_INCOMPLETE","severity":"ACTION","blockingStage":1,
                 "internalReviewFirst":true}]})).unwrap();
        assert_eq!(out["requiresCustomerResponse"],false);
        assert_eq!(out["requestText"],"");
    }
    #[test]
    fn analyzed_document_without_recipient_can_request_customer_confirmation(){
        let order=json!({"raw":"확인 필요","analysisRaw":"확인 필요","recipients":[]});
        let issues=json!([{"kind":"RECIPIENT","severity":"ACTION","blockingStage":1}]);
        let result=execute(&json!({"settings":{},"order":order,"step":0,"issues":issues})).unwrap();
        assert!(result["requestText"].as_str().unwrap().contains("수취인 및 주문 정보"));
        assert_eq!(result["requiresCustomerResponse"],true);
    }
    #[test]
    fn explicit_candidate_inquiry_is_included_and_approved_issue_is_not(){
        let order=json!({"recipients":[{"id":"r","name":"가상 수취인","items":[]}]});
        let issue=json!({"recipientId":"r","kind":"CANDIDATE_name","severity":"ACTION",
            "blockingStage":1,"inquiryRequested":true});
        let message=execute(&json!({"settings":{},"order":order,"step":0,"issues":[issue]})).unwrap();
        assert!(message["requestText"].as_str().unwrap().contains("수취인명"));
        assert_eq!(message["requiresCustomerResponse"],true);
        let mut approved=issue;
        approved["severity"]=json!("INFO");
        let message=execute(&json!({"settings":{},"order":order,"step":0,"issues":[approved]})).unwrap();
        assert_eq!(message["requiresCustomerResponse"],false);
        assert_eq!(message["requestText"],"");
    }
}
