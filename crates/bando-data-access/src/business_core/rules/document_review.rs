//! Document-level source review: source ownership is never inferred from
//! the row used to display a candidate.
use serde_json::{json,Value};
use super::{field,rows,str_field,required_str,set};
const UNASSIGNED:&str="DOCUMENT_UNASSIGNED";
const INCOMPLETE:&str="ANALYSIS_INCOMPLETE";
const APPROVALS:&str="documentReviewApprovals";
fn span(v:&Value)->Option<(u64,u64)>{
    let (a,b)=(field(v,"start").as_u64()?,field(v,"end").as_u64()?);
    (a<b).then_some((a,b))
}
fn covers(source:&Value,material:&Value)->bool{
    span(source).zip(span(material)).is_some_and(|((a,b),(x,y))|a<=x&&y<=b)
}
fn actual_sources(order:&Value)->impl Iterator<Item=&Value>{
    rows(field(order,"recipients")).iter().flat_map(|row|
        rows(field(row,"sources")).iter().chain(
            rows(field(row,"items")).iter().flat_map(|item|rows(field(item,"sources")).iter())))
}
fn assigned_cell_has_value(order:&Value,cell:&Value)->bool{
    let Some(row)=rows(field(order,"recipients")).iter().find(|r|
        str_field(r,"id")==str_field(cell,"recipientId"))else{return false;};
    let key=str_field(cell,"field");
    if !str_field(cell,"itemId").is_empty(){
        let Some(item)=rows(field(row,"items")).iter().find(|i|
            str_field(i,"id")==str_field(cell,"itemId"))else{return false;};
        match key{
            "product"=>!str_field(item,"name").trim().is_empty()||
                !str_field(item,"productId").is_empty(),
            "quantity"=>field(item,"quantity").as_i64().is_some_and(|n|n>0&&n<=super::MAX_SAFE),
            _=>false
        }
    }else{
        ["name","address","phone","mobile","note"].contains(&key)&&
            !str_field(row,key).trim().is_empty()
    }
}
fn linked(order:&Value,material:&Value)->bool{
    let manual=field(order,"manualClassification");
    if let Some(assignments)=field(manual,"assignments").as_object(){
        rows(field(manual,"blocks")).iter().any(|block|
            covers(block,material)&&assignments.get(str_field(block,"id"))
                .is_some_and(|cell|assigned_cell_has_value(order,cell)))
    }else{actual_sources(order).any(|source|covers(source,material))}
}
pub fn install(order:&mut Value,evidence:&Value){
    if !field(evidence,"materialStates").is_object()&&
        field(evidence,"recognitionComplete")!=false{return;}
    let complete=field(field(evidence,"materialStates"),"complete")==true&&
        field(evidence,"recognitionComplete")!=false;
    let residual_ids=rows(field(evidence,"unassigned")).iter().filter_map(Value::as_str)
        .collect::<std::collections::HashSet<_>>();
    let original_spans=actual_sources(evidence).filter_map(span).collect::<Vec<_>>();
    let mut materials:Vec<Value>=Vec::new();
    for candidate in rows(field(evidence,"candidates")){
        let kind=str_field(candidate,"kind");
        if !["name","address","address_detail","phone","mobile","contact_lexical",
            "product","quantity","note"].contains(&kind)||
            !field(candidate,"recipientId").is_null()||
            !residual_ids.contains(str_field(candidate,"id"))||
            span(candidate).is_some_and(|(x,y)|original_spans.iter().any(|&(a,b)|a<=x&&y<=b)){continue;}
        let Some((a,b))=span(candidate)else{continue;};
        let text=str_field(candidate,"text");
        if text.is_empty(){continue;}
        if let Some(existing)=materials.iter_mut().find(|m|span(m)==Some((a,b))){
            if let Some(kinds)=existing["kinds"].as_array_mut(){
                if !kinds.iter().any(|v|v==kind){kinds.push(json!(kind));}
            }
        }else{
            materials.push(json!({"start":a,"end":b,"text":text,"kinds":[kind]}));
        }
    }
    // Directory observations that never became lexical candidates still
    // need document review. They are not recognition events, assignments
    // or employee-confirmed learning labels. The core validated the
    // original UTF-16 ranges before marking this input as applied.
    if field(evidence,"officialAddressEvidenceApplied")==true{
        let official=field(evidence,"recognitionContext").get("officialAddressEvidence")
            .or_else(||evidence.get("officialAddressEvidence"));
        if let Some(official)=official{
            let sender=rows(field(evidence,"senderIsolationSpans"));
            for candidate in rows(field(official,"candidates")){
                let text=str_field(candidate,"sourceText");
                let multiline=text.contains('\n');
                if str_field(candidate,"kind")!="AMBIGUOUS"&&!multiline{continue;}
                let Some((a,b))=span(candidate)else{continue;};
                if text.is_empty()||text.encode_utf16().count() as u64!=b-a||
                    sender.iter().filter_map(span).any(|(x,y)|x<b&&a<y){continue;}
                // Keep physical line boundaries, so existing manual blocks
                // can resolve each uncovered part without combining rows.
                let mut at=a;
                for line in text.split_inclusive('\n'){
                    let part=line.trim();
                    let leading=line.len()-line.trim_start().len();
                    let start=at+line[..leading].encode_utf16().count() as u64;
                    let end=start+part.encode_utf16().count() as u64;
                    at+=line.encode_utf16().count() as u64;
                    if part.is_empty()||end>b||original_spans.iter().any(|&(x,y)|x<=start&&end<=y)
                        ||materials.iter().any(|m|span(m).is_some_and(|(x,y)|x<=start&&end<=y)){continue;}
                    materials.push(json!({"start":start,"end":end,"text":part,"kinds":["address"]}));
                }
            }
        }
    }
    materials.sort_by_key(|m|span(m).unwrap_or_default());
    for m in &mut materials{
        if let Some(kinds)=m["kinds"].as_array_mut(){kinds.sort_by(|a,b|a.as_str().cmp(&b.as_str()));}
    }
    order["documentReview"]=json!({"schemaVersion":1,"complete":complete,"materials":materials});
}
pub(super) fn active(order:&Value)->bool{
    field(field(order,"documentReview"),"schemaVersion").as_i64()==Some(1)
}
fn material_label(material:&Value)->String{
    rows(field(material,"kinds")).iter().filter_map(Value::as_str).map(|kind|match kind{
        "name"=>"수취인명","address"|"address_detail"=>"배송주소",
        "phone"|"mobile"|"contact_lexical"=>"연락처","product"=>"상품","quantity"=>"수량",
        "note"=>"배송 메모",_=>"원문 재료"
    }).collect::<std::collections::BTreeSet<_>>().into_iter().collect::<Vec<_>>().join(" / ")
}
fn approved<'a>(order:&'a Value,id:&str,basis:&Value)->Option<&'a Value>{
    field(order,APPROVALS).get(id).filter(|record|field(record,"basis")==basis&&
        !str_field(record,"approvedAt").is_empty()&&!str_field(record,"approvedBy").is_empty())
}
fn issue(order:&Value,id:&str,kind:&str,title:&str,detail:&str,basis:Value,eligible:bool)->Value{
    let approval=approved(order,id,&basis);
    let done=approval.is_some();
    json!({"issueId":id,"orderId":field(order,"id"),
        "groupId":format!("group:{}",str_field(order,"id")),"recipientId":"",
        "kind":kind,"title":title,"detail":if done{
            if kind==INCOMPLETE{format!("원문 전체 검토 완료 — {detail}")}else{format!("주문 정보 아님 — {detail}")}
        }else{detail.to_owned()},
        "blockingStage":1,"severity":if done{"INFO"}else{"ACTION"},
        "resolution":if done{"USER_APPROVED"}else{"UNRESOLVED"},
        "resolutionSource":approval.map(|v|str_field(v,"approvedBy")).unwrap_or("미확인"),
        "updatedAt":approval.map(|v|field(v,"approvedAt")).unwrap_or(field(order,"updatedAt")),
        "internalReviewFirst":true,"approvalBasis":basis,
        "canApproveCurrent":eligible&&!done,"canCancelCurrent":done})
}
fn full_review_basis(order:&Value)->Value{
    let recipients=rows(field(order,"recipients")).iter().map(|row|{
        let items=rows(field(row,"items")).iter().map(|i|json!([
            field(i,"id"),field(i,"raw"),field(i,"name"),field(i,"productId"),
            field(i,"variantId"),field(i,"quantity"),field(i,"quantityConfirmed")
        ])).collect::<Vec<_>>();
        json!([field(row,"id"),field(row,"name"),field(row,"address"),
            field(row,"phone"),field(row,"mobile"),field(row,"note"),items])
    }).collect::<Vec<_>>();
    let manual=field(order,"manualClassification");
    let blocks=rows(field(manual,"blocks")).iter().map(|b|json!([
        field(b,"id"),field(b,"start"),field(b,"end"),field(b,"text")
    ])).collect::<Vec<_>>();
    let assignments=field(manual,"assignments").as_object().map(|map|
        map.iter().map(|(id,cell)|(id.clone(),json!([
            field(cell,"recipientId"),field(cell,"itemId"),field(cell,"field")
        ]))).collect::<serde_json::Map<String,Value>>());
    json!({"kind":INCOMPLETE,"orderId":field(order,"id"),"raw":order.get("analysisRaw").filter(|v|v.is_string()).unwrap_or(field(order,"raw")),
        "materials":field(field(order,"documentReview"),"materials"),
        "recipients":recipients,"classification":{"blocks":blocks,"assignments":assignments}})
}
pub(super) fn issues(order:&Value)->Vec<Value>{
    if !active(order){return Vec::new();}
    let mut result=Vec::new();
    let prefix=format!("issue:{}:document",str_field(order,"id"));
    for material in rows(field(field(order,"documentReview"),"materials")){
        if linked(order,material){continue;}
        let Some((a,b))=span(material)else{continue;};
        let id=format!("{prefix}:{a}:{b}");
        let basis=json!({"kind":UNASSIGNED,"orderId":field(order,"id"),"material":material});
        let title=format!("연결되지 않은 {}",material_label(material));
        let mut notice=issue(order,&id,UNASSIGNED,&title,str_field(material,"text"),basis,true);
        notice["sourceSpan"]=material.clone();
        result.push(notice);
    }
    if field(field(order,"documentReview"),"complete")!=true{
        let id=format!("{prefix}:incomplete");
        let eligible=field(order,"manualClassification").is_object()&&
            !rows(field(order,"recipients")).is_empty()&&
            !result.iter().any(|i|i["severity"]=="ACTION");
        let mut notice=issue(order,&id,INCOMPLETE,"발주서 분석 불완전",
            "원문 전체를 검토하고 빠진 배송 건이나 품목이 없는지 확인하세요.",
            full_review_basis(order),eligible);
        // Canceling a material exclusion must reopen document validation too.
        if !eligible{notice["severity"]=json!("ACTION");notice["resolution"]=json!("UNRESOLVED");
            notice["canCancelCurrent"]=json!(false);}
        result.push(notice);
    }
    result
}
pub(super) fn apply_approval(order:&mut Value,payload:&Value)->Result<bool,String>{
    let basis=field(payload,"approvalBasis");
    if ![UNASSIGNED,INCOMPLETE].contains(&str_field(basis,"kind")){return Ok(false);}
    let action=required_str(payload,"action")?;
    if !["approve_current_information","cancel_current_information"].contains(&action){
        return Err("문서 검토에 지원하지 않는 처리입니다.".into());
    }
    let cancel=action=="cancel_current_information";
    let id=required_str(payload,"issueId")?;
    let current=issues(order).into_iter().find(|i|str_field(i,"issueId")==id&&
        field(i,"approvalBasis")==basis&&
        field(i,if cancel{"canCancelCurrent"}else{"canApproveCurrent"})==true)
        .ok_or("원문 검토 대상이 변경되었거나 아직 검토를 완료할 수 없습니다.")?;
    if !field(order,APPROVALS).is_object(){set(order,APPROVALS,json!({}))?;}
    if cancel{
        order[APPROVALS].as_object_mut().ok_or("문서 승인 정보 오류")?.remove(id);
        prune(order);
    }else{
        order[APPROVALS][id]=json!({"basis":current["approvalBasis"],
            "approvedAt":required_str(payload,"now")?,"approvedBy":required_str(payload,"actor")?});
    }
    set(order,"updatedAt",json!(required_str(payload,"now")?))?;
    Ok(true)
}
pub(super) fn prune(order:&mut Value){
    if !active(order){return;}
    let valid=issues(order).into_iter().filter(|i|i["canCancelCurrent"]==true)
        .map(|i|str_field(&i,"issueId").to_owned()).collect::<std::collections::HashSet<_>>();
    if let Some(records)=order.get_mut(APPROVALS).and_then(Value::as_object_mut){
        records.retain(|id,_|valid.contains(id));
    }
}
pub(super) fn copy_approvals(target:&mut Value,source:&Value){
    if let Some(records)=source.get(APPROVALS).filter(|v|v.is_object()){
        target[APPROVALS]=records.clone();
    }
}
pub(super) fn clear_linked_exclusions(model:&mut Value,block:&Value){
    if let Some(records)=model.get_mut(APPROVALS).and_then(Value::as_object_mut){
        records.retain(|_,record|!covers(block,field(field(record,"basis"),"material")));
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    fn sample(complete:bool)->Value{
        let evidence=json!({"materialStates":{"complete":complete},"recipients":[
            {"id":"a","name":"가상","sources":[],"items":[]},
            {"id":"b","name":"다른","sources":[],"items":[]}],
            "unassigned":["n","q"],"candidates":[
                {"id":"n","kind":"phone","start":0,"end":3,"text":"연락처"},
                {"id":"q","kind":"quantity","start":4,"end":6,"text":"5개"}]});
        let mut order=json!({"id":"o","raw":"연락처 5개","recipients":evidence["recipients"],
            "manualClassification":{"blocks":[{"id":"0:3","start":0,"end":3,"text":"연락처"},
                {"id":"4:6","start":4,"end":6,"text":"5개"}],"assignments":{}}});
        install(&mut order,&evidence);order
    }
    fn act(order:&mut Value,issue:&Value,cancel:bool)->Result<bool,String>{
        apply_approval(order,&json!({"action":if cancel{"cancel_current_information"}else{"approve_current_information"},
            "approvalBasis":issue["approvalBasis"],"issueId":issue["issueId"],"actor":"가상 작업자","now":"2026-12-02"}))
    }
    #[test]
    fn document_review_residuals_survive_unrelated_edits_and_cross_delivery_link_release(){
        let mut order=sample(true);
        let initial=issues(&order);
        assert_eq!(initial.len(),2);
        assert!(initial.iter().all(|i|i["recipientId"]==""));
        order["recipients"][0]["name"]=json!("수정");
        assert_eq!(issues(&order).len(),2);
        assert!(act(&mut order,&initial[0],false).unwrap());
        assert_eq!(issues(&order)[0]["resolution"],"USER_APPROVED");
        assert!(act(&mut order,&initial[0],true).unwrap());
        order["recipients"][1]["phone"]=json!("연락처");
        order["manualClassification"]["assignments"]["0:3"]=json!({"recipientId":"b","field":"phone"});
        assert_eq!(issues(&order).len(),1);
        order["manualClassification"]["assignments"]=json!({});
        assert_eq!(issues(&order).len(),2);
        order["recipients"].as_array_mut().unwrap().remove(0);
        assert_eq!(issues(&order).len(),2);
    }
    #[test]
    fn document_review_is_an_actual_native_first_stage_blocker(){
        let mut order=sample(false);
        let all=super::super::issues::order_issues(&order);
        assert!(all.iter().any(|i|i["kind"]==INCOMPLETE&&i["blockingStage"]==1&&i["severity"]=="ACTION"));
        assert_eq!(all.iter().filter(|i|i["kind"]==UNASSIGNED&&i["recipientId"]=="").count(),2);
        let candidate=issues(&order).remove(0);
        let result=super::super::issues::issue_action(&json!({
            "action":"approve_current_information","order":order,
            "issueId":candidate["issueId"],"recipientId":"","approvalBasis":candidate["approvalBasis"],
            "actor":"작업자","now":"2026-12-02"
        })).unwrap();
        order=result["order"].clone();
        assert!(super::super::issues::order_issues(&order).iter().any(|i|
            i["issueId"]==candidate["issueId"]&&i["severity"]=="INFO"));
    }
    #[test]
    fn document_review_incomplete_blocks_until_explicit_review_and_reopens_after_edit(){
        let mut order=sample(false);
        let initial=issues(&order);
        assert_eq!(initial[2]["canApproveCurrent"],false);
        assert!(act(&mut order,&initial[2],false).is_err());
        for i in &initial[..2]{assert!(act(&mut order,i,false).unwrap());}
        let current=issues(&order).pop().unwrap();
        assert_eq!(current["canApproveCurrent"],true);
        assert!(act(&mut order,&current,false).unwrap());
        assert_eq!(issues(&order).pop().unwrap()["severity"],"INFO");
        assert_eq!(order["documentReview"]["complete"],false);
        order["recipients"][0]["name"]=json!("다른 값");
        assert_eq!(issues(&order).pop().unwrap()["severity"],"ACTION");
    }
}
