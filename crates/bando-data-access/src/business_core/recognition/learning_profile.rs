//! Diagnostic profile fitting, not an independent classifier or approval route.
//! One pattern per request; truth from verified confirmation observations.
//! All trials reuse the native common graph. Caller-supplied catalog and
//! timestamps cannot certify historical provenance.
use serde_json::{json,Value};
use std::borrow::Cow;
use std::collections::{BTreeMap,BTreeSet};
use super::{observations,weights,learning_context,learning_evaluation as probability};
use sha2::{Digest,Sha256};

// The revision and confirmed-title counts are bookkeeping/client-selection
// inputs, not AnalyzeOrder inputs. All other supplied state fields are
// included, even if the current evaluator ignores some. Match exact content
// rather than treating a different catalog at the same revision as history.
pub(super) fn catalog_input_digest(state:&Value)->Result<String,String>{
    struct HashWriter(Sha256);
    impl std::io::Write for HashWriter{
        fn write(&mut self,b:&[u8])->std::io::Result<usize>{self.0.update(b);Ok(b.len())}
        fn flush(&mut self)->std::io::Result<()>{Ok(())}
    }
    let object=state.as_object().ok_or("분석 입력 객체 누락")?;
    if !state["products"].is_array()||!state["aliases"].is_array(){
        return Err("분석 상품 입력 누락".into());
    }
    let mut writer=HashWriter(Sha256::new());
    writer.0.update(b"bando-recognition-catalog-input-v1\0");
    let mut keys=object.keys().filter(|key|!matches!(key.as_str(),"revision"|"confirmedTitleCounts"))
        .collect::<Vec<_>>();
    keys.sort_unstable();
    for key in keys{
        serde_json::to_writer(&mut writer,&(key,&object[key])).map_err(|_|"분석 입력 지문 생성 실패")?;
        writer.0.update(b"\0");
    }
    Ok(format!("{:x}",writer.0.finalize()))
}
#[derive(Clone,Default)]
struct Tally{strong_ok:u64,strong_n:u64,weak_ok:u64,weak_n:u64,
    strong_failed:u64,weak_failed:u64,strong_unconfirmed:u64,weak_unconfirmed:u64,
    strong_macro:f64,weak_macro:f64,strong_orders:u64,weak_orders:u64,
    baseline_regressions:u64}
impl Tally{
    fn add(&mut self,local:&Self){
        self.strong_ok+=local.strong_ok;self.strong_n+=local.strong_n;
        self.weak_ok+=local.weak_ok;self.weak_n+=local.weak_n;
        self.strong_failed+=local.strong_failed;self.weak_failed+=local.weak_failed;
        self.strong_unconfirmed+=local.strong_unconfirmed;self.weak_unconfirmed+=local.weak_unconfirmed;
        self.baseline_regressions+=local.baseline_regressions;
        if local.strong_n>0{self.strong_orders+=1;self.strong_macro+=local.strong_ok as f64/local.strong_n as f64;}
        if local.weak_n>0{self.weak_orders+=1;self.weak_macro+=local.weak_ok as f64/local.weak_n as f64;}
    }
    fn record(&mut self,strong:bool,result:Result<Option<bool>,()>){
        let (n,ok,failed,unconfirmed)=if strong{
            (&mut self.strong_n,&mut self.strong_ok,&mut self.strong_failed,&mut self.strong_unconfirmed)
        }else{(&mut self.weak_n,&mut self.weak_ok,&mut self.weak_failed,&mut self.weak_unconfirmed)};
        *n+=1;
        match result{Ok(Some(true))=>*ok+=1,Ok(Some(false))=>{},
            Ok(None)=>*unconfirmed+=1,Err(())=>*failed+=1}
    }
    fn wire(&self)->Value{
        json!({"corrected":{"correct":self.strong_ok,"total":self.strong_n,"orders":self.strong_orders,
            "analysisFailed":self.strong_failed,"unconfirmed":self.strong_unconfirmed,
            "orderMacro":(self.strong_orders>0).then(||self.strong_macro/self.strong_orders as f64)},
            "unchangedProxy":{"correct":self.weak_ok,"total":self.weak_n,"orders":self.weak_orders,
            "analysisFailed":self.weak_failed,"unconfirmed":self.weak_unconfirmed,
            "orderMacro":(self.weak_orders>0).then(||self.weak_macro/self.weak_orders as f64)}})
    }
}
fn choose(scores:&[Tally])->usize{
    let Some(base)=scores.first()else{return 0;};
    if base.strong_orders==0||base.weak_orders==0{return 0;}
    let mut best=0;
    for (i,s) in scores.iter().enumerate().skip(1){
        if s.strong_n!=base.strong_n||s.weak_n!=base.weak_n||
            s.strong_orders!=base.strong_orders||s.weak_orders!=base.weak_orders{continue;}
        if s.weak_macro+1e-10<base.weak_macro||s.weak_ok<base.weak_ok{continue;}
        if s.strong_macro>scores[best].strong_macro+1e-10&&s.strong_ok>=base.strong_ok{best=i;}
    }
    best
}
fn date(v:&Value)->Option<chrono::DateTime<chrono::FixedOffset>>{
    chrono::DateTime::parse_from_rfc3339(v.as_str()?).ok()
}
// Shared catalog payloads are validated once per request, not copied or
// rehashed for every order. Inline legacy diagnostics remain compatible.
pub(crate) struct FrozenCatalogs<'a>(BTreeMap<&'a str,&'a Value>);
impl<'a> FrozenCatalogs<'a>{
    fn new()->Self{Self(BTreeMap::new())}
}
pub(super) fn frozen_catalogs(payload:&Value)->Result<FrozenCatalogs<'_>,String>{
    let mut catalogs=FrozenCatalogs::new();
    if let Some(values)=payload.get("frozenCatalogs"){
        for (digest,state) in values.as_object().ok_or("동결 입력 목록 오류")?{
            if catalog_input_digest(state)?!=*digest{return Err("동결 입력 지문 불일치".into());}
            catalogs.0.insert(digest.as_str(),state);
        }
    }
    Ok(catalogs)
}
fn frozen_input<'a>(entry:&'a Value,pattern:&Value,catalogs:&FrozenCatalogs<'a>)
    ->Result<(&'a str,&'a Value,Option<Value>),String>{
    let source=&entry["sourceOrder"];
    if source["learningActive"]!=true||source["deletedAt"].as_str().is_some_and(|v|!v.is_empty()){
        return Err("비활성 주문".into());
    }
    let snapshot=&source["confirmationSnapshot"];
    let first=&snapshot["recognitionBaseline"]["initialAnalysis"];
    if first["documentStructure"]["pattern"]!=*pattern{return Err("다른 패턴의 자료".into());}
    let raw=snapshot["raw"].as_str().filter(|s|!s.trim().is_empty()).ok_or("원문 누락")?;
    let context=&first["recognitionContext"];
    let inline=entry.get("frozenState");
    let state=match inline{
        Some(state)=>state,
        None=>*catalogs.0.get(context["catalogInputDigest"].as_str().ok_or("동결 입력 지문 누락")?)
            .ok_or("동결 입력을 찾을 수 없습니다.")?,
    };
    let revision=&context["catalogRevision"];
    if revision.is_null(){return Err("최초 카탈로그 개정 누락".into());}
    if let Some(expected)=context.get("catalogInputDigest"){
        let expected=expected.as_str().filter(|v|v.len()==64)
            .ok_or("최초 분석 입력 지문 오류")?;
        if inline.is_some()&&catalog_input_digest(state)?!=expected{
            return Err("최초 분석 입력 내용 불일치".into());
        }
    }else if revision!=&state["revision"]{
        return Err("동일 카탈로그 개정 확인 불가".into());
    }
    // A recorded first-analysis time is immutable evidence, not a caller choice.
    // Legacy diagnostic fixtures without a timestamp remain unverified.
    if let Some(recorded)=first["recognitionContext"].get("analysisAt"){
        let at=date(recorded).ok_or("최초 분석 시각 오류")?;
        if date(&entry["analysisAt"]).as_ref()!=Some(&at){return Err("최초 분석 시각 불일치".into());}
    }
    let mut client=context["clientId"].as_str().map(|id|
        json!({"id":id,"orderType":context["orderType"]}));
    if context["explicitSalesSelection"]==true{
        if let Some(client)=client.as_mut(){client["explicitSalesSelection"]=json!(true);}
    }
    // Historical edits lack a timestamped frozen reconstruction. Existing
    // learning ledger remains intact; do not use later knowledge for fit.
    if source["postConfirmationEdits"].as_array().is_some_and(|v|!v.is_empty())
        ||source.get("currentRecipients").is_some(){return Err("확정 후 정정 시점 재현 불가".into());}
    Ok((raw,state,client))
}
fn verified_comparison(source:&Value)->Result<Value,String>{
    let compared=observations::compare(source)?;
    if compared["status"]!="compared"||compared["auditCoverage"]!="verified_manifest"{
        return Err("검증된 정정 이력 누락".into());
    }
    Ok(compared)
}
// Selection is performed once for both fitting methods. Prepared orders
// borrow the frozen catalog; verified observations are not reclassified
// by either method or after a failed trial.
struct PreparedOrder<'a>{
    entry:&'a Value,raw:&'a str,state:&'a Value,client:Option<Value>,
    labels:Vec<Value>,part:Cohort,
    // Keep only the other type observations needed by the existing
    // structural fact producer, without copying selected labels.
    other_types:Vec<Value>,
    // Other verified facts are protection evidence, never fit labels.
    protected_observations:Vec<ProtectedObservation<'a>>,
}
// Borrow the existing common comparison for shared consumers. The last
// consumer moves only the resolution fields. Exact value proof is produced
// only for actual validation orders, and is consumed by digest and replay.
struct ProtectedObservation<'a>{
    fact:Cow<'a,Value>,
    exact:Option<Value>,
}
const PROTECTION_FIELDS:[&str;5]=["finalAnchor","finalCandidates","source","sourceKind","task"];
// Preserve the sorted v6 map representation, with the existing JSON
// serializer for every field/value. No per-observation map or vector.
fn write_protection_input(out:&mut Vec<u8>,p:&ProtectedObservation<'_>)->Result<(),serde_json::Error>{
    out.extend_from_slice(b"[{");
    for (i,key) in PROTECTION_FIELDS.into_iter().enumerate(){
        if i>0{out.push(b',');}
        serde_json::to_writer(&mut *out,key)?;
        out.push(b':');
        serde_json::to_writer(&mut *out,&p.fact[key])?;
    }
    out.extend_from_slice(b"},");
    serde_json::to_writer(&mut *out,&p.exact)?;
    out.push(b']');
    Ok(())
}
fn prepare_exact_protection(order:&mut PreparedOrder<'_>){
    if order.protected_observations.is_empty(){return;}
    let units=order.raw.encode_utf16().collect::<Vec<_>>();
    let frozen=&order.entry["sourceOrder"]["confirmationSnapshot"]["recipients"];
    let mut owners=None;
    for p in &mut order.protected_observations{
        p.exact=observations::protected_business_value_indexed(&units,frozen,&p.fact,&mut owners);
    }
}
struct PreparedOrders<'a>{
    pattern:&'a Value,ctx:Option<RelationContext<'a>>,orders:Vec<PreparedOrder<'a>>,
    excluded:usize,
    exclusion_reasons:BTreeMap<String,usize>,
}
// Common eligibility is tied to the immutable request and one evaluation
// time. Only actual context selection and fitting are repeated.
struct VerifiedOrder<'a>{
    entry:&'a Value,raw:&'a str,state:&'a Value,client:Option<Value>,part:Cohort,compared:Cow<'a,Value>,
}
struct VerifiedOrders<'a>{
    pattern:&'a Value,orders:Vec<VerifiedOrder<'a>>,
    exclusion_reasons:BTreeMap<String,usize>,
}
fn prepare_orders<'a>(payload:&'a Value,require_calibration:bool,initial_as_of:Option<&Date>)->Result<PreparedOrders<'a>,String>{
    prepare_orders_for(payload,payload,require_calibration,initial_as_of,false)
}
fn prepare_orders_for<'a>(payload:&'a Value,query:&'a Value,require_calibration:bool,
    initial_as_of:Option<&Date>,protect:bool)->Result<PreparedOrders<'a>,String>{
    let catalogs=frozen_catalogs(payload)?;
    let pattern=&payload["pattern"];
    let mut selected=Vec::new();
    // Each successful comparison is consumed before the next order.
    let (ctx,exclusion_reasons)=verify_orders(payload,&catalogs,require_calibration,initial_as_of,Some(query),
        |order,ctx|{
            let protect=protect&&(initial_as_of.is_some()||order.part==Cohort::Validation);
            selected.push(select_order(order,ctx,protect)?);
            Ok(())
        })?;
    let excluded=exclusion_reasons.values().sum();
    Ok(PreparedOrders{pattern,ctx,orders:selected,excluded,exclusion_reasons})
}
fn verify_orders<'a>(payload:&'a Value,catalogs:&FrozenCatalogs<'a>,
    require_calibration:bool,initial_as_of:Option<&Date>,
    query:Option<&'a Value>,
    mut accept:impl FnMut(VerifiedOrder<'a>,Option<&RelationContext<'a>>)->Result<(),&'static str>)
    ->Result<(Option<RelationContext<'a>>,BTreeMap<String,usize>),String>{
    let pattern=&payload["pattern"];
    if !matches!(pattern["version"].as_u64(),Some(1|2|3))||
        !pattern["roles"].as_array().is_some_and(|a|!a.is_empty()&&a.len()<=4096&&
            a.iter().all(|v|v.as_u64().is_some_and(|x|(1..=31).contains(&x)))){
        return Err("단일 학습 패턴 필요".into());
    }
    // Initial review uses the same eligibility pass, before selecting
    // chronological boundaries from the verified exact-context orders.
    let (calibration,validation,as_of)=if let Some(as_of)=initial_as_of{
        (None,None,as_of.clone())
    }else{
        let validation=date(&payload["validationFrom"]).ok_or("검증 시작 시각 누락")?;
        let as_of=date(&payload["evaluationAsOf"]).ok_or("검증 종료 시각 누락")?;
        if validation>=as_of{return Err("학습 및 검증 시각 순서 오류".into());}
        let calibration=if require_calibration||payload.get("calibrationFrom").is_some(){
            let from=date(&payload["calibrationFrom"]).ok_or("보정 시작 시각 누락")?;
            if from>=validation{return Err("학습, 보정, 검증 시각 순서 오류".into());}
            Some(from)
        }else{None};
        (calibration,Some(validation),as_of)
    };
    let ctx=if calibration.is_some()||initial_as_of.is_some(){
        query.map(|query|relation_context(query,pattern)).transpose()?
    }else{None};
    let mut ids=BTreeSet::new();
    let mut exclusion_reasons=BTreeMap::<String,usize>::new();
    let mut exclude=|reason:&str|{*exclusion_reasons.entry(reason.to_owned()).or_default()+=1;};
    for entry in payload["orders"].as_array().ok_or("확정 주문 목록 누락")?{
        let source=&entry["sourceOrder"];
        let id=source["id"].as_str().filter(|v|!v.is_empty()).ok_or("주문 ID 누락")?;
        if !ids.insert(id){return Err("중복 주문".into());}
        if source["confirmationSnapshot"]["recognitionBaseline"]["initialAnalysis"]["documentStructure"]["pattern"]!=*pattern{
            return Err("서로 다른 패턴을 함께 학습할 수 없습니다.".into());
        }
        let (Some(start),Some(end))=(date(&entry["analysisAt"]),date(&source["confirmedAt"]))else{exclude("invalid_analysis_or_confirmation_time");continue;};
        let part=if initial_as_of.is_some(){
            (start<end&&end<as_of).then_some(Cohort::Training)
        }else if let (Some(from),Some(validation))=(&calibration,&validation){
            cohort(&start,&end,from,validation,&as_of)
        }else if start>=end||end>=as_of{None}
        else if validation.as_ref().is_some_and(|v|&start>=v){Some(Cohort::Validation)}
        else if validation.as_ref().is_some_and(|v|&end<v){Some(Cohort::Training)}else{None};
        let Some(part)=part else{exclude("outside_or_crossing_cohort");continue;};
        if (calibration.is_some()||initial_as_of.is_some())&&!probability_input_eligible(entry,&start,&end){exclude("ineligible_frozen_source_or_audit_time");continue;}
        let (raw,state,client)=match frozen_input(entry,pattern,catalogs){
            Ok(input)=>input,
            Err(reason)=>{exclude(&reason);continue;}
        };
        let Ok(compared)=verified_comparison(source)else{exclude("unverified_audit_manifest");continue;};
        if let Err(reason)=accept(VerifiedOrder{entry,raw,state,client,part,compared:Cow::Owned(compared)},ctx.as_ref()){exclude(reason);}
    }
    Ok((ctx,exclusion_reasons))
}
fn select_orders<'src,'q>(common:&'q mut VerifiedOrders<'src>,query:&'q Value,consume:bool,protect:bool)
    ->Result<PreparedOrders<'q>,String> where 'src:'q{
    let pattern=common.pattern;
    let ctx=Some(relation_context(query,pattern)?);
    let mut selected=Vec::new();
    let mut exclusion_reasons=if consume{std::mem::take(&mut common.exclusion_reasons)}else{common.exclusion_reasons.clone()};
    let mut exclude=|reason:&str|{*exclusion_reasons.entry(reason.to_owned()).or_default()+=1;};
    for order in &mut common.orders{
        let compared:Cow<'q,Value>=if consume{std::mem::take(&mut order.compared)}
            else{Cow::Borrowed(order.compared.as_ref())};
        let client=if consume{order.client.take()}else{order.client.clone()};
        let order=VerifiedOrder{entry:order.entry,raw:order.raw,state:order.state,part:order.part,client,compared};
        match select_order(order,ctx.as_ref(),protect){
            Ok(order)=>selected.push(order),
            Err(reason)=>exclude(reason),
        }
    }
    let excluded=exclusion_reasons.values().sum();
    Ok(PreparedOrders{pattern,ctx,orders:selected,excluded,exclusion_reasons})
}
fn eligible_observation(o:&Value)->bool{
    o["sourceOnly"]!=true&&o["eligibleForCandidateLearning"]==true&&
        matches!(o["outcome"].as_str(),Some("explicit_correction_observed"|"unchanged_observed"))
}
fn selected_observation(o:&Value,ctx:Option<&RelationContext<'_>>)->bool{
    eligible_observation(o)&&ctx.is_none_or(|c|c.matches(o))
}
fn select_observations<'a>(labels:impl Iterator<Item=Cow<'a,Value>>,
    ctx:Option<&RelationContext<'a>>,keep_types:bool,protect:bool)
    ->(Vec<Value>,Vec<Value>,Vec<ProtectedObservation<'a>>){
    let mut selected=Vec::new();
    let mut other=Vec::new();
    let mut protected=Vec::new();
    for mut o in labels{
        if selected_observation(&o,ctx){
            selected.push(o.into_owned());
        }else if keep_types&&o["task"]=="type"&&o["sourceOnly"]!=true{
            other.push(o.into_owned());
        }else if protect&&eligible_observation(&o)&&o["finalFactVerified"]==true{
            if let Cow::Owned(value)=&mut o{
                // Reuse the existing allocation and move its five fields;
                // no separate JSON projection or copy of the audit row.
                if let Some(fields)=value.as_object_mut(){
                    fields.retain(|key,_|PROTECTION_FIELDS.contains(&key.as_str())||key=="auditTransitionProof");
                }
            }
            protected.push(ProtectedObservation{fact:o,exact:None});
        }
    }
    (selected,other,protected)
}
fn select_order<'a>(order:VerifiedOrder<'a>,ctx:Option<&RelationContext<'a>>,protect:bool)
    ->Result<PreparedOrder<'a>,&'static str>{
    let VerifiedOrder{entry,raw,state,client,part,compared}=order;
    let source=&entry["sourceOrder"];
    if ctx.is_some_and(|c|c.client.is_some()&&
        learning_context::client_context(source,&compared).as_deref()!=c.client){
        return Err("client_context_unverified");
    }
    let labels=compared["observations"].as_array().ok_or("observations_missing")?;
    // No protection input for a context that cannot select this order.
    if protect&&!labels.iter().any(|o|selected_observation(o,ctx)){
        return Err("no_eligible_context_observations");
    }
    let keep_types=part!=Cohort::Training&&ctx.is_some_and(|c|structural_task(c.task).is_some());
    let (labels,other_types,protected_observations)=match compared{
        Cow::Owned(mut value)=>{
            let Value::Array(labels)=value["observations"].take()else{return Err("observations_missing");};
            select_observations(labels.into_iter().map(Cow::Owned),ctx,keep_types,protect)
        },
        Cow::Borrowed(value)=>select_observations(value["observations"].as_array()
            .ok_or("observations_missing")?.iter().map(Cow::Borrowed),ctx,keep_types,protect),
    };
    if labels.is_empty(){return Err("no_eligible_context_observations");}
    let mut prepared=PreparedOrder{entry,raw,state,client,labels,part,other_types,protected_observations};
    if part==Cohort::Validation{prepare_exact_protection(&mut prepared);}
    Ok(prepared)
}
// Persist hashes and observation identities only; the existing verifier
// remains the sole producer of source/audit facts. Whole-order fingerprints
// detect a change, but must not decide whether these consumed facts changed.
fn evidence_digest(value:&Value)->Result<String,String>{
    let bytes=serde_json::to_vec(value).map_err(|e|e.to_string())?;
    Ok(format!("{:x}",Sha256::digest(bytes)))
}
fn evidence_source(source:&Value)->Result<String,String>{
    let snapshot=&source["confirmationSnapshot"];
    let first=&snapshot["recognitionBaseline"]["initialAnalysis"];
    evidence_digest(&json!([snapshot["raw"],source["confirmedAt"],snapshot["at"],
        snapshot["data"]["clientId"],first["recognitionContext"],
        first["documentStructure"]["pattern"],first["documentStructure"]["learningSourceEvidence"]["version"]]))
}
// Bind the actual confirmation occurrence independently from the broader
// analysis context. A changed context cannot hide a separately proved
// committed edit of the exact original observation.
fn evidence_source_anchor(source:&Value)->Result<Option<String>,String>{
    let snapshot=&source["confirmationSnapshot"];
    // Same confirmation boundary required by reconcile_owner_audits.
    if !source["id"].as_str().is_some_and(|s|!s.is_empty())||
        !source["confirmedAt"].as_str().is_some_and(|at|
            snapshot["at"].as_str()==Some(at)&&chrono::DateTime::parse_from_rfc3339(at).is_ok())||
        !snapshot["raw"].as_str().is_some_and(|s|!s.is_empty()){
        return Ok(None);
    }
    evidence_digest(&json!([source["id"],source["confirmedAt"],snapshot["at"],snapshot["raw"]])).map(Some)
}
// The identity is a UTF-16 occurrence, not a copy of the source value.
fn evidence_key(o:&Value)->Value{
    json!([{"start":o["source"]["start"],"end":o["source"]["end"]},o["task"],o["sourceKind"]])
}
fn evidence_identity<'a>(source:&Value,task:&'a Value,kind:&'a Value)
    ->Option<(u64,u64,&'a str,Option<&'a str>)>{
    let start=source["start"].as_u64()?;
    let end=source["end"].as_u64()?;
    if start>=end{return None;}
    let task=task.as_str().filter(|v|!v.is_empty())?;
    let kind=if kind.is_null(){None}else{Some(kind.as_str()?)};
    Some((start,end,task,kind))
}
fn proof_identity(proof:&Value)->Option<(u64,u64,&str,Option<&str>)>{
    let key=proof["key"].as_array().filter(|v|v.len()==3)?;
    evidence_identity(&key[0],&key[1],&key[2])
}
fn valid_digest(v:&Value)->bool{
    v.as_str().is_some_and(|s|s.len()==64&&s.bytes().all(|b|b.is_ascii_hexdigit()))
}
// The original proof format remains readable. Its full digest is not a
// reason for permanent revocation. New records never copy source text.
pub fn valid_used_order_evidence(used:&Value)->bool{
    let version=used["version"].as_u64();
    if !matches!(version,Some(1|2))||!valid_digest(&used["source"])||
        used.get("sourceAnchor").is_some_and(|v|!valid_digest(v)){return false;}
    let Some(proofs)=used["observations"].as_array()else{return false;};
    if proofs.is_empty(){
        let eligibility=&used["cohortEligibility"];
        return version==Some(2)&&eligibility["calibrationSamples"]==0&&
            matches!(eligibility["reason"].as_str(),Some("replay_failed"|"no_eligible_sample"))&&
            eligibility.get("client").is_some_and(|v|v.is_null()||v.as_str().is_some_and(|s|!s.is_empty()))&&
            used["trainingCounts"].is_null();
    }
    let mut seen=BTreeSet::new();
    let counts=&used["trainingCounts"];
    let counts_valid=counts.is_null()||counts.as_object().is_some_and(|counts|
        counts.len()==3&&["weakCandidateOrders","explicitPositiveCandidateOrders","explicitNegativeCandidateOrders"]
            .iter().all(|key|counts.get(*key).and_then(Value::as_object).is_some_and(|roles|
                roles.iter().all(|(role,n)|weights::TYPE_ROLES.contains(&role.as_str())&&n.as_u64()==Some(1)))));
    counts_valid&&used["cohortEligibility"].is_null()&&proofs.iter().all(|p|
        proof_identity(p).zip(p["protection"].as_bool()).is_some_and(|key|seen.insert(key))&&valid_digest(&p["digest"])&&
        (version==Some(1)||p["key"][0].as_object().is_some_and(|v|v.len()==2)))
}
pub(super) fn evidence_observation(o:&Value,protection:bool,exact:Option<&Value>,version:u64)->Result<String,String>{
    if protection{
        // Same five facts and exact business value already consumed by
        // the existing protection replay; also bind the verified chain.
        let p=ProtectedObservation{fact:Cow::Borrowed(o),exact:exact.cloned()};
        let mut bytes=Vec::new();
        write_protection_input(&mut bytes,&p).map_err(|e|e.to_string())?;
        let audit=serde_json::to_vec(&o["auditTransitionProof"]).map_err(|e|e.to_string())?;
        bytes.extend_from_slice(&audit);
        Ok(format!("{:x}",Sha256::digest(bytes)))
    }else if version==1{
        evidence_digest(o)
    }else{
        // Automatic approval currently consumes only type labels.
        // Bind candidate contribution, truth, strength, eligibility and
        // verified audit scope, not display/diagnostic descriptions.
        evidence_digest(&json!([evidence_key(o),o["outcome"],o["sourceOnly"],
            o["eligibleForCandidateLearning"],o["initialFactVerified"],o["finalFactVerified"],
            o["initialCandidates"],o["finalCandidates"],o["positiveCandidates"],o["negativeCandidates"],
            o["finalAnchor"],o["auditClientId"],o["auditClientSelection"],
            o["auditEvidenceStatus"],o["sourceEvidenceStatus"],o["auditTransitionProof"],
            learning_context::requested_type(o)]))
    }
}
fn used_order_evidence<'a>(order:&PreparedOrder<'_>,labels:impl Iterator<Item=&'a Value>,
    protect:bool,counts:Option<&Value>)->Result<Value,String>{
    let mut observations=Vec::new();
    for o in labels{
        observations.push(json!({"key":evidence_key(o),"digest":evidence_observation(o,false,None,2)?,"protection":false}));
    }
    if protect{
        for p in &order.protected_observations{
            observations.push(json!({"key":evidence_key(&p.fact),"digest":evidence_observation(&p.fact,true,p.exact.as_ref(),2)?,"protection":true}));
        }
    }
    let source=&order.entry["sourceOrder"];
    let mut used=json!({"version":2,"source":evidence_source(source)?,
        "observations":observations,"trainingCounts":counts});
    if let Some(anchor)=evidence_source_anchor(source)?{used["sourceAnchor"]=json!(anchor);}
    Ok(used)
}
// Some(true): same used facts; Some(false): a verified used fact changed;
// None: the source/audit/identity is incomplete, not an invalidation proof.
// Recompare confirmed facts only. Never run the recognition engine again.
pub fn verify_used_order_evidence(source:&Value,proof:&Value)->Result<Option<bool>,String>{
    let used=&proof["used"];
    if !valid_used_order_evidence(used)||source["learningActive"]!=true{return Ok(None);}
    let digest=evidence_source(source)?;
    if used["source"].as_str()!=Some(digest.as_str())&&
        !evidence_source_anchor(source)?.as_deref().is_some_and(|a|used["sourceAnchor"].as_str()==Some(a)){return Ok(None);}
    let compared=observations::compare_for_approval(source)?;
    if compared["status"]!="compared"||compared["auditCoverage"]!="verified_manifest"{
        return Err("검증된 정정 이력 누락".into());
    }
    Ok(verify_compared_used_evidence(source,&digest,&compared,&[proof])?.into_iter().next().flatten())
}
// A native delta may touch several approval contexts and both slots.
// Reuse the already verified comparison, occurrence index and digest
// computations for this order only, never an additional stored cache.
pub fn verify_used_order_evidence_many(source:&Value,compared:&Value,used:&[&Value])
    ->Result<Vec<Option<bool>>,String>{
    if used.is_empty(){return Ok(Vec::new());}
    if source["learningActive"]!=true||compared["status"]!="compared"||
        compared["auditCoverage"]!="verified_manifest"{return Ok(vec![None;used.len()]);}
    verify_compared_used_evidence(source,&evidence_source(source)?,compared,used)
}
fn verify_compared_used_evidence(source:&Value,source_digest:&str,compared:&Value,used:&[&Value])
    ->Result<Vec<Option<bool>>,String>{
    let Some(actual)=compared["observations"].as_array()else{return Ok(vec![None;used.len()]);};
    let mut indexed=BTreeMap::new();
    for o in actual{
        if let Some(key)=evidence_identity(&o["source"],&o["task"],&o["sourceKind"]){
            indexed.entry(key).and_modify(|slot|*slot=None).or_insert(Some(o));
        }
    }
    let snapshot=&source["confirmationSnapshot"];
    let raw=snapshot["raw"].as_str().ok_or("승인 근거 원문 누락")?;
    let units=raw.encode_utf16().collect::<Vec<_>>();
    let mut owners=None;
    let mut digests=BTreeMap::new();
    let mut results=Vec::with_capacity(used.len());
    let mut event_counts=BTreeMap::new();
    for edit in source["postConfirmationEdits"].as_array().into_iter().flatten(){
        if let Some(id)=edit["eventId"].as_str(){*event_counts.entry(id).or_insert(0usize)+=1;}
    }
    let anchor=evidence_source_anchor(source)?;
    for record in used{
        let proof_set=&record["used"];
        let same_source=proof_set["source"].as_str()==Some(source_digest);
        if !valid_used_order_evidence(proof_set)||(!same_source&&!anchor.as_deref().is_some_and(|a|proof_set["sourceAnchor"].as_str()==Some(a))){
            results.push(None);continue;
        }
        let expected=proof_set["observations"].as_array().ok_or("승인 관측 근거 누락")?;
        if expected.is_empty(){
            // A selected observation is not proof that the original
            // calibration replay still has zero usable samples. Without
            // the same input identity the original zero-sample reason
            // cannot be re-established by a truth-only comparison.
            results.push(None);continue;
        }
        let version=proof_set["version"].as_u64().ok_or("승인 근거 규격 누락")?;
        let prior_events=record["workflowBoundary"]["events"].as_array().and_then(|events|{
            let ids=events.iter().map(|id|id.as_str().filter(|s|!s.is_empty())).collect::<Option<BTreeSet<_>>>()?;
            (ids.len()==events.len()).then_some(ids)
        });
        let mut changed=false;
        // A changed broader context cannot establish continued validity
        // on its own. It also cannot erase an independently verified
        // committed edit anchored to this same confirmation.
        let mut held=!same_source;
        for proof in expected{
            let Some(key)=proof_identity(proof)else{held=true;continue;};
            let Some(o)=indexed.get(&key).copied().flatten()else{held=true;continue;};
            if !eligible_observation(o){
                let change=&o["confirmedUsedFactChange"];
                let original=if proof["protection"]==true{&change["protectedDigest"]}
                    else if version==1{&change["legacyDigest"]}else{&change["digest"]};
                let new_event=prior_events.as_ref().is_some_and(|old|
                    change["events"].as_array().is_some_and(|events|events.iter().filter_map(Value::as_str)
                        .any(|id|!old.contains(id)&&event_counts.get(id)==Some(&1))));
                if original==&proof["digest"]&&new_event{changed=true;}else{held=true;}
                continue;
            }
            let protection=proof["protection"]==true;
            if protection&&o["finalFactVerified"]!=true{held=true;continue;}
            let digest=match digests.entry((key,protection,version)){
                std::collections::btree_map::Entry::Occupied(entry)=>entry.into_mut(),
                std::collections::btree_map::Entry::Vacant(entry)=>{
                    let exact=if protection{observations::protected_business_value_indexed(&units,&snapshot["recipients"],o,&mut owners)}else{None};
                    entry.insert(evidence_observation(o,protection,exact.as_ref(),version)?)
                }
            };
            if proof["digest"].as_str()!=Some(digest.as_str()){
                held=true;
            }
        }
        results.push(if changed{Some(false)}else if held{None}else{Some(true)});
    }
    Ok(results)
}
// Exercise the production proof producer with the existing real native
// assignment/audit fixture, without manufacturing a fit or authorization.
#[cfg(test)]
pub(crate) fn requested_observation_proof_for_test(entry:&Value)->Result<Value,String>{
    let source=&entry["sourceOrder"];
    let raw=source["confirmationSnapshot"]["raw"].as_str().ok_or("원문 누락")?;
    let order=select_order(VerifiedOrder{entry,raw,state:&entry["frozenState"],client:None,
        part:Cohort::Training,compared:Cow::Owned(verified_comparison(source)?)},None,false)?;
    used_order_evidence(&order,order.labels.iter().filter(|o|learning_context::requested_type(o)),false,None)
}
// 03B diagnostic metadata and historical rows without this frozen
// analysis input must not be retroactively consumed.
fn frozen_official_address_evidence(entry:&Value)->Option<&Value>{
    entry["sourceOrder"]["confirmationSnapshot"]["recognitionBaseline"]["initialAnalysis"]
        ["recognitionContext"].get("officialAddressEvidence")
}
fn collect_order(order:&PreparedOrder<'_>,pattern:&Value,profiles:&[weights::Profile],protect_baseline:bool)->Vec<Tally>{
    let units=order.raw.encode_utf16().collect::<Vec<_>>();
    // Every selected observation belongs to every trial, even when
    // common discovery or a single profile cannot finish.
    let mut failed=Tally::default();
    for o in &order.labels{failed.record(o["outcome"]=="explicit_correction_observed",Err(()));}
    let mut scores=vec![failed;profiles.len()];
    let mut baseline_correct=Vec::new();
    // Only E02 consumes exact values already supported by the frozen proof.
    // Compute once per order, not once for every profile.
    let exact=protect_baseline.then(||{
        let frozen=&order.entry["sourceOrder"]["confirmationSnapshot"]["recipients"];
        let mut owners=None;
        order.labels.iter().map(|o|
            observations::protected_business_value_indexed(&units,frozen,o,&mut owners))
            .collect::<Vec<_>>()
    });
    if let Ok(state)=super::reception_state(order.state){
        let _=super::replay_common_profiles_with_current(order.raw,&state,order.client.as_ref(),profiles,
            false,None,None,None,None,frozen_official_address_evidence(order.entry),|i,trial|{
                let Ok(out)=trial else{return;};
                if out["documentStructure"]["pattern"]!=*pattern{return;}
                let mut local=Tally::default();
                let mut owners=None;
                for (j,o) in order.labels.iter().enumerate(){
                    let result=if let Some(exact)=&exact{
                        let expected=exact[j].as_ref();
                        let (resolution,value_correct)=observations::protected_replay_resolution(
                            &units,out,o,expected,&mut owners);
                        resolution.map(|correct|correct&&(expected.is_none()||value_correct))
                    }else{observations::replay_resolution(&units,out,o)};
                    if protect_baseline{
                        if i==0{baseline_correct.push(result==Some(true));}
                        else if baseline_correct.get(j)==Some(&true)&&result!=Some(true){local.baseline_regressions+=1;}
                    }
                    local.record(o["outcome"]=="explicit_correction_observed",Ok(result));
                }
                if protect_baseline&&i==0{
                    // An incomplete candidate keeps the default failed tally,
                    // including every correct baseline observation it lost.
                    for failed in scores.iter_mut().skip(1){failed.baseline_regressions=local.strong_ok+local.weak_ok;}
                }
                scores[i]=local;
            });
    }
    scores
}
pub(super) fn fit(payload:&Value)->Result<Value,String>{
    if payload["scope"]=="global_baseline"{return fit_global_baseline(payload);}
    Ok(fit_feature(&prepare_orders(payload,false,None)?,true)?.0)
}
// E02: compare one common coefficient vector across verified client/pattern
// groups. This is a caller diagnostic, never a StoredTypePolicy or approval.
struct BaselineGroup<'a>{
    pattern:&'a Value,orders:Vec<PreparedOrder<'a>>,training:Vec<Tally>,duplicate_raw_orders:usize,
}
fn baseline_comparable(base:&Tally,candidate:&Tally)->bool{
    base.strong_n+base.weak_n>0&&
        (base.strong_n,base.weak_n,base.strong_orders,base.weak_orders)==
            (candidate.strong_n,candidate.weak_n,candidate.strong_orders,candidate.weak_orders)&&
        base.strong_failed+base.weak_failed+candidate.strong_failed+candidate.weak_failed==0&&
        candidate.baseline_regressions==0&&
        candidate.strong_unconfirmed<=base.strong_unconfirmed&&candidate.weak_unconfirmed<=base.weak_unconfirmed&&
        candidate.strong_ok>=base.strong_ok&&candidate.weak_ok>=base.weak_ok&&
        candidate.strong_macro+1e-10>=base.strong_macro&&candidate.weak_macro+1e-10>=base.weak_macro
}
fn baseline_group_gain(groups:&BTreeMap<(String,String),BaselineGroup<'_>>,i:usize)->Option<f64>{
    let mut clients=BTreeMap::<&str,(f64,usize)>::new();
    let mut patterns=BTreeMap::<String,(f64,usize)>::new();
    let mut improved_clients=BTreeSet::new();
    let mut improved_patterns=BTreeSet::new();
    for ((client,_),group) in groups{
        let base=&group.training[0];let candidate=&group.training[i];
        // Validation-only groups cannot influence training selection.
        if base.strong_n+base.weak_n==0{continue;}
        if !baseline_comparable(base,candidate){return None;}
        if base.strong_orders==0{continue;}
        let roles=group.pattern["roles"].to_string();
        let gain=(candidate.strong_macro-base.strong_macro)/base.strong_orders as f64;
        if candidate.strong_ok>base.strong_ok&&gain>1e-10{
            improved_clients.insert(client.as_str());
            improved_patterns.insert(roles.clone());
        }
        let entry=clients.entry(client.as_str()).or_default();entry.0+=gain;entry.1+=1;
        let entry=patterns.entry(roles).or_default();entry.0+=gain;entry.1+=1;
    }
    // Two distinct clients and role sequences are a necessary diagnostic
    // breadth check, not a statistical sufficiency or promotion rule.
    if improved_clients.len()<2||improved_patterns.len()<2{return None;}
    let mean=|values:Vec<(f64,usize)>|values.iter().map(|(sum,n)|sum/(*n as f64)).sum::<f64>()/values.len() as f64;
    Some(mean(clients.into_values().collect()).min(mean(patterns.into_values().collect())))
}
fn fit_global_baseline(payload:&Value)->Result<Value,String>{
    let contexts=payload["contexts"].as_array().filter(|v|!v.is_empty()).ok_or("기본 가중치 비교 자료 누락")?;
    let first=&contexts[0];
    let mut ids=BTreeSet::new();
    let mut groups=BTreeMap::<(String,String),BaselineGroup<'_>>::new();
    let mut exclusions=BTreeMap::<String,usize>::new();
    for context in contexts{
        // A single chronological partition for the entire global proposal.
        // A caller cannot move another client's validation into training.
        for key in ["calibrationFrom","validationFrom","evaluationAsOf"]{
            if date(&context[key]).is_none()||date(&context[key])!=date(&first[key]){
                return Err("전역 기본 가중치 자료의 공통 시간 경계 불일치".into());
            }
        }
        for entry in context["orders"].as_array().ok_or("확정 주문 목록 누락")?{
            let source=&entry["sourceOrder"];
            let id=source["id"].as_str().filter(|id|!id.is_empty()).ok_or("주문 ID 누락")?;
            if !ids.insert(id){return Err("전역 기본 가중치 비교 중복 주문".into());}
        }
        let pattern=&context["pattern"];
        let catalogs=frozen_catalogs(context)?;
        let (_,excluded)=verify_orders(context,&catalogs,true,None,None,|order,_|{
            let source=&order.entry["sourceOrder"];
            let initial=&source["confirmationSnapshot"]["recognitionBaseline"]["initialAnalysis"]["recognitionContext"];
            if initial["catalogInputDigest"].as_str().is_none()||initial["analysisAt"].as_str().is_none(){
                return Err("global_frozen_identity_missing");
            }
            let client=learning_context::client_context(source,order.compared.as_ref())
                .ok_or("global_client_context_unverified")?;
            let mut selected=select_order(order,None,false)?;
            selected.labels.retain(|o|o["finalFactVerified"]==true);
            if selected.labels.is_empty(){return Err("global_verified_labels_missing");}
            groups.entry((client,pattern.to_string())).or_insert_with(||BaselineGroup{
                pattern,orders:Vec::new(),training:Vec::new(),duplicate_raw_orders:0
            }).orders.push(selected);
            Ok(())
        })?;
        for (reason,n) in excluded{*exclusions.entry(reason).or_default()+=n;}
    }
    // Exclude every eligible occurrence of repeated exact raw text from
    // independent comparison, without rejecting unrelated orders or
    // selecting a representative based on labels or request order.
    // Borrow raw text from the immutable payload; no repeated hashing.
    let mut sources=BTreeMap::<&str,usize>::new();
    for group in groups.values(){
        for order in &group.orders{*sources.entry(order.raw).or_default()+=1;}
    }
    for group in groups.values_mut(){
        let before=group.orders.len();
        group.orders.retain(|o|sources.get(o.raw)==Some(&1));
        group.duplicate_raw_orders=before-group.orders.len();
        if group.duplicate_raw_orders>0{
            *exclusions.entry("global_duplicate_raw_evidence".into()).or_default()+=group.duplicate_raw_orders;
        }
    }
    // No full candidate sweep when corrected training evidence cannot
    // improve more than one client and more than one role sequence.
    let mut training_clients=BTreeSet::new();
    let mut training_patterns=BTreeSet::new();
    for ((client,_),group) in &groups{
        if group.orders.iter().any(|o|o.part==Cohort::Training&&
            o.labels.iter().any(|label|label["outcome"]=="explicit_correction_observed")){
            training_clients.insert(client.clone());
            training_patterns.insert(group.pattern["roles"].to_string());
        }
    }
    let profiles=if training_clients.len()>=2&&training_patterns.len()>=2{
        weights::training_trials()
    }else{vec![weights::BASELINE]};
    for group in groups.values_mut(){
        group.training=score_feature_orders(group.orders.iter().filter(|o|o.part==Cohort::Training),group.pattern,&profiles,true);
    }
    let mut selected=0;
    let mut best=0.0;
    for i in 1..profiles.len(){
        if let Some(gain)=baseline_group_gain(&groups,i){
            if gain>best+1e-10{best=gain;selected=i;}
        }
    }
    // Freeze the winner before replaying any validation observations.
    let pair=[profiles[0],profiles[selected]];
    let mut reports=Vec::new();
    let required_validation_groups=groups.len();
    let mut missing_validation_groups=0usize;
    let mut validation_groups=0usize;
    let mut validation_ok=true;
    for ((client,_),group) in groups{
        let base=&group.training[0];
        let candidate=&group.training[selected];
        let validation_count=group.orders.iter().filter(|o|o.part==Cohort::Validation).count();
        if validation_count==0{missing_validation_groups+=1;}
        let holdout=if selected!=0&&validation_count>0{
            let scores=score_feature_orders(group.orders.iter().filter(|o|o.part==Cohort::Validation),group.pattern,&pair,true);
            let ok=baseline_comparable(&scores[0],&scores[1]);
            validation_groups+=1;validation_ok&=ok;
            Some(json!({"baseline":scores[0].wire(),"candidate":scores[1].wire(),
                "baselineRegressions":scores[1].baseline_regressions,"comparableNonregressing":ok}))
        }else{None};
        reports.push(json!({"clientId":client,"pattern":group.pattern,
            "training":{"baseline":base.wire(),"candidate":candidate.wire(),"baselineRegressions":candidate.baseline_regressions},
            "reservedCalibrationOrders":group.orders.iter().filter(|o|o.part==Cohort::Calibration).count(),
            "duplicateRawOrders":group.duplicate_raw_orders,
            "validationOrders":validation_count,"holdout":holdout}));
    }
    Ok(json!({"status":"diagnostic_only","scope":"global_baseline","activeProfile":weights::BASELINE.id,
        "baselineVersion":weights::BASELINE.version,"trialCount":profiles.len(),"globalOptimumClaimed":false,
        "trainingCandidateFound":selected!=0,"chosenParameters":weights::parameters(profiles[selected]),
        "baselineParameters":weights::parameters(profiles[0]),"groupBalancedTrainingGain":best,
        "groups":reports,"selectionExclusions":exclusions,"validationGroups":validation_groups,
        "requiredValidationGroups":required_validation_groups,
        "missingValidationGroups":missing_validation_groups,
        "holdoutComparableNonregressing":if selected==0{None}
            else if !validation_ok{Some(false)}
            else if validation_groups==required_validation_groups&&validation_groups>0{Some(true)}
            else{None},
        "historicalProvenanceVerified":false,"independentBusinessTruthVerified":false,
        "approved":false,"decisionChanged":false,"activeBlendWeight":0,"eligibleForAutomaticDecision":false}))
}
fn score_feature_orders<'a,'b:'a>(orders:impl Iterator<Item=&'a PreparedOrder<'b>>,pattern:&Value,
    profiles:&[weights::Profile],protect_baseline:bool)->Vec<Tally>{
    let mut scores=vec![Tally::default();profiles.len()];
    for order in orders{
        for (total,local) in scores.iter_mut().zip(collect_order(order,pattern,profiles,protect_baseline)){total.add(&local);}
    }
    scores
}
fn fit_feature(prepared:&PreparedOrders<'_>,include_holdout:bool)->Result<(Value,weights::Profile),String>{
    let pattern=prepared.pattern;
    let profiles=weights::training_trials();
    let train=score_feature_orders(prepared.orders.iter().filter(|o|o.part==Cohort::Training),pattern,&profiles,false);
    let excluded=prepared.excluded;
    let reserved_calibration=prepared.orders.iter().filter(|o|o.part==Cohort::Calibration).count();
    let selected=choose(&train);
    let pair=[profiles[0],profiles[selected]];
    let validation=score_feature_orders(prepared.orders.iter().filter(|o|include_holdout&&o.part==Cohort::Validation),pattern,&pair,false);
    Ok((json!({"status":"diagnostic_only","pattern":pattern,
        "trialCount":profiles.len(),"search":"finite_single_and_joint_feature_trials_v1",
        "globalOptimumClaimed":false,"chosenParameters":weights::parameters(profiles[selected]),
        "baselineParameters":weights::parameters(profiles[0]),
        "changedParameters":selected!=0,"training":{"baseline":train[0].wire(),"candidate":train[selected].wire()},
        "holdout":include_holdout.then(||json!({"baseline":validation[0].wire(),"candidate":validation[1].wire()})),
        "validationSharedWithProbability":!include_holdout,
        "excludedOrders":excluded,"selectionExclusions":prepared.exclusion_reasons,"reservedCalibrationOrders":reserved_calibration,
        "relationContext":prepared.ctx.as_ref().map(|c|json!({"task":c.task,"sourceKind":c.kind,"clientId":c.client})),
        "historicalProvenanceVerified":false,
        "approved":false,"decisionChanged":false,"eligibleForAutomaticDecision":false}),profiles[selected]))
}
#[cfg(test)]
fn fit_both(payload:&Value)->Result<Value,String>{
    fit_selected_both(&prepare_orders(payload,true,None)?,None)
}
fn fit_selected_both(prepared:&PreparedOrders<'_>,ledger:Option<&BTreeMap<String,Value>>)->Result<Value,String>{
    fit_probability_replay(prepared,ledger,true,None)?.diagnostic()
}
enum FitReplay{
    Evaluated(Value),
    Deferred(&'static str),
}
impl FitReplay{
    fn diagnostic(self)->Result<Value,String>{
        match self{Self::Evaluated(value)=>Ok(value),Self::Deferred(reason)=>Err(reason.into())}
    }
}
const INITIAL_MIN_ORDERS:usize=10;
fn initial_order_count_insufficient(n:usize)->bool{n<3*INITIAL_MIN_ORDERS}
fn initial_review_now()->Result<Date,String>{
    // The shared regression crate does not enable chrono's clock feature.
    let now=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
        .map_err(|_|"현재 시각 오류")?;
    let seconds=i64::try_from(now.as_secs()).map_err(|_|"현재 시각 범위 오류")?;
    Ok(chrono::DateTime::<chrono::Utc>::from_timestamp(seconds,now.subsec_nanos())
        .ok_or("현재 시각 변환 오류")?.fixed_offset())
}
// The native adapter supplies an upper bound, not verified labels.
pub(super) fn initial_source_upper_bound(n:usize)->Result<Option<Value>,String>{
    if !initial_order_count_insufficient(n){return Ok(None);}
    let mut review=initial_review_summary(None,&initial_review_now()?);
    review["reason"]=json!("insufficient_source_order_upper_bound");
    review["sourceUpperBoundOrders"]=json!(n);
    Ok(Some(insufficient_initial_review(review,json!({
        "scope":"all_initial_cohorts","status":"not_read","requestedOrders":0,
        "preLedgerSelectedOrders":Value::Null,"verifiedContextOrders":Value::Null,
        "excludedUnverifiedOrEmptyContext":Value::Null,
        "excludedUnverified":Value::Null,"excludedEmptyContext":Value::Null
    }))))
}

// Initial review verifies all retained cohorts; explicit-boundary diagnostics
// verify only the selected training orders. Caller JSON cannot impersonate the ledger.
#[cfg(test)]
pub(super) fn fit_native(payload:&Value,
    read_facts:impl FnOnce(&[&Value],&Value)->Result<BTreeMap<String,Value>,String>)->Result<Value,String>{
    let initial_as_of=native_initial_time(payload)?;
    let prepared=prepare_orders(payload,true,initial_as_of.as_ref())?;
    fit_native_prepared(prepared,initial_as_of,read_facts,None,&mut None,None,&mut Vec::new())
}
fn native_initial_time(payload:&Value)->Result<Option<Date>,String>{
    // Only the native sealed-ledger diagnostic accepts initial review.
    // It cannot approve a policy or treat caller timestamps as history.
    Ok(if payload["initialReview"]==true{
        if ["calibrationFrom","validationFrom","evaluationAsOf"].iter().any(|key|payload.get(*key).is_some()){
            return Err("초기 적합 검토에는 수동 시간 경계를 지정하지 않습니다.".into());
        }
        if payload["task"]!="type"{return Err("초기 적합 검토는 검증된 확인 요청 유형부터 지원합니다.".into());}
        Some(initial_review_now()?)
    }else{None})
}
pub struct InitialFitReview<'a>{
    common:VerifiedOrders<'a>,as_of:Date,
}
pub(super) fn prepare_initial_fit_review(payload:&Value)->Result<InitialFitReview<'_>,String>{
    let as_of=native_initial_time(payload)?.ok_or("자동 적합은 초기 검토만 지원합니다.")?;
    let catalogs=frozen_catalogs(payload)?;
    let mut orders=Vec::new();
    let (_,exclusion_reasons)=verify_orders(payload,&catalogs,true,Some(&as_of),None,
        |order,_|{orders.push(order);Ok(())})?;
    let common=VerifiedOrders{pattern:&payload["pattern"],orders,exclusion_reasons};
    Ok(InitialFitReview{common,as_of})
}
#[cfg(test)]
pub(super) fn fit_native_review<'src,'q>(payload:&'src Value,review:Option<&mut InitialFitReview<'src>>,
    query:&'q Value,consume:bool,
    read_facts:impl FnOnce(&[&Value],&Value)->Result<BTreeMap<String,Value>,String>,
    reserve:impl FnMut(&str,&BTreeSet<String>,bool)->Result<bool,String>)->Result<Value,String> where 'src:'q{
    Ok(fit_native_review_bound(payload,review,query,consume,&BTreeSet::new(),read_facts,reserve,|_,_|Ok(Vec::new()))?.report)
}
// Internal result, not a caller-supplied candidate JSON. The membership is
// from the actual final split; the native writer can consume it directly.
pub struct BoundFitReview{
    pub report:Value,
    // Actual fit/selection and validation consumers. The complete
    // reserved cohort remains in cohortOrderHashes for independence.
    pub members:Option<[BTreeMap<String,Value>;3]>,
    // Actual current policies used as the comparison reference; the
    // native writer checks these exact references before any replacement.
    pub current_inputs:Vec<(Option<String>,String)>,
}
pub(super) fn fit_native_review_bound<'src,'q>(payload:&'src Value,review:Option<&mut InitialFitReview<'src>>,
    query:&'q Value,consume:bool,consumed_holdouts:&BTreeSet<String>,
    read_facts:impl FnOnce(&[&Value],&Value)->Result<BTreeMap<String,Value>,String>,
    mut reserve:impl FnMut(&str,&BTreeSet<String>,bool)->Result<bool,String>,
    mut load_current:impl FnMut(&Value,Option<&str>)->Result<Vec<StoredTypePolicy>,String>)
    ->Result<BoundFitReview,String> where 'src:'q{
    if query["task"]!="type"{return Err("자동 적합은 초기 검토만 지원합니다.".into());}
    let (mut prepared,as_of)=if let Some(review)=review{
        {
            let as_of=review.as_of.clone();
            (select_orders(&mut review.common,query,consume,true)?,as_of)
        }
    }else{
        let as_of=native_initial_time(payload)?.ok_or("자동 적합은 초기 검토만 지원합니다.")?;
        (prepare_orders_for(payload,query,true,Some(&as_of),true)?,as_of)
    };
    // Previously consumed validation orders cannot enter any new cohort.
    // Apply before ledger access and the unchanged chronological split.
    let before=prepared.orders.len();
    if !consumed_holdouts.is_empty(){
        prepared.orders.retain(|order|{
            let id=order.entry["sourceOrder"]["id"].as_str().expect("verified order ID");
            !consumed_holdouts.contains(&format!("{:x}",Sha256::digest(id.as_bytes())))
        });
    }
    let excluded=before-prepared.orders.len();
    if excluded>0{
        prepared.excluded+=excluded;
        *prepared.exclusion_reasons.entry("previously_consumed_holdout".into()).or_default()+=excluded;
    }
    let mut members=None;
    let mut current_inputs=Vec::new();
    let mut report=fit_native_prepared(prepared,Some(as_of),read_facts,Some(&mut reserve),&mut members,Some(&mut load_current),&mut current_inputs)?;
    if excluded>0{report["ledgerCoverage"]["excludedPreviouslyConsumedHoldout"]=json!(excluded);}
    Ok(BoundFitReview{report,members,current_inputs})
}
fn fit_native_prepared(mut prepared:PreparedOrders<'_>,initial_as_of:Option<Date>,
    read_facts:impl FnOnce(&[&Value],&Value)->Result<BTreeMap<String,Value>,String>,
    reserve:Option<&mut dyn FnMut(&str,&BTreeSet<String>,bool)->Result<bool,String>>,
    members:&mut Option<[BTreeMap<String,Value>;3]>,
    load_current:Option<&mut dyn FnMut(&Value,Option<&str>)->Result<Vec<StoredTypePolicy>,String>>,
    current_inputs:&mut Vec<(Option<String>,String)>)->Result<Value,String>{
    if let Some(as_of)=initial_as_of.as_ref(){
        if let Some(review)=initial_review_before_ledger(&prepared,as_of){
            return Ok(review);
        }
    }
    let ctx=prepared.ctx.as_ref().ok_or("관계 학습 문맥 누락")?;
    let training=prepared.orders.iter().filter(|o|o.part==Cohort::Training)
        .map(|o|&o.entry["sourceOrder"]).collect::<Vec<_>>();
    let requested=training.len();
    let ledger=read_facts(&training,&ctx.key())?;
    let empty_context=training.iter().filter(|o|o["id"].as_str().and_then(|id|ledger.get(id))
        .is_some_and(Value::is_null)).count();
    prepared.orders.retain(|o|o.part!=Cohort::Training||
        o.entry["sourceOrder"]["id"].as_str().and_then(|id|ledger.get(id)).is_some_and(Value::is_object));
    let accepted=prepared.orders.iter().filter(|o|o.part==Cohort::Training).count();
    prepared.excluded+=requested-accepted;
    if requested>accepted+empty_context{
        prepared.exclusion_reasons.insert("unverified_ledger".into(),requested-accepted-empty_context);
    }
    if empty_context>0{prepared.exclusion_reasons.insert("empty_ledger_context".into(),empty_context);}
    let mut coverage=json!({"verifiedContextOrders":accepted,"excludedUnverifiedOrEmptyContext":requested-accepted,
        "excludedUnverified":requested-accepted-empty_context,"excludedEmptyContext":empty_context});
    if let Some(as_of)=initial_as_of{
        coverage["requestedOrders"]=json!(requested);
        coverage["scope"]=json!("all_initial_cohorts");
        let review=initial_cohorts(&mut prepared,&as_of)?;
        if review["ready"]!=true{
            return Ok(insufficient_initial_review(review,coverage));
        }
        let mut result=if let Some(reserve)=reserve{
            // The same input identity and eligibility check protect both
            // preflight (no write) and reservation (before holdout replay).
            // The comparison reference is part of the actual input, not
            // an after-reservation choice. No lookup for insufficient
            // cohorts; an unavailable current reference is not first approval.
            let client=prepared.ctx.as_ref().ok_or("관계 학습 문맥 누락")?.client;
            let current=if let Some(load)=load_current{load(prepared.pattern,client)?}else{Vec::new()};
            let (input,mut holdout)=automatic_review_identity(&prepared,&ledger,&current)?;
            // Preflight the existing completed identity, not every possible
            // validation order before a calibration scope has been selected.
            if !reserve(&input,&BTreeSet::new(),false)?{
                let mut blocked=review;
                blocked["ready"]=json!(false);
                blocked["reason"]=json!("unchanged_input_or_consumed_holdout");
                return Ok(insufficient_initial_review(blocked,coverage));
            }
            let replay={
                let mut reserve_candidate=|selected:&BTreeSet<String>|reserve(&input,selected,true);
                fit_probability_replay_current(&prepared,Some(&ledger),true,Some(&mut reserve_candidate),&current,Some(&mut holdout),members)?
            };
            let mut evaluated=match replay{
                FitReplay::Evaluated(value)=>value,
                FitReplay::Deferred(reason)=>{
                    let mut blocked=review;
                    blocked["ready"]=json!(false);
                    blocked["reason"]=json!(reason);
                    return Ok(insufficient_initial_review(blocked,coverage));
                }
            };
            evaluated["automaticReviewInput"]=json!(input);
            // Only retain membership for an actually applicable frozen candidate.
            if let Some(candidate)=evaluated["probability"]["approvalReview"]["frozenCandidate"].as_object_mut(){
                candidate.insert("cohortOrderHashes".into(),candidate_cohort_hashes(&prepared,holdout)?);
                let actual=members.as_ref().ok_or("적합에 사용된 집단 누락")?;
                // Seal actual consumers separately from the exact reserved
                // cohort; never undo durable consumption after reservation.
                let mut digests=serde_json::Map::new();
                for (role,part) in ["training","calibration","validation"].into_iter().zip(actual){
                    digests.insert(role.to_owned(),json!(evidence_digest(&json!(part))?));
                }
                candidate.insert("usedCohortDigests".into(),Value::Object(digests));
                current_inputs.extend(current.iter().map(|p|(p.client.clone(),p.reference_digest.clone())));
            }
            evaluated
        }else{fit_selected_both(&prepared,Some(&ledger))?};
        result["initialReview"]=review;
        result["ledgerCoverage"]=coverage;
        return Ok(result);
    }
    coverage["requestedTrainingOrders"]=json!(requested);
    let mut result=fit_selected_both(&prepared,Some(&ledger))?;
    result["ledgerCoverage"]=coverage;
    Ok(result)
}

// The trusted native adapter supplies frozen catalogs by digest. The
// selected labels and replay inputs are the actual consumption boundary.
fn automatic_review_identity(prepared:&PreparedOrders<'_>,ledger:&BTreeMap<String,Value>,current:&[StoredTypePolicy])
    ->Result<(String,BTreeSet<String>),String>{
    let ctx=prepared.ctx.as_ref().ok_or("적합 문맥 누락")?;
    let mut digest=Sha256::new();
    // A changed policy must not retry an old reserved holdout as identical input.
    // v10 binds the actual-impact reservation rule. Older reservations
    // cannot retry as identical input; existing used_holdout remains binding.
    digest.update(b"bando-initial-fit-review-v10\0");
    digest.update(ctx.key().to_string().as_bytes());
    if !current.is_empty(){
        digest.update(b"\0current-approval-reference\0");
        // Native loader returns exact-client then general; stable sort
        // also prevents an equivalent reference order changing identity.
        let mut references=current.iter().map(|p|(p.client.as_deref(),p.reference_digest.as_str())).collect::<Vec<_>>();
        references.sort_unstable();
        let encoded=serde_json::to_vec(&references).map_err(|e|e.to_string())?;
        digest.update((encoded.len() as u64).to_le_bytes());
        digest.update(encoded);
    }
    let mut orders=prepared.orders.iter().collect::<Vec<_>>();
    orders.sort_by(|a,b|a.entry["sourceOrder"]["id"].as_str().cmp(&b.entry["sourceOrder"]["id"].as_str()));
    let mut holdout=BTreeSet::new();
    for order in orders{
        let source=&order.entry["sourceOrder"];
        let id=source["id"].as_str().ok_or("적합 주문 ID 누락")?;
        let part=match order.part{Cohort::Training=>"training",Cohort::Calibration=>"calibration",Cohort::Validation=>"validation"};
        let catalog=&source["confirmationSnapshot"]["recognitionBaseline"]["initialAnalysis"]["recognitionContext"]["catalogInputDigest"];
        if catalog.as_str().is_none_or(|v|v.len()!=64){return Err("자동 적합 동결 카탈로그 지문 누락".into());}
        let counts=if order.part==Cohort::Training{ledger.get(id)}else{None};
        let mut entry=serde_json::to_vec(&(id,part,&order.entry["analysisAt"],&source["confirmedAt"],
            catalog,order.raw,&order.client,&order.labels,counts)).map_err(|e|e.to_string())?;
        // Extend the existing tuple's JSON array with its last v6 field.
        if entry.pop()!=Some(b']'){return Err("적합 입력 직렬화 오류".into());}
        entry.extend_from_slice(b",[");
        for (i,observation) in order.protected_observations.iter().enumerate(){
            if i>0{entry.push(b',');}
            write_protection_input(&mut entry,observation).map_err(|e|e.to_string())?;
        }
        entry.extend_from_slice(b"]]");
        digest.update((entry.len() as u64).to_le_bytes());
        digest.update(entry);
        if order.part==Cohort::Validation{
            holdout.insert(format!("{:x}",Sha256::digest(id.as_bytes())));
        }
    }
    Ok((format!("{:x}",digest.finalize()),holdout))
}
fn candidate_cohort_hashes(prepared:&PreparedOrders<'_>,holdout:BTreeSet<String>)->Result<Value,String>{
    let mut used:[BTreeSet<String>;2]=Default::default();
    for order in &prepared.orders{
        let i=match order.part{Cohort::Training=>0,Cohort::Calibration=>1,Cohort::Validation=>continue};
        let id=order.entry["sourceOrder"]["id"].as_str().ok_or("적합 주문 ID 누락")?;
        used[i].insert(format!("{:x}",Sha256::digest(id.as_bytes())));
    }
    Ok(json!({"training":used[0],"calibration":used[1],"validation":holdout}))
}

fn insufficient_initial_review(review:Value,coverage:Value)->Value{
    json!({"status":"insufficient_initial_review_data","feature":Value::Null,
        "probability":{"status":"diagnostic_only","proposal":Value::Null,
            "historicalProvenanceVerified":false,"representativeLabelsVerified":false,
            "approved":false,"decisionChanged":false,"activeBlendWeight":0.0,
            "eligibleForAutomaticDecision":false},
        "initialReview":review,"ledgerCoverage":coverage})
}

fn initial_review_summary(eligible_orders:Option<usize>,as_of:&Date)->Value{
    json!({"ready":false,"eligibleOrders":eligible_orders,"evaluationAsOf":as_of.to_rfc3339(),
        "minimumRequestedTrainingOrders":INITIAL_MIN_ORDERS,"minimumCalibrationOrders":INITIAL_MIN_ORDERS,
        "minimumValidationOrders":INITIAL_MIN_ORDERS,
        "adoptionAuthorized":false})
}

// Excluding orders cannot increase either the total or the number of
// independent orders with a verified requested-type choice. These are
// necessary conditions only; leave the final split to initial_cohorts.
fn initial_review_before_ledger(prepared:&PreparedOrders<'_>,as_of:&Date)->Option<Value>{
    let n=prepared.orders.len();
    let reason=if initial_order_count_insufficient(n){
        "insufficient_independent_orders_for_split"
    }else if prepared.orders.iter().filter(|o|
        o.labels.iter().any(learning_context::requested_type))
        .take(INITIAL_MIN_ORDERS).count()<INITIAL_MIN_ORDERS{
        "insufficient_requested_type_orders_before_ledger"
    }else{return None;};
    let mut review=initial_review_summary(None,as_of);
    review["reason"]=json!(reason);
    review["preLedgerSelectedOrders"]=json!(n);
    Some(insufficient_initial_review(review,json!({
        "scope":"all_initial_cohorts","status":"not_read","requestedOrders":0,
        "preLedgerSelectedOrders":n,"verifiedContextOrders":Value::Null,
        "excludedUnverifiedOrEmptyContext":Value::Null,
        "excludedUnverified":Value::Null,"excludedEmptyContext":Value::Null
    })))
}

// Approved initial review only: 60/20/20 by eligible independent
// orders, with no movement of an order across a time boundary.
// The original cohort function remains the authority for membership.
fn initial_cohorts(prepared:&mut PreparedOrders<'_>,as_of:&Date)->Result<Value,String>{
    let n=prepared.orders.len();
    let mut review=initial_review_summary(Some(n),as_of);
    // Three disjoint groups of ten require at least thirty orders.
    // The actual split counts below decide readiness; rounding may
    // allow both twenty-percent cohorts to reach ten before fifty.
    if initial_order_count_insufficient(n){
        review["reason"]=json!("insufficient_independent_orders_for_split");
        return Ok(review);
    }
    prepared.orders.sort_by_key(|o|date(&o.entry["analysisAt"]));
    let calibration=date(&prepared.orders[n*3/5].entry["analysisAt"]).ok_or("보정 시작 시각 누락")?;
    let validation=date(&prepared.orders[n*4/5].entry["analysisAt"]).ok_or("검증 시작 시각 누락")?;
    if calibration>=validation{
        review["reason"]=json!("cohort_boundaries_not_distinct");
        return Ok(review);
    }
    review["calibrationFrom"]=json!(calibration.to_rfc3339());
    review["validationFrom"]=json!(validation.to_rfc3339());
    prepared.orders.retain_mut(|o|{
        let (Some(start),Some(end))=(date(&o.entry["analysisAt"]),date(&o.entry["sourceOrder"]["confirmedAt"]))else{return false;};
        let Some(part)=cohort(&start,&end,&calibration,&validation,as_of)else{return false;};
        o.part=part;
        if part!=Cohort::Validation{o.protected_observations=Vec::new();}
        true
    });
    let crossed=n-prepared.orders.len();
    prepared.excluded+=crossed;
    if crossed>0{*prepared.exclusion_reasons.entry("outside_or_crossing_cohort".into()).or_default()+=crossed;}
    // Observe actual assigned cohorts in the existing opt-in native test.
    // No operational telemetry or new retained evidence.
    #[cfg(test)]
    APPROVAL_REPLAY_COUNTS.with(|counts|{
        if counts.borrow().is_some(){
            let hashes=|part|prepared.orders.iter().filter(|o|o.part==part).map(|o|
                format!("{:x}",Sha256::digest(o.entry["sourceOrder"]["id"].as_str().unwrap().as_bytes())))
                .collect::<BTreeSet<_>>();
            println!("native-cohort-selection={}",json!({"T":hashes(Cohort::Training),
                "C":hashes(Cohort::Calibration),"V":hashes(Cohort::Validation)}));
        }
    });
    let count=|part|prepared.orders.iter().filter(|o|o.part==part).count();
    let requested=prepared.orders.iter().filter(|o|o.part==Cohort::Training&&
        o.labels.iter().any(learning_context::requested_type)).count();
    let (training,calibration_count,validation_count)=(count(Cohort::Training),count(Cohort::Calibration),count(Cohort::Validation));
    let ready=requested>=INITIAL_MIN_ORDERS&&calibration_count>=INITIAL_MIN_ORDERS&&validation_count>=INITIAL_MIN_ORDERS;
    review["trainingOrders"]=json!(training);
    review["requestedTrainingOrders"]=json!(requested);
    review["calibrationOrders"]=json!(calibration_count);
    review["validationOrders"]=json!(validation_count);
    review["excludedCrossingOrders"]=json!(crossed);
    review["ready"]=json!(ready);
    if !ready{review["reason"]=json!("insufficient_eligible_cohort_orders");}
    else{
        for order in prepared.orders.iter_mut().filter(|o|o.part==Cohort::Validation){
            prepare_exact_protection(order);
        }
    }
    Ok(review)
}
// F01: a single exact pattern and three disjoint chronological cohorts.
// Both analysis and confirmation must belong to the same interval.
type Date=chrono::DateTime<chrono::FixedOffset>;
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum Cohort{Training,Calibration,Validation}
fn cohort(start:&Date,end:&Date,calibration:&Date,validation:&Date,as_of:&Date)->Option<Cohort>{
    if start>=end||end>=as_of{return None;}
    if end<calibration{return Some(Cohort::Training);}
    if start>=calibration&&end<validation{return Some(Cohort::Calibration);}
    if start>=validation{return Some(Cohort::Validation);}
    None
}
struct RelationContext<'a>{
    pattern:&'a Value,
    task:&'a str,
    kind:&'a str,
    client:Option<&'a str>,
}
fn structural_task(task:&str)->Option<&'static str>{
    Some(match task{
        "whole_order"=>"whole_order","partial_order"=>"partial_order",
        "line_distance"=>"line_distance","character_distance"=>"character_distance",
        "paragraph_distance"=>"paragraph_distance","repeat"=>"repeat",
        _=>return None,
    })
}
pub(super) fn type_trial(task:&str)->bool{task=="type"||structural_task(task).is_some()}
fn relation_context<'a>(payload:&'a Value,pattern:&'a Value)->Result<RelationContext<'a>,String>{
    let task=payload["task"].as_str().ok_or("학습 유형 누락")?;
    let kind=if type_trial(task)||matches!(task,"product"|"variant"|"quantity"){
        if !payload["sourceKind"].is_null(){return Err("값 학습 문맥에는 sourceKind를 지정하지 않습니다.".into());}
        ""
    }else{
        let kind=payload["sourceKind"].as_str().ok_or("원문 유형 누락")?;
        if !matches!((task,kind),("recipient_ownership","address"|"phone"|"mobile")|
            ("product_ownership","product")|("quantity_link","quantity")){
            return Err("현재 검증이 지원하는 학습 문맥이 아닙니다.".into());
        }
        kind
    };
    let client=if payload["clientId"].is_null(){None}else{
        Some(payload["clientId"].as_str().filter(|s|!s.is_empty()).ok_or("거래처 문맥 오류")?)
    };
    Ok(RelationContext{pattern,task,kind,client})
}
impl RelationContext<'_>{
    fn key(&self)->Value{
        let feature=if self.kind.is_empty(){Value::Null}else{json!({"sourceKind":self.kind})};
        json!({"pattern":self.pattern,"task":self.task,"feature":feature,"client":self.client})
    }
    fn probability_supported(&self)->bool{
        type_trial(self.task)||matches!(self.task,"recipient_ownership"|"product_ownership")
    }
    fn matches(&self,o:&Value)->bool{
        o["task"]==(if type_trial(self.task){"type"}else{self.task})&&
            (self.kind.is_empty()||o["sourceKind"]==self.kind)&&
            o["eligibleForCandidateLearning"]==true&&
            matches!(o["outcome"].as_str(),Some("explicit_correction_observed"|"unchanged_observed"))&&
            (self.client.is_none()||o["outcome"]!="explicit_correction_observed"||
                o["auditClientId"].as_str()==self.client&&o["auditClientSelection"]=="MANUAL")
    }
}
#[derive(Default)]
struct Support{weak:u64,positive:u64,negative:u64}
type Supports=BTreeMap<String,Support>;

// Use the existing per-order contribution, not a new observation
// classifier, and never pool different patterns or client contexts.
fn add_training(order:&Value,ctx:&RelationContext<'_>,out:Option<&mut Supports>)->Result<bool,String>{
    let report=learning_context::summarize_confirmation(order)?;
    if report["auditCoverage"]["verifiedManifestOrders"]!=1{return Ok(false);}
    let key=ctx.key();
    let Some(row)=report["fieldContextStatistics"].as_array().into_iter().flatten().find(|row|
        row["key"].as_str().and_then(|s|serde_json::from_str::<Value>(s).ok()).as_ref()==Some(&key))
        else{return Ok(false);};
    add_candidate_orders(&row["counts"],out)
}
fn add_candidate_orders(counts:&Value,mut out:Option<&mut Supports>)->Result<bool,String>{
    let mut present=false;
    for (metric,which) in [("weakCandidateOrders",0),("explicitPositiveCandidateOrders",1),
        ("explicitNegativeCandidateOrders",2)]{
        let map=counts[metric].as_object().ok_or("학습 후보별 주문 수 누락")?;
        // Each input is one unique confirmed order.
        if map.values().any(|v|v.as_u64()!=Some(1)){return Err("독립 주문 기여량 규격 오류".into());}
        for name in map.keys(){
            if let Some(out)=out.as_deref_mut(){
                let fact=out.entry(name.clone()).or_default();
                match which{0=>fact.weak+=1,1=>fact.positive+=1,_=>fact.negative+=1}
            }
            present=true;
        }
    }
    Ok(present)
}

struct ProbabilitySample{
    base:Vec<f64>,
    labels:Vec<String>,
    truth:usize,
    strong:bool,
    // Only automatic calibration selection consumes this flag.
    requested_type:bool,
    structural_strong:Option<bool>,
    complete_support:bool,
    baseline_confirmed:bool,
    blended_confirmed:Option<bool>,
    feature_confirmed:Option<bool>,
}
// Consume the chosen evaluator's eligible competition directly, not trace.
fn matching_competition<'a>(units:&[u16],inputs:&'a Value,o:&Value)->Option<&'a Value>{
    let source=observations::position(units,&o["source"])?;
    let mut matches=inputs.as_array()?.iter().filter(|input|
        (input["task"]==o["task"]||
            o["task"]=="type"&&input["task"].as_str().is_some_and(type_trial))&&
        (o["task"]=="type"||input["sourceKind"]==o["sourceKind"])&&
        observations::position(units,&input["source"])==Some(source));
    let input=matches.next()?;
    matches.next().is_none().then_some(input)
}
// The wire carries the local conditions, not the full record-composition
// hypotheses. Equality here is deliberately NOT full composition identity.
fn same_local_competition(a:&Value,b:&Value)->Option<bool>{
    // A type input represents only the isolated same-span eligible
    // alternatives. Do not fabricate relationship support arrays.
    if [a,b].iter().all(|v|v["task"].as_str().is_some_and(type_trial)){
        if ![a,b].iter().all(|v|v["targets"].as_array().is_some_and(|t|t.len()>=2)){return None;}
        return Some(["task","sourceKind","source","targets"].iter().all(|key|a[*key]==b[*key]));
    }
    if ![a,b].iter().all(|input|input["targets"].as_array().is_some_and(|targets|
        targets.len()>=2&&input["localConfirmationSupport"].as_array()
            .is_some_and(|support|support.len()==targets.len()))){return None;}
    Some(["task","sourceKind","source","targets","localConfirmationSupport"].iter()
        .all(|key|a[*key]==b[*key]))
}
fn common_sample(units:&[u16],out:&Value,o:&Value,baseline_confirmed:bool,
    verify_structure:impl FnOnce(&str,&Value)->Option<bool>)->Option<ProbabilitySample>{
    let input=matching_competition(units,&out["competitionInputs"],o)?;
    let candidates=input["targets"].as_array()?;
    let truth=if o["task"]=="type"{
        let expected=o["finalCandidates"].as_array().filter(|a|a.len()==1)?[0].as_str()?;
        candidates.iter().position(|a|
            a["candidateRole"].as_str().or_else(||a["label"].as_str())==Some(expected))?
    }else{
        let target=observations::position(units,&o["finalAnchor"])?;
        candidates.iter().position(|a|observations::position(units,a)==Some(target))?
    };
    let labels=candidates.iter().map(|a|a["label"].as_str().map(str::to_owned))
        .collect::<Option<Vec<_>>>()?;
    let expected=candidates[truth]["candidateRole"].as_str().unwrap_or(&labels[truth]);
    if o["finalCandidates"]!=json!([expected]){return None;}
    let structural_strong=if let Some(task)=input["task"].as_str().and_then(structural_task){
        // This is read-only mathematical truth. It never reaches
        // the candidate producer, ranking policy, or training counts.
        Some(verify_structure(task,&candidates[truth])?)
    }else{None};
    let base=base_distribution(&candidates.iter().map(|a|a["score"].as_i64())
        .collect::<Option<Vec<_>>>()?)?;
    Some(ProbabilitySample{base,labels,truth,strong:o["outcome"]=="explicit_correction_observed",
        requested_type:false,structural_strong,complete_support:o["task"]=="type",
        baseline_confirmed,blended_confirmed:None,feature_confirmed:None})
}
fn base_distribution(scores:&[i64])->Option<Vec<f64>>{
    let max=*scores.iter().max()? as f64;
    let mut base=scores.iter().map(|&score|
        ((score as f64-max)/weights::SCALE as f64).exp()).collect::<Vec<_>>();
    let sum=base.iter().sum::<f64>();
    for x in &mut base{*x/=sum;}
    probability::valid_distribution(&base,scores.len()).then_some(base)
}
// Trial support distribution. These are not occurrence probabilities:
// the neutral pseudocount and relative weak credit are diagnostic
// hypotheses, fitted/checked only on disjoint calibration/validation.
fn support_covered(labels:&[String],counts:&Supports,complete:bool)->bool{
    if complete{labels.iter().all(|k|counts.contains_key(k))}
    else{labels.iter().any(|k|counts.contains_key(k))}
}
fn learning_distribution(labels:&[String],counts:&Supports,weak:f64,complete:bool)->Option<Vec<f64>>{
    if !support_covered(labels,counts,complete){return None;}
    let mut v=labels.iter().map(|k|counts.get(k).map_or(1.0,|c|
        (1.0+c.positive as f64+weak*c.weak as f64)/(1.0+c.negative as f64))).collect::<Vec<_>>();
    let sum=v.iter().sum::<f64>();
    for p in &mut v{*p/=sum;}
    probability::valid_distribution(&v,labels.len()).then_some(v)
}
#[derive(Clone,Copy,Default)]
struct Decisions{
    correct:usize,wrong:usize,unresolved:usize,failed:usize,fallback:usize,
    applied:usize,no_support:usize,no_fit:usize,zero_weight:usize,not_applied:usize,not_observed:usize,
    replay_same:usize,replay_changed:usize,replay_baseline_failed:usize,
    local_match:usize,local_different:usize,local_unknown:usize,
    baseline_incorrect_to_correct:usize,baseline_correct_to_incorrect:usize,
    wrong_to_correct:usize,unresolved_to_correct:usize,correct_to_wrong:usize,correct_to_unresolved:usize,
    new_analysis_failure:usize,applied_improvement:usize,
}
impl Decisions{
    fn record(&mut self,value:Result<Option<bool>,()>,fallback:bool){
        match value{Ok(Some(true))=>self.correct+=1,Ok(Some(false))=>self.wrong+=1,
            Ok(None)=>self.unresolved+=1,Err(())=>self.failed+=1}
        self.fallback+=usize::from(fallback);
    }
    fn add(&mut self,other:Self){
        self.correct+=other.correct;self.wrong+=other.wrong;self.unresolved+=other.unresolved;
        self.failed+=other.failed;self.fallback+=other.fallback;
        self.applied+=other.applied;self.no_support+=other.no_support;
        self.no_fit+=other.no_fit;self.zero_weight+=other.zero_weight;
        self.not_applied+=other.not_applied;self.not_observed+=other.not_observed;
        self.replay_same+=other.replay_same;self.replay_changed+=other.replay_changed;
        self.replay_baseline_failed+=other.replay_baseline_failed;
        self.local_match+=other.local_match;self.local_different+=other.local_different;
        self.local_unknown+=other.local_unknown;
        self.baseline_incorrect_to_correct+=other.baseline_incorrect_to_correct;
        self.baseline_correct_to_incorrect+=other.baseline_correct_to_incorrect;
        self.wrong_to_correct+=other.wrong_to_correct;
        self.unresolved_to_correct+=other.unresolved_to_correct;
        self.correct_to_wrong+=other.correct_to_wrong;
        self.correct_to_unresolved+=other.correct_to_unresolved;
        self.new_analysis_failure+=other.new_analysis_failure;
        self.applied_improvement+=other.applied_improvement;
    }
    // Correctness here includes unresolved and failed analyses as not
    // correct; the existing decision totals retain those distinctions.
    fn record_correctness_change(&mut self,baseline:Result<Option<bool>,()>,
        candidate:Result<Option<bool>,()>,applied:bool)->bool{
        let improved=candidate==Ok(Some(true));
        let was_correct=baseline==Ok(Some(true));
        self.baseline_incorrect_to_correct+=usize::from(!was_correct&&improved);
        self.baseline_correct_to_incorrect+=usize::from(was_correct&&!improved);
        self.wrong_to_correct+=usize::from(baseline==Ok(Some(false))&&improved);
        self.unresolved_to_correct+=usize::from(baseline==Ok(None)&&improved);
        self.correct_to_wrong+=usize::from(was_correct&&candidate==Ok(Some(false)));
        self.correct_to_unresolved+=usize::from(was_correct&&candidate==Ok(None));
        self.new_analysis_failure+=usize::from(baseline.is_ok()&&candidate.is_err());
        // Local application and improvement must belong to the same
        // observation. A failed baseline is not a verified wrong decision.
        let applied_improvement=applied&&improved&&matches!(baseline,Ok(Some(false)|None));
        self.applied_improvement+=usize::from(applied_improvement);
        applied_improvement
    }
    fn correctness_change_wire(&self)->Value{
        json!({"baselineNotCorrectToCorrect":self.baseline_incorrect_to_correct,
            "baselineCorrectToNotCorrect":self.baseline_correct_to_incorrect,
            "baselineWrongToCorrect":self.wrong_to_correct,
            "baselineUnconfirmedToCorrect":self.unresolved_to_correct,
            "baselineAnalysisFailedToCorrect":self.baseline_incorrect_to_correct-self.wrong_to_correct-self.unresolved_to_correct,
            "baselineCorrectToWrong":self.correct_to_wrong,
            "baselineCorrectToUnconfirmed":self.correct_to_unresolved,
            "baselineCorrectToAnalysisFailed":self.baseline_correct_to_incorrect-self.correct_to_wrong-self.correct_to_unresolved,
            "newAnalysisFailure":self.new_analysis_failure,
            "selectedLocalAppliedImprovement":self.applied_improvement})
    }
    // Application refers only to the chosen local competition. A policy
    // can participate in a discarded composition without appearing here.
    fn record_application<T:PartialEq>(&mut self,status:&str,compare_local:bool,local:Option<bool>,
        baseline:Option<&Option<T>>,target:Option<&Option<T>>){
        if target.is_none(){return;} // failed analysis is counted separately
        match status{
            "applied"=>self.applied+=1,
            "insufficient_support"=>self.no_support+=1,
            "no_fit"=>self.no_fit+=1,
            "zero_weight"=>self.zero_weight+=1,
            "not_applied"=>self.not_applied+=1,
            _=>self.not_observed+=1,
        }
        if compare_local{
            // An independent combined replay may retain or change a
            // relationship even without a selected local policy match.
            match baseline{None=>self.replay_baseline_failed+=1,
                Some(_) if baseline==target=>self.replay_same+=1,
                Some(_)=>self.replay_changed+=1}
            match local{Some(true)=>self.local_match+=1,Some(false)=>self.local_different+=1,
                None=>self.local_unknown+=1}
        }
    }
    fn application_wire(&self)->Value{
        json!({"selectedLocalPolicyApplied":self.applied,"selectedLocalInsufficientSupport":self.no_support,
            "noFittedPolicy":self.no_fit,"zeroWeight":self.zero_weight,"selectedLocalPolicyNotApplied":self.not_applied,
            "selectedLocalCompetitionUnavailable":self.not_observed,
            "replayedFinalTargetUnchanged":self.replay_same,"replayedFinalTargetChanged":self.replay_changed,
            "replayBaselineAnalysisFailed":self.replay_baseline_failed,
            "analysisFailed":self.failed,
            "localCompetitionComparison":{"matched":self.local_match,"different":self.local_different,
                "unverified":self.local_unknown,
                "notCompared":self.correct+self.wrong+self.unresolved+self.failed
                    -self.local_match-self.local_different-self.local_unknown,
                "fullCompositionIdentityVerified":false}})
    }
    fn wire(&self,total:usize)->Value{
        json!({"total":total,"correct":self.correct,"incorrect":self.wrong,
            "unconfirmed":self.unresolved,"analysisFailed":self.failed,"baselineFallback":self.fallback,
            "agreement":(total>0).then(||self.correct as f64/total as f64)})
    }
}
#[derive(Default)]
struct ProbabilityOrder{
    samples:Vec<ProbabilitySample>,
    eligible:[usize;2],
    // baseline, feature, combination, each with weak/strong observations
    decisions:[[Decisions;2];3],
    // One occurrence per exact role competition per independent order.
    requested_improved_scopes:BTreeSet<u16>,
    replacement_improved:usize,
    protected_baseline_correct:usize,
    protected_regressions:usize,
    current_regressions:usize,
    current_comparison_failed:bool,
    calibration_observations:Vec<usize>,
    // None means the common trial could not establish the impact.
    replacement_impact:Option<bool>,
    independence_failed:bool,
}
// A general replacement can be the fallback behind an unchanged exact
// client policy. Credit only the replaced policy, not the retained one.
fn replacement_application(status:Option<&str>,retained_primary:bool)->&'static str{
    match status{
        Some("applied") if !retained_primary=>"applied",
        Some("fallback_applied") if retained_primary=>"applied",
        Some("applied"|"fallback_applied"|"not_applied")=>"not_applied",
        Some("insufficient_support")=>"insufficient_support",_=>"not_observed"
    }
}
#[derive(PartialEq,Eq)]
enum ReplayTarget{Relationship(observations::Span),Field(String)}
// Opt-in, thread-local test observation of actual ranking and truth
// evaluation calls. No operational instrumentation or retained truth.
#[cfg(test)]
std::thread_local!{
    static APPROVAL_REPLAY_COUNTS:std::cell::RefCell<Option<BTreeMap<String,(usize,usize)>>> =
        std::cell::RefCell::new(None);
}
#[cfg(test)]
pub(crate) fn approval_replay_counts_for_test(reset:bool)->BTreeMap<String,(usize,usize)>{
    APPROVAL_REPLAY_COUNTS.with(|counts|{
        let mut counts=counts.borrow_mut();
        if reset{counts.replace(BTreeMap::new()).unwrap_or_default()}
        else{counts.as_ref().cloned().unwrap_or_default()}
    })
}
#[cfg(test)]
fn observe_approval_replay_for_test(order:&PreparedOrder<'_>,truth:bool){
    APPROVAL_REPLAY_COUNTS.with(|counts|{
        if let Some(counts)=counts.borrow_mut().as_mut(){
            let id=order.entry["sourceOrder"]["id"].as_str().expect("test validation order ID");
            let count=counts.entry(id.to_owned()).or_default();
            if truth{count.1+=1;}else{count.0+=1;}
        }
    });
}
// The current order owns only comparison inputs. Approval preparation
// moves these into consumption; ordinary diagnostics consume them inline.
// Keep neither full recognition output nor an additional stored cache.
struct ApprovalTrials{
    units:Vec<u16>,
    trial_outputs:[Option<Value>;4],
    affected_sources:BTreeSet<observations::Span>,
    capture:bool,feature_present:bool,feature_reused:bool,
    compare_local:bool,current_compared:bool,retained_primary:bool,
    disabled_status:&'static str,
}
enum ApprovalReplay<'a>{
    Prepare{old_replaced:bool,independent:bool,output:&'a mut Option<ApprovalTrials>},
    Consume(ApprovalTrials),
}
// None is unknown impact, not proof of an unaffected order.
fn approval_trial_impact(units:&[u16],trial_outputs:&[Option<Value>;4],
    old_replaced:bool,retained_primary:bool,current_trial:bool)->Option<BTreeSet<observations::Span>>{
    let mut affected_sources=BTreeSet::new();
    let mut applied=|mode:usize|->Option<()>{
        for input in trial_outputs[mode].as_ref()?.get("competitionInputs")?.as_array()?{
            if input["task"]!="type"{return None;}
            match replacement_application(input["policyStatus"].as_str(),retained_primary){
                "applied"=>{affected_sources.insert(observations::position(units,&input["source"])?);},
                "not_applied"|"insufficient_support"=>{},
                _=>return None,
            }
        }
        Some(())
    };
    let complete=(!old_replaced||applied(3).is_some())&&applied(2).is_some()&&
        trial_outputs[0].is_some()&&(!current_trial||trial_outputs[3].is_some());
    complete.then_some(affected_sources)
}
fn probability_order(order:&PreparedOrder<'_>,ctx:&RelationContext<'_>,
    blend:Option<BlendSpec<'_>>,feature:Option<weights::Profile>,calibration:bool,select_requested_type:bool,
    requested_decisions:Option<&mut [Decisions;3]>)->ProbabilityOrder{
    probability_order_current(order,ctx,blend,feature,calibration,select_requested_type,requested_decisions,None,None,None,None)
}
fn probability_order_current(order:&PreparedOrder<'_>,ctx:&RelationContext<'_>,
    blend:Option<BlendSpec<'_>>,feature:Option<weights::Profile>,calibration:bool,select_requested_type:bool,
    mut requested_decisions:Option<&mut [Decisions;3]>,
    current:Option<(BlendSpec<'_>,Option<BlendSpec<'_>>)>,replacement_fallback:Option<BlendSpec<'_>>,
    retained_primary:Option<BlendSpec<'_>>,
    approval_context:Option<ApprovalReplay<'_>>)->ProbabilityOrder{
    let raw=order.raw;
    let mut result=ProbabilityOrder::default();
    let approval_review=approval_context.is_some();
    // Consumption owns the prepared comparison state and never rebuilds
    // the common replay inputs. The flags describe planned comparisons,
    // even when their actual output is missing.
    let (mut trials,replay_inputs,prepare)=match approval_context{
        Some(ApprovalReplay::Consume(trials))=>(trials,None,None),
        context=>{
            let units=raw.encode_utf16().collect::<Vec<_>>();
            // Calibration consumes baseline samples only. Validation without a fit
            // needs final decisions, not probability inputs. A fitted zero blend
            // still consumes the fixed baseline mathematical comparison.
            let capture=(ctx.probability_supported()&&(calibration||blend.is_some())).then_some((ctx.task,ctx.kind));
            let blend=blend.filter(|_|!calibration&&capture.is_some());
            let disabled_status=match blend{
                None=>"no_fit",Some(b) if b.fit.blend<=0.0=>"zero_weight",Some(_)=>"not_observed"
            };
            let blend=blend.filter(|b|b.fit.blend>0.0);
            let mut profiles=vec![weights::BASELINE];
            let feature=feature.filter(|_|!calibration);
            let feature_index=feature.filter(|p|*p!=weights::BASELINE).map(|profile|{
                let i=profiles.len();profiles.push(profile);i
            });
            let current=current.filter(|_|blend.is_some()&&!calibration);
            let replacement_fallback=replacement_fallback.filter(|_|blend.is_some()&&!calibration);
            let retained_primary=retained_primary.filter(|_|blend.is_some()&&!calibration);
            let current_trial=current.map(|(primary,fallback)|{
                let i=profiles.len();profiles.push(weights::BASELINE);(i,primary,fallback)
            });
            if blend.is_some(){profiles.push(weights::BASELINE);}
            let trials=ApprovalTrials{units,trial_outputs:Default::default(),affected_sources:BTreeSet::new(),
                capture:capture.is_some(),feature_present:feature.is_some(),feature_reused:feature_index.is_none(),
                compare_local:blend.is_some(),current_compared:current_trial.is_some(),
                retained_primary:retained_primary.is_some(),disabled_status};
            let inputs=(profiles,capture,retained_primary.or(blend),
                if retained_primary.is_some(){blend}else{replacement_fallback},current_trial,feature_index);
            (trials,Some(inputs),context)
        }
    };
    // The ranking callback is shared by ordinary diagnostics and approval
    // preparation. Consumption has no replay inputs.
    let replay=|emit:&mut dyn FnMut(usize,&mut Value)|{
        let (profiles,capture,primary,fallback,current_trial,feature_index)=
            replay_inputs.as_ref().expect("replay requires prepared inputs");
        if let Ok(state)=super::reception_state(order.state){
            #[cfg(test)]
            if approval_review{observe_approval_replay_for_test(order,false);}
            let _=super::replay_common_profiles_with_current(raw,&state,order.client.as_ref(),profiles,false,*capture,
                *primary,*fallback,*current_trial,frozen_official_address_evidence(order.entry),|i,trial|{
                let mode=if i==0{0}else if Some(i)==*feature_index{1}
                    else if current_trial.is_some_and(|(index,_,_)|index==i){3}else{2};
                let Ok(out)=trial else{return;};
                if out["documentStructure"]["pattern"]!=*ctx.pattern{return;}
                emit(mode,out);
            });
        }
    };
    if let Some(ApprovalReplay::Prepare{old_replaced,independent,output})=prepare{
        replay(&mut |mode,out|{
            // All subsequent comparisons read only recipients and
            // competitionInputs. Move these; drop the other wire data.
            if let Some(map)=out.as_object_mut(){
                map.retain(|key,_|key=="recipients"||key=="competitionInputs");
            }
            trials.trial_outputs[mode]=Some(std::mem::take(out));
        });
        let affected=approval_trial_impact(&trials.units,&trials.trial_outputs,old_replaced,
            trials.retained_primary,trials.current_compared);
        let impact=affected.as_ref().map(|sources|!sources.is_empty());
        // No label correctness or protected truth is read on this path.
        result.replacement_impact=impact;
        result.independence_failed=impact==Some(true)&&!independent;
        if impact==Some(true)&&independent{
            // Feature/prior comparison consumes recipients only.
            for mode in [1,3]{
                if let Some(map)=trials.trial_outputs[mode].as_mut().and_then(Value::as_object_mut){
                    map.remove("competitionInputs");
                }
            }
            if let Some(affected_sources)=affected{
                trials.affected_sources=affected_sources;
                *output=Some(trials);
            }
        }
        return result;
    }
    let ApprovalTrials{units,mut trial_outputs,affected_sources,capture,feature_present,feature_reused,
        compare_local,current_compared,retained_primary,disabled_status}=trials;
    for o in &order.labels{result.eligible[usize::from(o["outcome"]=="explicit_correction_observed")]+=1;}
    let mut sample_indices=Vec::new();
    let mut outcomes:[Option<Vec<Option<ReplayTarget>>>;4]=Default::default();
    let truth=std::cell::OnceCell::new();
    let truth_values=||{
        #[cfg(test)]
        if approval_review{observe_approval_replay_for_test(order,true);}
        order.labels.iter().map(|o|if ctx.kind.is_empty(){
            o["finalCandidates"].as_array().filter(|a|a.len()==1)
                .and_then(|a|a[0].as_str()).map(|v|ReplayTarget::Field(v.to_owned()))
        }else{observations::position(&units,&o["finalAnchor"]).map(ReplayTarget::Relationship)})
            .collect::<Vec<_>>()
    };
    let mut application=if compare_local{vec!["not_observed";order.labels.len()]}else{Vec::new()};
    let mut local_match=if compare_local{vec![None;order.labels.len()]}else{Vec::new()};
    let mut baseline_inputs=Value::Null;
    let mut protected_correct=Vec::new();
    let mut current_protected=Vec::new();
    let mut calibration_succeeded=false;
    let verify_structure=|task:&str,target:&Value|{
        let structure=&order.entry["sourceOrder"]["confirmationSnapshot"]["recognitionBaseline"]
            ["initialAnalysis"]["documentStructure"];
        learning_context::structural_truth(structure,order.labels.iter().chain(&order.other_types),
            ctx.client,task,target)
    };
    let mut consume=|mode:usize,out:&mut Value|{
            if calibration{
                calibration_succeeded=true;
                // Confirmation agreement is not a calibration input.
                for (i,o) in order.labels.iter().enumerate(){
                    if let Some(mut sample)=common_sample(&units,out,o,false,verify_structure){
                        sample.requested_type=select_requested_type&&learning_context::requested_type(o);
                        if select_requested_type{result.calibration_observations.push(i);}
                        result.samples.push(sample);
                    }
                }
                return;
            }
            let truth=truth.get_or_init(&truth_values);
            // Protect other verified observations on the same replay.
            // Only baseline-correct facts need a candidate comparison.
            if requested_decisions.is_some()&&compare_local{
                let mut owners=None;
                if mode==0||mode==3{
                    let target=if mode==0{&mut protected_correct}else{&mut current_protected};
                    target.extend(order.protected_observations.iter().enumerate().filter_map(|(i,p)|{
                        let (correct,exact)=observations::protected_replay(&units,out,&p.fact,p.exact.as_ref(),&mut owners);
                        correct.then_some((i,exact))
                    }));
                    result.protected_baseline_correct=protected_correct.len();
                }else if mode==2{
                    // Merge the two ordered lists of protected facts.
                    // A fact correct in both references is checked once.
                    let mut base=protected_correct.iter().copied().peekable();
                    let mut current=current_protected.iter().copied().peekable();
                    while let Some(i)=base.peek().map(|p|p.0).into_iter()
                        .chain(current.peek().map(|p|p.0)).min(){
                        let b=if base.peek().is_some_and(|p|p.0==i){base.next().map(|p|p.1)}else{None};
                        let c=if current.peek().is_some_and(|p|p.0==i){current.next().map(|p|p.1)}else{None};
                        let p=&order.protected_observations[i];
                        let (correct,value_correct)=observations::protected_replay(&units,out,&p.fact,
                            if b==Some(true)||c==Some(true){p.exact.as_ref()}else{None},&mut owners);
                        if b.is_some()&&(!correct||b==Some(true)&&!value_correct){result.protected_regressions+=1;}
                        if c.is_some()&&(!correct||c==Some(true)&&!value_correct){result.current_regressions+=1;}
                    }
                }
            }
            let values=order.labels.iter().map(|o|if ctx.kind.is_empty(){
                observations::replay_field_value(&units,out,o).map(ReplayTarget::Field)
            }else{observations::replay_relationship_target(&units,out,o).map(ReplayTarget::Relationship)})
                .collect::<Vec<_>>();
            if mode==0&&capture{
                for (j,o) in order.labels.iter().enumerate(){
                    if let Some(sample)=common_sample(&units,out,o,values[j].is_some()&&values[j]==truth[j],verify_structure){
                        sample_indices.push(j);result.samples.push(sample);
                    }
                }
                if compare_local{
                    // Move the already-produced inputs; keep only sources
                    // of requested observations, including duplicate inputs
                    // so ambiguous matches remain unverified.
                    baseline_inputs=out["competitionInputs"].take();
                    let sources=order.labels.iter().filter_map(|o|observations::position(&units,&o["source"]))
                        .collect::<BTreeSet<_>>();
                    if let Some(inputs)=baseline_inputs.as_array_mut(){
                        inputs.retain(|input|observations::position(&units,&input["source"])
                            .is_some_and(|span|sources.contains(&span)));
                    }
                }
            }else if mode==2{
                for (j,o) in order.labels.iter().enumerate(){
                    if let Some(input)=matching_competition(&units,&out["competitionInputs"],o){
                        application[j]=replacement_application(input["policyStatus"].as_str(),retained_primary);
                        local_match[j]=matching_competition(&units,&baseline_inputs,o)
                            .and_then(|base|same_local_competition(base,input));
                    }
                }
            }
            outcomes[mode]=Some(values);
    };
    if replay_inputs.is_none(){
        for mode in [0,1,3,2]{
            if let Some(mut out)=trial_outputs[mode].take(){consume(mode,&mut out);}
        }
    }else{replay(&mut consume);}
    drop(consume);
    if calibration{
        if !calibration_succeeded{
            for label in 0..2{result.decisions[0][label].failed=result.eligible[label];}
        }
        return result;
    }
    let truth=truth.get_or_init(&truth_values);
    if compare_local&&outcomes[2].is_none(){result.protected_regressions=result.protected_baseline_correct;}
    if current_compared{
        match (&outcomes[3],&outcomes[2]){
            (Some(old),Some(new))=>{
                for (j,value) in old.iter().enumerate(){
                    if value.is_some()&&value==&truth[j]&&new[j]!=truth[j]{result.current_regressions+=1;}
                }
            },
            _=>result.current_comparison_failed=true,
        }
    }
    // Reuse by reference only for a policy that was not run. An
    // independently evaluated trial may return the same relationship.
    let reused=|mode|mode==1&&feature_reused||mode==2&&!compare_local;
    let values=|mode:usize|outcomes[if reused(mode){0}else{mode}].as_ref();
    let compare_correctness=requested_decisions.is_some();
    for (j,o) in order.labels.iter().enumerate(){
        let label=usize::from(o["outcome"]=="explicit_correction_observed");
        let baseline=values(0).map(|v|&v[j]);
        let baseline_outcome=baseline.ok_or(()).map(|v|v.as_ref().map(|value|Some(value)==truth[j].as_ref()));
        // Other observations still participate in full-order regression
        // protection; only actual affected competitions earn improvement.
        let mut requested=requested_decisions.as_deref_mut().filter(|_|
            learning_context::requested_type(o)&&(!approval_review||
                observations::position(&units,&o["source"]).is_some_and(|s|affected_sources.contains(&s))));
        for mode in 0..3{
            if mode==1&&!feature_present{continue;}
            let target=values(mode).map(|v|&v[j]);
            let outcome=if mode==0{baseline_outcome}else{
                target.ok_or(()).map(|v|v.as_ref().map(|value|Some(value)==truth[j].as_ref()))
            };
            let decision=&mut result.decisions[mode][label];
            decision.record(outcome,reused(mode)&&target.is_some());
            if let Some(requested)=requested.as_deref_mut(){requested[mode].record(outcome,reused(mode)&&target.is_some());}
            if compare_correctness&&mode!=0{
                let applied=mode==2&&compare_local&&application[j]=="applied";
                decision.record_correctness_change(baseline_outcome,outcome,applied);
                if let Some(requested)=requested.as_deref_mut(){
                    requested[mode].record_correctness_change(baseline_outcome,outcome,applied);
                    // A replacement must improve the actual current policy,
                    // not earn credit for an already correct approved result.
                    let reference=if current_compared{
                        outcomes[3].as_ref().ok_or(()).map(|v|v[j].as_ref()
                            .map(|value|Some(value)==truth[j].as_ref()))
                    }else{baseline_outcome};
                    let improved=applied&&outcome==Ok(Some(true))&&matches!(reference,Ok(Some(false)|None));
                    if improved&&local_match[j]==Some(true){
                        result.replacement_improved+=1;
                        if let Some(scope)=sample_indices.binary_search(&j).ok().and_then(|i|
                            type_competition_scope(result.samples[i].labels.iter().map(String::as_str))){
                            result.requested_improved_scopes.insert(scope);
                        }
                    }
                }
            }
            if mode==2{
                let status=if compare_local{application[j]}else{disabled_status};
                let local=if compare_local{local_match[j]}else{None};
                decision.record_application(status,compare_local,local,baseline,target);
                if let Some(requested)=requested.as_deref_mut(){
                    requested[mode].record_application(status,compare_local,local,baseline,target);
                }
            }
        }
    }
    for (sample,&j) in result.samples.iter_mut().zip(&sample_indices){
        sample.feature_confirmed=if feature_present{values(1).map(|v|v[j].is_some()&&v[j]==truth[j])}else{None};
        sample.blended_confirmed=values(2).map(|v|v[j].is_some()&&v[j]==truth[j]);
    }
    result
}
type Calibration=(f64,f64);
fn transformed(p:&[f64],(t,s):Calibration)->Vec<f64>{probability::shadow_transform(p,t,s)}
#[derive(Clone)]
struct ProbabilityFit{
    base:Calibration,
    learning:Calibration,
    weak:f64,
    blend:f64,
    // None preserves the existing unrestricted diagnostic trials.
    type_scopes:Option<BTreeSet<u16>>,
}
// Immutable typed policy decoded at the native approved-record boundary.
// Never deserialize a request payload or a diagnostic as an approved policy.
pub struct StoredTypePolicy{
    pattern:Value,client:Option<String>,counts:Supports,fit:ProbabilityFit,
    used_orders:BTreeSet<String>,
    reference_digest:String,
}
impl StoredTypePolicy{
    pub fn decode(candidate:&Value,proposal:&Value,input:&str)->Option<Self>{
        if input.len()!=64||!input.bytes().all(|b|b.is_ascii_hexdigit()){return None;}
        if candidate["configuration"]!="baseline_type_probability_blend_scoped_v4"||
            candidate["baselineProfile"]!=weights::BASELINE.id||
            candidate["baselineVersion"]!=weights::BASELINE.version||
            candidate["sourceEvidenceVersion"]!=super::features::LEARNING_SOURCE_EVIDENCE_VERSION||
            proposal["supportTrial"]!="neutral_unit_positive_over_negative_v1"{return None;}
        let context=&candidate["context"];
        if context["task"]!="type"||!context["feature"].is_null(){return None;}
        let pattern=context["pattern"].clone();
        if !matches!(pattern["version"].as_u64(),Some(1|2|3))||
            !pattern["roles"].as_array().is_some_and(|a|!a.is_empty()&&a.len()<=4096&&
                a.iter().all(|v|v.as_u64().is_some_and(|x|(1..=31).contains(&x)))){return None;}
        let client=if context["client"].is_null(){None}else{Some(context["client"].as_str()?.to_owned())};
        let mut counts=Supports::new();
        for (role,c) in candidate["support"].as_object()?{
            if !weights::TYPE_ROLES.contains(&role.as_str()){return None;}
            counts.insert(role.clone(),Support{weak:c["weak"].as_u64()?,positive:c["positive"].as_u64()?,
                negative:c["negative"].as_u64()?});
        }
        let calibration=|v:&Value|->Option<Calibration>{
            let t=v["temperature"].as_f64()?;
            let s=v["smoothing"].as_f64()?;
            ([1.0,0.5,0.75,1.5,2.0].contains(&t)&&[0.0,0.01,0.05,0.10,0.20].contains(&s)).then_some((t,s))
        };
        let weak=proposal["learning"]["weakWeight"].as_f64()?;
        let blend=proposal["candidateBlendWeight"].as_f64()?;
        if ![0.0,0.5,1.0].contains(&weak)||!blend.is_finite()||blend<=0.0||blend>1.0{return None;}
        let mut scopes=BTreeSet::new();
        for roles in candidate["typeCompetitionScopes"].as_array()?{
            let roles=roles.as_array()?.iter().map(Value::as_str).collect::<Option<Vec<_>>>()?;
            if !scopes.insert(type_competition_scope(roles.into_iter())?){return None;}
        }
        if scopes.len()!=1{return None;}
        let fit=ProbabilityFit{base:calibration(&proposal["base"])?,learning:calibration(&proposal["learning"])?,
            weak,blend,type_scopes:Some(scopes)};
        let mut used_orders=BTreeSet::new();
        for part in ["training","calibration","validation"]{
            let hashes=candidate["cohortOrderHashes"][part].as_array()?;
            if hashes.is_empty(){return None;}
            for hash in hashes{
                let hash=hash.as_str().filter(|s|s.len()==64&&s.bytes().all(|b|b.is_ascii_hexdigit()))?;
                if !used_orders.insert(hash.to_owned()){return None;}
            }
        }
        Some(Self{pattern,client,counts,fit,used_orders,reference_digest:input.to_owned()})
    }
    // The native slot reader binds the full selected record, including
    // the slot identity. A diagnostic decode is never an authority.
    pub fn bind_reference(&mut self,slot:usize,encoded:&str){
        let mut digest=Sha256::new();
        digest.update(b"bando-selected-approval-record-v1\0");
        digest.update((slot as u64).to_le_bytes());
        digest.update(encoded.as_bytes());
        self.reference_digest=format!("{:x}",digest.finalize());
    }
    pub fn reference_digest(&self)->&str{&self.reference_digest}
    pub(super) fn matches(&self,pattern:&Value,client:Option<&str>)->bool{
        self.pattern==*pattern&&self.client.as_deref()==client
    }
    pub(super) fn spec(&self)->BlendSpec<'_>{
        BlendSpec{pattern:&self.pattern,task:"type",kind:"",counts:&self.counts,fit:&self.fit}
    }
}
// Check the independent order against the exact and general policies
// which may participate in its comparison, never another client's policy.
fn independent_current_order(policies:&[StoredTypePolicy],pattern:&Value,client:Option<&str>,hash:&str)->bool{
    policies.iter().filter(|p|p.matches(pattern,client)||p.matches(pattern,None))
        .all(|p|!p.used_orders.contains(hash))
}
// Share exactly the operational context precedence with the current
// approval trial. One local competition consumes at most one policy.
pub(super) fn stored_blends<'a>(policies:&'a [StoredTypePolicy],pattern:&Value,client:Option<&str>)
    ->Option<(BlendSpec<'a>,Option<BlendSpec<'a>>)>{
    let primary=client.and_then(|id|policies.iter().find(|p|p.matches(pattern,Some(id))));
    let general=policies.iter().find(|p|p.matches(pattern,None));
    Some((primary.or(general)?.spec(),if primary.is_some(){general.map(StoredTypePolicy::spec)}else{None}))
}
#[derive(Clone,Copy)]
pub(super) struct BlendSpec<'a>{
    pattern:&'a Value,task:&'a str,kind:&'a str,counts:&'a Supports,fit:&'a ProbabilityFit,
}
// Borrow the independent feature projection at the evaluation boundary.
// The producer creates one eligible input for fitting and recommendation.
#[derive(Clone,Debug)]
pub(super) struct CompetitionInput{
    task:&'static str,kind:&'static str,source:observations::Span,
    targets:Vec<(observations::Span,String,i64)>,
    type_roles:Vec<&'static str>,
    structural_members:Vec<std::sync::Arc<[StructuralMember]>>,
    pub(super) local_support:Vec<[bool;5]>,
    status:&'static str,
}
impl CompetitionInput{
    pub(super) fn wire(self)->Value{
        let mut wire=json!({"task":self.task,"sourceKind":self.kind,
            "source":{"start":self.source.0,"end":self.source.1},
            "targets":self.targets.into_iter().enumerate().map(|(i,(span,label,score))|{
                let mut candidate=json!({"start":span.0,"end":span.1,"label":label,"score":score});
                if let Some(role)=self.type_roles.get(i){candidate["candidateRole"]=json!(role);}
                if let Some(members)=self.structural_members.get(i){
                    candidate["structuralMembers"]=json!(members.iter().map(|&(span,role)|
                        json!({"start":span.0,"end":span.1,"role":role})).collect::<Vec<_>>());
                }
                candidate
            }).collect::<Vec<_>>(),
            "policyStatus":self.status});
        if !self.local_support.is_empty(){wire["localConfirmationSupport"]=json!(self.local_support);}
        wire
    }
}
// Borrow the common slot/occurrence extents once. A structural key is
// computed only when the common evaluator accepts a competing role,
// and its result (including an undefined key) is shared by this replay.
// No duplicate owned source features or separate eligibility evaluator.
type StructuralMember=(observations::Span,&'static str);
type StructuralLabel=(String,std::sync::Arc<[StructuralMember]>);
// A borrowed participant replaces the former tuple. The gap carries
// only the possible roles of rejected slots between exact participants;
// it is not a second candidate graph or an inferred assignment.
struct StructuralParticipant<'a>{
    slot:&'a super::features::FeatureSlot,
    span:&'a super::DocumentSpan,
    fixed:Option<&'static str>,
    region:usize,
    possible:u16,
    gap:u16,
}
fn type_bit(role:&str)->u16{
    weights::TYPE_ROLES.iter().position(|&k|k==role).map_or(0,|i|1u16<<i)
}
fn type_competition_scope<'a>(roles:impl Iterator<Item=&'a str>)->Option<u16>{
    let mut scope=0u16;
    for role in roles{
        let bit=type_bit(role);
        if bit==0||scope&bit!=0{return None;}
        scope|=bit;
    }
    (scope.count_ones()>=2).then_some(scope)
}
impl ProbabilityFit{
    fn covers(&self,labels:&[String])->bool{
        self.type_scopes.as_ref().is_none_or(|scopes|
            type_competition_scope(labels.iter().map(String::as_str)).is_some_and(|scope|scopes.contains(&scope)))
    }
}
fn core_bit(role:&str)->u16{
    if role=="note"{32}else{super::features::learning_role(role)}
}
pub(super) struct StructuralTypeContext<'a>{
    task:&'static str,
    geometry:&'a super::SourceGeometry<'a>,
    members:Vec<StructuralParticipant<'a>>,
    labels:BTreeMap<observations::Span,(usize,std::cell::OnceCell<Option<(usize,usize)>>,BTreeMap<&'static str,std::cell::OnceCell<Option<StructuralLabel>>>)>,
}
impl<'a> StructuralTypeContext<'a>{
    pub(super) fn from_common(task:&str,geometry:&'a super::SourceGeometry<'a>,
        features:&'a super::features::DocumentFeatures<'_,'_,'_>,common:&super::DocumentRelationEvaluation)->Option<Self>{
        Self::from_slots(task,geometry,features.learning_slots(),features.occurrences,&common.boundaries)
    }
    fn from_slots<'s>(task:&str,geometry:&'a super::SourceGeometry<'a>,
        slots:impl Iterator<Item=(&'a super::features::FeatureSlot,u16,u16,&'a [(super::DocumentSpan,u16,super::DocumentSpan)])>,
        occurrences:&'a [super::DocumentOccurrence<'s>],
        boundaries:&BTreeSet<((usize,usize),&'static str)>)->Option<Self> where 's:'a{
        let task=structural_task(task)?;
        let relative=matches!(task,"partial_order"|"line_distance"|"character_distance"|"paragraph_distance");
        let mut members=Vec::<StructuralParticipant<'a>>::new();
        let mut labels=BTreeMap::new();
        let mut region=0;
        let mut blocked_until=0;
        let mut gap=0;
        for (slot,mask,independent,nested) in slots{
            // Consume the recorded ancestry only when the original parent
            // is already a fixed, independent participant. No final
            // assignment or hypothetical role is used as parent proof.
            let nested_proven=nested.iter().all(|&(span,bit,parent)|
                parent.start<span.start&&span.end<=parent.end&&
                members.last().is_some_and(|m|*m.span==parent&&
                    m.fixed.is_some_and(|kind|core_bit(kind)==bit))&&
                !weights::TYPE_ROLES.iter().any(|&kind|
                    boundaries.contains(&((span.start,span.end),kind))));
            let mut roles=BTreeSet::new();
            let mut extent:Option<&super::DocumentOccurrence<'_>>=None;
            let mut invalid=!nested_proven;
            let mut blocking_end=slot.span.start;
            for occurrence in &occurrences[slot.candidates.clone()]{
                let kind=observations::source_type_kind(occurrence.kind);
                // A record envelope is not the extent of an unresolved
                // role. Only actual structural candidates can block.
                if kind.is_some()||super::features::learning_role(occurrence.kind)!=0{
                    blocking_end=blocking_end.max(occurrence.span.end);
                }
                let Some(role)=kind else{continue;};
                if nested_proven&&nested.iter().any(|&(span,bit,_)|
                    span==occurrence.span&&bit==core_bit(role)){continue;}
                if occurrence.span.start>=occurrence.span.end||extent.is_some_and(|c|c.span!=occurrence.span){
                    invalid=true;
                }
                if extent.is_none_or(|c|occurrence.span.end>=c.span.end){extent=Some(occurrence);}
                roles.insert(role);
            }
            let note_only=mask&31==0&&mask&32!=0;
            if nested_proven&&independent==0&&mask&32==0&&!nested.is_empty()&&roles.is_empty(){continue;}
            if mask&63==0&&extent.is_none(){continue;}
            let fixed=if roles.len()==1{roles.iter().next().copied()}else{None};
            let boundary=fixed.is_some_and(|role|extent.is_some_and(|o|
                boundaries.contains(&((o.span.start,o.span.end),role))));
            let known_mask=roles.iter().fold(0u16,|bits,kind|bits|core_bit(kind));
            let mut possible=roles.iter().fold(0u16,|bits,kind|bits|type_bit(kind));
            // An untyped lexical contact may be phone or mobile. Keep
            // all missing role families as uncertainty, not a fixed role.
            let missing=(mask&63)&!known_mask;
            for &kind in &weights::TYPE_ROLES{
                if missing&core_bit(kind)!=0{possible|=type_bit(kind);}
            }
            invalid|=extent.is_none()||known_mask&31!=independent||
                (!nested_proven||nested.is_empty())&&independent!=mask&31||
                (mask&32!=0&&(!note_only||fixed!=Some("note")))||
                (fixed.is_some()&&!boundary);
            let span=extent.map_or(&slot.span,|o|&o.span);
            let start=span.start;
            let end=if invalid&&blocking_end>start{blocking_end}else{span.end};
            let overlaps=members.last().is_some_and(|m|m.span.end>start);
            if invalid||start<blocked_until||overlaps{
                if task=="whole_order"{return None;}
                blocked_until=blocked_until.max(end);
                gap|=if possible==0{u16::MAX}else{possible};
                while members.last().is_some_and(|m|m.span.end>start){
                    let removed=members.pop()?;
                    blocked_until=blocked_until.max(removed.span.end);
                    gap|=removed.possible|removed.gap;
                    labels.remove(&(geometry.utf16(removed.span.start),geometry.utf16(removed.span.end)));
                }
                region+=1;
                continue;
            }
            if task=="repeat"&&note_only{
                blocked_until=blocked_until.max(end);
                continue;
            }
            if fixed.is_none(){
                let source=(geometry.utf16(span.start),geometry.utf16(span.end));
                labels.insert(source,(members.len(),std::cell::OnceCell::new(),roles.into_iter()
                    .map(|role|(role,std::cell::OnceCell::new())).collect()));
            }
            members.push(StructuralParticipant{slot,span,fixed,region,possible,gap});
            gap=0;
        }
        if members.len()<2{return None;}
        if relative{
            if !members.iter().any(|m|m.fixed.is_some()){return None;}
        }else if task=="repeat"{
            // Only a region with one local competition and otherwise
            // fixed participants can supply the existing repeat detector.
            // No arbitrary subrange or combination of competing roles.
            for run in members.chunk_by(|a,b|a.region==b.region){
                if run.len()<2||run.iter().filter(|m|m.fixed.is_none()).count()!=1{
                    for m in run.iter().filter(|m|m.fixed.is_none()){
                        labels.remove(&(geometry.utf16(m.span.start),geometry.utf16(m.span.end)));
                    }
                }
            }
        }else if labels.len()!=1{return None;}
        if labels.is_empty(){return None;}
        Some(Self{task,geometry,members,labels})
    }
    // Select at most one proven pair using the original single-relation
    // policy. Keep the old valid adjacent pair when present. Otherwise
    // only a unique compatible non-adjacent pair can be consumed.
    // For a left endpoint the producer uses the latest occurrence of
    // its role; for a right endpoint it uses the latest contested role.
    fn relative_pair(&self,index:usize)->Option<(usize,usize)>{
        let members=&self.members;
        let target=&members[index];
        if let Some(i)=index.checked_sub(1).filter(|&i|
            members[i].region==target.region&&members[i].fixed.is_some()){
            return Some((i,index));
        }
        if members.get(index+1).is_some_and(|m|m.region==target.region&&m.fixed.is_some()){
            return Some((index,index+1));
        }
        let mut selected=None;
        let mut blocked=0;
        for i in (0..index).rev(){
            blocked|=members[i+1].gap;
            let m=&members[i];
            if m.fixed.is_some_and(|role|blocked&type_bit(role)==0){
                if selected.replace((i,index)).is_some(){return None;}
            }
            blocked|=m.possible;
        }
        blocked=0;
        for (i,m) in members.iter().enumerate().skip(index+1){
            blocked|=m.gap;
            if blocked&target.possible!=0{break;}
            if m.fixed.is_some(){
                if selected.replace((index,i)).is_some(){return None;}
            }
            blocked|=m.possible;
        }
        selected
    }
    fn compute_label(&self,source:observations::Span,index:usize,
        pair:&std::cell::OnceCell<Option<(usize,usize)>>,role:&'static str)->Option<StructuralLabel>{
        let task=self.task;
        let members=&self.members;
        let geometry=self.geometry;
        let extent=|i:usize|{
            let span=members[i].span;
            (geometry.utf16(span.start),geometry.utf16(span.end))
        };
        let kind=|i:usize|members[i].fixed.unwrap_or(role);
        let member=|i:usize|(extent(i),kind(i));
        let (label,scope)=match task{
            "whole_order"=>(json!((0..members.len()).map(kind).collect::<Vec<_>>()).to_string(),
                (0..members.len()).map(member).collect::<Vec<_>>()),
            "repeat"=>{
                let region=members[index].region;
                let start=members.partition_point(|m|m.region<region);
                let end=members.partition_point(|m|m.region<=region);
                let tokens=(start..end).map(|i|{
                    let span=extent(i);
                    (span.0,span.1,members[i].slot.paragraph,super::features::learning_role(kind(i)))
                }).collect::<Vec<_>>();
                let repeats=super::features::verified_learning_repeats(&tokens);
                let mut covering=repeats.iter().filter(|r|r.span.start<=source.0&&source.1<=r.span.end);
                let r=covering.next()?;
                if covering.next().is_some(){return None;}
                let lo=tokens.partition_point(|t|t.1<=r.span.start)+start;
                let hi=tokens.partition_point(|t|t.0<r.span.end)+start;
                (json!([r.period,r.cycles,r.remainder]).to_string(),(lo..hi).map(member).collect::<Vec<_>>())
            },
            _=>{
                let (a,b)=(*pair.get_or_init(||self.relative_pair(index)))?;
                let pair=json!([kind(a),kind(b)]);
                let label=match task{
                    "partial_order"=>pair.to_string(),
                    "line_distance"|"character_distance"|"paragraph_distance"=>{
                        let from=super::features::position(geometry,members[a].span.start);
                        let to=super::features::position(geometry,members[b].span.start);
                        let distance=match task{
                            "line_distance"=>to.line.checked_sub(from.line)?,
                            "character_distance"=>to.scalar.checked_sub(from.scalar)?,
                            _=>to.paragraph.checked_sub(from.paragraph)?,
                        };
                        json!([pair,distance]).to_string()
                    },
                    _=>return None,
                };
                (label,vec![member(a),member(b)])
            }
        };
        Some((label,scope.into()))
    }
    // Only called by the existing eligible type competition. The
    // immutable context fixes every input other than this role; neither
    // the candidate score nor its eligibility is cached.
    fn label(&self,task:&str,source:observations::Span,role:&'static str)->Option<&StructuralLabel>{
        if self.task!=task{return None;}
        let (index,pair,labels)=self.labels.get(&source)?;
        labels.get(role)?.get_or_init(||self.compute_label(source,*index,pair,role)).as_ref()
    }
}
pub(super) struct ReplayPolicy<'a>{
    pub(super) first:&'a Value,
    pub(super) task:&'a str,
    pub(super) kind:&'a str,
    pub(super) targets:&'a [observations::Span],
    pub(super) blend:Option<BlendSpec<'a>>,
    // The same local rank consumer tries the pattern policy only if the
    // exact client policy cannot apply. Never combine their support.
    pub(super) fallback:Option<BlendSpec<'a>>,
    pub(super) compare_local:bool,
    pub(super) structural:Option<&'a StructuralTypeContext<'a>>,
}
impl ReplayPolicy<'_>{
    pub(super) fn captures_types(&self)->bool{
        self.task=="type"||self.structural.is_some()
    }
    pub(super) fn captures_type_source(&self,geometry:&super::SourceGeometry<'_>,source:(usize,usize))->bool{
        self.task=="type"||self.structural.is_some_and(|s|
            s.labels.contains_key(&(geometry.utf16(source.0),geometry.utf16(source.1))))
    }
    pub(super) fn competition(&self,task:&'static str,kind:&'static str,
        geometry:&super::SourceGeometry<'_>,source:(usize,usize),
        targets:impl Iterator<Item=((usize,usize),i64)>)->Option<CompetitionInput>{
        if task!=self.task||kind!=self.kind{return None;}
        let source=(geometry.utf16(source.0),geometry.utf16(source.1));
        let mut unique=BTreeSet::new();
        let mut candidates=Vec::new();
        for (span,score) in targets{
            let target=(geometry.utf16(span.0),geometry.utf16(span.1));
            let label=observations::relationship_label(self.targets,source,target)?;
            if !unique.insert(label.clone()){return None;}
            candidates.push((target,label,score));
        }
        if candidates.len()<2||candidates.len()>4097{return None;}
        Some(CompetitionInput{task,kind,source,targets:candidates,type_roles:Vec::new(),
            structural_members:Vec::new(),local_support:Vec::new(),status:"not_applied"})
    }
    pub(super) fn type_competition(&self,geometry:&super::SourceGeometry<'_>,source:(usize,usize),
        candidates:impl Iterator<Item=(&'static str,i64)>)->Option<CompetitionInput>{
        if !self.kind.is_empty(){return None;}
        let task=if self.task=="type"{"type"}else{structural_task(self.task)?};
        let source=(geometry.utf16(source.0),geometry.utf16(source.1));
        let mut unique=BTreeSet::new();
        let mut targets=Vec::new();
        let mut type_roles=Vec::new();
        let mut structural_members=Vec::new();
        for (kind,score) in candidates{
            if !weights::TYPE_ROLES.contains(&kind){return None;}
            let label=if task=="type"{kind.to_owned()}else{
                let (label,members)=self.structural?.label(task,source,kind)?;
                type_roles.push(kind);
                structural_members.push(members.clone());
                label.clone()
            };
            if !unique.insert(label.clone()){return None;}
            targets.push((source,label,score));
        }
        (targets.len()>=2).then_some(CompetitionInput{task,kind:"",source,
            targets,type_roles,structural_members,local_support:Vec::new(),status:"not_applied"})
    }
    pub(super) fn rank(&self,input:&mut CompetitionInput)->Option<Option<usize>>{
        if self.blend.is_none()&&self.fallback.is_none(){return None;}
        let labels=input.targets.iter().map(|(_,label,_)|label.clone()).collect::<Vec<_>>();
        let scores=input.targets.iter().map(|(_,_,score)|*score).collect::<Vec<_>>();
        let mut base=None;
        for (index,spec) in [self.blend,self.fallback].into_iter().enumerate().filter_map(|(i,s)|s.map(|s|(i,s))){
            if self.first["documentStructure"]["pattern"]!=*spec.pattern||spec.task!=input.task||
                spec.kind!=input.kind||spec.fit.blend<=0.0||!spec.fit.covers(&labels){continue;}
            let Some(learned)=learning_distribution(&labels,spec.counts,spec.fit.weak,self.kind.is_empty())else{
                input.status="insufficient_support";continue;
            };
            if base.is_none(){base=base_distribution(&scores);}
            let combined=combined_distribution(base.as_ref()?,&learned,spec.fit);
            let max=combined.iter().copied().reduce(f64::max)?;
            input.status=if index==1&&self.compare_local{"fallback_applied"}else{"applied"};
            return Some(super::unique_candidate(combined.iter().enumerate().filter_map(|(i,&v)|(v==max).then_some(i))));
        }
        None
    }
}
fn combined_distribution(base:&[f64],learning:&[f64],fit:&ProbabilityFit)->Vec<f64>{
    probability::blend_distribution(&transformed(base,fit.base),&transformed(learning,fit.learning),fit.blend)
}
// Use the existing strong-only (weak=0) distribution to identify
// clear improvement opportunities before fitting or reading holdout outcomes.
// Count orders once per role set; a tie provides no unique priority.
fn select_type_scope(orders:&[ProbabilityOrder],counts:&Supports)->Option<u16>{
    let mut opportunities=BTreeMap::<u16,usize>::new();
    let mut supported_orders=BTreeMap::<u16,usize>::new();
    for order in orders{
        let (mut scopes,mut supported)=(BTreeSet::new(),BTreeSet::new());
        for s in &order.samples{
            let Some(scope)=type_competition_scope(s.labels.iter().map(String::as_str))else{continue;};
            if !support_covered(&s.labels,counts,s.complete_support){continue;}
            supported.insert(scope);
            if s.requested_type&&!correct_rank(&s.base,s.truth)&&
                learning_distribution(&s.labels,counts,0.0,s.complete_support)
                    .is_some_and(|p|correct_rank(&p,s.truth)){
                scopes.insert(scope);
            }
        }
        for scope in supported{*supported_orders.entry(scope).or_default()+=1;}
        for scope in scopes{*opportunities.entry(scope).or_default()+=1;}
    }
    // Reject only mathematically impossible fits, not candidates whose
    // fitted weight or independent improvement is still unknown.
    let minimum=probability::MIN_CALIBRATION_ORDERS.max(probability::MIN_BLEND_ORDERS);
    opportunities.retain(|scope,_|supported_orders.get(scope).copied().unwrap_or(0)>=minimum);
    let best=opportunities.values().copied().max()?;
    let mut winners=opportunities.into_iter().filter(|(_,n)|*n==best).map(|(scope,_)|scope);
    let first=winners.next()?;
    winners.next().is_none().then_some(first)
}
fn fit_calibration(orders:&[ProbabilityOrder],counts:&Supports,scope:Option<u16>)->Option<ProbabilityFit>{
    // Reuse the retained temperature/smoothing search and blend grid.
    // Count independent orders, not rows; no fitting on validation.
    let in_scope=|s:&&ProbabilitySample|scope.is_none_or(|scope|
        type_competition_scope(s.labels.iter().map(String::as_str))==Some(scope));
    let mut base=probability::ShadowFit::default();
    let mut fits:[probability::ShadowFit;3]=Default::default();
    let weak_trials=[0.0,0.5,1.0];
    for order in orders{
        // Basic calibration is independent of learned coverage.
        base.add_order(&order.samples.iter().filter(in_scope).map(|s|probability::ShadowCalibrationSample{
            distribution:s.base.clone(),actual:s.truth}).collect::<Vec<_>>());
        for (fit,&weak) in fits.iter_mut().zip(&weak_trials){
            fit.add_order(&order.samples.iter().filter(in_scope).filter_map(|s|Some(probability::ShadowCalibrationSample{
                distribution:learning_distribution(&s.labels,counts,weak,s.complete_support)?,actual:s.truth})).collect::<Vec<_>>());
        }
    }
    let base=base.parameters()?;
    let mut best:Option<(f64,Calibration,f64)>=None;
    for (fit,&weak) in fits.iter().zip(&weak_trials){
        let (p,loss)=fit.parameters_with_loss()?;
        if best.as_ref().is_none_or(|(_,_,old)|loss+1e-10<*old){best=Some((weak,p,loss));}
    }
    let (weak,learning,_)=best?;
    let mut fit=probability::BlendFit::default();
    for order in orders{
        fit.add_order(&order.samples.iter().filter(in_scope).filter_map(|s|Some(probability::BlendSample{
            legacy:transformed(&s.base,base),
            shadow:transformed(&learning_distribution(&s.labels,counts,weak,s.complete_support)?,learning),
            actual:s.truth})).collect::<Vec<_>>());
    }
    Some(ProbabilityFit{base,learning,weak,blend:fit.weight()?,type_scopes:scope.map(|s|BTreeSet::from([s]))})
}
fn fit_selected_type_scope(orders:&[ProbabilityOrder],counts:&Supports,scope:u16)->Option<ProbabilityFit>{
    let fit=fit_calibration(orders,counts,Some(scope))?;
    // A strong-only opportunity is only a preselection hint. The
    // actually fitted policy must still have positive weight and
    // improve at least one verified request in its own calibration set.
    (fit.blend>0.0&&orders.iter().flat_map(|o|&o.samples).any(|s|
        s.requested_type&&fit.covers(&s.labels)&&!correct_rank(&s.base,s.truth)&&
        learning_distribution(&s.labels,counts,fit.weak,s.complete_support)
            .is_some_and(|p|correct_rank(&combined_distribution(&s.base,&p,&fit),s.truth))))
        .then_some(fit)
}
#[derive(Default)]
struct ProbabilityMetrics{
    eligible:usize,baseline_correct:usize,paired:usize,
    decisions:[Decisions;3],
    base_rank_correct:usize,blend_rank_correct:usize,paired_baseline_confirmed:usize,
    blended_confirmed:usize,blended_decisions:usize,feature_confirmed:usize,feature_decisions:usize,
    base_loss:f64,blend_loss:f64,orders:usize,base_macro:f64,blend_macro:f64,
    structural_weak:usize,structural_explicit:usize,
}
fn correct_rank(p:&[f64],truth:usize)->bool{
    p.iter().enumerate().all(|(i,&v)|i==truth||p[truth]>v)
}
impl ProbabilityMetrics{
    fn add_order(&mut self,order:&ProbabilityOrder,counts:&Supports,fit:Option<&ProbabilityFit>,strong:bool){
        let i=usize::from(strong);
        self.eligible+=order.eligible[i];self.baseline_correct+=order.decisions[0][i].correct;
        for mode in 0..3{self.decisions[mode].add(order.decisions[mode][i]);}
        let Some(fit)=fit else{return;};
        let mut n=0;
        let mut a_loss=0.0;let mut b_loss=0.0;
        for s in order.samples.iter().filter(|s|s.strong==strong){
            if !fit.covers(&s.labels){continue;}
            let Some(l)=learning_distribution(&s.labels,counts,fit.weak,s.complete_support)else{continue;};
            let a=transformed(&s.base,fit.base);
            let b=combined_distribution(&s.base,&l,fit);
            match s.structural_strong{
                Some(true)=>self.structural_explicit+=1,
                Some(false)=>self.structural_weak+=1,
                None=>{},
            }
            self.paired_baseline_confirmed+=usize::from(s.baseline_confirmed);
            if let Some(correct)=s.blended_confirmed{
                self.blended_decisions+=1;self.blended_confirmed+=usize::from(correct);
            }
            if let Some(correct)=s.feature_confirmed{
                self.feature_decisions+=1;self.feature_confirmed+=usize::from(correct);
            }
            self.base_rank_correct+=usize::from(correct_rank(&a,s.truth));
            self.blend_rank_correct+=usize::from(correct_rank(&b,s.truth));
            a_loss+=probability::multiclass_brier(&a,s.truth);
            b_loss+=probability::multiclass_brier(&b,s.truth);n+=1;
        }
        if n>0{
            self.paired+=n;self.orders+=1;self.base_loss+=a_loss;self.blend_loss+=b_loss;
            self.base_macro+=a_loss/n as f64;self.blend_macro+=b_loss/n as f64;
        }
    }
    fn wire(&self)->Value{
        let mean=|sum:f64,n:usize|(n>0).then(||sum/n as f64);
        let feature_total=self.decisions[1].correct+self.decisions[1].wrong+self.decisions[1].unresolved+self.decisions[1].failed;
        json!({"eligible":self.eligible,"baselineConfirmedAgreement":mean(self.baseline_correct as f64,self.eligible),
            "allDecisions":{"baseline":self.decisions[0].wire(self.eligible),
                "feature":(feature_total>0).then(||self.decisions[1].wire(self.eligible)),
                "combined":self.decisions[2].wire(self.eligible)},
            "paired":self.paired,"uncovered":self.eligible-self.paired,"pairedOrders":self.orders,
            "pairedStructuralFactWeak":self.structural_weak,"pairedStructuralFactExplicit":self.structural_explicit,
            "pairedBaselineConfirmedAgreement":mean(self.paired_baseline_confirmed as f64,self.paired),
            "pairedCombinedConfirmedAgreement":mean(self.blended_confirmed as f64,self.paired),
            "pairedFeatureConfirmedAgreement":if feature_total>0{mean(self.feature_confirmed as f64,self.paired)}else{None},
            "pairedCombinedAnalysisFailures":self.paired-self.blended_decisions,
            "pairedFeatureAnalysisFailures":(feature_total>0).then(||self.paired-self.feature_decisions),
            "pairedCombinedSuccessful":self.blended_decisions,
            "pairedFeatureSuccessful":(feature_total>0).then_some(self.feature_decisions),
            "combinedDecisionSamples":self.decisions[2].applied,
            "combinedDecisionSamplesScope":"selected_local_policy_application",
            "featureDecisionSamples":feature_total-self.decisions[1].failed-self.decisions[1].fallback,
            "combinedApplication":self.decisions[2].application_wire(),
            "probabilityMetricScope":"fixed_baseline_competition_counterfactual",
            "finalDecisionMetricScope":"replay_or_explicit_baseline_reuse_on_fixed_observations",
            "baseRankAgreement":mean(self.base_rank_correct as f64,self.paired),
            "combinedRankAgreement":mean(self.blend_rank_correct as f64,self.paired),
            "baseBrier":mean(self.base_loss,self.paired),"combinedBrier":mean(self.blend_loss,self.paired),
            "baseOrderMacroBrier":mean(self.base_macro,self.orders),
            "combinedOrderMacroBrier":mean(self.blend_macro,self.orders)})
    }
}
// Eligibility for the new probability experiment. The old diagnostic
// feature profile API retains its historical two-cohort behavior.
fn probability_input_eligible(entry:&Value,start:&Date,end:&Date)->bool{
    let o=&entry["sourceOrder"];
    let first=&o["confirmationSnapshot"]["recognitionBaseline"]["initialAnalysis"];
    o["confirmationSnapshot"]["at"]==o["confirmedAt"]&&
        first["recognitionComplete"]!=false&&first["senderReview"]["released"]!=true&&
        first["documentStructure"]["learningSourceEvidence"]["version"].as_u64()==
            Some(super::features::LEARNING_SOURCE_EVIDENCE_VERSION)&&
        o["recognitionAuditEvents"].as_array().is_some_and(|events|events.iter().all(|event|
            date(&event["at"]).is_some_and(|at|*start<=at&&at<=*end)))
}
pub(super) fn fit_probabilities(payload:&Value)->Result<Value,String>{
    fit_probability_replay(&prepare_orders(payload,true,None)?,None,false,None)?.diagnostic()
}
fn fit_probability_replay(prepared:&PreparedOrders<'_>,ledger:Option<&BTreeMap<String,Value>>,
    include_feature:bool,reserve:Option<&mut dyn FnMut(&BTreeSet<String>)->Result<bool,String>>)->Result<FitReplay,String>{
    fit_probability_replay_current(prepared,ledger,include_feature,reserve,&[],None,&mut None)
}
fn fit_probability_replay_current(prepared:&PreparedOrders<'_>,ledger:Option<&BTreeMap<String,Value>>,
    include_feature:bool,reserve:Option<&mut dyn FnMut(&BTreeSet<String>)->Result<bool,String>>,
    current:&[StoredTypePolicy],mut holdout:Option<&mut BTreeSet<String>>,
    members:&mut Option<[BTreeMap<String,Value>;3]>)->Result<FitReplay,String>{
    let pattern=prepared.pattern;
    let ctx=prepared.ctx.as_ref().ok_or("관계 학습 문맥 누락")?;
    let (task,kind,client)=(ctx.task,ctx.kind,ctx.client);
    let approval_review=reserve.is_some();
    if approval_review&&(task!="type"||!kind.is_empty()){return Err("자동 적합 문맥 오류".into());}
    let mut excluded=prepared.excluded;
    let mut no_contribution=0usize;
    let probability_supported=ctx.probability_supported();
    let mut support=Supports::new();let mut trained=0usize;
    let mut training_members=Vec::new();
    for order in prepared.orders.iter().filter(|o|o.part==Cohort::Training){
        let source=&order.entry["sourceOrder"];
        let contribution=if let Some(ledger)=ledger{
            let id=source["id"].as_str().ok_or("학습 주문 ID 누락")?;
            let counts=ledger.get(id).ok_or("검증된 원장 기여량 누락")?;
            add_candidate_orders(counts,probability_supported.then_some(&mut support))
        }else{
            // Standalone caller diagnostics retain their existing
            // unverified-provenance fixture/reconstruction route.
            add_training(source,ctx,probability_supported.then_some(&mut support))
        };
        match contribution{
            Ok(true)=>{
                trained+=1;
                if approval_review{training_members.push(order);}
            },
            Ok(false)=>{excluded+=1;no_contribution+=1;},
            Err(err)=>return Err(err),
        }
    }
    let mut calibration_orders=Vec::new();
    // Value/identity domains without an eligible ranking consumer
    // retain the verified feature comparison without probability capture.
    for order in prepared.orders.iter().filter(|o|probability_supported&&o.part==Cohort::Calibration){
        calibration_orders.push(probability_order(order,ctx,None,None,true,approval_review,None));
    }
    #[cfg(test)]
    APPROVAL_REPLAY_COUNTS.with(|counts|{
        if approval_review&&counts.borrow().is_some(){
            let hash=|o:&PreparedOrder<'_>|format!("{:x}",Sha256::digest(
                o.entry["sourceOrder"]["id"].as_str().unwrap().as_bytes()));
            let training=training_members.iter().map(|o|hash(o)).collect::<BTreeSet<_>>();
            let sampled=prepared.orders.iter().filter(|o|probability_supported&&o.part==Cohort::Calibration)
                .zip(&calibration_orders).filter(|(_,result)|!result.samples.is_empty())
                .map(|(o,_)|hash(o)).collect::<BTreeSet<_>>();
            println!("native-cohort-observations={}",json!({"trainingContributors":training,
                "calibrationWithSamples":sampled}));
        }
    });
    // Select and fit one clear improvement scope on calibration
    // samples only. No full-scope fit followed by a narrowed replay.
    let scope=if approval_review{select_type_scope(&calibration_orders,&support)}else{None};
    let fit=if approval_review{
        scope.and_then(|s|fit_selected_type_scope(&calibration_orders,&support,s))
    }else{
        probability_supported.then(||fit_calibration(&calibration_orders,&support,None)).flatten()
    };
    // Automatic type review has no independent validation consumer
    // without a positive, calibration-selected improvement candidate.
    // The feature trial is diagnostic only, not an alternate approval.
    let masked_clients=if approval_review{
        if scope.is_none(){return Ok(FitReplay::Deferred("no_unambiguous_improvement_scope"));}
        if fit.is_none(){return Ok(FitReplay::Deferred("no_fitted_policy"));}
        // A retained exact policy can mask every affected general role
        // set. Use the same scope/support conditions as rank; absence of
        // a validation order alone is not proof of no effect.
        let affected_scopes=fit.as_ref().and_then(|f|f.type_scopes.as_ref()).into_iter().flatten().copied()
            .chain(current.iter().filter(|p|p.matches(pattern,client))
                .flat_map(|p|p.fit.type_scopes.iter().flatten().copied())).collect::<BTreeSet<_>>();
        // The same exact-policy scope/support mask used for coverage
        // proves that a general replacement cannot affect these clients.
        // Do not expose their independent truth or reserve their orders.
        let masked_clients=if client.is_none(){
            current.iter().filter(|p|p.client.is_some()).filter(|p|{
                !affected_scopes.is_empty()&&affected_scopes.iter().all(|scope|{
                    let labels=weights::TYPE_ROLES.iter().copied().filter(|role|type_bit(role)&*scope!=0)
                        .map(str::to_owned).collect::<Vec<_>>();
                    p.fit.blend>0.0&&p.fit.covers(&labels)&&learning_distribution(&labels,&p.counts,p.fit.weak,true).is_some()
                })
            }).filter_map(|p|p.client.as_deref()).collect::<BTreeSet<_>>()
        }else{BTreeSet::new()};
        if client.is_none()&&current.iter().filter(|p|p.client.is_some()).any(|p|{
            !p.client.as_deref().is_some_and(|id|masked_clients.contains(id))&&
                !prepared.orders.iter().any(|o|o.part==Cohort::Validation&&
                    Some(super::client_id(o.client.as_ref()))==p.client.as_deref())
        }){
            return Ok(FitReplay::Deferred("current_client_validation_coverage_missing"));
        }
        if prepared.orders.iter().filter(|o|o.part==Cohort::Validation&&
            !masked_clients.contains(super::client_id(o.client.as_ref()))).take(INITIAL_MIN_ORDERS).count()<INITIAL_MIN_ORDERS{
            return Ok(FitReplay::Deferred("affected_validation_orders_insufficient"));
        }
        masked_clients
    }else{BTreeSet::new()};
    let (feature_report,feature)=if include_feature{
        let (report,chosen)=fit_feature(prepared,false)?;
        (report,Some(chosen))
    }else{(Value::Null,None)};
    let mut metrics=[ProbabilityMetrics::default(),ProbabilityMetrics::default()];
    let mut validated=0usize;
    let mut validation_members=Vec::new();
    let mut requested_decisions=[Decisions::default();3];
    let (mut requested_orders,mut requested_improved_orders)=(0,0);
    let mut scope_improved_orders=BTreeMap::<u16,usize>::new();
    let (mut protected_baseline_correct,mut protected_regressions)=(0,0);
    let (mut current_regressions,mut current_failed_orders)=(0,0);
    let replacement_fallback=client.and_then(|_|current.iter().find(|p|p.matches(pattern,None))).map(StoredTypePolicy::spec);
    let blend=fit.as_ref().map(|fit|BlendSpec{pattern,task,kind,counts:&support,fit});
    // Share one evaluation and aggregation path. Ordinary diagnostics
    // consume each order immediately; only approval needs a staged set.
    let mut evaluate_order=|order,old,retained_primary,trials:Option<ApprovalTrials>|{
        let before=requested_decisions[0];
        let evaluated=probability_order_current(order,ctx,blend,feature,false,false,
            approval_review.then_some(&mut requested_decisions),old,replacement_fallback,retained_primary,
            trials.map(ApprovalReplay::Consume));
        if approval_review{
            validation_members.push(order);
            protected_baseline_correct+=evaluated.protected_baseline_correct;
            protected_regressions+=evaluated.protected_regressions;
            current_regressions+=evaluated.current_regressions;
            current_failed_orders+=usize::from(evaluated.current_comparison_failed);
            let after=requested_decisions[0];
            requested_orders+=usize::from(after.correct+after.wrong+after.unresolved+after.failed>
                before.correct+before.wrong+before.unresolved+before.failed);
            requested_improved_orders+=usize::from(evaluated.replacement_improved>0);
            for scope in &evaluated.requested_improved_scopes{
                *scope_improved_orders.entry(*scope).or_default()+=1;
            }
        }
        validated+=1;
        for (i,m) in metrics.iter_mut().enumerate(){m.add_order(&evaluated,&support,fit.as_ref(),i==1);}
    };
    // Establish actual impact and independence for every required order
    // without comparing any validation truth. Retain only affected inputs.
    let old_replaced=current.iter().any(|p|p.matches(pattern,client));
    let mut selected=BTreeSet::new();
    let mut validation_work=Vec::new();
    for order in prepared.orders.iter().filter(|o|o.part==Cohort::Validation){
        if masked_clients.contains(super::client_id(order.client.as_ref())){continue;}
        let actual_client=client.or_else(||{
            let id=super::client_id(order.client.as_ref());
            (!id.is_empty()).then_some(id)
        });
        let old=stored_blends(current,pattern,actual_client);
        let retained_primary=if client.is_none(){actual_client.and_then(|id|
            current.iter().find(|p|p.matches(pattern,Some(id)))).map(StoredTypePolicy::spec)}else{None};
        if approval_review{
            let id=order.entry["sourceOrder"]["id"].as_str().ok_or("검증 주문 ID 누락")?;
            let hash=format!("{:x}",Sha256::digest(id.as_bytes()));
            let independent=independent_current_order(current,pattern,actual_client,&hash);
            let mut staged=None;
            let checked=probability_order_current(order,ctx,blend,feature,false,false,None,
                old,replacement_fallback,retained_primary,
                Some(ApprovalReplay::Prepare{old_replaced,independent,output:&mut staged}));
            if checked.independence_failed{return Ok(FitReplay::Deferred("current_approval_independence_not_verified"));}
            match checked.replacement_impact{
                Some(false)=>continue,
                None=>return Ok(FitReplay::Deferred("replacement_competition_impact_unverified")),
                Some(true)=>{},
            }
            if !selected.insert(hash){return Err("검증 주문 중복".into());}
            validation_work.push((order,staged.ok_or("영향 검증 결과 누락")?));
        }else{
            evaluate_order(order,old,retained_primary,None);
        }
    }
    if let Some(reserve)=reserve{
        if selected.len()<INITIAL_MIN_ORDERS{return Ok(FitReplay::Deferred("insufficient_affected_validation_orders"));}
        if !reserve(&selected)?{return Ok(FitReplay::Deferred("unchanged_input_or_consumed_holdout"));}
        if let Some(reserved)=holdout.as_deref_mut(){*reserved=selected;}
        // Reservation succeeded. Consume the moved comparison state once.
        for (order,trials) in validation_work{
            evaluate_order(order,None,None,Some(trials));
        }
    }
    drop(evaluate_order);
    let proposal=fit.as_ref().map(|f|json!({"base":{"temperature":f.base.0,"smoothing":f.base.1},
        "learning":{"temperature":f.learning.0,"smoothing":f.learning.1,"weakWeight":f.weak},
        "candidateBlendWeight":f.blend,"supportTrial":"neutral_unit_positive_over_negative_v1"}));
    let selected_calibration=prepared.orders.iter().filter(|o|o.part==Cohort::Calibration).count();
    let calibration_samples=calibration_orders.iter().map(|o|o.samples.len()).sum::<usize>();
    let valid_calibration=calibration_orders.iter().filter(|o|!o.samples.is_empty()).count();
    let failed_calibration=calibration_orders.iter().filter(|o|
        o.decisions[0].iter().map(|d|d.failed).sum::<usize>()==o.eligible.iter().sum::<usize>()).count();
    let supported_calibration=calibration_orders.iter().map(|o|o.samples.iter().filter(|s|
        support_covered(&s.labels,&support,s.complete_support)).count()).sum::<usize>();
    let mut report=json!({"status":"diagnostic_only","pattern":pattern,"task":task,"sourceKind":kind,"clientId":client,
        "trainingOrders":trained,"calibrationOrders":valid_calibration,"validationOrders":validated,
        "calibrationSelectedOrders":selected_calibration,"calibrationAttemptedOrders":calibration_orders.len(),
        "calibrationAnalysisFailedOrders":failed_calibration,"calibrationSamples":calibration_samples,
        "calibrationSupportedSamples":supported_calibration,
        "calibrationStructuralFactWeak":calibration_orders.iter().flat_map(|o|&o.samples)
            .filter(|s|s.structural_strong==Some(false)).count(),
        "calibrationStructuralFactExplicit":calibration_orders.iter().flat_map(|o|&o.samples)
            .filter(|s|s.structural_strong==Some(true)).count(),
        "probabilityCalibrationSupported":probability_supported,
        "excludedOrders":excluded,"selectionExclusions":prepared.exclusion_reasons,
        "excludedNoTrainingContribution":no_contribution,"proposal":proposal,
        "holdout":{"unchangedProxy":metrics[0].wire(),"explicitCorrection":metrics[1].wire()},
        "historicalProvenanceVerified":false,"representativeLabelsVerified":false,
        "rankingOnly":fit.as_ref().and_then(|f|if f.blend<=0.0{
                metrics.iter().any(|m|m.paired>0).then_some(true)
            }else if metrics.iter().any(|m|m.decisions[2].applied>0){Some(false)}else{None}),
        "probabilityEvaluationStatus":if !probability_supported{"not_supported"}
            else if let Some(f)=&fit{
                if f.blend<=0.0{"zero_weight"}
                else if metrics.iter().any(|m|m.decisions[2].applied>0){"selected_local_policy_applied"}
                else{"selected_local_policy_not_observed"}
            }else{"no_fit"},
        "featureComparisonOperation":"fit_common_weight_profile","sharedFeatureDecisionReplay":feature.is_some(),
        "approved":false,"decisionChanged":false,"activeBlendWeight":0.0,
        "eligibleForAutomaticDecision":false});
    if approval_review{
        // Consume the already observed necessary rejection conditions.
        // Consume the approved repeat/scope rule, but the full evidence
        // and operating authorization remain unestablished.
        // Preserve only the exact inputs of a locally applied positive blend;
        // the separate feature trial was not combined with this policy.
        let applied=metrics.iter().any(|m|m.decisions[2].applied>0);
        let frozen=fit.as_ref().filter(|f|f.blend>0.0&&applied)
            .map(|f|{
                let mut candidate=freeze_type_support(ctx,&support);
                candidate["configuration"]=json!("baseline_type_probability_blend_scoped_v4");
                candidate["typeCompetitionScopes"]=json!(f.type_scopes.iter().flatten().map(|mask|
                    weights::TYPE_ROLES.iter().copied().filter(|role|type_bit(role)&*mask!=0)
                        .collect::<Vec<_>>()).collect::<Vec<_>>());
                candidate
            });
        if frozen.is_some(){
            let id=|o:&PreparedOrder<'_>|o.entry["sourceOrder"]["id"].as_str().map(str::to_owned).ok_or("적합 주문 ID 누락");
            // An empty calibration replay still belongs to the selected
            // cohort, but did not consume any calibration observation.
            let calibration=prepared.orders.iter().filter(|o|o.part==Cohort::Calibration)
                .zip(&calibration_orders).map(|(o,evaluated)|{
                    let labels=evaluated.calibration_observations.iter().map(|&i|&o.labels[i]);
                    let mut used=used_order_evidence(o,labels,false,None)?;
                    if evaluated.calibration_observations.is_empty(){
                        let failed=evaluated.decisions[0].iter().any(|d|d.failed>0);
                        used["cohortEligibility"]=json!({"client":client,"calibrationSamples":0,
                            "reason":if failed{"replay_failed"}else{"no_eligible_sample"}});
                    }
                    Ok((id(o)?,used))
                }).collect::<Result<BTreeMap<_,_>,String>>()?;
            // All attempted validation labels and protected observations
            // influence the approval comparison, including failed trials.
            let validation=validation_members.into_iter()
                .map(|o|Ok((id(o)?,used_order_evidence(o,o.labels.iter(),true,None)?)))
                .collect::<Result<BTreeMap<_,_>,String>>()?;
            let training=training_members.into_iter().map(|o|{
                let id=id(o)?;
                let used=used_order_evidence(o,o.labels.iter(),false,ledger.and_then(|l|l.get(&id)))?;
                Ok((id,used))
            }).collect::<Result<BTreeMap<_,_>,String>>()?;
            *members=Some([training,calibration,validation]);
        }
        let d=&requested_decisions[0];
        let n=d.correct+d.wrong+d.unresolved+d.failed;
        report["approvalReview"]=json!({"status":"not_authorized",
            "reason":if current_failed_orders>0{"current_approval_comparison_failed"}
                else if current_regressions>0{"current_approval_regression"}
                else{approval_block_reason(fit.as_ref(),&metrics,&requested_decisions[2],&scope_improved_orders,protected_regressions)},
            "currentApprovalComparison":(!current.is_empty()).then(||json!({"regressions":current_regressions,
                "failedOrders":current_failed_orders})) ,
            "otherVerifiedObservationProtection":{"baselineCorrect":protected_baseline_correct,
                "regressions":protected_regressions,"fullBusinessRulesVerified":false},
            "comparisonReference":"baseline-v1",
            "sameCaseComparison":{
                "unchangedProxy":{"feature":metrics[0].decisions[1].correctness_change_wire(),
                    "combined":metrics[0].decisions[2].correctness_change_wire()},
                "explicitCorrection":{"feature":metrics[1].decisions[1].correctness_change_wire(),
                    "combined":metrics[1].decisions[2].correctness_change_wire()}},
            "requestedTypeHoldout":{"eligible":n,"independentOrders":requested_orders,
                "selectedLocalAppliedImprovedOrders":requested_improved_orders,"baseline":d.wire(n),
                "feature":requested_decisions[1].wire(n),"combined":requested_decisions[2].wire(n),
                "combinedApplication":requested_decisions[2].application_wire(),
                "featureComparison":requested_decisions[1].correctness_change_wire(),
                "combinedComparison":requested_decisions[2].correctness_change_wire()},
            "frozenCandidate":frozen});
    }
    Ok(FitReplay::Evaluated(if include_feature{
        json!({"feature":feature_report,"probability":report})
    }else{report}))
}

// The user-approved repeat rule is a necessary condition for each
// predeclared scope; neither local matches nor two orders prove full
// composition safety, historical provenance or operational authority.
fn approval_block_reason(fit:Option<&ProbabilityFit>,metrics:&[ProbabilityMetrics;2],
    requested:&Decisions,improved_orders:&BTreeMap<u16,usize>,protected_regressions:usize)->&'static str{
    let Some(fit)=fit else{return "no_fitted_policy";};
    if fit.blend<=0.0{return "zero_weight";}
    if !metrics.iter().any(|m|m.decisions[2].applied>0){return "selected_local_policy_not_observed";}
    if metrics.iter().any(|m|m.decisions[2].baseline_correct_to_incorrect>0||
        m.decisions[2].new_analysis_failure>0){return "baseline_protection_not_verified";}
    if protected_regressions>0{return "other_verified_observation_regression";}
    if requested.applied_improvement==0{return "requested_type_applied_improvement_not_observed";}
    let Some(scopes)=fit.type_scopes.as_ref().filter(|s|!s.is_empty())else{return "type_scope_not_verified";};
    if !scopes.iter().any(|s|improved_orders.get(s).copied().unwrap_or(0)>=2){
        return "independent_requested_type_improvement_not_repeated";
    }
    if !scopes.iter().all(|s|improved_orders.get(s).copied().unwrap_or(0)>=2){
        return "proposed_type_scope_not_independently_verified";
    }
    "full_validation_and_operational_authorization_pending"
}

// The enclosing diagnostic owns the exact proposal and input digest.
// Keep only the immutable counts used by learning_distribution, not
// current aggregate ledger totals or the raw source orders.
fn freeze_type_support(ctx:&RelationContext<'_>,support:&Supports)->Value{
    let counts=support.iter().map(|(label,c)|(label.clone(),
        json!({"weak":c.weak,"positive":c.positive,"negative":c.negative})))
        .collect::<serde_json::Map<String,Value>>();
    json!({"configuration":"baseline_type_probability_blend_v1",
        "baselineProfile":weights::BASELINE.id,"baselineVersion":weights::BASELINE.version,
        "sourceEvidenceVersion":super::features::LEARNING_SOURCE_EVIDENCE_VERSION,
        "context":ctx.key(),"support":counts})
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn approval_proof_identity_does_not_store_source_text_or_accept_empty_witness(){
        let observation=json!({"source":{"start":0,"end":3,"text":"private source"},"task":"type"});
        let key=evidence_key(&observation);
        assert_eq!(key,json!([{"start":0,"end":3},"type",null]));
        let mut used=json!({"version":2,"source":"a".repeat(64),"observations":[]});
        assert!(!valid_used_order_evidence(&used));
        used["cohortEligibility"]=json!({"client":null,"calibrationSamples":0});
        assert!(!valid_used_order_evidence(&used));
        used["cohortEligibility"]["reason"]=json!("no_eligible_sample");
        assert!(valid_used_order_evidence(&used));
        used["cohortEligibility"]["calibrationSamples"]=json!(1);
        assert!(!valid_used_order_evidence(&used));
    }
    #[test]
    fn choose_uses_human_corrections_and_does_not_trade_weak_regression(){
        let t=|strong,weak|{let mut x=Tally::default();x.add(&Tally{
            strong_ok:strong,strong_n:2,weak_ok:weak,weak_n:2,..Tally::default()});x};
        assert_eq!(choose(&[t(0,2),t(2,1),t(1,2),t(1,2)]),2);
        assert_eq!(choose(&[t(1,2),t(1,2)]),0);
        assert_eq!(choose(&[Tally::default(),t(2,2)]),0);
    }
    #[test]
    fn common_profile_replay_preserves_baseline_and_frozen_pattern(){
        let raw="수취인: 김가상\n서울특별시 마포구 월드컵로 20\nGT-1 2개";
        let state=json!({"products":[{"id":"p","code":"GT-1","name":"GT-1","active":true,
            "variants":[{"id":"v","color":"Black"}]}],"aliases":[],"clients":[]});
        let baseline=super::super::analyze(raw,&state,None).unwrap();
        let trials=weights::training_trials();
        let mut n=0;
        super::super::replay_common_profiles(raw,&state,None,&trials,|i,out|{
            if i==0{assert_eq!(out,&baseline);}
            assert_eq!(out["documentStructure"],baseline["documentStructure"]);
            n+=1;
        }).unwrap();
        assert_eq!(n,trials.len());
        assert!(n>4);
    }
    #[test]
    fn probability_cohorts_are_disjoint_and_do_not_cross_boundaries(){
        let d=|day:u32|date(&json!(format!("2026-01-{day:02}T00:00:00Z"))).unwrap();
        let group=|a,b|cohort(&d(a),&d(b),&d(10),&d(20),&d(30));
        assert_eq!(group(1,9),Some(Cohort::Training));
        assert_eq!(group(10,19),Some(Cohort::Calibration));
        assert_eq!(group(20,29),Some(Cohort::Validation));
        for (a,b) in [(1,10),(9,11),(11,20),(19,21),(20,30),(1,1),(2,1)]{
            assert_eq!(group(a,b),None);
        }
        let payload=json!({"pattern":{"version":3,"roles":[1,2]},
            "task":"recipient_ownership","sourceKind":"address","orders":[],
            "calibrationFrom":"2026-01-10T00:00:00Z",
            "validationFrom":"2026-01-20T00:00:00Z","evaluationAsOf":"2026-01-30T00:00:00Z"});
        let out=super::super::execute("fit_common_probability_profile",payload.clone()).unwrap();
        assert!(out["proposal"].is_null());
        assert_eq!(out["activeBlendWeight"],0.0);
        assert_eq!(out["approved"],false);
        let feature=fit(&payload).unwrap();
        assert_eq!(feature["relationContext"]["task"],"recipient_ownership");
        assert_eq!(feature["reservedCalibrationOrders"],0);
        assert_eq!(feature["approved"],false);
        for task in ["type","product","variant","quantity","whole_order","partial_order","line_distance",
            "character_distance","paragraph_distance","repeat"]{
            let mut query=payload.clone();
            query["task"]=json!(task);
            query.as_object_mut().unwrap().remove("sourceKind");
            let ctx=relation_context(&query,&query["pattern"]).unwrap();
            assert!(ctx.key()["feature"].is_null());
            assert_eq!(ctx.probability_supported(),type_trial(task));
            let report=fit_probabilities(&query).unwrap();
            assert_eq!(report["probabilityCalibrationSupported"],type_trial(task));
            assert!(report["proposal"].is_null());
            assert!(report["selectionExclusions"].as_object().unwrap().is_empty());
        }
        let mut duplicate=payload;
        let entry=json!({"sourceOrder":{"id":"o","confirmationSnapshot":{"recognitionBaseline":
            {"initialAnalysis":{"documentStructure":{"pattern":{"version":3,"roles":[1,2]}}}}}}});
        duplicate["orders"]=json!([entry,entry]);
        assert!(fit_probabilities(&duplicate).unwrap_err().contains("중복 주문"));
    }

    // Typed synthetic slots preserve the original local test cases.
    // The production path uses DocumentFeatures::learning_slots.
    fn test_structure_context<T>(raw:&str,task:&str,specs:&[(&str,&[&'static str])],
        omit_boundary:Option<usize>,nested_first:bool,run:impl FnOnce(&StructuralTypeContext<'_>)->T)->Option<T>{
        let geometry=super::super::SourceGeometry::new(raw);
        let mut slots=Vec::new();let mut occurrences=Vec::new();let mut boundaries=BTreeSet::new();
        for (i,(token,roles)) in specs.iter().enumerate(){
            let start=raw.find(token).unwrap();let end=start+token.len();
            let span=super::super::DocumentSpan{start,end};
            let pos=super::super::features::position(&geometry,start);
            let begin=occurrences.len();
            let mut mask=0;
            for &role in *roles{
                occurrences.push(super::super::DocumentOccurrence{span,kind:role,product:None,alias:None});
                let kind=observations::source_type_kind(role).unwrap();
                mask|=if kind=="note"{32}else{super::super::features::learning_role(kind)};
            }
            slots.push(super::super::features::FeatureSlot{span,line:pos.line,paragraph:pos.paragraph,
                roles:mask,candidates:begin..occurrences.len()});
            if roles.len()==1&&omit_boundary!=Some(i){
                boundaries.insert(((start,end),observations::source_type_kind(roles[0]).unwrap()));
            }
        }
        let nested=vec![(slots[0].span,slots[0].roles&31,slots[0].span)];
        let context=StructuralTypeContext::from_slots(task,&geometry,slots.iter().enumerate().map(|(i,s)|
            (s,s.roles,s.roles&31,if i==0&&nested_first{nested.as_slice()}else{&[]})),&occurrences,&boundaries)?;
        Some(run(&context))
    }
    #[test]
    fn structural_type_labels_use_only_independent_common_slots_and_exact_ledger_keys(){
        let raw="010-1234-5678\n\n보면대";
        let specs:[(&str,&[&str]);2]=[("010-1234-5678",&["phone"]),("보면대",&["name","semantic"])];
        let key=|task,role|{
            test_structure_context(raw,task,&specs,None,false,|ctx|
                ctx.label(task,(15,18),role).map(|v|v.0.clone())).flatten()
        };
        assert_eq!(key("whole_order","name"),Some(json!(["phone","name"]).to_string()));
        assert_eq!(key("partial_order","product"),Some(json!(["phone","product"]).to_string()));
        assert_eq!(key("line_distance","product"),Some(json!([["phone","product"],2]).to_string()));
        assert_eq!(key("character_distance","name"),Some(json!([["phone","name"],15]).to_string()));
        assert_eq!(key("paragraph_distance","name"),Some(json!([["phone","name"],1]).to_string()));
        assert!(key("repeat","name").is_none());
        assert!(key("partial_order","quantity").is_none());
        test_structure_context(raw,"partial_order",&specs,None,false,|ctx|{
            assert!(ctx.label("partial_order",(15,19),"name").is_none());
            assert!(ctx.labels.values().flat_map(|(_,_,cells)|cells.values()).all(|v|v.get().is_none()));
        }).unwrap();
        assert!(test_structure_context(raw,"partial_order",&specs,Some(0),false,|_|()).is_none());
        assert!(test_structure_context(raw,"partial_order",&specs,None,true,|_|()).is_none());
        // A separate unresolved prefix cannot erase an exact later pair.
        let local:[(&str,&[&str]);3]=[("미확정",&["name"]),("전화",&["phone"]),("상품",&["name","semantic"])];
        test_structure_context("미확정 전화 상품","partial_order",&local,Some(0),false,|ctx|{
            assert_eq!(ctx.label("partial_order",(7,9),"product").map(|v|v.0.clone()),
                Some(json!(["phone","product"]).to_string()));
        }).unwrap();
        assert!(test_structure_context("미확정 전화 상품","whole_order",&local,Some(0),false,|_|()).is_none());
        for (task,expected) in [
            ("line_distance",json!([["phone","product"],2])),
            ("character_distance",json!([["phone","product"],4])),
            ("paragraph_distance",json!([["phone","product"],1])),
        ]{
            test_structure_context("미확정 전화\n\n상품",task,&local,Some(0),false,|ctx|{
                assert_eq!(ctx.label(task,(8,10),"product").map(|v|v.0.clone()),Some(expected.to_string()));
            }).unwrap();
        }
        let notes:[(&str,&[&str]);3]=[("전화",&["phone"]),("상품",&["name","semantic"]),("메모",&["note"])];
        test_structure_context("전화 상품 메모","whole_order",&notes,None,false,|ctx|{
            assert_eq!(ctx.label("whole_order",(3,5),"product").map(|v|v.0.clone()),
                Some(json!(["phone","product","note"]).to_string()));
        }).unwrap();
        let multiple:[(&str,&[&str]);4]=[("전화",&["phone"]),("가상",&["name","semantic"]),("주소",&["address"]),("상품",&["name","semantic"])];
        test_structure_context("전화 가상 주소 상품","partial_order",&multiple,None,false,|ctx|{
            assert_eq!(ctx.label("partial_order",(3,5),"name").map(|v|v.0.clone()),
                Some(json!(["phone","name"]).to_string()));
            assert_eq!(ctx.label("partial_order",(9,11),"product").map(|v|v.0.clone()),
                Some(json!(["address","product"]).to_string()));
        }).unwrap();
        assert!(test_structure_context("전화 가상 주소 상품","whole_order",&multiple,None,false,|_|()).is_none());
        let dependent:[(&str,&[&str]);2]=[("가상",&["name","semantic"]),("상품",&["name","semantic"])];
        assert!(test_structure_context("가상 상품","partial_order",&dependent,None,false,|_|()).is_none());
        // A missing unrelated role between exact endpoints does not
        // erase the most recent fixed role. A possible same-role gap does.
        let separated:[(&str,&[&str]);3]=[("주소",&["address"]),("미확정",&["phone"]),("상품",&["name","semantic"])];
        for (task,expected) in [
            ("partial_order",json!(["address","product"])),
            ("line_distance",json!([["address","product"],2])),
            ("character_distance",json!([["address","product"],7])),
            ("paragraph_distance",json!([["address","product"],0])),
        ]{
            test_structure_context("주소\n미확정\n상품",task,&separated,Some(1),false,|ctx|{
                let label=ctx.label(task,(7,9),"product").unwrap();
                assert_eq!(label.0,expected.to_string());
                assert_eq!(label.1.as_ref(),&[((0,2),"address"),((7,9),"product")]);
            }).unwrap();
        }
        let related:[(&str,&[&str]);3]=[("주소",&["address"]),("미확정",&["address"]),("상품",&["name","semantic"])];
        test_structure_context("주소\n미확정\n상품","partial_order",&related,Some(1),false,|ctx|{
            assert!(ctx.label("partial_order",(7,9),"product").is_none());
        }).unwrap();
        let repeated_local:[(&str,&[&str]);7]=[("미확정",&["address"]),("가",&["name"]),("나",&["name"]),
            ("다",&["name","semantic"]),("라",&["semantic"]),("마",&["semantic"]),("바",&["semantic"])];
        test_structure_context("미확정 가 나 다 라 마 바","repeat",&repeated_local,Some(0),false,|ctx|{
            assert_eq!(ctx.label("repeat",(8,9),"name").map(|v|v.0.clone()),Some(json!([1,3,0]).to_string()));
            assert_eq!(ctx.label("repeat",(8,9),"product").map(|v|v.0.clone()),Some(json!([1,4,0]).to_string()));
        }).unwrap();
        // Reuse the actual common feature normalization, not a new
        // ancestry classifier. The nested lexical address is not a
        // separately proven endpoint; an independent nested name is.
        let raw="서울시 마포구\n보면대";
        let geometry=super::super::SourceGeometry::new(raw);
        let mut occurrences=Vec::new();
        for (word,kind) in [("서울시 마포구","address"),("마포구","address"),
            ("보면대","name"),("보면대","product_type")]{
            let start=raw.find(word).unwrap();
            occurrences.push(super::super::DocumentOccurrence{span:super::super::DocumentSpan{start,end:start+word.len()},
                kind,product:None,alias:None});
        }
        occurrences.sort_unstable();
        let mut document=super::super::DocumentCandidates{rows:vec![],partitions:vec![],
            boundary_lines:Default::default(),occurrences,incomplete:false,source_relations:std::sync::OnceLock::new()};
        let boundaries=BTreeSet::from([((0,"서울시 마포구".len()),"address")]);
        let start=raw.find("보면대").unwrap();
        let source=(geometry.utf16(start),geometry.utf16(raw.len()));
        {
            let features=super::super::features::DocumentFeatures::build(&geometry,&document).unwrap();
            for (task,expected) in [("partial_order",json!(["address","product"])),
                ("whole_order",json!(["address","product"]))]{
                let context=StructuralTypeContext::from_slots(task,&geometry,features.learning_slots(),
                    features.occurrences,&boundaries).unwrap();
                let label=context.label(task,source,"product").unwrap();
                assert_eq!(label.0,expected.to_string());
                assert_eq!(label.1.as_ref(),&[((0,7),"address"),(source,"product")]);
            }
            let child=raw.find("마포구").unwrap();
            let separate=BTreeSet::from([((0,"서울시 마포구".len()),"address"),
                ((child,child+"마포구".len()),"address")]);
            assert!(StructuralTypeContext::from_slots("whole_order",&geometry,features.learning_slots(),
                features.occurrences,&separate).is_none());
        }
        let child=raw.find("마포구").unwrap();
        document.occurrences.push(super::super::DocumentOccurrence{span:super::super::DocumentSpan{start:child,
            end:child+"마포구".len()},kind:"name",product:None,alias:None});
        document.occurrences.sort_unstable();
        let features=super::super::features::DocumentFeatures::build(&geometry,&document).unwrap();
        assert!(StructuralTypeContext::from_slots("whole_order",&geometry,features.learning_slots(),
            features.occurrences,&boundaries).is_none());
        let mut counts=Supports::new();
        let labels=vec!["name".to_owned(),"product".to_owned()];
        counts.insert("name".into(),Support{weak:0,positive:3,negative:0});
        assert!(learning_distribution(&labels,&counts,0.0,true).is_none());
        counts.insert("product".into(),Support{weak:0,positive:1,negative:0});
        assert!(learning_distribution(&labels,&counts,0.0,true).is_some());
        let repeated:[(&str,&[&str]);6]=[("가",&["name"]),("나",&["name"]),("다",&["name","semantic"]),
            ("라",&["semantic"]),("마",&["semantic"]),("바",&["semantic"])];
        test_structure_context("가 나 다 라 마 바","repeat",&repeated,None,false,|context|{
            assert!(context.labels.values().flat_map(|(_,_,cells)|cells.values()).all(|v|v.get().is_none()));
            assert_eq!(context.label("repeat",(4,5),"name").map(|v|v.0.clone()),Some(json!([1,3,0]).to_string()));
            assert!(context.labels[&(4,5)].2["product"].get().is_none());
            assert_eq!(context.label("repeat",(4,5),"product").map(|v|v.0.clone()),Some(json!([1,4,0]).to_string()));
            // A repeat scan occurs once, when the role is first consumed.
            assert!(std::ptr::eq(context.label("repeat",(4,5),"product").unwrap(),
                context.label("repeat",(4,5),"product").unwrap()));
        }).unwrap();
    }
    #[test]
    fn common_type_consumer_uses_structural_support_without_overriding_explicit_boundary(){
        let raw="010-1234-5678\n\n보면대";
        let geometry=super::super::SourceGeometry::new(raw);
        let start=raw.find("보면대").unwrap();
        let line=&raw[start..];
        let span=(geometry.utf16(start),geometry.utf16(raw.len()));
        let pattern=json!({"version":3,"roles":[2,9]});
        let first=json!({"documentStructure":{"pattern":pattern,"structuralSourceVersion":1,
            "slots":[
                {"start":0,"line":0,"scalar":0,"paragraph":0,"roles":2,
                 "structuralSource":{"independentRoles":2,"nested":[]}},
                {"start":span.0,"line":2,"scalar":span.0,"paragraph":1,"roles":9,
                 "structuralSource":{"independentRoles":9,"nested":[]}}
            ],
            "learningSourceEvidence":{"version":super::super::features::LEARNING_SOURCE_EVIDENCE_VERSION,
                "occurrences":[{"start":0,"end":13,"kind":"mobile"},
                    {"start":span.0,"end":span.1,"kind":"name"},
                    {"start":span.0,"end":span.1,"kind":"semantic"}],
                "boundaries":[{"start":0,"end":13,"kind":"mobile"}]}}});
        let specs:[(&str,&[&str]);2]=[("010-1234-5678",&["mobile"]),("보면대",&["name","semantic"])];
        test_structure_context(raw,"partial_order",&specs,None,false,|context|{
        let state=json!({"products":[],"aliases":[],"clients":[]});
        let mut search=super::super::ProductSearch::new(&state,"");
        search.prepare(line);
        let proposal=super::super::NameProposal{span:(0,line.len()),
            requirement:super::super::NameRequirement::NotProduct};
        let mut support=Supports::new();
        support.insert(json!(["mobile","name"]).to_string(),Support{weak:0,positive:20,negative:0});
        support.insert(json!(["mobile","product"]).to_string(),Support{weak:0,positive:0,negative:20});
        let fit=ProbabilityFit{base:(1.0,0.0),learning:(1.0,0.0),weak:0.0,blend:1.0,type_scopes:None};
        let spec=BlendSpec{pattern:&pattern,task:"partial_order",kind:"",counts:&support,fit:&fit};
        let mut policy=ReplayPolicy{first:&first,task:"partial_order",kind:"",targets:&[],
            blend:None,fallback:None,compare_local:true,structural:Some(context)};
        // The existing explicit boundary is ineligible even when a
        // structural context is present. No role cell may initialize.
        let explicit=super::super::NameProposal{requirement:super::super::NameRequirement::Structural,..proposal};
        let mut protected=Vec::new();
        let result=super::super::evaluate_field_types(line,&[explicit],&mut search,&mut None,
            &[],&[],None,Some((&policy,&geometry,&mut protected)));
        assert_eq!(result.name,Some((0,line.len())));
        assert!(protected.is_empty());
        assert!(context.labels.values().flat_map(|(_,_,cells)|cells.values()).all(|v|v.get().is_none()));
        let mut baseline=Vec::new();
        let ordinary=super::super::evaluate_field_types(line,&[proposal],&mut search,&mut None,
            &[],&[],None,Some((&policy,&geometry,&mut baseline)));
        assert!(ordinary.name.is_none());
        assert_eq!(baseline.len(),1);
        assert!(context.labels.values().flat_map(|(_,_,cells)|cells.values()).all(|v|v.get().is_some()));
        policy.blend=Some(spec);
        let mut inputs=Vec::new();
        let learned=super::super::evaluate_field_types(line,&[proposal],&mut search,&mut None,
            &[],&[],None,Some((&policy,&geometry,&mut inputs)));
        assert_eq!(learned.name,Some((0,line.len())));
        assert_eq!(inputs.len(),1);
        let combined=inputs.pop().unwrap().wire();
        assert_eq!(combined["policyStatus"],"applied");
        assert_eq!(same_local_competition(&baseline.pop().unwrap().wire(),&combined),Some(true));
        // Local arithmetic/consumer fixture only, not an approval.
        // A replacement that cannot apply preserves the existing fallback,
        // but its improvement cannot be credited to the replacement.
        let unsupported=Supports::new();
        policy.blend=Some(BlendSpec{counts:&unsupported,..spec});
        policy.fallback=Some(spec);
        let mut inputs=Vec::new();
        let retained=super::super::evaluate_field_types(line,&[proposal],&mut search,&mut None,
            &[],&[],None,Some((&policy,&geometry,&mut inputs)));
        assert_eq!(retained.name,learned.name);
        assert_eq!(inputs.len(),1);
        let status=inputs.pop().unwrap().wire();
        assert_eq!(status["policyStatus"],"fallback_applied");
        assert_eq!(replacement_application(status["policyStatus"].as_str(),false),"not_applied");
        assert_eq!(replacement_application(status["policyStatus"].as_str(),true),"applied");
        policy.blend=Some(spec);
        let mut inputs=Vec::new();
        let retained_exact=super::super::evaluate_field_types(line,&[proposal],&mut search,&mut None,
            &[],&[],None,Some((&policy,&geometry,&mut inputs)));
        assert_eq!(retained_exact.name,learned.name);
        let status=inputs.pop().unwrap().wire();
        assert_eq!(replacement_application(status["policyStatus"].as_str(),true),"not_applied");
        let units=raw.encode_utf16().collect::<Vec<_>>();
        let observation=json!({"task":"type","source":{"start":span.0,"end":span.1},
            "finalCandidates":["name"],"outcome":"explicit_correction_observed"});
        let first_role=json!({"task":"type","source":{"start":0,"end":13},
            "initialCandidates":["mobile"],"finalCandidates":["mobile"],
            "eligibleForCandidateLearning":true,"outcome":"unchanged_observed"});
        let mut observed=observation.clone();
        observed["initialCandidates"]=json!(["product"]);
        observed["negativeCandidates"]=json!(["product"]);
        observed["positiveCandidates"]=json!(["name"]);
        observed["eligibleForCandidateLearning"]=json!(true);
        let observations=[first_role,observed];
        let report=json!({"competitionInputs":[combined]});
        let verify=|task:&str,target:&Value|learning_context::structural_truth(
            &first["documentStructure"],observations.iter(),None,task,target);
        let sample=common_sample(&units,&report,&observation,false,verify).unwrap();
        assert_eq!(sample.structural_strong,Some(true));
        assert!(common_sample(&units,&report,&observation,false,|_,_|None).is_none());
        let mut mismatch=observations.clone();
        mismatch[0]["initialCandidates"]=json!(["phone"]);
        mismatch[0]["finalCandidates"]=json!(["phone"]);
        assert!(common_sample(&units,&report,&observation,false,|task,target|
            learning_context::structural_truth(&first["documentStructure"],mismatch.iter(),None,task,target)).is_none());
        assert_eq!(sample.labels[sample.truth],json!(["mobile","name"]).to_string());
        assert!(sample.complete_support);
        // Structural name evidence keeps its original precedence and
        // never becomes a learned type competition.
        let explicit=super::super::NameProposal{requirement:super::super::NameRequirement::Structural,..proposal};
        let mut protected=Vec::new();
        let result=super::super::evaluate_field_types(line,&[explicit],&mut search,&mut None,
            &[],&[],None,Some((&policy,&geometry,&mut protected)));
        assert_eq!(result.name,Some((0,line.len())));
        assert!(protected.is_empty());
        }).unwrap();
    }
    #[test]
    fn recorded_catalog_digest_rejects_changed_content_even_at_the_same_revision(){
        let pattern=json!({"version":3,"roles":[1,2]});
        let mut catalog=json!({"revision":7,"products":[{"id":"p","code":"GT-1"}],
            "aliases":[],"clients":[{"id":"c","name":"가상"}]});
        let digest=catalog_input_digest(&catalog).unwrap();
        let mut entry=json!({"frozenState":catalog,"sourceOrder":{"learningActive":true,
            "confirmationSnapshot":{"raw":"원문","recognitionBaseline":{"initialAnalysis":{
                "documentStructure":{"pattern":pattern},"recognitionContext":{
                    "catalogRevision":7,"catalogInputDigest":digest}
            }}}}});
        assert!(frozen_input(&entry,&pattern,&FrozenCatalogs::new()).is_ok());
        let mut shared=entry.clone();
        let state=shared.as_object_mut().unwrap().remove("frozenState").unwrap();
        let mut payload=json!({"frozenCatalogs":{}});
        payload["frozenCatalogs"][&digest]=state;
        let catalogs=frozen_catalogs(&payload).unwrap();
        assert!(frozen_input(&shared,&pattern,&catalogs).is_ok());
        assert!(frozen_input(&shared,&pattern,&FrozenCatalogs::new()).is_err());
        payload["frozenCatalogs"][&digest]["products"][0]["code"]=json!("709");
        assert!(frozen_catalogs(&payload).is_err());
        catalog["revision"]=json!(8);
        catalog["confirmedTitleCounts"]=json!({"거래처":{"c":1}});
        entry["frozenState"]=catalog.clone();
        assert!(frozen_input(&entry,&pattern,&FrozenCatalogs::new()).is_ok());
        catalog["revision"]=json!(7);
        catalog["products"][0]["code"]=json!("709");
        entry["frozenState"]=catalog.clone();
        assert!(frozen_input(&entry,&pattern,&FrozenCatalogs::new()).is_err());
        catalog["products"][0]["code"]=json!("GT-1");
        catalog["clients"][0]["name"]=json!("변경");
        entry["frozenState"]=catalog;
        assert!(frozen_input(&entry,&pattern,&FrozenCatalogs::new()).is_err());
    }
    #[test]
    fn frozen_recognition_replays_the_recorded_explicit_selection_guard(){
        let pattern=json!({"version":3,"roles":[1,2]});
        let mut entry=json!({"frozenState":{"revision":7},"sourceOrder":{"learningActive":true,
            "confirmationSnapshot":{"raw":"원문","recognitionBaseline":{"initialAnalysis":{
                "documentStructure":{"pattern":pattern},"recognitionContext":{
                    "catalogRevision":7,"clientId":"c","orderType":"AGENCY"}
            }}}}});
        let catalogs=FrozenCatalogs::new();
        assert_eq!(frozen_input(&entry,&pattern,&catalogs).unwrap().2,
            Some(json!({"id":"c","orderType":"AGENCY"})));
        entry["sourceOrder"]["confirmationSnapshot"]["recognitionBaseline"]["initialAnalysis"]
            ["recognitionContext"]["explicitSalesSelection"]=json!(true);
        assert_eq!(frozen_input(&entry,&pattern,&catalogs).unwrap().2,
            Some(json!({"id":"c","orderType":"AGENCY","explicitSalesSelection":true})));
    }
    #[test]
    fn recorded_first_analysis_time_cannot_be_reassigned_to_another_cohort(){
        let pattern=json!({"version":3,"roles":[1,2]});
        let mut entry=json!({"analysisAt":"2026-01-01T00:00:00Z",
            "frozenState":{"revision":7},"sourceOrder":{"learningActive":true,
                "confirmationSnapshot":{"raw":"원문","recognitionBaseline":{"initialAnalysis":{
                    "documentStructure":{"pattern":pattern},
                    "recognitionContext":{"catalogRevision":7,"analysisAt":"2026-01-01T09:00:00+09:00"}
                }}}}});
        assert!(frozen_input(&entry,&pattern,&FrozenCatalogs::new()).is_ok());
        entry["analysisAt"]=json!("2026-01-11T00:00:00Z");
        assert!(frozen_input(&entry,&pattern,&FrozenCatalogs::new()).is_err());
        entry["sourceOrder"]["confirmationSnapshot"]["recognitionBaseline"]["initialAnalysis"]
            ["recognitionContext"]["analysisAt"]=json!("invalid");
        assert!(frozen_input(&entry,&pattern,&FrozenCatalogs::new()).is_err());
    }

    #[test]
    fn actual_approval_impact_uses_only_the_common_trial_wire(){
        // Wire-level boundary test, not independently confirmed orders.
        let units="가나".encode_utf16().collect::<Vec<_>>();
        let output=|status:&str|json!({"competitionInputs":[{"task":"type",
            "source":{"start":0,"end":1,"text":"가"},"policyStatus":status}]});
        let mut trials=[Some(json!({})),None,Some(output("not_applied")),None];
        assert_eq!(approval_trial_impact(&units,&trials,false,false,false),Some(BTreeSet::new()));
        trials[2]=Some(output("applied"));
        assert_eq!(approval_trial_impact(&units,&trials,false,false,false),Some(BTreeSet::from([(0,1)])));
        assert_eq!(approval_trial_impact(&units,&trials,false,true,false),Some(BTreeSet::new()));
        trials[2]=Some(output("fallback_applied"));
        assert_eq!(approval_trial_impact(&units,&trials,false,true,false),Some(BTreeSet::from([(0,1)])));
        trials[2]=Some(output("unknown"));
        assert_eq!(approval_trial_impact(&units,&trials,false,false,false),None);
        trials[2]=Some(output("not_applied"));
        assert_eq!(approval_trial_impact(&units,&trials,true,false,true),None);
        trials[3]=Some(output("applied"));
        assert_eq!(approval_trial_impact(&units,&trials,true,false,true),Some(BTreeSet::from([(0,1)])));
        trials[0]=None;
        assert_eq!(approval_trial_impact(&units,&trials,true,false,true),None);
    }
    #[test]
    fn probability_fitting_uses_only_calibration_and_preserves_fallback(){
        // Mathematical fixture only; independent order and source
        // membership are exercised separately through the replay path.
        let order=|truth|ProbabilityOrder{
            samples:vec![ProbabilitySample{base:vec![0.9,0.1],
                labels:vec!["previous".into(),"next".into()],truth,strong:true,requested_type:false,structural_strong:None,
                complete_support:false,baseline_confirmed:truth==0,
                blended_confirmed:None,feature_confirmed:None}],
            eligible:[0,1],decisions:[[Decisions::default(),Decisions{correct:usize::from(truth==0),
                wrong:usize::from(truth!=0),..Decisions::default()}],[Decisions::default();2],[Decisions::default();2]],
            requested_improved_scopes:BTreeSet::new(),protected_baseline_correct:0,protected_regressions:0,
            current_regressions:0,current_comparison_failed:false,calibration_observations:Vec::new(),replacement_improved:0,
            replacement_impact:None,independence_failed:false,
        };
        let mut support=Supports::new();
        support.insert("previous".into(),Support{weak:0,positive:0,negative:20});
        support.insert("next".into(),Support{weak:0,positive:20,negative:0});
        let calibration=(0..10).map(|_|order(1)).collect::<Vec<_>>();
        assert!(fit_calibration(&calibration,&Supports::new(),None).is_none());
        assert!(fit_calibration(&calibration[..1],&support,None).is_none());
        let fit=fit_calibration(&calibration,&support,None).unwrap();
        assert!(fit.blend>0.0);
        // Structural reference check only: no stored authority is minted.
        let mut policy=StoredTypePolicy{pattern:Value::Null,client:None,counts:Supports::new(),
            fit:fit.clone(),used_orders:BTreeSet::new(),reference_digest:"a".repeat(64)};
        let first=json!({"input":"a".repeat(64),"evidence":{"order":"first"}}).to_string();
        let changed=json!({"input":"a".repeat(64),"evidence":{"order":"changed"}}).to_string();
        policy.bind_reference(0,&first);
        let initial=policy.reference_digest().to_owned();
        policy.bind_reference(0,&first);
        assert_eq!(policy.reference_digest(),initial.as_str());
        policy.bind_reference(0,&changed);
        assert_ne!(policy.reference_digest(),initial.as_str());
        policy.bind_reference(1,&first);
        assert_ne!(policy.reference_digest(),initial.as_str());
        // Context/consumption boundary fixture only. The other client's
        // consumed order must not veto an unrelated comparison, but the
        // same order cannot be used against its applicable prior policy.
        let mut exact_a=policy;
        exact_a.client=Some("a".into());
        exact_a.used_orders.insert("a-used".into());
        let exact_b=StoredTypePolicy{pattern:Value::Null,client:Some("b".into()),counts:Supports::new(),
            fit:fit.clone(),used_orders:BTreeSet::from(["b-used".into()]),reference_digest:"b".repeat(64)};
        let general=StoredTypePolicy{pattern:Value::Null,client:None,counts:Supports::new(),
            fit:fit.clone(),used_orders:BTreeSet::from(["general-used".into()]),reference_digest:"c".repeat(64)};
        let references=[exact_a,exact_b,general];
        assert!(independent_current_order(&references,&Value::Null,Some("a"),"b-used"));
        assert!(!independent_current_order(&references,&Value::Null,Some("a"),"a-used"));
        assert!(!independent_current_order(&references,&Value::Null,Some("b"),"b-used"));
        assert!(!independent_current_order(&references,&Value::Null,Some("a"),"general-used"));
        assert!(independent_current_order(&references,&Value::Null,Some("b"),"fresh"));
        let mut metrics=ProbabilityMetrics::default();
        metrics.add_order(&order(0),&support,Some(&fit),true);
        assert_eq!(metrics.eligible,1);
        assert_eq!(metrics.paired,1);
        assert_eq!(metrics.base_rank_correct,1);
        assert_eq!(metrics.blend_rank_correct,0);
        assert_eq!(metrics.baseline_correct,1);
        assert_eq!(metrics.wire()["pairedBaselineConfirmedAgreement"],1.0);
        let mut missing=ProbabilityMetrics::default();
        missing.add_order(&order(1),&support,None,true);
        assert_eq!(missing.eligible,1);
        assert_eq!(missing.paired,0);
        assert!(missing.wire()["combinedBrier"].is_null());
        assert!(missing.wire()["pairedBaselineConfirmedAgreement"].is_null());
        let mut failed=order(1);
        failed.decisions[1][1].record(Ok(Some(true)),false);
        failed.decisions[2][1].record(Err(()),false);
        let mut report=ProbabilityMetrics::default();
        report.add_order(&failed,&support,None,true);
        let all=&report.wire()["allDecisions"];
        assert_eq!(all["baseline"]["total"],1);
        assert_eq!(all["feature"]["correct"],1);
        assert_eq!(all["combined"]["analysisFailed"],1);
        assert_eq!(all["combined"]["agreement"],0.0);
        // A paired comparison retains the same denominator even if one
        // trial fails; a no-fit fallback is never an applied policy.
        let mut fixed=order(0);
        fixed.decisions[1][1].record(Ok(Some(true)),false);
        fixed.decisions[2][1].record(Err(()),false);
        fixed.samples[0].feature_confirmed=Some(true);
        let mut paired=ProbabilityMetrics::default();
        paired.add_order(&fixed,&support,Some(&fit),true);
        let report=paired.wire();
        assert_eq!(report["paired"],1);
        assert_eq!(report["pairedBaselineConfirmedAgreement"],1.0);
        assert_eq!(report["pairedCombinedConfirmedAgreement"],0.0);
        assert_eq!(report["pairedCombinedAnalysisFailures"],1);
        assert_eq!(report["pairedFeatureConfirmedAgreement"],1.0);
        assert_eq!(report["combinedDecisionSamples"],0);
        // Necessary rejection gates and paired outcome arithmetic only.
        // This mathematical fixture is not a type fit or authorization.
        let mut d=Decisions::default();
        for (base,candidate,applied) in [
            (Ok(Some(false)),Ok(Some(true)),true),
            (Ok(None),Ok(Some(true)),false),
            (Err(()),Ok(Some(true)),true),
            (Ok(Some(true)),Ok(Some(false)),true),
            (Ok(Some(true)),Ok(None),true),
            (Ok(Some(true)),Err(()),false),
            (Ok(Some(false)),Err(()),false),
        ]{d.record_correctness_change(base,candidate,applied);}
        let mut merged=Decisions::default();merged.add(d);
        let wire=merged.correctness_change_wire();
        for key in ["baselineWrongToCorrect","baselineUnconfirmedToCorrect","baselineAnalysisFailedToCorrect",
            "baselineCorrectToWrong","baselineCorrectToUnconfirmed","baselineCorrectToAnalysisFailed",
            "selectedLocalAppliedImprovement"]{assert_eq!(wire[key],1,"{key}");}
        assert_eq!(wire["baselineNotCorrectToCorrect"],3);
        assert_eq!(wire["baselineCorrectToNotCorrect"],3);
        assert_eq!(wire["newAnalysisFailure"],2);
        let mut gates=[ProbabilityMetrics::default(),ProbabilityMetrics::default()];
        let mut repeated=BTreeMap::new();
        assert_eq!(approval_block_reason(None,&gates,&d,&repeated,0),"no_fitted_policy");
        let zero=ProbabilityFit{blend:0.0,..fit.clone()};
        assert_eq!(approval_block_reason(Some(&zero),&gates,&d,&repeated,0),"zero_weight");
        // Reuse the positive mathematical fit already produced above.
        assert_eq!(approval_block_reason(Some(&fit),&gates,&d,&repeated,0),"selected_local_policy_not_observed");
        gates[0].decisions[2].applied=1;
        assert_eq!(approval_block_reason(Some(&fit),&gates,&Decisions::default(),&repeated,0),
            "requested_type_applied_improvement_not_observed");
        gates[1].decisions[2].new_analysis_failure=1;
        assert_eq!(approval_block_reason(Some(&fit),&gates,&d,&repeated,0),"baseline_protection_not_verified");
        gates[1].decisions[2].new_analysis_failure=0;
        gates[1].decisions[2].baseline_correct_to_incorrect=1;
        assert_eq!(approval_block_reason(Some(&fit),&gates,&d,&repeated,0),"baseline_protection_not_verified");
        gates[1].decisions[2].baseline_correct_to_incorrect=0;
        assert_eq!(approval_block_reason(Some(&fit),&gates,&d,&repeated,1),"other_verified_observation_regression");
        assert_eq!(approval_block_reason(Some(&fit),&gates,&d,&repeated,0),"type_scope_not_verified");
        let first=type_competition_scope(["name","product"].into_iter()).unwrap();
        let second=type_competition_scope(["name","address"].into_iter()).unwrap();
        assert_eq!(type_competition_scope(["product","name"].into_iter()),Some(first));
        assert!(type_competition_scope(["name","name"].into_iter()).is_none());
        let scoped=ProbabilityFit{type_scopes:Some(BTreeSet::from([first,second])),..fit};
        assert!(scoped.covers(&["product".into(),"name".into()]));
        assert!(!scoped.covers(&["product".into(),"quantity".into()]));
        repeated.insert(first,1);repeated.insert(second,1);
        assert_eq!(approval_block_reason(Some(&scoped),&gates,&d,&repeated,0),
            "independent_requested_type_improvement_not_repeated");
        repeated.insert(first,2);
        assert_eq!(approval_block_reason(Some(&scoped),&gates,&d,&repeated,0),
            "proposed_type_scope_not_independently_verified");
        repeated.insert(second,2);
        assert_eq!(approval_block_reason(Some(&scoped),&gates,&d,&repeated,0),
            "full_validation_and_operational_authorization_pending");
        // Mathematical selection/fit fixture, not real audited orders.
        let type_order=|other:&str,truth:usize,requested:bool|{
            let mut o=order(truth);
            o.samples[0].labels=vec!["name".into(),other.into()];
            o.samples[0].complete_support=true;
            o.samples[0].requested_type=requested;
            o
        };
        let counts=Supports::from([
            ("name".into(),Support{weak:0,positive:0,negative:20}),
            ("product".into(),Support{weak:0,positive:20,negative:0}),
            ("address".into(),Support{weak:0,positive:20,negative:0})]);
        let mut mixed=(0..10).map(|_|type_order("product",1,true)).collect::<Vec<_>>();
        mixed.extend((0..10).map(|_|type_order("address",0,true)));
        assert_eq!(select_type_scope(&mixed,&counts),Some(first));
        let selected=fit_selected_type_scope(&mixed,&counts,first).unwrap();
        let only=fit_calibration(&mixed[..10],&counts,Some(first)).unwrap();
        assert_eq!((selected.base,selected.learning,selected.weak,selected.blend),
            (only.base,only.learning,only.weak,only.blend));
        assert!(selected.covers(&["name".into(),"product".into()]));
        assert!(!selected.covers(&["name".into(),"address".into()]));
        assert!(fit_selected_type_scope(&mixed[..1],&counts,first).is_none());
        assert_eq!(select_type_scope(&mixed[10..],&counts),None);
        assert_eq!(select_type_scope(&[type_order("product",1,false)],&counts),None);
        assert_eq!(select_type_scope(&mixed,&Supports::new()),None);
        mixed.reverse();
        assert_eq!(select_type_scope(&mixed,&counts),Some(first));
        // Equal independent opportunities, even with duplicate rows,
        // do not produce a priority based on iteration order.
        let mut duplicate=type_order("product",1,true);
        duplicate.samples.push(type_order("product",1,true).samples.pop().unwrap());
        assert_eq!(select_type_scope(&[duplicate,type_order("address",1,true)],&counts),None);
        // Product has more opportunities (9), but only nine supported
        // orders. Address has eight opportunities in ten supported orders.
        let mut feasible=(0..9).map(|_|type_order("product",1,true)).collect::<Vec<_>>();
        feasible[0].samples.push(type_order("product",1,true).samples.pop().unwrap());
        feasible.extend((0..8).map(|_|type_order("address",1,true)));
        feasible.extend((0..2).map(|_|type_order("address",1,false)));
        assert_eq!(select_type_scope(&feasible,&counts),Some(second));
        assert_eq!(select_type_scope(&feasible[..9],&counts),None);
        assert!(fit_selected_type_scope(&feasible,&counts,second).is_some());
        // A genuine tie between feasible scopes must still defer.
        let mut tied=(0..10).map(|_|type_order("product",1,true)).collect::<Vec<_>>();
        tied.extend((0..10).map(|_|type_order("address",1,true)));
        assert_eq!(select_type_scope(&tied,&counts),None);
        tied[0].samples.push(type_order("product",1,true).samples.pop().unwrap());
        assert_eq!(select_type_scope(&tied,&counts),None);
        let single=ProbabilityFit{type_scopes:Some(BTreeSet::from([first])),..selected};
        repeated.remove(&second);
        assert_eq!(approval_block_reason(Some(&single),&gates,&d,&repeated,0),
            "full_validation_and_operational_authorization_pending");
    }
    #[test]
    fn probability_samples_use_common_score_coordinates_not_selected_rows(){
        let raw=concat!("수취인: 김가상\n서울특별시 마포구 월드컵로 20\n010-1234-5678\n",
            "메모: 문 앞\n메모: 평일 배송\n메모: 경비실\n메모: 부재 시 연락\n",
            "경기도 성남시 분당구 불정로 6\n수취인: 박가상");
        let state=json!({"products":[],"aliases":[],"clients":[]});
        let mut evaluated=None;
        super::super::replay_common_profiles_inner(raw,&state,None,&[weights::BASELINE],true,Some(("recipient_ownership","address")),None,
            |_,out|evaluated=Some(out.unwrap().clone())).unwrap();
        let out=evaluated.unwrap();
        let geometry=super::super::SourceGeometry::new(raw);
        let units=raw.encode_utf16().collect::<Vec<_>>();
        let span=|token:&str|{
            let a=raw.find(token).unwrap();
            json!({"start":geometry.utf16(a),"end":geometry.utf16(a+token.len())})
        };
        let o=json!({"task":"recipient_ownership","sourceKind":"address",
            "source":span("경기도 성남시 분당구 불정로 6"),"finalAnchor":span("박가상"),
            "finalCandidates":["next"],"outcome":"unchanged_observed"});
        let sample=common_sample(&units,&out,&o,true,|_,_|None).expect("competitive address relation");
        assert_eq!(sample.labels.len(),2);
        assert_eq!(sample.labels[sample.truth],"next");
        assert!(correct_rank(&sample.base,sample.truth));
        // Same anchor and original address fragment, but a changed full
        // address must not pass value protection. Formatting alone is safe.
        let expected=observations::protected_business_value(&units,&out["recipients"],&o).unwrap();
        let mut changed_address=out.clone();
        let row=changed_address["recipients"].as_array_mut().unwrap().iter_mut()
            .find(|r|r["name"]=="박가상").unwrap();
        row["address"]=json!("경기도 성남시 분당구 불정로 6 999호");
        assert_eq!(observations::replay_resolution(&units,&changed_address,&o),Some(true));
        assert_ne!(observations::protected_business_value(&units,&changed_address["recipients"],&o),Some(expected.clone()));
        let mut display_address=out.clone();
        let row=display_address["recipients"].as_array_mut().unwrap().iter_mut()
            .find(|r|r["name"]=="박가상").unwrap();
        row["address"]=json!("경기도 성남시 분당구 불정로  6  ");
        assert_eq!(observations::replay_resolution(&units,&display_address,&o),Some(true));
        assert_eq!(observations::protected_replay(&units,&display_address,&o,Some(&expected),&mut None),(true,true));
        assert_eq!(observations::protected_replay(&units,&changed_address,&o,Some(&expected),&mut None),(true,false));
        assert_eq!(observations::protected_business_value(&units,&display_address["recipients"],&o),Some(expected));
        // The math is not an alternative recognition dispatcher.
        let plain=super::super::analyze(raw,&state,None).unwrap();
        assert_eq!(out["recipients"],plain["recipients"]);
        assert!(plain.get("decisionTrace").is_none());
        let pattern=&out["documentStructure"]["pattern"];
        let mut support=Supports::new();
        support.insert("previous".into(),Support{weak:0,positive:100,negative:0});
        support.insert("next".into(),Support{weak:0,positive:0,negative:100});
        let force_trial=ProbabilityFit{base:(1.0,0.0),learning:(1.0,0.0),weak:0.0,blend:1.0,type_scopes:None};
        let spec=BlendSpec{pattern,task:"recipient_ownership",kind:"address",counts:&support,fit:&force_trial};
        let mut replays=Vec::new();
        super::super::replay_common_profiles_inner(raw,&state,None,
            &[weights::BASELINE,weights::BASELINE],true,Some(("recipient_ownership","address")),Some(spec),|_,v|replays.push(v.unwrap().clone())).unwrap();
        assert_eq!(replays.len(),2);
        assert_eq!(replays[0]["recipients"],out["recipients"]);
        assert_eq!(replays[0]["documentStructure"],replays[1]["documentStructure"]);
        assert!(replays[1]["decisionTrace"]["entries"].as_array().unwrap().iter().any(|v|
            v["kind"]=="recipientOwner"&&v["probabilityRecommendationApplied"]==true));
        // Existing recipient composition conflict/confirmation policy is
        // still the consumer; the probability recommendation is not a
        // command to assign the field.
        for v in replays[1]["decisionTrace"]["entries"].as_array().unwrap().iter().filter(|v|
            v["kind"]=="recipientOwner"&&v["probabilityRecommendationApplied"]==true){
            if !v["confirmationBlocker"].is_null(){assert!(v["selected"].is_null());}
        }
        let baseline_only=matching_competition(&units,&out["competitionInputs"],&o).unwrap();
        assert!(baseline_only.get("localConfirmationSupport").is_none());
        assert!(baseline_only.get("applied").is_none());
        let original=matching_competition(&units,&replays[0]["competitionInputs"],&o).unwrap();
        let mut changed=original.clone();
        changed["policyStatus"]=json!("applied");
        assert_eq!(same_local_competition(original,&changed),Some(true));
        changed["localConfirmationSupport"][0][0]=json!(!original["localConfirmationSupport"][0][0].as_bool().unwrap());
        assert_eq!(same_local_competition(original,&changed),Some(false));
        changed.as_object_mut().unwrap().remove("localConfirmationSupport");
        assert_eq!(same_local_competition(original,&changed),None);
        let mut without_trace=out.clone();
        without_trace.as_object_mut().unwrap().remove("decisionTrace");
        assert!(common_sample(&units,&without_trace,&o,true,|_,_|None).is_some());
        without_trace["competitionInputs"]=json!([]);
        assert!(common_sample(&units,&without_trace,&o,true,|_,_|None).is_none());

        // End-to-end diagnostic fixture: native recognition, frozen
        // confirmation, existing observation/contribution verification,
        // three disjoint cohorts, calibration and held-out ranking.
        // Repeated synthetic orders exercise plumbing, not independent
        // production accuracy or a minimum sample approval rule.
        let mut frozen=plain;
        frozen["recognitionContext"]=json!({"catalogRevision":1});
        let pattern=frozen["documentStructure"]["pattern"].clone();
        let mut catalog=state.clone();catalog["revision"]=json!(1);
        let entry=|day:u32|{
            let start=format!("2026-01-{day:02}T00:00:00Z");
            let end=format!("2026-01-{day:02}T00:01:00Z");
            json!({"analysisAt":start,"frozenState":catalog,
                "sourceOrder":{"id":format!("fixture-{day}"),"confirmedAt":end,
                    "learningActive":true,"recognitionAuditEvents":[],
                    "confirmationSnapshot":{"raw":raw,"at":end,"recipients":frozen["recipients"],
                        "recognitionBaseline":{"schemaVersion":1,"auditEventIds":[],"initialAnalysis":frozen}}}})
        };
        let orders=std::iter::once(1).chain(10..=20).map(entry).collect::<Vec<_>>();
        let request=json!({"pattern":pattern,"task":"recipient_ownership","sourceKind":"address",
            "calibrationFrom":"2026-01-10T00:00:00Z",
            "validationFrom":"2026-01-20T00:00:00Z",
            "evaluationAsOf":"2026-01-30T00:00:00Z","orders":orders});
        let report=super::super::execute("fit_common_probability_profile",request.clone()).unwrap();
        assert_eq!(report["trainingOrders"],1);
        assert_eq!(report["calibrationOrders"],10);
        assert_eq!(report["validationOrders"],1);
        assert!(!report["proposal"].is_null());
        assert!(report["holdout"]["unchangedProxy"]["paired"].as_u64().is_some_and(|n|n>0));
        let held=&report["holdout"]["unchangedProxy"];
        assert_eq!(held["pairedCombinedSuccessful"],held["paired"]);
        assert!(held["pairedCombinedConfirmedAgreement"].is_number());
        assert_eq!(held["probabilityMetricScope"],"fixed_baseline_competition_counterfactual");
        assert_eq!(held["combinedDecisionSamples"],held["combinedApplication"]["selectedLocalPolicyApplied"]);
        // The existing verified recognition/confirmation fixture provides
        // a nonempty initial type selection, still below the minimum.
        // No new order copies or synthetic truth are needed.
        let initial=json!({"pattern":pattern,"task":"type","initialReview":true,
            "orders":[entry(1)]});
        let review=fit_native(&initial,|_,_|panic!("one selected order cannot fill three cohorts")).unwrap();
        assert_eq!(review["initialReview"]["preLedgerSelectedOrders"],1);
        assert_eq!(review["initialReview"]["ready"],false);
        assert_eq!(review["ledgerCoverage"]["status"],"not_read");
        assert!(review["ledgerCoverage"]["verifiedContextOrders"].is_null());
        assert!(review["feature"].is_null());
        // Both real context selections consume the same verified order.
        let mut shared=prepare_initial_fit_review(&initial).unwrap();
        assert_eq!(shared.common.orders.len(),1);
        let plain=select_orders(&mut shared.common,&initial,false,true).unwrap();
        assert_eq!(plain.orders.len(),1);
        let input=|order:&PreparedOrder<'_>|order.protected_observations.iter()
            .map(|p|{
                let old=PROTECTION_FIELDS.into_iter().map(|key|(key,&p.fact[key])).collect::<BTreeMap<_,_>>();
                let mut encoded=Vec::new();
                write_protection_input(&mut encoded,p).unwrap();
                assert_eq!(encoded,serde_json::to_vec(&(old,&p.exact)).unwrap());
                serde_json::from_slice::<Value>(&encoded).unwrap()
            }).collect::<Vec<_>>();
        assert!(plain.orders[0].protected_observations.iter().all(|p|matches!(&p.fact,Cow::Borrowed(_))));
        assert!(plain.orders[0].protected_observations.iter().any(|p|p.fact["task"]=="recipient_ownership"));
        let (plain_labels,plain_input,plain_client,plain_exclusions)=(plain.orders[0].labels.clone(),
            input(&plain.orders[0]),plain.orders[0].client.clone(),plain.exclusion_reasons.clone());
        drop(plain);
        let other=json!({"task":"type","clientId":"not-the-verified-client"});
        let scoped=select_orders(&mut shared.common,&other,false,true).unwrap();
        assert!(scoped.orders.is_empty());
        assert_eq!(scoped.exclusion_reasons.get("client_context_unverified"),Some(&1));
        drop(scoped);
        let owned=select_orders(&mut shared.common,&initial,true,true).unwrap();
        assert_eq!(owned.orders[0].labels,plain_labels);
        assert_eq!(input(&owned.orders[0]),plain_input);
        assert!(owned.orders[0].protected_observations.iter().all(|p|matches!(&p.fact,Cow::Owned(_))));
        assert_eq!(owned.orders[0].client,plain_client);
        drop(owned);
        assert!(shared.common.orders[0].compared.is_null());
        let mut shared=prepare_initial_fit_review(&initial).unwrap();
        let single=prepare_orders_for(&initial,&initial,true,Some(&shared.as_of),true).unwrap();
        assert_eq!(single.orders[0].labels,plain_labels);
        assert_eq!(input(&single.orders[0]),plain_input);
        let manual=prepare_orders_for(&initial,&initial,true,Some(&shared.as_of),false).unwrap();
        assert!(manual.orders[0].protected_observations.is_empty());
        assert_eq!(single.exclusion_reasons,plain_exclusions);
        let shared_result=fit_native_review(&initial,Some(&mut shared),&initial,true,|_,_|panic!("insufficient"),|_,_,_|panic!("insufficient")).unwrap();
        assert_eq!(shared_result["initialReview"]["preLedgerSelectedOrders"],1);
        let single_result=fit_native_review(&initial,None,&initial,true,|_,_|panic!("insufficient"),|_,_,_|panic!("insufficient")).unwrap();
        assert_eq!(single_result["initialReview"]["preLedgerSelectedOrders"],1);
        // Reuse the existing relationship fixture and its other verified
        // facts to exercise the protection comparison in the same replay.
        // This is not an automatic type fit or an authorization test.
        let prepared=prepare_orders_for(&request,&request,true,None,true).unwrap();
        let ctx=prepared.ctx.as_ref().unwrap();
        let calibration=prepared.orders.iter().find(|o|o.part==Cohort::Calibration).unwrap();
        let validation=prepared.orders.iter().find(|o|o.part==Cohort::Validation).unwrap();
        let calibrated=probability_order(calibration,ctx,None,None,true,false,None);
        assert!(!calibrated.samples.is_empty());
        assert_eq!(calibrated.decisions[2].iter().map(|d|d.fallback+d.correct+d.failed).sum::<usize>(),0);
        let no_fit=probability_order(validation,ctx,None,None,false,false,None);
        assert!(no_fit.samples.is_empty());
        assert_eq!(no_fit.decisions[2][0].fallback,no_fit.eligible[0]);
        assert_eq!(no_fit.decisions[2][0].application_wire()["localCompetitionComparison"]["notCompared"],no_fit.eligible[0]);
        assert_eq!(no_fit.decisions[2][0].local_unknown,0);
        assert_eq!(no_fit.decisions[2][0].replay_same,0);
        let zero=ProbabilityFit{base:(1.0,0.0),learning:(1.0,0.0),weak:0.0,blend:0.0,type_scopes:None};
        let zero_spec=BlendSpec{pattern:prepared.pattern,task:ctx.task,kind:ctx.kind,counts:&support,fit:&zero};
        let zero_result=probability_order(validation,ctx,Some(zero_spec),None,false,false,None);
        assert!(!zero_result.samples.is_empty());
        assert_eq!(zero_result.decisions[2][0].fallback,zero_result.eligible[0]);
        assert_eq!(zero_result.decisions[2][0].zero_weight,zero_result.eligible[0]);
        assert_eq!(zero_result.decisions[2][0].local_unknown,0);
        let positive_spec=BlendSpec{fit:&force_trial,..zero_spec};
        // Same-case transitions use the already produced decisions. This
        // existing relationship fixture exercises the arithmetic only;
        // it does not authorize a type model or production approval.
        let mut requested=[Decisions::default();3];
        let positive_result=probability_order(validation,ctx,Some(positive_spec),None,false,false,Some(&mut requested));
        let protected=validation.protected_observations.iter().filter(|p|
            observations::replay_resolution(&units,&replays[0],&p.fact)==Some(true)).collect::<Vec<_>>();
        assert!(!protected.is_empty());
        assert_eq!(positive_result.protected_baseline_correct,protected.len());
        assert_eq!(positive_result.protected_regressions,protected.iter().filter(|p|
            observations::replay_resolution(&units,&replays[1],&p.fact)!=Some(true)||
            p.exact.as_ref().is_some_and(|expected|
                observations::protected_business_value(&units,&replays[0]["recipients"],&p.fact).as_ref()==Some(expected)&&
                observations::protected_business_value(&units,&replays[1]["recipients"],&p.fact).as_ref()!=Some(expected))).count());
        assert_eq!(no_fit.protected_baseline_correct,0);
        assert_eq!(zero_result.protected_baseline_correct,0);
        for label in 0..2{
            let base=positive_result.decisions[0][label];
            let candidate=positive_result.decisions[2][label];
            assert_eq!(base.correct+candidate.baseline_incorrect_to_correct,
                candidate.correct+candidate.baseline_correct_to_incorrect);
        }
        assert!(requested.iter().all(|d|d.correct+d.wrong+d.unresolved+d.failed==0));
        assert!(!positive_result.samples.is_empty());
        assert_eq!(positive_result.decisions[2][0].fallback,0);
        let d=positive_result.decisions[2][0];
        assert_eq!(d.local_match+d.local_different+d.local_unknown+d.failed,positive_result.eligible[0]);
        assert_eq!(d.replay_same+d.replay_changed+d.replay_baseline_failed+d.failed,positive_result.eligible[0]);
        // An independently run trial with unchanged target, but no local
        // support, is not baseline reuse and is not whole-engine evidence.
        let no_support=Supports::new();
        let no_support_spec=BlendSpec{counts:&no_support,..positive_spec};
        let unchanged=probability_order(validation,ctx,Some(no_support_spec),None,false,false,None);
        assert_eq!(unchanged.decisions[2][0].correct,unchanged.decisions[0][0].correct);
        assert_eq!(unchanged.decisions[2][0].fallback,0);
        assert_eq!(unchanged.decisions[2][0].applied,0);
        assert_eq!(unchanged.decisions[2][0].replay_same,unchanged.eligible[0]);
        let native=fit_native(&request,|orders,key|{
            // Only training orders reach the trusted ledger reader.
            assert_eq!(orders.len(),1);
            assert_eq!(orders[0]["id"],"fixture-1");
            assert_eq!(key["task"],"recipient_ownership");
            Ok(BTreeMap::new()) // pending/stale/missing sealed contribution
        }).unwrap();
        assert_eq!(native["ledgerCoverage"]["excludedUnverifiedOrEmptyContext"],1);
        assert_eq!(native["probability"]["trainingOrders"],0);
        assert!(native["probability"]["proposal"].is_null());
        let without_fit=&native["probability"]["holdout"]["unchangedProxy"];
        assert!(without_fit["allDecisions"]["feature"]["total"].as_u64().is_some_and(|n|n>0));
        assert_eq!(without_fit["allDecisions"]["combined"]["baselineFallback"],
            without_fit["allDecisions"]["baseline"]["total"]);
        assert_eq!(without_fit["combinedDecisionSamples"],0);
        assert_eq!(without_fit["combinedApplication"]["noFittedPolicy"],without_fit["eligible"]);
        assert_eq!(without_fit["combinedApplication"]["localCompetitionComparison"]["notCompared"],without_fit["eligible"]);
        assert_eq!(without_fit["combinedApplication"]["localCompetitionComparison"]["unverified"],0);
        // Positive native reader handoff: reuse the existing verified
        // fixture contribution, never the holdout order's contribution.
        let positive=fit_native(&request,|orders,key|{
            assert_eq!(orders.len(),1);
            let report=learning_context::summarize_confirmation(orders[0])?;
            let row=report["fieldContextStatistics"].as_array().unwrap().iter().find(|row|
                row["key"].as_str().and_then(|s|serde_json::from_str::<Value>(s).ok()).as_ref()==Some(key))
                .ok_or("fixture contribution missing")?;
            Ok(BTreeMap::from([(orders[0]["id"].as_str().unwrap().to_owned(),row["counts"].clone())]))
        }).unwrap();
        assert_eq!(positive["ledgerCoverage"]["verifiedContextOrders"],1);
        assert_eq!(positive["probability"]["trainingOrders"],1);
        assert!(!positive["probability"]["proposal"].is_null());
        assert!(positive["probability"].get("approvalReview").is_none());
        let both=fit_both(&request).unwrap();
        let paired=&both["probability"]["holdout"]["unchangedProxy"];
        assert!(paired["paired"].as_u64().is_some_and(|n|n>0));
        assert_eq!(paired["pairedCombinedSuccessful"],paired["paired"]);
        assert_eq!(paired["pairedFeatureSuccessful"],paired["paired"]);
        assert_eq!(paired["combinedDecisionSamples"],paired["combinedApplication"]["selectedLocalPolicyApplied"]);
        assert!(paired["pairedFeatureConfirmedAgreement"].is_number());
        for mode in ["baseline","feature","combined"]{
            let summary=&paired["allDecisions"][mode];
            let total=summary["total"].as_u64().unwrap();
            assert_eq!(total,paired["eligible"].as_u64().unwrap());
            assert_eq!(total,["correct","incorrect","unconfirmed","analysisFailed"].iter()
                .map(|k|summary[*k].as_u64().unwrap()).sum::<u64>());
        }
        assert_eq!(both["feature"]["validationSharedWithProbability"],true);

        // Reuse this native discovery/confirmation/cohort fixture for
        // structural learning. This document has verified ledger
        // facts; the fixture requires no eligible structural sample.
        // This checks
        // the full no-fit route, NOT positive calibration/application.
        let mut structural_request=request.clone();
        structural_request["task"]=json!("partial_order");
        structural_request.as_object_mut().unwrap().remove("sourceKind");
        let structural=fit_native(&structural_request,|orders,key|{
            assert_eq!(orders.len(),1);
            assert_eq!(orders[0]["id"],"fixture-1");
            assert_eq!(key["task"],"partial_order");
            let report=learning_context::summarize_confirmation(orders[0])?;
            let row=report["fieldContextStatistics"].as_array().unwrap().iter().find(|row|
                row["key"].as_str().and_then(|s|serde_json::from_str::<Value>(s).ok()).as_ref()==Some(key))
                .ok_or("verified structural contribution missing")?;
            assert!(row["counts"]["weakCandidateOrders"].as_object().is_some_and(|m|!m.is_empty()));
            Ok(BTreeMap::from([(orders[0]["id"].as_str().unwrap().to_owned(),row["counts"].clone())]))
        }).unwrap();
        assert_eq!(structural["ledgerCoverage"]["verifiedContextOrders"],1);
        let p=&structural["probability"];
        assert_eq!(p["trainingOrders"],1);
        assert_eq!(p["calibrationSelectedOrders"],10);
        assert_eq!(p["calibrationAttemptedOrders"],10);
        assert_eq!(p["calibrationAnalysisFailedOrders"],0);
        assert_eq!(p["calibrationSamples"],0);
        assert_eq!(p["validationOrders"],1);
        assert!(p["proposal"].is_null());
        assert_eq!(p["probabilityEvaluationStatus"],"no_fit");
        assert_eq!(p["activeBlendWeight"],0.0);
        assert_eq!(p["approved"],false);
        let held=&p["holdout"]["unchangedProxy"];
        assert!(held["eligible"].as_u64().is_some_and(|n|n>0));
        assert_eq!(held["paired"],0);
        for mode in ["baseline","feature","combined"]{
            assert_eq!(held["allDecisions"][mode]["total"],held["eligible"]);
        }
        assert_eq!(held["allDecisions"]["combined"]["baselineFallback"],held["eligible"]);
        assert_eq!(held["combinedDecisionSamples"],0);
        assert_eq!(held["combinedApplication"]["noFittedPolicy"],held["eligible"]);
        assert_eq!(report["activeBlendWeight"],0.0);
        assert_eq!(report["approved"],false);
    }
    // This is a bounded synthetic source-discovery diagnostic, not a
    // new eligibility rule or a positive-fit assertion. It runs in the
    // existing native and egui pattern-learning regression suites.
    #[test]
    fn pattern_learning_structural_source_probe_preserves_common_decisions(){
        let empty=json!({"revision":1,"products":[],"aliases":[],"clients":[]});
        let catalog=json!({"revision":1,"products":[
            {"id":"p709","code":"709","name":"709 / 타공 상판","category":"보면대",
             "origin":"FACTORY","active":true,"variants":[{"id":"v709","color":"Black"}]},
            {"id":"p709-1","code":"709-1","name":"709-1 / 비타공 상판","category":"보면대",
             "origin":"FACTORY","active":true,"variants":[{"id":"v709-1","color":"Black"}]}
        ],"aliases":[],"clients":[]});
        let mut repeated_catalog=catalog.clone();
        repeated_catalog["products"].as_array_mut().unwrap().push(json!({
            "id":"pgt","code":"GT-1","name":"GT-1","category":"기타","origin":"FACTORY",
            "active":true,"variants":[{"id":"vgt","color":"Black"}]}));
        let cases=[
            ("010-1234-5678\n\n보면대",&empty),
            ("010-1234-5678\n\n보면대",&catalog),
            ("보면대\n010-1234-5678",&catalog),
            // Real source roles with two product/quantity groups and
            // explicit name boundaries. The repeat probe must disclose
            // any real eligibility failure, not fabricate a fit.
            ("수취인: 김가상\nGT-1 2개\n수취인: 박가상\n보면대\nGT-1 3개\n수취인: 이가상",&repeated_catalog),
            // Check a real explicit boundary with lexical rivals, multiple
            // fixed relative endpoints, and repeated competing spans.
            ("수취인: 보면대\n010-1234-5678\n보면대",&catalog),
            ("수취인: 김가상\n010-1234-5678\n보면대\n주소: 서울시 마포구",&catalog),
            ("수취인: 김가상\nGT-1 2개\n수취인: 박가상\n보면대\nGT-1 3개\n수취인: 이가상\n\n수취인: 최가상\nGT-1 2개\n수취인: 정가상\n보면대\nGT-1 3개\n수취인: 한가상",&repeated_catalog),
        ];
        let tasks=["whole_order","partial_order","line_distance","character_distance","paragraph_distance","repeat"];
        for (case,(raw,state)) in cases.into_iter().enumerate(){
            let mut frozen=super::super::analyze(raw,state,None).unwrap();
            frozen["recognitionContext"]=json!({"catalogRevision":1});
            let pattern=frozen["documentStructure"]["pattern"].clone();
            let at=raw.find("보면대").unwrap();
            let start=raw[..at].encode_utf16().count();
            let end=start+"보면대".encode_utf16().count();
            if case<4{
                assert!(frozen["documentStructure"]["learningSourceEvidence"]["occurrences"].as_array().unwrap().iter()
                    .any(|o|o["start"]==start&&o["end"]==end&&o["kind"]=="product_type"));
            }
            if case<3{
                assert_eq!(pattern,json!({"version":3,"roles":if case==2{vec![1,2]}else{vec![2,1]}}));
            }
            let units=raw.encode_utf16().collect::<Vec<_>>();
            let source=json!({"id":"structure-probe","learningActive":true,"confirmedAt":"2026-01-10T00:01:00Z",
                "recognitionAuditEvents":[],"confirmationSnapshot":{"raw":raw,"at":"2026-01-10T00:01:00Z",
                    "recipients":frozen["recipients"],"recognitionBaseline":{"schemaVersion":1,
                    "auditEventIds":[],"initialAnalysis":frozen}}});
            let compared=verified_comparison(&source).unwrap_or_else(|reason|
                panic!("structural-source-probe case={} comparison failed: {}",case+1,reason));
            let all=compared["observations"].as_array().expect("verified observation array").as_slice();
            println!("structural-source-truth case={} observations={}",case+1,json!(all.iter()
                .filter(|o|o["task"]=="type"&&(case>=4||
                    (o["source"]["start"]==start&&o["source"]["end"]==end)))
                .collect::<Vec<_>>()));
            let truth=all.iter().filter(|o|o["task"]=="type"&&o["sourceOnly"]!=true&&
                o["eligibleForCandidateLearning"]==true&&matches!(o["outcome"].as_str(),
                    Some("unchanged_observed"|"explicit_correction_observed"))).collect::<Vec<_>>();
            let verified=learning_context::summarize_confirmation(&source).unwrap_or_else(|reason|
                panic!("structural-source-probe case={} ledger failed: {}",case+1,reason));
            // Synthetic-only: inspect existing projection and type capture.
            println!("structural-source-probe case={} slots={} occurrences={} boundaries={}",case+1,
                frozen["documentStructure"]["slots"],frozen["documentStructure"]["learningSourceEvidence"]["occurrences"],
                frozen["documentStructure"]["learningSourceEvidence"]["boundaries"]);
            for task in std::iter::once("type").chain(tasks){
                let mut attempts=0;let mut captures=0;let mut samples=0;
                super::super::replay_common_profiles_inner(raw,state,None,&[weights::BASELINE],false,
                    Some((task,"")),None,|_,trial|{
                    let out=trial.unwrap_or_else(|reason|
                        panic!("structural-source-probe case={} task={} replay failed: {}",case+1,task,reason));
                    attempts+=1;
                    assert_eq!(out["recipients"],frozen["recipients"]);
                    assert_eq!(out["documentStructure"]["pattern"],pattern);
                    captures+=out["competitionInputs"].as_array().map_or(0,Vec::len);
                    if case>=3&&task=="repeat"{
                        println!("structural-source-repeat-inputs {}",out["competitionInputs"]);
                    }
                    if case>=4{
                        println!("structural-source-participants case={} task={} inputs={}",case+1,task,out["competitionInputs"]);
                    }
                    for o in &truth{
                        if common_sample(&units,out,o,false,|kind,target|learning_context::structural_truth(
                            &frozen["documentStructure"],all.iter(),None,kind,target)).is_some(){samples+=1;}
                    }
                }).unwrap_or_else(|reason|
                    panic!("structural-source-probe case={} task={} discovery failed: {}",case+1,task,reason));
                assert_eq!(attempts,1);
                if case<3{
                    if task!="repeat"{assert_eq!(captures,1,"case={} task={}",case+1,task);}
                    else{assert_eq!(captures,0);}
                }
                let ledger_keys=verified["fieldContextStatistics"].as_array()
                    .map_or(0,|rows|rows.iter().filter(|row|
                        row["key"].as_str().and_then(|s|serde_json::from_str::<Value>(s).ok())
                            .is_some_and(|key|key["task"]==task)).count());
                println!("structural-source-probe case={} task={} replay={} competitions={} verifiedSamples={} ledgerContexts={} eligibleTypes={}",
                    case+1,task,attempts,captures,samples,ledger_keys,truth.len());
            }
        }
    }
    #[test]
    fn insufficient_data_does_not_authorize_profile(){
        let r=fit(&json!({"pattern":{"version":2,"roles":[1]},
            "validationFrom":"2026-01-02T00:00:00Z","evaluationAsOf":"2026-01-03T00:00:00Z","orders":[]})).unwrap();
        assert_eq!(r["chosenParameters"],r["baselineParameters"]);
        assert_eq!(r["approved"],false);
        assert_eq!(r["decisionChanged"],false);
        // Initial policy enters the existing native diagnostic, never
        // evaluates a candidate on an insufficient cohort.
        let request=json!({"pattern":{"version":2,"roles":[1]},"task":"type","initialReview":true,"orders":[]});
        let reviewed=fit_native(&request,|_,_|panic!("insufficient orders must not read the ledger")).unwrap();
        assert_eq!(reviewed["initialReview"]["ready"],false);
        assert_eq!(reviewed["initialReview"]["preLedgerSelectedOrders"],0);
        assert!(reviewed["initialReview"]["eligibleOrders"].is_null());
        assert_eq!(reviewed["ledgerCoverage"]["status"],"not_read");
        assert_eq!(reviewed["ledgerCoverage"]["requestedOrders"],0);
        assert!(reviewed["ledgerCoverage"]["verifiedContextOrders"].is_null());
        assert!(reviewed["feature"].is_null());
        assert_eq!(reviewed["probability"]["approved"],false);
        assert_eq!(reviewed["probability"]["activeBlendWeight"],0.0);
        assert!(reviewed["probability"].get("approvalReview").is_none());
        let mut manual=request;
        manual["validationFrom"]=json!("2026-01-02T00:00:00Z");
        assert!(fit_native(&manual,|_,_|panic!("manual boundaries must not enter initial review")).is_err());
        let early=initial_source_upper_bound(3*INITIAL_MIN_ORDERS-1).unwrap().unwrap();
        assert_eq!(early["initialReview"]["reason"],"insufficient_source_order_upper_bound");
        assert!(early["initialReview"]["eligibleOrders"].is_null());
        assert!(early["ledgerCoverage"]["preLedgerSelectedOrders"].is_null());
        assert_eq!(early["ledgerCoverage"]["status"],"not_read");
        assert_eq!(early["probability"]["approved"],false);
        assert!(initial_source_upper_bound(3*INITIAL_MIN_ORDERS).unwrap().is_none());
        // Only exercise cohort arithmetic on already-selected synthetic
        // records here. These labels are not source-validation or fit evidence.
        let base=date(&json!("2026-01-01T00:00:00Z")).unwrap();
        let as_of=base.clone()+chrono::Duration::days(1);
        let entries=(0..48).map(|i|{
            let start=base.clone()+chrono::Duration::minutes(i*2);
            let end=start.clone()+chrono::Duration::minutes(if i==27{3}else{1});
            json!({"analysisAt":start.to_rfc3339(),"sourceOrder":{"confirmedAt":end.to_rfc3339()}})
        }).collect::<Vec<_>>();
        let pattern=json!({"version":2,"roles":[1]});
        let state=json!({});
        let mut prepared=PreparedOrders{pattern:&pattern,ctx:None,excluded:0,
            exclusion_reasons:BTreeMap::new(),orders:entries.iter().enumerate().map(|(i,entry)|
                PreparedOrder{entry,raw:"",state:&state,client:None,part:Cohort::Training,
                    labels:if i<11{
                        let mut label=json!({"task":"type","eligibleForCandidateLearning":true,
                            "reason":"verified_requested_type","outcome":"explicit_correction_observed",
                            "sourceEvidenceStatus":"user_confirmed","auditEvidenceStatus":"verified_transition",
                            "initialFactVerified":false,"finalFactVerified":true,
                            "positiveCandidates":["name"],"finalCandidates":["name"]});
                        // The old partial predicate incorrectly counted this label.
                        if i==10{label["finalFactVerified"]=json!(false);}
                        if i==0{vec![label.clone(),label]}else{vec![label]}
                    }else{Vec::new()},other_types:Vec::new(),protected_observations:Vec::new()}).collect()};
        // Reuse the selected-order arithmetic fixture. The production
        // pre-ledger check must reject nine strong orders even with
        // duplicate observations and the invalid tenth-looking label.
        let removed=std::mem::take(&mut prepared.orders[9].labels);
        let before=initial_review_before_ledger(&prepared,&as_of).unwrap();
        assert_eq!(before["initialReview"]["reason"],"insufficient_requested_type_orders_before_ledger");
        assert_eq!(before["initialReview"]["preLedgerSelectedOrders"],48);
        assert!(before["initialReview"]["eligibleOrders"].is_null());
        assert!(before["initialReview"]["requestedTrainingOrders"].is_null());
        assert_eq!(before["ledgerCoverage"]["status"],"not_read");
        assert_eq!(before["ledgerCoverage"]["requestedOrders"],0);
        assert!(before["ledgerCoverage"]["verifiedContextOrders"].is_null());
        assert!(before["feature"].is_null());
        assert_eq!(before["probability"]["approved"],false);
        assert_eq!(before["probability"]["activeBlendWeight"],0.0);
        prepared.orders[9].labels=removed;
        // Ten strong orders must pass this necessary condition, not
        // become an approved fit before ledger and final cohort checks.
        assert!(initial_review_before_ledger(&prepared,&as_of).is_none());
        let review=initial_cohorts(&mut prepared,&as_of).unwrap();
        assert_eq!(review["trainingOrders"],27);
        assert_eq!(review["calibrationOrders"],10);
        assert_eq!(review["validationOrders"],10);
        assert_eq!(review["requestedTrainingOrders"],10);
        assert_eq!(review["excludedCrossingOrders"],1);
        assert_eq!(review["ready"],true);
        assert_eq!(review["adoptionAuthorized"],false);
        // The identity helper consumes the selected cohort, labels and
        // verified frozen catalog digest, not wall clock or row ordering.
        // Use the existing arithmetic fixture only; no independent
        // production labels or automatic approval are inferred.
        let ctx=RelationContext{pattern:&pattern,task:"type",kind:"",client:None};
        prepared.ctx=Some(ctx);
        let catalog_digest=catalog_input_digest(&json!({"products":[],"aliases":[],"clients":[]})).unwrap();
        let identity_entries=prepared.orders.iter().enumerate().map(|(i,o)|{
            let mut entry=o.entry.clone();
            entry["sourceOrder"]["id"]=json!(format!("fixture-{i}"));
            entry["sourceOrder"]["confirmationSnapshot"]["recognitionBaseline"]["initialAnalysis"]
                ["recognitionContext"]["catalogInputDigest"]=json!(catalog_digest);
            entry
        }).collect::<Vec<_>>();
        for (order,entry) in prepared.orders.iter_mut().zip(&identity_entries){order.entry=entry;}
        let ledger=BTreeMap::new();
        let (first,holdout)=automatic_review_identity(&prepared,&ledger,&[]).unwrap();
        assert_eq!(holdout.len(),10);
        let cohorts=candidate_cohort_hashes(&prepared,holdout.clone()).unwrap();
        let hashes=|part:&str|cohorts[part].as_array().unwrap().iter().map(|v|v.as_str().unwrap()).collect::<BTreeSet<_>>();
        let training=hashes("training");let calibration=hashes("calibration");let validation=hashes("validation");
        assert_eq!([training.len(),calibration.len(),validation.len()],[27,10,10]);
        assert!(training.is_disjoint(&calibration)&&training.is_disjoint(&validation)&&calibration.is_disjoint(&validation));
        prepared.orders.reverse();
        assert_eq!(automatic_review_identity(&prepared,&ledger,&[]).unwrap(),(first.clone(),holdout.clone()));
        let changed=prepared.orders.iter_mut().find(|o|o.part==Cohort::Training&&!o.labels.is_empty()).unwrap();
        changed.labels[0]["finalCandidates"]=json!(["address"]);
        let (next,same_holdout)=automatic_review_identity(&prepared,&ledger,&[]).unwrap();
        assert_ne!(next,first);
        assert_eq!(same_holdout,holdout);
        assert_eq!(candidate_cohort_hashes(&prepared,same_holdout).unwrap(),cohorts);
        // Frozen support is the exact input to the verified blend, not a
        // reference to the mutable ledger. This is a wire-format check,
        // not an approval or a positive fit on the arithmetic fixture.
        let ctx=prepared.ctx.as_ref().unwrap();
        let mut support=Supports::from([("name".into(),Support{weak:2,positive:10,negative:1})]);
        let frozen=freeze_type_support(ctx,&support);
        support.get_mut("name").unwrap().positive=11;
        assert_eq!(frozen["support"]["name"],json!({"weak":2,"positive":10,"negative":1}));
        assert_eq!(frozen["context"],ctx.key());
        assert_eq!(frozen["configuration"],"baseline_type_probability_blend_v1");
        // Reuse the existing arithmetic cohorts to exercise the actual
        // no-candidate return boundary, not a positive automatic fit.
        prepared.orders.retain(|o|o.part!=Cohort::Training);
        assert!(prepared.orders.iter().any(|o|o.part==Cohort::Validation));
        let mut reserve=|_:&BTreeSet<String>|panic!("no candidate must not reserve independent orders");
        assert!(matches!(fit_probability_replay(&prepared,None,true,Some(&mut reserve)).unwrap(),
            FitReplay::Deferred("no_unambiguous_improvement_scope")));
    }
}
