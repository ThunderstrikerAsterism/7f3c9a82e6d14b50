//! Workflow validation projections translated from workflow.ts workflowIssues
//! and stageIssues. No UI, SQLite, recognition, or message generation.
use serde_json::{json,Value};
use std::collections::HashSet;
use super::{field,find_by_id,flag,has_value,rows,set,str_field};
use super::workflow as w;

pub(super) fn historical_product<'a>(state:&'a Value,pid:&str,vid:&str)->Option<&'a Value>{
    if pid.is_empty()||vid.is_empty(){return None;}
    let products=field(state,"products");
    if let Some(p)=find_by_id(products,pid){
        let variants=rows(field(p,"variants"));
        return (variants.len()==1&&str_field(&variants[0],"id")==vid).then_some(p);
    }
    let mapping=format!("{pid}|{vid}");
    let mapped_id=str_field(field(state,"productMappings"),&mapping);
    let p=find_by_id(products,mapped_id)?;
    let variants=rows(field(p,"variants"));
    (str_field(p,"sourceProductId")==pid &&
        variants.len()==1 && str_field(&variants[0],"id")==vid).then_some(p)
}
pub(super) fn sale_problem(p:Option<&Value>)->&str{
    let Some(p)=p else{return "상품 연결 확인 필요";};
    if !super::catalog_membership::active_catalog_record(p){return "판매중지";}
    match str_field(p,"saleStatus"){
        ""|"판매중"|"SELLING"|"판매 표시"=>"",other=>other
    }
}
// Keep disconnected products distinct from products with a sale-status issue.
pub(super) fn sale_issue_detail(item_name:&str,problem:&str)->String{
    if problem=="상품 연결 확인 필요"{
        format!("{item_name} — {problem}")
    }else{
        format!("{item_name} / {problem} — 판매 상태 확인 필요")
    }
}
#[cfg(test)]
#[test]
fn sale_issue_detail_distinguishes_connection_from_sale_status(){
    assert_eq!(sale_issue_detail("709","상품 연결 확인 필요"),"709 — 상품 연결 확인 필요");
    assert_eq!(sale_issue_detail("709","품절"),"709 / 품절 — 판매 상태 확인 필요");
}
// A sale exception is not permission to use a deleted, inactive or
// disconnected product. Compare the live catalog as well as the actual item.
fn sale_basis(row:&Value,item:&Value,product:Option<&Value>)->Option<Value>{
    let p=product?;
    if sale_problem(Some(p)).is_empty() || !super::catalog_membership::active_catalog_record(p){
        return None;
    }
    Some(json!({"itemId":field(item,"id"),"kind":"SALE_STATUS",
        "itemBasis":super::issues::item_approval_basis(row,item,"SALE_STATUS")?,
        "catalog":p}))
}
pub(super) fn sale_approved(state:&Value,row:&Value,item:&Value)->bool{
    let product=historical_product(state,str_field(item,"productId"),str_field(item,"variantId"));
    sale_basis(row,item,product).is_some_and(|basis|
        field(row,"validationApprovals").get(format!("{}:SALE_STATUS",str_field(item,"id")))
        .is_some_and(|record|field(record,"basis")==&basis &&
            !str_field(record,"approvedAt").is_empty()&&!str_field(record,"approvedBy").is_empty()))
}
pub(super) fn sale_issues(state:&Value,order:&Value,group_id:&str)->Vec<Value>{
    let mut issues=Vec::new();
    for row in rows(field(order,"recipients")){
        for item in rows(field(row,"items")){
            let pid=str_field(item,"productId");
            if pid.is_empty(){continue;}
            let product=historical_product(state,pid,str_field(item,"variantId"));
            let problem=sale_problem(product);
            if problem.is_empty(){continue;}
            let mut issue=operational(order,Some(row),group_id,"SALE_STATUS",
                sale_issue_detail(str_field(item,"name"),problem),1,"product");
            issue["itemId"]=field(item,"id").clone();
            issue["issueId"]=json!(format!("issue:{}:{}:{}:SALE_STATUS",
                str_field(order,"id"),str_field(row,"id"),str_field(item,"id")));
            if let Some(basis)=sale_basis(row,item,product){
                let approved=sale_approved(state,row,item);
                issue["approvalBasis"]=basis;
                issue["canApproveCurrent"]=json!(!approved);
                issue["canCancelCurrent"]=json!(approved);
                if approved{
                    issue["severity"]=json!("INFO");
                    issue["resolution"]=json!("USER_APPROVED");
                    issue["detail"]=json!(format!("{} — {} 판매 상태 사용자 승인",
                        str_field(row,"name"),str_field(item,"name")));
                }
            }
            // A sale-status notice requests a dealer response, never a
            // permission to ship an unavailable product. The live catalog
            // and the exact item/status bind the existing inquiry record.
            if issue["severity"]=="ACTION"&&matches!(problem,"판매중지"|"품절"){
                if let Some(basis)=super::issues::inquiry_basis(row,Some(item),"SALE_STATUS",Some(problem)){
                    let active=field(row,"customerInquiries").get(format!("{}:SALE_STATUS",str_field(item,"id")))
                        .is_some_and(|record|field(record,"basis")==&basis &&
                            !str_field(record,"requestedAt").is_empty());
                    issue["inquiryBasis"]=basis;
                    issue["canRequestInquiry"]=json!(!active);
                    issue["canCancelInquiry"]=json!(active);
                    if active{
                        issue["inquiryRequested"]=json!(true);
                        issue["resolution"]=json!("PENDING_CUSTOMER");
                    }
                }
            }
            issues.push(issue);
        }
    }
    issues
}
pub(super) fn sender_phone(raw:&str)->String{
    // Sender phone rules in src/explicit-sender.ts permit whitespace and
    // punctuation inside all three blocks of a telephone number.
    let chars=raw.chars().collect::<Vec<_>>();
    let is_sep=|ch:char|ch.is_whitespace()||['(',')','.','-'].contains(&ch);
    for start in 0..chars.len(){
        if chars[start]!='0'||(start>0&&chars[start-1].is_ascii_digit()){continue;}
        for prefix_len in [4,3,2]{
            if start+prefix_len>chars.len(){continue;}
            let prefix=chars[start..start+prefix_len].iter().collect::<String>();
            let valid=match prefix_len{
                4=>prefix.starts_with("050")&&prefix.chars().nth(3)
                    .is_some_and(|ch|ch.is_ascii_digit()),
                3=>prefix.starts_with("01")&&matches!(prefix.chars().nth(2),
                      Some('0'|'1'|'6'|'7'|'8'|'9'))
                    ||prefix=="070"||prefix=="080"
                    ||prefix.starts_with('0')&&matches!(prefix.chars().nth(1),
                      Some('3'|'4'|'5'|'6'))&&prefix.chars().nth(2)
                          .is_some_and(|ch|ch.is_ascii_digit()),
                2=>prefix=="02",_=>false
            };
            if !valid{continue;}
            let mut first=start+prefix_len;
            while first<chars.len()&&is_sep(chars[first]){first+=1;}
            for middle_length in [3,4]{
                let mid_end=first+middle_length;
                if mid_end>chars.len()||!chars[first..mid_end].iter().all(|c|c.is_ascii_digit()){
                    continue;
                }
                let mut last=mid_end;
                while last<chars.len()&&is_sep(chars[last]){last+=1;}
                let end=last+4;
                if end>chars.len()||!chars[last..end].iter().all(|c|c.is_ascii_digit())
                    ||end<chars.len()&&chars[end].is_ascii_digit(){continue;}
                return chars[start..end].iter().collect();
            }
        }
    }
    String::new()
}
fn operational(order:&Value,row:Option<&Value>,group_id:&str,
    kind:&str,title:String,stage:i64,field_name:&str)->Value{
    let base_id=format!("issue:{}:{}:recipient:{kind}",str_field(order,"id"),
        row.map(|r|str_field(r,"id")).unwrap_or("order"));
    let mut issue=json!({
        "issueId":if row.is_some(){base_id}else{format!("{base_id}:{group_id}")},
        "orderId":field(order,"id"),"groupId":group_id,
        "recipientId":row.map(|r|str_field(r,"id")).unwrap_or(""),
        "kind":kind,"title":title,
        "detail":if let Some(r)=row {
            format!("{} / {}",if str_field(r,"name").is_empty(){"수취인"}else{str_field(r,"name")},title)
        }else{title},
        "blockingStage":stage,"severity":"ACTION","resolution":"UNRESOLVED",
        "resolutionSource":"업무 검증","updatedAt":field(order,"updatedAt")
    });
    if let Some(r)=row{
        let _=set(&mut issue,"linkKey",
            json!(format!("{}:{field_name}",str_field(r,"id"))));
    }
    issue
}
fn active_shipments<'a>(state:&'a Value,group_id:&str)->Result<(usize,Vec<&'a Value>),String>{
    let groups=rows(field(field(state,"workflow"),"groups"));
    let gi=groups.iter().position(|g|str_field(g,"id")==group_id)
        .ok_or_else(||"현재 주문 묶음을 찾지 못했습니다.".to_string())?;
    let shipments=if has_value(field(&groups[gi],"deletedAt")){Vec::new()}
        else{rows(field(field(state,"workflow"),"shipments")).iter()
            .filter(|s|str_field(s,"groupId")==group_id&&!flag(s,"legacyArchived")
            &&!find_by_id(field(state,"orders"),str_field(s,"orderId"))
                .is_some_and(|o|has_value(field(o,"deletedAt"))))
            .collect()};
    if shipments.is_empty(){return Err("묶음의 배송 건이 없습니다.".into());}
    Ok((gi,shipments))
}
fn context<'a>(state:&'a Value,ship:&Value)->Result<(&'a Value,&'a Value),String>{
    let order=find_by_id(field(state,"orders"),str_field(ship,"orderId"))
        .ok_or(super::terminology::SHIPMENT_LINK_REQUIRED)?;
    let recipient=find_by_id(field(order,"recipients"),str_field(ship,"recipientId"))
        .ok_or(super::terminology::SHIPMENT_LINK_REQUIRED)?;
    Ok((order,recipient))
}
/// Copy-time billing evidence uses the same integer shipment totals as the
/// payment message. Resolve the account from the group's recipient subset.
pub(super) fn payment_copy_basis(state:&Value,group_id:&str)->Result<Value,String>{
    let (gi,ships)=w::bank_notice_shipments(state,group_id)?;
    if ships.is_empty(){return Ok(json!({"total":0,"account":null}));}
    let group=&state["workflow"]["groups"][gi];
    let (order,_)=context(state,ships[0])?;
    let total=ships.iter().map(|ship|{
        w::shipment_totals(state,str_field(ship,"id")).ok()
            .and_then(|amount|super::safe(field(&amount,"total")))
    }).collect::<Option<Vec<_>>>().and_then(super::checked_sum);
    let mut view=order.clone();
    let recipients=rows(field(order,"recipients")).iter().filter(|row|
        ships.iter().any(|ship|str_field(ship,"recipientId")==str_field(row,"id")))
        .cloned().collect::<Vec<_>>();
    set(&mut view,"recipients",json!(recipients))?;
    if let Some(mode)=group.get("accountMode").filter(|v|!v.is_null()){
        set(&mut view,"accountMode",mode.clone())?;
    }
    let account=w::party(state,&view).and_then(|client|w::account_for(state,group,&view,client));
    Ok(json!({"total":total,"account":account}))
}

fn account_identity(account:&Value)->Option<[&str;3]>{
    let keys=["bank","number","holder"].map(|key|str_field(account,key).trim());
    keys.iter().all(|s|!s.is_empty()).then_some(keys)
}

/// The allocation ledger additionally uses the registered account ID.
/// Do not retain an approval across different ledger identities.
pub(super) fn same_payment_account(a:&Value,b:&Value)->bool{
    field(a,"id")==field(b,"id") &&
        account_identity(a).zip(account_identity(b)).is_some_and(|(a,b)|a==b)
}

/// Older copy events contain the actual rendered message in the signature,
/// but no typed total. Only recover a unique, unambiguous default-format
/// total line; custom templates without a proven amount remain unknown.
fn legacy_copied_total(signature:&Value)->Option<i64>{
    let text=field(signature,"text").as_str()?;
    let mut totals=text.lines().filter_map(|line|{
        let tail=line.strip_prefix("합계 : ")?;
        let (amount,suffix)=tail.split_once("원 입니다. ")?;
        if !matches!(suffix,"(부가세 포함)"|"(부가세 별도)"|"(부가세 포함/별도)"|"(부가세 일부 포함)"){return None;}
        if amount.is_empty()||!amount.chars().all(|ch|ch.is_ascii_digit()||ch==','){return None;}
        let parsed=amount.replace(',',"").parse::<i64>().ok()?;
        let canonical=won(Some(parsed));
        if canonical.strip_suffix("원")!=Some(amount){return None;}
        super::safe(&json!(parsed))
    });
    let first=totals.next()?;
    totals.next().is_none().then_some(first)
}

fn copied_billing_changed(before:&Value,current:&Value)->bool{
    let signature=field(before,"signature").as_str()
        .and_then(|raw|serde_json::from_str::<Value>(raw).ok())
        .unwrap_or(Value::Null);
    let basis=field(before,"billing");
    let prior_total=if basis.is_object(){super::safe(field(basis,"total"))}
        else{legacy_copied_total(&signature)};
    let current_total=super::safe(field(current,"total"));
    let amount_changed=prior_total.zip(current_total).is_some_and(|(a,b)|a!=b);
    let prior_account=if basis.is_object(){field(basis,"account")}else{field(&signature,"account")};
    let account_changed=account_identity(prior_account).zip(account_identity(field(current,"account")))
        .is_some_and(|(a,b)|a!=b);
    amount_changed||account_changed
}

/// Only the most recent successful PAYMENT clipboard event counts. A request
/// copy, old matching event, stage rollback or generic dirty bit is not proof.
fn latest_payment_copy<'a>(state:&'a Value,group_id:&str)->Option<&'a Value>{
    rows(field(field(state,"workflow"),"events")).iter().rev().find(|e|
        str_field(e,"groupId")==group_id&&str_field(e,"action")=="메시지 복사"&&
        str_field(field(e,"after"),"type")=="PAYMENT")
}
fn payment_copy_changed(state:&Value,group_id:&str)->Result<bool,String>{
    let Some(event)=latest_payment_copy(state,group_id) else{return Ok(false);};
    Ok(copied_billing_changed(field(event,"after"),&payment_copy_basis(state,group_id)?))
}
pub(super) fn renotice_approval_basis(state:&Value,group_id:&str)->Result<Option<Value>,String>{
    let Some(event)=latest_payment_copy(state,group_id) else{return Ok(None);};
    if str_field(event,"id").is_empty() || !payment_copy_changed(state,group_id)?{return Ok(None);}
    let (gi,ships)=w::bank_notice_shipments(state,group_id)?;
    if ships.is_empty(){return Ok(None);}
    let group=&state["workflow"]["groups"][gi];
    let current=payment_copy_basis(state,group_id)?;
    let account=field(&current,"account");
    if super::safe(field(&current,"total")).is_none() || account_identity(account).is_none(){
        return Ok(None);
    }
    let mut amounts=serde_json::Map::new();
    for ship in ships{
        let sid=str_field(ship,"id");
        let total=w::shipment_totals(state,sid)?;
        let Some(amount)=super::safe(field(&total,"total"))else{return Ok(None);};
        amounts.insert(sid.to_owned(),json!(amount));
    }
    // A previous approval must not become valid again just because an
    // edited amount was later restored. Bind to the latest relevant edit,
    // not routine stage completion or the approval event itself.
    let last_edit=rows(field(field(state,"workflow"),"events")).iter().rev().find(|e|{
        let action=str_field(e,"action");
        let related=str_field(e,"groupId")==group_id ||
            rows(field(e,"shipmentIds")).iter().any(|id|id.as_str().is_some_and(|id|amounts.contains_key(id)));
        related && (["배송 건 운임 수정","묶음 입금 계좌 변경","묶음 해제","다시 묶기",
            "거래처 변경","부가세 설정 변경","발송지 변경","배송 건 제외"].contains(&action) ||
            (action=="확정 주문 수정" && ["quantity","unitPrice","product","addItem","removeItem","address"]
                .contains(&str_field(e,"reason"))))
    });
    Ok(Some(json!({"groupId":group_id,"dealerId":field(group,"dealerId"),
        "billingEditEventId":last_edit.map(|e|field(e,"id")).unwrap_or(&Value::Null),
        "copyEventId":field(event,"id"),"currentTotal":field(&current,"total"),
        "account":{"id":field(account,"id"),"bank":field(account,"bank"),
            "number":field(account,"number"),"holder":field(account,"holder")},
        "amounts":amounts})))
}
pub(super) fn renotice_approved(state:&Value,group_id:&str)->Result<bool,String>{
    let Some(basis)=renotice_approval_basis(state,group_id)? else{return Ok(false);};
    let last=rows(field(field(state,"workflow"),"events")).iter().rev().find(|e|
        str_field(e,"groupId")==group_id && ["재안내 사용자 승인","재안내 사용자 승인 취소"]
            .contains(&str_field(e,"action")));
    Ok(last.is_some_and(|e|str_field(e,"action")=="재안내 사용자 승인" &&
        field(e,"after")==&basis))
}
fn payment_renotice_required(state:&Value,group_id:&str)->Result<bool,String>{
    Ok(payment_copy_changed(state,group_id)? && !renotice_approved(state,group_id)?)
}

/// Formal stage completion remains separate from a clipboard copy. The
/// dirty flag alone is insufficient when all notice amounts and allocation
/// identities can be proven unchanged. Missing evidence stays conservative.
pub(super) fn notice_pending(state:&Value,group_id:&str)->Result<bool,String>{
    let (gi,ships)=w::bank_notice_shipments(state,group_id)?;
    let Some(first)=ships.first()else{return Ok(false);};
    let (order,_)=context(state,first)?;
    if super::sales_channel_decision::legacy_direct_payment(state,order){return Ok(false);}
    let group=&state["workflow"]["groups"][gi];
    if payment_renotice_required(state,group_id)?{return Ok(true);}
    let Some(notice)=rows(field(group,"notices")).last()else{
        return Ok(flag(group,"needsNotice"));
    };
    // Some pre-stageValidity notices have no explicit shipmentIds array.
    // Their frozen amounts map already identifies the exact billed shipments.
    // Never infer membership from the group total or current order alone.
    let Some(amounts)=field(notice,"amounts").as_object() else{return Ok(true);};
    if amounts.len()!=ships.len() || ships.iter().any(|ship|
        !amounts.contains_key(str_field(ship,"id"))){return Ok(true);}
    if let Some(ids)=notice.get("shipmentIds"){
        let Some(ids)=ids.as_array()else{return Ok(true);};
        if ids.len()!=ships.len()||ships.iter().any(|ship|
            !ids.iter().any(|id|id.as_str()==Some(str_field(ship,"id")))){
            return Ok(true);
        }
    }
    let basis=payment_copy_basis(state,group_id)?;
    if !same_payment_account(field(notice,"account"),field(&basis,"account")){
        return Ok(true);
    }
    for ship in ships{
        let sid=str_field(ship,"id");
        let total=w::shipment_totals(state,sid)?;
        if !super::safe(field(field(notice,"amounts"),sid)).zip(super::safe(field(&total,"total")))
            .is_some_and(|(a,b)|a==b){return Ok(true);}
    }
    let sum=amounts.values().map(super::safe).collect::<Option<Vec<_>>>().and_then(super::checked_sum);
    if !sum.zip(super::safe(field(notice,"total"))).is_some_and(|(a,b)|a==b){
        return Ok(true);
    }
    Ok(false)
}

/// A single order-scoped staff issue, derived from the same B2B decision
/// as the quote. No customer inquiry or provisional approval is offered.
pub(super) fn reception_directory_issue(state:&Value,order:&Value,group_id:&str)->Option<Value>{
    let retail=super::direct_shipment_policy::enabled(order);
    let client=if retail{w::party(state,order).unwrap_or(&Value::Null)}else{w::party(state,order)?};
    let decision=w::reception_sales_channel_decision(state,order,client);
    let status=str_field(&decision,"status");
    let candidates=rows(field(&decision,"candidates"));
    let businesses=candidates.iter().map(|row|str_field(row,"businessId"))
        .collect::<std::collections::BTreeSet<_>>();
    let mut choices=Vec::new();
    let (title,detail)=match status{
        "INVALID_SELECTION" if super::sales_channel_decision::selected_current_channel(state,order).is_some()=>{
            ("판매 경로 확인 필요","사용 중인 판매 경로와 연결 사업자를 확인하세요.".into())
        }
        "AMBIGUOUS"|"INVALID_SELECTION" if retail=>{
            // The source-card chooser owns retail selection. Do not offer
            // product-based business choices in the staff review panel.
            ("판매 경로 선택 필요","발주 원문 카드에서 이번 주문의 판매 경로를 선택해 주세요.".into())
        }
        "NO_CHANNEL" if retail=>("판매 경로 등록 필요",
            "사용할 수 있는 소매 판매 경로가 없습니다. 설정의 판매 경로 관리에서 등록해 주세요.".into()),
        "AMBIGUOUS"|"INVALID_SELECTION"=>{
            let settings=field(state,"settings");
            let by_business=businesses.len()>1;
            if by_business{
                for id in businesses{
                    let name=find_by_id(field(settings,"businessProfiles"),id)
                        .map(|b|str_field(b,"name")).unwrap_or("");
                    if name.is_empty(){continue;}
                    let mut matching=candidates.iter().filter(|row|str_field(row,"businessId")==id);
                    let only=matching.next().filter(|_|matching.next().is_none())
                        .map(|row|str_field(row,"salesChannelId"));
                    choices.push(json!({"businessId":id,"salesChannelId":only,"label":name}));
                }
            }else{
                for candidate in candidates{
                    let id=str_field(candidate,"salesChannelId");
                    let name=find_by_id(field(settings,"salesChannels"),id)
                        .map(|c|str_field(c,"name")).unwrap_or("");
                    if !name.is_empty(){choices.push(json!({"businessId":field(candidate,"businessId"),
                        "salesChannelId":id,"label":name}));}
                }
            }
            if status=="INVALID_SELECTION"{
                ("판매 경로 확인 필요",if by_business{
                    "기존 판매 경로 또는 사업자가 주문 상품의 등록 정보와 일치하지 않습니다. 이번 주문의 판매 사업자를 다시 선택해 주세요.".to_owned()
                }else{
                    "기존 판매 경로 또는 사업자가 주문 상품의 등록 정보와 일치하지 않습니다. 이번 주문을 처리할 판매 경로를 다시 선택해 주세요.".to_owned()
                })
            }else if by_business{
                ("판매 사업자 선택 필요","해당 상품을 여러 사업자가 취급하고 있습니다. 이번 주문의 판매 사업자를 선택해 주세요.".into())
            }else{
                ("판매 경로 선택 필요","해당 상품을 여러 판매 경로에서 취급하고 있습니다. 이번 주문을 처리할 판매 경로를 선택해 주세요.".into())
            }
        }
        "UNREGISTERED"=>{
            let names=rows(field(&decision,"missingProductIds")).iter().filter_map(Value::as_str)
                .map(|id|find_by_id(field(state,"products"),id)
                    .map(|p|str_field(p,"name")).filter(|name|!name.is_empty()).unwrap_or(id))
                .collect::<Vec<_>>().join(", ");
            ("판매 경로 등록 필요",format!("{names} 상품이 B2B 판매 경로에 등록되어 있지 않습니다. 상품 관리에서 해당 상품의 B2B 판매 경로를 등록해 주세요."))
        }
        "NO_COMMON_CHANNEL"=>("판매 경로 확인 필요","주문 상품을 함께 취급하는 B2B 판매 경로가 없습니다. 상품의 판매 경로 등록 정보를 확인해 주세요.".into()),
        "NO_CHANNEL"=>("B2B 판매 경로 등록 필요","사용할 수 있는 B2B 판매 경로가 없습니다. 설정의 판매 경로 관리에서 등록해 주세요.".into()),
        _=>return None,
    };
    let mut issue=operational(order,None,group_id,"SALES_DIRECTORY",title.into(),1,"salesChannelId");
    issue["detail"]=json!(detail);
    issue["internalReviewFirst"]=json!(true);
    issue["directoryChoices"]=json!(choices);
    Some(issue)
}

pub(super) fn workflow_issues(state:&Value,group_id:&str)->Result<Vec<Value>,String>{
    let (gi,shipments)=active_shipments(state,group_id)?;
    let group=&state["workflow"]["groups"][gi];
    let (order,_) = context(state,shipments[0])?;
    let recipient_ids=shipments.iter().map(|s|str_field(s,"recipientId"))
        .collect::<HashSet<_>>();
    let mut issues=super::issues::order_issues(order).into_iter()
        .filter(|i|!has_value(field(order,"confirmedAt"))
            ||str_field(i,"recipientId").is_empty()
            ||recipient_ids.contains(str_field(i,"recipientId")))
        .map(|mut issue|{
            let _=set(&mut issue,"groupId",json!(group_id));issue
        }).collect::<Vec<_>>();
    super::issues::retain_applicable_delivery_issues(state,order,&mut issues);
    // Historical reference validation still covers every original recipient.
    issues.extend(sale_issues(state,order,group_id));
    if let Some(issue)=reception_directory_issue(state,order,group_id){issues.push(issue);}
    // Sender fields are checked at Excel output, not at order confirmation.
    for ship in &shipments{
        let (shipment_order,row)=context(state,ship)?;
        for item in rows(field(row,"items")){
            let pid=str_field(item,"productId");
            let vid=str_field(item,"variantId");
            if pid.is_empty()||vid.is_empty()||has_value(field(order,"confirmedAt")){continue;}
            let valid=rows(field(state,"products")).iter().any(|p|
                str_field(p,"id")==pid&&super::catalog_membership::selectable_product(p)&&
                rows(field(p,"variants")).iter().any(|v|str_field(v,"id")==vid));
            if !valid&&!issues.iter().any(|i|
                str_field(i,"itemId")==str_field(item,"id")&&str_field(i,"kind")=="MODEL"){
                let mut issue=operational(order,Some(row),group_id,"MODEL",
                    "등록된 상품과 옵션을 확인하세요".into(),1,"product");
                set(&mut issue,"itemId",field(item,"id").clone())?;
                issues.push(issue);
            }
        }
        let party=w::party(state,shipment_order).unwrap_or(&Value::Null);
        match super::sales_channel_decision::current_shipment_terms(state,shipment_order,party,row){
            Ok(terms)=>{
                if rows(field(row,"items")).iter().any(|item|{
                    let origin=str_field(item,"origin");
                    if let Some((_,method,_))=terms.as_ref(){
                        !super::shipping::fulfillment_location_supported(state,origin,method)
                    }else{!["STORE","FACTORY"].contains(&origin)}
                }){
                    issues.push(operational(shipment_order,Some(row),group_id,"ORIGIN",
                        "발송지를 확인하세요".into(),1,"product"));
                }
                if terms.as_ref().is_some_and(|(_,method,_)|(method=="QUICK")!=flag(row,"quickDelivery")){
                    issues.push(operational(shipment_order,Some(row),group_id,"FREIGHT",
                        "판매 경로의 인계 방식과 배송 건을 확인하세요".into(),1,"freight"));
                }
            }
            Err(reason)=>{
                // Invalid current or frozen terms are not a legacy order.
                // Reuse the existing order-scoped directory blocker.
                if !issues.iter().any(|i|str_field(i,"kind")=="SALES_DIRECTORY"&&
                    str_field(i,"orderId")==str_field(shipment_order,"id")){
                    let mut issue=operational(shipment_order,None,group_id,"SALES_DIRECTORY",
                        "판매 경로 확인 필요".into(),1,"salesChannelId");
                    issue["detail"]=json!(reason);
                    issue["internalReviewFirst"]=json!(true);
                    issues.push(issue);
                }
            }
        }
        let shipment_fee=if let Some(client)=w::party(state,shipment_order){
            w::billable_fee_total(state,ship,row,shipment_order,client)
        }else{w::fee_total(ship,row,shipment_order)};
        let quick_missing=flag(row,"quickDelivery") && rows(field(row,"items")).iter().any(|item|
            super::manual_freight(row,str_field(item,"origin")).ok().flatten().is_none());
        if (shipment_fee.is_none() || quick_missing) &&
            !issues.iter().any(|i|str_field(i,"recipientId")==str_field(row,"id")&&
                has_value(field(i,"itemId"))&&str_field(i,"severity")=="ACTION"&&
                ["MODEL","MODEL_CHOICE","ALIAS_CONFLICT","QUANTITY_LINK",
                    "QUANTITY_INVALID"].contains(&str_field(i,"kind"))){
            issues.push(operational(order,Some(row),group_id,"FREIGHT",
                "배송 운임을 확인하세요".into(),2,"freight"));
        }
    }
    if str_field(order,"orderType")=="RETAIL"&&!super::sales_channel_decision::is_current_order(state,order){
        if !super::direct_shipment_policy::enabled(order){
            issues.retain(|i|!["PRICE","FREIGHT"].contains(&str_field(i,"kind")));
        }
        return Ok(issues);
    }
    let client=w::party(state,order).ok_or(super::terminology::SHIPMENT_LINK_REQUIRED)?;
    let account=w::account_for(state,group,order,client);
    let external_paid=w::external_payment_covered(state,group_id)?;
    if !external_paid&&account.is_none_or(|a|["bank","number","holder"].iter().any(|key|
        str_field(a,key).trim().is_empty())){
        issues.push(operational(order,None,group_id,"ACCOUNT",
            "입금 계좌를 등록 / 선택하세요".into(),3,"account"));
    }
    if !external_paid&&payment_copy_changed(state,group_id)?{
        let mut issue=operational(order,None,group_id,"NOTICE",
            "변경된 금액 / 계좌 재안내 필요".into(),3,"account");
        if let Some(basis)=renotice_approval_basis(state,group_id)?{
            let approved=renotice_approved(state,group_id)?;
            issue["approvalBasis"]=basis;
            issue["canApproveCurrent"]=json!(!approved);
            issue["canCancelCurrent"]=json!(approved);
            if approved{
                issue["severity"]=json!("INFO");
                issue["resolution"]=json!("USER_APPROVED");
                issue["detail"]=json!("변경된 금액 / 계좌 재안내 사용자 승인");
            }
        }
        issues.push(issue);
    }
    Ok(issues)
}
fn won(value:Option<i64>)->String{
    let Some(value)=value else{return "확인 필요".into()};
    let chars=value.to_string();
    let parts=chars.chars().rev().enumerate().map(|(i,ch)|
        if i>0&&i%3==0{format!(",{ch}")}else{ch.to_string()})
        .collect::<String>().chars().rev().collect::<String>();
    format!("{parts}원")
}
pub(super) fn stage_issues(state:&Value,group_id:&str,next:i64)->Result<Vec<String>,String>{
    let (_,ships)=active_shipments(state,group_id)?;
    let (first_order,_) = context(state,ships[0])?;
    // orderParty in TypeScript synthesizes the house client for a retail
    // order even if it has no dealer ID and no client snapshot.
    let retail_company=json!({"payment":"POSTPAID"});
    let client=w::party(state,first_order).or_else(||{
        (str_field(first_order,"orderType")=="RETAIL").then_some(&retail_company)
    }).ok_or(super::terminology::SHIPMENT_LINK_REQUIRED)?;
    let wf_issues=workflow_issues(state,group_id)?;
    let mut messages=Vec::new();
    let mut group_due=Some(0_i64);
    for issue in wf_issues {
        if str_field(&issue,"severity")!="ACTION"||
            field(&issue,"blockingStage").as_i64().unwrap_or(i64::MAX)>next {continue;}
        if ["DOCUMENT_UNASSIGNED","ANALYSIS_INCOMPLETE","SALES_DIRECTORY"].contains(&str_field(&issue,"kind")){
            messages.push(format!("발주서: {} — {}",str_field(&issue,"title"),str_field(&issue,"detail")));
            continue;
        }
        let ship=ships.iter().copied().find(|s|
            str_field(s,"recipientId")==str_field(&issue,"recipientId"))
            .unwrap_or(ships[0]);
        let (_,row)=context(state,ship)?;
        messages.push(format!("{}: {}",if str_field(row,"name").is_empty(){"수취인"}
            else{str_field(row,"name")},str_field(&issue,"title")));
    }
    if next==1 && !has_value(field(first_order,"confirmedAt")){
        let decision=w::reception_sales_channel_decision(state,first_order,client);
        match str_field(&decision,"status"){
            "AUTO"|"MANUAL" if field(first_order,"salesChannelId")!=field(&decision,"salesChannelId")
                ||field(first_order,"businessId")!=field(&decision,"businessId")=>{
                messages.push("판매 경로 또는 사업자 정보가 변경되었습니다. 최신 금액을 다시 계산해 주세요.".into());
            }
            "INCOMPLETE" if messages.is_empty()=>{
                messages.push("주문 상품을 확인한 뒤 판매 경로를 결정해 주세요.".into());
            }
            _ if super::direct_shipment_policy::enabled(first_order)
                &&!matches!(str_field(&decision,"status"),"AUTO"|"MANUAL")
                &&messages.is_empty()=>{
                messages.push("판매 경로를 선택한 뒤 주문을 확정하세요.".into());
            }
            _=>{}
        }
    }
    for ship in ships {
        let (order,row)=context(state,ship)?;
        let name=if str_field(row,"name").is_empty(){"수취인"}else{str_field(row,"name")};
        let prefix=format!("{name}: ");
        if next>=2 && flag(row,"quickDelivery") &&
            rows(field(row,"items")).iter().any(|item|
                super::manual_freight(row,str_field(item,"origin")).ok().flatten().is_none()){
            messages.push(format!("{prefix}퀵 배송 운임을 직접 입력하세요."));
        }
        if super::direct_shipment_policy::enabled(order) && next>=2 &&
            field(&w::shipment_totals(state,str_field(ship,"id"))?,"total").is_null(){
            messages.push(format!("{prefix}판매금액 / 운임 미확정"));
        }
        if str_field(order,"orderType")!="RETAIL"||super::sales_channel_decision::is_current_order(state,order){
            if next>=2&&field(&w::shipment_totals(state,str_field(ship,"id"))?,"total").is_null()
                &&messages.is_empty(){
                messages.push(format!("{prefix}청구액 미확정"));
            }
            if next>=3&&!super::workflow_stages::read(ship)[1]&&
                w::shipment_freight_code(order,row)!="020"{
                messages.push(format!("{prefix}운임 적용 필요"));
            }
            if next>=4{
                if !super::workflow_stages::read(ship)[2]{
                    messages.push(format!("{prefix}계좌 안내 완료 필요"));
                }
                let payer=w::party(state,order).unwrap_or(client);
                let current=super::sales_channel_decision::is_current_order(state,order);
                if super::sales_channel_decision::payment_method(state,order,payer)?=="PREPAID"&&
                    (current||!flag(ship,"legacyApproval")){
                    let due=w::payment_due(state,ship,order,payer)?;
                    group_due=match (group_due,due){
                        (Some(sum),Some(amount))=>sum.checked_add(amount),
                        _=>None,
                    };
                }
            }
        }
        for item in rows(field(row,"items")){
            let pid=str_field(item,"productId");
            if pid.is_empty(){continue;}
            let problem=sale_problem(historical_product(state,pid,str_field(item,"variantId")));
            if !problem.is_empty() && !sale_approved(state,row,item){
                messages.push(format!("{name}: {}",sale_issue_detail(str_field(item,"name"),problem)));
            }
        }
    }
    // Payment is requested from the dealer, not each delivery recipient.
    // Keep the same approval blocker: only the label and aggregation change.
    if group_due!=Some(0){
        let dealer=["displayName","name"].iter().map(|key|str_field(client,key).trim())
            .find(|name|!name.is_empty()).unwrap_or("거래처");
        messages.push(match group_due{
            Some(due)=>format!("{dealer} 입금 청구 {}",won(Some(due))),
            None=>format!("{dealer} 입금 청구액 확인 필요"),
        });
    }
    let mut seen=HashSet::new();
    Ok(messages.into_iter().filter(|m|seen.insert(m.clone())).collect())
}

#[cfg(test)]
mod freight_issue_tests {
    use super::*;

    #[test]
    fn approved_address_is_not_a_stage_blocker_but_missing_address_still_is(){
        let mut state=json!({
            "clients":[{"id":"c","name":"가상 거래처","payment":"POSTPAID"}],
            "orders":[{"id":"o","clientId":"c","orderType":"AGENCY","receptionVersion":1,
                "recipients":[{"id":"r","name":"가상 수취인","address":"가평군 문화로 120 #별관",
                    "phone":"02-1234-5678","items":[{"id":"i","name":"가상 상품",
                    "origin":"FACTORY","productId":"p","variantId":"v","quantity":1,
                    "quantityConfirmed":true,"unitPrice":1000}]}]}],
            "products":[{"id":"p","variants":[{"id":"v"}]}],
            "settings":{"accounts":[]},
            "workflow":{"groups":[{"id":"g","notices":[]}],"shipments":[{
                "id":"s","groupId":"g","orderId":"o","recipientId":"r","step":0,
                "charges":{"FACTORY":3000}}],"payments":[],"events":[]}
        });
        let issue=workflow_issues(&state,"g").unwrap().into_iter()
            .find(|i|i["kind"]=="ADDRESS").unwrap();
        assert!(stage_issues(&state,"g",1).unwrap().iter().any(|m|m.contains("주소에 # 또는 @ 문자가 있어 확인이 필요합니다.")));
        let approved=super::super::issues::issue_action(&json!({
            "action":"approve_current_information","order":state["orders"][0],
            "issueId":issue["issueId"],"recipientId":"r","approvalBasis":issue["approvalBasis"],
            "actor":"사용자","now":"2026-11-27T00:00:00Z"
        })).unwrap();
        state["orders"][0]=approved["order"].clone();
        for stage in 1..=4{
            assert!(!stage_issues(&state,"g",stage).unwrap().iter().any(|m|m.contains("주소에 # 또는 @ 문자가 있어 확인이 필요합니다.")));
        }
        state["orders"][0]["recipients"][0]["address"]=json!("");
        assert!(stage_issues(&state,"g",1).unwrap().iter().any(|m|m.contains("기본주소가 입력되지 않았습니다.")));
    }

    #[test]
    fn invalid_current_channel_does_not_blame_product_membership(){
        let state=json!({"settings":{"businessProfiles":[{"id":"b","active":true}],
            "salesChannels":[{"id":"chosen","businessId":"b","active":false,"policy":{"version":2}}]},
            "clients":[{"id":"c","payment":"POSTPAID"}]});
        let order=json!({"id":"o","orderType":"AGENCY","clientId":"c","salesChannelId":"chosen",
            "businessId":"b","recipients":[]});
        let issue=reception_directory_issue(&state,&order,"g").expect("invalid explicit channel");
        assert_eq!(issue["kind"],"SALES_DIRECTORY");
        assert_eq!(issue["detail"],"사용 중인 판매 경로와 연결 사업자를 확인하세요.");
        assert_eq!(issue["blockingStage"],1);
    }

    #[test]
    fn missing_prepaid_freight_is_a_structured_stage_two_issue(){
        let mut state=json!({
            "clients":[{
                "id":"c","name":"가상 거래처","address":"서울 주소",
                "phone":"02-1234-5678","payment":"PREPAID",
                "tier":"agency","shippingFeeExcluded":false,
                "overrides":{}
            }],
            "orders":[{
                "id":"o","clientId":"c","orderType":"AGENCY",
                "confirmedAt":"2026-11-25T08:00:00+09:00",
                "updatedAt":"2026-11-25T08:00:00+09:00",
                "freightCode":"010","recipients":[{
                    "id":"r","name":"가상 수취인",
                    "address":"서울특별시 중구 세종대로 1",
                    "items":[{"id":"i","name":"가상 상품","origin":"FACTORY","quantity":1,
                        "productId":"","variantId":""}]
                }]
            }],
            "products":[],
            "settings":{"accounts":[],"senderName":"반도스탠드",
                "senderAddress":"서울 주소","senderPhone":"02-1234-5678"},
            "workflow":{
                "groups":[{"id":"g","needsNotice":false,"notices":[]}],
                "shipments":[{
                    "id":"s","orderId":"o","recipientId":"r","groupId":"g",
                    "step":1,"charges":{"FACTORY":null},"transferred":false
                }],
                "payments":[],"confirmations":[],"events":[],"queue":[]
            }
        });
        // An unresolved product prevents freight calculation. Preserve the
        // existing root-cause-first issue policy, then verify the independent
        // missing freight issue once the product and quantity are resolved.
        let unresolved=workflow_issues(&state,"g").expect("workflow issues");
        assert!(unresolved.iter().any(|issue|str_field(issue,"kind")=="MODEL"));
        assert!(!unresolved.iter().any(|issue|str_field(issue,"kind")=="FREIGHT"));
        state["products"]=json!([{"id":"p","variants":[{"id":"v"}]}]);
        let item=&mut state["orders"][0]["recipients"][0]["items"][0];
        item["productId"]=json!("p");
        item["variantId"]=json!("v");
        item["unitPrice"]=json!(10000);
        item["quantityConfirmed"]=json!(true);
        state["settings"]["senderAddress"]=json!("");
        state["settings"]["senderPhone"]=json!("");
        state["clients"][0]["tier"]=json!("retail");
        for kind in ["AGENCY","DEALER"]{
            state["orders"][0]["orderType"]=json!(kind);
            assert!(!workflow_issues(&state,"g").unwrap().iter()
                .any(|issue|str_field(issue,"kind").starts_with("SENDER_")));
            assert!(!stage_issues(&state,"g",1).unwrap().iter()
                .any(|message|message.contains("송하인")||message.contains("반도스탠드")));
        }
        state["orders"][0]["orderType"]=json!("AGENCY");
        let issues=workflow_issues(&state,"g").expect("workflow issues");
        let freight=issues.iter().find(|issue|str_field(issue,"kind")=="FREIGHT")
            .expect("missing prepaid freight must be visible");
        assert_eq!(str_field(freight,"title"),"배송 운임을 확인하세요");
        assert_eq!(str_field(freight,"detail"),"가상 수취인 / 배송 운임을 확인하세요");
        assert_eq!(field(freight,"blockingStage").as_i64(),Some(2));
        assert_eq!(str_field(freight,"severity"),"ACTION");
        state["workflow"]["shipments"][0]["charges"]["FACTORY"]=json!(3000);
        assert!(!workflow_issues(&state,"g").unwrap().iter()
            .any(|issue|str_field(issue,"kind")=="FREIGHT"));
        state["workflow"]["shipments"][0]["charges"]["FACTORY"]=Value::Null;
        state["clients"][0]["shippingFeeExcluded"]=json!(true);
        assert!(!workflow_issues(&state,"g").unwrap().iter()
            .any(|issue|str_field(issue,"kind")=="FREIGHT"));
        assert!(state["workflow"]["shipments"][0]["charges"]["FACTORY"].is_null());
        state["clients"][0]["shippingFeeExcluded"]=json!(false);
        assert!(workflow_issues(&state,"g").unwrap().iter()
            .any(|issue|str_field(issue,"kind")=="FREIGHT"));
        state["orders"][0]["recipients"][0]["freightCode"]=json!("020");
        assert!(!workflow_issues(&state,"g").unwrap().iter()
            .any(|issue|str_field(issue,"kind")=="FREIGHT"));
    }
}

#[cfg(test)]
mod copied_payment_notice_tests{
    use super::*;

    #[test]
    fn copied_totals_preserve_both_mixed_vat_spellings(){
        for label in ["부가세 포함","부가세 별도","부가세 포함/별도","부가세 일부 포함"]{
            let line=format!("합계 : 12,345원 입니다. ({label})");
            let signature=json!({"text":line});
            assert_eq!(legacy_copied_total(&signature),Some(12345));
            let before=json!({"signature":signature.to_string()});
            assert!(!copied_billing_changed(&before,&json!({"total":12345})));
            assert!(copied_billing_changed(&before,&json!({"total":12346})));
            assert_eq!(legacy_copied_total(&json!({"text":format!("{line}\n{line}")})),None);
        }
    }
    #[test]
    fn sale_approval_requires_existing_catalog_and_is_item_scoped(){
        let mut state=json!({"products":[{"id":"p","saleStatus":"판매중지",
            "active":true,"variants":[{"id":"v"}]}]});
        let mut order=json!({"id":"o","recipients":[{"id":"r","name":"수취인",
            "items":[{"id":"i","name":"709","productId":"p","variantId":"v"},
                     {"id":"j","name":"709","productId":"p","variantId":"v"}]}]});
        let issues=sale_issues(&state,&order,"g");
        assert_eq!(issues.len(),2);
        assert_ne!(issues[0]["issueId"],issues[1]["issueId"]);
        let approved=super::super::issues::issue_action(&json!({
            "action":"approve_current_information","state":state,"order":order,
            "recipientId":"r","issueId":issues[0]["issueId"],"approvalBasis":issues[0]["approvalBasis"],
            "actor":"사용자","now":"2026-11-27T00:00:00Z"
        })).unwrap();
        order=approved["order"].clone();
        let row=&order["recipients"][0];
        assert!(sale_approved(&state,row,&row["items"][0]));
        assert!(!sale_approved(&state,row,&row["items"][1]));
        state["products"][0]["active"]=json!(false);
        assert!(!sale_approved(&state,row,&row["items"][0]));
        assert!(sale_issues(&state,&order,"g").iter().all(|i|i["canApproveCurrent"]!=true));
    }
    #[test]
    fn renotice_approval_keeps_formal_notice_and_copy_history_separate(){
        let account=json!({"id":"a","bank":"은행","number":"123","holder":"예금주"});
        let mut state=json!({
            "clients":[{"id":"c","name":"거래처","payment":"POSTPAID","preferredAccountId":"a"}],
            "orders":[{"id":"o","clientId":"c","orderType":"AGENCY","freightCode":"020","applyVat":false,
                "recipients":[{"id":"r","items":[{"id":"i","productId":"p","variantId":"v",
                    "quantity":1,"unitPrice":3000,"origin":"FACTORY"}]}]}],
            "products":[{"id":"p","variants":[{"id":"v"}]}],
            "settings":{"defaultAccountId":"a","accounts":[account]},
            "workflow":{"groups":[{"id":"g","dealerId":"c","needsNotice":true,"notices":[]}],
                "shipments":[{"id":"s","groupId":"g","orderId":"o","recipientId":"r","step":2}],
                "events":[{"id":"copy","groupId":"g","action":"메시지 복사",
                    "after":{"type":"PAYMENT","billing":{"total":1000,"account":account}}}],
                "payments":[],"confirmations":[]}
        });
        let copy=state["workflow"]["events"][0].clone();
        let basis=renotice_approval_basis(&state,"g").unwrap().unwrap();
        let approved=w::apply(&json!({"state":state,"action":"approve_renotice","groupId":"g",
            "approvalBasis":basis,"eventId":"approve","now":"2026-11-27T00:00:00Z","actor":"사용자"})).unwrap();
        state=approved["state"].clone();
        assert!(renotice_approved(&state,"g").unwrap());
        assert!(!payment_renotice_required(&state,"g").unwrap());
        assert!(notice_pending(&state,"g").unwrap());
        assert_eq!(state["workflow"]["events"][0],copy);
        assert!(state["workflow"]["confirmations"].as_array().unwrap().is_empty());
        let cancelled=w::apply(&json!({"state":state,"action":"cancel_renotice_approval","groupId":"g",
            "approvalBasis":basis,"eventId":"cancel","now":"2026-11-27T00:01:00Z","actor":"사용자"})).unwrap();
        assert!(!renotice_approved(&cancelled["state"],"g").unwrap());
        state["orders"][0]["recipients"][0]["items"][0]["unitPrice"]=json!(4000);
        assert!(!renotice_approved(&state,"g").unwrap());
    }
    #[test]
    fn only_verified_total_or_account_changes_trigger_notice(){
        let a=json!({"bank":"은행","number":"123","holder":"예금주"});
        let before=json!({"billing":{"total":30000,"account":a}});
        assert!(!copied_billing_changed(&before,&json!({"total":30000,"account":a})));
        assert!(copied_billing_changed(&before,&json!({"total":31000,"account":a})));
        assert!(copied_billing_changed(&before,&json!({"total":29000,"account":a})));
        assert!(!copied_billing_changed(&before,&json!({"total":null,"account":a})));
        assert!(copied_billing_changed(&before,&json!({"total":30000,
            "account":{"bank":"은행","number":"456","holder":"예금주"}})));
        assert!(!copied_billing_changed(&json!({}),&json!({"total":30000,"account":a})));
    }
    #[test]
    fn legacy_copy_total_is_recovered_only_from_unambiguous_rendered_total(){
        let old=json!({"signature":json!({"text":"운임 : 3,000원\n합계 : 30,000원 입니다. (부가세 포함)"}).to_string()});
        assert!(!copied_billing_changed(&old,&json!({"total":30000})));
        assert!(copied_billing_changed(&old,&json!({"total":31000})));
        let ambiguous=json!({"signature":json!({"text":"합계 : 30,000원 입니다. (부가세 포함)\n합계 : 31,000원 입니다. (부가세 별도)"}).to_string()});
        assert!(!copied_billing_changed(&ambiguous,&json!({"total":31000})));
    }
}
