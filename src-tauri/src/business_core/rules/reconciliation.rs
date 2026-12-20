//! Reconciliation port from src/workflow.ts. Mutations are pure JSON.
//! IDs and timestamps for newly emitted events are caller-supplied.
use serde_json::{json,Value};
use super::{field, find_by_id, flag, has_value, req, required_str, rows, set, str_field};
use super::{shipping,workflow_stages as stages};

// Order review freezes product prices, not a shipment's first freight approval.
// Only clearly owned AUTO/explicit-override freight with no later approval or
// previous freight confirmation is eligible for a passive master refresh.
fn pending_first_freight(order:&Value,ship:&Value,recipient:&Value)->bool {
    (has_value(field(order,"confirmedAt")) || flag(order,"pricesLocked"))
        && stages::read(ship)==[true,false,false,false]
        && !flag(ship,"transferred") && !flag(ship,"legacyArchived")
        && !has_value(field(ship,"confirmedFreightVersion"))
        && (str_field(ship,"chargeMode")=="AUTO" ||
            field(recipient,"shippingCharges").is_object())
}

// The same base-rate selection is used by reconciliation and the read-only
// board projection. Explicit zero is manual; null is automatic.
fn requote_charges(ship:&Value,recipient:&Value,reco:&Value,charges:&mut Value)
    ->Result<bool,String>{
    let overrides=field(recipient,"shippingCharges");
    let legacy_manual=str_field(ship,"chargeMode")!="AUTO" && !has_value(overrides);
    let mut manual=false;
    let mut origins=vec!["FACTORY","STORE"];
    for bundle in rows(field(reco,"bundles")){
        let id=str_field(bundle,"origin");
        if !id.is_empty()&&!origins.contains(&id){origins.push(id);}
    }
    for origin in origins {
        if !rows(field(recipient,"items")).iter().any(|i|str_field(i,"origin")==origin){
            continue;
        }
        let explicit=super::manual_freight(recipient,origin)?;
        let retained=if explicit.is_some(){explicit}
            else if legacy_manual{super::manual_amount(field(field(ship,"charges"),origin))?}
            else{None};
        let value=if let Some(value)=retained{
            manual=true;
            json!(value)
        }else{shipping::base_recommendation(reco,origin)};
        set(charges,origin,value)?;
    }
    Ok(manual)
}

/// Mutates an owned presentation snapshot only. No stages, events, order
/// prices, receipt snapshots or SQLite writes are performed by this read path.
pub fn refresh_pending_freight_preview(state:&mut Value)->Result<(),String>{
    let count=rows(field(field(state,"workflow"),"shipments")).len();
    for si in 0..count {
        let ship=&state["workflow"]["shipments"][si];
        let Some(order)=find_by_id(field(state,"orders"),str_field(ship,"orderId")) else{continue;};
        if has_value(field(order,"deletedAt")){continue;}
        let Some(group)=find_by_id(field(field(state,"workflow"),"groups"),str_field(ship,"groupId")) else{continue;};
        if has_value(field(group,"deletedAt")){continue;}
        let Some(recipient)=find_by_id(field(order,"recipients"),str_field(ship,"recipientId")) else{continue;};
        if !pending_first_freight(order,ship,recipient){continue;}
        let mut individual=order.clone();
        set(&mut individual,"recipients",json!([recipient]))?;
        let reco=shipping::recommend(&individual,state)?;
        let mut charges=field(ship,"charges").clone();
        if !charges.is_object(){charges=json!({});}
        let manual=requote_charges(ship,recipient,&reco,&mut charges)?;
        let ship=&mut state["workflow"]["shipments"][si];
        set(ship,"charges",charges)?;
        set(ship,"chargeMode",json!(if manual{"MANUAL"}else{"AUTO"}))?;
        set(ship,"freightVersion",field(&reco,"version").clone())?;
    }
    Ok(())
}

fn workflow_empty() -> Value {
    json!({"sources":[],"groups":[],"shipments":[],"payments":[],
        "queue":[],"events":[],"deliveries":[],"changeRequests":[]})
}
struct Audit<'a> {
    payload:&'a Value,
    position:usize,
    scoped_seed:Option<&'a str>,
}
impl Audit<'_> {
    fn emit(&mut self,state:&mut Value,action:&str,shipment_ids:&[String],
        group_id:&str,before:Option<Value>,after:Option<Value>,reason:Option<&str>,
        actor:&str) -> Result<(),String> {
        // The legacy full-reconcile wire contract still requires explicit
        // eventIds. Scoped employee edits allocate only the IDs they emit,
        // using a caller-provided unique seed, as other native audits do.
        let generated;
        let id=if let Some(seed)=self.scoped_seed{
            generated=format!("{seed}:reconcile:{}",self.position);
            generated.as_str()
        }else{
            rows(field(self.payload,"eventIds")).get(self.position)
                .and_then(Value::as_str).filter(|v|!v.trim().is_empty())
                .ok_or_else(||format!("재조정 이벤트 ID 누락 (index {})",self.position))?
        };
        self.position+=1;
        if find_by_id(field(field(state,"workflow"),"events"),id).is_some() {
            return Err("업무 이벤트 ID가 중복됩니다.".into());
        }
        let mut event=json!({"id":id,"at":required_str(self.payload,"now")?,
            "actor":actor,"action":action,"shipmentIds":shipment_ids,"groupId":group_id});
        if let Some(v)=before {set(&mut event,"before",v)?;}
        if let Some(v)=after {set(&mut event,"after",v)?;}
        if let Some(v)=reason {set(&mut event,"reason",json!(v))?;}
        state["workflow"]["events"].as_array_mut()
            .ok_or("업무 이벤트 목록 누락")?.push(event);
        Ok(())
    }
}
fn party<'a>(state:&'a Value,order:&'a Value)->Option<&'a Value> {
    if (has_value(field(order,"confirmedAt")) || flag(order,"pricesLocked") ||
        str_field(order,"orderType")=="RETAIL") &&
        has_value(field(order,"clientSnapshot")) {
        return Some(field(order,"clientSnapshot"));
    }
    find_by_id(field(state,"clients"),str_field(order,"clientId"))
        .or_else(||order.get("clientSnapshot"))
}
pub(super) fn company_client(state:&Value)->Value{
    let settings=field(state,"settings");
    if let Some(profile)=super::sender_profile::legacy_sender(settings){
        let sender=super::sender_profile::current_sender_snapshot(profile);
        return json!({"postcode":str_field(&sender,"postcode"),"id":"",
            "name":str_field(&sender,"name"),"address":str_field(&sender,"address"),
            "phone":str_field(&sender,"phone"),"mobile":str_field(&sender,"mobile"),
            "contact":"","tier":"retail","payment":"POSTPAID",
            "shippingFeeExcluded":false,"active":true,"identifiers":"","overrides":{}});
    }
    let name=super::sender_profile::legacy_company_sender_name(settings);
    json!({"postcode":str_field(settings,"senderPostcode"),"id":"",
        "name":name,
        "address":str_field(settings,"senderAddress"),
        "phone":str_field(settings,"senderPhone"),
        "mobile":str_field(settings,"senderMobile"),
        "contact":"","tier":"retail","payment":"POSTPAID",
        "shippingFeeExcluded":false,"active":true,"identifiers":"","overrides":{}})
}
/// Own-company order identity is separate from the dispatch sender.
pub(super) fn directory_company_party(state:&Value,order:&Value)->Option<Value>{
    let (business,_)=super::workflow::directory_context(state,order,&Value::Null)?;
    let business=business?;
    let mut party=company_client(state);
    for key in ["name","address","phone","mobile","postcode"]{
        party[key]=json!(str_field(business,key));
    }
    Some(party)
}
// src/explicit-sender.ts: recognize only a line that begins with the
// sender marker (after optional whitespace), followed by a colon.
fn explicit_sender_name(line:&str)->Option<String>{
    let line=line.trim_start();
    let rest=if let Some(after)=line.strip_prefix("보내는"){
        after.trim_start().strip_prefix("분")
            .or_else(||after.trim_start().strip_prefix("사람"))
    }else{
        line.strip_prefix("송하인명").or_else(||line.strip_prefix("송하인"))
    }?;
    let rest=rest.trim_start();
    let content=rest.strip_prefix(':').or_else(||rest.strip_prefix('：'))?;
    Some(content.trim().to_string())
}
// Match the first complete address label following the explicit sender line.
// Preserve the full remainder, not only a guessed first address line.
fn explicit_sender_address(text:&str)->String{
    for (idx,_) in text.char_indices(){
        let suffix=&text[idx..];
        for label in ["보내는곳","송하인주소","주소"]{
            let Some(after_label)=suffix.strip_prefix(label) else{continue};
            let after_label=after_label.trim_start();
            let Some(rest)=after_label.strip_prefix(':')
                .or_else(||after_label.strip_prefix('：')) else{continue};
            return rest.trim().lines().map(str::trim).collect::<Vec<_>>().join(" ");
        }
    }
    String::new()
}
// Legacy orders without a native analysis marker only. Never used by
// queue transfer or export; new analysis persists even a null review.
fn explicit_sender(raw:&str,base:&Value)->Option<Value>{
    let mut offset=0;
    for line in raw.split_inclusive('\n'){
        if let Some(name)=explicit_sender_name(line.trim_end_matches('\n').trim_end_matches('\r')){
            let relevant=&raw[offset..];
            let mut sender=base.clone();
            let map=sender.as_object_mut()?;
            map.insert("name".into(),json!(name));
            // Preserve historical fields on the base; never regenerate the retired invoice name.
            map.insert("address".into(),json!(explicit_sender_address(relevant)));
            map.insert("phone".into(),json!(super::workflow_issues::sender_phone(relevant)));
            map.insert("mobile".into(),json!(""));
            map.insert("postcode".into(),json!(""));
            return Some(sender);
        }
        offset+=line.len();
    }
    None
}
fn active_sender_review(order:&Value)->Option<&Value>{
    order.get("senderReview").filter(|review|
        review.is_object()&&review["released"]!=true&&
        review["sourceRaw"].as_str()==Some(field(order,"analysisRaw").as_str().unwrap_or_else(||str_field(order,"raw")))&&
        review["clientId"].as_str()==Some(str_field(order,"clientId"))&&
        review["orderType"].as_str()==Some(str_field(order,"orderType")))
}
fn independent_sender(base:&Value)->Value{
    let mut result=if base.is_object(){base.clone()}else{json!({})};
    for key in ["id","name","address","postcode","phone","mobile","contact","identifiers"]{
        result[key]=json!("");
    }
    if let Some(obj)=result.as_object_mut(){obj.remove("displayName");}
    result
}
fn selected_client_sender<'a>(order:&Value,base:&'a Value)->Option<&'a Value>{
    let list=base.get("dispatchSenders")?.as_array()?;
    let choice=field(order,"dispatchSenderChoice");
    let selected=if choice.is_null(){
        let [only]=list.as_slice()else{return None;};
        only
    }else{
        let id=str_field(choice,"id");
        if id.trim().is_empty(){return None;}
        let mut matching=list.iter().filter(|sender|str_field(sender,"id")==id);
        let sender=matching.next()?;
        if matching.next().is_some()||sender!=choice{return None;}
        sender
    };
    super::sender_profile::sender_complete(selected).then_some(selected)
}
const STALE_CLIENT_SENDER:&str="선택한 송하인 정보가 바뀌었습니다. 이 주문을 열고 송하인을 다시 선택하거나 이전 선택을 해제하세요.";
fn current_client_sender(order:&Value,base:&Value)->Result<Value,String>{
    use super::sender_profile::{current_sender_snapshot,export_sender_postcode,sender_complete};
    if let Some(review)=active_sender_review(order){
        let dispatch=&review["dispatch"];
        if dispatch["status"]=="ambiguous"{
            return Err("발주서에 송하인이 여러 명입니다. 사용할 송하인을 확인하세요.".into());
        }
        if dispatch["status"]=="explicit"{
            let group=dispatch["groupIndex"].as_u64().and_then(|i|review["groups"].get(i as usize))
                .filter(|g|g["origin"]=="explicitSender"&&g["sameDealer"]==dispatch["sameDealer"])
                .ok_or("발주서의 송하인 분석 근거를 다시 확인하세요.")?;
            let mut sender=group["fields"].clone();
            if !sender_complete(&sender){
                return Err("발주서에 명시된 송하인의 상호, 주소와 연락처를 확인하세요.".into());
            }
            // The entire explicit identity wins. Only an existing proof for
            // that same name/address and a nonconflicting code can follow it.
            for candidate in [selected_client_sender(order,base),Some(base)].into_iter().flatten(){
                let master=current_sender_snapshot(candidate);
                let code=export_sender_postcode(&master);
                if master["address"]==sender["address"]&&compatible_sender_identity(&master,&sender)
                    &&!code.is_empty()&&(str_field(&sender,"postcode").is_empty()||str_field(&sender,"postcode")==code){
                    sender["postcode"]=master["postcode"].clone();
                    sender["officialAddress"]=master["officialAddress"].clone();
                    break;
                }
            }
            return Ok(current_sender_snapshot(&sender));
        }
        // A legacy review without a dispatch decision doesn't prove which
        // classified sender is explicit; rerun the source-bound analysis.
        if dispatch.is_null()&&review["fields"].as_object().is_some_and(|f|!f.is_empty()){
            return Err("발주서의 송하인 분석을 다시 확인하세요.".into());
        }
    }
    if !field(order,"dispatchSenderChoice").is_null(){
        return selected_client_sender(order,base).map(current_sender_snapshot)
            .ok_or_else(||STALE_CLIENT_SENDER.to_owned());
    }
    match base.get("dispatchSenders"){
        Some(Value::Array(list)) if !list.is_empty()=>return selected_client_sender(order,base)
            .map(current_sender_snapshot).ok_or_else(||
                "이번 발주에 사용할 송하인을 선택하세요. 등록 정보가 변경되었다면 다시 선택하세요.".into()),
        Some(value) if !value.is_array()=>return Err("거래처의 등록 송하인 목록을 확인하세요.".into()),
        _=>{},
    }
    if !sender_complete(base){return Err("거래처의 상호, 기본 주소와 연락처를 확인하세요.".into());}
    Ok(current_sender_snapshot(base))
}
fn client_sender(order:&Value,base:&Value)->Option<Value>{
    if str_field(order,"orderType")!="AGENCY"{return None;}
    let list=base.get("dispatchSenders")?.as_array()?;
    // Historical display/export inference remains unchanged; first approval
    // independently validates any stale employee choice before using it.
    let selected=if let [only]=list.as_slice(){
        super::sender_profile::sender_complete(only).then_some(only)
    }else{selected_client_sender(order,base)};
    let Some(selected)=selected else{return Some(json!({}));};
    let mut identity=json!({});
    for key in ["id","name","postcode","address","phone","mobile"]{
        identity[key]=json!(str_field(selected,key));
    }
    Some(identity)
}

pub(super) fn validate_client_sender(state:&Value,order:&Value,base:&Value)->Result<(),String>{
    let current=super::sales_channel_decision::current_reception_policy(state,order,base)?;
    if let Some(policy)=current.as_ref(){
        if !matches!(policy.sender,Some(super::sales_channel_policy::SenderPolicy::RecognizedClient)){return Ok(());}
    }else if str_field(order,"orderType")!="AGENCY" ||
        (base.get("dispatchSenders").is_none() && field(order,"dispatchSenderChoice").is_null()){
        // A genuinely historical receipt retains its previous behavior.
        return Ok(());
    }
    let mut parcel=false;
    for row in rows(field(order,"recipients")){
        let uses_parcel=match super::sales_channel_decision::current_shipment_terms(state,order,base,row)?{
            Some((_,method,_))=>method=="PARCEL",
            None=>!flag(row,"quickDelivery"),
        };
        if uses_parcel && draft_delivery_sender(order,row).is_none() && str_field(row,"senderId").is_empty() && str_field(order,"senderId").is_empty(){parcel=true;}
    }
    if !parcel{return Ok(());}
    if current.is_some(){return current_client_sender(order,base).map(|_|());}
    if !field(order,"dispatchSenderChoice").is_null() && selected_client_sender(order,base).is_none(){
        return Err(STALE_CLIENT_SENDER.to_owned());
    }
    if rows(field(base,"dispatchSenders")).is_empty(){return Err("거래처에 대리발송 송하인을 등록하세요.".into());}
    if selected_client_sender(order,base).is_none(){
        return Err("이번 발주에 사용할 송하인을 선택하세요. 등록 정보가 변경되었다면 다시 선택하세요.".into());
    }
    Ok(())
}

pub(super) fn recognized_sender(order:&Value,base:&Value)->Option<Value>{
    if let Some(sender)=client_sender(order,base){
        // A manually selected identity is atomic. A single migrated sender
        // is still the default for the existing raw sender recognition path.
        if rows(field(base,"dispatchSenders")).len()!=1{return Some(sender);}
        return Some(recognized_with_default(order,&sender).unwrap_or(sender));
    }
    recognized_with_default(order,base)
}
fn recognized_with_default(order:&Value,base:&Value)->Option<Value>{
    // Presence of this key marks a new native analysis. Null/released
    // must never fall through to parsing a rejected label again.
    order.get("senderReview")?;
    let mut result=if base.is_object(){base.clone()}else{json!({})};
    let Some(review)=active_sender_review(order)else{return Some(result);};
    let dispatch=&review["dispatch"];
    let fields=if dispatch.is_object(){
        if dispatch["status"]=="ambiguous"{return Some(independent_sender(base));}
        let same=dispatch["sameDealer"]==true;
        if !same{result=independent_sender(base);}
        if dispatch["status"]=="registeredDealer"&&dispatch.get("groupIndex").is_none(){
            return Some(result);
        }
        let Some(group)=dispatch["groupIndex"].as_u64().and_then(|i|review["groups"].get(i as usize))
            else{return Some(independent_sender(base));};
        if group["sameDealer"]!=dispatch["sameDealer"]{return Some(independent_sender(base));}
        &group["fields"]
    }else{
        // Historical review records retain the previous compatibility
        // behavior until reanalysis installs a group-scoped contract.
        &review["fields"]
    };
    let present=|key:&str|!str_field(fields,key).trim().is_empty();
    for key in ["name","address","postcode","phone","mobile"]{
        if present(key){result[key]=field(fields,key).clone();}
    }
    if present("name"){
        if let Some(obj)=result.as_object_mut(){obj.remove("displayName");}
    }
    if present("address")&&!present("postcode")&&
        str_field(fields,"address")!=str_field(base,"address"){
        result["postcode"]=json!("");
    }
    // An order-specific contact replaces the dealer's default contact
    // group rather than combining an old number with a new sender.
    if present("phone")||present("mobile"){
        for key in ["phone","mobile"]{result[key]=json!(str_field(fields,key));}
    }
    Some(result)
}
// All callers share this projection. Only the historical pre-native
// order path may use the old source parser.
/// Resolve a registry reference as a whole identity, without mixing contact
/// details from another sender. Inactive entries remain in frozen history.
use super::sender_profile::registered_sender;

fn delivery_origins(row:&Value)->Vec<&str>{
    let mut origins=Vec::new();
    for item in rows(field(row,"items")){
        let origin=str_field(item,"origin");
        if !origin.is_empty()&&!origins.contains(&origin){origins.push(origin);}
    }
    let selected=str_field(row,"dispatchOrigin");
    if origins.is_empty()&&!selected.is_empty(){origins.push(selected);}
    origins
}

/// For unconfirmed v2 orders, the selected channel owns the parcel sender.
/// Empty is an unresolved sender, never permission to borrow legacy defaults.
fn current_draft_sender(state:&Value,order:&Value,row:&Value,base:&Value)->Option<Value>{
    if has_value(field(order,"confirmedAt"))||flag(order,"pricesLocked"){return None;}
    let channel=super::sales_channel_decision::selected_current_channel(state,order)?;
    let policy=match super::sales_channel_decision::current_reception_policy(state,order,base){
        Ok(Some(policy))=>policy,
        _=>return Some(json!({})),
    };
    if !policy.fulfillment_methods.has("PARCEL"){return Some(json!({}));}
    // Preserve existing explicit delivery/order overrides for parcel work.
    let explicit=[str_field(row,"senderId"),str_field(order,"senderId")].into_iter().find(|id|!id.is_empty());
    use super::sales_channel_policy::SenderPolicy;
    if let Some(id)=explicit{return Some(if policy.sender==Some(SenderPolicy::RecognizedClient){
        super::sender_profile::current_registered_sender(state,id)
    }else{registered_sender(state,id)});}
    Some(match policy.sender{
        Some(SenderPolicy::RegisteredSender)=>registered_sender(state,str_field(channel,"senderId")),
        // Current client-sender routing is PO, registered client sender, then
        // the client's own address. No stage switches to a different fallback.
        Some(SenderPolicy::RecognizedClient)=>current_client_sender(order,base).unwrap_or_else(|_|json!({})),
        _=>json!({}),
    })
}

/// AGENCY remains governed by its recognized/registered dealer sender,
/// except for a deliberate delivery-level registry selection.
// Use the same explicit row override for admission, preview and first freeze.
fn draft_delivery_sender<'a>(order:&Value,row:&'a Value)->Option<&'a Value>{
    if has_value(field(order,"confirmedAt")) || flag(order,"pricesLocked"){return None;}
    row.get("deliverySender").filter(|s|super::sender_profile::sender_complete(s))
}
fn configured_delivery_sender(state:&Value,order:&Value,row:&Value)->Option<Value>{
    let base=super::workflow::party(state,order).unwrap_or(&Value::Null);
    if let Some(sender)=draft_delivery_sender(order,row){
        return Some(super::sender_profile::current_sender_snapshot(sender));
    }
    if let Some(sender)=current_draft_sender(state,order,row,base){return Some(sender);}
    let explicit=str_field(row,"senderId");
    if !explicit.is_empty(){return Some(registered_sender(state,explicit));}
    if !matches!(str_field(order,"orderType"),"DEALER"|"RETAIL"){return None;}
    let explicit=str_field(order,"senderId");
    if !explicit.is_empty(){return Some(registered_sender(state,explicit));}
    directory_company_sender(state,order)
}

pub(super) fn delivery_sender_preview(state:&Value,order:&Value,row:&Value,_origin:&str)->Value{
    let sender=configured_delivery_sender(state,order,row)
        .unwrap_or_else(||sender_for_confirmation(state,order));
    let source=if row["deliverySender"].is_object(){"직접 입력"}
        else if !str_field(row,"senderId").is_empty()||!str_field(order,"senderId").is_empty(){"등록 송하인"}
        else if super::sales_channel_decision::selected_current_channel(state,order)
            .is_some_and(|c|c["policy"]["sender"]=="REGISTERED_SENDER"){"판매경로 지정"}
        else if active_sender_review(order).is_some_and(|v|v["dispatch"]["status"]=="explicit"){"발주원문 인식"}
        else if str_field(order,"orderType")=="AGENCY"{"거래처 정보"}else{"등록 송하인"};
    let mut result=json!({"source":source});
    for key in ["name","address","mobile","phone","postcode","officialAddress"]{
        result[key]=field(&sender,key).clone();
    }
    result
}

/// Only opt-in directory orders need the additional immutable map.
pub(super) fn delivery_sender_snapshots(state:&Value,order:&Value)->Option<Value>{
    // Current non-parcel receipts have no parcel sender to freeze.
    let party=super::workflow::party(state,order).unwrap_or(&Value::Null);
    if super::sales_channel_decision::current_reception_policy(state,order,party)
        .ok().flatten().is_some_and(|p|!p.fulfillment_methods.has("PARCEL")){
        return None;
    }
    // A mixed order may change a delivery's mode before transfer. Freeze
    // the existing parcel sender basis for each row at first confirmation;
    // it is not used as a quick sender or sent to a quick driver.
    let mut snapshots=serde_json::Map::new();
    let mut configured=false;
    for row in rows(field(order,"recipients")){
        let mut by_origin=serde_json::Map::new();
        for origin in delivery_origins(row){
            let sender=configured_delivery_sender(state,order,row);
            configured|=sender.is_some();
            by_origin.insert(origin.to_owned(),sender.unwrap_or_else(||sender_for_confirmation(state,order)));
        }
        snapshots.insert(str_field(row,"id").to_owned(),Value::Object(by_origin));
    }
    configured.then_some(Value::Object(snapshots))
}
fn frozen_delivery_sender(order:&Value,row:&Value,origin:&str)->Option<Value>{
    let snapshots=order.get("senderSnapshotsByRecipient").filter(|v|v.is_object())?;
    Some(field(field(snapshots,str_field(row,"id")),origin).as_object()
        .map(|v|Value::Object(v.clone())).unwrap_or_else(||json!({})))
}
pub(super) fn sender_for_recipient(state:&Value,order:&Value,row:&Value)->Value{
    let party=super::workflow::party(state,order).unwrap_or(&Value::Null);
    if super::sales_channel_decision::current_shipment_terms(state,order,party,row)
        .ok().flatten().is_some_and(|(_,method,_)|method!="PARCEL"){
        return json!({});
    }
    if let Some(origin)=delivery_origins(row).first(){
        if let Some(sender)=frozen_delivery_sender(order,row,origin){return sender;}
        if !has_value(field(order,"confirmedAt"))&&!has_value(field(order,"senderSnapshot")){
            if let Some(sender)=configured_delivery_sender(state,order,row){return sender;}
        }
    }
    sender_for(state,order)
}
pub(super) fn sender_for_delivery(state:&Value,order:&Value,shipment:&Value,row:&Value,origin:&str)->Value{
    frozen_delivery_sender(order,row,origin).unwrap_or_else(||sender_for_transfer(state,order,shipment))
}
pub(super) fn has_frozen_delivery_sender(order:&Value,row:&Value,origin:&str)->bool{
    order.get("senderSnapshotsByRecipient").is_none_or(|snapshots|
        field(field(snapshots,str_field(row,"id")),origin).is_object())
}

/// Only own-company dispatch uses the directory's default sender.
fn directory_company_sender(state:&Value,order:&Value)->Option<Value>{
    let explicit=str_field(order,"senderId");
    if !explicit.is_empty(){return Some(registered_sender(state,explicit));}
    let client=party(state,order).unwrap_or(&Value::Null);
    let (business,channel)=super::workflow::directory_context(state,order,client)?;
    let channel_sender=channel.filter(|c|business.is_some_and(|b|
        str_field(c,"businessId")==str_field(b,"id")))
        .map(|c|str_field(c,"senderId")).unwrap_or("");
    let business_sender=business.map(|b|str_field(b,"senderId")).unwrap_or("");
    let id=[channel_sender,business_sender].into_iter().find(|id|!id.is_empty()).unwrap_or("");
    Some(registered_sender(state,id))
}

fn resolve_sender(state:&Value,order:&Value,base:&Value,legacy:bool)->Value{
    if let Some(sender)=current_draft_sender(state,order,&Value::Null,base){return sender;}
    if ["DEALER","RETAIL"].contains(&str_field(order,"orderType")){
        return directory_company_sender(state,order).unwrap_or_else(||company_client(state));
    }
    if let Some(sender)=recognized_sender(order,base){return sender;}
    if legacy{
        let raw=field(order,"analysisRaw").as_str().unwrap_or_else(||str_field(order,"raw"));
        if let Some(sender)=explicit_sender(raw,base){return sender;}
    }
    base.clone()
}
pub(super) fn sender_for_confirmation(state:&Value,order:&Value)->Value{
    let base=super::workflow::party(state,order).unwrap_or(&Value::Null);
    resolve_sender(state,order,base,true)
}
pub(super) fn sender_for(state:&Value,order:&Value)->Value {
    if has_value(field(order,"senderSnapshot")){
        return field(order,"senderSnapshot").clone();
    }
    let base=order.get("clientSnapshot").filter(|c|!c.is_null())
        .or_else(||find_by_id(field(state,"clients"),str_field(order,"clientId")))
        .unwrap_or(&Value::Null);
    resolve_sender(state,order,base,true)
}
pub(super) fn sender_for_transfer(state:&Value,order:&Value,shipment:&Value)->Value{
    if has_value(field(order,"senderSnapshot")){return field(order,"senderSnapshot").clone();}
    // Older orders may have frozen sender information only on the shipment.
    if has_value(field(shipment,"sender")){return field(shipment,"sender").clone();}
    let base=super::workflow::party(state,order).unwrap_or(&Value::Null);
    resolve_sender(state,order,base,false)
}
fn sender_value_present(value:&Value,key:&str)->bool{
    !str_field(value,key).trim().is_empty()
}
use super::sender_profile::sender_complete;
fn compatible_sender_identity(a:&Value,b:&Value)->bool{
    ["id","name"].iter().all(|key|!sender_value_present(a,key)||
        !sender_value_present(b,key)||str_field(a,key).trim()==str_field(b,key).trim())
}
fn complete_sender_fields(frozen:&Value,source:&Value)->Value{
    if !compatible_sender_identity(frozen,source){return frozen.clone();}
    let mut result=if frozen.is_object(){frozen.clone()}else{json!({})};
    let present=sender_value_present;
    if !present(&result,"name")&&present(source,"name"){result["name"]=source["name"].clone();}
    // Address and postcode are one dependent group. A postcode from a
    // different address is never a valid completion of the frozen address.
    if !present(&result,"address")&&present(source,"address")&&
        (!present(&result,"postcode")||
            (present(source,"postcode")&&str_field(&result,"postcode")==str_field(source,"postcode"))){
        result["address"]=source["address"].clone();
    }
    if !present(&result,"postcode")&&present(source,"postcode")&&
        present(&result,"address")&&str_field(&result,"address").trim()==str_field(source,"address").trim(){
        result["postcode"]=source["postcode"].clone();
    }
    if !present(&result,"phone")&&!present(&result,"mobile"){
        for key in ["phone","mobile"]{
            if present(source,key){result[key]=field(source,key).clone();}
        }
    }
    result
}
/// Excel output never parses the order text or chooses a different owner.
pub fn sender_for_export(state:&Value,order:&Value,frozen:&Value)->Value{
    if sender_complete(frozen)||order.get("senderSnapshotsByRecipient").is_some(){return frozen.clone();}
    let kind=str_field(order,"orderType");
    // Frozen order evidence precedes a mutable live review or master record.
    let confirmed=order.pointer("/confirmationSnapshot/data").filter(|v|v.is_object()).unwrap_or(order);
    let snapshot=order.get("senderSnapshot").filter(|v|v.is_object())
        .or_else(||confirmed.get("senderSnapshot").filter(|v|v.is_object()));
    let mut result=frozen.clone();
    if let Some(snapshot)=snapshot{
        result=complete_sender_fields(&result,snapshot);
    }
    if sender_complete(&result){return result;}
    // Current frozen evidence must not borrow mutable legacy defaults.
    if super::sales_channel_decision::is_current_order(state,order){return result;}
    let source=match kind{
        "DEALER"|"RETAIL"=>{
            if super::workflow::directory_context(state,confirmed,&Value::Null).is_some(){
                if snapshot.is_some(){return result;}
                directory_company_sender(state,confirmed).unwrap_or_else(||json!({}))
            }else{company_client(state)}
        },
        "AGENCY"=>{
            let id=str_field(confirmed,"clientId");
            let Some(client)=find_by_id(field(state,"clients"),id)
                .filter(|client|!id.is_empty()&&!has_value(field(client,"deletedAt")))
                else{return result;};
            // Only a source-bound dealer decision, explicit release, or
            // a matching frozen dealer identity authorizes master completion.
            let known=match confirmed.get("senderReview"){
                Some(r) if r.is_null()=>true,
                Some(r) if r["released"]==true=>
                    r["sourceRaw"].as_str()==Some(field(confirmed,"analysisRaw").as_str().unwrap_or_else(||str_field(confirmed,"raw")))&&
                    r["clientId"].as_str()==Some(id)&&r["orderType"]=="AGENCY",
                Some(_)=>active_sender_review(confirmed).is_some_and(|r|r["dispatch"]["sameDealer"]==true),
                None=>sender_value_present(&result,"name")&&
                    str_field(&result,"name").trim()==str_field(client,"name").trim()&&
                    compatible_sender_identity(&result,client),
            };
            if !known{return result;}
            if !compatible_sender_identity(&result,client){return result;}
            // An old dealer-only queue may retain a postcode without its
            // address. Complete the missing address from the same dealer,
            // but never export that unpaired postcode with the new address.
            // Native reviews and frozen order sender evidence remain intact.
            if confirmed.get("senderReview").is_none()&&snapshot.is_none()&&
                !sender_value_present(&result,"address")&&sender_value_present(&result,"postcode")&&
                sender_value_present(client,"address")&&!sender_value_present(client,"postcode"){
                result["postcode"]=json!("");
            }
            client.clone()
        },
        _=>return result,
    };
    complete_sender_fields(&result,&source)
}
fn signature(order:&Value,recipient:&Value,sender:&Value)->String {
    let sender_data=json!([field(sender,"name"),field(sender,"displayName"),
        field(sender,"address"),field(sender,"phone"),field(sender,"mobile"),
        field(sender,"payment")]);
    let mut recipient_data=vec![field(recipient,"name").clone(),field(recipient,"address").clone(),
        field(recipient,"addressStatus").clone(),field(recipient,"phone").clone(),
        field(recipient,"mobile").clone(),field(recipient,"note").clone()];
    // Keep existing signatures byte-identical for ordinary orders. When a
    // remote charge or employee override changes the bill, invalidate the old
    // workflow selection and payment notice just like any other freight edit.
    let remote=super::remote_delivery::resolve_recipient(recipient).ok();
    let selected=remote.as_ref().is_some_and(|v|flag(v,"checked"));
    let manual=remote.as_ref().is_some_and(|v|flag(v,"manual"));
    if selected || manual {recipient_data.push(json!(selected));}
    let recipient_data=json!(recipient_data);
    let items=rows(field(recipient,"items")).iter().map(|i|json!([
        field(i,"id"),field(i,"productId"),field(i,"variantId"),field(i,"color"),
        field(i,"quantity"),field(i,"quantityConfirmed"),field(i,"unitPrice"),
        field(i,"origin"),field(i,"issues")
    ])).collect::<Vec<_>>();
    // Explicit key order is significant: TS stores JSON.stringify output.
    format!("{{\"dealer\":{},\"sender\":{},\"recipient\":{},\"items\":{}}}",
        field(order,"clientId"),sender_data,recipient_data,json!(items))
}
/// Preserve the old signature only for the exact former generated-name
/// representation of otherwise identical data. Frozen snapshots stay intact.
fn compatible_info_signature(order:&Value,recipient:&Value,sender:&Value,old:&str)->String{
    let current=signature(order,recipient,sender);
    if old==current || has_value(field(order,"senderSnapshot")) || old.is_empty(){
        return current;
    }
    let explicit=if order.get("senderReview").is_some(){
        active_sender_review(order).is_some_and(|r|
            r["dispatch"]["status"]=="explicit"||
            (r["dispatch"].is_null()&&sender_value_present(&r["fields"],"name")))
    }else{
        let raw=field(order,"analysisRaw").as_str().unwrap_or_else(||str_field(order,"raw"));
        raw.lines().any(|line|explicit_sender_name(line).is_some())
    };
    if ["DEALER","RETAIL"].contains(&str_field(order,"orderType")) || explicit{
        let mut legacy=sender.clone();
        if let Some(map)=legacy.as_object_mut(){
            map.insert("displayName".into(),field(sender,"name").clone());
            if signature(order,recipient,&legacy)==old{return old.to_owned();}
        }
    }
    current
}
/// Separate order-review identity from financial values and non-identity
/// contact corrections. Unknown legacy signatures retain the old safe path.
fn review_basis(raw:&str,ignore_price:bool)->Option<Value>{
    let mut value:Value=serde_json::from_str(raw).ok()?;
    let recipient=value.get_mut("recipient")?.as_array_mut()?;
    if !(6..=7).contains(&recipient.len()){return None;}
    for index in [3,4,5]{recipient[index]=Value::Null;}
    // Explicit false and the ordinary absent remote marker are equivalent.
    if recipient.len()==7&&recipient[6]==Value::Bool(false){recipient.pop();}
    let items=value.get_mut("items")?.as_array_mut()?;
    for item in items{
        let values=item.as_array_mut()?;
        if values.len()!=9{return None;}
        if ignore_price{values[6]=Value::Null;}
    }
    Some(value)
}
fn same_review_basis(before:&str,after:&str,ignore_price:bool)->bool{
    review_basis(before,ignore_price).zip(review_basis(after,ignore_price))
        .is_some_and(|(old,new)|old==new)
}

/// Compare historical billing evidence with actual per-shipment totals.
/// Keep the existing serialized signature format for old databases and
/// export audit compatibility; only use a proven matching notice to ignore
/// differences in tax/price representation.
fn same_billing_effect(state:&Value,index:usize,old:&str,new:&str)->Result<bool,String>{
    let (Ok(mut previous),Ok(mut current))=(
        serde_json::from_str::<Value>(old),serde_json::from_str::<Value>(new)
    )else{return Ok(false);};
    if field(&previous,"account")!=field(&current,"account"){return Ok(false);}
    let before=str_field(&previous,"info");
    let after=str_field(&current,"info");
    if same_review_basis(before,after,false){
        previous["info"]=Value::Null;
        current["info"]=Value::Null;
        if previous==current{return Ok(true);}
    }
    let ship=&state["workflow"]["shipments"][index];
    let order=find_by_id(field(state,"orders"),str_field(ship,"orderId"))
        .ok_or("배송 건의 발주서를 찾을 수 없습니다.")?;
    // A bank notice for another shipment cannot revoke account-free proof.
    if super::workflow::external_payment_for(state,ship,order)?{return Ok(true);}
    let group=find_by_id(field(&state["workflow"],"groups"),str_field(ship,"groupId"))
        .ok_or("현재 주문 묶음을 찾지 못했습니다.")?;
    let Some(notice)=rows(field(group,"notices")).last()else{return Ok(false);};
    let sid=str_field(ship,"id");
    if !rows(field(notice,"shipmentIds")).iter().any(|id|id.as_str()==Some(sid)){
        return Ok(false);
    }
    let account=field(notice,"account");
    let notice_key=json!([field(account,"id"),str_field(account,"bank").trim(),
        str_field(account,"number").trim(),str_field(account,"holder").trim()]);
    let encoded=serde_json::to_string(&notice_key).map_err(|e|e.to_string())?;
    if str_field(&current,"account")!=encoded{return Ok(false);}
    let actual=super::workflow::shipment_totals(state,sid)?;
    Ok(super::safe(field(field(notice,"amounts"),sid))
        .zip(super::safe(field(&actual,"total"))).is_some_and(|(a,b)|a==b))
}

/// Physical delivery inputs are independent of recipient name, contact,
/// sender metadata and unit price. Unknown history must recheck freight.
fn freight_review_basis(raw:&str)->Option<Value>{
    let info:Value=serde_json::from_str(raw).ok()?;
    let recipient=field(&info,"recipient").as_array()?;
    if !(6..=7).contains(&recipient.len()){return None;}
    let items=field(&info,"items").as_array()?;
    let mut physical=Vec::new();
    for item in items{
        let values=item.as_array()?;
        if values.len()!=9{return None;}
        physical.push(json!([values[1],values[2],values[3],values[4],values[7]]));
    }
    Some(json!([field(&info,"dealer"),recipient[1],
        recipient.get(6).and_then(Value::as_bool).unwrap_or(false),physical]))
}
fn same_freight_review_basis(before:&str,after:&str)->bool{
    freight_review_basis(before).zip(freight_review_basis(after))
        .is_some_and(|(old,new)|old==new)
}

fn downgrade(state:&mut Value,audit:&mut Audit<'_>,index:usize,to:i64,reason:&str,
    preserve_financial:bool,invalidate_freight:bool)->Result<(),String> {
    let ship=state["workflow"]["shipments"][index].clone();
    let old=stages::read(&ship);
    let before=old.iter().rposition(|done|*done).map_or(0,|i|i as i64+1);
    let mut next=old;
    if to==0{next[0]=false;}
    if invalidate_freight{next[1]=false;}
    if !preserve_financial || to>=2{next[2]=false;next[3]=false;}
    if next==old{return Ok(());}
    let ship_id=str_field(&ship,"id").to_string();
    let group_id=str_field(&ship,"groupId").to_string();
    stages::write(&mut state["workflow"]["shipments"][index],next)?;
    let to=stages::prefix(next);
    if (old[3]&&!next[3])||(old[2]&&!next[2]) {
        let confirmed=rows(field(&state["workflow"],"confirmations")).iter()
            .filter(|c|rows(field(c,"shipmentIds")).iter()
                .any(|id|id.as_str()==Some(&ship_id)))
            .filter(|c|!rows(field(&state["workflow"],"events")).iter().any(|e|
                str_field(e,"action")=="입금 승인 재확인 필요" &&
                field(e,"before")==field(c,"id") &&
                rows(field(e,"shipmentIds")).iter()
                    .any(|id|id.as_str()==Some(&ship_id))))
            .map(|c|field(c,"id").clone()).collect::<Vec<_>>();
        for id in confirmed {
            audit.emit(state,"입금 승인 재확인 필요",&[ship_id.clone()],
                &group_id,Some(id),None,Some(reason),"시스템")?;
        }
    }
    if !field(&state["workflow"]["shipments"][index],"rechecks").is_array(){
        set(&mut state["workflow"]["shipments"][index],"rechecks",json!([]))?;
    }
    state["workflow"]["shipments"][index]["rechecks"].as_array_mut()
        .ok_or("재검증 이력 오류")?.push(json!({
            "at":required_str(audit.payload,"now")?,"reason":reason,
            "fromStage":before,"toStage":to
        }));
    if !next[3]{
        set(&mut state["workflow"]["shipments"][index],"legacyApproval",json!(false))?;
    }
    if old[2]&&!next[2] {
        let gi=rows(field(&state["workflow"],"groups")).iter()
            .position(|g|str_field(g,"id")==group_id)
            .ok_or("현재 주문 묶음을 찾지 못했습니다.")?;
        set(&mut state["workflow"]["groups"][gi],"needsNotice",json!(true))?;
    }
    audit.emit(state,"재검증 필요",&[ship_id],&group_id,
        Some(json!(before)),Some(json!(to)),Some(reason),"시스템")
}

/// A group re-notice invalidates financial approval even if its numeric
/// compatibility step is lower due to an independent review.
pub(super) fn invalidate_notice_approvals(state:&mut Value,payload:&Value,ships:&[usize])->Result<(),String>{
    let seed=format!("{}:notice",required_str(payload,"eventId")?);
    let mut audit=Audit{payload,position:0,scoped_seed:Some(&seed)};
    for &si in ships{downgrade(state,&mut audit,si,2,"청구 / 계좌 재안내",false,false)?;}
    Ok(())
}

/// Preserve downstream approvals only when the immutable group notice,
/// shipment allocation amount, payer and account still match. Unknown
/// legacy history or insufficient payment must take the conservative path.
pub(super) fn proven_financial_preservation(state:&Value,index:usize)->Result<bool,String>{
    let ship=&state["workflow"]["shipments"][index];
    let gid=str_field(ship,"groupId");
    let group=find_by_id(field(&state["workflow"],"groups"),gid)
        .ok_or("현재 주문 묶음을 찾지 못했습니다.")?;
    let order=find_by_id(field(state,"orders"),str_field(ship,"orderId"))
        .ok_or("배송 건의 발주서를 찾을 수 없습니다.")?;
    if !super::workflow::external_payment_for(state,ship,order)?&&
        (rows(field(group,"notices")).is_empty()||
            super::workflow_issues::notice_pending(state,gid)?){return Ok(false);}
    let old=serde_json::from_str::<Value>(str_field(ship,"billingSignature")).ok();
    let Some(old)=old else{return Ok(false);};
    let old_info=serde_json::from_str::<Value>(str_field(&old,"info")).ok();
    let Some(old_info)=old_info else{return Ok(false);};
    if str_field(&old_info,"dealer")!=str_field(order,"clientId"){return Ok(false);}
    let client=party(state,order).ok_or("거래처 정보를 확인하세요.")?;
    let new=billing(state,index)?;
    if !same_billing_effect(state,index,str_field(ship,"billingSignature"),&new)?{return Ok(false);}
    let payment=super::sales_channel_decision::payment_method(state,order,client)?;
    if stages::read(ship)[3] && payment=="PREPAID" &&
        super::workflow::payment_due(state,ship,order,client)?!=Some(0){return Ok(false);}
    // An unknown payment policy is not sufficient approval evidence.
    Ok(matches!(payment,"PREPAID"|"POSTPAID"))
}

pub(super) fn billing(state:&Value,index:usize)->Result<String,String> {
    let ship=&state["workflow"]["shipments"][index];
    let group_id=str_field(ship,"groupId");
    let group=find_by_id(field(&state["workflow"],"groups"),group_id)
        .ok_or("현재 주문 묶음을 찾지 못했습니다.")?;
    let order=find_by_id(field(state,"orders"),str_field(ship,"orderId"))
        .ok_or("배송 건의 발주서 / 수취인 / 거래처 연결을 확인하세요.")?;
    let recipient=find_by_id(field(order,"recipients"),str_field(ship,"recipientId"))
        .ok_or("배송 건의 발주서 / 수취인 / 거래처 연결을 확인하세요.")?;
    let client=party(state,order).ok_or("거래처 정보를 확인하세요.")?;
    let account=if super::workflow::external_payment_for(state,ship,order)?{None}
        else{super::workflow::account_for(state,group,order,client)};
    let account_key=if let Some(a)=account {
        serde_json::to_string(&json!([field(a,"id"),
            str_field(a,"bank").trim(),str_field(a,"number").trim(),
            str_field(a,"holder").trim()])).map_err(|e|e.to_string())?
    } else {String::new()};
    let vat=super::pricing::vat_applies(order,recipient);
    let collect=if has_value(field(recipient,"freightCode")) {
        str_field(recipient,"freightCode")=="020"
    } else {str_field(order,"freightCode")=="020"};
    let str_json=|s:&str|serde_json::to_string(s).unwrap_or_else(|_|"null".to_string());
    let suffix=if collect {",\"collect\":true"} else {""};
    let rate=super::pricing::vat_rate(recipient)?;
    let rate_suffix=if vat && rate!=1000{format!(",\"vatRateBps\":{rate}")}else{String::new()};
    Ok(format!("{{\"info\":{},\"fees\":{},\"vat\":{},\"account\":{}{suffix}{rate_suffix}}}",
        field(ship,"infoSignature"),field(ship,"charges"),vat,str_json(&account_key)))
}
pub(super) fn reconcile(payload:&Value)->Result<Value,String> {
    reconcile_inner(payload,None,None)
}

/// Scope an existing employee shipment edit to its source order, including
/// all split groups and recipients. Group/source ownership remains checked
/// by the unchanged global workflow and SQLite validations at commit time.
/// Do not use this route for draft insertion or workflow progression.
pub(super) fn reconcile_shipment(payload:&Value)->Result<Value,String>{
    if payload.get("draft").is_some(){
        return Err("배송 건 재검증에서는 새 발주서를 확정할 수 없습니다.".into());
    }
    let state=req(payload,"state")?;
    let shipment_id=required_str(payload,"shipmentId")?;
    let group_id=required_str(payload,"groupId")?;
    let seed=required_str(payload,"eventSeed")?;
    if shipment_id.trim().is_empty() || group_id.trim().is_empty() ||
        seed.trim().is_empty(){
        return Err("배송 건 재검증 ID가 누락되었습니다.".into());
    }
    let ship=find_by_id(field(field(state,"workflow"),"shipments"),shipment_id)
        .ok_or("수정할 배송 건을 확인하세요.")?;
    if flag(ship,"transferred") || flag(ship,"legacyArchived") ||
        str_field(ship,"groupId")!=group_id{
        return Err("현재 묶음의 수정 가능한 배송 건을 확인하세요.".into());
    }
    let order_id=str_field(ship,"orderId");
    let order=find_by_id(field(state,"orders"),order_id)
        .ok_or("배송 건의 발주서를 찾을 수 없습니다.")?;
    if order_id.is_empty() || has_value(field(order,"deletedAt")) ||
        !rows(field(order,"recipients")).iter().any(|row|
            str_field(row,"id")==str_field(ship,"recipientId")){
        return Err("배송 건의 발주서 / 수취인 연결을 확인하세요.".into());
    }
    reconcile_inner(payload,Some(order_id),Some(seed))
}

fn reconcile_inner(payload:&Value,order_scope:Option<&str>,scoped_seed:Option<&str>)
    ->Result<Value,String>{
    let input=req(payload,"state")?;
    let mut state=input.clone();
    let mut audit=Audit{payload,position:0,scoped_seed};
    // Re-evaluate after all recipient/freight updates, not halfway through
    // a change that could transiently miscalculate the group bill.
    let mut pending_rechecks=std::collections::BTreeMap::<usize,(i64,bool,&'static str)>::new();
    if let Some(draft)=payload.get("draft").filter(|d|d.is_object() &&
        !has_value(field(d,"deletedAt")) &&
        (!str_field(d,"clientId").is_empty() || str_field(d,"orderType")=="RETAIL") &&
        (find_by_id(field(&state,"clients"),str_field(d,"clientId")).is_some() ||
            has_value(field(d,"clientSnapshot")))) {
        let id=str_field(draft,"id");
        if let Some(i)=rows(field(&state,"orders")).iter()
            .position(|o|str_field(o,"id")==id) {
            state["orders"][i]=draft.clone();
        } else {
            state["orders"].as_array_mut().ok_or("주문 목록 누락")?.push(draft.clone());
        }
    }
    if !field(&state,"workflow").is_object() {
        set(&mut state,"workflow",workflow_empty())?;
    }
    if !field(&state["workflow"],"confirmations").is_array() {
        set(&mut state["workflow"],"confirmations",json!([]))?;
    }
    let order_count=rows(field(&state,"orders")).len();
    for oi in 0..order_count {
        let mut order=state["orders"][oi].clone();
        let order_id=str_field(&order,"id").to_string();
        if order_scope.is_some_and(|id|id!=order_id.as_str()){continue;}
        let dealer_id=str_field(&order,"clientId").to_string();
        if has_value(field(&order,"deletedAt")) ||
            (dealer_id.is_empty() && str_field(&order,"orderType")!="RETAIL") ||
            (find_by_id(field(&state,"clients"),&dealer_id).is_none() &&
                !has_value(field(&order,"clientSnapshot"))) {
            continue;
        }
        super::issues::synchronize(&mut order)?;
        state["orders"][oi]=order.clone();
        let source_id=format!("source:{order_id}");
        let root_id=format!("group:{order_id}");
        if !rows(field(&state["workflow"],"sources")).iter().any(|s|
            str_field(s,"orderId")==order_id) {
            let number=rows(field(&state["workflow"],"sources")).iter()
                .filter_map(|s|field(s,"number").as_i64()).max().unwrap_or(0).max(0)+1;
            state["workflow"]["sources"].as_array_mut()
                .ok_or("원문 목록 누락")?.push(json!({
                    "number":number,"id":source_id,"orderId":order_id,
                    "dealerId":dealer_id,"raw":field(&order,"raw"),
                    "createdAt":field(&order,"createdAt")
                }));
        }
        let source=rows(field(&state["workflow"],"sources")).iter()
            .find(|s|str_field(s,"orderId")==order_id)
            .ok_or("원문 기록 누락")?;
        let actual_source_id=str_field(source,"id").to_string();
        if find_by_id(field(&state["workflow"],"groups"),&root_id).is_none() {
            let mut root=json!({"id":root_id,"sourceId":actual_source_id,
                "dealerId":dealer_id,"rootGroupId":root_id,
                "createdAt":field(&order,"createdAt"),"notices":[],
                "needsNotice":false});
            if let Some(edits)=order.get("messageEdits") {
                set(&mut root,"messageEdits",edits.clone())?;
            }
            state["workflow"]["groups"].as_array_mut()
                .ok_or("묶음 목록 누락")?.push(root);
        }
        // The TypeScript clientChangeIssue prevents changes once financial
        // or dispatch evidence exists; earlier steps may be reassigned.
        let group_ids=rows(field(&state["workflow"],"groups")).iter()
            .filter(|g|str_field(g,"sourceId")==actual_source_id)
            .map(|g|str_field(g,"id").to_string()).collect::<Vec<_>>();
        let affected=rows(field(&state["workflow"],"shipments")).iter()
            .filter(|s|str_field(s,"orderId")==order_id &&
                group_ids.iter().any(|gid|gid==str_field(s,"groupId")) &&
                find_by_id(field(&state["workflow"],"groups"),str_field(s,"groupId"))
                    .is_some_and(|g|str_field(g,"dealerId")!=dealer_id))
            .collect::<Vec<_>>();
        if affected.iter().any(|s|flag(s,"transferred") ||
            stages::read(s)[3] ||
            has_value(field(s,"delivery")) ||
            rows(field(&state["workflow"],"payments")).iter().any(|p|
                rows(field(p,"allocations")).iter().any(|a|
                    str_field(a,"shipmentId")==str_field(s,"id"))) ||
            rows(field(&state["workflow"],"queue")).iter().any(|q|
                str_field(q,"shipmentId")==str_field(s,"id") &&
                str_field(q,"status")!="CANCELLED")) {
            return Err("입금 / 출고 이력이 있는 주문은 거래처를 바로 변경할 수 없습니다. 기존 건을 확인한 뒤 새 주문으로 접수하세요.".into());
        }
        let reassigned_shipments=affected.iter().map(|ship|str_field(ship,"id").to_owned())
            .collect::<std::collections::HashSet<_>>();
        for gid in group_ids {
            let gi=rows(field(&state["workflow"],"groups")).iter()
                .position(|g|str_field(g,"id")==gid)
                .ok_or("현재 주문 묶음을 찾지 못했습니다.")?;
            let old_dealer=str_field(&state["workflow"]["groups"][gi],"dealerId").to_string();
            if old_dealer!=dealer_id {
                set(&mut state["workflow"]["groups"][gi],"dealerId",json!(dealer_id))?;
                let ship_ids=rows(field(&state["workflow"],"shipments")).iter()
                    .filter(|s|str_field(s,"groupId")==gid)
                    .map(|s|str_field(s,"id").to_string()).collect::<Vec<_>>();
                let actor=str_field(field(&state,"settings"),"operatorName").trim().to_string();
                audit.emit(&mut state,"거래처 변경",&ship_ids,&gid,
                    Some(json!(old_dealer)),Some(json!(dealer_id)),None,
                    if actor.is_empty() {super::terminology::UNASSIGNED_ACTOR} else {&actor})?;
            }
            if let Some(edits)=order.get("groupMessageEdits") {
                if let Some(value)=edits.get(&gid) {
                    set(&mut state["workflow"]["groups"][gi],"messageEdits",value.clone())?;
                } else {
                    state["workflow"]["groups"][gi].as_object_mut()
                        .ok_or("묶음 정보 오류")?.remove("messageEdits");
                }
            }
            if let Some(account)=field(&order,"groupAccounts").get(&gid) {
                set(&mut state["workflow"]["groups"][gi],"accountMode",
                    field(account,"mode").clone())?;
                set(&mut state["workflow"]["groups"][gi],"accountId",
                    field(account,"id").clone())?;
            }
        }
        let recipient_count=rows(field(&state["orders"][oi],"recipients")).len();
        for ri in 0..recipient_count {
            let mut recipient=state["orders"][oi]["recipients"][ri].clone();
            if rows(field(&recipient,"items")).is_empty() &&
                ["name","address","phone","mobile"].iter()
                    .all(|key|str_field(&recipient,key).is_empty()) {
                continue;
            }
            let ship_id=format!("shipment:{order_id}:{}",str_field(&recipient,"id"));
            let mut index=rows(field(&state["workflow"],"shipments")).iter().position(|s|
                str_field(s,"orderId")==order_id &&
                str_field(s,"recipientId")==str_field(&recipient,"id"));
            let order_before=state["orders"][oi].clone();
            let frozen=index.is_some() && (has_value(field(&order_before,"confirmedAt")) ||
                flag(&order_before,"pricesLocked"));
            // Explicit, validated dealer reassignment is not a passive
            // tariff refresh. Requote automatic origins only.
            let reassigned=index.is_some_and(|si|reassigned_shipments.contains(
                str_field(&state["workflow"]["shipments"][si],"id")));
            // Migrate only when a decision is absent/stale. Old previously
            // billed or dispatched orders must NOT silently acquire a 2x
            // charge after a new remote-area dataset is deployed.
            let current_address=str_field(&recipient,"address").to_string();
            let saved_address=str_field(field(&recipient,"remoteDelivery"),"address");
            if saved_address!=current_address ||
                !field(&recipient,"remoteDelivery").is_object() {
                let existing_ship=index.and_then(|si|
                    rows(field(&state["workflow"],"shipments")).get(si));
                let old_bill=existing_ship.is_some_and(|ship|
                    flag(ship,"transferred") ||
                    field(ship,"step").as_i64().unwrap_or(0)>=1) ||
                    has_value(field(&order_before,"confirmedAt")) ||
                    flag(&order_before,"pricesLocked");
                let analysis=super::remote_delivery::detect_recipient(&recipient)?;
                if old_bill {
                    set(&mut recipient,"remoteDelivery",json!({
                        "address":current_address,"checked":false,
                        "manual":false,"legacy":true
                    }))?;
                    state["orders"][oi]["recipients"][ri]=recipient.clone();
                } else if flag(&analysis,"suggestedChecked") {
                    set(&mut recipient,"remoteDelivery",json!({
                        "address":current_address,"checked":true,"manual":false
                    }))?;
                    state["orders"][oi]["recipients"][ri]=recipient.clone();
                } else if field(&recipient,"remoteDelivery").is_object() {
                    recipient.as_object_mut().ok_or("수취인 형식 오류")?
                        .remove("remoteDelivery");
                    state["orders"][oi]["recipients"][ri]=recipient.clone();
                }
            }
            let order=state["orders"][oi].clone();
            let client=party(&state,&order).ok_or("거래처 정보를 확인하세요.")?.clone();
            let sender=sender_for_recipient(&state,&order,&recipient);
            let previous_info=index.map(|si|str_field(
                &state["workflow"]["shipments"][si],"infoSignature")).unwrap_or("");
            let info=compatible_info_signature(&order,&recipient,&sender,previous_info);
            let mut single=order.clone();
            set(&mut single,"recipients",json!([recipient]))?;
            let reco=shipping::recommend(&single,&state)?;
            if index.is_none() {
                if recipient.get("vatDefault").is_none() {
                    let value=if rows(field(input,"orders")).iter().any(|o|
                        str_field(o,"id")==order_id) {
                        flag(&order,"applyVat")
                    } else {flag(&client,"defaultApplyVat")};
                    set(&mut recipient,"vatDefault",json!(value))?;
                    state["orders"][oi]["recipients"][ri]=recipient.clone();
                }
                let ship=json!({"recipientSnapshot":recipient,
                    "id":ship_id,"sourceId":actual_source_id,"orderId":order_id,
                    "recipientId":field(&recipient,"id"),"groupId":root_id,
                    "step":0,"stageValidity":[false,false,false,false],"completedAt":{},"charges":{},"chargeMode":"AUTO",
                    "freightVersion":field(&reco,"version"),"infoSignature":info,
                    "transferred":false});
                state["workflow"]["shipments"].as_array_mut()
                    .ok_or("배송 건 목록 누락")?.push(ship);
                index=Some(rows(field(&state["workflow"],"shipments")).len()-1);
            }
            let si=index.ok_or("배송 건 누락")?;
            if flag(&state["workflow"]["shipments"][si],"transferred") ||
                flag(&state["workflow"]["shipments"][si],"legacyArchived") {continue;}
            let previous_info=str_field(&state["workflow"]["shipments"][si],"infoSignature");
            let physical_change=!previous_info.is_empty() &&
                previous_info!=info && !same_freight_review_basis(previous_info,&info);
            if previous_info!=info {
                let same_review=same_review_basis(previous_info,&info,true);
                let review_valid=if same_review{
                    let ship=&state["workflow"]["shipments"][si];
                    let gid=str_field(ship,"groupId");
                    let rid=str_field(ship,"recipientId");
                    !super::workflow_issues::workflow_issues(&state,gid)?.iter().any(|issue|
                        str_field(issue,"severity")=="ACTION" &&
                        field(issue,"blockingStage").as_i64().is_some_and(|stage|stage<=1) &&
                        (str_field(issue,"recipientId").is_empty()||str_field(issue,"recipientId")==rid))
                }else{false};
                if !review_valid{
                    let freight_changed=!same_freight_review_basis(previous_info,&info);
                    pending_rechecks.insert(si,(0,freight_changed,"수취인 / 상품 / 수량 / 가격 / 출고지 / 송하인 변경"));
                }
                set(&mut state["workflow"]["shipments"][si],"infoSignature",json!(info))?;
            }
            let old_version=field(&state["workflow"]["shipments"][si],"freightVersion");
            let freight_confirmed=stages::read(&state["workflow"]["shipments"][si])[1];
            let pending_freight=pending_first_freight(&order,&state["workflow"]["shipments"][si],&recipient);
            if (!frozen || reassigned || physical_change || pending_freight) && old_version!=field(&reco,"version") &&
                !(freight_confirmed && str_field(&state["workflow"]["shipments"][si],"chargeMode")=="MANUAL") {
                pending_rechecks.entry(si).and_modify(|entry|entry.1=true).or_insert((1,true,"적용 운임 기준 변경"));
                set(&mut state["workflow"]["shipments"][si],"freightVersion",
                    field(&reco,"version").clone())?;
            }
            let old_snapshot=field(&state["workflow"]["shipments"][si],"recipientSnapshot");
            let old_code=old_snapshot.get("freightCode")
                .filter(|v|!v.is_null())
                .unwrap_or_else(||field(&order,"freightCode"));
            let new_code=field(&recipient,"freightCode");
            let new_code=if new_code.is_null(){field(&order,"freightCode")}else{new_code};
            if old_snapshot.is_object() && old_code!=new_code {
                pending_rechecks.entry(si).and_modify(|entry|entry.1=true).or_insert((1,true,"운임 구분 변경"));
            }
            set(&mut state["workflow"]["shipments"][si],"recipientSnapshot",recipient.clone())?;
            let previous_charges=field(&state["workflow"]["shipments"][si],"charges").clone();
            let mut charges=previous_charges.clone();
            if !charges.is_object() {charges=json!({});}
            let origins=rows(field(&recipient,"items")).iter()
                .map(|i|str_field(i,"origin").to_string()).collect::<Vec<_>>();
            // Charge keys belong to physical origin IDs, including custom
            // locations. Retain only those still present in this shipment.
            charges.as_object_mut().ok_or("운임 형식 오류")?
                .retain(|origin,_|origins.iter().any(|id|id==origin));
            let overrides=field(&recipient,"shippingCharges");
            let manual_amounts=origins.iter().map(|origin|
                super::manual_freight(&recipient,origin))
                .collect::<Result<Vec<_>,_>>()?;
            let automatic=str_field(&state["workflow"]["shipments"][si],"chargeMode")=="AUTO";
            if reassigned || physical_change || pending_freight || (!frozen && (overrides.is_object() || automatic)) {
                let manual=requote_charges(&state["workflow"]["shipments"][si],&recipient,&reco,&mut charges)?;
                set(&mut state["workflow"]["shipments"][si],"chargeMode",
                    json!(if manual{"MANUAL"}else{"AUTO"}))?;
            } else if overrides.is_object() {
                // A frozen automatic amount is held by the shipment, not
                // the override map. A missing override must not erase it.
                let mut manual=false;
                for (origin,amount) in origins.iter().zip(manual_amounts){
                    if let Some(amount)=amount{
                        manual=true;
                        set(&mut charges,origin,json!(amount))?;
                    }
                }
                set(&mut state["workflow"]["shipments"][si],"chargeMode",
                    json!(if manual{"MANUAL"}else{"AUTO"}))?;
            }
            // Exemption changes the bill, not the stored underlying rate.
            // Preserve original/manual amounts for a later dealer change.
            set(&mut state["workflow"]["shipments"][si],"charges",charges.clone())?;
            if previous_charges!=charges {
                pending_rechecks.entry(si).and_modify(|entry|entry.1=true).or_insert((1,true,"추천 운임 변경"));
            }
        }
    }
    let count=rows(field(&state["workflow"],"shipments")).len();
    for si in 0..count {
        let ship=state["workflow"]["shipments"][si].clone();
        if order_scope.is_some_and(|id|id!=str_field(&ship,"orderId")){continue;}
        let order=find_by_id(field(&state,"orders"),str_field(&ship,"orderId"));
        let exists=order.is_some_and(|o|rows(field(o,"recipients")).iter().any(|r|
            str_field(r,"id")==str_field(&ship,"recipientId")));
        if !exists && !flag(&ship,"legacyArchived") {
            if flag(&ship,"transferred") ||
                rows(field(&state["workflow"],"payments")).iter().any(|p|
                    rows(field(p,"allocations")).iter().any(|a|
                        str_field(a,"shipmentId")==str_field(&ship,"id"))) {
                return Err("이관 / 입금 기록이 있는 배송 건은 삭제할 수 없습니다.".into());
            }
            set(&mut state["workflow"]["shipments"][si],"legacyArchived",json!(true))?;
            audit.emit(&mut state,"배송 건 제외",
                &[str_field(&ship,"id").to_string()],str_field(&ship,"groupId"),
                None,None,None,super::terminology::UNASSIGNED_ACTOR)?;
        }
    }
    for (si,(to,freight_changed,reason)) in pending_rechecks {
        if flag(&state["workflow"]["shipments"][si],"legacyArchived"){continue;}
        let old=stages::read(&state["workflow"]["shipments"][si]);
        let preserve=old[2]&&proven_financial_preservation(&state,si)?;
        downgrade(&mut state,&mut audit,si,to,reason,preserve,freight_changed)?;
    }
    for si in 0..count {
        let ship=state["workflow"]["shipments"][si].clone();
        if order_scope.is_some_and(|id|id!=str_field(&ship,"orderId")){continue;}
        if !stages::read(&ship)[2] ||
            flag(&ship,"transferred") || flag(&ship,"legacyArchived") ||
            !has_value(field(&ship,"billingSignature")) {continue;}
        let current_billing=billing(&state,si)?;
        let previous_billing=str_field(&ship,"billingSignature");
        if previous_billing!=current_billing {
            if same_billing_effect(&state,si,previous_billing,&current_billing)?{
                // Refresh comparison metadata without revoking valid approval
                // or altering the frozen notice, payment and audit history.
                set(&mut state["workflow"]["shipments"][si],"billingSignature",json!(current_billing))?;
            }else{
                downgrade(&mut state,&mut audit,si,2,"계좌 / 청구 금액 변경",false,false)?;
            }
        }
    }
    Ok(json!({"state":state,"emittedEvents":audit.position}))
}


#[cfg(test)]
mod retired_sender_name_tests{
    use super::*;
    #[test]
    fn client_sender_selection_is_required_scoped_and_frozen(){
        let a=json!({"id":"a","name":"본점","address":"주소 A","phone":"02-1234"});
        let b=json!({"id":"b","name":"지점","address":"주소 B","mobile":"010-1234-5678","postcode":"01234"});
        let mut client=json!({"id":"c","address":"실주소","dispatchSenders":[a,b]});
        let mut order=json!({"orderType":"AGENCY","clientId":"c","recipients":[{"id":"r"}]});
        let state=json!({"clients":[client]});
        assert!(validate_client_sender(&state,&order,&client).is_err());
        order["dispatchSenderChoice"]=b.clone();
        validate_client_sender(&state,&order,&client).unwrap();
        let frozen=sender_for_confirmation(&state,&order);
        assert_eq!(frozen["address"],"주소 B");
        assert_eq!(frozen["phone"],"");
        client["dispatchSenders"][1]["address"]=json!("수정");
        assert!(validate_client_sender(&state,&order,&client).is_err());
        assert_eq!(sender_for_export(&state,&order,&frozen),frozen);
        client["dispatchSenders"]=json!([a]);
        assert_eq!(validate_client_sender(&state,&order,&client).unwrap_err(),STALE_CLIENT_SENDER);
        assert_eq!(recognized_sender(&order,&client).unwrap()["name"],"본점");
        client["dispatchSenders"]=json!([]);
        assert!(validate_client_sender(&state,&order,&client).is_err());
        order["recipients"][0]["quickDelivery"]=json!(true);
        validate_client_sender(&state,&order,&client).unwrap();
    }
    #[test]
    fn recognized_sender_wins_over_dealer_and_released_sender_does_not_reappear(){
        let raw="송하인: 다른 상호";
        let state=json!({"clients":[{"id":"c","name":"등록 상호","address":"등록 주소",
            "postcode":"12345","phone":"02-123-4567","mobile":"010-1234-5678"}]});
        let mut order=json!({"raw":raw,"analysisRaw":raw,"orderType":"AGENCY","clientId":"c",
            "senderReview":{"sourceRaw":raw,"clientId":"c","orderType":"AGENCY","released":false,
                "fields":{"name":"발주 상호","address":"발주 주소","mobile":"010-9999-8888"}}});
        let selected=sender_for(&state,&order);
        assert_eq!(selected["name"],"발주 상호");
        assert_eq!(selected["address"],"발주 주소");
        assert_eq!(selected["postcode"],"");
        assert_eq!(selected["phone"],"");
        assert_eq!(selected["mobile"],"010-9999-8888");
        assert_eq!(sender_for_export(&state,&order,&selected),selected);
        order["senderReview"]["released"]=json!(true);
        let released=sender_for(&state,&order);
        assert_eq!(released["name"],"등록 상호");
        assert_eq!(released["address"],"등록 주소");
        assert_eq!(sender_for_export(&state,&order,&json!({}))["name"],"등록 상호");
    }
    #[test]
    fn grouped_sender_dispatch_never_mixes_unrelated_dealer_identity(){
        let raw="가상 발주서";
        let state=json!({"clients":[{"id":"c","name":"등록 상호","address":"등록 주소",
            "postcode":"12345","phone":"02-123-4567","mobile":"010-1234-5678"}]});
        let mut order=json!({"raw":raw,"analysisRaw":raw,"orderType":"AGENCY","clientId":"c",
            "senderReview":{"sourceRaw":raw,"clientId":"c","orderType":"AGENCY","released":false,
                "groups":[{"origin":"registeredDealer","sameDealer":true,"fields":{"name":"등록 상호"}},
                    {"origin":"explicitSender","sameDealer":false,"fields":{"name":"별도 송하인","address":"별도 주소"}}],
                "dispatch":{"status":"explicit","groupIndex":1,"sameDealer":false}}});
        let sender=sender_for(&state,&order);
        assert_eq!(sender["name"],"별도 송하인");
        assert_eq!(sender["address"],"별도 주소");
        for key in ["id","phone","mobile","postcode"]{assert_eq!(sender[key],"");}
        assert_eq!(sender_for_export(&state,&order,&sender),sender);
        order["senderReview"]["groups"][1]["sameDealer"]=json!(true);
        order["senderReview"]["groups"][1]["fields"]=json!({"name":"등록 상호"});
        order["senderReview"]["dispatch"]["sameDealer"]=json!(true);
        let same=sender_for(&state,&order);
        assert_eq!(same["address"],"등록 주소");
        assert_eq!(same["phone"],"02-123-4567");
        order["senderReview"]["dispatch"]=json!({"status":"ambiguous","sameDealer":false});
        let ambiguous=sender_for(&state,&order);
        for key in ["name","address","phone","mobile"]{assert_eq!(ambiguous[key],"");}
        assert_eq!(sender_for_export(&state,&order,&ambiguous),ambiguous);
        order["senderReview"]["released"]=json!(true);
        assert_eq!(sender_for(&state,&order)["name"],"등록 상호");
    }
    #[test]
    fn sender_handoff_uses_frozen_decision_and_never_reparses_at_export(){
        let state=json!({"clients":[{"id":"c","name":"등록 상호","address":"변경 주소",
            "postcode":"12345","phone":"02-1234-5678"}],
            "settings":{"senderName":"반도스탠드","senderAddress":"회사 주소","senderPhone":"02-9999-8888"}});
        let raw="송하인: 다른 상호\n수취인: 가상 이름\n주소: 가상 주소\n010-1234-5678";
        let mut order=json!({"raw":raw,"analysisRaw":raw,"clientId":"c","orderType":"AGENCY","senderReview":null});
        assert_eq!(sender_for_confirmation(&state,&order)["name"],"등록 상호");
        assert_eq!(sender_for(&state,&order)["phone"],"02-1234-5678");
        assert_eq!(sender_for_transfer(&state,&order,&json!({}))["name"],"등록 상호");
        order["senderSnapshot"]=json!({"name":"별도 상호","address":"별도 주소","phone":""});
        assert_eq!(sender_for_transfer(&state,&order,&json!({"sender":{"name":"등록 상호"}})),order["senderSnapshot"]);
        // A later review or master change cannot authorize a different owner.
        assert_eq!(sender_for_export(&state,&order,&order["senderSnapshot"]),order["senderSnapshot"]);
        let old=json!({"clientId":"c","orderType":"AGENCY","raw":raw});
        assert_eq!(sender_for_export(&state,&old,&json!({"name":"다른 상호"})),json!({"name":"다른 상호"}));
        let old_dealer=json!({"name":"등록 상호","id":"c","address":"이전 주소","phone":""});
        let completed=sender_for_export(&state,&old,&old_dealer);
        assert_eq!(completed["address"],"이전 주소");
        assert!(completed.get("postcode").is_none());
        assert_eq!(completed["phone"],"02-1234-5678");
        for kind in ["DEALER","RETAIL"]{
            let order=json!({"orderType":kind,"clientId":"c","senderReview":null});
            assert_eq!(sender_for_transfer(&state,&order,&json!({}))["name"],"반도스탠드");
            assert_eq!(sender_for_export(&state,&order,&json!({"name":"반도스탠드"}))["address"],"회사 주소");
        }
    }
    #[test]
    fn generated_senders_use_official_name_and_preserve_legacy_signature(){
        let state=json!({"settings":{"senderName":"반도스탠드","senderAddress":"가상 주소",
            "senderPhone":"02-1234-5678"}});
        let company=company_client(&state);
        assert_eq!(company["name"],"반도스탠드");
        assert!(company.get("displayName").is_none());
        assert!(super::super::validation::company_party(&state).get("displayName").is_none());
        let explicit=explicit_sender("송하인: 가상 송하인\n주소: 가상 주소\n010-1234-5678",
            &json!({"id":"c","name":"가상 거래처"})).unwrap();
        assert_eq!(explicit["name"],"가상 송하인");
        assert!(explicit.get("displayName").is_none());
        let order=json!({"orderType":"DEALER","clientId":"c"});
        let recipient=json!({"name":"가상 수취인","address":"가상 주소","items":[]});
        let mut legacy=company.clone();
        legacy["displayName"]=company["name"].clone();
        let old=signature(&order,&recipient,&legacy);
        assert_ne!(signature(&order,&recipient,&company),old);
        assert_eq!(compatible_info_signature(&order,&recipient,&company,&old),old);
        let mut edited=recipient.clone();
        edited["address"]=json!("다른 주소");
        assert_ne!(compatible_info_signature(&order,&edited,&company,&old),old);
        let mut frozen=order.clone();
        frozen["senderSnapshot"]=legacy.clone();
        assert_eq!(sender_for(&state,&frozen),legacy);
        assert_eq!(compatible_info_signature(&frozen,&recipient,&legacy,&old),old);
    }
}

#[cfg(test)]
mod stage_impact_tests{
    use super::*;
    #[test]
    fn review_identity_ignores_contact_note_and_price_but_not_goods(){
        let order=json!({"clientId":"c"});
        let sender=json!({"name":"발송처"});
        let mut row=json!({"name":"수취인","address":"서울 주소","phone":"010-1234-5678",
            "note":"","items":[{"id":"i","productId":"p","variantId":"v",
                "quantity":1,"unitPrice":30000,"origin":"FACTORY"}]});
        let original=signature(&order,&row,&sender);
        row["phone"]=json!("010-9876-5432");
        row["note"]=json!("문 앞");
        assert!(same_review_basis(&original,&signature(&order,&row,&sender),false));
        row["items"][0]["unitPrice"]=json!(31000);
        assert!(same_review_basis(&original,&signature(&order,&row,&sender),true));
        assert!(!same_review_basis(&original,&signature(&order,&row,&sender),false));
        row["items"][0]["quantity"]=json!(2);
        assert!(!same_review_basis(&original,&signature(&order,&row,&sender),true));
        assert!(!same_review_basis("unknown",&original,true));
    }
    #[test]
    fn contact_only_billing_difference_does_not_revoke_approval(){
        let order=json!({"clientId":"c"});
        let sender=json!({"name":"발송처"});
        let mut row=json!({"name":"수취인","address":"서울 주소","note":"","items":[]});
        let old=signature(&order,&row,&sender);
        row["note"]=json!("문 앞");
        let new=signature(&order,&row,&sender);
        let bill=|info:&str,account:&str|json!({"info":info,"fees":{"FACTORY":3000},
            "vat":true,"account":account}).to_string();
        assert!(same_billing_effect(&Value::Null,0,&bill(&old,"a"),&bill(&new,"a")).unwrap());
        assert!(!same_billing_effect(&Value::Null,0,&bill(&old,"a"),&bill(&new,"b")).unwrap());
    }
}

#[cfg(test)]
mod independent_stage_reconciliation_tests{
    use super::*;
    #[test]
    fn name_edit_is_not_a_physical_freight_change(){
        let order=json!({"clientId":"c"});
        let sender=json!({"name":"발송인"});
        let mut row=json!({"name":"수취인","address":"서울 주소","items":[
            {"id":"i","productId":"p","variantId":"v","quantity":1,"unitPrice":30000,"origin":"FACTORY"}
        ]});
        let before=signature(&order,&row,&sender);
        row["name"]=json!("수정된 수취인");
        assert!(same_freight_review_basis(&before,&signature(&order,&row,&sender)));
        row["items"][0]["quantity"]=json!(2);
        assert!(!same_freight_review_basis(&before,&signature(&order,&row,&sender)));
    }
    #[test]
    fn invalidating_review_only_keeps_proven_financial_approvals(){
        let mut state=json!({"workflow":{"shipments":[{"id":"s","groupId":"g","step":4}],
            "groups":[{"id":"g","needsNotice":false}],"events":[],
            "confirmations":[{"id":"confirmation","shipmentIds":["s"]}]}});
        let payload=json!({"now":"2026-11-26T10:00:00+09:00"});
        let mut audit=Audit{payload:&payload,position:0,scoped_seed:Some("independent")};
        downgrade(&mut state,&mut audit,0,0,"수취인 이름 변경",true,false).unwrap();
        assert_eq!(state["workflow"]["shipments"][0]["stageValidity"],json!([false,true,true,true]));
        assert_eq!(state["workflow"]["shipments"][0]["step"],0);
        assert_eq!(state["workflow"]["groups"][0]["needsNotice"],false);
        assert!(!rows(field(&state["workflow"],"events")).iter().any(|event|
            str_field(event,"action")=="입금 승인 재확인 필요"));
        stages::complete(&mut state["workflow"]["shipments"][0],1).unwrap();
        assert_eq!(state["workflow"]["shipments"][0]["step"],4);
        downgrade(&mut state,&mut audit,0,2,"금액 변경",false,false).unwrap();
        assert_eq!(state["workflow"]["shipments"][0]["stageValidity"],json!([true,true,false,false]));
        assert!(rows(field(&state["workflow"],"events")).iter().any(|event|
            str_field(event,"action")=="입금 승인 재확인 필요"));
    }
}

// Exercise the same reducer, quote and workflow projection used by intake.
#[cfg(test)]
mod reception_freight_reset_tests {
    use super::*;

    #[test]
    fn confirmed_dealer_reassignment_requotes_auto_but_preserves_manual_freight(){
        let row=|id:&str,charge:Value|json!({
            "id":id,"name":"테스트","address":"서울특별시 중구 세종대로 1",
            "dispatchOrigin":"FACTORY","freightCode":"010",
            "shippingCharges":charge,
            "items":[{"id":format!("i-{id}"),"productId":"p","variantId":"v",
                "quantity":1,"origin":"FACTORY"}]
        });
        let state=json!({
            "clients":[{"id":"c1","tier":"wholesale"},{"id":"c2","tier":"retail"}],
            "products":[{"id":"p","origin":"FACTORY","variants":[{"id":"v"}]}],
            "shipping":{"epoch":1,"productRules":{"p":{"version":"v1","fees":{"1":5200}}}},
            "orders":[{"id":"o","clientId":"c1","orderType":"AGENCY","recipients":[
                row("manual",json!({"FACTORY":7000})),
                row("zero",json!({"FACTORY":0})),
                row("auto",json!({"FACTORY":null}))
            ]}]
        });
        let project=|state:Value|reconcile(&json!({
            "state":state,"now":"2026-11-27T00:00:00+09:00",
            "eventIds":["dealer-reset-1","dealer-reset-2","dealer-reset-3","dealer-reset-4"]
        })).unwrap()["state"].clone();
        let mut state=project(state);
        state["orders"][0]["confirmedAt"]=json!("2026-11-27T00:00:00+09:00");
        state["orders"][0]["clientId"]=json!("c2");
        state["shipping"]["productRules"]["p"]["fees"]["1"]=json!(6000);
        let result=project(state);
        let shipments=&result["workflow"]["shipments"];
        assert_eq!(shipments[0]["charges"]["FACTORY"],7000);
        assert_eq!(shipments[0]["chargeMode"],"MANUAL");
        assert_eq!(shipments[1]["charges"]["FACTORY"],0);
        assert_eq!(shipments[1]["chargeMode"],"MANUAL");
        assert_eq!(shipments[2]["charges"]["FACTORY"],6000);
        assert_eq!(shipments[2]["chargeMode"],"AUTO");
        assert_eq!(result["orders"][0]["recipients"][0]["shippingCharges"]["FACTORY"],7000);
        assert_eq!(result["workflow"]["groups"][0]["dealerId"],"c2");
    }

    #[test]
    fn cleared_draft_freight_restores_registered_rate_and_survives_freeze(){
        let state=json!({
            "clients":[{"id":"c","name":"테스트 거래처","tier":"wholesale"}],
            "products":[{"id":"p","name":"테스트 상품","origin":"FACTORY",
                "variants":[{"id":"v","wholesale":45000}]}],
            "shipping":{"epoch":1,"productRules":{"p":{
                "version":"v1","fees":{"2":5200},"maxBundle":4,"maxConfirmed":true}}},
            "orders":[{"id":"o","clientId":"c","orderType":"AGENCY","applyVat":true,
                "recipients":[{"id":"r","name":"테스트 수취인",
                    "address":"서울특별시 중구 세종대로 1","dispatchOrigin":"FACTORY",
                    "freightCode":"010","shippingCharges":{"FACTORY":7000},
                    "items":[{"id":"i","name":"테스트 상품","productId":"p",
                        "variantId":"v","quantity":2,"origin":"FACTORY"}]}]}]
        });
        let project=|state:Value|reconcile(&json!({
            "state":state,"now":"2026-11-27T00:00:00+09:00",
            "eventIds":["synthetic-reset-1","synthetic-reset-2"]
        })).unwrap()["state"].clone();
        let mut state=project(state);
        assert_eq!(state["workflow"]["shipments"][0]["chargeMode"],"MANUAL");
        assert_eq!(state["workflow"]["shipments"][0]["charges"]["FACTORY"],7000);
        // A typed zero remains a manual amount, unlike a cleared field.
        state["orders"][0]["recipients"][0]["shippingCharges"]["FACTORY"]=json!(0);
        state=project(state);
        assert_eq!(state["workflow"]["shipments"][0]["chargeMode"],"MANUAL");
        assert_eq!(state["workflow"]["shipments"][0]["charges"]["FACTORY"],0);
        let model=super::super::execute("apply_manual_classification",json!({
            "action":"set_manual_delivery_option",
            "model":{"rows":state["orders"][0]["recipients"]},
            "cell":{"recipientId":"r","field":"shippingCharge"},
            "order":state["orders"][0],"value":null
        })).unwrap()["model"].clone();
        state["orders"][0]["recipients"]=model["rows"].clone();
        let quoted=super::super::execute("calculate_reception_quote",json!({
            "state":state,"client":state["clients"][0],"order":state["orders"][0]
        })).unwrap();
        assert_eq!(quoted["freightLines"][0]["appliedCharge"],5200);
        assert_eq!(quoted["totals"]["total"],104720);
        let automatic=project(state);
        assert_eq!(automatic["workflow"]["shipments"][0]["chargeMode"],"AUTO");
        assert_eq!(automatic["workflow"]["shipments"][0]["charges"]["FACTORY"],5200);
        // Missing tariff stays unresolved; never fabricate a zero.
        let mut missing=automatic.clone();
        missing["shipping"]["productRules"]["p"]["fees"]["2"]=Value::Null;
        let missing=project(missing);
        assert!(missing["workflow"]["shipments"][0]["charges"]["FACTORY"].is_null());
        // A later reconciliation must not erase the already frozen auto fee.
        let mut frozen=automatic;
        frozen["orders"][0]["confirmedAt"]=json!("2026-11-27T00:00:00+09:00");
        frozen["shipping"]["productRules"]["p"]["fees"]["2"]=json!(9000);
        let frozen=project(frozen);
        assert_eq!(frozen["workflow"]["shipments"][0]["chargeMode"],"AUTO");
        assert_eq!(frozen["workflow"]["shipments"][0]["charges"]["FACTORY"],5200);
        // Archiving the product does not reopen the already frozen charge.
        let mut retired=frozen.clone();
        retired["products"][0]["deletedAt"]=json!("2026-11-30");
        let retired=project(retired);
        assert_eq!(retired["workflow"]["shipments"][0]["charges"]["FACTORY"],5200);
        assert_eq!(retired["orders"][0]["recipients"][0]["items"],
            frozen["orders"][0]["recipients"][0]["items"]);
    }
}

#[cfg(test)]
mod pending_first_freight_tests{
    use super::*;

    fn fixture()->Value{
        let recipient=|id:&str,manual:Value|json!({
            "id":id,"name":"테스트 수취인","address":"서울특별시 중구 세종대로 1",
            "dispatchOrigin":"FACTORY","freightCode":"010","vatOverride":true,
            "shippingCharges":{"FACTORY":manual},
            "items":[{"id":format!("i-{id}"),"productId":"p","variantId":"v",
                "quantity":1,"unitPrice":201000,"origin":"FACTORY"}]
        });
        json!({
            "clients":[{"id":"c","tier":"wholesale","defaultApplyVat":true}],
            "products":[{"id":"p","origin":"FACTORY","variants":[{"id":"v","wholesale":201000}]}],
            "shipping":{"epoch":1,"productRules":{"p":{"version":"missing",
                "fees":{"1":null},"maxBundle":1,"maxConfirmed":true}}},
            "orders":[{"id":"o","clientId":"c","orderType":"AGENCY","applyVat":true,
                "recipients":[recipient("auto",Value::Null),recipient("manual",json!(7000)),
                    recipient("zero",json!(0)),recipient("approved",json!(3000)),
                    recipient("later",json!(5000))]}]
        })
    }
    fn reconcile_state(state:&Value)->Value{
        reconcile(&json!({"state":state,"now":"2026-11-27T00:00:00+09:00",
            "eventIds":["pending-1","pending-2","pending-3","pending-4","pending-5"]}))
            .unwrap()["state"].clone()
    }
    #[test]
    fn first_review_does_not_freeze_unapproved_auto_freight(){
        let mut state=reconcile_state(&fixture());
        state["orders"][0]["confirmedAt"]=json!("2026-11-27T00:00:00+09:00");
        state["orders"][0]["pricesLocked"]=json!(true);
        for si in 0..5{
            stages::write(&mut state["workflow"]["shipments"][si],[true,false,false,false]).unwrap();
        }
        stages::write(&mut state["workflow"]["shipments"][3],[true,true,false,false]).unwrap();
        stages::write(&mut state["workflow"]["shipments"][4],[true,false,true,true]).unwrap();
        assert!(state["workflow"]["shipments"][0]["charges"]["FACTORY"].is_null());
        state["shipping"]["productRules"]["p"]["version"]=json!("registered");
        state["shipping"]["productRules"]["p"]["fees"]["1"]=json!(4580);
        let orders=state["orders"].clone();
        let events=state["workflow"]["events"].clone();
        let mut preview=state.clone();
        refresh_pending_freight_preview(&mut preview).unwrap();
        assert_eq!(preview["workflow"]["shipments"][0]["charges"]["FACTORY"],4580);
        assert_eq!(preview["workflow"]["shipments"][0]["chargeMode"],"AUTO");
        assert_eq!(preview["workflow"]["shipments"][1]["charges"]["FACTORY"],7000);
        assert_eq!(preview["workflow"]["shipments"][2]["charges"]["FACTORY"],0);
        assert_eq!(preview["workflow"]["shipments"][3]["charges"]["FACTORY"],3000);
        assert_eq!(preview["workflow"]["shipments"][4]["charges"]["FACTORY"],5000);
        // Even without explicit overrides an already approved or independently
        // financially approved shipment is excluded from passive refresh.
        let mut protected=state.clone();
        for si in [3,4]{
            protected["orders"][0]["recipients"][si]["shippingCharges"]["FACTORY"]=Value::Null;
            protected["workflow"]["shipments"][si]["chargeMode"]=json!("AUTO");
        }
        refresh_pending_freight_preview(&mut protected).unwrap();
        assert_eq!(protected["workflow"]["shipments"][3]["charges"]["FACTORY"],3000);
        assert_eq!(protected["workflow"]["shipments"][4]["charges"]["FACTORY"],5000);
        assert_eq!(preview["orders"],orders);
        assert_eq!(preview["workflow"]["events"],events);
        assert!(state["workflow"]["shipments"][0]["charges"]["FACTORY"].is_null());
        let result=reconcile_state(&state);
        assert_eq!(result["workflow"]["shipments"][0]["charges"]["FACTORY"],4580);
        assert_eq!(result["workflow"]["shipments"][0]["step"],1);
        assert_eq!(result["workflow"]["shipments"][0]["freightVersion"],
            preview["workflow"]["shipments"][0]["freightVersion"]);
        assert_eq!(result["workflow"]["shipments"][1]["charges"]["FACTORY"],7000);
        assert_eq!(result["workflow"]["shipments"][2]["charges"]["FACTORY"],0);
        let ship_id=str_field(&result["workflow"]["shipments"][0],"id");
        let totals=super::super::workflow::shipment_totals(&result,ship_id).unwrap();
        assert_eq!(totals["subtotal"],201000);
        assert_eq!(totals["shipping"],4580);
        assert_eq!(totals["vat"],20558);
        assert_eq!(totals["total"],226138);
    }
}

#[cfg(test)]
mod current_channel_sender_tests{
    use super::*;
    #[test]
    fn delivery_sender_override_is_per_row_and_freezes_before_export(){
        let state=json!({});
        let sender=json!({"name":"발송처","address":"서울로 12 2층","mobile":"010-0000-0000"});
        let order=json!({"orderType":"AGENCY","recipients":[
            {"id":"a","dispatchOrigin":"FACTORY","deliverySender":sender},
            {"id":"b","dispatchOrigin":"STORE"}]});
        let snapshot=delivery_sender_snapshots(&state,&order).unwrap();
        assert_eq!(snapshot["a"]["FACTORY"]["address"],"서울로 12 2층");
        assert_ne!(snapshot["b"]["STORE"]["name"],"발송처");
        assert_eq!(delivery_sender_preview(&state,&order,&order["recipients"][0],"FACTORY")["source"],"직접 입력");
    }

    #[test]
    fn only_parcels_relying_on_default_require_a_client_sender(){
        let mut state=json!({"settings":{"businessProfiles":[{"id":"b","active":true}],
            "salesChannels":[{"id":"c","businessId":"b","platform":"오프라인","active":true,
                "policy":{"version":2,"transactionType":"B2B",
                    "fulfillmentMethods":["PARCEL","QUICK"],"pricing":"CLIENT_TIER",
                    "sender":"RECOGNIZED_CLIENT","freight":"DELIVERY_GROUP","vat":{"enabled":false,"rateBps":1000}}}]}});
        let mut order=json!({"orderType":"AGENCY","salesChannelId":"c","clientId":"dealer","raw":"원문",
            "senderReview":{"sourceRaw":"원문","clientId":"dealer","orderType":"AGENCY","released":false,
                "dispatch":{"status":"explicit","groupIndex":0,"sameDealer":false},
                "groups":[{"origin":"explicitSender","sameDealer":false,
                    "fields":{"name":"원문 상호","address":"원문 주소","postcode":"99999","phone":"02-222-9999"}}]},
            "recipients":[{"id":"r","items":[{"origin":"FACTORY"}]}]});
        let master=json!({"id":"dealer","name":"거래처","address":"거래처 주소","phone":"02-111-1111"});
        let registered=json!({"id":"a","name":"등록 송하인","address":"서울시 기준길 15","phone":"02-999-1111",
            "postcode":"01234","officialAddress":{"verifiedAddress":"서울시 기준길 15","postcode":"01234",
                "verifiedAt":"2026-12-17","roadAddress":"서울시 기준길 15","buildingManagementNo":"building"}});
        let mut client=master.clone();
        client["dispatchSenders"]=json!([registered,{"id":"b","name":"다른 송하인","address":"다른 주소","phone":"02-333-3333"}]);
        state["clients"]=json!([client]);
        let base=&state["clients"][0];
        order["senderReview"]["released"]=json!(true);
        assert!(validate_client_sender(&state,&order,base).is_err());
        order["recipients"][0]["deliverySender"]=registered.clone();
        validate_client_sender(&state,&order,base).unwrap();
        let mut frozen=order.clone();
        frozen["senderSnapshotsByRecipient"]=delivery_sender_snapshots(&state,&order).unwrap();
        frozen["senderSnapshot"]=sender_for_confirmation(&state,&order);
        super::super::validation::validate_first_confirmation_senders(&state,&frozen,&order).unwrap();
        frozen["senderSnapshotsByRecipient"]["r"]["FACTORY"]["name"]=json!("changed");
        assert!(super::super::validation::validate_first_confirmation_senders(&state,&frozen,&order).is_err());
        order["senderReview"]["released"]=json!(false);
        order["senderReview"]["groups"][0]["fields"]["address"]=json!("");
        validate_client_sender(&state,&order,base).unwrap();
        order["senderReview"]["dispatch"]["status"]=json!("ambiguous");
        validate_client_sender(&state,&order,base).unwrap();
        order["recipients"][0]["deliverySender"]["address"]=json!("");
        assert!(validate_client_sender(&state,&order,base).is_err());
        order["recipients"][0]["deliverySender"]=registered;
        order["recipients"].as_array_mut().unwrap().push(json!({"id":"second","items":[{"origin":"STORE"}]}));
        assert!(validate_client_sender(&state,&order,base).is_err());
        order["recipients"][1]["quickDelivery"]=json!(true);
        validate_client_sender(&state,&order,base).unwrap();
    }

    #[test]
    fn current_parcel_sender_priority_preserves_legitimate_fallback_and_postal_binding(){
        let mut state=json!({"settings":{"businessProfiles":[{"id":"b","active":true}],
            "salesChannels":[{"id":"c","businessId":"b","platform":"오프라인","active":true,
                "policy":{"version":2,"transactionType":"B2B",
                    "fulfillmentMethods":["PARCEL","QUICK"],"pricing":"CLIENT_TIER",
                    "sender":"RECOGNIZED_CLIENT","freight":"DELIVERY_GROUP","vat":{"enabled":false,"rateBps":1000}}}]}});
        let mut order=json!({"orderType":"AGENCY","salesChannelId":"c","clientId":"dealer","raw":"원문",
            "senderReview":{"sourceRaw":"원문","clientId":"dealer","orderType":"AGENCY","released":false,
                "dispatch":{"status":"explicit","groupIndex":0,"sameDealer":false},
                "groups":[{"origin":"explicitSender","sameDealer":false,
                    "fields":{"name":"원문 상호","address":"원문 주소","postcode":"99999","phone":"02-222-9999"}}]},
            "recipients":[{"id":"r","items":[{"origin":"FACTORY"}]}]});
        let master=json!({"id":"dealer","name":"거래처","address":"거래처 주소","phone":"02-111-1111"});
        let registered=json!({"id":"a","name":"등록 송하인","address":"서울시 기준길 15","phone":"02-999-1111",
            "postcode":"01234","officialAddress":{"verifiedAddress":"서울시 기준길 15","postcode":"01234",
                "verifiedAt":"2026-12-17","roadAddress":"서울시 기준길 15","buildingManagementNo":"building"}});
        let mut client=master.clone();
        client["dispatchSenders"]=json!([registered,{"id":"b","name":"다른 송하인","address":"다른 주소","phone":"02-333-3333"}]);
        state["clients"]=json!([client]);
        let base=&state["clients"][0];
        order["dispatchSenderChoice"]=registered.clone();
        validate_client_sender(&state,&order,base).unwrap();
        let po=sender_for_confirmation(&state,&order);
        let mut stale=order.clone();
        stale["dispatchSenderChoice"]["name"]=json!("Stale profile");
        // A valid explicitly named sender in the PO is independent of this
        // stale fallback and must still be used intact.
        validate_client_sender(&state,&stale,base).unwrap();
        assert_eq!(sender_for_confirmation(&state,&stale),po);
        assert_eq!(po["name"],"원문 상호","explicit PO sender wins even when a registered sender is selected");
        assert_eq!(delivery_sender_snapshots(&state,&order).unwrap()["r"]["FACTORY"],po);
        assert_eq!(super::super::sender_profile::export_sender_postcode(&po),"",
            "a PO postcode without bound official proof does not get exported");
        let mut incomplete=order.clone();
        incomplete["senderReview"]["groups"][0]["fields"]["address"]=json!("");
        assert!(validate_client_sender(&state,&incomplete,base).is_err());
        incomplete["senderReview"]["dispatch"]["status"]=json!("ambiguous");
        assert!(validate_client_sender(&state,&incomplete,base).is_err());
        incomplete["recipients"][0]["quickDelivery"]=json!(true);
        validate_client_sender(&state,&incomplete,base).unwrap();
        order["senderReview"]["released"]=json!(true);
        validate_client_sender(&state,&order,base).unwrap();
        let sender=sender_for_confirmation(&state,&order);
        assert_eq!(sender["name"],"등록 송하인");
        assert_eq!(current_client_sender(&order,&master).unwrap_err(),STALE_CLIENT_SENDER);
        let mut empty=master.clone();empty["dispatchSenders"]=json!([]);
        assert_eq!(current_client_sender(&order,&empty).unwrap_err(),STALE_CLIENT_SENDER);
        let mut reordered=base.clone();
        reordered["dispatchSenders"].as_array_mut().unwrap().reverse();
        assert_eq!(current_client_sender(&order,&reordered).unwrap(),sender);
        let mut other_only=base.clone();
        other_only["dispatchSenders"]=json!([base["dispatchSenders"][1]]);
        assert_eq!(current_client_sender(&order,&other_only).unwrap_err(),STALE_CLIENT_SENDER);
        let mut edited=base.clone();
        edited["dispatchSenders"][0]["phone"]=json!("02-999-9999");
        assert_eq!(current_client_sender(&order,&edited).unwrap_err(),STALE_CLIENT_SENDER);
        let mut no_choice=order.clone();
        no_choice.as_object_mut().unwrap().remove("dispatchSenderChoice");
        assert_eq!(current_client_sender(&no_choice,&master).unwrap()["address"],"거래처 주소");
        assert_eq!(current_client_sender(&no_choice,&empty).unwrap()["address"],"거래처 주소");
        assert_eq!(sender["postcode"],"01234");
        assert_eq!(super::super::sender_profile::export_sender_postcode(&sender),"01234");
        assert_eq!(delivery_sender_snapshots(&state,&order).unwrap()["r"]["FACTORY"],sender);
        let mut changed=sender.clone();
        changed["address"]=json!("이전 우편번호와 무관한 주소");
        assert_eq!(super::super::sender_profile::export_sender_postcode(&changed),"");
        assert_eq!(super::super::sender_profile::export_sender_postcode(&json!({"postcode":"01234"})),"01234",
            "unmarked historical snapshots keep their original export");
    }
    #[test]
    fn linked_company_sender_uses_profile_not_import_fields(){
        let state=json!({"settings":{"senderName":"old","senderAddress":"old road","senderPhone":"old phone",
            "senderProfiles":[{"id":"company","legacyDefault":true,"name":"new","address":"current road",
                "detailAddress":"suite","postcode":"04524","phone":"","mobile":"010-1111-2222"}]}});
        let sender=company_client(&state);
        assert_eq!(sender["name"],"new");
        assert_eq!(sender["address"],"current road suite");
        assert_eq!(sender["phone"],"");
        assert_eq!(sender["mobile"],"010-1111-2222");
        assert_eq!(company_client(&json!({"settings":{"senderAddress":"unlinked"}}))["address"],"unlinked");
    }
    #[test]
    fn selected_sender_does_not_inherit_business_or_location_defaults(){
        let mut state=json!({"settings":{"businessProfiles":[{"id":"b","active":true,"senderId":"wrong"}],
            "salesChannels":[{"id":"c","businessId":"b","platform":"오프라인","active":true,"senderId":"selected",
                "policy":{"version":2,"transactionType":"B2B","fulfillmentMethod":"PARCEL","pricing":"CLIENT_TIER",
                    "sender":"REGISTERED_SENDER","freight":"DELIVERY_GROUP","vat":{"enabled":true,"rateBps":1000}}}],
            "senderProfiles":[{"id":"selected","active":true,"name":"지정 송하인"},
                {"id":"wrong","active":true,"name":"다른 송하인"}],
            "dispatchLocations":[{"id":"STORE","senderId":"wrong"}]}});
        let mut order=json!({"orderType":"AGENCY","salesChannelId":"c"});
        let row=json!({});
        let base=json!({"id":"dealer","name":"거래처"});
        assert_eq!(current_draft_sender(&state,&order,&row,&base).unwrap()["name"],"지정 송하인");
        assert_eq!(current_draft_sender(&state,&order,&json!({"senderId":"wrong"}),&base).unwrap()["name"],"다른 송하인");
        state["settings"]["senderProfiles"][0]["active"]=json!(false);
        assert_eq!(current_draft_sender(&state,&order,&row,&base),Some(json!({})));
        let channel=&mut state["settings"]["salesChannels"][0];
        channel.as_object_mut().unwrap().remove("senderId");
        channel["policy"]["sender"]=json!("RECOGNIZED_CLIENT");
        assert_eq!(current_draft_sender(&state,&order,&row,&base),Some(json!({})));
        let channel=&mut state["settings"]["salesChannels"][0];
        channel["policy"]["fulfillmentMethod"]=json!("PICKUP");
        channel["policy"]["sender"]=Value::Null;
        channel["policy"]["freight"]=Value::Null;
        assert_eq!(current_draft_sender(&state,&order,&row,&base),Some(json!({})));
        order["recipients"]=json!([{"id":"r","items":[{"origin":"STORE"}]}]);
        assert_eq!(delivery_sender_snapshots(&state,&order),None);
        state["settings"]["salesChannels"][0]["policy"]["fulfillmentMethod"]=json!("QUICK");
        assert_eq!(delivery_sender_snapshots(&state,&order),None);
        state["settings"]["salesChannels"][0]["policy"]["fulfillmentMethod"]=json!("PARCEL");
        state["settings"]["salesChannels"][0]["policy"]["sender"]=json!("RECOGNIZED_CLIENT");
        state["settings"]["salesChannels"][0]["policy"]["freight"]=json!("DELIVERY_GROUP");
        assert!(delivery_sender_snapshots(&state,&order).is_some());
        let mut agency=order.clone();
        agency["clientId"]=json!("dealer");
        let selected=json!({"id":"branch","name":"지점","phone":"010-0000-0002","address":"지점 주소","postcode":"01234"});
        state["clients"]=json!([{"id":"dealer","name":"거래처","address":"본사 주소","dispatchSenders":[
            {"id":"hq","name":"본사","address":"본사 주소","phone":"010-0000-0001"},selected]}]);
        let dealer=&state["clients"][0];
        assert!(validate_client_sender(&state,&agency,dealer).is_err());
        agency["dispatchSenderChoice"]=selected;
        validate_client_sender(&state,&agency,dealer).unwrap();
        let snapshot=delivery_sender_snapshots(&state,&agency).unwrap();
        assert_eq!(snapshot["r"]["STORE"]["name"],"지점");
        assert_eq!(snapshot["r"]["STORE"]["postcode"],"01234");
        assert_eq!(sender_for_confirmation(&state,&agency),snapshot["r"]["STORE"]);
        assert_eq!(sender_for_export(&state,&agency,&snapshot["r"]["STORE"])["address"],"지점 주소");
        let frozen=json!({"name":"다른 송하인"});
        let current=json!({"orderType":"DEALER","businessId":"b","salesChannelId":"c",
            "confirmedAt":"2026-12-14","senderSnapshot":frozen,
            "confirmationSnapshot":{"data":{"salesChannelId":"c"},"salesChannelTerms":{
                "transactionType":"B2B","fulfillmentMethod":"PARCEL","freight":"DELIVERY_GROUP"}}});
        assert_eq!(sender_for_export(&state,&current,&frozen),frozen);
        order["senderSnapshot"]=json!({"name":"과거 송하인"});
        order["confirmedAt"]=json!("2026-01-01");
        assert_eq!(sender_for(&state,&order)["name"],"과거 송하인");
    }
}
