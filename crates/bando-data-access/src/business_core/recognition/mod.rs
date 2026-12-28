//! Standalone recognition engine. Integration with Tauri and price/freight lives elsewhere.
//! All spans exposed to TypeScript use UTF-16 offsets, not Rust byte positions.
pub(crate) mod model;
#[path = "../rules/catalog_membership.rs"]
pub mod catalog_membership;
pub mod category_evidence;
pub mod product_text_evidence;
mod quantity;
mod corrections;
mod ts_semantics;
mod features;
mod weights;
mod observations;
mod learning_context;
mod learning_profile;
pub use learning_profile::{BoundFitReview,InitialFitReview,StoredTypePolicy,valid_used_order_evidence,verify_used_order_evidence,verify_used_order_evidence_many};
pub use learning_context::summarize_confirmation_with_comparison;
pub use observations::compare_for_approval as compare_approval_observations;
#[cfg(test)]
pub(crate) use learning_profile::{requested_observation_proof_for_test,approval_replay_counts_for_test};
mod sender_context;
mod recipient_projection;
mod learning_evaluation;
#[path = "../postcode.rs"]
pub(crate) mod postcode;
#[path = "../address_relation.rs"]
pub(crate) mod address_relation;
use address_relation::{extends as address_extends,address_number,address_format,address_info,detail_unit_text};
#[cfg(test)]
use address_relation::address_completeness;

use regex::Regex;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Evidence {
    kind: &'static str,
    value: String,
    start: usize,
    end: usize,
    line: usize,
    paragraph: usize,
    reason: &'static str,
    recipient: Option<usize>,
    item_id: Option<String>,
}

// Physical lines and logical record slices are distinct. The physical
// line index includes blank lines and never changes when a record splits.
#[derive(Clone, Debug)]
struct PhysicalLine<'a> {
    text: &'a str,
    start: usize,
    number: usize,
    paragraph: usize,
    terminator_end: usize,
}

#[derive(Clone, Debug)]
struct RecordSlice<'a> {
    text: &'a str,
    start: usize,
    number: usize,
    paragraph: usize,
}
impl<'a> PhysicalLine<'a>{
    fn record(&self)->RecordSlice<'a>{
        RecordSlice{text:self.text,start:self.start,number:self.number,paragraph:self.paragraph}
    }
}

// One coordinate index per order. Only Unicode scalar boundaries are
// valid source offsets; do not silently round an invalid byte offset.
struct SourceGeometry<'a>{
    raw:&'a str,
    lines:Vec<PhysicalLine<'a>>,
    utf16_boundaries:Vec<(usize,usize)>,
    blank_prefix:Vec<usize>,
    blank_runs:Vec<std::ops::Range<usize>>,
}
impl<'a> SourceGeometry<'a>{
    fn new(raw:&'a str)->Self{
        let mut utf16_boundaries=Vec::with_capacity(raw.len().min(4096));
        let mut units=0;
        for (offset,c) in raw.char_indices(){
            utf16_boundaries.push((offset,units));
            units+=c.len_utf16();
        }
        utf16_boundaries.push((raw.len(),units));
        let lines=physical_lines(raw);
        debug_assert_eq!(lines.last().map(|line|line.terminator_end),Some(raw.len()));
        // Immutable physical-line facts are shared by every partition.
        // Build once; never trim all intervening text per relation.
        let mut blank_prefix=Vec::with_capacity(lines.len()+1);
        let mut blank_runs=Vec::<std::ops::Range<usize>>::new();
        blank_prefix.push(0);
        for (i,line) in lines.iter().enumerate(){
            let blank=line.text.trim().is_empty();
            blank_prefix.push(blank_prefix[i]+usize::from(blank));
            if blank{
                if let Some(run)=blank_runs.last_mut().filter(|r|r.end==i){run.end=i+1;}
                else{blank_runs.push(i..i+1);}
            }
        }
        Self{raw,lines,utf16_boundaries,blank_prefix,blank_runs}
    }
    fn utf16(&self,offset:usize)->usize{
        let index=self.utf16_boundaries.binary_search_by_key(&offset,|&(byte,_)|byte)
            .expect("recognition source must be a Unicode scalar boundary");
        self.utf16_boundaries[index].1
    }
    fn content_lines(&self)->impl Iterator<Item=RecordSlice<'a>>+'_{
        self.lines.iter().filter(|line|!line.text.trim().is_empty()).map(PhysicalLine::record)
    }
    fn evidence_line(&self,e:&Evidence)->&'a str{
        let start=self.lines[e.line].start;
        // Memo evidence may extend across more than one physical line.
        let end_index=self.lines.partition_point(|line|line.start<=e.end).saturating_sub(1);
        let last=&self.lines[end_index.max(e.line)];
        &self.raw[start..last.start+last.text.len()]
    }
    fn gap(&self,earlier:usize,later:usize)->InterveningLines{
        let start=earlier.saturating_add(1).min(self.lines.len());
        let end=later.min(self.lines.len());
        if start>=end{return InterveningLines::default();}
        let blank_lines=self.blank_prefix[end]-self.blank_prefix[start];
        let max_consecutive_blank_lines=if blank_lines==0{0}else{
            let first=self.blank_runs.partition_point(|r|r.end<=start);
            let last=self.blank_runs.partition_point(|r|r.start<end);
            self.blank_runs[first..last].iter().map(|r|
                r.end.min(end)-r.start.max(start)).max().unwrap_or(0)
        };
        InterveningLines{content_lines:end-start-blank_lines,blank_lines,max_consecutive_blank_lines}
    }
}

// Scope is a source-role relationship, not a boolean fallback from
// a lexical match. A competing scope owns neither a private delivery
// nor every delivery until independent evidence resolves the role.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum ItemScope{Individual,Common,Competing}
impl ItemScope{
    fn is_common(self)->bool{self==Self::Common}
    fn is_individual(self)->bool{self==Self::Individual}
}
// The record and its already discovered name-boundary slice identify
// a source condition. This is provenance, not a selected catalog identity.
type SourceSliceCondition=(usize,Option<(usize,usize)>);
#[derive(Clone, Debug, PartialEq)]
struct ProductHit {
    source_condition:Option<SourceSliceCondition>,
    // A projected item references the immutable input owned by its
    // source slice. Business output/trace cannot replace its role facts.
    source_input:Option<Arc<SourceItemRelations>>,
    evidence: usize,
    source_start: usize,
    line: usize,
    raw: String,
    decision: Value,
    // The evidence node represents the written item role, not an SKU
    // winner. Keep the identity/configuration hypotheses independently.
    identity_candidates:Arc<[model::ProductRelationCandidate]>,
    quantity_roles:Vec<QuantityRoleAlternatives>,
    quantities: Vec<usize>,
    scope: ItemScope,
    each: bool,
}

#[derive(Clone,Debug,PartialEq,Eq,PartialOrd,Ord)]
struct QuantityRoleAlternatives{
    source:usize,
    order:Vec<usize>,
    configuration:Vec<usize>,
    declared_order:bool,
}
type QuantityRoleRef<'a>=(&'a [usize],&'a [usize],bool);
impl QuantityRoleAlternatives{
    fn role_ref(&self)->QuantityRoleRef<'_>{
        (&self.order,&self.configuration,self.declared_order)
    }
    fn competes(role:QuantityRoleRef<'_>)->bool{
        !role.0.is_empty()&&!role.1.is_empty()
    }
    fn competes_as_configuration(&self)->bool{
        Self::competes(self.role_ref())
    }
    fn configuration_only_for(order:&[usize],configuration:&[usize],indices:&[usize])->bool{
        !indices.is_empty()&&indices.iter().all(|i|configuration.contains(i)&&!order.contains(i))
    }
    fn dominates_roles(strong:QuantityRoleRef<'_>,weak:QuantityRoleRef<'_>)->bool{
        strong.2&&!Self::competes(strong)&&!weak.2&&Self::competes(weak)&&
            weak.0.iter().all(|id|strong.0.contains(id))
    }
}
impl ProductHit{
    fn count_role(&self,source:usize)->Option<&QuantityRoleAlternatives>{
        self.quantity_roles.iter().find(|r|r.source==source)
    }
    fn relation_role(&self,source:usize,events:&[Evidence])->Option<QuantityRoleRef<'_>>{
        if let Some(input)=&self.source_input{
            let q=&events[source];
            let span=(q.start.checked_sub(self.source_start)?,q.end.checked_sub(self.source_start)?);
            input.count_role(span)
        }else{self.count_role(source).map(QuantityRoleAlternatives::role_ref)}
    }
    fn relation_candidates(&self)->&[model::ProductRelationCandidate]{
        self.source_input.as_ref().map_or(self.identity_candidates.as_ref(),|input|input.candidates.as_ref())
    }
}
/// The only public entrypoint. Returns an error instead of guessing on malformed input.
pub fn execute(operation: &str, payload: Value) -> Result<Value, String> {
    if !payload.is_object() { return Err("payload must be a JSON object".into()); }
    #[cfg(test)]
    if operation=="analyze_order_weight_experiment"{
        let raw=required_string(&payload,"raw")?;
        let state=reception_state(required_state(&payload)?)?;
        let id=required_string(&payload,"profile")?;
        let profile=weights::EXPERIMENTS.iter().copied().find(|p|p.id==id)
            .ok_or("unknown experimental profile")?;
        return analyze_with_profile(raw,&state,payload.get("client"),false,profile,true);
    }
    #[cfg(test)]
    if operation=="analyze_sender_direction_trial"{
        let raw=required_string(&payload,"raw")?;
        let state=reception_state(required_state(&payload)?)?;
        let values=payload["points"].as_array().filter(|v|v.len()==3)
            .ok_or("three direction trial points required")?;
        let mut points=[0;3];
        for (i,v) in values.iter().enumerate(){
            points[i]=v.as_i64().filter(|p|(0..=4000).contains(p)).ok_or("invalid direction trial point")?;
        }
        let profile=weights::Profile{sender_direction_trial:Some(points),..weights::BASELINE};
        return analyze_with_profile(raw,&state,payload.get("client"),false,profile,false);
    }
    match operation {
        "analyze_order" => {
            let raw = required_string(&payload, "raw")?;
            let state = required_state(&payload)?;
            // Production reception never resolves a synthetic catalog or a
            // product containing synthetic variants. Do not rely on React
            // removing those candidates before crossing the native boundary.
            let reception=reception_state(state)?;
            let mut result=analyze_with_sender_review(raw,&reception,payload.get("client"),
                payload.get("includeDecisionTrace").and_then(Value::as_bool)==Some(true),
                weights::BASELINE,false,payload.get("senderReview"))?;
            if payload["includeCatalogInputDigest"]==true{
                result["catalogInputDigest"]=json!(learning_profile::catalog_input_digest(state)?);
            }
            attach_recommendation_text_evidence(&mut result,&reception,&payload);
            Ok(result)
        }
        "match_products" => {
            let state = required_state(&payload)?;
            let text = payload.get("text").or_else(|| payload.get("raw"))
                .and_then(Value::as_str).ok_or("match_products requires text or raw string")?;
            let client = client_id(payload.get("client"));
            let decision = model::decide(text, state, client);
            let mut result=model::decision_json(&decision);
            if let Some(span)=result.get_mut("evidence") {
                if let (Some(start),Some(end))=(span["start"].as_u64(),span["end"].as_u64()) {
                    let start=start as usize;
                    let end=end as usize;
                    if text.is_char_boundary(start) && text.is_char_boundary(end) {
                        *span=json!({"start":utf16(text,start),"end":utf16(text,end)});
                    }
                }
            }
            Ok(result)
        }
        "reanalyze_order" => reanalyze(&payload),
        "extract_correction_candidates" => corrections::extract(&payload),
        "compare_confirmation_observations" => observations::compare(&payload),
        "summarize_learning_confirmation" => learning_context::summarize_confirmation(&payload),
        "summarize_owner_statistics" => learning_context::statistics(&payload),
        "fit_common_weight_profile" => learning_profile::fit(&payload),
        "fit_common_probability_profile" => learning_profile::fit_probabilities(&payload),
        _ => Err(format!("unknown recognition operation: {operation}")),
    }
}

// Native database adapter shares the same digest and diagnostic engines.
pub fn catalog_input_digest(state:&Value)->Result<String,String>{
    learning_profile::catalog_input_digest(state)
}
pub fn initial_source_upper_bound(n:usize)->Result<Option<Value>,String>{
    learning_profile::initial_source_upper_bound(n)
}
#[cfg(test)]
pub(crate) fn fit_confirmed_profiles(payload:&Value,
    read_facts:impl FnOnce(&[&Value],&Value)->Result<BTreeMap<String,Value>,String>)->Result<Value,String>{
    learning_profile::fit_native(payload,read_facts)
}
pub fn prepare_initial_fit_review(payload:&Value)->Result<InitialFitReview<'_>,String>{
    learning_profile::prepare_initial_fit_review(payload)
}
pub fn fit_snapshot_client_id(order:&Value)->Option<&str>{
    learning_context::snapshot_client_id(order)
}
#[cfg(test)]
pub(crate) fn fit_confirmed_profiles_review<'src,'q>(payload:&'src Value,
    review:Option<&mut InitialFitReview<'src>>,query:&'q Value,consume:bool,
    read_facts:impl FnOnce(&[&Value],&Value)->Result<BTreeMap<String,Value>,String>,
    reserve:impl FnMut(&str,&std::collections::BTreeSet<String>,bool)->Result<bool,String>)->Result<Value,String> where 'src:'q{
    learning_profile::fit_native_review(payload,review,query,consume,read_facts,reserve)
}
pub fn fit_confirmed_profiles_bound<'src,'q>(payload:&'src Value,
    review:Option<&mut InitialFitReview<'src>>,query:&'q Value,consume:bool,
    consumed_holdouts:&std::collections::BTreeSet<String>,
    read_facts:impl FnOnce(&[&Value],&Value)->Result<BTreeMap<String,Value>,String>,
    reserve:impl FnMut(&str,&std::collections::BTreeSet<String>,bool)->Result<bool,String>,
    load_current:impl FnMut(&Value,Option<&str>)->Result<Vec<StoredTypePolicy>,String>)
    ->Result<BoundFitReview,String> where 'src:'q{
    learning_profile::fit_native_review_bound(payload,review,query,consume,consumed_holdouts,read_facts,reserve,load_current)
}
// Native-only stored profile loader. The public execute operation never
// reads a learned policy from its JSON request.
pub fn analyze_order_with_stored_profiles(payload:Value,
    load:impl FnOnce(&Value,Option<&str>)->Vec<StoredTypePolicy>)->Result<Value,String>{
    let raw=required_string(&payload,"raw")?;
    let state=required_state(&payload)?;
    let reception=reception_state(state)?;
    let mut result=analyze_with_sender_review_bound(raw,&reception,payload.get("client"),
        payload["includeDecisionTrace"]==true,weights::BASELINE,false,payload.get("senderReview"),
        payload.get("officialAddressEvidence"),payload["includeLocalAddressEnrichment"]==true,load)?;
    if payload["includeCatalogInputDigest"]==true{
        result["catalogInputDigest"]=json!(learning_profile::catalog_input_digest(state)?);
    }
    attach_recommendation_text_evidence(&mut result,&reception,&payload);
    Ok(result)
}

fn attach_recommendation_text_evidence(result:&mut Value,state:&Value,payload:&Value){
    if payload["includeRecommendationTextEvidence"]!=true||
        !(state["revision"].is_u64()||state["revision"].as_str().is_some_and(|s|!s.trim().is_empty())){return;}
    let category=category_evidence::CategoryEvidence::new(state);
    let mut prepared=serde_json::Map::new();
    for row in result["recipients"].as_array().into_iter().flatten(){
        for item in row["items"].as_array().into_iter().flatten(){
            if let Some(raw)=item["raw"].as_str().filter(|s|!s.trim().is_empty()){
                prepared.entry(raw.to_owned()).or_insert_with(||
                    product_text_evidence::ProductTextEvidence::new(raw,&category).wire(raw,&state["revision"]));
            }
        }
    }
    result["recommendationTextEvidence"]=Value::Object(prepared);
}

fn reception_state(state:&Value)->Result<std::borrow::Cow<'_,Value>,String>{
    let products=state["products"].as_array().ok_or("state products must be an array")?;
    // Borrow the original snapshot when membership requires no removal.
    if products.iter().all(catalog_membership::registered_product){
        return Ok(std::borrow::Cow::Borrowed(state));
    }
    let mut reception=state.clone();
    reception["products"].as_array_mut().ok_or("state products must be an array")?
        .retain(catalog_membership::registered_product);
    Ok(std::borrow::Cow::Owned(reception))
}
fn required_string<'a>(obj: &'a Value, key: &str) -> Result<&'a str, String> {
    obj.get(key).and_then(Value::as_str)
        .ok_or_else(|| format!("{key} must be a string"))
}
fn required_state(obj: &Value) -> Result<&Value, String> {
    let state = obj.get("state").ok_or("state is required")?;
    if !state.is_object() || !state.get("products").map_or(false, Value::is_array)
        || !state.get("aliases").map_or(false, Value::is_array) {
        return Err("state must contain products and aliases arrays".into());
    }
    Ok(state)
}
fn client_id(client: Option<&Value>) -> &str {
    client.and_then(|v| v.get("id")).and_then(Value::as_str).unwrap_or("")
}
fn utf16(raw: &str, byte_index: usize) -> usize {
    raw[..byte_index].encode_utf16().count()
}
/// Copy source order-evidence.ts reason contracts rather than exporting
/// internal Rust recognition diagnostics into the UI evidence list.
const MANUAL_DOCUMENT_REASON:&str="발주서 구성 근거 부족; 확인 필요; 수동 분류";
fn ts_evidence_reason(geometry:&SourceGeometry<'_>,e:&Evidence)->String {
    // Confirmation decisions must survive the legacy extraction-label
    // projection. In particular an unassigned product is not just a
    // recognized model: its unresolved relationship is review evidence.
    if e.reason==MANUAL_DOCUMENT_REASON||
        (e.recipient.is_none()&&e.reason.contains("확인 필요")){
        return e.reason.to_owned();
    }
    let line=geometry.evidence_line(e).trim();
    let base=match (e.kind,e.reason) {
        ("product",_)=>"상품 코드 / 별칭 / 옵션 인식 결과; 귀속은 별도 판정",
        ("quantity","상품 행에 명시된 수량") if
            regex::Regex::new(r"(?i)\b(?:BC[\s-]*105)\s+1\s*$")
                .expect("bare unitted BC-105 source")
                .is_match(line)
            =>"같은 상품 행 또는 독립 수량 구간",
        ("quantity","독립 수량 원문; 상품 연결은 별도 판정")
          |("quantity","상품 행에 명시된 수량")
            =>"원문 전체 수량 후보 독립 추출",
        ("address","배송주소 원문 구간")
            =>"해당 원문 행에서 독립 추출",
        ("name","주소 앞 괄호의 수취인")
            =>"배송주소 앞 괄호 안 수취인 이름",
        ("name","직함 앞 독립 수취인 이름")
            =>"수취 기관 또는 직함을 포함한 이름",
        ("name","상품 수량 뒤의 독립 수취인명")
            =>"상품 수량 뒤의 독립 수취인명",
        ("name","수취인 복수 표기 이름")=>"수취인 복수 표기 이름",
        ("name","수취 기관 또는 직함을 포함한 이름")
            =>"수취 기관 또는 직함을 포함한 이름",
        ("name","독립 수취인 또는 기관명") if
            regex::Regex::new(
                r"^[가-힣A-Za-z0-9 ()]{2,30}(?:학교|교회|성당|병원|학원|월드|목사)$"
            ).expect("institution").is_match(line)
            =>"수취 기관 또는 직함을 포함한 이름",
        ("name","수취인명과 부연 문구") if
            regex::Regex::new(r"^[가-힣]{2,5}\s+[가-힣]{2,5}님$")
                .expect("multiple recipient name").is_match(line)
            =>"수취인 복수 표기 이름",
        ("name","이름과 연락처가 같은 행") if
            regex::Regex::new(r"^[가-힣]{2,5}(?:님)?\s+0[\d\s().-]{3,}$")
                .expect("inline contact").is_match(line)
            =>"이름과 연락처 모양이 같은 행에 있음",
        ("name","명시적 수취인 이름") if
            regex::Regex::new(
                r"(?:수취인명|수령자)\s*[:：]?\s*[가-힣]{2,10}\s*(?:연락처|전화|휴대)"
            ).expect("explicit name").is_match(line)
            =>"명시적 수취인 이름",
        ("name","명시적 수취인 이름")=>"명시적 수취인 이름",
        ("name","수취인 여부 미확정; 확인 필요")=>e.reason,
        ("name","수취인 필드 경계에서 원문 전체 보존")=>"수취인 필드 경계에서 원문 전체 보존",
        ("name",_)=>"같은 행의 대안 후보 / 확인 필요",
        ("phone","연락처 원문 구간")
          |("mobile","연락처 원문 구간")=>{
            if line.starts_with("TEL") || line.starts_with("Tel") {
                "전화번호 구간 독립 추출"
            } else if regex::Regex::new(r"^[가-힣]{2,5}(?:님)?\s+0[\d\s().-]{3,}$")
                .expect("same line phone").is_match(line) {
                "같은 행의 연락처 원문 보존; 유효성은 별도 검증"
            } else if regex::Regex::new(
                r"(?i)^(?:(?:휴대폰|핸드폰|전화(?:번호)?|연락처|TEL)\s*[:：]?\s*)?\d[\d\s().-]*$"
            ).expect("standalone phone").is_match(line) {
                "연락처 모양의 원문 보존; 유효성은 별도 검증"
            } else {"전화번호 구간 독립 추출"}
        },
        _=>e.reason,
    };
    if e.recipient.is_some() && e.kind!="product" && e.kind!="quantity" {
        format!("{base} / 배송 건 원문 경계와 연결")
    } else {base.to_owned()}
}

fn e_json(geometry:&SourceGeometry<'_>,e:&Evidence)->Value {
    let raw=geometry.raw;
    let start=geometry.utf16(e.start);
    let end=geometry.utf16(e.end);
    let mut result = json!({
        "id": format!("{}:{}:{}", e.kind, start, end),
        "text": &raw[e.start..e.end],
        "start": start, "end": end,
        "line": e.line, "paragraph": e.paragraph,
        "kind": e.kind, "value": e.value, "reason": ts_evidence_reason(geometry,e),
    });
    if let Some(recipient) = e.recipient {
        result["recipientId"] = json!(format!("recognition:recipient:{recipient}"));
    }
    if let Some(id) = &e.item_id { result["itemId"] = json!(id); }
    result
}
fn add_evidence(events: &mut Vec<Evidence>, e: Evidence) -> usize {
    if let Some(pos) = events.iter().position(|p|
        p.kind == e.kind && p.start == e.start && p.end == e.end
    ) { return pos; }
    events.push(e);
    events.len() - 1
}
fn add_match(events: &mut Vec<Evidence>, line: &RecordSlice<'_>, start: usize,
    end: usize, kind: &'static str, value: String, reason: &'static str) -> usize {
    add_evidence(events, Evidence {
        kind, value, start: line.start + start, end: line.start + end,
        line: line.number, paragraph: line.paragraph, reason,
        recipient: None, item_id: None,
    })
}
fn physical_lines(raw:&str)->Vec<PhysicalLine<'_>>{
    let mut lines=Vec::new();
    let bytes=raw.as_bytes();
    let mut start=0;
    let mut paragraph=0;
    let mut blank_since_content=false;
    let mut prior_content=false;
    let mut leading_whitespace=false;
    loop{
        let end=start+bytes[start..].iter().position(|&b|b==b'\r'||b==b'\n')
            .unwrap_or(bytes.len()-start);
        let terminator_end=if end==bytes.len(){end}
            else if bytes[end]==b'\r'&&bytes.get(end+1)==Some(&b'\n'){end+2}
            else{end+1};
        let text=&raw[start..end];
        let number=lines.len();
        if text.trim().is_empty(){
            blank_since_content=true;
            if !prior_content&&!text.is_empty(){leading_whitespace=true;}
        }else{
            // Preserve the historical paragraph numbering for LF/CRLF,
            // including leading whitespace, while supporting bare CR.
            if (prior_content&&blank_since_content)
                ||(!prior_content&&(number>1||leading_whitespace)){paragraph+=1;}
            prior_content=true;
            blank_since_content=false;
        }
        lines.push(PhysicalLine{text,start,number,paragraph,terminator_end});
        if end==bytes.len(){break;}
        start=terminator_end;
    }
    lines
}

// Source geometry stays independent of source-value interpretation. Preserve
// source spans and distinguish textual distance from empty-line separators.
#[derive(Debug, Default, PartialEq, Eq)]
struct InterveningLines {
    content_lines: usize,
    blank_lines: usize,
    max_consecutive_blank_lines: usize,
}
#[cfg(test)]
fn intervening_lines(lines:&[PhysicalLine<'_>], earlier:usize, later:usize)->InterveningLines {
    let mut result = InterveningLines::default();
    if later <= earlier + 1 { return result; }
    let mut current_blank_run = 0usize;
    for line in lines.iter().skip(earlier+1).take(later-earlier-1) {
        if line.text.trim().is_empty() {
            result.blank_lines += 1;
            current_blank_run += 1;
            result.max_consecutive_blank_lines =
                result.max_consecutive_blank_lines.max(current_blank_run);
        } else {
            result.content_lines += 1;
            current_blank_run = 0;
        }
    }
    result
}
fn phone_regex() -> Regex {
    static RE:std::sync::OnceLock<Regex>=std::sync::OnceLock::new();
    RE.get_or_init(||Regex::new(r"(?i)(0(?:50\d|1[016789]|2|[3-6]\d|70|80))[\s().-]*(\d{3,4})[\s().-]*(\d{4})")
        .expect("phone")).clone()
}
fn address_begin(line: &str) -> Option<usize> {
    // A bare prefix is not enough: "배송지메모: 상호" is NOT an address.
    // Require a boundary (colon/space) after the complete address label.
    static PREFIX:std::sync::OnceLock<Regex>=std::sync::OnceLock::new();
    let prefix = PREFIX.get_or_init(||Regex::new(r"^\s*(?:주소|배송지(?:\s*주소)?|배송주소|받는곳|수취인\s*주소)(?:\s*[:：]\s*|\s+)")
        .expect("address prefix"));
    if let Some(m)=prefix.find(line) {
        // parseLegacy.ts detects the province after an optional five-digit
        // postal marker. An address label must not turn (11806) into the
        // beginning of the actual shipping address/source span.
        // A labelled address can start with a modern five-digit postcode
        // in square brackets, parentheses or plain form. Some older source
        // documents carry six digits inside brackets; neither belongs in the
        // delivery-address value. Never consume the first five of six bare
        // digits or change parenthesized apartment/building details.
        static MARKER:std::sync::OnceLock<Regex>=std::sync::OnceLock::new();
        let marker=MARKER.get_or_init(||Regex::new(r"^(?:\[\d{5,6}\]|\(\d{5,6}\)|\d{5}(?:\s+|$))\s*")
            .expect("postal marker"));
        let skipped=marker.find(&line[m.end()..]).map_or(0,|v|v.end());
        let begin=m.end()+skipped;
        // An address HEADING must not be promoted to an address value.
        // "배송지 주소" matches "배송지 " + "주소" in the old prefix
        // regexp; accepting that remainder then polluted an otherwise
        // complete real address and made an extra address candidate.
        // Keep actual partial address lines (and original source offsets).
        let value=line[begin..].trim();
        if value.is_empty() || matches!(value,
            "주소"|"배송지"|"배송주소"|"배송지 주소"|"수취인주소"|"받는곳"
        ) { return None; }
        return Some(begin);
    }
    address_pattern().find(line).map(|m| m.start())
}
// Reuse the postal boundary already recognized by address ownership.
// Preserve the marker's source range (including brackets, if present).
fn address_postcode_span(line:&str,address:Option<usize>)->Option<(usize,usize)>{
    let prefix=&line[..address?];
    let code=postcode::before_address(prefix)?;
    let start=prefix.rfind(code)?;
    let end=start+code.len();
    let wrapped=matches!((prefix[..start].chars().next_back(),
        prefix[end..].chars().next()),(Some('['),Some(']'))|(Some('('),Some(')')));
    Some((start-usize::from(wrapped),end+usize::from(wrapped)))
}
fn address_pattern()->&'static Regex{
    static PATTERN:std::sync::OnceLock<Regex>=std::sync::OnceLock::new();
    PATTERN.get_or_init(||Regex::new(concat!(
        r"(?:서울(?:특별시)?|부산(?:광역시)?|대구(?:광역시)?|인천(?:광역시)?|광주(?:광역시)?|",
        r"대전(?:광역시)?|울산(?:광역시)?|세종(?:특별자치시)?|경기(?:도)?|강원(?:특별자치도|도)?|",
        r"충청북도|충청남도|전라북도|전북특별자치도|전라남도|경상북도|경상남도|",
        r"충북|충남|전북|전남|경북|경남|제주(?:특별자치도|도)?|",
        r"[가-힣]{2,}(?:시|군|구|읍|면|동|리))\s+",
        r"|[가-힣A-Za-z0-9.]+(?:대로|로|길)\s*\d+(?:-\d+)?"
    )).expect("address"))
}
// A delivery label may contain any arrangement of department, contact,
// office/floor and bracketed remarks. Treat the entire pre-address field as
// one receiver label; never infer that only the parenthesized person is the
// shipping name. This function finds field BOUNDARIES, not a name format.
// An independent address must already have been recognized by the caller.
fn trim_span(text:&str,start:usize,end:usize)->Option<(usize,usize)>{
    let field=&text[start..end];
    let begin=start+field.len()-field.trim_start().len();
    let end=start+field.trim_end().len();
    (begin<end).then_some((begin,end))
}
// Shared lexical sender labels. A name heading starts a sender group;
// an address heading only supplies a sender-zone hint.
const SENDER_NAME_LABEL:&str=r"송하인(?:명)?|보내는\s*(?:분|사람)";
const SENDER_ADDRESS_LABEL:&str=r"보내는\s*곳";
fn sender_label()->&'static Regex{
    static RE:std::sync::OnceLock<Regex>=std::sync::OnceLock::new();
    RE.get_or_init(||Regex::new(&format!(
        r"^\s*(?:(?P<name>{SENDER_NAME_LABEL})|(?P<address>{SENDER_ADDRESS_LABEL}))\s*[:：]\s*"))
        .expect("sender heading"))
}
fn sender_name_label()->&'static Regex{
    static RE:std::sync::OnceLock<Regex>=std::sync::OnceLock::new();
    RE.get_or_init(||Regex::new(&format!(r"^\s*(?:{SENDER_NAME_LABEL}|상호|이름)\s*[:：]\s*"))
        .expect("sender name label"))
}
#[derive(Clone,Copy,Debug)]
struct SenderHeading{
    span:(usize,usize),
    name:bool,
}
fn sender_heading(text:&str)->Option<SenderHeading>{
    let c=sender_label().captures(text)?;
    let m=c.get(0)?;
    Some(SenderHeading{span:(m.start(),m.end()),name:c.name("name").is_some()})
}
fn recipient_label()->Regex {
    static RE:std::sync::OnceLock<Regex>=std::sync::OnceLock::new();
    RE.get_or_init(||Regex::new(r"^\s*(?:수취인(?:명)?|수하인(?:명)?|수령자|받(?:는|으시는)\s*(?:분|사람)|성함|이름|(?i:recipient|consignee))(?:(?:\s*[:：]\s*|\s+)|$)")
        .expect("recipient field label")).clone()
}
// An explicit field is authoritative. Recognize the next actual field
// boundary, never impose a character, length, surname, or title constraint.
fn explicit_recipient_span(line:&str,label:&Regex,phone:&Regex)->Option<(usize,usize)>{
    let header=label.find(line)?;
    let start=header.end();
    let tail=&line[start..];
    // A compound heading without a separator (e.g. 수취인 주소) is
    // an address/contact field, not a recipient-name label. A colon
    // explicitly separating the name permits any following value.
    if !header.as_str().contains([':', '：']) &&
        Regex::new(r"^(?:주소|연락처|전화번호|휴대전화)(?:\s|[:：]|$)")
            .expect("compound field heading").is_match(tail){
        return None;
    }
    let mut end=line.len();
    let fields=Regex::new(r"(?i)(?:\s+|\s*[|]\s*)(?:연락처(?:\([^)]*\))?|전화(?:번호)?|휴대(?:전화|폰)?|번호|주소|배송지(?:\s*주소)?|배송주소|받는곳|TEL|phone|address|배송메모|메모|비고)\s*[:：]\s*")
        .expect("explicit next field");
    if let Some(m)=fields.find(tail){end=start+m.start();}
    let address_field=Regex::new(r"\s+(?:주소|배송지(?:\s*주소)?|배송주소|받는곳)\s+")
        .expect("address field boundary");
    for m in address_field.find_iter(tail){
        if address_begin(&tail[m.end()..]).is_some(){
            end=end.min(start+m.start());
            break;
        }
    }
    // An independently recognizable address can delimit a preceding
    // nonempty name even without a second label. Retain the entire name
    // when the address-like wording is not a complete address.
    if let Some(at)=address_begin(tail){
        if at>0&&tail[..at].chars().next_back().is_some_and(char::is_whitespace)&&
            !tail[..at].trim().is_empty()&&address_format(&tail[at..])!="UNKNOWN"{
            end=end.min(start+at);
        }
    }
    let contact=Regex::new(r"(?i)\s+(?:연락처(?:\([^)]*\))?|전화(?:번호)?|휴대(?:전화|폰)?|번호|TEL|phone)\s*[:：]?\s*$")
        .expect("contact field boundary");
    // A standalone phone-shaped value after an explicit label is still a
    // name; only a separate phone after a nonempty value establishes a field.
    if let Some(m)=phone.find(tail){
        let prefix=&tail[..m.start()];
        let cut=contact.find(prefix).map_or(m.start(),|c|c.start());
        if !tail[..cut].trim().is_empty(){end=end.min(start+cut);}
    }
    trim_span(line,start,end)
}
// Exclusions identify other document fields, not invalid name spellings.
fn non_recipient_field_prefix(text:&str)->bool{
    let text=text.trim();
    let heading=text.trim_end_matches([':', '：']).trim();
    // Separator-only tails such as ')' or '>' after a quantity are
    // structural punctuation, not unlabelled recipients.
    !heading.chars().any(char::is_alphanumeric)
    || matches!(heading,"주소"|"배송지"|"배송지 주소"|"배송주소"|"받는곳"|"수취인주소"|
        "수취인 주소"|"배송 주소"|"배송지주소"|"배송메모"|"배송 요청"|"배송 요청사항"|
        "메모"|"비고"|"연락처"|"전화번호"|"품목"|"수량"|"상품명"|"모델명"|"수령정보"|
        "고객정보"|"고객 정보"|"ㅇ수령정보"|"ㅇ품목"|"발주서"|"발 주 서"|"공통"|"모두"|"전부"|"전원"|
        "민판"|"무타공"|"비타공"|"선불"|"착불"|"택배")
    || is_money_or_header(text)
    || recipient_label().is_match(text)
    || { static RE:std::sync::OnceLock<Regex>=std::sync::OnceLock::new(); RE.get_or_init(||Regex::new(&format!(r"(?i)^(?:주소|배송지(?:\s*주소)?|배송주소|받는곳|수취인\s*주소|연락처|전화(?:번호)?|휴대(?:전화|폰)?|번호|TEL|배송\s*(?:메모|메시지|요청)|메모|비고|모델명|상품명|품목|수량|{SENDER_NAME_LABEL}|{SENDER_ADDRESS_LABEL}|발주처|수주처)(?:\s*[:：]|\s+|$)"))
        .expect("other field label")) }.is_match(text)
    || { static RE:std::sync::OnceLock<Regex>=std::sync::OnceLock::new(); RE.get_or_init(||Regex::new(r"^(?:[■@*]+|택배\s*(?:선불|착불)|배송\s*(?:전|후)|(?:오늘|내일)\s*(?:발송|배송)|(?:빠른|당일|선)\s*(?:출고|발송))")
        .expect("document instruction prefix")) }.is_match(text)
}
fn other_recipient_field(text:&str)->bool{
    non_recipient_field_prefix(text)||
        { static RE:std::sync::OnceLock<Regex>=std::sync::OnceLock::new(); RE.get_or_init(||Regex::new(r"(?:부탁(?:드려요|드립니다|합니다)?[.!~]*$|주세요[.!~]*$|감사합니다[.!~]*$)")
            .expect("document instruction ending")) }.is_match(text.trim())
}
fn composite_name_before_address(prefix: &str) -> Option<(usize,usize)> {
    let postal={ static RE:std::sync::OnceLock<Regex>=std::sync::OnceLock::new(); RE.get_or_init(||Regex::new(r"(?:\s+(?:\d{5}|\(\d{5,6}\)|\[\d{5,6}\])|(?:\(\d{5,6}\)|\[\d{5,6}\]))\s*$").expect("trailing postal marker")) };
    let end=postal.find(prefix).map_or(prefix.len(),|m|m.start());
    // Explicit recipient fields were already handled by the caller.
    // Do not reinterpret rejected compound labels as name values here.
    let (start,end)=trim_span(prefix,0,end)?;
    let candidate=&prefix[start..end];
    if other_recipient_field(candidate) ||
        !quantity::extract(candidate).is_empty() ||
        candidate.contains('|') {return None;}
    Some((start,end))
}
// Weak hints for incomplete unlabelled documents only; never used to
// validate an explicit or structurally bounded recipient value.
fn weak_recipient_hint(text: &str) -> bool {
    ts_semantics::person(text) ||
    { static RE:std::sync::OnceLock<Regex>=std::sync::OnceLock::new(); RE.get_or_init(||Regex::new(r"(?:학교|교회|성당|병원|학원|월드|도서관|회관|목사|선생님|님)$")
        .expect("weak recipient hint")) }.is_match(text)
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NameRequirement {
    Structural,
    ProductPrefix(usize),
    NotProduct,
}
#[derive(Clone, Copy, Debug)]
struct NameProposal {
    span:(usize,usize),
    requirement:NameRequirement,
}
impl NameProposal{
    fn probe<'a>(&self,line:&'a str)->Option<&'a str>{
        match self.requirement{
            NameRequirement::Structural=>None,
            NameRequirement::ProductPrefix(end)=>Some(&line[..end]),
            NameRequirement::NotProduct=>Some(&line[self.span.0..self.span.1]),
        }
    }
}
// Discover all plausible name boundaries without choosing a product or
// discarding a name because its spelling is also a catalog term.
fn recipient_proposals<'a>(line:&'a str,address:Option<usize>,contact:Option<usize>,
    near_delivery:bool,search:&mut ProductSearch<'a,'_>)->Vec<NameProposal>{
    let mut proposals=Vec::new();
    let end=address.into_iter().chain(contact).min().unwrap_or(line.len());
    let prefix=&line[..end];
    let contact_label={ static RE:std::sync::OnceLock<Regex>=std::sync::OnceLock::new(); RE.get_or_init(||Regex::new(r"(?i)(?:^|\s+)(?:연락처(?:\s*\([^)]*\))?|전화(?:번호)?|휴대(?:전화|폰)?|번호|TEL)\s*[:：]?\s*$")
        .expect("contact label before phone")) };
    let end=if contact==Some(end){
        contact_label.find(prefix).map_or(end,|m|m.start())
    }else{end};
    let prefix=&line[..end];
    let bounded=address.is_some()||contact.is_some()||near_delivery;
    if bounded&&prefix.matches('|').count()>=4{
        if let Some(start)=prefix.rfind('|').map(|i|i+1){
            let tail=prefix[start..].trim_end();
            let tail=tail.strip_suffix('/').unwrap_or(tail);
            if let Some((a,b))=trim_span(line,start,start+tail.len()){
                if !other_recipient_field(&line[a..b]){
                    proposals.push(NameProposal{span:(a,b),requirement:NameRequirement::Structural});
                }
            }
        }
        // A table-shaped boundary is one name hypothesis, not a reason
        // to stop collecting the other source-grounded name hypotheses.
    }
    for q in search.quantities(prefix).into_iter().rev(){
        let tail=prefix[q.end..].trim_start_matches(|c:char|c.is_whitespace()||c=='|'||c=='ㅣ');
        let a=q.end+prefix[q.end..].len()-tail.len();
        let Some((a,b))=trim_span(line,a,end)else{continue;};
        let candidate=&line[a..b];
        if !other_recipient_field(candidate)&&(bounded||weak_recipient_hint(candidate)){
            proposals.push(NameProposal{span:(a,b),requirement:NameRequirement::ProductPrefix(q.end)});
        }
    }
    let fallback=if address.is_some()||contact.is_some(){
        composite_name_before_address(prefix)
    }else{
        trim_span(line,0,line.len()).filter(|&(a,b)|{
            let candidate=&line[a..b];
            !other_recipient_field(candidate)&&search.quantities(candidate).is_empty()
                &&(near_delivery||weak_recipient_hint(candidate))
        })
    };
    if let Some(span)=fallback{
        proposals.push(NameProposal{span,requirement:NameRequirement::NotProduct});
    }
    proposals
}
// The document owns immutable collected hypotheses independently from
// derived decisions. A result must never replace its original evidence.
struct ProductProbe<'s>{
    hypotheses:model::ProductHypotheses<'s>,
    evaluated:Option<EvaluatedProduct>,
    has_quantity:bool,
    type_signal:std::sync::OnceLock<bool>,
    // Restricted hypotheses are derivatives of this existing lexical
    // pool. Their identity is the pre-evaluation occurrence condition.
    scoped:std::sync::Mutex<BTreeMap<model::SourceScopeCondition,
        Option<Arc<model::ProductHypotheses<'s>>>>>,
}
impl<'s> ProductProbe<'s>{
    fn type_signal(&self,text:&str)->bool{
        *self.type_signal.get_or_init(||{
            let (kind,category)=model::type_signal_facts(text,&self.hypotheses);
            product_signal(text,kind,self.has_quantity,category)
        })
    }
    fn scoped_pool(&self,text:&str,state:&Value,key:&model::SourceScopeCondition)
        ->Option<Option<Arc<model::ProductHypotheses<'s>>>>{
        if *key==model::SourceScopeCondition::default(){return Some(None);}
        let mut scoped=self.scoped.lock().expect("source occurrence conditions");
        // A non-default key records an exclusion that triggers the
        // existing scope operation. None is a proven rejected scope.
        scoped.entry(key.clone()).or_insert_with(||{
            model::source_scope(text,&self.hypotheses,state,|kind,span|key.permits(kind,span))
                .flatten().map(Arc::new)
        }).clone().map(Some)
    }
}
#[derive(Clone)]
struct EvaluatedProduct{
    decision:Value,
    relations:Arc<[model::ProductRelationCandidate]>,
}
impl EvaluatedProduct{
    fn spans(&self,offset:usize)->Vec<(usize,usize)>{
        let mut spans=self.relations.iter().filter(|c|c.relation_status.participates())
            .map(|c|(offset+c.span.0,offset+c.span.1)).collect::<Vec<_>>();
        spans.sort_unstable();spans.dedup();spans
    }
}
// Original-source directory observations, not field or owner selections.
// Reject damaged frozen input rather than silently replay a different set.
fn official_address_spans(geometry:&SourceGeometry<'_>,evidence:Option<&Value>)
    ->Result<Vec<DocumentSpan>,String>{
    let Some(evidence)=evidence else{return Ok(Vec::new());};
    let invalid=||"공식 주소 원문 근거가 일치하지 않습니다.".to_owned();
    let date=evidence["dataDate"].as_str().filter(|s|s.len()==8).ok_or_else(invalid)?;
    chrono::NaiveDate::parse_from_str(date,"%Y%m%d").map_err(|_|invalid())?;
    let candidates=evidence["candidates"].as_array().filter(|v|!v.is_empty()&&v.len()<=256)
        .ok_or_else(invalid)?;
    let byte=|v:&Value|->Result<usize,String>{
        let units=usize::try_from(v.as_u64().ok_or_else(invalid)?).map_err(|_|invalid())?;
        geometry.utf16_boundaries.binary_search_by_key(&units,|&(_,u)|u)
            .ok().map(|i|geometry.utf16_boundaries[i].0).ok_or_else(invalid)
    };
    let mut spans=Vec::new();
    let mut last_end=0;
    for candidate in candidates{
        let start=byte(&candidate["start"])?;
        let end=byte(&candidate["end"])?;
        let source=geometry.raw.get(start..end).filter(|s|!s.is_empty())
            .ok_or_else(invalid)?;
        // The only cross-line observation is an adjacent two-line base.
        // Keep it as original-source review evidence, not a synthetic row.
        let multiline=source.contains('\n');
        if source.matches('\n').count()>1||
            source.replace("\r\n","\n").contains('\r')||
            start<last_end||candidate["sourceText"].as_str()!=Some(source){return Err(invalid());}
        last_end=end;
        match candidate["kind"].as_str(){
            Some("EXACT"|"NORMALIZED")=>{
                if !candidate["roadAddressManagementNo"].as_str().is_some_and(|s|!s.is_empty())
                    ||!candidate["roadCode"].as_str().is_some_and(|s|!s.is_empty())
                    ||!candidate["matchedAddress"].as_str().is_some_and(|s|!s.is_empty())
                    ||!candidate["postcode"].as_str().is_some_and(|s|s.len()==5&&s.bytes().all(|b|b.is_ascii_digit())){
                    return Err(invalid());
                }
                if !multiline{spans.push(DocumentSpan{start,end});}
            }
            Some("AMBIGUOUS")=>{},
            _=>return Err(invalid()),
        }
    }
    Ok(spans)
}

struct ProductSearch<'a,'s>{
    state:&'s Value,
    client:&'s str,
    probes:HashMap<&'a str,ProductProbe<'s>>,
    catalog:Arc<model::Catalog<'s>>,
    quantity_cache:HashMap<&'a str,Vec<quantity::Quantity>>,
    source:Option<&'a str>,
    official_addresses:Vec<DocumentSpan>,
    // Native reception only; never enable this in ordinary analysis or replay.
    capture_address_enrichment:bool,
    // Cache equality is textual; source occurrence identity is positional.
    source_ranges:BTreeSet<(usize,usize)>,
    // Saturation is explicit. An uncached probe is not a negative
    // catalog result, and must not silently decide a document field.
    truncated:bool,
    trace:bool,
    profile:weights::Profile,
}
impl<'a,'s> ProductSearch<'a,'s>{
    #[cfg(test)]
    fn new(state:&'s Value,client:&'s str)->Self{
        Self::with_catalog(state,client,Arc::new(model::Catalog::new(state)))
    }
    fn with_catalog(state:&'s Value,client:&'s str,catalog:Arc<model::Catalog<'s>>)->Self{
        Self{state,client,probes:HashMap::new(),catalog,
            quantity_cache:HashMap::new(),source:None,official_addresses:Vec::new(),capture_address_enrichment:false,source_ranges:BTreeSet::new(),truncated:false,trace:false,profile:weights::BASELINE}
    }
    fn quantities(&mut self,text:&'a str)->Vec<quantity::Quantity>{
        if let Some(q)=self.quantity_cache.get(text){return q.clone();}
        let q=quantity::extract(text);
        if self.quantity_cache.len()<512{self.quantity_cache.insert(text,q.clone());}
        q
    }
    fn product_prefix_evidence(&mut self,text:&'a str)->bool{
        let text=text.trim();
        let quantities=self.quantities(text);
        self.prepare(text);
        // The same lexical boundary evidence used by record splitting
        // must also be available before an inline address. A full prefix
        // plus an explicit quantity supports the boundary even when its
        // identity is an alias or a color/semantic candidate, not a
        // registered literal model. This does not choose the SKU.
        let supports=|pool:&model::ProductHypotheses<'_>|{
            model::has_any_model_name(pool)||quantities.iter().any(|q|
                text[q.end..].trim().is_empty()&&
                model::isolated_model_prefix(text,q.start,pool))
        };
        self.probes.get(text).is_some_and(|p|supports(&p.hypotheses))
    }
    fn signal(&mut self,text:&'a str,decision:&Value)->bool{
        if let Some(probe)=self.probes.get(text){return probe.type_signal(text);}
        let has_quantity=!self.quantities(text.trim()).is_empty();
        let kind=decision.pointer("/match/kind").and_then(Value::as_str).unwrap_or("UNKNOWN");
        product_signal(text,kind,has_quantity,self.category_signal(text))
    }
    fn category_signal(&self,text:&str)->bool{
        !self.catalog.category.matching(text).is_empty()||
            (self.catalog.category.is_legacy()&&model::category(text).is_some())
    }
    fn prepare(&mut self,text:&'a str){
        let has_quantity=!self.quantities(text.trim()).is_empty();
        if let Some(raw)=self.source{
            // Every input here is a borrowed substring, not a normalized
            // allocation. Check provenance before translating its offset.
            let start=(text.as_ptr() as usize).checked_sub(raw.as_ptr() as usize)
                .expect("product probe precedes document source");
            let end=start.checked_add(text.len()).expect("product probe overflow");
            assert_eq!(raw.get(start..end).map(str::as_ptr),Some(text.as_ptr()),
                "product probe must be a document source slice");
            self.source_ranges.insert((start,end));
        }
        if self.probes.contains_key(text){return;}
        if self.truncated||self.probes.len()>=512{
            self.truncated=true;
            return;
        }
        self.probes.insert(text,ProductProbe{
            hypotheses:model::collect_prepared(text,self.state,self.client,&self.catalog),evaluated:None,
            has_quantity,type_signal:std::sync::OnceLock::new(),
            scoped:std::sync::Mutex::new(BTreeMap::new())});
    }
    fn ensure_evaluated(&mut self,text:&'a str){
        self.prepare(text);
        if let Some(probe)=self.probes.get_mut(text){
            if probe.evaluated.is_none(){
                probe.evaluated=Some(evaluate_product_relations(text,&probe.hypotheses,self.trace,self.profile));
            }
        }
    }
    fn uncached_evaluation(&self,text:&str)->EvaluatedProduct{
        evaluate_product_relations(text,&model::collect_prepared(text,self.state,self.client,&self.catalog),self.trace,self.profile)
    }
    fn decision(&mut self,text:&'a str)->Value{
        self.ensure_evaluated(text);
        self.probes.get(text).and_then(|p|p.evaluated.as_ref())
            .map(|e|e.decision.clone()).unwrap_or_else(||self.uncached_evaluation(text).decision)
    }
    fn evaluation(&mut self,text:&'a str)->EvaluatedProduct{
        self.ensure_evaluated(text);
        self.probes.get(text).and_then(|p|p.evaluated.as_ref())
            .cloned().unwrap_or_else(||self.uncached_evaluation(text))
    }
}
fn evaluate_product_relations(text:&str,pool:&model::ProductHypotheses<'_>,trace:bool,profile:weights::Profile)->EvaluatedProduct{
    let decision=model::evaluate_with_profile(text,pool,trace,profile);
    let wire=model::decision_json(&decision);
    EvaluatedProduct{decision:wire,relations:decision.relation_candidates.into()}
}
#[cfg(test)]
fn evaluate_product_probe(text:&str,pool:&model::ProductHypotheses<'_>,trace:bool,profile:weights::Profile)->Value{
    evaluate_product_relations(text,pool,trace,profile).decision
}
// Compare interpretations of the same source, not a catalogue verdict
// used as a name eligibility filter. Explicit field boundaries remain
// independently established source evidence. The existing type formula
// supplies the score for either role; it is not a calibrated probability.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
struct FieldTypeCandidate{
    kind:&'static str,
    span:(usize,usize),
    priority:u8,
    score:i64,
    structural:bool,
}
// Delivery address envelopes and their separately written contacts
// are compatible in both the common field graph and learning evidence.
fn address_contact_compatible(a:&str,b:&str)->bool{
    let contact=|k:&str|matches!(k,"phone"|"mobile"|"contact");
    (a=="address"&&contact(b))||(b=="address"&&contact(a))
}
impl FieldTypeCandidate{
    fn overlaps(a:(usize,usize),b:(usize,usize))->bool{a.0<b.1&&b.0<a.1}
    fn competes(&self,other:&Self)->bool{
        if self.kind==other.kind{
            // A record has one name and one destination slot. Alternative
            // address extents compete for that slot; separate contacts
            // and quantities may coexist.
            return matches!(self.kind,"name"|"address")&&self.span!=other.span;
        }
        // The collected address value masks independently parsed phones.
        // Their envelope can overlap without consuming the same characters.
        if address_contact_compatible(self.kind,other.kind){return false;}
        // A catalog configuration is evidence for the item/quantity
        // role graph, not another delivery field. The same characters
        // may be a written option or count until that graph compares them.
        if (self.kind=="configuration"&&matches!(other.kind,"product"|"quantity"))||
            (other.kind=="configuration"&&matches!(self.kind,"product"|"quantity")){return false;}
        Self::overlaps(self.span,other.span)
    }
    fn rank(&self)->(bool,i64){(self.structural,self.score)}
    // A stronger interpretation can eliminate a weaker one only when
    // replacing the weaker interpretation cannot destroy another
    // compatible source relation. Verified structural boundaries still
    // have their existing precedence over nonstructural hypotheses.
    // Use the immutable conflict graph, not a second score or a greedy
    // traversal of surviving candidates.
    fn dominates(&self,other:&Self,pool:&[Self])->bool{
        self.dominates_ranked(other,pool,self.rank()>other.rank())
    }
    fn dominates_ranked(&self,other:&Self,pool:&[Self],stronger:bool)->bool{
        if !self.competes(other)||!stronger{return false;}
        // Different independently delimited destinations are alternatives,
        // not a longer-address contest. Extent evidence can refine a
        // nested span, but cannot select a different destination.
        if self.kind=="address"&&other.kind=="address"&&
            !(self.span.0<=other.span.0&&other.span.1<=self.span.1){return false;}
        if self.structural&&!other.structural{return true;}
        !pool.iter().any(|third|third!=self&&third!=other&&
            self.competes(third)&&!other.competes(third))
    }
}
#[derive(Default)]
struct FieldTypeSelection{
    name:Option<(usize,usize)>,
    selected:Vec<FieldTypeCandidate>,
    rejected:Vec<FieldTypeCandidate>,
    unresolved:Vec<FieldTypeCandidate>,
    // A local rank loss is not a source constraint on a recipient.
    recipient_alternatives:Vec<FieldTypeCandidate>,
}
impl FieldTypeSelection{
    fn permits(&self,kind:&'static str,span:(usize,usize))->bool{
        // A product context query only identifies barriers attributable
        // solely to a selected count. The product/quantity conflict
        // itself remains unchanged for positioned occurrences.
        let context=kind=="product_context";
        let kind=if context{"product"}else{kind};
        let candidate=FieldTypeCandidate{kind,span,priority:0,score:0,structural:false};
        !self.rejected.iter().any(|c|c.kind==kind&&c.span==span)&&
            !self.unresolved.iter().any(|c|(c.kind==kind&&c.span==span)||c.competes(&candidate))&&
            !self.selected.iter().any(|c|(!context||c.kind!="quantity")&&c.competes(&candidate))
    }
}
type FieldBoundary=(&'static str,(usize,usize));

fn evaluate_field_types<'a>(line:&'a str,proposals:&[NameProposal],
    search:&mut ProductSearch<'a,'_>,trace:&mut Option<Vec<Value>>,
    boundaries:&[FieldBoundary],quantities:&[quantity::Quantity],
    address_row:Option<&LineCandidates<'_>>,
    replay:Option<(&learning_profile::ReplayPolicy<'_>,&SourceGeometry<'_>,&mut Vec<learning_profile::CompetitionInput>)>)->FieldTypeSelection{
    let mut candidates=Vec::<FieldTypeCandidate>::new();
    let mut incomplete=Vec::<FieldTypeCandidate>::new();
    let profile=search.profile;
    let line_length=line.chars().count();
    let offer=|kind,span:(usize,usize),priority,structural|{
        FieldTypeCandidate{kind,span,priority,structural,
            score:profile.field_type(kind,priority,line[span.0..span.1].chars().count(),line_length)}
    };
    for &(kind,span) in boundaries{
        candidates.push(offer(kind,span,3,true));
    }
    let mut invalid_addresses=Vec::new();
    if let Some(row)=address_row{
        // All independently collected extents enter the same graph.
        // Reuse the established separate-destination constraint: an
        // envelope covering two independently delimited addresses is
        // not itself a single deliverable address.
        for &span in &row.field_constraints.addresses{
            candidates.push(offer("address",span,3,true));
        }
        for &span in &row.field_constraints.invalid_addresses{
            invalid_addresses.push(offer("address",span,3,true));
        }
        // Existing nonstructural candidate tier, not an explicit boundary
        // or a new weight/profile.
        for &span in &row.field_constraints.official_addresses{
            candidates.push(offer("address",span,1,false));
        }
    }
    for q in quantities{
        candidates.push(offer("quantity",(q.start,q.end),2,false));
    }
    for proposal in proposals{
        let span=proposal.span;
        match proposal.requirement{
            NameRequirement::Structural=>candidates.push(offer("name",span,3,true)),
            NameRequirement::ProductPrefix(_)=>{
                // A prefix and a following name can coexist; this is
                // boundary evidence, not competition for the same text.
                let probe=proposal.probe(line).expect("product prefix");
                if !search.probes.contains_key(probe){
                    incomplete.push(offer("name",span,1,false));
                    continue;
                }
                let decision=search.decision(probe);
                if search.signal(probe,&decision){
                    candidates.push(offer("name",span,2,false));
                }
            }
            NameRequirement::NotProduct=>{
                candidates.push(offer("name",span,1,false));
                let probe=proposal.probe(line).expect("competing field");
                if !search.probes.contains_key(probe){
                    incomplete.push(offer("name",span,1,false));
                    continue;
                }
                let decision=search.decision(probe);
                if search.signal(probe,&decision){
                    // A full independently discovered model/alias is
                    // stronger type evidence than a lexical name hint.
                    // A category or substring alone is not a verified
                    // field boundary. Compare it as a competing hint.
                    let exact=search.probes.get(probe).is_some_and(|p|{
                        let mut found=false;
                        model::visit_occurrences(&p.hypotheses,|kind,_,_,(a,b)|{
                            if matches!(kind,"registered"|"alias")&&a==0&&b==probe.len(){found=true;}
                        });
                        found
                    });
                    candidates.push(offer("product",span,if exact{2}else{1},false));
                }
            }
        }
    }
    // A product's independently discovered registered identity is
    // also a type/extent hypothesis. Compare all cached boundary slices,
    // not only the slice surviving name projection. Reuse the existing
    // exact-model evidence tier; an arbitrary substring or a display
    // envelope does not establish a new product field.
    if let Some(row)=address_row{
        for slice in row.product_slices.values(){
            let Some(probe)=search.probes.get(slice.matching)else{continue;};
            model::visit_occurrences(&probe.hypotheses,|kind,_,_,(a,b)|{
                if matches!(kind,"registered"|"alias")&&a==0&&b==slice.matching.len(){
                    candidates.push(offer("product",(slice.offset+a,slice.offset+b),2,false));
                }
            });
        }
    }
    // A duplicate occurrence is one piece of evidence. Keep the
    // strongest observation of a role/span, never sum duplicate votes.
    candidates.sort_by_key(|c|(c.span,c.kind,std::cmp::Reverse(c.structural),std::cmp::Reverse(c.score)));
    candidates.dedup_by_key(|c|(c.span,c.kind));
    // Resolve composition alternatives on the immutable candidate
    // graph. Pairwise rank alone is not enough: one broad field may
    // compete against several mutually compatible narrower fields.
    // A strict replacement must preserve the other feasible relations.
    // Elimination is computed once from the full graph; do not promote
    // a new winner merely because an earlier candidate was discarded.
    let mut recommendations=BTreeMap::<(usize,usize),Option<&'static str>>::new();
    if let Some((policy,geometry,inputs))=replay.filter(|(p,_,_)|p.captures_types()){
        // The same immutable conflict graph owns eligibility. Restrict
        // the experiment to same-span, equal evidence-tier, isolated
        // nonstructural rivals. Never defeat an explicit boundary or
        // a competing extent with a historical frequency.
        let base=line.as_ptr() as usize-geometry.raw.as_ptr() as usize;
        for group in candidates.chunk_by(|a,b|a.span==b.span){
            let first=group[0];
            if group.len()<2||!policy.captures_type_source(geometry,(base+first.span.0,base+first.span.1))||
                group.iter().any(|c|c.structural||c.priority!=first.priority)||
                incomplete.iter().any(|c|FieldTypeCandidate::overlaps(c.span,first.span)||
                    group.iter().any(|g|c.competes(g)))||
                candidates.iter().any(|c|c.span!=first.span&&group.iter().any(|g|c.competes(g)))||
                group.iter().any(|a|group.iter().any(|b|a!=b&&!a.competes(b))){continue;}
            if let Some(mut input)=policy.type_competition(geometry,(base+first.span.0,base+first.span.1),
                group.iter().map(|c|(c.kind,c.score))){
                if let Some(winner)=policy.rank(&mut input){
                    recommendations.insert(first.span,winner.map(|i|group[i].kind));
                }
                inputs.push(input);
            }
        }
    }
    let dominates=|a:&FieldTypeCandidate,b:&FieldTypeCandidate|{
        if a.span==b.span{
            if let Some(winner)=recommendations.get(&a.span){
                return a.dominates_ranked(b,&candidates,*winner==Some(a.kind)&&a.kind!=b.kind);
            }
        }
        a.dominates(b,&candidates)
    };
    let dominated=candidates.iter().map(|candidate|candidates.iter().any(|other|
        dominates(other,candidate))).collect::<Vec<_>>();
    let mut result=FieldTypeSelection::default();
    result.rejected.extend(invalid_addresses.iter().copied());
    for (i,candidate) in candidates.iter().copied().enumerate(){
        if dominated[i]{
            if candidate.kind=="name"&&!candidates.iter().any(|other|
                other.structural&&dominates(other,&candidate)){
                result.recipient_alternatives.push(candidate);
            }
            result.rejected.push(candidate);
            continue;
        }
        let competing=candidates.iter().enumerate().any(|(j,other)|
            !dominated[j]&&candidate.competes(other));
        let missing=!candidate.structural&&incomplete.iter().any(|other|
            FieldTypeCandidate::overlaps(candidate.span,other.span)||candidate.competes(other));
        if competing||missing{
            result.unresolved.push(candidate);
        }else{
            result.selected.push(candidate);
        }
    }
    for candidate in incomplete{
        if !result.selected.iter().any(|other|other.structural&&
            (FieldTypeCandidate::overlaps(candidate.span,other.span)||candidate.competes(other))){
            if !result.unresolved.contains(&candidate){result.unresolved.push(candidate);}
        }
    }
    result.name=result.selected.iter().find(|c|c.kind=="name").map(|c|c.span);
    if let Some(log)=trace.as_mut(){
        let base=line.as_ptr() as usize-search.source.map_or(line.as_ptr() as usize,|raw|raw.as_ptr() as usize);
        for candidate in &invalid_addresses{
            log.push(json!({"kind":candidate.kind,"startByte":base+candidate.span.0,
                "endByte":base+candidate.span.1,"eligible":false,"selected":false,
                "decisionFamily":"informationType","constraint":"multiple_independent_destinations",
                "weightProfile":profile.id}));
        }
        for candidate in &candidates{
            let selected=result.selected.contains(candidate);
            log.push(json!({"kind":candidate.kind,"startByte":base+candidate.span.0,
                "endByte":base+candidate.span.1,"eligible":true,"priority":candidate.priority,
                "normalizedScore":candidate.score,"weightProfile":profile.id,
                "scoreRole":"competitive","decisionFamily":"informationType",
                "selected":selected,"structuralBoundary":candidate.structural,
                "compositionAlternatives":candidates.iter().filter(|other|candidate.competes(other))
                    .map(|other|json!({"kind":other.kind,"startByte":base+other.span.0,
                        "endByte":base+other.span.1,"score":other.score,
                        "dominates":dominates(other,candidate)})).collect::<Vec<_>>(),
                "unresolved":result.unresolved.iter().any(|c|c.kind==candidate.kind&&c.span==candidate.span)}));
        }
    }
    result
}
// A physical line can contain several explicit records. These are
// non-owning slices, never synthetic newlines. Offsets and line geometry
// remain those of the original document.
fn record_slice<'a>(line:&RecordSlice<'a>,a:usize,b:usize)->RecordSlice<'a>{
    RecordSlice{text:&line.text[a..b],start:line.start+a,number:line.number,paragraph:line.paragraph}
}
fn recipient_records<'a>(line:&RecordSlice<'a>,label:&Regex,phone:&Regex)->Option<Vec<RecordSlice<'a>>>{
    if !line.text.contains([';','；'])||line.text.contains('|'){return None;}
    let mut ranges=Vec::new();
    let mut start=0;
    for (at,c) in line.text.char_indices(){
        if matches!(c,';'|'；'){
            ranges.push((start,at));
            start=at+c.len_utf8();
        }
    }
    ranges.push((start,line.text.len()));
    if !ranges.iter().all(|&(a,b)|{
        let text=&line.text[a..b];
        label.find(text).is_some_and(|m|m.as_str().contains([':', '：']))
            &&explicit_recipient_span(text,label,phone).is_some()
    }){return None;}
    Some(ranges.into_iter().map(|(a,b)|record_slice(line,a,b)).collect())
}
fn product_records<'a>(line:&RecordSlice<'a>,quantities:&[quantity::Quantity])
    ->Option<Vec<(RecordSlice<'a>,Vec<quantity::Quantity>)>>{
    let text=line.text;
    // A table has its own cell boundaries. For plain text, discover
    // complete quantity-ending alternatives regardless of field words.
    // Whether a split is justified is decided after discovery.
    if quantities.len()<2||text.contains('|'){return None;}
    let mut separated=Vec::new();
    let mut segment_start=0;
    for segment_end in text.char_indices().filter(|(_,c)|matches!(c,'/'|';'|'；'))
        .map(|(at,_)|at).chain(std::iter::once(text.len())){
        if let Some((begin,end))=trim_span(text,segment_start,segment_end){
            let qs=quantities.iter().filter(|q|begin<=q.start&&q.end<=end).collect::<Vec<_>>();
            if qs.len()!=1||qs[0].start<=begin||
                !matches!(text[qs[0].end..end].trim(),""|"구성"){separated.clear();break;}
            let q=qs[0];
            separated.push((record_slice(line,begin,end),vec![quantity::Quantity{
                value:q.value,start:q.start-begin,end:q.end-begin}]));
        }else{separated.clear();break;}
        if segment_end<text.len(){
            segment_start=segment_end+text[segment_end..].chars().next().unwrap().len_utf8();
        }
    }
    if separated.len()>1&&separated.len()==quantities.len(){return Some(separated);}
    if !text[quantities.last()?.end..].trim().is_empty(){return None;}
    let mut records=Vec::with_capacity(quantities.len());
    let mut start=0;
    for (i,q) in quantities.iter().enumerate(){
        let prefix=&text[start..q.start];
        let leading=prefix.len()-prefix.trim_start_matches(|c:char|
            c.is_whitespace()||(i>0&&matches!(c,';'|'；'|'/'))).len();
        let begin=start+leading;
        if begin>=q.start||(i>0&&leading==0){return None;}
        records.push((record_slice(line,begin,q.end),vec![quantity::Quantity{
            value:q.value,start:q.start-begin,end:q.end-begin}]));
        start=q.end;
    }
    Some(records)
}
// Collection retains adjacent, identity-specific layout hypotheses.
// Keep the original split. Independent non-overlapping joins can be
// collected together; contested joins are separate local hypotheses,
// never a greedy left/right choice or a Cartesian product.
#[derive(Clone,Debug,PartialEq,Eq)]
struct ConfigurationBoundaryClaim{
    product_id:String,
    identity:(usize,usize),
    fragment:(usize,usize),
}
type ConfigurationLayouts<'a>=Vec<Vec<(RecordSlice<'a>,Vec<quantity::Quantity>)>>;
fn configuration_record_layouts<'a>(line:&RecordSlice<'a>,
    parts:&[(RecordSlice<'a>,Vec<quantity::Quantity>)],quantities:&[quantity::Quantity],
    pool:&model::ProductHypotheses<'_>)->(ConfigurationLayouts<'a>,Vec<ConfigurationBoundaryClaim>){
    let (_,configs)=model::quantity_role_spans(line.text,pool);
    if configs.is_empty(){return (Vec::new(),Vec::new());}
    let extents=parts.iter().map(|(p,_)|{
        let a=p.start-line.start;(a,a+p.text.len())
    }).collect::<Vec<_>>();
    let mut joins=vec![false;parts.len()-1];
    let mut claims=Vec::new();
    for (i,&fragment) in extents.iter().enumerate(){
        let adjacent=|a:(usize,usize),b:(usize,usize)|
            line.text[a.1..b.0].chars().all(char::is_whitespace);
        for neighbour in [i.checked_sub(1),(i+1<extents.len()).then_some(i+1)].into_iter().flatten(){
            let (left,right)=if neighbour<i{(extents[neighbour],fragment)}else{(fragment,extents[neighbour])};
            if !adjacent(left,right){continue;}
            for (product_id,identity) in model::configuration_connections(pool,extents[neighbour],fragment){
                joins[i.min(neighbour)]=true;
                claims.push(ConfigurationBoundaryClaim{product_id,
                    identity:(line.start+identity.0,line.start+identity.1),
                    fragment:(line.start+fragment.0,line.start+fragment.1)});
            }
        }
    }
    if claims.is_empty(){return (Vec::new(),Vec::new());}
    let isolated=joins.iter().enumerate().map(|(i,&v)|v&&
        (i==0||!joins[i-1])&&(i+1==joins.len()||!joins[i+1])).collect::<Vec<_>>();
    let layout=|extra:Option<usize>|{
        let mut grouped=Vec::new();
        let mut begin=0;
        for i in 0..extents.len(){
            if i<isolated.len()&&(isolated[i]||extra==Some(i)){continue;}
            let a=extents[begin].0;
            let b=extents[i].1;
            let qs=quantities.iter().filter(|q|a<=q.start&&q.end<=b)
                .map(|q|quantity::Quantity{value:q.value,start:q.start-a,end:q.end-a}).collect();
            grouped.push((record_slice(line,a,b),qs));
            begin=i+1;
        }
        (grouped.len()>1&&grouped.len()<parts.len()).then_some(grouped)
    };
    let mut layouts=Vec::new();
    if let Some(p)=layout(None){layouts.push(p);}
    for (i,&edge) in joins.iter().enumerate(){
        if edge&&!isolated[i]{
            if let Some(p)=layout(Some(i)){layouts.push(p);}
        }
    }
    // The original whole row already carries a complete one-record
    // layout. Keep its claims too, even when there are only two fragments.
    (layouts,claims)
}
#[derive(Clone,Copy,Debug,PartialEq,Eq,Hash)]
enum SourceZone{Unspecified,Recipient,Sender,Common}
struct RecordPartition{
    rows:Vec<usize>,
    // A complete product partition can retain a multi-number item
    // when its collected configuration competes with a split fragment.
    configuration_layout:bool,
    configuration_claims:Vec<ConfigurationBoundaryClaim>,
}
// The selected record and its resolved zone. Inherited sender context is
// resolved from preceding selected headings, not rejected hypotheses.
#[derive(Clone,Copy)]
struct SelectedRecord<'d,'a>{
    row:&'d LineCandidates<'a>,
    zone:SourceZone,
    // The whole row is only a source carrier in this case. Its
    // competing interpretations must not produce confirmed fields.
    unresolved:bool,
    // Explicitly delimited item clauses can carry an unregistered model
    // for review without withholding independently supported siblings.
    product_clause:bool,
}
type RecordCandidate<'a>=(RecordSlice<'a>,Vec<quantity::Quantity>,SourceZone);
fn insert_record<'a>(records:&mut Vec<RecordCandidate<'a>>,seen:&mut HashMap<(usize,usize,SourceZone),usize>,
    record:RecordCandidate<'a>)->usize{
    let key=(record.0.start,record.0.text.len(),record.2);
    *seen.entry(key).or_insert_with(||{let i=records.len();records.push(record);i})
}
fn common_item_pattern()->&'static Regex{
    static PATTERN:std::sync::OnceLock<Regex>=std::sync::OnceLock::new();
    PATTERN.get_or_init(||Regex::new(r"공통|모두|전부|전원|각\s*수취인|같은\s*상품")
        .expect("common item"))
}
fn common_item_hint(text:&str)->bool{common_item_pattern().is_match(text)}
// Compare the existing positioned catalog and field alternatives at
// each written scope hint. One compatible interpretation cannot
// establish common distribution while a rival explains the same text
// as an item configuration. Preserve the pre-existing hint syntax for
// an undisputed source; a distinct explicit common label is authoritative.
// One scope-marker comparison for operational and independent-source
// evidence. The consumers supply their own proven/competing field and
// identity evidence, never a second interpretation of the marker.
fn evaluate_scope_markers(text:&str,explicit:bool,mut fields:impl FnMut((usize,usize))->(bool,bool),
    mut catalog:impl FnMut((usize,usize))->(bool,bool))->ItemScope{
    if explicit{return ItemScope::Common;}
    let mut competing=false;
    for hint in common_item_pattern().find_iter(text){
        let span=(hint.start(),hint.end());
        let (protected,uncertain)=fields(span);
        if protected{continue;}
        if uncertain{competing=true;continue;}
        match catalog(span){
            (true,true)=>competing=true,
            (true,false)=>{},
            (false,_)=>return ItemScope::Common,
        }
    }
    if competing{ItemScope::Competing}else{ItemScope::Individual}
}
fn evaluate_item_scope(text:&str,offset:usize,explicit:bool,
    fields:&FieldTypeSelection,identities:&[model::ProductRelationCandidate])->ItemScope{
    evaluate_scope_markers(text,explicit,|span|{
        let absolute=(offset+span.0,offset+span.1);
        let other_field=|c:&FieldTypeCandidate|matches!(c.kind,"name"|"address"|"phone"|"mobile"|"note")&&
            FieldTypeCandidate::overlaps(c.span,absolute);
        (fields.selected.iter().any(other_field),
            fields.unresolved.iter().chain(&fields.recipient_alternatives).any(other_field))
    },|span|{
        catalog_scope_coverage(identities,span)
    })
}
fn catalog_scope_coverage(identities:&[model::ProductRelationCandidate],span:(usize,usize))->(bool,bool){
    let mut explained=false;let mut unexplained=false;
    for c in identities.iter().filter(|c|c.relation_status.participates()){
        let covered=model::scope_hint_covered(span,c.span,&c.configuration);
        explained|=covered;unexplained|=!covered;
    }
    (explained,unexplained)
}
#[derive(Debug)]
struct ContactCandidate{
    span:(usize,usize),
    kind:&'static str,
    value:String,
}
#[derive(Debug)]
struct TextCandidate{
    span:(usize,usize),
    value:String,
}
#[derive(Debug)]
struct ProductSlice<'a>{
    text:&'a str,
    matching:&'a str,
    offset:usize,
    quantities:Vec<quantity::Quantity>,
    table_quantities:Vec<ts_semantics::TableQuantity>,
    contact_spans:Vec<(usize,usize)>,
    explicit_quantities:Vec<quantity::Quantity>,
    // All semantic source conditions, not only the unscoped pool,
    // belong to the existing document-owned slice.
    source_roles:std::sync::Mutex<BTreeMap<model::SourceScopeCondition,Arc<SourceItemRelations>>>,
}
fn product_slice<'a>(line:&RecordSlice<'a>,address:Option<usize>,name:Option<(usize,usize)>,
    phone:&Regex,search:&mut ProductSearch<'a,'_>)->Option<ProductSlice<'a>>{
    let end=address.unwrap_or(line.text.len());
    let product_end=name.map_or(end,|(a,_)|a.min(end));
    let part=if line.text[..product_end].matches('|').count()>=4{
        &line.text[..end]
    }else{&line.text[..product_end]};
    let text=part.trim();
    // Empty source is not a candidate. Business-type exclusions belong
    // to projection, never to this lexical slice collector.
    if text.is_empty(){return None;}
    let offset=part.len()-part.trim_start().len();
    let matching=ts_semantics::table_product_prefix(text);
    search.prepare(text);
    search.prepare(matching);
    let explicit_quantities=search.quantities(text);
    let table_quantities=if text.contains('|'){ts_semantics::table_quantities(text)}else{vec![]};
    let quantities=if text.contains('|'){vec![]}else{
        let allow_trailing=search.probes.get(matching)
            .is_some_and(|p|model::has_registered_model(&p.hypotheses));
        let explicit=search.quantities(matching);
        quantity::for_product_with_explicit(matching,false,allow_trailing,explicit)
    };
    let contact_spans=phone.find_iter(text).map(|m|(m.start(),m.end())).collect();
    Some(ProductSlice{text,matching,offset,quantities,table_quantities,contact_spans,explicit_quantities,
        source_roles:std::sync::Mutex::new(BTreeMap::new())})
}
// Compare the collected identity occurrences and numeric cells, not
// the selected product's representative endpoint. Explicit column roles
// are independent evidence; in a headerless row a numeric cell before
// any possible identity is not a supported trailing quantity.
fn select_table_quantity_candidates(quantities:&[ts_semantics::TableQuantity],bars:&[usize],
    header_quantity:Option<usize>,identities:&[(usize,usize)])
    ->(Vec<quantity::Quantity>,Vec<quantity::Quantity>){
    let mut accepted=Vec::new();
    let mut competing=Vec::new();
    for q in quantities{
        if let Some(column)=header_quantity{
            if column.checked_sub(1).and_then(|at|bars.get(at)).copied()==Some(q.pipe){
                accepted.push(q.quantity.clone());
            }
            continue;
        }
        if identities.iter().any(|&(a,b)|a<q.quantity.end&&q.quantity.start<b){
            // It may be a registered numeric model, not an independent
            // order count. Preserve the conflicting source for review.
            competing.push(q.quantity.clone());
        }else if identities.iter().all(|&(_,end)|end<=q.pipe){
            accepted.push(q.quantity.clone());
        }else if identities.iter().any(|&(_,end)|end<=q.pipe){
            competing.push(q.quantity.clone());
        }
    }
    (accepted,competing)
}
// Quantity and a registered identity/configuration may consume the
// same characters. Preserve a conflicting quantity as review evidence
// instead of deleting all order counts based on the selected variant.
// Reuse the collected count alternatives for every consumer. The
// source-evidence reader never depends on a projected ProductHit.
fn collected_item_quantities(slice:&ProductSlice<'_>,line:usize,geometry:&SourceGeometry<'_>,
    identities:&[(usize,usize)])->(Vec<quantity::Quantity>,Vec<quantity::Quantity>,bool){
    if !slice.text.contains('|'){return (slice.quantities.clone(),Vec::new(),false);}
    let bars=slice.text.match_indices('|').map(|(at,_)|at).collect::<Vec<_>>();
    let header_quantity=geometry.lines[..line].iter().rev()
        .filter(|l|l.text.contains('|')).find_map(|l|{
            let cells=l.text.split('|').map(str::trim).collect::<Vec<_>>();
            (cells.len()==bars.len()+1&&cells.iter().any(|c|
                matches!(*c,"품명"|"품목"|"제품명"|"모델명")))
                .then(||cells.iter().position(|&c|c=="수량")).flatten()
        });
    let (a,b)=select_table_quantity_candidates(&slice.table_quantities,&bars,header_quantity,identities);
    (a,b,header_quantity.is_some())
}
// The existing variant-specific order/configuration comparison is
// common source evaluation, not a selection of a catalog winner.
type CountRole=((usize,usize),Vec<usize>,Vec<usize>,bool);
type ItemQuantityRoles=(Vec<quantity::Quantity>,Vec<quantity::Quantity>,Vec<CountRole>);
// A source observation includes its configuration and evidence status.
// Two observations of the same SKU/span need not have the same role.
type SourceCandidateObservation=(QuantitySourceExtent,String,Option<String>,Vec<QuantitySourceExtent>,&'static str);
fn source_candidate_observation(c:&model::ProductRelationCandidate)->SourceCandidateObservation{
    let mut configuration=c.configuration.to_vec();
    configuration.sort_unstable();configuration.dedup();
    (c.span,c.product_id.clone(),c.variant_id.clone(),configuration,c.relation_status.label())
}
#[cfg(test)]
thread_local!{
    static SOURCE_ROLE_EVALUATIONS:std::cell::Cell<usize>=const{std::cell::Cell::new(0)};
    static DIRECT_RELATION_EVALUATIONS:std::cell::Cell<usize>=const{std::cell::Cell::new(0)};
}
#[derive(Debug,PartialEq)]
struct SourceItemRelations{
    condition:model::SourceScopeCondition,
    candidates:Arc<[model::ProductRelationCandidate]>,
    roles:ItemQuantityRoles,
}
impl SourceItemRelations{
    fn count_role(&self,span:QuantitySourceExtent)->Option<QuantityRoleRef<'_>>{
        self.roles.2.iter().find(|(s,..)|*s==span).map(|(_,order,configuration,declared)|
            (order.as_slice(),configuration.as_slice(),*declared))
    }
}
impl ProductSlice<'_>{
    fn source_scope_condition(&self,pool:&model::ProductHypotheses<'_>,
        fields:&FieldTypeSelection)->model::SourceScopeCondition{
        model::source_scope_condition(self.matching,pool,|kind,(a,b)|
            fields.permits(kind,(self.offset+a,self.offset+b)))
    }
    #[cfg(test)]
    fn source_scope<'s>(&self,pool:&model::ProductHypotheses<'s>,state:&Value,
        fields:&FieldTypeSelection)->Option<Option<model::ProductHypotheses<'s>>>{
        let key=self.source_scope_condition(pool,fields);
        model::source_scope(self.matching,pool,state,|kind,span|key.permits(kind,span))
    }
    fn source_relation_input(&self,line:usize,geometry:&SourceGeometry<'_>,
        pool:&model::ProductHypotheses<'_>)->Arc<SourceItemRelations>{
        self.relation_input_for_condition(line,geometry,pool,&model::SourceScopeCondition::default())
    }
    fn relation_input_for_condition(&self,line:usize,geometry:&SourceGeometry<'_>,
        pool:&model::ProductHypotheses<'_>,key:&model::SourceScopeCondition)->Arc<SourceItemRelations>{
        let mut stored=self.source_roles.lock().expect("source item conditions");
        stored.entry(key.clone()).or_insert_with(||{
            // Candidate/identity and role evaluation are behind the
            // lookup, not required to construct its identity.
            let (identities,configuration)=model::quantity_role_spans(self.matching,pool);
            let mut candidates=model::source_relation_candidates(self.matching,pool).to_vec();
            candidates.sort_by_cached_key(source_candidate_observation);
            candidates.dedup_by(|a,b|source_candidate_observation(a)==source_candidate_observation(b));
            #[cfg(test)]
            SOURCE_ROLE_EVALUATIONS.with(|n|n.set(n.get()+1));
            let roles=evaluate_item_quantity_roles(self,line,geometry,identities,configuration,&candidates);
            Arc::new(SourceItemRelations{condition:key.clone(),candidates:candidates.into(),roles})
        }).clone()
    }
}
fn evaluate_item_quantity_roles(slice:&ProductSlice<'_>,line:usize,geometry:&SourceGeometry<'_>,
    identity_spans:&[(usize,usize)],configuration_spans:&[(usize,usize)],
    relations:&[model::ProductRelationCandidate])
    ->(Vec<quantity::Quantity>,Vec<quantity::Quantity>,Vec<CountRole>){
    let (quantity_values,mut competing_quantities,declared_table_count)=
        collected_item_quantities(slice,line,geometry,identity_spans);
    // Preserve the identity-specific role alternatives, not a
    // winner-dependent union of catalog configuration spans.
    let mut quantity_roles=Vec::new();
    let quantity_values=quantity_values.into_iter().filter(|q|{
        if quantity_role_conflict(slice.text,q,identity_spans,&[]){
            competing_quantities.push(q.clone());
            return false;
        }
        let (mut order,mut configuration)=(Vec::new(),Vec::new());
        for (index,candidate) in relations.iter().enumerate()
            .filter(|(_,c)|c.relation_status.participates()){
            if quantity_overlaps(q,&candidate.configuration){
                configuration.push(index);
            }else{order.push(index);}
        }
        if order.is_empty()&&configuration.is_empty(){
            if quantity_overlaps(q,configuration_spans){
                competing_quantities.push(q.clone());return false;
            }
            if declared_table_count||declared_order_quantity(slice.text,q){
                quantity_roles.push(((q.start,q.end),Vec::new(),Vec::new(),true));
            }
            return true;
        }
        // Fully explained configuration is not a separate order
        // count. A possible count must remain in the common graph.
        if order.is_empty(){competing_quantities.push(q.clone());return false;}
        quantity_roles.push(((q.start,q.end),order,configuration,
            declared_table_count||declared_order_quantity(slice.text,q)));
        true
    }).collect::<Vec<_>>();
    (quantity_values,competing_quantities,quantity_roles)
}
fn declared_order_quantity(text:&str,q:&quantity::Quantity)->bool{
    static LABEL:std::sync::OnceLock<Regex>=std::sync::OnceLock::new();
    text.get(..q.start).is_some_and(|prefix|
        LABEL.get_or_init(||Regex::new(r"(?:^|[\s,;；|])수량\s*[:：]?\s*$")
            .expect("written order quantity label")).is_match(prefix))
}
fn quantity_overlaps(q:&quantity::Quantity,spans:&[(usize,usize)])->bool{
    spans.iter().any(|&(a,b)|a<q.end&&q.start<b)
}
fn quantity_role_conflict(text:&str,q:&quantity::Quantity,
    identities:&[(usize,usize)],configuration:&[(usize,usize)])->bool{
    if quantity_overlaps(q,identities)||quantity_overlaps(q,configuration){return true;}
    let tail=text.get(q.end..).unwrap_or("").trim_start();
    tail.strip_prefix("구성").is_some_and(|rest|rest.chars().next()
        .is_none_or(|c|c.is_whitespace()||matches!(c,'/'|';'|'；'|')'|']'|',')))
}
fn address_text_candidate(line:&str,start:usize,phone:&Regex)->Option<TextCandidate>{
    let original=&line[start..];
    let original=postcode::labelled_suffix(original).map_or(original,|(end,_)|&original[..end]);
    let mut masked=original.to_owned();
    let spans:Vec<_>=phone.find_iter(original).map(|m|(m.start(),m.end())).collect();
    for (from,to) in spans.into_iter().rev(){
        masked.replace_range(from..to,&" ".repeat(to-from));
    }
    let end=masked.trim_end().len();
    if let Some(q)=quantity::extract(&masked[..end]).into_iter().find(|q|
        q.end==end&&masked[..q.start].chars().next_back().is_some_and(char::is_whitespace)&&
        address_format(masked[..q.start].trim())!="UNKNOWN"){
        masked.truncate(q.start);
    }
    let value=masked.trim();
    if value.is_empty(){return None;}
    Some(TextCandidate{span:(start,start+masked.trim_end().len()),value:value.to_owned()})
}
// Preserve the existing full-tail range and independently delimited
// address fields. Administrative components inside one address are not
// independent competing addresses; do not generate every nested suffix.
fn collect_address_candidates(line:&str,raw_start:Option<usize>,legacy_start:Option<usize>,
    phone:&Regex)->Vec<TextCandidate>{
    let mut candidates=Vec::new();
    let mut seen=BTreeSet::new();
    let mut inputs=BTreeSet::new();
    let mut add=|start:usize,end:usize|{
        if !inputs.insert((start,end)){return;}
        if let Some(candidate)=address_text_candidate(&line[..end],start,phone){
            if seen.insert(candidate.span){candidates.push(candidate);}
        }
    };
    // First position for each legacy start keeps the historical value and
    // source span exactly, including its existing postcode/phone treatment.
    for start in legacy_start.into_iter().chain(raw_start){
        add(start,line.len());
    }
    static SEPARATORS:std::sync::OnceLock<Regex>=std::sync::OnceLock::new();
    let separators=SEPARATORS.get_or_init(||Regex::new(r"[;；|]|\s/\s").expect("address range separator"));
    let mut start=0;
    for end in separators.find_iter(line).map(|m|(m.start(),m.end()))
        .chain(std::iter::once((line.len(),line.len()))){
        // An undivided record was already collected above.
        if start==0&&end.0==line.len(){break;}
        let segment=&line[start..end.0];
        if let Some(at)=address_begin(segment){add(start+at,end.0);}
        start=end.1;
    }
    candidates
}
// Join physical observations to the existing record hypotheses. Do not
// duplicate an existing address, split a detailed address, or treat a
// directory match as an explicit structural field or a sender assignment.
fn merge_official_address_candidates(row:&mut LineCandidates<'_>,observed:&[DocumentSpan],recipient_only:bool){
    if observed.is_empty()||row.ignored||row.note.is_some()||row.dispatch||row.label_only
        ||row.labelled_postcode||row.address_detail||row.explicit_zone==Some(SourceZone::Common){return;}
    let base=row.line.start;
    let end=base+row.line.text.len();
    for s in &observed[observed.partition_point(|s|s.start<base)..]{
        if s.start>=end{break;}
        if s.end>end{continue;}
        let span=(s.start-base,s.end-base);
        if !row.independent_of_explicit_name(span)
            ||row.sender_name.is_some_and(|name|FieldTypeCandidate::overlaps(name,span))
            ||row.contact_spans.iter().any(|&c|FieldTypeCandidate::overlaps(c,span)){continue;}
        row.field_constraints.official_bases.push(span);
        if row.address_candidates.iter().any(|c|FieldTypeCandidate::overlaps(c.span,span)){continue;}
        row.address_candidates.push(TextCandidate{span,value:row.line.text[span.0..span.1].to_owned()});
        row.field_constraints.official_addresses.push(span);
    }
    let bases=&row.field_constraints.official_bases;
    if recipient_only&&bases.len()>1{
        let addresses=&mut row.field_constraints.addresses;
        let invalid=&mut row.field_constraints.invalid_addresses;
        addresses.retain(|&span|{
            let multiple=bases.iter().filter(|b|span.0<=b.0&&b.1<=span.1).take(2).count()>1;
            if multiple{invalid.push(span);}
            !multiple
        });
    }
}

// A typed candidate is collected before ownership selection. It is
// projected only if the corresponding record wins the sender zone.
#[derive(Clone,Debug)]
struct SenderFieldCandidate{
    kind:&'static str,
    span:(usize,usize),
    value:String,
}
// A record hypothesis owns its independently established delivery
// constraints. Keep alternatives local to the record; neither consumer
// re-derives the address-envelope validity or contact boundary from
// the chosen field projection.
#[derive(Default)]
struct RecordFieldConstraints{
    fixed:Vec<FieldBoundary>,
    addresses:Vec<(usize,usize)>,
    invalid_addresses:Vec<(usize,usize)>,
    official_addresses:Vec<(usize,usize)>,
    // Positive directory base extents also corroborate existing lexical
    // candidates; keep them separate from independent candidate votes.
    official_bases:Vec<(usize,usize)>,
}
impl RecordFieldConstraints{
    fn collect(row:&LineCandidates<'_>)->Self{
        let mut result=Self::default();
        if let Some(span)=row.postal_span{result.fixed.push(("postcode",span));}
        for contact in &row.contacts{
            if row.independent_of_explicit_name(contact.span){
                result.fixed.push((contact.kind,contact.span));
            }
        }
        // Reuse the established separate-destination constraint, with
        // the complete original address alternatives. Nested suffixes
        // inside one destination are not independent destinations.
        let addresses=row.independent_addresses().collect::<Vec<_>>();
        let independent=addresses.iter().copied().filter(|c|{
            let geographic=address_pattern().find(&c.value).is_some_and(|m|m.start()==0);
            geographic&&!addresses.iter().any(|other|
                other.span.0>c.span.0&&other.span.1<=c.span.1&&
                address_pattern().find(&other.value).is_some_and(|m|m.start()==0))
        }).collect::<Vec<_>>();
        let mut distinct=Vec::<&TextCandidate>::new();
        for c in &independent{
            if independent.iter().any(|other|
                (c.span.1<=other.span.0||other.span.1<=c.span.0)&&c.value!=other.value)
                &&!distinct.iter().any(|other|other.span==c.span){
                distinct.push(*c);
            }
        }
        for address in addresses{
            let covered=distinct.iter().filter(|other|
                address.span.0<=other.span.0&&other.span.1<=address.span.1).count();
            if covered>1{result.invalid_addresses.push(address.span);}
            else{result.addresses.push(address.span);}
        }
        result
    }
}
struct LineCandidates<'a>{
    index:usize,
    line:RecordSlice<'a>,
    raw_address:Option<usize>,
    address:Option<usize>,
    explicit_name:Option<(usize,usize)>,
    label_only:bool,
    near_delivery:bool,
    after_label:bool,
    zone:SourceZone,
    explicit_zone:Option<SourceZone>,
    sender_heading:Option<SenderHeading>,
    sender_name:Option<(usize,usize)>,
    sender_name_label:Option<(usize,usize)>,
    sender_fields:Vec<SenderFieldCandidate>,
    common_hint:bool,
    names:Vec<NameProposal>,
    contact_spans:Vec<(usize,usize)>,
    contacts:Vec<ContactCandidate>,
    quantities:Vec<quantity::Quantity>,
    address_candidates:Vec<TextCandidate>,
    field_constraints:RecordFieldConstraints,
    note:Option<TextCandidate>,
    dispatch:bool,
    address_detail:bool,
    detail_span:Option<(usize,usize)>,
    ignored:bool,
    labelled_postcode:bool,
    postal_span:Option<(usize,usize)>,
    product_slices:HashMap<Option<(usize,usize)>,ProductSlice<'a>>,
    model_before_address:bool,
}
impl LineCandidates<'_>{
    // An explicit name value is a verified source boundary, regardless
    // of its lexical shape. Discovery still retains overlapping lexical
    // hypotheses; only independent fields can claim a separate value.
    fn independent_of_explicit_name(&self,span:(usize,usize))->bool{
        !self.explicit_name.is_some_and(|name|FieldTypeCandidate::overlaps(name,span))
    }
    fn independent_addresses(&self)->impl Iterator<Item=&TextCandidate>+'_{
        self.address_candidates.iter().filter(|c|self.independent_of_explicit_name(c.span))
    }
}
// Absolute half-open byte span. UTF-16, line and paragraph are derived
// from the same SourceGeometry, not a second representation of the text.
#[derive(Clone,Copy,Debug,PartialEq,Eq,PartialOrd,Ord,Hash)]
struct DocumentSpan{
    start:usize,
    end:usize,
}
impl DocumentSpan{
    fn in_record(line:&RecordSlice<'_>,(a,b):(usize,usize))->Self{
        assert!(a<=b&&line.text.get(a..b).is_some(),"invalid candidate source span");
        Self{start:line.start+a,end:line.start+b}
    }
    fn text<'a>(self,raw:&'a str)->&'a str{
        &raw[self.start..self.end]
    }
}
#[derive(Clone,Copy,Debug,PartialEq,Eq,PartialOrd,Ord,Hash)]
struct DocumentOccurrence<'s>{
    span:DocumentSpan,
    kind:&'static str,
    // A product can have multiple competing identities at one position.
    product:Option<&'s str>,
    alias:Option<&'s str>,
}
// Own record hypotheses, competing partitions and the positional
// candidate index together. Features and selection share this discovery
// result; neither needs a second source parser.
struct DocumentCandidates<'a,'s>{
    rows:Vec<LineCandidates<'a>>,
    partitions:Vec<Vec<RecordPartition>>,
    boundary_lines:HashSet<usize>,
    occurrences:Vec<DocumentOccurrence<'s>>,
    incomplete:bool,
    source_relations:std::sync::OnceLock<DocumentRelationEvaluation>,
}
impl<'a,'s> DocumentCandidates<'a,'s>{
    fn new(geometry:&SourceGeometry<'a>,rows:Vec<LineCandidates<'a>>,
        partitions:Vec<Vec<RecordPartition>>,search:&ProductSearch<'a,'s>)->Self{
        let mut occurrences=BTreeSet::new();
        for row in &rows{
            let mut add=|kind,span|{
                occurrences.insert(DocumentOccurrence{
                    span:DocumentSpan::in_record(&row.line,span),kind,
                    product:None,alias:None});
            };
            for name in &row.names{add("name",name.span);}
            for contact in &row.contacts{add(contact.kind,contact.span);}
            // Retain lexical contacts even if normalization rejected them.
            for &span in &row.contact_spans{add("contact_lexical",span);}
            for q in &row.quantities{add("quantity",(q.start,q.end));}
            for address in &row.address_candidates{add("address",address.span);}
            if let Some(note)=row.note.as_ref().filter(|n|!n.value.is_empty()&&n.span.0<n.span.1){add("note",note.span);}
            let trim=row.line.text.trim();
            let begin=row.line.text.len()-row.line.text.trim_start().len();
            let end=begin+trim.len();
            if begin<end{
                add("record_boundary",(begin,end));
                let zone=match row.zone{
                    SourceZone::Sender=>Some("sender_zone"),
                    SourceZone::Recipient=>Some("recipient_zone"),
                    SourceZone::Common=>Some("common_zone"),
                    SourceZone::Unspecified=>None,
                };
                if let Some(zone)=zone{add(zone,(begin,end));}
                if row.ignored{add("excluded",(begin,end));}
            }
            if row.dispatch{add("dispatch",(begin,begin+trim.len()));}
            if let Some(span)=row.detail_span{add("address_detail",span);}
            if row.labelled_postcode{add("postcode",(begin,begin+trim.len()));}
            if let Some(span)=row.postal_span{add("postcode",span); }
            for slice in row.product_slices.values(){
                for q in slice.quantities.iter().chain(&slice.explicit_quantities)
                    .chain(slice.table_quantities.iter().map(|t|&t.quantity)){
                    add("quantity",(slice.offset+q.start,slice.offset+q.end));
                }
                for &(a,b) in &slice.contact_spans{
                    add("contact_lexical",(slice.offset+a,slice.offset+b));
                }
            }
        }
        for &(start,end) in &search.source_ranges{
            let source=&geometry.raw[start..end];
            if let Some(probe)=search.probes.get(source){
                model::visit_occurrences(&probe.hypotheses,|kind,product,alias,(a,b)|{
                    assert!(a<=b&&source.get(a..b).is_some(),"invalid model occurrence");
                    occurrences.insert(DocumentOccurrence{
                        span:DocumentSpan{start:start+a,end:start+b},kind,
                        product:Some(product),alias});
                });
                model::visit_lexical_occurrences(&probe.hypotheses,|kind,(a,b)|{
                    assert!(a<=b&&source.get(a..b).is_some());
                    occurrences.insert(DocumentOccurrence{span:DocumentSpan{start:start+a,end:start+b},
                        kind,product:None,alias:None});
                });
            }
        }
        // The ordinary same-span name/product competition consumes this
        // same probe. Retain only missing type rivals, not another SKU
        // or ownership anchor. Existing positioned identity suffices.
        for row in &rows{
            for name in &row.names{
                if !matches!(name.requirement,NameRequirement::NotProduct){continue;}
                let span=DocumentSpan::in_record(&row.line,name.span);
                let first=DocumentOccurrence{span,kind:"",product:None,alias:None};
                if occurrences.range(first..).take_while(|c|c.span==span).any(|c|
                    observations::source_type_kind(c.kind)==Some("product")){continue;}
                // A positioned product occurrence already supplies this
                // role. Only a missing rival needs the shared signal.
                let text=&row.line.text[name.span.0..name.span.1];
                let Some(probe)=search.probes.get(text)else{continue;};
                if !probe.type_signal(text){continue;}
                occurrences.insert(DocumentOccurrence{span,kind:"product_type",product:None,alias:None});
            }
        }
        let covered=occurrences.iter().filter(|c|!matches!(c.kind,
            "record_boundary"|"sender_zone"|"recipient_zone"|"common_zone"))
            .map(|c|c.span).collect::<Vec<_>>();
        let mut i=0;
        for line in geometry.content_lines(){
            let mut cursor=line.start;
            let end=line.start+line.text.len();
            while i<covered.len()&&covered[i].end<=cursor{i+=1;}
            let mut j=i;
            while j<covered.len()&&covered[j].start<end{
                let span=covered[j];
                if span.start>cursor{add_unknown(geometry.raw,cursor,span.start.min(end),&mut occurrences);}
                cursor=cursor.max(span.end.min(end));
                j+=1;
            }
            if cursor<end{add_unknown(geometry.raw,cursor,end,&mut occurrences);}
            i=j;
        }
        let boundary_lines=partitions.iter().filter(|g|g.len()>1)
            .map(|g|rows[g[0].rows[0]].line.number).collect();
        Self{rows,partitions,boundary_lines,occurrences:occurrences.into_iter().collect(),incomplete:search.truncated,
            source_relations:std::sync::OnceLock::new()}
    }
    // Choose a complete record partition after discovery from the same
    // row pool that supplied the common features. Do not emit overlapping
    // alternatives as independent orders.
    #[cfg(test)]
    fn selected_rows(&self,search:&ProductSearch<'a,'s>)->Vec<SelectedRecord<'_,'a>>{
        let geometry=SourceGeometry::new(search.source.expect("document source"));
        let shared=features::DocumentFeatures::build(&geometry,self);
        self.evaluate_rows(search,shared.as_ref())
    }
    fn evaluate_rows(&self,search:&ProductSearch<'a,'s>,
        shared:Option<&features::DocumentFeatures<'_,'_,'_>>)->Vec<SelectedRecord<'_,'a>>{
        self.evaluate_row_partition(search,shared,&[])
    }
    fn evaluate_row_partition(&self,search:&ProductSearch<'a,'s>,
        shared:Option<&features::DocumentFeatures<'_,'_,'_>>,alternatives_requested:&[(usize,usize)])
        ->Vec<SelectedRecord<'_,'a>>{
        self.evaluate_row_partition_reusing(search,shared,alternatives_requested,None)
    }
    fn evaluate_row_partition_reusing<'d>(&'d self,search:&ProductSearch<'a,'s>,
        shared:Option<&features::DocumentFeatures<'_,'_,'_>>,alternatives_requested:&[(usize,usize)],
        baseline:Option<&[SelectedRecord<'d,'a>]>)->Vec<SelectedRecord<'d,'a>>{
        // With no possible sender heading, the inherited sender state
        // is always false. Unchanged groups can reuse their evaluated
        // records exactly; a view with sender transitions still uses
        // the same sequential evaluator.
        let reusable=baseline.filter(|_|!self.rows.iter().any(|r|
            r.explicit_zone==Some(SourceZone::Sender)));
        let mut selected=Vec::new();
        let mut sender_active=Some(false);
        for (group_index,group) in self.partitions.iter().enumerate(){
            if let Some(rows)=reusable{
                if !alternatives_requested.iter().any(|&(g,_)|g==group_index){
                    let line=self.rows[group[0].rows[0]].line.number;
                    let a=rows.partition_point(|r|r.row.line.number<line);
                    let b=rows.partition_point(|r|r.row.line.number<=line);
                    selected.extend_from_slice(&rows[a..b]);
                    continue;
                }
            }
            // A boundary alternative is not a priority tier. Verify each
            // record against the same collected source evidence, without
            // requiring optional delivery fields or a unique SKU identity.
            let whole=&self.rows[group[0].rows[0]];
            let supported=|r:&LineCandidates<'_>|{
                if r.ignored||r.note.is_some()||r.dispatch{return false;}
                match r.explicit_zone{
                    Some(SourceZone::Recipient)=>r.explicit_name.is_some(),
                    Some(SourceZone::Sender|SourceZone::Common)=>r.line.text
                        .split_once([':', '：']).is_some_and(|(_,v)|!v.trim().is_empty()),
                    _=>r.quantities.len()==1
                        &&search.probes.get(r.line.text).is_some_and(|p|
                            model::isolated_model_prefix(r.line.text,r.quantities[0].start,&p.hypotheses)),
                }
            };
            // Use the common positional feature index to compare actual
            // independent boundary relations, not the number of fragments.
            // Partial alternatives compete too; completeness limits only
            // confirmation. No new weights or arbitrary probability.
            let span=|i:usize|{
                let line=&self.rows[i].line;
                let start=line.start+line.text.len()-line.text.trim_start().len();
                DocumentSpan{start,end:start+line.text.trim().len()}
            };
            let indexed=|s:DocumentSpan|shared.map_or_else(
                ||self.contains_span("record_boundary",s),|f|{
                    let at=f.slots.partition_point(|slot|slot.span.start<s.start);
                    f.slots.get(at).is_some_and(|slot|slot.span.start==s.start&&
                        f.occurrences[slot.candidates.clone()].iter()
                            .any(|c|c.kind=="record_boundary"&&c.span==s))
                });
            // An absent probe is unknown evidence, not evidence that a
            // proposed boundary cannot exist. Explicit fields need no SKU
            // search to establish their lexical identity.
            let missing_probe=|r:&LineCandidates<'_>|{
                r.explicit_zone.is_none()&&!r.ignored&&r.note.is_none()&&!r.dispatch
                    &&!r.labelled_postcode
                    &&(!search.probes.contains_key(r.line.text)
                        ||r.names.iter().any(|n|n.probe(r.line.text)
                            .is_some_and(|p|!search.probes.contains_key(p)))
                        ||r.product_slices.values().any(|s|
                            !search.probes.contains_key(s.text)||!search.probes.contains_key(s.matching)))
            };
            let product_partition_hypothesis=|partition:&RecordPartition|{
                partition.rows.len()>1&&partition.rows.iter().any(|&i|supported(&self.rows[i]))&&
                    partition.rows.iter().all(|&i|{
                        let row=&self.rows[i];
                        row.explicit_zone.is_none()&&!row.ignored&&row.note.is_none()&&!row.dispatch&&
                            row.raw_address.is_none()&&row.contacts.is_empty()&&row.quantities.len()==1&&
                            row.quantities[0].start>0&&
                            matches!(row.line.text[row.quantities[0].end..].trim(),""|"구성")
                    })
            };
            let explicit_product_partition=|partition:&RecordPartition|{
                product_partition_hypothesis(partition)&&partition.rows.windows(2).all(|pair|{
                        let (a,b)=(span(pair[0]),span(pair[1]));
                        a.end<=b.start&&search.source.and_then(|raw|raw.get(a.end..b.start))
                            .is_some_and(|gap|matches!(gap.trim(),"/"|";"|"；"))
                    })
            };
            // Explicitly separated continuation and independent orders
            // describe distinct roles. A detail is not a new destination.
            let explicit_detail_partition=|partition:&RecordPartition|{
                partition.rows.len()>1&&self.rows[partition.rows[0]].address_detail&&
                    partition.rows[1..].iter().all(|&i|{
                        let r=&self.rows[i];
                        supported(r)&&r.explicit_zone.is_none()&&r.raw_address.is_none()
                            &&r.contacts.is_empty()&&!r.address_detail&&!r.common_hint
                    })&&partition.rows.windows(2).all(|pair|{
                        let (a,b)=(span(pair[0]),span(pair[1]));
                        a.end<=b.start&&search.source.and_then(|raw|raw.get(a.end..b.start))
                            .is_some_and(|gap|matches!(gap.trim(),"/"|";"|"；"))
                    })
            };
            // A directory observation supports an independently written
            // address extent, never the owner. Require the existing address
            // candidate to cover that base, and a supported separate suffix.
            let official_address=|r:&LineCandidates<'_>|{
                !r.ignored&&r.note.is_none()&&!r.dispatch&&
                !matches!(r.explicit_zone,Some(SourceZone::Sender|SourceZone::Common))&&
                r.field_constraints.official_bases.iter().any(|s|
                    r.independent_addresses().any(|c|c.span.0<=s.0&&s.1<=c.span.1))
            };
            let official_boundary=|left:&LineCandidates<'_>,right:&LineCandidates<'_>|{
                sender_active==Some(false)&&official_address(left)&&
                    (official_address(right)||
                     (right.explicit_zone.is_none()&&right.raw_address.is_none()
                        &&right.contacts.is_empty()&&!right.address_detail&&supported(right)))
            };
            let whole_has_independent_tail=std::cell::OnceCell::new();
            let lexical_destination_boundary=|left:&LineCandidates<'_>,right:&LineCandidates<'_>|{
                let bounded=|r:&LineCandidates<'_>|!r.ignored&&r.note.is_none()&&!r.dispatch
                    &&!matches!(r.explicit_zone,Some(SourceZone::Sender|SourceZone::Common))
                    &&r.independent_addresses().any(|c|
                        r.field_constraints.addresses.contains(&c.span)&&address_number(&c.value).is_some());
                sender_active==Some(false)&&bounded(left)&&bounded(right)
                    &&*whole_has_independent_tail.get_or_init(||whole.address_candidates.iter().any(|c|
                        whole.field_constraints.invalid_addresses.contains(&c.span)
                        &&independent_address_tail(&c.value).is_some()))
            };
            let lexical_detail_boundary=|left:&LineCandidates<'_>,right:&LineCandidates<'_>|{
                sender_active==Some(false)&&left.raw_address.is_some()
                    &&!left.ignored&&left.note.is_none()&&!left.dispatch
                    &&!matches!(left.explicit_zone,Some(SourceZone::Sender|SourceZone::Common))
                    &&left.independent_addresses().any(|c|{
                        left.line.text[c.span.1..].trim().is_empty()
                            &&address_number(&c.value).is_some_and(|(_,number)|
                                number.get(2).is_some_and(|m|detail_unit_text(&c.value[m.end()..])))
                    })
                    &&right.explicit_zone.is_none()&&right.raw_address.is_none()
                    &&right.contacts.is_empty()&&!right.address_detail&&supported(right)
            };
            let mut alternatives=Vec::new();
            if !whole.ignored&&whole.note.is_none()&&!whole.dispatch{
                for partition in group.iter().skip(1){
                    let explicit_clauses=explicit_product_partition(partition)||explicit_detail_partition(partition);
                    let evidence=partition.rows.windows(2).filter_map(|pair|{
                        let (a,b)=(span(pair[0]),span(pair[1]));
                        (a.end<=b.start&&indexed(a)&&indexed(b)&&
                            (explicit_clauses||
                                official_boundary(&self.rows[pair[0]],&self.rows[pair[1]])||
                                lexical_destination_boundary(&self.rows[pair[0]],&self.rows[pair[1]])||
                                lexical_detail_boundary(&self.rows[pair[0]],&self.rows[pair[1]])||
                                supported(&self.rows[pair[0]])&&supported(&self.rows[pair[1]])))
                            .then_some((a,b))
                    }).collect::<BTreeSet<_>>();
                    alternatives.push((partition,evidence));
                }
            }
            // Only strict containment of independently supported relations
            // establishes dominance. Incomparable evidence is not settled
            // by more fragments or candidate insertion order.
            let maximal=alternatives.iter().filter(|(_,evidence)|
                !alternatives.iter().any(|(_,other)|evidence!=other&&evidence.is_subset(other)))
                .collect::<Vec<_>>();
            let mut best=&group[0];
            let mut ambiguous=false;
            if let Some((partition,evidence))=maximal.first().copied(){
                let extent=|p:&RecordPartition|p.rows.iter().map(|&i|span(i)).collect::<Vec<_>>();
                if !evidence.is_empty(){
                    ambiguous=evidence.len()!=partition.rows.len().saturating_sub(1)||
                        maximal.iter().any(|(other,_)|extent(other)!=extent(partition));
                    if !ambiguous{best=partition;}
                }
                // A complete explicitly labelled partition can still be
                // verified independently. Otherwise missing evidence in
                // a competing partition prevents automatic confirmation.
                if self.incomplete&&group.iter().flat_map(|p|&p.rows)
                    .any(|&i|missing_probe(&self.rows[i]))&&
                    !(best.rows.len()>1&&best.rows.iter().all(|&i|self.rows[i].explicit_zone.is_some())){
                    ambiguous=true;
                }
            }
            // The local partition is a hypothesis. A complete candidate
            // from the immutable record pool may enter the same downstream
            // evaluator. Sender/common/memo boundaries and incomplete
            // discovery are not overridden by a recipient hypothesis.
            let mut forced_hypothesis=false;
            if let Some(&(_,p))=alternatives_requested.iter().find(|(g,_)|*g==group_index){
                if let Some(candidate)=group.get(p){
                    if !self.incomplete&&!whole.ignored&&whole.note.is_none()&&!whole.dispatch&&
                        group.iter().flat_map(|p|&p.rows).all(|&i|
                            !matches!(self.rows[i].explicit_zone,Some(SourceZone::Sender|SourceZone::Common)))&&
                        candidate.rows.iter().all(|&i|!missing_probe(&self.rows[i])){
                        best=candidate;
                        ambiguous=false;
                        forced_hypothesis=true;
                    }
                }
            }
            if ambiguous{
                selected.push(SelectedRecord{row:whole,zone:SourceZone::Unspecified,unresolved:true,product_clause:false});
                // Rejected alternatives must not change the active zone.
                // If a competing heading could change it, subsequent
                // unlabelled rows cannot inherit a confirmed zone.
                if group.iter().flat_map(|p|&p.rows).any(|&i|
                    match self.rows[i].explicit_zone{
                        Some(SourceZone::Sender)=>sender_active!=Some(true),
                        Some(SourceZone::Recipient)=>sender_active!=Some(false),
                        _=>false,
                    }){sender_active=None;}
                continue;
            }
            // A quantity-ending partition is a candidate item layout,
            // even without punctuation. Do not let a missing catalog
            // identity suppress its sibling's downstream evaluation.
            // This is only the alternative view; it must still win on
            // actual delivery/item relations against the original view.
            let product_clause=explicit_product_partition(best)||
                forced_hypothesis&&(product_partition_hypothesis(best)||best.configuration_layout);
            for &i in &best.rows{
                let row=&self.rows[i];
                if row.explicit_zone==Some(SourceZone::Sender){sender_active=Some(true);}
                else if row.explicit_zone==Some(SourceZone::Recipient){sender_active=Some(false);}
                let unresolved=row.explicit_zone.is_none()&&
                    (sender_active.is_none()||(self.incomplete&&missing_probe(row)));
                let zone=row.explicit_zone.unwrap_or_else(||{
                    if sender_active==Some(true){SourceZone::Sender}
                    else if row.common_hint{SourceZone::Common}
                    else{SourceZone::Unspecified}
                });
                selected.push(SelectedRecord{row,zone,unresolved,product_clause});
            }
        }
        selected
    }
    fn complete_occurrences(&self)->Option<&[DocumentOccurrence<'s>]>{
        (!self.incomplete).then_some(self.occurrences.as_slice())
    }
    fn contains_span(&self,kind:&str,span:DocumentSpan)->bool{
        // Occurrences are sorted by absolute span, then family/identity.
        let first=self.occurrences.partition_point(|c|c.span<span);
        self.occurrences[first..].iter().take_while(|c|c.span==span)
            .any(|c|c.kind==kind)
    }
}
fn add_unknown<'s>(raw:&str,start:usize,end:usize,out:&mut BTreeSet<DocumentOccurrence<'s>>){
    if let Some((a,b))=trim_span(raw,start,end){
        if raw[a..b].chars().any(char::is_alphanumeric){
            out.insert(DocumentOccurrence{span:DocumentSpan{start:a,end:b},kind:"unknown",product:None,alias:None});
        }
    }
}
// A content row can contain multiple logical records. Reduce their
// lexical signals by physical line before computing adjacency. A record
// on the same physical line is never its preceding/following content line.
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
struct PhysicalLineSignals{
    address:bool,
    contact:bool,
    label_only:bool,
}
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
struct PhysicalLineContext{
    near_delivery:bool,
    after_label:bool,
}
fn physical_line_contexts<'r,'a:'r>(geometry:&SourceGeometry<'_>,rows:impl IntoIterator<Item=&'r LineCandidates<'a>>)
    ->Vec<PhysicalLineContext>{
    let mut signals=vec![PhysicalLineSignals::default();geometry.lines.len()];
    for row in rows{
        let line=&geometry.lines[row.line.number];
        let signal=&mut signals[line.number];
        signal.address|=row.raw_address.is_some();
        signal.contact|=!row.contact_spans.is_empty();
        // A label-only fragment is not a label-only physical line.
        signal.label_only|=row.label_only&&row.line.start==line.start
            &&row.line.text.len()==line.text.len();
    }
    let content=geometry.content_lines().map(|line|line.number).collect::<Vec<_>>();
    let mut contexts=vec![PhysicalLineContext::default();geometry.lines.len()];
    for (rank,&number) in content.iter().enumerate(){
        let previous=rank.checked_sub(1).map(|i|content[i]);
        let next=content.get(rank+1).copied();
        let paragraph=geometry.lines[number].paragraph;
        // Adjacent content supplies a candidate hypothesis across blank
        // physical rows. Actual line/character distance remains a score.
        let near_delivery=next.is_some_and(|n|signals[n].address||signals[n].contact)
            ||(previous.is_some_and(|p|signals[p].contact)
                &&next.is_none_or(|n|geometry.lines[n].paragraph!=paragraph));
        contexts[number]=PhysicalLineContext{near_delivery,
            after_label:previous.is_some_and(|p|signals[p].label_only)};
    }
    contexts
}
// All physical lines and their hypotheses survive discovery. Explicit
// field and inherited-zone candidates are evidence, not final ownership.
// A directory base can support a boundary proposal, not a recipient or
// SKU choice. Reuse the existing immutable record competition and cached
// catalog hypotheses. Do not split inside a base or trim an unknown detail.
// A bare facility/department name is only a candidate in an address
// context; it may still be a consignee or catalogue identity.
fn detail_named_text(text:&str)->bool{
    static NAMED:std::sync::OnceLock<Regex>=std::sync::OnceLock::new();
    NAMED.get_or_init(||Regex::new(r"^[가-힣A-Za-z0-9\x{00B7}.\-]+(?:빌딩|아파트|타워|센터|건물|실|팀|부서)$")
        .expect("named detail hypothesis")).is_match(text.trim())
}
fn explicit_detail_span(text:&str)->Option<(usize,usize)>{
    static LABEL:std::sync::OnceLock<Regex>=std::sync::OnceLock::new();
    let prefix=LABEL.get_or_init(||Regex::new(r"^\s*상세\s*주소\s*[:：]\s*").expect("detail label")).find(text)?;
    trim_span(text,prefix.end(),text.len())
}
// Do not treat a clearly written second numbered address as a detail.
// Parenthesized alternate lot addresses and arbitrary intervening text
// are deliberately not accepted as independent destination evidence.
fn independent_address_tail(value:&str)->Option<usize>{
    let (_,number)=address_number(value)?;
    independent_address_tail_after_number(value,number.get(2)?.end())
}
fn independent_address_tail_after_number(value:&str,end:usize)->Option<usize>{
    let tail=&value[end..];
    let second=end+address_begin(tail)?;
    if !value[..second].chars().next_back().is_some_and(char::is_whitespace){return None;}
    let gap=&value[end..second];
    if !gap.trim().is_empty()&&!detail_unit_text(gap){return None;}
    address_number(&value[second..])?;
    Some(second)
}
fn official_record_cut<'a>(line:&RecordSlice<'a>,quantities:&[quantity::Quantity],
    search:&mut ProductSearch<'a,'_>)->Option<usize>{
    let text=line.text;
    let from=search.official_addresses.partition_point(|s|s.start<line.start);
    let to=from+search.official_addresses[from..].partition_point(|s|s.start<line.start+text.len());
    let bases=&search.official_addresses[from..to];
    if bases.iter().any(|s|s.end>line.start+text.len()){return None;}
    if let [left,right]=bases{
        // A second verified base can follow whitespace or a bounded
        // unit suffix. Other intervening roles remain unresolved.
        let a=left.end-line.start;
        let b=right.start-line.start;
        return (a<b&&text[..b].chars().next_back().is_some_and(char::is_whitespace)
            &&(text[a..b].chars().all(char::is_whitespace)||detail_unit_text(&text[a..b]))).then_some(b);
    }
    let (end,lexical)=match bases{
        [base]=>(base.end-line.start,false),
        []=>{
            let at=address_begin(text)?;
            let (_,number)=address_number(&text[at..])?;
            let number_end=number.get(2)?.end();
            if let Some(second)=independent_address_tail_after_number(&text[at..],number_end){
                return Some(at+second);
            }
            if quantities.is_empty(){return None;}
            // No directory observation: only an independently written
            // address number plus a bounded detail suffix may support
            // this additional item-partition proposal.
            (at+number_end,true)
        }
        _=>return None,
    };
    let mut after=quantities.iter().filter(|q|q.start>=end);
    let q=after.next()?;
    if after.next().is_some()||!text[q.end..].trim().is_empty(){return None;}
    search.prepare(text);
    let mut starts=BTreeSet::new();
    model::visit_occurrences(&search.probes.get(text)?.hypotheses,|kind,_,_,(a,b)|{
        if matches!(kind,"registered"|"alias")&&end<=a&&b<=q.start
            &&text[..a].chars().next_back().is_some_and(char::is_whitespace)
            &&!text[b..].chars().next().is_some_and(|c|matches!(c,'동'|'층'|'호')){
            starts.insert(a);
        }
    });
    // An ambiguous identity start is not a proven detail/product boundary.
    if starts.len()!=1{return None;}
    let cut=*starts.first()?;
    if lexical&&!detail_unit_text(&text[end..cut]){return None;}
    let suffix=&text[cut..];
    search.prepare(suffix);
    search.probes.get(suffix).is_some_and(|p|
        model::isolated_model_prefix(suffix,q.start-cut,&p.hypotheses)).then_some(cut)
}

// An unindented unit-only next line is a continuation hypothesis only
// immediately after a verified base on the preceding physical line.
fn official_unit_continuation(geometry:&SourceGeometry<'_>,line:&RecordSlice<'_>,
    observed:&[DocumentSpan])->bool{
    if observed.is_empty(){return false;}
    static UNIT:std::sync::OnceLock<Regex>=std::sync::OnceLock::new();
    let unit=UNIT.get_or_init(||Regex::new(r"^(?:[0-9]+(?:-[0-9]+)?[ \t]*(?:동|층|호)[ \t]*)+$")
        .expect("official address unit continuation"));
    if !unit.is_match(line.text.trim()){return false;}
    let Some(prev)=line.number.checked_sub(1).and_then(|i|geometry.lines.get(i))else{return false;};
    let end=prev.start+prev.text.trim_end().len();
    observed.get(observed.partition_point(|s|s.end<end))
        .is_some_and(|s|s.end==end&&s.start>=prev.start)
}

fn collect_document<'a,'s>(geometry:&SourceGeometry<'a>,phone:&Regex,label:&Regex,
    search:&mut ProductSearch<'a,'s>)->DocumentCandidates<'a,'s>{
    collect_document_view(geometry,phone,label,search,false)
}
fn collect_document_view<'a,'s>(geometry:&SourceGeometry<'a>,phone:&Regex,label:&Regex,
    search:&mut ProductSearch<'a,'s>,sender_only:bool)->DocumentCandidates<'a,'s>{
    search.source=Some(geometry.raw);
    let sender=sender_label();
    let sender_name_pattern=sender_name_label();
    static NOTE:std::sync::OnceLock<Regex>=std::sync::OnceLock::new();
    let note_label=NOTE.get_or_init(||Regex::new(
        r"^\s*\(?(?:배송\s*)?(?:메세지|메시지|요청(?:사항)?|메모)(?:\s*[:：]\s*|\s+)(.*)$"
    ).expect("note"));
    static DETAIL:std::sync::OnceLock<Regex>=std::sync::OnceLock::new();
    let detail=DETAIL.get_or_init(||Regex::new(r"\d+\s*(?:층|호)").expect("address detail"));
    let mut records=Vec::new();
    let mut seen=HashMap::new();
    let mut partitions=Vec::new();
    static FIELD_MARKER:std::sync::OnceLock<Regex>=std::sync::OnceLock::new();
    let field_marker=FIELD_MARKER.get_or_init(||Regex::new(&format!(r"(?:수취인(?:명)?|수하인(?:명)?|수령자|받(?:는|으시는)\s*(?:분|사람)|성함|이름|(?i:recipient|consignee)|{SENDER_NAME_LABEL}|{SENDER_ADDRESS_LABEL}|공통(?:상품|품목)?)\s*[:：]")).expect("zone marker"));
    // Use one physical-line pass. Reuse each discovered quantity when a
    // bare product row is split; explicit recipient records are scanned
    // only within their original slices.
    for line in geometry.content_lines(){
        let text=line.text;
        let sender_heading=sender.is_match(text.trim());
        let recipient_heading=label.find(text).is_some_and(|m|m.as_str().contains([':', '：']));
        // Discovery records local lexical hints only. Inheritance is
        // resolved exclusively by the selected partition sequence.
        let zone=if sender_heading{SourceZone::Sender}
            else if recipient_heading{SourceZone::Recipient}
            else if common_item_hint(text){SourceZone::Common}
            else{SourceZone::Unspecified};
        let quantities=search.quantities(text);
        let whole=insert_record(&mut records,&mut seen,(line.clone(),quantities.clone(),zone));
        let mut group=vec![RecordPartition{rows:vec![whole],configuration_layout:false,configuration_claims:vec![]}];
        if let Some(parts)=recipient_records(&line,label,phone){
            let ids=parts.into_iter().map(|part|{
                let qs=search.quantities(part.text);
                insert_record(&mut records,&mut seen,(part,qs,SourceZone::Recipient))
            }).collect();
            group.push(RecordPartition{rows:ids,configuration_layout:false,configuration_claims:vec![]});
        }
        if let Some(parts)=product_records(&line,&quantities){
            // Retain both the lexical split and a local configuration
            // grouping hypothesis. Collection does not choose its role.
            // Independent joins are shared; contested adjacent joins
            // remain separate local alternatives, not Cartesian combinations.
            let (grouped,claims)=if !sender_only&&zone==SourceZone::Unspecified{
                search.prepare(text);
                search.probes.get(text).map(|p|
                    configuration_record_layouts(&line,&parts,&quantities,&p.hypotheses))
                    .unwrap_or_default()
            }else{(Vec::new(),Vec::new())};
            let ids=parts.into_iter().map(|(part,qs)|
                {let local=if common_item_hint(part.text){SourceZone::Common}else{SourceZone::Unspecified};
                    insert_record(&mut records,&mut seen,(part,qs,local))}).collect();
            group.push(RecordPartition{rows:ids,configuration_layout:false,configuration_claims:claims});
            for parts in grouped{
                let ids=parts.into_iter().map(|(part,qs)|{
                    let local=if common_item_hint(part.text){SourceZone::Common}else{SourceZone::Unspecified};
                    insert_record(&mut records,&mut seen,(part,qs,local))
                }).collect();
                group.push(RecordPartition{rows:ids,configuration_layout:true,configuration_claims:vec![]});
            }
        }
        let markers=field_marker.find_iter(text).filter(|m|m.start()==0
            ||text[..m.start()].chars().next_back().is_some_and(|c|c.is_whitespace()||matches!(c,';'|'；'|'|'|'/')))
            .collect::<Vec<_>>();
        let mut field_ids=Vec::new();
        // A labelled field can follow an independent unlabelled item.
        // Retain that prefix in the same partition: discovering a label
        // must never erase preceding source or forbid the alternative.
        if let Some(first)=markers.first(){
            let prefix=text[..first.start()].trim_end_matches(|c:char|
                c.is_whitespace()||matches!(c,';'|'；'|'|'|'/'));
            if !prefix.trim().is_empty(){
                let part=record_slice(&line,0,prefix.len());
                let qs=search.quantities(part.text);
                let local=if common_item_hint(part.text){SourceZone::Common}else{SourceZone::Unspecified};
                field_ids.push(insert_record(&mut records,&mut seen,(part,qs,local)));
            }
        }
        for (i,marker) in markers.iter().enumerate(){
            let end=markers.get(i+1).map_or(text.len(),|m|m.start());
            let trimmed=text[marker.start()..end].trim_end_matches(|c:char|c.is_whitespace()||matches!(c,';'|'；'|'|'|'/'));
            let part=record_slice(&line,marker.start(),marker.start()+trimmed.len());
            let part_zone=if sender.is_match(part.text){SourceZone::Sender}
                else if label.is_match(part.text){SourceZone::Recipient}
                else{SourceZone::Common};
            let qs=search.quantities(part.text);
            field_ids.push(insert_record(&mut records,&mut seen,(part,qs,part_zone)));
        }
        // Keep complete alternatives, including unlabelled prefixes.
        // Memo/header projection and independently supported records
        // still govern whether a boundary is safe to select.
        if field_ids.len()>1
            &&!text.contains('|')&&!is_money_or_header(text)
            &&!["메모:","메모：","메시지:","메세지:","비고:","비고：","요청사항:"]
                .iter().any(|label|text.contains(label)){
            group.push(RecordPartition{rows:field_ids,configuration_layout:false,configuration_claims:vec![]});
        }
        // Explicit delimiters may describe delivery, detail or item
        // boundaries. Collect local clauses, not arbitrary combinations.
        // Labelled zones have their own already collected partitions.
        if !sender_only&&markers.is_empty()&&!text.contains('|')&&text.contains([';','；','/'])
            &&!is_money_or_header(text)&&!note_label.is_match(text)&&!dated_dispatch_instruction(text){
            static FIELD_SEPARATORS:std::sync::OnceLock<Regex>=std::sync::OnceLock::new();
            let separators=FIELD_SEPARATORS.get_or_init(||Regex::new(r"[;；]|\s/\s").expect("field separator"));
            let mut begin=0;
            let mut clauses=Vec::new();
            for (end,next) in separators.find_iter(text).map(|m|(m.start(),m.end()))
                .chain(std::iter::once((text.len(),text.len()))){
                let part=&text[begin..end];
                if part.trim().is_empty(){clauses.clear();break;}
                let start=if clauses.is_empty(){begin}else{begin+part.len()-part.trim_start().len()};
                let end=begin+part.trim_end().len();
                clauses.push((start,end));
                begin=next;
            }
            // Delimiters propose geometry, not a mandatory combination
            // of name/address/contact or quantity. Reuse the common row
            // candidate discovery below, without scanning fields here.
            if clauses.len()>1{
                let ids=clauses.into_iter().map(|(a,b)|{
                    let part=record_slice(&line,a,b);
                    let qs=search.quantities(part.text);
                    let local=if common_item_hint(part.text){SourceZone::Common}else{SourceZone::Unspecified};
                    insert_record(&mut records,&mut seen,(part,qs,local))
                }).collect::<Vec<_>>();
                if !group.iter().any(|p|p.rows==ids){
                    group.push(RecordPartition{rows:ids,configuration_layout:false,configuration_claims:vec![]});
                }
            }
        }
        // Keep the whole row and all existing layouts. A bounded official
        // base/independent suffix boundary enters the same partition graph.
        if !sender_only&&matches!(zone,SourceZone::Unspecified|SourceZone::Recipient)
            &&markers.len()<=1&&!text.contains(['|',';','；','/'])
            &&!is_money_or_header(text)&&!note_label.is_match(text)&&!dated_dispatch_instruction(text){
            if let Some(cut)=official_record_cut(&line,&quantities,search){
                if let (Some((a,b)),Some((c,d)))=(trim_span(text,0,cut),trim_span(text,cut,text.len())){
                    let left=record_slice(&line,a,b);
                    let right=record_slice(&line,c,d);
                    let lq=search.quantities(left.text);
                    let rq=search.quantities(right.text);
                    let ids=vec![insert_record(&mut records,&mut seen,(left,lq,zone)),
                        insert_record(&mut records,&mut seen,(right,rq,SourceZone::Unspecified))];
                    if !group.iter().any(|p|p.rows==ids){
                        group.push(RecordPartition{rows:ids,configuration_layout:false,configuration_claims:vec![]});
                    }
                }
            }
        }
        partitions.push(group);
        if quantities.len()>1&&!text.contains('|'){
            let mut begin=0;
            for qty in &quantities{
                let prefix=&text[begin..qty.start];
                let boundary=prefix.rfind([';','；','/']).map_or(begin,|at|begin+at+prefix[at..].chars().next().unwrap().len_utf8());
                let tail=&text[boundary..qty.start];
                let at=boundary+tail.len()-tail.trim_start().len();
                if at<qty.start{
                    let part=record_slice(&line,at,qty.end);
                    search.prepare(part.text);
                    if search.probes.get(part.text).is_some_and(|p|{
                        let mut found=false;
                        model::visit_occurrences(&p.hypotheses,|_,_,_,_|found=true);
                        found
                    }){
                        let local=if common_item_hint(part.text){SourceZone::Common}else{SourceZone::Unspecified};
                        insert_record(&mut records,&mut seen,(part,vec![quantity::Quantity{value:qty.value,start:qty.start-at,end:qty.end-at}],local));
                    }
                }
                begin=qty.end;
            }
        }
    }
    let mut rows=records.into_iter().enumerate().map(|(index,(line,quantities,zone))|{
        let explicit_name=explicit_recipient_span(line.text,label,phone);
        let raw_address=address_begin(line.text);
        let address=if let Some((_,end))=explicit_name{
            address_begin(&line.text[end..]).map(|a|end+a)
        }else{raw_address};
        let mut contact_spans=Vec::new();
        let mut contacts=Vec::new();
        for c in phone.captures_iter(line.text){
            let full=c.get(0).expect("phone match");
            contact_spans.push((full.start(),full.end()));
            if (full.start()>0&&line.text[..full.start()].chars().next_back().is_some_and(|v|v.is_ascii_digit()))
                ||line.text[full.end()..].chars().next().is_some_and(|v|v.is_ascii_digit()){continue;}
            contacts.push(ContactCandidate{span:(full.start(),full.end()),
                kind:if c[1].starts_with("01"){"mobile"}else{"phone"},
                value:format!("{}-{}-{}",&c[1],&c[2],&c[3])});
        }
        let text=line.text.trim();
        let sender_heading=sender_heading(line.text);
        let sender_name_label=sender_name_pattern.find(line.text).map(|m|(m.start(),m.end()));
        let sender_name=sender_name_label.and_then(|_|explicit_recipient_span(line.text,sender_name_pattern,phone));
        let explicit_zone=if sender_heading.is_some(){Some(SourceZone::Sender)}
            else if label.find(line.text).is_some_and(|m|m.as_str().contains([':', '：'])){Some(SourceZone::Recipient)}
            else if field_marker.find(text).is_some_and(|m|m.start()==0&&m.as_str().starts_with("공통")){Some(SourceZone::Common)}
            else{None};
        let common_hint=common_item_hint(text);
        let label_only=label.find(line.text).is_some_and(|m|line.text[m.end()..].trim().is_empty());
        let address_candidates=collect_address_candidates(line.text,raw_address,address,phone);
        let note=note_label.captures(line.text).and_then(|c|c.get(1)).map(|v|{
            let value=if text.starts_with('('){v.as_str().trim_end_matches(')').trim()}
                else{v.as_str().trim()};
            TextCandidate{span:(v.start(),v.end()),value:value.to_owned()}
        });
        let dispatch=dated_dispatch_instruction(text);
        let legacy_detail=raw_address.is_none()&&contact_spans.is_empty()
            &&((line.text.starts_with("  ")&&!weak_recipient_hint(text)&&detail.is_match(text))
                ||official_unit_continuation(geometry,&line,&search.official_addresses));
        // Do not change sender discovery: the expanded continuation
        // vocabulary is only offered after the sender projection.
        let detail_span=if !sender_only&&contact_spans.is_empty()&&explicit_name.is_none()
            &&explicit_zone.is_none()&&!common_hint&&!text.contains([';','；','/','|']){
            explicit_detail_span(line.text).filter(|&(a,b)|address_number(&line.text[a..b]).is_none())
                .or_else(||(raw_address.is_none()&&(detail_unit_text(text)||detail_named_text(text)))
                    .then(||trim_span(line.text,0,line.text.len())).flatten())
        }else{None};
        let detail_span=detail_span.or_else(||legacy_detail.then(||trim_span(line.text,0,line.text.len())).flatten());
        // Preserve the old sender/preliminary address flag until the
        // physical recipient-detail context has been established.
        let address_detail=legacy_detail;
        let ignored=is_money_or_header(text);
        let labelled_postcode=postcode::labelled_line(text).is_some();
        let postal_span=address_postcode_span(line.text,address);
        let mut row=LineCandidates{index,line,raw_address,address,explicit_name,label_only,near_delivery:false,
            after_label:false,zone,explicit_zone,sender_heading,sender_name,sender_name_label,
            sender_fields:vec![],common_hint,names:vec![],contact_spans,contacts,quantities,
            address_candidates,field_constraints:RecordFieldConstraints::default(),
            note,dispatch,address_detail,detail_span,ignored,labelled_postcode,postal_span,
            product_slices:HashMap::new(),model_before_address:false};
        row.field_constraints=RecordFieldConstraints::collect(&row);
        merge_official_address_candidates(&mut row,&search.official_addresses,!sender_only);
        if !sender_only{
            // The legacy whole-tail hypothesis is not an address when
            // it contains two independently written numbered bases.
            // Keep the original envelope for ordinary document review.
            let candidates=&row.address_candidates;
            let fields=&mut row.field_constraints;
            fields.addresses.retain(|&span|{
                let multiple=candidates.iter().find(|c|c.span==span)
                    .is_some_and(|c|independent_address_tail(&c.value).is_some());
                if multiple{fields.invalid_addresses.push(span);}
                !multiple
            });
        }
        row
    }).collect::<Vec<_>>();
    if !sender_only{
        // A unit-looking SKU outside any address context must not
        // introduce a new delivery role. Derive potential adjacency
        // from the already collected record candidates, not a new scan.
        let mut base_end=vec![usize::MAX;geometry.lines.len()];
        let mut unit_rows=vec![false;geometry.lines.len()];
        for row in &rows{
            if row.ignored||row.note.is_some()||row.dispatch||row.common_hint
                ||matches!(row.explicit_zone,Some(SourceZone::Sender|SourceZone::Common)){continue;}
            let n=row.line.number;
            for &(_,end) in row.field_constraints.addresses.iter().chain(&row.field_constraints.official_addresses){
                base_end[n]=base_end[n].min(row.line.start+end);
            }
            unit_rows[n]|=row.detail_span.is_some();
        }
        let mut preceding=vec![false;geometry.lines.len()];
        let mut chain=false;
        for (n,line) in geometry.lines.iter().enumerate(){
            preceding[n]=n>0&&chain&&geometry.lines[n-1].paragraph==line.paragraph;
            chain=!line.text.trim().is_empty()&&(base_end[n]!=usize::MAX||preceding[n]&&unit_rows[n]);
        }
        for row in &mut rows{
            if !row.address_detail{
                let n=row.line.number;
                row.detail_span=row.detail_span.filter(|&(a,b)|
                    row.field_constraints.official_bases.is_empty()&&
                    (explicit_detail_span(row.line.text)==Some((a,b))||preceding[n]||base_end[n]<=row.line.start+a));
            }
            row.address_detail=row.detail_span.is_some();
        }
    }
    let contexts=physical_line_contexts(geometry,&rows);
    for row in &mut rows{
        let line=&row.line;
        let PhysicalLineContext{near_delivery,after_label}=contexts[line.number];
        let text=line.text;
        let alternatives=recipient_proposals(text,row.address,row.contact_spans.first().map(|s|s.0),near_delivery,search);
        // Explicit labels are an evidence tier, not a truncated candidate list.
        let mut names=if let Some(span)=row.explicit_name.or_else(||sender_only.then_some(row.sender_name).flatten()){
            vec![NameProposal{span,requirement:NameRequirement::Structural}]
        }else if after_label&&row.address.is_none()&&row.contact_spans.is_empty()&&!other_recipient_field(text.trim()){
            trim_span(text,0,text.len()).into_iter().map(|span|NameProposal{span,requirement:NameRequirement::Structural}).collect()
        }else{
            alternatives.clone()
        };
        for proposal in alternatives{
            if !names.iter().any(|p|p.span==proposal.span&&p.requirement==proposal.requirement){
                names.push(proposal);
            }
        }
        // Always retain full-record catalog hypotheses, even in sender,
        // note, header, postcode, dispatch and explicit-recipient rows.
        search.prepare(line.text);
        for proposal in &names{
            if let Some(probe)=proposal.probe(text){search.prepare(probe);}
        }
        row.near_delivery=near_delivery;
        row.after_label=after_label;
        if sender_only{
            // Same raw candidate discovery, no recipient composition or
            // material slicing. Final discovery uses only projected text.
            row.names=names;
            row.sender_fields=sender_context::collect_sender_field_candidates(row);
            continue;
        }
        let mut slices=HashMap::new();
        // Exclude the address-associated postal marker from the item
        // projection, while retaining the full-record catalog hypotheses.
        let product_end=row.postal_span.map(|(a,_)|a).or(row.address);
        let mut boundaries=vec![None];
        boundaries.extend(names.iter().map(|p|Some(p.span)));
        for boundary in boundaries{
            if slices.contains_key(&boundary){continue;}
            if let Some(slice)=product_slice(line,product_end,boundary,phone,search){
                slices.insert(boundary,slice);
            }
        }
        if let Some(begin)=product_end{
            let prefix=&line.text[..begin];
            let known=search.product_prefix_evidence(prefix);
            let has_quantity=!search.quantities(prefix).is_empty();
            row.model_before_address=ts_semantics::model_before_address(prefix,known,has_quantity);
        }
        row.names=names;
        row.product_slices=slices;
    }
    DocumentCandidates::new(geometry,rows,partitions,search)
}
fn is_money_or_header(text: &str) -> bool { ts_semantics::ignored_document_line(text) }
fn product_signal(text:&str,kind:&str,has_quantity:bool,category:bool)->bool{
    // From parser.ts:479-570: only registered identity, aliases, quantity,
    // a genuine unknown model, or a product category can form a product row.
    let t=text.trim();
    if ts_semantics::ignored_document_line(t) { return false; }
    if t.contains("배송비") || t.contains("택배비") || t.contains("운임")
        || t.starts_with("번호") || t.starts_with("TEL")
        || t.starts_with("연락처") || t.starts_with("휴대") { return false; }
    if kind!="UNKNOWN" { return true; }
    // In the TS recognizer an unknown three-digit model is an item candidate,
    // but an unlabelled money or phone line is not.
    let model={ static RE:std::sync::OnceLock<Regex>=std::sync::OnceLock::new(); RE.get_or_init(||Regex::new(r"(?i)(?:BD\s*)?\d{3}[A-Za-z0-9-]*")
        .expect("unknown model")) };
    if model.is_match(t) { return true; }
    if category { return true; }
    let product_category={ static RE:std::sync::OnceLock<Regex>=std::sync::OnceLock::new(); RE.get_or_init(||Regex::new(r"(?i)보면대|악보대|스탠드|뮤직트레이|스테레오바|홀더|카트|의자|가방|발판|거치대|SSB").expect("product category")) };
    product_category.is_match(t)
        && (has_quantity || t.contains("BANDO") || t.contains("반도"))
}
fn source_json(geometry:&SourceGeometry<'_>,e:&Evidence,recipient_id:&str,target_id:&str)->Value {
    let raw=geometry.raw;
    json!({
        "start": geometry.utf16(e.start), "end": geometry.utf16(e.end),
        "field": e.kind, "targetId": target_id,
        "recipientId":recipient_id, "text": &raw[e.start..e.end],
    })
}
// Format recognition and completeness are independent of address
// existence. No postal-directory lookup occurs in the recognition engine.
fn blank_recipient(id:&str,name:&str,anchor:Option<&Evidence>,geometry:&SourceGeometry<'_>)->Value {
    let mut value = json!({
        "id":id, "name":name, "address":"", "phone":"", "mobile":"", "note":"",
        "items":[], "sources":[], "candidates":[],
    });
    if let Some(a) = anchor {
        value["evidence"] = json!({"anchorId": format!("{}:{}:{}",a.kind,geometry.utf16(a.start),geometry.utf16(a.end)),
            "start":geometry.utf16(a.start),"end":geometry.utf16(a.end)});
    }
    value
}
// Lexical discovery supplies hypotheses, not confirmed recipient rows.
fn recipient_name_candidates(events:&[Evidence])->Vec<usize>{
    let mut anchors=events.iter().enumerate().filter_map(|(i,e)|(e.kind=="name").then_some(i))
        .collect::<Vec<_>>();
    anchors.sort_by_key(|&i|events[i].start);
    anchors.dedup_by_key(|i|(events[*i].start,events[*i].end));
    anchors
}
// A destination may represent a delivery record even without a name.
// An address in a named block remains evidence for that block; a blank
// line alone cannot turn an optional missing name into another shipment.
// Use the existing repeat and paragraph relationships and the same
// incompatible-destination constraint used by the composition evaluator.
fn recipient_composition_anchors(events:&[Evidence],names:Vec<usize>,
    provisional:&HashSet<usize>,rows:&[SelectedRecord<'_,'_>],hits:&[ProductHit],
    shared:Option<&features::DocumentFeatures<'_,'_,'_>>,
    cycles:Option<&features::DeliveryCycles>,
    trace:&mut Option<Vec<Value>>)->(Vec<usize>,Vec<Vec<usize>>){
    // All established delivery fields can describe an independent
    // block. Compare their local order relations before choosing a
    // representative; a missing name or missing address is not a vote.
    let mut fields=events.iter().enumerate().filter_map(|(i,e)|
        (matches!(e.kind,"address"|"phone"|"mobile")&&
            e.reason!="들여쓰기된 상세주소 연속 행").then_some(i))
        .collect::<Vec<_>>();
    fields.sort_by_key(|&i|events[i].start);
    let cycle_ids=(0..events.len()).map(|i|cycles.and_then(|c|c.cycle_of(i))).collect::<Vec<_>>();
    let cycle_of=|i:usize|cycle_ids[i];
    let same_block=|a:usize,b:usize|same_delivery_block(&cycle_ids,events,a,b,shared);
    let confirmed_names=names.iter().copied().filter(|a|!provisional.contains(a))
        .collect::<Vec<_>>();
    let mut sources=names.clone();
    sources.extend(fields.iter().copied());
    // Existing item evidence is independent of the field chosen as
    // a block representative. Common-order items do not distinguish
    // individual destinations. No second parse or item match is used.
    let product_supported=sources.iter().copied().filter(|&a|
        hits.iter().any(|hit|hit.scope.is_individual()&&same_block(a,hit.evidence)))
        .collect::<HashSet<_>>();
    let named_addresses=fields.iter().copied().filter(|&a|events[a].kind=="address"&&
        confirmed_names.iter().any(|&n|same_block(a,n))).collect::<Vec<_>>();
    // A single written contact and an individual item can describe a
    // partial delivery even when no name/address is selected. Losing the
    // competing name role must not remove the unrelated contact. Submit
    // the contact as a representative to the existing ownership graph;
    // the item still needs its own compatible source relationship there.
    // Do not invent a representative for competing contacts, unresolved
    // records, common items, or incomplete source discovery.
    let sole_contact=if names.is_empty()&&shared.is_some()&&
        rows.iter().all(|r|!r.unresolved&&r.zone!=SourceZone::Sender){
        match (fields.as_slice(),hits){
            ([a],[hit]) if matches!(events[*a].kind,"phone"|"mobile")&&hit.scope.is_individual()&&
                (events[*a].end<=events[hit.evidence].start||events[hit.evidence].end<=events[*a].start)&&
                !delivery_repeat_relation(&cycle_ids,events,*a,hit.evidence,shared)
                    .is_some_and(|(_,a,b)|a!=b)=>Some(*a),
            _=>None,
        }
    }else{None};
    let mut alternatives=Vec::new();
    for &a in &fields{
        let same_named_block=names.iter().any(|&n|same_block(a,n))||
            explicit_recipient_anchor(&confirmed_names,events,a,rows).is_some();
        let distinct_destination=named_addresses.iter().any(|&b|
            !same_block(a,b)&&incompatible_destinations(&events[a],&events[b]));
        let separate_repeat=cycle_of(a).is_some()||confirmed_names.iter().any(|&n|
            shared.and_then(|f|f.delivery_repeat_relation(events[a].start,events[n].start))
                .is_some_and(|(_,a,n)|a!=n));
        let separate_item_blocks=product_supported.contains(&a)&&
            sources.iter().any(|&b|product_supported.contains(&b)&&!same_block(a,b));
        // Preserve the existing single partial-address route, while
        // permitting contact-only blocks on positive structural evidence.
        let independent=!same_named_block&&(distinct_destination||separate_repeat||
            separate_item_blocks||confirmed_names.is_empty()&&events[a].kind=="address"||sole_contact==Some(a));
        alternatives.push((a,independent,distinct_destination,separate_repeat,separate_item_blocks));
    }
    // Representative selection is only a coordinate for the existing
    // ownership graph. All source fields remain competitors for their
    // actual ownership and value. Prefer an address already present in
    // the same block (the existing destination conflict relation uses it),
    // not an address as an eligibility requirement for the block itself.
    let mut anchors=names;
    let mut representatives=anchors.iter().map(|&a|vec![a]).collect::<Vec<_>>();
    // The stable output coordinate is not the only source of relation
    // evidence. Keep alternative coordinates of an unnamed composition
    // instead of discarding them when a representative is present.
    alternatives.sort_by_key(|&(a,..)|(events[a].kind!="address",events[a].start));
    for (a,independent,distinct_destination,separate_repeat,separate_item_blocks) in alternatives{
        let represented=anchors.iter().any(|&b|same_block(a,b));
        let alternative_owner=unique_candidate(anchors.iter().enumerate().filter_map(|(i,&b)|
            (events[b].kind!="name"&&same_block(a,b)&&
                representatives[i].iter().all(|&j|!incompatible_destinations(&events[a],&events[j])))
                .then_some(i)));
        if let Some(i)=alternative_owner{representatives[i].push(a);}
        let enter=independent&&!represented;
        if let Some(log)=trace.as_mut(){
            log.push(json!({"kind":"recipientCompositionAlternative",
                "anchorKind":events[a].kind,"startByte":events[a].start,"endByte":events[a].end,
                "distinctDestination":distinct_destination,"separateRepeat":separate_repeat,
                "separateItemBlocks":separate_item_blocks,"existingBlock":represented,
                "alternativeRepresentative":alternative_owner.is_some(),
                "entersOwnershipCompetition":enter}));
        }
        if enter{anchors.push(a);representatives.push(vec![a]);}
    }
    let mut compositions=anchors.into_iter().zip(representatives).collect::<Vec<_>>();
    compositions.sort_by_key(|(a,_)|events[*a].start);
    compositions.into_iter().unzip()
}
// Use the same structural relation features for direct ownership and
// independent address/contact corroboration. These are evidence scores,
// not probabilities or eligibility boundaries.
#[derive(Clone,Copy,Default)]
struct DeliveryRelationEvidence{
    distance:i64,
    paragraph:bool,
    cycle:Option<(usize,usize)>,
}
impl DeliveryRelationEvidence{
    fn score(self,profile:weights::Profile)->i64{
        profile.relation_score(self.distance,self.paragraph,self.cycle.is_some())
    }
    fn without_shared_structure(self,direct:Self)->Self{
        // If both relations assert the same paragraph, their common
        // endpoint identifies that paragraph. Repeat identity must also
        // match: overlapping but distinct repeat observations are not
        // interchangeable.
        Self{distance:self.distance,paragraph:self.paragraph&&!direct.paragraph,
            cycle:self.cycle.filter(|cycle|Some(*cycle)!=direct.cycle)}
    }
}
// Alternative coordinates describe one relationship, not extra votes.
// Exclude a source's self-link when another coordinate is available.
fn best_representative_relation<T>(representatives:&[usize],anchor:usize,source:usize,
    profile:weights::Profile,relation:&impl Fn(usize,usize)->(DeliveryRelationEvidence,T))
    ->(DeliveryRelationEvidence,T){
    let mut best=None::<(DeliveryRelationEvidence,T)>;
    for &a in representatives.iter().filter(|&&a|a!=source){
        let candidate=relation(a,source);
        if best.as_ref().is_none_or(|b|candidate.0.score(profile)>b.0.score(profile)){best=Some(candidate);}
    }
    best.unwrap_or_else(||relation(anchor,source))
}
// A blank physical line is already counted once in line_delta.
// Give it two additional distance units (three in total). This is a
// provisional branch evaluation coefficient, not an exclusion rule.
fn effective_line_distance(r:&features::Relation)->usize{
    (r.line_delta.unsigned_abs() as usize).saturating_add(r.gap.blank_lines.saturating_mul(2))
}
fn delivery_relation_evidence(profile:weights::Profile,r:&features::Relation,
    cycle:Option<(usize,usize)>)->DeliveryRelationEvidence{
    DeliveryRelationEvidence{distance:profile.distance*weights::proximity(profile.decay,
        effective_line_distance(r),r.scalar_delta.unsigned_abs() as usize),
        paragraph:r.same_paragraph,cycle}
}
#[derive(Clone,Copy)]
enum AddressAffinity{
    Explicit,
    Excluded,
    Observed(DeliveryRelationEvidence),
}
fn address_chain_support(profile:weights::Profile,direct:DeliveryRelationEvidence,
    local:DeliveryRelationEvidence,affinity:AddressAffinity)->i64{
    let local=local.without_shared_structure(direct).score(profile);
    match affinity{
        // Explicit source ownership remains independently established.
        // It is not another paragraph or repeat observation.
        AddressAffinity::Explicit=>local,
        AddressAffinity::Excluded=>0,
        AddressAffinity::Observed(link)=>local.min(link.without_shared_structure(direct).score(profile)),
    }
}
// Index existing evidence once per document. Positional context is a
// soft feature; an explicit source link is the only ownership constraint.
// Do not rescan the entire event list for each competing anchor.
struct DeliveryOwnerIndex{
    explicit:Vec<Option<usize>>,
    addresses:Vec<(usize,Vec<AddressAffinity>)>,
    contact_order:(bool,Option<bool>),
    address_order:(bool,Option<bool>),
    preceding_core:Vec<Option<usize>>,
    following_core:Vec<Option<usize>>,
    paragraph_core:HashMap<usize,Vec<usize>>,
    cycles:Vec<Option<usize>>,
    representatives:Vec<Vec<usize>>,
}
// The same explicit record constraint governs both composition
// alternatives and delivery ownership; no second field parser.
// A resolved cycle and the lexical cycle are alternative views of
// one observed relation. Never add both repeat contributions.
// Keep the distinction between an unknown repeat relation and an
// observed different cycle. Paragraph proximity cannot erase a known
// separate record. The original and narrowed views are alternatives.
fn delivery_repeat_relation(cycles:&[Option<usize>],events:&[Evidence],a:usize,b:usize,
    shared:Option<&features::DocumentFeatures<'_,'_,'_>>)->Option<(usize,usize,usize)>{
    match (cycles.get(a).copied().flatten(),cycles.get(b).copied().flatten()){
        (Some(a),Some(b))=>Some((usize::MAX,a,b)),
        _=>shared.and_then(|f|f.delivery_repeat_relation(events[a].start,events[b].start))
    }
}
fn delivery_cycle_identity(cycles:&[Option<usize>],events:&[Evidence],a:usize,b:usize,
    shared:Option<&features::DocumentFeatures<'_,'_,'_>>)->Option<(usize,usize)>{
    delivery_repeat_relation(cycles,events,a,b,shared)
        .and_then(|(id,a,b)|(a==b).then_some((id,a)))
}
fn same_delivery_block(cycles:&[Option<usize>],events:&[Evidence],a:usize,b:usize,
    shared:Option<&features::DocumentFeatures<'_,'_,'_>>)->bool{
    delivery_repeat_relation(cycles,events,a,b,shared)
        .map_or(events[a].paragraph==events[b].paragraph,|(_,a,b)|a==b)
}
fn local_delivery_owner(anchors:&[usize],events:&[Evidence],source:usize,
    cycles:&[Option<usize>],shared:Option<&features::DocumentFeatures<'_,'_,'_>>)->Option<usize>{
    // A uniquely observed cycle is independent structural evidence.
    // If several cycle candidates compete, do not erase that ambiguity
    // by selecting the only anchor within the paragraph.
    let repeated=anchors.iter().enumerate().filter_map(|(i,&a)|
        delivery_cycle_identity(cycles,events,source,a,shared).is_some().then_some(i))
        .collect::<Vec<_>>();
    if !repeated.is_empty(){return unique_candidate(repeated.into_iter());}
    unique_candidate(anchors.iter().enumerate().filter_map(|(i,&a)|
        same_delivery_block(cycles,events,source,a,shared).then_some(i)))
}
// A unique candidate is not evidence of membership. Distinguish a
// written local relationship from a possible continuation across blank
// lines. A competing destination or observed distinct cycle blocks the
// continuation; physical whitespace alone is not a delivery boundary.
fn sole_delivery_relation(anchor:usize,source:usize,events:&[Evidence],
    index:&DeliveryOwnerIndex,shared:Option<&features::DocumentFeatures<'_,'_,'_>>)
    ->Option<&'static str>{
    if anchor==source{return Some("representative_coordinate");}
    let a=&events[anchor];
    let e=&events[source];
    if delivery_repeat_relation(&index.cycles,events,anchor,source,shared)
        .is_some_and(|(_,a,b)|a!=b){return None;}
    if incompatible_destinations(a,e){return None;}
    if same_delivery_block(&index.cycles,events,anchor,source,shared){
        return Some("observed_local_relationship");
    }
    // Consider the actual source graph before treating distinct blocks
    // as a continuation of one delivery. An independent destination
    // relationship is a rival even if its name was not selected.
    let anchor_fields=index.paragraph_core.get(&a.paragraph);
    let source_fields=index.paragraph_core.get(&e.paragraph);
    let addresses=|fields:Option<&Vec<usize>>|fields.into_iter().flatten()
        .copied().filter(|&i|events[i].kind=="address").collect::<Vec<_>>();
    let aa=addresses(anchor_fields);
    let ba=addresses(source_fields);
    if aa.iter().any(|&i|ba.iter().any(|&j|incompatible_destinations(&events[i],&events[j]))){
        return None;
    }
    // A continuation is a connected sequence of actually written core
    // fields, not merely a document without another selected name.
    // Every intervening core coordinate must remain compatible with
    // both endpoints. Preserve multi-paragraph single orders, including
    // adjacent name/contact and a separated item list, without borrowing
    // from a distinct destination. Do not require any optional role.
    let (first,last)=if a.start<=e.start{(anchor,source)}else{(source,anchor)};
    let mut at=first;
    let mut chain_addresses=aa;
    loop{
        if at==last{break;}
        let Some(next)=index.following_core[at]else{return None;};
        if events[next].start>events[last].start||next==at{return None;}
        if events[next].kind=="name"&&next!=anchor{return None;}
        if [anchor,source].into_iter().any(|endpoint|
            delivery_repeat_relation(&index.cycles,events,endpoint,next,shared)
                .is_some_and(|(_,a,b)|a!=b)){return None;}
        if events[next].kind=="address"{
            if chain_addresses.iter().any(|&j|incompatible_destinations(&events[j],&events[next])){
                return None;
            }
            chain_addresses.push(next);
        }
        at=next;
    }
    Some("compatible_document_continuation")
}
fn explicit_recipient_record(span:DocumentSpan,rows:&[SelectedRecord<'_,'_>])->Option<DocumentSpan>{
    let at=rows.partition_point(|selection|selection.row.line.start<=span.start)
        .checked_sub(1)?;
    let selection=&rows[at];
    let row=selection.row;
    if selection.unresolved||selection.zone==SourceZone::Sender{return None;}
    let (a,b)=row.explicit_name?;
    let begin=row.line.start;
    if span.start<begin||span.end>begin+row.line.text.len(){return None;}
    Some(DocumentSpan{start:begin+a,end:begin+b})
}
fn explicit_recipient_anchor(anchors:&[usize],events:&[Evidence],index:usize,
    rows:&[SelectedRecord<'_,'_>])->Option<usize>{
    let e=&events[index];
    let target=explicit_recipient_record(DocumentSpan{start:e.start,end:e.end},rows)?;
    let i=anchors.binary_search_by_key(&target.start,|&i|events[i].start).ok()?;
    let anchor=&events[anchors[i]];
    (anchor.kind=="name"&&anchor.end==target.end).then_some(i)
}
impl DeliveryOwnerIndex{
    fn build(anchors:&[usize],events:&[Evidence],rows:&[SelectedRecord<'_,'_>],
        geometry:&SourceGeometry<'_>,shared:Option<&features::DocumentFeatures<'_,'_,'_>>,
        cycles:Option<&features::DeliveryCycles>,representatives:Option<&[Vec<usize>]>,
        profile:weights::Profile)->Self{
        let representatives=representatives.map(|r|r.to_vec())
            .unwrap_or_else(||anchors.iter().map(|&a|vec![a]).collect());
        let cycle_ids=(0..events.len()).map(|i|cycles.and_then(|c|c.cycle_of(i))).collect::<Vec<_>>();
        let mut explicit=vec![None;events.len()];
        // A representative is a proposed composition coordinate, not
        // an explicit source assignment. Its own address/contact must
        // compete with the other delivery hypotheses as well.
        for (index,e) in events.iter().enumerate(){
            if !matches!(e.kind,"address"|"phone"|"mobile"){continue;}
            explicit[index]=explicit_recipient_anchor(anchors,events,index,rows);
        }
        let affinity_score=|a:usize,b:usize|{
            let (a_start,b_start)=(events[a].start,events[b].start);
            let r=shared.map_or_else(||features::relation(geometry,a_start,b_start),|f|f.between(a_start,b_start));
            (delivery_relation_evidence(profile,&r,
                delivery_cycle_identity(&cycle_ids,events,a,b,shared)),())
        };
        // Keep each address's affinity to every anchor. An uncertain
        // address must not first be assigned to an adjacent winner.
        // Explicit source links constrain only that address's affinity.
        // Single-candidate ownership never consumes an address affinity.
        // Nor does a document with no unconstrained contact.
        let needs_affinity=anchors.len()>1&&events.iter().enumerate().any(|(i,e)|
            matches!(e.kind,"phone"|"mobile")&&explicit[i].is_none());
        let addresses=events.iter().enumerate().filter(|(_,e)|needs_affinity&&
            e.kind=="address"&&e.reason!="들여쓰기된 상세주소 연속 행")
            .map(|(index,_)|{
                let affinity=anchors.iter().enumerate().map(|(i,&a)|
                    match explicit[index]{
                        Some(owner) if owner==i=>AddressAffinity::Explicit,
                        Some(_)=>AddressAffinity::Excluded,
                        None=>AddressAffinity::Observed(best_representative_relation(
                            &representatives[i],a,index,profile,&affinity_score).0),
                    }).collect::<Vec<_>>();
                (index,affinity)
            }).collect();
        let order=|kind|shared.map_or((profile.direction>0,None),|f|
            f.delivery_order(kind,profile.direction));
        // Keep the source sequence and paragraph membership once. These
        // describe possible competing record explanations, not owners.
        let active_names=anchors.iter().copied().collect::<HashSet<_>>();
        let mut core=events.iter().enumerate().filter_map(|(i,e)|
            (matches!(e.kind,"name"|"address"|"phone"|"mobile"|"product"|"quantity")&&
                (e.kind!="name"||active_names.contains(&i))&&
                e.reason!="수취인 여부 미확정; 확인 필요").then_some(i)).collect::<Vec<_>>();
        core.sort_by_key(|&i|(events[i].start,events[i].end));
        let mut preceding_core=vec![None;events.len()];
        let mut following_core=vec![None;events.len()];
        let mut paragraph_core=HashMap::<usize,Vec<usize>>::new();
        let mut previous=None;
        for i in core{
            preceding_core[i]=previous;
            if let Some(p)=previous{following_core[p]=Some(i);}
            paragraph_core.entry(events[i].paragraph).or_default().push(i);
            previous=Some(i);
        }
        Self{explicit,addresses,contact_order:order("mobile"),address_order:order("address"),
            preceding_core,following_core,paragraph_core,cycles:cycle_ids,representatives}
    }
    // Two consecutive contacts across a blank boundary may be one
    // recipient's additional number, or the beginning of another record.
    // A unique numerical winner does not resolve those two explanations.
    // This is a confirmation check after scoring, not a required field
    // combination for discovering or ranking a recipient.
    fn competing_contact_records(&self,anchors:&[usize],events:&[Evidence],i:usize,
        geometry:&SourceGeometry<'_>,shared:Option<&features::DocumentFeatures<'_,'_,'_>>)->bool{
        let field=&events[i];
        if !matches!(field.kind,"phone"|"mobile"){return false;}
        let Some(prior)=self.preceding_core[i]else{return false;};
        let prior_field=&events[prior];
        if !matches!(prior_field.kind,"phone"|"mobile")||prior_field.paragraph==field.paragraph||
            geometry.gap(prior_field.line,field.line).content_lines!=0{return false;}
        let Some(prior_owner)=unique_candidate(anchors.iter().enumerate().filter_map(|(idx,&a)|
            (events[a].paragraph==prior_field.paragraph).then_some(idx)))else{return false;};
        if self.explicit[prior].is_some_and(|owner|owner!=prior_owner){return false;}
        let Some(other)=unique_candidate(anchors.iter().enumerate().filter_map(|(idx,&a)|
            (events[a].paragraph==field.paragraph&&idx!=prior_owner).then_some(idx)))else{return false;};
        // An independently observed repeat relationship, explicit field
        // connection or additional distinct shipping role may distinguish
        // the new record. A missing optional field alone never creates
        // the ambiguity: both competing source explanations must exist.
        if delivery_cycle_identity(&self.cycles,events,i,anchors[other],shared).is_some(){
            return false;
        }
        let distinct=self.paragraph_core.get(&field.paragraph).into_iter().flatten().any(|&j|{
            j!=i&&j!=anchors[other]&&(!matches!(events[j].kind,"phone"|"mobile")||
                self.explicit[j]==Some(other))
        });
        !distinct
    }
}
// Keep the actual relation comparison as typed data, independently of
// optional diagnostics. Composition must see the alternatives, not just
// the owner chosen by the local confirmation policy.
#[derive(Clone,Debug,Default)]
struct OwnerAssessment{
    selected:Option<usize>,
    recommended:Option<usize>,
    scores:Vec<i64>,
    separating:Vec<usize>,
    constrained:bool,
    competition:Option<learning_profile::CompetitionInput>,
}
impl OwnerAssessment{
    fn fixed(owner:usize)->Self{
        Self{selected:Some(owner),recommended:Some(owner),separating:vec![owner],
            constrained:true,..Self::default()}
    }
    fn with_confirmation(mut self,confirmed:bool)->Self{
        if !confirmed{self.selected=None;}
        self
    }
    fn independently_distinguishes(&self,owner:usize)->bool{
        self.selected==Some(owner)&&self.separating.contains(&owner)
    }
    fn eligible(&self,owner:usize)->bool{
        if self.constrained{self.selected.or(self.recommended)==Some(owner)}
        else{owner<self.scores.len()}
    }
    // This is the original source-score guard for a joint destination
    // swap, NOT a second recommendation. A learned preference cannot
    // establish the original mutual dominance needed to discharge a
    // composition conflict. selected already passed the chosen ranking
    // and the independent local confirmation policy.
    fn preserves_source_dominance(&self,owner:usize,alternative:usize)->bool{
        self.selected==Some(owner)&&
            (if self.constrained{!self.eligible(alternative)}
             else{self.scores.get(owner).zip(self.scores.get(alternative))
                .is_some_and(|(a,b)|a>b)})
    }
}
// A recipient has one destination; nested/identical address values
// can describe the same destination. Reuse this constraint when
// comparing alternative ownership compositions.
fn incompatible_destinations(a:&Evidence,b:&Evidence)->bool{
    if a.kind!="address"||b.kind!="address"||
        a.reason=="들여쓰기된 상세주소 연속 행"||b.reason=="들여쓰기된 상세주소 연속 행"||
        address_format(&a.value)=="UNKNOWN"||address_format(&b.value)=="UNKNOWN"{return false;}
    let a=a.value.trim();
    let b=b.value.trim();
    !address_extends(a,b)&&!address_extends(b,a)
}
// All delivery candidates use the same scoring formula at every position.
// Ranking is not confirmation: ties, incomplete evidence and explicit
// conflicts use the existing unassigned/review path. No new thresholds.
fn assess_recipient_owner(
    anchors:&[usize],events:&[Evidence],evidence_index:usize,geometry:&SourceGeometry<'_>,
    shared:Option<&features::DocumentFeatures<'_,'_,'_>>,index:&DeliveryOwnerIndex,
    complete:bool,confirm_document:bool,trace:&mut Option<Vec<Value>>,profile:weights::Profile
,replay:Option<&learning_profile::ReplayPolicy<'_>>)->OwnerAssessment{
    let candidate=&events[evidence_index];
    if candidate.kind=="name"{
        // A written name is a source coordinate of its own hypothesis,
        // not a field of whichever previous recipient remains selected.
        // Keep non-represented name alternatives unassigned.
        return anchors.iter().position(|&a|a==evidence_index)
            .map(OwnerAssessment::fixed)
            .unwrap_or_default().with_confirmation(confirm_document);
    }
    // Notes are resolved after the independent delivery links, not by
    // the position of the previous name.
    if !matches!(candidate.kind,"address"|"phone"|"mobile"){return OwnerAssessment::default();}
    if let Some(owner)=index.explicit[evidence_index]{
        let selected=confirm_document.then_some(owner);
        if let Some(log)=trace.as_mut(){log.push(json!({"kind":"recipientOwner",
            "startByte":candidate.start,"endByte":candidate.end,"selected":selected,
            "recommended":owner,"constraint":"explicit_selected_recipient_record"}));}
        return OwnerAssessment::fixed(owner).with_confirmation(confirm_document);
    }
    if !complete{
        if let Some(log)=trace.as_mut(){log.push(json!({"kind":"recipientOwner",
            "startByte":candidate.start,"endByte":candidate.end,"selected":null,
            "reason":"incomplete_common_evidence"}));}
        return OwnerAssessment::default();
    }
    if let [anchor]=anchors{
        let relation=sole_delivery_relation(*anchor,evidence_index,events,index,shared);
        let selected=confirm_document&&relation.is_some();
        if let Some(log)=trace.as_mut(){log.push(json!({"kind":"recipientOwner",
            "startByte":candidate.start,"endByte":candidate.end,"selected":selected.then_some(0),
            "recommended":0,"ambiguous":!selected,"sourceRelationship":relation,
            "reason":"sole_candidate_source_relation"}));}
        return if selected{OwnerAssessment{selected:Some(0),recommended:Some(0),
            separating:if relation==Some("representative_coordinate"){vec![]}else{vec![0]},
            ..OwnerAssessment::default()}}else{OwnerAssessment::default()};
    }
    if anchors.is_empty(){return OwnerAssessment::default();}
    let relation=|a:&Evidence,b:&Evidence|shared.map_or_else(
        ||features::relation(geometry,a.start,b.start),|f|f.between(a.start,b.start));
    let contact=matches!(candidate.kind,"phone"|"mobile");
    let boundary=anchors.partition_point(|&i|events[i].start<candidate.start);
    // Compute direct evidence once; reuse it for the indirect chain
    // and the final score, rather than counting a shared structural fact
    // twice through an address.
    let direct_relation=|a:usize,b:usize|(delivery_relation_evidence(profile,
        &relation(&events[a],&events[b]),delivery_cycle_identity(&index.cycles,events,a,b,shared)),());
    let direct=anchors.iter().enumerate().map(|(i,&a)|
        best_representative_relation(&index.representatives[i],a,evidence_index,profile,&direct_relation).0)
        .collect::<Vec<_>>();
    let mut address_votes=vec![0;anchors.len()];
    if contact{
        for (address,affinity) in &index.addresses{
            let address_event=&events[*address];
            let local=delivery_relation_evidence(profile,&relation(candidate,address_event),
                delivery_cycle_identity(&index.cycles,events,evidence_index,*address,shared));
            // The strongest independent address chain can corroborate
            // ownership. Remove only structure already counted directly,
            // before applying the existing weaker-link bound.
            for (owner,((vote,&link),&direct_evidence)) in address_votes.iter_mut().zip(affinity).zip(&direct).enumerate(){
                // A chain through an alternative representative must not
                // return to its own source or repeat a direct relation.
                let representatives=&index.representatives[owner];
                if representatives.contains(address)||representatives.contains(&evidence_index){continue;}
                *vote=(*vote).max(address_chain_support(profile,direct_evidence,local,link));
            }
        }
    }
    // Score only observed relationships. A field's absence, or the
    // apparent availability of a destination slot, is not a vote.
    // Actual incompatible address/contact assignments are checked in
    // the common composition evaluator, not by a positional penalty.
    let (initial_order,observed_order)=if contact{index.contact_order}else{index.address_order};
    let pattern_support=anchors.iter().map(|&a|{
        // Observed role order and membership in a repeated cycle are
        // different facts, although derived from related observations.
        // The generic initial hypothesis is never added to ownership.
        // A shared source alone does not establish statistical independence.
        let before=events[a].start<candidate.start;
        profile.observed_direction(events[a].kind=="name"&&observed_order==Some(before))
    }).collect::<Vec<_>>();
    let scores=direct.iter().enumerate().map(|(i,&evidence)|
        evidence.score(profile)+address_votes[i]+pattern_support[i]
    ).collect::<Vec<_>>();
    let best=scores.iter().copied().max();
    let mut recommended=unique_candidate(scores.iter().enumerate().filter_map(|(i,&s)|
        (Some(s)==best).then_some(i)));
    // Keep ranking even when competing source-record explanations
    // prevent confirmation. Do not invent a confidence threshold or
    // resolve an ambiguous contact by its numerical rank.
    let competing_records=index.competing_contact_records(anchors,events,evidence_index,geometry,shared);
    let mut competition=if !competing_records&&confirm_document&&anchors.iter().all(|&a|events[a].kind=="name"){
        replay.and_then(|policy|policy.competition("recipient_ownership",candidate.kind,geometry,
            (candidate.start,candidate.end),anchors.iter().zip(&scores)
                .map(|(&a,&score)|((events[a].start,events[a].end),score))))
    }else{None};
    // A recommendation must also be supported by a distinct source
    // relationship: a unique local block, a repeat, an observed order
    // bracket, or a direct core-field link. Scores alone cannot confirm.
    let paragraph_owner=unique_candidate(direct.iter().enumerate().filter_map(|(i,e)|
        e.paragraph.then_some(i)));
    let cycle_owner=unique_candidate(direct.iter().enumerate().filter_map(|(i,e)|
        e.cycle.is_some().then_some(i)));
    let pattern_owner=observed_order.and_then(|name_first|if name_first{
        (0..boundary).rev().find(|&i|events[anchors[i]].kind=="name")
    }else{(boundary..anchors.len()).find(|&i|events[anchors[i]].kind=="name")});
    let neighboring=index.preceding_core[evidence_index].into_iter()
        .chain(index.following_core[evidence_index]).filter_map(|j|{
            if events[j].paragraph!=candidate.paragraph{return None;}
            anchors.iter().position(|&a|a==j).or_else(||{
                (contact&&events[j].kind=="address").then_some(index.explicit[j]).flatten()
            })
        }).collect::<HashSet<_>>();
    let neighbor_owner=if neighboring.len()==1{neighboring.into_iter().next()}else{None};
    let supports=|i:usize|[paragraph_owner,cycle_owner,pattern_owner,neighbor_owner].contains(&Some(i))
        ||index.representatives[i].contains(&evidence_index);
    let blended_recommendation=competition.as_mut().is_some_and(|input|{
        // Record the existing local confirmation conditions, not a
        // second proof. This is a local competition, not a full composition.
        if replay.is_some_and(|policy|policy.compare_local){
            input.local_support=(0..anchors.len()).map(|i|[
                paragraph_owner==Some(i),cycle_owner==Some(i),pattern_owner==Some(i),
                neighbor_owner==Some(i),index.representatives[i].contains(&evidence_index)
            ]).collect();
        }
        if let Some(ranked)=replay.and_then(|policy|policy.rank(input)){
            recommended=ranked;true
        }else{false}
    });
    let selected=if competing_records||!confirm_document{None}else{
        recommended.filter(|&i|supports(i))
    };
    if let Some(log)=trace.as_mut(){
        let mut entry=json!({"kind":"recipientOwner","startByte":candidate.start,
            "endByte":candidate.end,"selected":selected,"recommended":recommended,
            "candidateRecipients":(0..anchors.len()).collect::<Vec<_>>(),
            "sourceKind":candidate.kind,
            "candidateAnchors":anchors.iter().map(|&i|json!({"kind":events[i].kind,
                "startByte":events[i].start,"endByte":events[i].end})).collect::<Vec<_>>(),
            "candidateScores":&scores,"candidateAddressSupport":address_votes,
            "initialNameFirstHypothesis":initial_order,"observedNameFirst":observed_order,
            "candidatePatternOrderSupport":pattern_support,
            "reason":"comparative_delivery_evidence","ambiguous":selected.is_none(),
            "confirmationBlocker":if !confirm_document{Some("insufficient_document_structure")}
                else if competing_records{Some("competing_contact_record_explanations")}
                else if selected.is_none(){Some("insufficient_independent_relationship")}else{None},
            "confirmationEvidence":{"paragraphOwner":paragraph_owner,"cycleOwner":cycle_owner,
                "patternOwner":pattern_owner,"neighborOwner":neighbor_owner},
            "weightProfile":profile.id,"weightVersion":profile.version});
        if blended_recommendation{entry["probabilityRecommendationApplied"]=json!(true);}
        if boundary>0&&boundary<anchors.len(){
            let p=boundary-1;let n=boundary;
            let a=relation(&events[anchors[p]],candidate);
            let b=relation(candidate,&events[anchors[n]]);
            entry["previousScore"]=json!(scores[p]);
            entry["followingScore"]=json!(scores[n]);
            entry["previousProximity"]=json!(direct[p].distance);
            entry["followingProximity"]=json!(direct[n].distance);
            entry["followingBlock"]=json!(!direct[p].paragraph&&direct[n].paragraph);
            entry["previousRepeatCycle"]=json!(direct[p].cycle.is_some());
            entry["followingRepeatCycle"]=json!(direct[n].cycle.is_some());
            entry["previousAddressSupport"]=json!(address_votes[p]);
            entry["independentAddressSupport"]=json!(address_votes[n]);
            entry["previousLineDistance"]=json!(a.line_delta.unsigned_abs());
            entry["followingLineDistance"]=json!(b.line_delta.unsigned_abs());
            entry["previousBlankLines"]=json!(a.gap.blank_lines);
            entry["followingBlankLines"]=json!(b.gap.blank_lines);
        }
        log.push(entry);
    }
    // A document's observed compatible written order is a legitimate
    // relation observation alongside local blocks and repeat cycles.
    // It can corroborate an already evaluated owner; it is not a
    // mandatory layout, a new score, or a document admission condition.
    let mut separating=[paragraph_owner,cycle_owner,pattern_owner].into_iter()
        .flatten().filter(|&owner|!index.representatives[owner].contains(&evidence_index))
        .collect::<Vec<_>>();
    separating.sort_unstable();
    separating.dedup();
    OwnerAssessment{selected,recommended,scores,separating,constrained:false,competition}
}
#[cfg(test)]
fn evaluate_recipient_owner(
    anchors:&[usize],events:&[Evidence],evidence_index:usize,geometry:&SourceGeometry<'_>,
    shared:Option<&features::DocumentFeatures<'_,'_,'_>>,index:&DeliveryOwnerIndex,
    complete:bool,confirm_document:bool,trace:&mut Option<Vec<Value>>,profile:weights::Profile
)->Option<usize>{
    assess_recipient_owner(anchors,events,evidence_index,geometry,shared,index,
        complete,confirm_document,trace,profile,None).selected
}
#[cfg(test)]
fn recipient_owner_index(
    anchors:&[usize],events:&[Evidence],evidence_index:usize,geometry:&SourceGeometry<'_>,
    shared:Option<&features::DocumentFeatures<'_,'_,'_>>,rows:&[SelectedRecord<'_,'_>],
    trace:&mut Option<Vec<Value>>,profile:weights::Profile
)->Option<usize>{
    let index=DeliveryOwnerIndex::build(anchors,events,rows,geometry,shared,None,None,profile);
    evaluate_recipient_owner(anchors,events,evidence_index,geometry,shared,&index,true,true,trace,profile)
}
// Explicit record boundaries and uniquely named product blocks are
// direct local evidence. Optional delivery fields and quantity are not
// prerequisites. Conflicting delivery links still prevent local override.
fn local_product_owner(anchors:&[usize],events:&[Evidence],hit:&ProductHit,
    rows:&[SelectedRecord<'_,'_>],owners:&[Option<usize>],conflict:&[bool],
    cycles:&[Option<usize>],shared:Option<&features::DocumentFeatures<'_,'_,'_>>)->Option<(usize,&'static str)>{
    if !hit.scope.is_individual()||anchors.is_empty(){return None;}
    let product=&events[hit.evidence];
    let explicit=unique_candidate(rows.iter().filter_map(|selection|{
        if selection.unresolved||selection.zone==SourceZone::Sender||
            selection.row.explicit_zone==Some(SourceZone::Common){return None;}
        let row=selection.row;
        let begin=row.line.start;
        let end=begin+row.line.text.len();
        if product.start<begin||product.end>end{return None;}
        let (a,b)=row.explicit_name?;
        anchors.iter().position(|&i|events[i].kind=="name"
            &&events[i].start==begin+a&&events[i].end==begin+b)
    }));
    if let Some(idx)=explicit{return Some((idx,"explicit_selected_recipient_record"));}
    // ProductHit.quantities are collected in the same source record as
    // its product. Do not recheck their paragraph or calculate distances
    // to answer a paragraph-membership question.
    let idx=local_delivery_owner(anchors,events,hit.evidence,cycles,shared)?;
    let mut address=false;
    let mut contact=false;
    for (i,e) in events.iter().enumerate().filter(|(_,e)|matches!(e.kind,"address"|"phone"|"mobile")){
        if !same_delivery_block(cycles,events,hit.evidence,i,shared){continue;}
        if owners[i]!=Some(idx)||e.kind=="address"&&conflict[idx]{return None;}
        if e.kind=="address"&&e.reason!="들여쓰기된 상세주소 연속 행"{address=true;}
        if matches!(e.kind,"phone"|"mobile"){contact=true;}
    }
    Some((idx,if address&&contact{"corroborated_shipping_block"}
        else{"unambiguous_named_product_block"}))
}
// Compare document direction observations, not a first/last source
// convention. A repeated independently named block contributes one
// observation per recipient, regardless of its number of items.
fn document_product_direction(anchors:&[usize],events:&[Evidence],hits:&[ProductHit],
    local:&[Option<(usize,&'static str)>],
    shared:Option<&features::DocumentFeatures<'_,'_,'_>>,profile:weights::Profile,
    resolved_direction:Option<bool>)->(Option<bool>,&'static str){
    let mut directions=vec![0u8;anchors.len()];
    for (hit,owner) in hits.iter().zip(local){
        if let Some((idx,_))=*owner{
            // Name-relative order cannot be inferred from an address
            // used as the representative of a nameless delivery block.
            if events[anchors[idx]].kind!="name"{continue;}
            let product=events[hit.evidence].start;
            let anchor=events[anchors[idx]].start;
            if product!=anchor{directions[idx]|=if product<anchor{1}else{2};}
        }
    }
    let leading=directions.iter().filter(|&&d|d==1).count();
    let trailing=directions.iter().filter(|&&d|d==2).count();
    if leading>=2&&leading>trailing{return (Some(true),"repeated_document_direction");}
    if trailing>=2&&trailing>leading{return (Some(false),"repeated_document_direction");}
    if leading>0&&trailing>0{return (None,"conflicting_document_direction");}
    if let Some(direction)=resolved_direction{return (Some(direction),"resolved_repeated_document_direction");}
    let observed=shared.and_then(|f|f.delivery_order("product",profile.direction).1).map(|name_first|!name_first);
    (observed,if observed.is_some(){"observed_document_direction"}else{"unobserved_document_direction"})
}
// All anchors compete with the same direct relation and observed
// direction evidence. A score winner alone is not a confirmed link.
// Explicit or independently supported local relations remain eligible
// even if a document convention points in the opposite direction.
fn assess_product_owner(anchors:&[usize],events:&[Evidence],offset:usize,leading:Option<bool>,
    local_owner:Option<(usize,&'static str)>,direction_evidence:&str,
    evidence_index:usize,delivery_index:&DeliveryOwnerIndex,
    geometry:&SourceGeometry<'_>,features:Option<&features::DocumentFeatures<'_,'_,'_>>,
    trace:&mut Option<Vec<Value>>,profile:weights::Profile,replay:Option<&learning_profile::ReplayPolicy<'_>>)->OwnerAssessment{
    if let [anchor]=anchors{
        let relation=if local_owner.is_some_and(|(_,r)|r=="explicit_selected_recipient_record"){
            Some("explicit_selected_recipient_record")
        }else if features.is_some(){
            sole_delivery_relation(*anchor,evidence_index,events,delivery_index,features)
        }else{None};
        let selected=relation.is_some();
        if let Some(log)=trace.as_mut(){
            log.push(json!({"kind":"productOwner","startByte":offset,
                "candidateRecipient":0,"selected":selected,"recommended":true,
                "directionEvidence":direction_evidence,"sourceRelationship":relation,
                "scoreRole":"sole_candidate_source_relation",
                "weightProfile":profile.id,"weightVersion":profile.version}));
        }
        return if selected{OwnerAssessment{selected:Some(0),recommended:Some(0),
            separating:vec![0],constrained:relation==Some("explicit_selected_recipient_record"),
            ..OwnerAssessment::default()}}else{OwnerAssessment::default()};
    }
    // Keep an anchorless editable order hypothesis distinct from a
    // confirmed recipient. The existing projection validates it later.
    if anchors.is_empty(){return if features.is_some()&&events[evidence_index].kind=="product"{
        OwnerAssessment{selected:Some(0),recommended:Some(0),..OwnerAssessment::default()}
    }else{OwnerAssessment::default()};}
    if features.is_none()&&local_owner.is_none_or(|(_,r)|r!="explicit_selected_recipient_record"){
        return OwnerAssessment::default();
    }
    let direct_relation=|a:usize,b:usize|{
        let r=features.map_or_else(||features::relation(geometry,events[b].start,events[a].start),
            |f|f.between(events[b].start,events[a].start));
        let direct=delivery_relation_evidence(profile,&r,
            delivery_cycle_identity(&delivery_index.cycles,events,b,a,features));
        (direct,r)
    };
    let candidates=anchors.iter().enumerate().map(|(i,&a)|{
        let anchor=&events[a];
        let (direct,r)=best_representative_relation(&delivery_index.representatives[i],a,
            evidence_index,profile,&direct_relation);
        // Multiple candidates within one cycle compete; a unique cycle
        // relation is not manufactured by falling back to raw offsets.
        let in_cycle=direct.cycle.is_some();
        let preferred=anchor.kind=="name"&&leading.is_some_and(|l|l==(anchor.start>offset));
        let score=profile.relation_score(direct.distance,direct.paragraph,in_cycle)
            +profile.observed_direction(preferred);
        (r,in_cycle,preferred,score)
    }).collect::<Vec<_>>();
    let best=candidates.iter().map(|c|c.3).max();
    let mut recommended=unique_candidate(candidates.iter().enumerate().filter_map(|(i,c)|
        (Some(c.3)==best).then_some(i)));
    let source=&events[evidence_index];
    // Local independent ownership does not depend on numerical ranking.
    let mut competition=if source.kind=="product"&&local_owner.is_none()&&
        anchors.iter().all(|&a|events[a].kind=="name"){
        replay.and_then(|policy|policy.competition("product_ownership","product",geometry,
            (source.start,source.end),anchors.iter().zip(&candidates)
                .map(|(&a,c)|((events[a].start,events[a].end),c.3))))
    }else{None};
    let repeated=unique_candidate(candidates.iter().enumerate().filter_map(|(i,c)|
        c.1.then_some(i)));
    let boundary=anchors.partition_point(|&i|events[i].start<=offset);
    let patterned=leading.and_then(|l|if l{
        (boundary..anchors.len()).find(|&i|events[anchors[i]].kind=="name")
    }else{(0..boundary).rev().find(|&i|events[anchors[i]].kind=="name")});
    if let Some(input)=competition.as_mut(){
        if replay.is_some_and(|policy|policy.compare_local){
            input.local_support=(0..anchors.len()).map(|i|[
                false,repeated==Some(i),patterned==Some(i),false,false
            ]).collect();
        }
        if let Some(ranked)=replay.and_then(|policy|policy.rank(input)){recommended=ranked;}
    }
    // Address/contact completeness is not an item-owner constraint.
    // local_product_owner has already checked unique local membership
    // and every actually present delivery field for conflicts. Preserve
    // that relation irrespective of which optional fields were written.
    // An independently observed incompatible cycle remains a rival;
    // an inferred document-wide direction alone cannot veto local facts.
    // Detached counts still require their own item relationship.
    let selected=match local_owner{
        Some((owner,"explicit_selected_recipient_record"))=>Some(owner),
        Some((owner,_)) if events[evidence_index].kind=="product"=>
            repeated.is_none_or(|other|other==owner).then_some(owner),
        Some((owner,_)) if recommended==Some(owner)||patterned==Some(owner)=>Some(owner),
        Some(_)=>None,
        None=>recommended.filter(|&i|repeated==Some(i)||patterned==Some(i)),
    };
    if let Some(log)=trace.as_mut(){
        let local_override=local_owner.filter(|&(owner,reason)|
            reason!="unambiguous_named_product_block"||patterned!=Some(owner));
        for (idx,(r,_,preferred,score)) in candidates.iter().enumerate(){
            log.push(json!({"kind":"productOwner","startByte":offset,"endByte":events[evidence_index].end,
                "candidateRecipient":idx,"candidateAnchor":{"kind":events[anchors[idx]].kind,
                    "startByte":events[anchors[idx]].start,"endByte":events[anchors[idx]].end},
                "constrained":local_owner.is_some_and(|(_,reason)|reason=="explicit_selected_recipient_record"),
                "selected":selected==Some(idx),"recommended":recommended==Some(idx),
                "preferredDirection":preferred,"documentLeading":leading,
                "directionEvidence":direction_evidence,"localEvidence":local_override.map(|(_,reason)|reason),
                "localNamedBlock":local_owner.map(|(owner,_)|owner),
                "lineDelta":r.line_delta,"characterDelta":r.scalar_delta,
                "sameParagraph":r.same_paragraph,"normalizedScore":score,
                "scoreRole":"competitive","weightProfile":profile.id,"weightVersion":profile.version}));
        }
    }
    let mut separating=[repeated,patterned,local_owner.map(|(owner,_)|owner)].into_iter()
        .flatten().collect::<Vec<_>>();
    separating.sort_unstable();
    separating.dedup();
    OwnerAssessment{selected,recommended,scores:candidates.iter().map(|c|c.3).collect(),
        separating,constrained:local_owner.is_some_and(|(_,reason)|reason=="explicit_selected_recipient_record"),competition}
}
fn unique_candidate<T>(mut candidates:impl Iterator<Item=T>)->Option<T>{
    let first=candidates.next()?;
    candidates.next().is_none().then_some(first)
}
// A composition is evaluated without changing the discovered evidence.
// Alternative partitions use this same evaluator and are projected once,
// after comparison. Only the selected graph can alter source assignments.
struct CompositionEvaluation{
    delivery_index:DeliveryOwnerIndex,
    owners:Vec<Option<usize>>,
    conflict:Vec<bool>,
    addresses:Vec<Vec<usize>>,
    contact_conflict_sources:Vec<Vec<usize>>,
    product_owners:Vec<Option<usize>>,
    detached_owners:Vec<Option<usize>>,
    detached_assessments:Vec<OwnerAssessment>,
    independent:Vec<Vec<usize>>,
    linked:Vec<Vec<usize>>,
    explicit:Vec<bool>,
    type_confirmed:Vec<bool>,
    shared_destinations:Vec<usize>,
    composition_supported:Vec<bool>,
    supported_composition:Vec<bool>,
    candidate_to_recipient:Vec<Option<usize>>,
    manual_document:bool,
    competitions:Vec<learning_profile::CompetitionInput>,
}
impl CompositionEvaluation{
    fn confirmed_links(&self)->HashMap<usize,usize>{
        self.linked.iter().enumerate().filter(|(owner,_)|
            self.candidate_to_recipient[*owner].is_some())
            .flat_map(|(owner,links)|links.iter().map(move |&source|(source,owner))).collect()
    }
}
fn evaluate_composition(anchors:&[usize],representatives:&[Vec<usize>],events:&[Evidence],
    rows:&[SelectedRecord<'_,'_>],product_hits:&[ProductHit],provisional:&HashSet<usize>,
    geometry:&SourceGeometry<'_>,shared_features:Option<&features::DocumentFeatures<'_,'_,'_>>,
    cycles:Option<&features::DeliveryCycles>,trace:&mut Option<Vec<Value>>,
    profile:weights::Profile,replay:Option<&learning_profile::ReplayPolicy<'_>>)->CompositionEvaluation{
    let delivery_index=DeliveryOwnerIndex::build(anchors,events,rows,geometry,shared_features,
        cycles,Some(representatives),profile);
    // Resolve against the shared delivery composition hypotheses before deciding which
    // records the source actually supports. No recipient row exists yet.
    let graph_size=anchors.len().max(1);
    // Evaluate all delivery relationships before deciding whether the
    // resulting document composition can be confirmed.
    // Resolve each delivery owner once against the immutable source
    // graph, then check whether distinct complete destination values
    // compete for the same single address field. Never concatenate
    // such values simply because they occur on separate physical rows.
    let delivery_assessments=events.iter().enumerate().map(|(i,e)|{
        if matches!(e.kind,"product"|"quantity"){OwnerAssessment::default()}
        else{assess_recipient_owner(anchors,events,i,geometry,shared_features,
            &delivery_index,shared_features.is_some(),true,trace,profile,replay)}
    }).collect::<Vec<_>>();
    let mut owners=delivery_assessments.iter().map(|decision|decision.selected).collect::<Vec<_>>();
    let mut addresses=vec![Vec::<usize>::new();graph_size];
    for (i,e) in events.iter().enumerate(){
        if e.kind=="address"&&e.reason!="들여쓰기된 상세주소 연속 행"&&
            address_format(&e.value)!="UNKNOWN"{
            if let Some(owner)=owners[i]{addresses[owner].push(i);}
        }
    }
    let conflict=addresses.iter().map(|indexes|indexes.iter().enumerate().any(|(at,&i)|
        indexes[at+1..].iter().any(|&j|
            incompatible_destinations(&events[i],&events[j])))).collect::<Vec<_>>();
    // Check the combined recipient composition before a local winner
    // can establish a record. The existing two contact slots can
    // represent two distinct values, regardless of their lexical type.
    // More values have no verified slot allocation; do not choose a
    // subset by insertion order or mark a dropped value as confirmed.
    let mut contact_values=vec![HashSet::<&str>::new();graph_size];
    for (i,e) in events.iter().enumerate(){
        if matches!(e.kind,"phone"|"mobile"){
            if let Some(owner)=owners[i]{contact_values[owner].insert(e.value.as_str());}
        }
    }
    let contact_conflict=contact_values.iter().map(|values|values.len()>2).collect::<Vec<_>>();
    drop(contact_values);
    let mut contact_conflict_sources=vec![Vec::new();graph_size];
    for (i,e) in events.iter().enumerate(){
        if !matches!(e.kind,"phone"|"mobile"){continue;}
        if let Some(owner)=owners[i]{
            if contact_conflict[owner]{
                owners[i]=None;
                contact_conflict_sources[owner].push(i);
            }
        }
    }
    if let Some(log)=trace.as_mut(){
        for (owner,(&address_conflict,&contact_conflict)) in conflict.iter().zip(&contact_conflict).enumerate(){
            if address_conflict||contact_conflict{
                log.push(json!({"kind":"recipientCompositionConflict","candidateRecipient":owner,
                    "addressConflict":address_conflict,"contactConflict":contact_conflict,
                    "confirmationBlocked":true,
                    "reason":"incompatible_recipient_field_values"}));
            }
        }
    }
    // Evaluate item relationships on the same unprojected candidate graph.
    let local_owners=product_hits.iter().map(|hit|local_product_owner(anchors,events,hit,
        rows,&owners,&conflict,&delivery_index.cycles,shared_features)).collect::<Vec<_>>();
    // Linked quantities are not separate pattern slots. Common products
    // are not individual recipient records. The remaining resolved roles
    // restrict the shared feature view without re-reading raw text.
    let resolved_direction=cycles.and_then(|c|c.name_direction);
    let (document_leading,direction_evidence)=document_product_direction(anchors,events,
        product_hits,&local_owners,shared_features,profile,resolved_direction);
    // Detached quantity ownership uses the same observed source
    // relationships as item ownership, not the nearest preceding name.
    // Compute once before projection; never multiply a document total.
    let product_lines=product_hits.iter().map(|hit|hit.line).collect::<HashSet<_>>();
    let quantity_leading=shared_features.and_then(|f|
        f.delivery_order("quantity",profile.direction).1).map(|name_first|!name_first);
    let detached_assessments=events.iter().enumerate().map(|(i,e)|{
        if e.kind!="quantity"||product_lines.contains(&e.line){return OwnerAssessment::default();}
        // A count in an established source cycle must compete for an
        // item inside that cycle, even when the local item is missing.
        // Do not move it to a different delivery merely because another
        // item can consume it. Unresolved cycle membership stays pending.
        if let Some(cycle)=delivery_index.cycles[i]{
            return unique_candidate(anchors.iter().enumerate().filter_map(|(owner,&a)|
                (delivery_index.cycles[a]==Some(cycle)).then_some(owner)))
                .map(OwnerAssessment::fixed).unwrap_or_default();
        }
        let local=local_delivery_owner(anchors,events,i,&delivery_index.cycles,shared_features)
            .map(|i|(i,"unambiguous_named_product_block"));
        assess_product_owner(anchors,events,e.start,quantity_leading,local,
            "observed_quantity_direction",i,&delivery_index,geometry,shared_features,&mut None,profile,None)
    }).collect::<Vec<_>>();
    let product_assessments=product_hits.iter().zip(&local_owners).map(|(hit,local_owner)|{
        if !hit.scope.is_individual(){return OwnerAssessment::default();}
        assess_product_owner(anchors,events,events[hit.evidence].start,
            document_leading,*local_owner,direction_evidence,hit.evidence,&delivery_index,
            geometry,shared_features,trace,profile,replay)
    }).collect::<Vec<_>>();
    let product_owners=product_assessments.iter().map(|decision|decision.selected).collect::<Vec<_>>();
    let detached_owners=detached_assessments.iter().map(|decision|decision.selected).collect::<Vec<_>>();
    // Compare the present/absent explanations against the same immutable
    // relationship alternatives. No field is re-ranked after a name is
    // removed. Use independent source links, not a raw count of fields.
    let candidate_anchors=anchors;
    let explicit=anchors.iter().map(|&a|!provisional.contains(&a)&&events[a].kind=="name"&&
        events[a].reason=="명시적 수취인 이름").collect::<Vec<_>>();
    let type_confirmed=anchors.iter().map(|a|!provisional.contains(a)).collect::<Vec<_>>();
    let common_order=product_hits.iter().any(|hit|hit.scope.is_common());
    let mut independent=vec![Vec::<usize>::new();graph_size];
    let mut linked=vec![Vec::<usize>::new();graph_size];
    for (i,e) in events.iter().enumerate(){
        if !matches!(e.kind,"address"|"phone"|"mobile"){continue;}
        if let Some(owner)=owners[i]{
            if e.kind=="address"&&conflict[owner]{continue;}
            linked[owner].push(i);
            if delivery_assessments[i].independently_distinguishes(owner){
                independent[owner].push(i);
            }
        }
    }
    // A detached quantity is an evaluated ownership alternative, not
    // an independent recipient-existence relation. Its actual endpoint
    // is a product. Keep the cached owner candidates for the later
    // quantity/product competition; only product ownership itself may
    // establish a record here. Otherwise a quantity with no compatible
    // item can manufacture an independent recipient.
    for (hit,decision) in product_hits.iter().zip(&product_assessments){
        if let Some(owner)=decision.selected{
            linked[owner].push(hit.evidence);
            if decision.independently_distinguishes(owner){independent[owner].push(hit.evidence);}
        }
    }
    // Share the existing paragraph membership index rather than a new
    // name-run parser. A neighbor-only recommendation does not resolve
    // a competing recipient composition inside the same observed block.
    // Independently corroborated links remain eligible even when other
    // hypotheses in that block are still unresolved.
    let mut groups=HashMap::<usize,Vec<usize>>::new();
    for (owner,&a) in anchors.iter().enumerate(){
        groups.entry(events[a].paragraph).or_default().push(owner);
    }
    let mut blocked=Vec::<(usize,usize,Vec<usize>)>::new();
    for (owner,relations) in linked.iter().enumerate(){
        for &source in relations{
            if !matches!(events[source].kind,"address"|"phone"|"mobile"){continue;}
            let decision=&delivery_assessments[source];
            if decision.constrained||!independent[owner].is_empty(){continue;}
            let Some(&anchor)=anchors.get(owner)else{continue;};
            let mut rivals=groups.get(&events[anchor].paragraph).into_iter().flatten().copied()
                .chain(decision.separating.iter().copied()).filter(|&other|
                    other!=owner&&decision.eligible(other)&&
                    (independent[other].is_empty()||decision.separating.contains(&other)))
                .collect::<Vec<_>>();
            rivals.sort_unstable();
            rivals.dedup();
            // An alternative must preserve all compatible independent
            // links, not merely explain this source in isolation. If the
            // rival already has a distinct destination and both original
            // edges strictly prefer their own owners, moving this source
            // there either loses an established edge or makes both edges
            // worse on the original source scores. Learned ranking alone
            // cannot discharge this guard. Reuse the existing destination
            // constraint and preserve independently supported links.
            rivals.retain(|&other|{
                !decision.preserves_source_dominance(owner,other)||!linked[other].iter().any(|&j|
                    incompatible_destinations(&events[source],&events[j])&&
                    delivery_assessments[j].preserves_source_dominance(other,owner))
            });
            if !rivals.is_empty(){blocked.push((source,owner,rivals));}
        }
    }
    for (source,owner,rivals) in &blocked{
        owners[*source]=None;
        linked[*owner].retain(|i|i!=source);
        if let Some(log)=trace.as_mut(){
            log.push(json!({"kind":"recipientCompositionConflict","sourceByte":events[*source].start,
                "candidateRecipient":owner,"competingRecipients":rivals,
                "candidateScores":&delivery_assessments[*source].scores,
                "confirmationBlocked":true,"reason":"indistinguishable_record_compositions"}));
        }
    }
     // An independently explicit name is preserved for review when
    // discovery is incomplete. It does not by itself prove an order.
    let explicit_partial=shared_features.is_none()&&explicit.iter().any(|&v|v);
    let shared_destinations=if common_order{
        if graph_size==1{vec![0]}
        else{anchors.iter().enumerate().filter_map(|(i,&a)|
            (explicit[i]||matches!(events[a].kind,"address"|"phone"|"mobile")).then_some(i)).collect()}
    }else{Vec::new()};
    // A representative is not independent proof of its own existence.
    // In a multi-candidate document, an address/contact alternative
    // must retain an additional source relation before projection.
    // A lone partial delivery remains editable via the existing route.
    let composition_supported=linked.iter().enumerate().map(|(i,edges)|
        edges.iter().any(|&e|graph_size==1||candidate_anchors.get(i).copied()!=Some(e)))
        .collect::<Vec<_>>();
    // Existence of a shipment and the type of its representative are
    // separate conclusions. An unresolved name may locate a delivery
    // composition, but only independent established edges can confirm
    // that composition, and the name itself remains unassigned.
    let supported_composition=composition_supported.iter().enumerate().map(|(i,&supported)|
        supported&&(type_confirmed.get(i).copied().unwrap_or(true)||
            independent[i].iter().any(|&e|candidate_anchors.get(i).copied()!=Some(e))))
        .collect::<Vec<_>>();
    let has_order_relation=supported_composition.iter().any(|&supported|supported)||
        shared_destinations.iter().any(|&i|type_confirmed.get(i).copied().unwrap_or(true));
    let manual_document=!has_order_relation&&!explicit_partial;
    let mut next_recipient=0;
    let candidate_to_recipient=(0..graph_size).map(|i|{
        let present=supported_composition[i]||
            shared_destinations.contains(&i)&&type_confirmed.get(i).copied().unwrap_or(true)||
            explicit.get(i).copied().unwrap_or(false);
        if manual_document||!present{return None;}
        let result=next_recipient;
        next_recipient+=1;
        Some(result)
    }).collect::<Vec<_>>();

    let competitions=delivery_assessments.into_iter().chain(product_assessments)
        .filter_map(|assessment|assessment.competition).collect();
    CompositionEvaluation{delivery_index,owners,conflict,addresses,contact_conflict_sources,
        product_owners,detached_owners,detached_assessments,independent,linked,explicit,
        type_confirmed,shared_destinations,composition_supported,supported_composition,
        candidate_to_recipient,manual_document,competitions}
}
// Compare a fused composition with each evidence-driven split using the
// same evaluated links. A split is not confirmed merely by reducing a
// conflict or filling additional slots: both children must have independent
// links and preserve independent source relationships, not merely the
// conclusions of the fused graph.
// A lost inferred link can be reconsidered only inside the parent and
// only when the expanded anchors no longer establish a unique local
// relationship. Explicit record membership is a source constraint.
fn split_preserves_owner_link(old_owner:usize,new_owner:Option<usize>,parent:usize,
    first:usize,second:usize,base_anchors:&[usize],candidate_anchors:&[usize],
    explicit_parent_link:bool,independent_child_link:bool,
    independently_local:impl FnOnce()->bool)->bool{
    if old_owner!=parent{
        return new_owner.is_some_and(|o|base_anchors.get(old_owner)==candidate_anchors.get(o));
    }
    if explicit_parent_link{return new_owner==Some(first);}
    match new_owner{
        Some(o) if o==first=>true,
        Some(o) if o==second=>independent_child_link,
        Some(_)=>false,
        None=>!independently_local(),
    }
}
fn split_preserves_relations(base:&CompositionEvaluation,base_links:&HashMap<usize,usize>,base_anchors:&[usize],
    candidate:&CompositionEvaluation,candidate_anchors:&[usize],candidate_reps:&[Vec<usize>],
    parent:usize,source:usize,conflicting:&[usize],events:&[Evidence],
    rows:&[SelectedRecord<'_,'_>],shared:Option<&features::DocumentFeatures<'_,'_,'_>>)->bool{
    let Some(first)=candidate_anchors.iter().position(|&a|a==base_anchors[parent])else{return false;};
    let Some(second)=candidate_anchors.iter().position(|&a|a==source)else{return false;};
    let supported=|owner:usize|candidate.candidate_to_recipient[owner].is_some()&&
        !candidate.conflict[owner]&&candidate.contact_conflict_sources[owner].is_empty()&&
        candidate.independent[owner].iter().any(|&i|
            !candidate_reps[owner].contains(&i)&&candidate.linked[owner].contains(&i));
    if !supported(first)||!supported(second){return false;}
    let links=candidate.confirmed_links();
    // Distinct conflicting values must actually be represented by the
    // proposed children, not discarded or reassigned to another order.
    if !conflicting.iter().all(|i|links.get(i).is_some_and(|&o|o==first||o==second))||
        ![first,second].iter().all(|o|conflicting.iter().any(|i|links.get(i)==Some(o))){
        return false;
    }
    for (&evidence,&owner) in base_links{
        let new_owner=links.get(&evidence).copied();
        // Do not treat the index's sole-representative shortcut or
        // the single-recipient fallback as explicit written membership.
        let explicit_parent_link=owner==parent&&
            (evidence==base_anchors[parent]||
                explicit_recipient_anchor(base_anchors,events,evidence,rows)==Some(parent));
        if !split_preserves_owner_link(owner,new_owner,parent,first,second,
            base_anchors,candidate_anchors,explicit_parent_link,
            candidate.independent[second].contains(&evidence),||{
                local_delivery_owner(candidate_anchors,events,evidence,
                    &candidate.delivery_index.cycles,shared)
                    .is_some_and(|o|o==first||o==second)
            }){return false;}
    }
    // A detached quantity's provisional recipient is not its actual
    // item relationship. Inside the conflicting parent, permit the
    // same evaluator to reconsider or withhold it. The shared item
    // plan below protects independently established pairs. An unrelated
    // recipient is outside this split's scope.
    for (i,&old) in base.detached_owners.iter().enumerate(){
        let Some(owner)=old.filter(|&o|base.candidate_to_recipient[o].is_some())else{continue;};
        let other=candidate.detached_owners[i]
            .filter(|&o|candidate.candidate_to_recipient[o].is_some());
        if owner==parent{
            if other.is_some_and(|o|o!=first&&o!=second){return false;}
        }else if other.is_none_or(|o|base_anchors.get(owner)!=candidate_anchors.get(o)){
            return false;
        }
    }
    // Keep every unrelated accepted composition and its constraints.
    for (owner,&anchor) in base_anchors.iter().enumerate(){
        if owner==parent{continue;}
        let Some(other)=candidate_anchors.iter().position(|&a|a==anchor)else{return false;};
        if base.candidate_to_recipient[owner].is_some()!=candidate.candidate_to_recipient[other].is_some()||
            (!base.conflict[owner]&&candidate.conflict[other])||
            (base.contact_conflict_sources[owner].is_empty()&&!candidate.contact_conflict_sources[other].is_empty()){
            return false;
        }
    }
    true
}
fn compare_conflicting_compositions(anchors:&mut Vec<usize>,representatives:&mut Vec<Vec<usize>>,
    events:&[Evidence],rows:&[SelectedRecord<'_,'_>],product_hits:&[ProductHit],
    provisional:&HashSet<usize>,geometry:&SourceGeometry<'_>,
    shared:Option<&features::DocumentFeatures<'_,'_,'_>>,cycles:Option<&features::DeliveryCycles>,
    trace:&mut Option<Vec<Value>>,profile:weights::Profile,replay:Option<&learning_profile::ReplayPolicy<'_>>)->CompositionEvaluation{
    // Ordinary documents run the original graph exactly once. Alternative
    // graphs are evaluated only when the original field constraints expose
    // incompatible values. Reuse the collected source and feature view.
    let mut base_trace=trace.as_ref().map(|_|Vec::new());
    let base=evaluate_composition(anchors,representatives,events,rows,product_hits,
        provisional,geometry,shared,cycles,&mut base_trace,profile,replay);
    let mut comparisons=trace.as_ref().map(|_|Vec::new());
    let mut winning=None;
    let mut multiple=false;
    // The fused graph's confirmed links are invariant across all splits.
    // Build this index lazily only for a conflicting document.
    let mut base_links=None;
    let mut base_quantities=None;
    let mut independent_quantities=None;
    let mut quantity_scores=HashMap::new();
    if shared.is_some(){
        'parents: for parent in 0..anchors.len(){
            let mut conflicting=Vec::new();
            if base.conflict[parent]{conflicting.extend(base.addresses[parent].iter().copied());}
            conflicting.extend(base.contact_conflict_sources[parent].iter().copied());
            if conflicting.is_empty(){continue;}
            for &source in &conflicting{
                if anchors.contains(&source)||explicit_recipient_anchor(anchors,events,source,rows).is_some(){
                    continue;
                }
                let mut split_anchors=anchors.clone();
                let mut split_reps=representatives.clone();
                for reps in &mut split_reps{reps.retain(|&i|i!=source);}
                let at=split_anchors.partition_point(|&i|events[i].start<events[source].start);
                split_anchors.insert(at,source);
                split_reps.insert(at,vec![source]);
                let mut split_trace=trace.as_ref().map(|_|Vec::new());
                let split=evaluate_composition(&split_anchors,&split_reps,events,rows,product_hits,
                    provisional,geometry,shared,cycles,&mut split_trace,profile,replay);
                let base_links=base_links.get_or_insert_with(||base.confirmed_links());
                let structural_viable=split_preserves_relations(&base,base_links,anchors,&split,&split_anchors,&split_reps,
                    parent,source,&conflicting,events,rows,shared);
                // Only structurally viable conflicts need an item plan.
                // Reuse scores across alternatives; normal documents
                // still evaluate their final item plan exactly once.
                let quantity_viable=if structural_viable{
                    let original=base_quantities.get_or_insert_with(||composition_quantity_plan(
                        &base,product_hits,events,geometry,shared,profile,&mut quantity_scores));
                    let alternative=composition_quantity_plan(&split,product_hits,events,
                        geometry,shared,profile,&mut quantity_scores);
                    let allowed=split_quantity_rows(&base,anchors,&split,&split_anchors,parent,source);
                    Some(split_preserves_item_quantities(original,&alternative,&allowed,
                        &base.candidate_to_recipient[parent].into_iter().collect::<Vec<_>>(),product_hits,|hit,quantity|{
                            independent_quantities.get_or_insert_with(||independent_quantity_pairs(
                                product_hits,events,geometry,shared,profile,&mut quantity_scores))
                                .contains(&(hit,quantity))
                        }))
                }else{None};
                let viable=structural_viable&&quantity_viable==Some(true);
                if let Some(log)=comparisons.as_mut(){
                    log.push(json!({"kind":"recipientPartitionAlternative",
                        "fusedAnchorByte":events[anchors[parent]].start,"splitAnchorByte":events[source].start,
                        "conflictingSources":&conflicting,"preservesIndependentRelations":structural_viable,
                        "preservesItemQuantityRelations":quantity_viable}));
                }
                if viable{
                    if winning.is_some(){
                        multiple=true;
                        // No later alternative can restore uniqueness.
                        // Keep exhaustive diagnostics only in trace mode.
                        if trace.is_none(){break 'parents;}
                    }else{winning=Some((split_anchors,split_reps,split,split_trace));}
                }
            }
        }
    }
    let selected=!multiple&&winning.is_some();
    if let Some(log)=trace.as_mut(){
        if let Some(entries)=comparisons{
            if !entries.is_empty(){
                log.extend(entries);
                log.push(json!({"kind":"recipientPartitionDecision","splitSelected":selected,
                    "multipleSupportedAlternatives":multiple}));
            }
        }
    }
    if selected{
        let (next_anchors,next_reps,next,next_trace)=winning.expect("unique supported partition");
        *anchors=next_anchors;
        *representatives=next_reps;
        if let (Some(log),Some(entries))=(trace.as_mut(),next_trace){log.extend(entries);}
        next
    }else{
        if let (Some(log),Some(entries))=(trace.as_mut(),base_trace){log.extend(entries);}
        base
    }
}
// Compare local role/representative alternatives using the same full
// document composition evaluator. A lexical rank or provisional name
// cannot veto an independent delivery hypothesis. Compare source links,
// not recipient counts, and do not multiply unrelated alternatives.
fn independent_composition_links(composition:&CompositionEvaluation,anchors:&[usize],
    events:&[Evidence],shared:Option<&features::DocumentFeatures<'_,'_,'_>>)
    ->HashMap<usize,usize>{
    let mut links=HashMap::new();
    for (owner,sources) in composition.independent.iter().enumerate(){
        let Some(&anchor)=anchors.get(owner)else{continue;};
        if composition.candidate_to_recipient[owner].is_none(){continue;}
        for &source in sources{
            if source==anchor||!composition.linked[owner].contains(&source){continue;}
            if anchors.len()==1&&!same_delivery_block(&composition.delivery_index.cycles,
                events,anchor,source,shared){continue;}
            links.insert(source,anchor);
        }
    }
    links
}
// A different coordinate for the same delivery is not a gained or
// lost independent source relationship. Compare the other sources
// against the corresponding composition, without counting either
// of its representative coordinates as a new vote.
fn compare_recipient_role_links(base:&HashMap<usize,usize>,next:&HashMap<usize,usize>,
    source:usize,replaced:Option<usize>)->(bool,bool){
    let preserves=base.iter().all(|(&e,&a)|{
        if e==source&&replaced==Some(a){return true;}
        next.get(&e)==Some(&if replaced==Some(a){source}else{a})
    });
    let new_relation=next.iter().any(|(&e,&a)|a==source&&
        replaced!=Some(e)&&e!=source&&!base.contains_key(&e));
    (preserves,new_relation)
}
// Compare the name's relation to the same delivery fields, using
// independently supported *other* named compositions as written-order
// observations. The candidate itself cannot vote for its own pattern.
// Repeated agreement is evidence, not a mandatory layout or a new
// numerical threshold. Reuse the approved directional contribution.
fn recipient_name_pattern_improves(base:&CompositionEvaluation,anchors:&[usize],
    next:&CompositionEvaluation,next_anchors:&[usize],events:&[Evidence],
    source:usize,replaced:Option<usize>,conflicting_sources:&HashSet<usize>,
    profile:weights::Profile)->bool{
    if events[source].kind!="name"{return false;}
    let role=|kind:&str|match kind{"address"=>Some(0),"phone"|"mobile"=>Some(1),
        "product"=>Some(2),_=>None};
    let mut observations=[[0usize;2];3];
    for (owner,&anchor) in anchors.iter().enumerate(){
        if replaced==Some(anchor)||events[anchor].kind!="name"||
            !base.type_confirmed[owner]||base.candidate_to_recipient[owner].is_none(){continue;}
        let mut order=[0u8;3];
        for &e in &base.independent[owner]{
            if !base.linked[owner].contains(&e)||conflicting_sources.contains(&e){continue;}
            if let Some(r)=role(events[e].kind){
                if events[anchor].start!=events[e].start{
                    order[r]|=if events[anchor].start<events[e].start{1}else{2};
                }
            }
        }
        for (r,&v) in order.iter().enumerate(){
            if v&1!=0{observations[r][0]+=1;}
            if v&2!=0{observations[r][1]+=1;}
        }
    }
    let directions=observations.map(|[before,after]|match (before,after){
        (n,0) if n>=2=>Some(true),
        (0,n) if n>=2=>Some(false),
        _=>None
    });
    let Some(owner)=next_anchors.iter().position(|&a|a==source)else{return false;};
    // A former address/contact coordinate is still written material.
    // Its order can support a name role, not a new shipment. Require
    // a retained, independently established non-conflicting relation.
    let retained_coordinate=replaced.filter(|&old|{
        if !matches!(events[old].kind,"address"|"phone"|"mobile")||
            !next.linked[owner].contains(&old){return false;}
        let Some(previous)=anchors.iter().position(|&a|a==old)else{return false;};
        base.candidate_to_recipient[previous].is_some()&&
            base.independent[previous].iter().any(|&e|
                e!=old&&e!=source&&!conflicting_sources.contains(&e)&&
                base.linked[previous].contains(&e)&&next.linked[owner].contains(&e))
    });
    let mut stronger=false;
    for e in next.independent[owner].iter().copied()
        .chain(retained_coordinate.filter(|old|!next.independent[owner].contains(old))){
        if e==source||(replaced==Some(e)&&retained_coordinate!=Some(e))||
            conflicting_sources.contains(&e)||!next.linked[owner].contains(&e){continue;}
        let Some(expected)=role(events[e].kind).and_then(|r|directions[r])else{continue;};
        let actual=events[source].start<events[e].start;
        if actual!=expected{return false;}
        let old_match=replaced.is_some_and(|old|events[old].kind=="name"&&
            (events[old].start<events[e].start)==expected);
        stronger|=profile.observed_direction(true)>profile.observed_direction(old_match);
    }
    stronger
}
// Reuse the cached lexical probe of a competing name span. Do not
// parse the document again or treat a name as a product simply because
// a category word occurs inside it. A registered identity is a candidate;
// its actual independent order quantity is evaluated in the common graph.
fn competing_product_roles<'a>(raw:&'a str,events:&[Evidence],hits:&[ProductHit],
    search:&ProductSearch<'a,'_>,trace:bool,profile:weights::Profile)->Vec<(usize,Evidence,ProductHit)>{
    let mut result=Vec::new();
    for (source,name) in events.iter().enumerate(){
        if name.kind!="name"||name.reason=="명시적 수취인 이름"||
            hits.iter().any(|h|FieldTypeCandidate::overlaps((name.start,name.end),
                (events[h.evidence].start,events[h.evidence].end)))||
            events.iter().any(|e|matches!(e.kind,"address"|"phone"|"mobile"|"quantity"|"note")&&
                FieldTypeCandidate::overlaps((name.start,name.end),(e.start,e.end))){
            continue;
        }
        let Some(term)=raw.get(name.start..name.end)else{continue;};
        let Some(probe)=search.probes.get(term)else{continue;};
        let mut registered=false;
        model::visit_occurrences(&probe.hypotheses,|kind,_,_,_|
            registered|=matches!(kind,"registered"|"alias"));
        if !registered{continue;}
        let evaluated=if search.trace==trace&&search.profile==profile{
            probe.evaluated.clone().unwrap_or_else(||
                evaluate_product_relations(term,&probe.hypotheses,trace,profile))
        }else{evaluate_product_relations(term,&probe.hypotheses,trace,profile)};
        let decision=evaluated.decision;
        // Product identity and source role are separate decisions. A
        // registered occurrence with unresolved SKU candidates must
        // still compete for its independent quantity/delivery relation.
        // Do not select one candidate's span when identities disagree.
        let identity_confirmed=decision["productId"].as_str().is_some_and(|id|!id.is_empty());
        let span=decision["evidence"]["start"].as_u64()
            .zip(decision["evidence"]["end"].as_u64()).map(|(a,b)|(a as usize,b as usize));
        let (a,b)=if identity_confirmed{
            let Some(span)=span else{continue;};
            span
        }else{
            if !decision["productCandidates"].as_array().is_some_and(|c|!c.is_empty()){
                continue;
            }
            // Preserve the independently proposed original field extent.
            // SKU candidates do not replace this source-role hypothesis.
            (0,term.len())
        };
        if a>=b||term.get(a..b).is_none(){continue;}
        let mut evidence=name.clone();
        evidence.kind="product";
        evidence.start=name.start+a;evidence.end=name.start+b;
        evidence.reason="배송 및 수량 공동 평가에서 선택된 상품";
        let hit=ProductHit{source_condition:None,source_input:None,evidence:source,source_start:name.start,line:name.line,
            raw:term.to_owned(),decision,identity_candidates:evaluated.relations,
            quantity_roles:vec![],quantities:vec![],scope:ItemScope::Individual,each:false};
        result.push((source,evidence,hit));
    }
    result
}
// An accepted local alternative is still a hypothesis until all
// compatible changes have been evaluated together. Keep its original
// source coordinates and actual projected relations, not a score sum.
struct RoleComposition {
    source:usize,
    anchors:Vec<usize>,
    representatives:Vec<Vec<usize>>,
    provisional:HashSet<usize>,
    hits:Vec<ProductHit>,
    evaluation:CompositionEvaluation,
    trace:Option<Vec<Value>>,
    events:Option<Vec<Evidence>>,
}
type RoleRelations=HashMap<(u8,usize,usize),usize>;
fn projected_role_relations(c:&CompositionEvaluation,anchors:&[usize],hits:&[ProductHit],
    events:&[Evidence],geometry:&SourceGeometry<'_>,
    shared:Option<&features::DocumentFeatures<'_,'_,'_>>,profile:weights::Profile,
    existing_plan:Option<&ItemQuantityPlan>)->RoleRelations{
    let mut out=HashMap::new();
    for (i,&a) in anchors.iter().enumerate(){
        if c.candidate_to_recipient[i].is_some(){
            out.insert((0,a,0),usize::from(c.type_confirmed[i]));
        }
    }
    for (e,owner) in c.confirmed_links(){
        if let Some(&a)=anchors.get(owner){out.insert((1,e,0),a);}
    }
    let computed;
    let plan=if let Some(plan)=existing_plan{plan}else{
        computed=composition_quantity_plan(c,hits,events,geometry,shared,profile,&mut HashMap::new());
        &computed
    };
    let projected=anchors.iter().enumerate().filter_map(|(i,&a)|
        c.candidate_to_recipient[i].map(|_|a)).collect::<Vec<_>>();
    for (i,h) in hits.iter().enumerate(){
        for &(row,item) in &plan.attachments[i]{
            let a=projected[row];
            out.insert((2,h.evidence,a),plan.quantity_links[row][item].map_or(0,|q|q+1));
        }
    }
    out
}
// Merge changes against one immutable baseline. Agreement on a change
// is not two votes. Opposite values for the same source are a genuine
// conflict. No ordering of candidates can change the merged result.
fn merge_role_delta<K:std::hash::Hash+Eq+Clone,V:PartialEq+Clone>(
    base:&HashMap<K,V>,candidate:&HashMap<K,V>,changes:&mut HashMap<K,Option<V>>)->bool{
    for key in base.keys().chain(candidate.keys()){
        if base.get(key)==candidate.get(key){continue;}
        let value=candidate.get(key).cloned();
        if changes.get(key).is_some_and(|old|old!=&value){return false;}
        changes.insert(key.clone(),value);
    }
    true
}
fn apply_role_delta<K:std::hash::Hash+Eq,V>(base:&mut HashMap<K,V>,changes:HashMap<K,Option<V>>){
    for (key,value) in changes{
        if let Some(value)=value{base.insert(key,value);}else{base.remove(&key);}
    }
}
fn merge_recipient_role_compositions(base:&CompositionEvaluation,anchors:&[usize],
    representatives:&[Vec<usize>],events:&[Evidence],hits:&[ProductHit],provisional:&HashSet<usize>,
    alternatives:&[RoleComposition],rows:&[SelectedRecord<'_,'_>],geometry:&SourceGeometry<'_>,
    shared:Option<&features::DocumentFeatures<'_,'_,'_>>,trace:bool,
    profile:weights::Profile,base_plan:Option<&ItemQuantityPlan>,replay:Option<&learning_profile::ReplayPolicy<'_>>)->Option<RoleComposition>{
    let reps=|a:&[usize],r:&[Vec<usize>]|a.iter().copied().zip(r.iter().cloned()).collect::<HashMap<_,_>>();
    let item_map=|h:&[ProductHit]|h.iter().cloned().map(|h|(h.evidence,h)).collect::<HashMap<_,_>>();
    let pending=|p:&HashSet<usize>|p.iter().copied().map(|i|(i,())).collect::<HashMap<_,_>>();
    let mut anchor_map=reps(anchors,representatives);
    let mut hit_map=item_map(hits);
    let mut pending_map=pending(provisional);
    let mut expected=projected_role_relations(base,anchors,hits,events,geometry,shared,profile,base_plan);
    let mut anchor_delta=HashMap::new();
    let mut hit_delta=HashMap::new();
    let mut pending_delta=HashMap::new();
    let mut relation_delta=HashMap::new();
    let mut event_delta=HashMap::<usize,Evidence>::new();
    for alt in alternatives{
        let alt_events=alt.events.as_deref().unwrap_or(events);
        // Forward alternatives remove a competing hit only in the
        // evaluation view; the original source remains available for review.
        if !merge_role_delta(&anchor_map,&reps(&alt.anchors,&alt.representatives),&mut anchor_delta)||
            !merge_role_delta(&hit_map,&item_map(&alt.hits),&mut hit_delta)||
            !merge_role_delta(&pending_map,&pending(&alt.provisional),&mut pending_delta)||
            !merge_role_delta(&expected,&projected_role_relations(&alt.evaluation,
                &alt.anchors,&alt.hits,alt_events,geometry,shared,profile,None),&mut relation_delta){
            return None;
        }
        for (i,e) in alt_events.iter().enumerate(){
            if e==&events[i]{continue;}
            if event_delta.get(&i).is_some_and(|old|old!=e){return None;}
            event_delta.insert(i,e.clone());
        }
    }
    apply_role_delta(&mut anchor_map,anchor_delta);
    apply_role_delta(&mut hit_map,hit_delta);
    apply_role_delta(&mut pending_map,pending_delta);
    apply_role_delta(&mut expected,relation_delta);
    let mut next_events=events.to_vec();
    for (i,e) in event_delta{next_events[i]=e;}
    let mut next_anchors=anchor_map.keys().copied().collect::<Vec<_>>();
    next_anchors.sort_by_key(|&i|(next_events[i].start,i));
    let next_reps=next_anchors.iter().map(|i|anchor_map.remove(i).unwrap()).collect::<Vec<_>>();
    // Retain original item order for the common-order inheritance rule.
    // New items use the same insertion position as a single reverse role.
    let mut next_hits=hits.iter().filter_map(|h|hit_map.remove(&h.evidence)).collect::<Vec<_>>();
    let mut added=hit_map.into_values().collect::<Vec<_>>();
    added.sort_by_key(|h|(h.source_start,h.evidence));
    for hit in added{
        let at=next_hits.partition_point(|h|h.source_start<hit.source_start);
        next_hits.insert(at,hit);
    }
    let next_provisional=pending_map.into_keys().collect::<HashSet<_>>();
    let mut evaluation_events=next_events.clone();
    for h in hits{
        if !next_hits.iter().any(|other|other.evidence==h.evidence){
            evaluation_events[h.evidence].kind="unknown";
        }
    }
    // Check actual overlapping source consumption before comparing
    // relations. Two different roles cannot consume the same characters.
    for &a in &next_anchors{
        if evaluation_events[a].kind!="name"{continue;}
        if next_hits.iter().any(|h|{
            let p=&evaluation_events[h.evidence];
            FieldTypeCandidate::overlaps((evaluation_events[a].start,evaluation_events[a].end),(p.start,p.end))
        }){return None;}
    }
    let excluded=next_hits.iter().flat_map(|h|h.quantities.iter().copied()
        .chain((!h.scope.is_individual()).then_some(h.evidence))).chain(next_provisional.iter().copied())
        .collect::<HashSet<_>>();
    let cycles=shared.and_then(|f|f.delivery_cycles(&evaluation_events,&excluded));
    let mut next_trace=trace.then(Vec::new);
    let next=evaluate_composition(&next_anchors,&next_reps,&evaluation_events,rows,&next_hits,
        &next_provisional,geometry,shared,cycles.as_ref(),&mut next_trace,profile,replay);
    // The combined graph must actually reproduce the compatible
    // relation changes, including quantity endpoints. Neither local
    // viability nor the sum of local ranks authorizes the combination.
    if projected_role_relations(&next,&next_anchors,&next_hits,&evaluation_events,
        geometry,shared,profile,None)!=expected{return None;}
    Some(RoleComposition{source:alternatives[0].source,anchors:next_anchors,
        representatives:next_reps,provisional:next_provisional,hits:next_hits,
        evaluation:next,trace:next_trace,events:Some(next_events)})
}
// Evaluate a connected set of product-role hypotheses in the same
// unprojected graph. A written item may have a missing quantity.
// Positive independent item/delivery evidence and actual item/count
// evidence are different relations. Unrelated established links and
// explicit membership remain constraints; a quantity cannot be used twice.
fn evaluate_product_role_group(base:&CompositionEvaluation,anchors:&[usize],
    events:&[Evidence],rows:&[SelectedRecord<'_,'_>],hits:&[ProductHit],
    provisional:&HashSet<usize>,reconsidered:&HashSet<usize>,
    roles:&[(usize,Evidence,ProductHit)],base_links:&HashMap<usize,usize>,
    base_pairs:&HashSet<(usize,usize)>,base_plan:&ItemQuantityPlan,
    geometry:&SourceGeometry<'_>,shared:Option<&features::DocumentFeatures<'_,'_,'_>>,
    trace:bool,profile:weights::Profile,replay:Option<&learning_profile::ReplayPolicy<'_>>)->(Option<RoleComposition>,bool,bool,bool,bool){
    let changed=roles.iter().map(|(source,_,_)|*source).collect::<HashSet<_>>();
    if changed.len()!=roles.len(){return (None,false,false,false,false);}
    let mut next_events=events.to_vec();
    let mut next_hits=hits.to_vec();
    let mut next_provisional=provisional.clone();
    for (source,evidence,hit) in roles{
        next_events[*source]=evidence.clone();
        let at=next_hits.partition_point(|h|h.source_start<hit.source_start);
        next_hits.insert(at,hit.clone());
        next_provisional.remove(source);
    }
    let excluded=next_hits.iter().flat_map(|h|h.quantities.iter().copied()
        .chain((!h.scope.is_individual()).then_some(h.evidence))).chain(next_provisional.iter().copied())
        .collect::<HashSet<_>>();
    let next_cycles=shared.and_then(|f|f.delivery_cycles(&next_events,&excluded));
    let names=recipient_name_candidates(&next_events).into_iter()
        .filter(|i|!reconsidered.contains(i)).collect();
    let mut next_trace=trace.then(Vec::new);
    let (next_anchors,next_reps)=recipient_composition_anchors(&next_events,names,
        &next_provisional,rows,&next_hits,shared,next_cycles.as_ref(),&mut next_trace);
    let next=evaluate_composition(&next_anchors,&next_reps,&next_events,rows,&next_hits,
        &next_provisional,geometry,shared,next_cycles.as_ref(),&mut next_trace,profile,replay);
    let mut next_scores=HashMap::new();
    let next_plan=composition_quantity_plan(&next,&next_hits,&next_events,
        geometry,shared,profile,&mut next_scores);
    let next_pairs=independent_quantity_pairs(&next_hits,&next_events,geometry,
        shared,profile,&mut next_scores);
    let mut targets=HashMap::new();
    let mut actual_pairs=true;
    let mut role_supported=true;
    for (source,_,hit) in roles{
        let j=next_hits.iter().position(|h|h.evidence==*source).expect("role item");
        let actual=next_plan.attachments[j].iter().any(|&(owner,item)|
            next_plan.quantity_links[owner][item].is_some_and(|q|next_pairs.contains(&(j,q))));
        let target=next.product_owners[j].filter(|&i|next.candidate_to_recipient[i].is_some()&&
            !next.conflict[i]&&next.contact_conflict_sources[i].is_empty());
        actual_pairs&=actual&&target.is_some();
        // An absent or unresolved quantity is not negative type evidence.
        // A literal registered identity can instead be supported by an
        // independent local delivery relation. Do not infer a count, or
        // overwrite an already established name merely from a catalog match.
        // Alias-only/name conflicts still need independent corroboration.
        let local_item=target.is_some_and(|i|{
            let anchor=next_anchors[i];
            let established_name=anchors.iter().position(|&a|a==*source)
                .is_some_and(|old|base.candidate_to_recipient[old].is_some());
            let independent_destination=next.explicit[i]||next.independent[i].iter().any(|&e|
                e!=*source&&matches!(next_events[e].kind,"address"|"phone"|"mobile")&&
                same_delivery_block(&next.delivery_index.cycles,&next_events,anchor,e,shared))
                ||matches!(next_events[anchor].kind,"address"|"phone"|"mobile");
            !established_name&&hit.decision["match"]["kind"]=="NAME"&&
                hit.decision["productId"].as_str().is_some_and(|id|!id.is_empty())&&
                independent_destination&&next.independent[i].contains(source)&&
                same_delivery_block(&next.delivery_index.cycles,&next_events,*source,anchor,shared)
        });
        if let Some(i)=target{targets.insert(*source,next_anchors[i]);}
        role_supported&=target.is_some()&&(actual||local_item);
    }
    let next_links=next.confirmed_links();
    let next_independent=independent_composition_links(&next,&next_anchors,&next_events,shared);
    let preserves=base_links.iter().all(|(&e,&old)|{
        if changed.contains(&e){return true;}
        let actual=next_links.get(&e).and_then(|&i|next_anchors.get(i)).copied();
        if !changed.contains(&old){return actual==Some(old);}
        let explicit=anchors.iter().position(|&a|a==old)
            .is_some_and(|i|explicit_recipient_anchor(anchors,events,e,rows)==Some(i));
        !explicit&&actual.is_some()&&actual.as_ref()==targets.get(&old)&&
            next_independent.get(&e)==actual.as_ref()
    })&&anchors.iter().enumerate().all(|(i,&a)|
        changed.contains(&a)||base.candidate_to_recipient[i].is_none()||
        next_anchors.iter().position(|&b|a==b).is_some_and(|j|
            next.candidate_to_recipient[j].is_some()&&
            (base.conflict[i]||!next.conflict[j])&&
            (!base.contact_conflict_sources[i].is_empty()||next.contact_conflict_sources[j].is_empty())));
    let quantity_preserved=hits.iter().enumerate().all(|(i,h)|
        base_plan.attachments[i].iter().all(|&(owner,item)|{
            let Some(q)=base_plan.quantity_links[owner][item]else{return true;};
            if !h.quantities.contains(&q)&&!base_pairs.contains(&(i,q)){return true;}
            let Some(j)=next_hits.iter().position(|other|other.evidence==h.evidence)else{return false;};
            next_plan.attachments[j].iter().any(|&(o,k)|next_plan.quantity_links[o][k]==Some(q))
        }));
    let result=(role_supported&&preserves&&quantity_preserved).then(||RoleComposition{
        source:roles[0].0,anchors:next_anchors,representatives:next_reps,
        provisional:next_provisional,hits:next_hits,evaluation:next,trace:next_trace,
        events:Some(next_events)});
    (result,actual_pairs,role_supported,preserves,quantity_preserved)
}
fn related_product_role_groups(roles:&[(usize,Evidence,ProductHit)],events:&[Evidence],
    cycles:&[Option<usize>],shared:Option<&features::DocumentFeatures<'_,'_,'_>>)
    ->Vec<Vec<(usize,Evidence,ProductHit)>>{
    let mut seen=HashSet::new();
    let mut groups=Vec::new();
    for i in 0..roles.len(){
        if !seen.insert(i){continue;}
        let mut members=vec![i];
        let mut cursor=0;
        while cursor<members.len(){
            let a=roles[members[cursor]].0;
            cursor+=1;
            for j in 0..roles.len(){
                if !seen.contains(&j)&&same_delivery_block(cycles,events,a,roles[j].0,shared){
                    seen.insert(j);
                    members.push(j);
                }
            }
        }
        groups.push(members.into_iter().map(|j|roles[j].clone()).collect());
    }
    groups
}
fn compare_recipient_alternatives(anchors:&mut Vec<usize>,representatives:&mut Vec<Vec<usize>>,
    events:&mut Vec<Evidence>,rows:&[SelectedRecord<'_,'_>],hits:&mut Vec<ProductHit>,
    provisional:&mut HashSet<usize>,reconsidered:&HashSet<usize>,
    reverse_roles:Vec<(usize,Evidence,ProductHit)>,geometry:&SourceGeometry<'_>,
    shared:Option<&features::DocumentFeatures<'_,'_,'_>>,cycles:Option<&features::DeliveryCycles>,
    trace:&mut Option<Vec<Value>>,profile:weights::Profile,replay:Option<&learning_profile::ReplayPolicy<'_>>)->CompositionEvaluation{
    let mut base_trace=trace.as_ref().map(|_|Vec::new());
    let base=compare_conflicting_compositions(anchors,representatives,events,rows,hits,
        provisional,geometry,shared,cycles,&mut base_trace,profile,replay);
    if shared.is_none()||(provisional.is_empty()&&reverse_roles.is_empty()){
        if let (Some(log),Some(entries))=(trace.as_mut(),base_trace){log.extend(entries);}
        return base;
    }
    let cycle_ids=&base.delivery_index.cycles;
    let same_block=|a,b|same_delivery_block(cycle_ids,events,a,b,shared);
    let overlaps=|a:usize,b:usize|events[a].start<events[b].end&&events[b].start<events[a].end;
    let mut proposals=BTreeSet::<(usize,Option<usize>)>::new();
    // A rank-losing name is an alternative, not a second confirmed
    // recipient at the same source. Reuse the already collected span.
    for &name in reconsidered{
        let competing=anchors.iter().copied().filter(|&a|
            overlaps(name,a)||(events[a].kind=="name"&&events[a].line==events[name].line)||
            ((events[a].kind!="name"||provisional.contains(&a))&&same_block(name,a)))
            .collect::<Vec<_>>();
        // A separate written source may support a separate recipient
        // even within the same paragraph. Only overlapping name slots
        // exclude the add hypothesis, not an existing local anchor.
        let same_record=|a:usize,b:usize|rows.iter().any(|selection|{
            let line=&selection.row.line;
            let end=line.start+line.text.len();
            events[a].start>=line.start&&events[a].end<=end&&
                events[b].start>=line.start&&events[b].end<=end
        });
        let incompatible_name=|a:usize|overlaps(name,a)||
            events[a].kind=="name"&&same_record(name,a);
        if !anchors.iter().copied().any(incompatible_name){
            proposals.insert((name,None));
        }
        for &a in &competing{
            if events[a].reason=="명시적 수취인 이름"||
                anchors.iter().any(|&b|b!=a&&incompatible_name(b)){continue;}
            proposals.insert((name,Some(a)));
        }
        if let Some(log)=trace.as_mut(){
            log.push(json!({"kind":"recipientRoleCandidate","sourceByte":events[name].start,
                "proposalCount":proposals.iter().filter(|(source,_)|*source==name).count()}));
        }
    }
    // A provisional name in a block is not a reason to suppress
    // name-free delivery alternatives from the same original fields.
    for &a in anchors.iter().filter(|&&a|provisional.contains(&a)){
        for (source,e) in events.iter().enumerate(){
            if !matches!(e.kind,"address"|"phone"|"mobile")||
                e.reason=="들여쓰기된 상세주소 연속 행"||
                anchors.contains(&source)||!same_block(a,source){continue;}
            if explicit_recipient_anchor(anchors,events,source,rows)
                .is_some_and(|owner|anchors[owner]!=a){continue;}
            proposals.insert((source,Some(a)));
        }
    }
    let base_links=independent_composition_links(&base,anchors,events,shared);
    let mut quantity_scores=HashMap::new();
    let mut independent_pairs=None;
    // Every alternative compares against the same immutable base graph.
    // Compute the base quantity plan lazily at most once, regardless
    // of how many conflicting representative coordinates are considered.
    let mut base_quantity_plan=None;
    let mut viable_roles=Vec::<RoleComposition>::new();
    let mut ambiguous_sources=HashSet::new();
    let mut comparisons=trace.as_ref().map(|_|Vec::new());
    for (source,replaced) in proposals{
        let is_name=events[source].kind=="name";
        // A real, incompatible source role cannot be consumed twice.
        // Compare a competing item interpretation without that item in
        // the alternative graph; preserve actual independent quantities.
        if is_name&&events.iter().enumerate().any(|(i,e)|
            matches!(e.kind,"address"|"phone"|"mobile"|"quantity"|"note")&&overlaps(source,i)){
            if let Some(log)=comparisons.as_mut(){
                log.push(json!({"kind":"recipientRoleAlternative","sourceByte":events[source].start,
                    "sourceKind":events[source].kind,"evaluated":false,
                    "constraint":"overlapping_delivery_or_quantity_source","viable":false}));
            }
            continue;
        }
        let conflicting=hits.iter().enumerate().filter_map(|(i,h)|
            (is_name&&overlaps(source,h.evidence)).then_some(i)).collect::<HashSet<_>>();
        // A tentative item quantity is not a reason to skip the
        // recipient composition evaluation. Compare the alternative
        // first, then protect actual confirmed independent item pairs.
        let protected_item_pair=if conflicting.is_empty(){false}else{
            let pairs=independent_pairs.get_or_insert_with(||independent_quantity_pairs(
                hits,events,geometry,shared,profile,&mut quantity_scores));
            let plan=base_quantity_plan.get_or_insert_with(||
                composition_quantity_plan(&base,hits,events,geometry,shared,profile,&mut quantity_scores));
            conflicting.iter().any(|&i|plan.attachments[i].iter().any(|&(owner,item)|
                plan.quantity_links[owner][item].is_some_and(|quantity|
                    hits[i].quantities.contains(&quantity)||pairs.contains(&(i,quantity)))))
        };
        let mut next_anchors=anchors.clone();
        let mut next_reps=representatives.clone();
        let mut next_provisional=provisional.clone();
        if let Some(old)=replaced{
            let at=next_anchors.iter().position(|&a|a==old).expect("alternative source");
            next_anchors.remove(at);
            next_reps.remove(at);
            if events[old].kind=="name"{next_provisional.insert(old);}
        }
        let at=next_anchors.partition_point(|&a|events[a].start<events[source].start);
        next_anchors.insert(at,source);
        next_reps.insert(at,vec![source]);
        if is_name{next_provisional.remove(&source);}
        let next_hits=hits.iter().enumerate().filter(|(i,_)|!conflicting.contains(i))
            .map(|(_,h)|h.clone()).collect::<Vec<_>>();
        let mut next_events=events.to_vec();
        for &i in &conflicting{next_events[hits[i].evidence].kind="unknown";}
        let excluded=next_hits.iter().flat_map(|h|h.quantities.iter().copied()
            .chain((!h.scope.is_individual()).then_some(h.evidence))).chain(next_provisional.iter().copied())
            .collect::<HashSet<_>>();
        let next_cycles=shared.and_then(|f|f.delivery_cycles(&next_events,&excluded));
        let mut next_trace=trace.as_ref().map(|_|Vec::new());
        let next=evaluate_composition(&next_anchors,&next_reps,&next_events,rows,&next_hits,
            &next_provisional,geometry,shared,next_cycles.as_ref(),&mut next_trace,profile,replay);
        let next_links=independent_composition_links(&next,&next_anchors,&next_events,shared);
        let conflicting_sources=conflicting.iter().map(|&i|hits[i].evidence).collect::<HashSet<_>>();
        let pattern_improves=recipient_name_pattern_improves(&base,anchors,&next,&next_anchors,
            events,source,replaced,&conflicting_sources,profile);
        // A product interpretation of the same source is the competing
        // role, not an unrelated independent relationship to preserve.
        // Only a corroborated name pattern can displace that role, and
        // a confirmed independent product/quantity pair still protects it.
        let comparable_links=base_links.iter().filter(|(e,_)|
            !pattern_improves||!conflicting_sources.contains(*e))
            .map(|(&e,&a)|(e,a)).collect::<HashMap<_,_>>();
        let (_,new_relation)=compare_recipient_role_links(&comparable_links,&next_links,
            source,replaced);
        // Compare actual established membership, not whether the same
        // inferred edge has the same confirmation mechanism in both
        // graphs. A local relation recovered by the competing role
        // may replace a cross-block inference. Explicit membership and
        // independent local relationships remain constraints.
        let confirmed=next.confirmed_links();
        let mut corrected_relations=0usize;
        let mut lost_relations=Vec::new();
        let preserves=comparable_links.iter().all(|(&e,&old_anchor)|{
            if e==source&&replaced==Some(old_anchor){return true;}
            let expected=if replaced==Some(old_anchor){source}else{old_anchor};
            let actual=confirmed.get(&e).and_then(|&i|next_anchors.get(i)).copied();
            if actual==Some(expected){return true;}
            let explicit=anchors.iter().position(|&a|a==old_anchor)
                .is_some_and(|i|explicit_recipient_anchor(anchors,events,e,rows)==Some(i));
            let corrected=!explicit&&actual==Some(source)&&next_links.get(&e)==Some(&source)&&
                events[e].paragraph!=events[old_anchor].paragraph&&
                events[e].paragraph==events[source].paragraph&&
                same_delivery_block(&next.delivery_index.cycles,&next_events,e,source,shared);
            if corrected{corrected_relations+=1;}else{
                lost_relations.push((events[e].start,events[old_anchor].start,
                    actual.map(|a|events[a].start)));
            }
            corrected
        });
        let viable=preserves&&(new_relation||pattern_improves||corrected_relations>0)&&!protected_item_pair&&
            next.candidate_to_recipient[at].is_some()&&
            !next.conflict[at]&&next.contact_conflict_sources[at].is_empty();
        if let Some(log)=comparisons.as_mut(){
            log.push(json!({"kind":"recipientRoleAlternative","sourceByte":events[source].start,
                "sourceKind":events[source].kind,"replacedByte":replaced.map(|a|events[a].start),
                "preservesIndependentRelations":preserves,"newIndependentRelation":new_relation,
                "evaluated":true,"protectedItemQuantity":protected_item_pair,
                "independentNamePatternImproves":pattern_improves,
                "correctedRelations":corrected_relations,"lostRelations":lost_relations,"viable":viable}));
        }
        if viable{
            // Unconfirmed hypotheses are not output records. Two
            // alternative coordinates can yield the same accepted
            // source graph; they do not constitute two different
            // business decisions. Compare the projected endpoints,
            // including item and detached quantity assignments.
            let signature=|c:&CompositionEvaluation,a:&[usize],h:&[ProductHit]|{
                let project=|o:Option<usize>|o.and_then(|i|
                    c.candidate_to_recipient.get(i).copied().flatten().and_then(|_|a.get(i).copied()));
                let accepted=a.iter().enumerate().filter_map(|(i,&anchor)|
                    c.candidate_to_recipient[i].map(|_|anchor)).collect::<Vec<_>>();
                let owners=c.owners.iter().copied().map(project).collect::<Vec<_>>();
                let items=h.iter().zip(&c.product_owners).map(|(hit,&owner)|
                    (hit.evidence,project(owner))).collect::<Vec<_>>();
                let quantities=c.detached_owners.iter().copied().map(project).collect::<Vec<_>>();
                (accepted,owners,items,quantities)
            };
            if let Some(existing)=viable_roles.iter().find(|alt|alt.source==source){
                if signature(&existing.evaluation,&existing.anchors,&existing.hits)!=
                    signature(&next,&next_anchors,&next_hits){
                    ambiguous_sources.insert(source);
                }
            }else{
                viable_roles.push(RoleComposition{source,anchors:next_anchors,representatives:next_reps,
                    provisional:next_provisional,hits:next_hits,evaluation:next,trace:next_trace,events:None});
            }
        }
    }
    // Individual and mutually dependent product roles share exactly
    // the same evaluator. Local failure is not a source exclusion.
    let mut supported_reverse=HashSet::new();
    if !reverse_roles.is_empty(){
        let base_pairs=independent_pairs.get_or_insert_with(||independent_quantity_pairs(
            hits,events,geometry,shared,profile,&mut quantity_scores));
        let base_plan=base_quantity_plan.get_or_insert_with(||composition_quantity_plan(
            &base,hits,events,geometry,shared,profile,&mut quantity_scores));
        for role in &reverse_roles{
            let source=role.0;
            let (result,actual_pair,role_supported,preserves,quantity_preserved)=evaluate_product_role_group(
                &base,anchors,events,rows,hits,provisional,reconsidered,std::slice::from_ref(role),
                &base_links,base_pairs,base_plan,geometry,shared,trace.is_some(),profile,replay);
            if let Some(log)=comparisons.as_mut(){
                log.push(json!({"kind":"recipientRoleAlternative","sourceByte":events[source].start,
                    "sourceKind":"product","evaluated":true,"independentQuantity":actual_pair,
                    "independentItemRole":role_supported,
                    "preservesIndependentRelations":preserves,"preservesItemQuantity":quantity_preserved,
                    "viable":result.is_some()}));
            }
            if let Some(result)=result{
                supported_reverse.insert(source);
                if viable_roles.iter().any(|alt|alt.source==source){ambiguous_sources.insert(source);}
                else{viable_roles.push(result);}
            }
        }
    }
    // Build components from shared delivery context, not arbitrary
    // subsets of the whole document. A group with unresolved members
    // may establish the missing quantities only when evaluated jointly.
    let groups=related_product_role_groups(&reverse_roles,events,cycle_ids,shared);
    let mut dependent_groups=0usize;
    let mut dependent_selected=0usize;
    for group in groups{
        if group.len()<2||group.iter().all(|r|supported_reverse.contains(&r.0)){continue;}
        if group.iter().any(|r|ambiguous_sources.contains(&r.0)){continue;}
        dependent_groups+=1;
        let (result,actual_pair,role_supported,preserves,quantity_preserved)=evaluate_product_role_group(
            &base,anchors,events,rows,hits,provisional,reconsidered,&group,&base_links,
            independent_pairs.as_ref().expect("base pairs"),base_quantity_plan.as_ref().expect("base plan"),
            geometry,shared,trace.is_some(),profile,replay);
        if let Some(log)=comparisons.as_mut(){
            log.push(json!({"kind":"dependentProductRoleComposition",
                "sources":group.iter().map(|r|events[r.0].start).collect::<Vec<_>>(),
                "independentQuantities":actual_pair,"independentItemRoles":role_supported,
                "preservesIndependentRelations":preserves,
                "preservesItemQuantity":quantity_preserved,"viable":result.is_some()}));
        }
        if let Some(result)=result{
            let sources=group.iter().map(|r|r.0).collect::<HashSet<_>>();
            // A supported different name interpretation is an actual
            // conflict, not permission to overwrite it with a group.
            if viable_roles.iter().any(|alt|sources.contains(&alt.source)&&alt.events.is_none()){
                ambiguous_sources.extend(sources);
                continue;
            }
            viable_roles.retain(|alt|!sources.contains(&alt.source));
            dependent_selected+=1;
            viable_roles.push(result);
        }
    }
    // Different viable source changes are not mutually exclusive just
    // because they were originally evaluated against the same base.
    // Combine actual relation deltas and re-evaluate together. A source
    // with incompatible own alternatives is not selected by rank/order.
    let count=viable_roles.len();
    let winning=if ambiguous_sources.is_empty(){
        match count{
            0=>None,
            1=>viable_roles.pop(),
            _=>merge_recipient_role_compositions(&base,anchors,representatives,events,hits,
                provisional,&viable_roles,rows,geometry,shared,trace.is_some(),profile,base_quantity_plan.as_ref(),replay),
        }
    }else{None};
    let ambiguous=!ambiguous_sources.is_empty()||count>1&&winning.is_none();
    if let Some(log)=trace.as_mut(){
        if let Some(entries)=comparisons{log.extend(entries);}
        log.push(json!({"kind":"recipientRoleDecision","alternativeSelected":winning.is_some(),
            "multipleSupportedAlternatives":ambiguous,"viableSourceCount":count,
            "jointCompositionEvaluated":count>1&&ambiguous_sources.is_empty(),
            "jointCompositionSelected":count>1&&winning.is_some(),
            "dependentGroupsEvaluated":dependent_groups,"dependentGroupsSupported":dependent_selected}));
    }
    if let Some(winner)=winning{
        *anchors=winner.anchors;*representatives=winner.representatives;
        *provisional=winner.provisional;*hits=winner.hits;
        if let Some(e)=winner.events{*events=e;}
        if let (Some(log),Some(entries))=(trace.as_mut(),winner.trace){log.extend(entries);}
        return winner.evaluation;
    }
    if let (Some(log),Some(entries))=(trace.as_mut(),base_trace){log.extend(entries);}
    base
}
fn quantity_score(edge:&QuantityEdge,profile:weights::Profile)->(i64,Option<bool>){
    (profile.quantity_link(edge.line_distance,edge.scalar_distance,edge.same_paragraph,edge.repeat),edge.repeat)
}
// Count distinct item hypotheses referring to each original quantity
// before any item is projected. A shared source is not permission for
// whichever item is emitted first to consume it. Explicit per-recipient
// quantities may be reused only by the same common ProductHit.
#[cfg(test)]
fn direct_quantity_claims(hits:&[ProductHit],event_count:usize)->Vec<usize>{
    let mut claims=vec![0;event_count];
    let mut seen=vec![None;event_count];
    for (hit_index,hit) in hits.iter().enumerate(){
        for &source in &hit.quantities{
            if seen[source]!=Some(hit_index){
                claims[source]+=1;
                seen[source]=Some(hit_index);
            }
        }
    }
    claims
}
// A relationship has one source, one item hypothesis, and one score.
// Direct evidence constrains eligible assignments; detached evidence
// competes even with items already supported by direct quantities.
#[derive(Clone,Copy,Debug,PartialEq,Eq,PartialOrd,Ord)]
enum QuantityRelationState{Independent,Competing,Dominated}
#[derive(Clone,Copy)]
struct QuantityEdge{
    source:usize,item:usize,direct:bool,supported:bool,
    state:QuantityRelationState,
    line_distance:usize,scalar_distance:usize,same_paragraph:bool,repeat:Option<bool>,
}
// This replaces the former score-bearing graph assembled by the
// business consumer. Only recommendation/placement uses weights.
struct QuantityCompetition{
    direct:DirectQuantityEvaluation<usize,usize>,
    edges:Vec<QuantityEdge>,
    ineligible:Vec<(usize,usize)>,
    confirmed_direct:Vec<Option<usize>>,
    repeated:HashMap<usize,usize>,
    direct_count:Vec<usize>,
    detached_count:Vec<usize>,
    source_count:HashMap<usize,usize>,
}
// A single direct-relation resolver for all consumers. Preserve every
// non-dominated edge: a competing edge must count against uniqueness
// even if it cannot be selected. Scores are irrelevant to the unique
// independent edge. Endpoint identity is supplied by the common graph.
fn resolve_direct_quantity_graph<I:Copy+Ord,S:Copy>(
    edges:impl IntoIterator<Item=(I,S,QuantityRelationState)>,
    source_claims:impl Fn(S)->usize)->BTreeMap<I,S>{
    let mut items=BTreeMap::<I,Option<(S,QuantityRelationState)>>::new();
    for (item,source,state) in edges{
        if state==QuantityRelationState::Dominated{continue;}
        items.entry(item).and_modify(|slot|*slot=None).or_insert(Some((source,state)));
    }
    items.into_iter().filter_map(|(item,slot)|{
        let (source,state)=slot?;
        (state==QuantityRelationState::Independent&&source_claims(source)==1).then_some((item,source))
    }).collect()
}
// Compare declared order and configuration alternatives against the
// immutable direct graph. Role indices are local to each item context;
// callers may not combine indices from incompatible contexts.
// A dominance proposal is conditional: retain the actual supporting
// relation rather than turning a locally plausible witness into a veto.
fn direct_dominance_candidates<'r,I:Copy+Ord,S:Copy+Ord>(
    edges:&[(I,S,QuantityRelationState,Option<QuantityRoleRef<'r>>)],
    source_claims:impl Fn(S)->usize)->BTreeMap<(I,S),BTreeSet<(I,S)>>{
    let mut declared=BTreeMap::<I,Vec<(S,QuantityRoleRef<'r>)>>::new();
    for &(item,source,state,role) in edges{
        if state==QuantityRelationState::Independent&&source_claims(source)==1{
            if let Some(role)=role.filter(|r|r.2&&!QuantityRoleAlternatives::competes(*r)){
                declared.entry(item).or_default().push((source,role));
            }
        }
    }
    edges.iter().filter_map(|&(item,source,state,role)|{
        if state!=QuantityRelationState::Competing{return None;}
        let weak=role?;
        let witnesses=declared.get(&item)?.iter().filter(|&&(strong,r)|
            strong!=source&&QuantityRoleAlternatives::dominates_roles(r,weak))
            .map(|&(strong,_)|(item,strong)).collect::<BTreeSet<_>>();
        (!witnesses.is_empty()).then_some(((item,source),witnesses))
    }).collect()
}
struct DirectQuantityEvaluation<I:Ord,S:Ord>{
    states:BTreeMap<(I,S),QuantityRelationState>,
    // Only witnesses established without relying on another conditional
    // exclusion. Pre-excluded edges can have independent written reasons.
    dominance:BTreeMap<(I,S),BTreeSet<(I,S)>>,
    confirmed:BTreeMap<I,S>,
}
// One direct competition operation for both consumers. Candidate
// witnesses and all endpoint conflicts are collected before deciding
// any conditional exclusion. No local proof or restoration pass.
fn evaluate_direct_quantity_graph<I:Copy+Ord,S:Copy+Ord>(
    edges:&[(I,S,QuantityRelationState)],
    source_claims:impl Fn(S)->usize,
    positions:impl Fn(I,S)->Option<((usize,usize),(usize,usize))>,
    blocked:impl Fn(I,S)->bool,
    proposed:&BTreeMap<(I,S),BTreeSet<(I,S)>>)->DirectQuantityEvaluation<I,S>{
    #[cfg(test)]
    DIRECT_RELATION_EVALUATIONS.with(|n|n.set(n.get()+1));
    type Extent=(usize,usize);
    let mut states=BTreeMap::<(I,S),QuantityRelationState>::new();
    let mut by_item=BTreeMap::<I,BTreeSet<(I,S)>>::new();
    let mut endpoints=BTreeMap::<(Extent,bool),BTreeSet<(I,S)>>::new();
    for &(item,source,state) in edges{
        let key=(item,source);
        let state=if state==QuantityRelationState::Independent&&blocked(item,source){
            QuantityRelationState::Competing
        }else{state};
        states.entry(key).and_modify(|old|{
            if *old!=state{*old=QuantityRelationState::Competing;}
        }).or_insert(state);
    }
    for (&(item,source),&state) in &states{
        if state==QuantityRelationState::Dominated{continue;}
        let key=(item,source);
        by_item.entry(item).or_default().insert(key);
        // A projected business item envelope is not an independent
        // positioned endpoint (e.g. an unresolved item may carry its
        // whole written field). Only source-supported extents can
        // establish an overlap rival.
        if let Some((target,count))=positions(item,source){
            endpoints.entry((target,true)).or_default().insert(key);
            endpoints.entry((count,false)).or_default().insert(key);
        }
    }
    // Work only on intersecting positioned endpoints. Equal extents of
    // the same role are one endpoint, not independent overlap rivals.
    let extents=endpoints.keys().copied().collect::<Vec<_>>();
    let mut overlaps=BTreeMap::<(I,S),BTreeSet<(I,S)>>::new();
    for (i,&a) in extents.iter().enumerate(){
        for &b in &extents[i+1..]{
            if b.0.0>=a.0.1{break;}
            if !FieldTypeCandidate::overlaps(a.0,b.0){continue;}
            for &left in &endpoints[&a]{
                for &right in &endpoints[&b]{
                    overlaps.entry(left).or_default().insert(right);
                    overlaps.entry(right).or_default().insert(left);
                }
            }
        }
    }
    let mut targets=BTreeMap::<(I,S),BTreeSet<(I,S)>>::new();
    for (&weak,witnesses) in proposed{
        if states.get(&weak)!=Some(&QuantityRelationState::Competing){continue;}
        for &strong in witnesses{
            if strong!=weak&&states.get(&strong)==Some(&QuantityRelationState::Independent){
                targets.entry(strong).or_default().insert(weak);
            }
        }
    }
    let mut dominance=BTreeMap::<(I,S),BTreeSet<(I,S)>>::new();
    for (&strong,weak) in &targets{
        // A witness must survive all independent rivals, including
        // those in other item slots. It can explain its own conditional
        // alternatives but may not rely on another witness's exclusion.
        // This conservative proof rule has no cyclic self-justification.
        if source_claims(strong.1)!=1||
            by_item.get(&strong.0).into_iter().flatten().any(|r|*r!=strong&&!weak.contains(r))||
            overlaps.get(&strong).into_iter().flatten().any(|r|!weak.contains(r)){continue;}
        for &r in weak{dominance.entry(r).or_default().insert(strong);}
    }
    for key in dominance.keys(){states.insert(*key,QuantityRelationState::Dominated);}
    let conflicts=states.iter().filter_map(|(&key,&state)|
        (state==QuantityRelationState::Independent&&overlaps.get(&key).into_iter().flatten().any(|r|
            states.get(r)!=Some(&QuantityRelationState::Dominated))).then_some(key)).collect::<Vec<_>>();
    for key in conflicts{states.insert(key,QuantityRelationState::Competing);}
    let confirmed=resolve_direct_quantity_graph(states.iter().map(|(&(i,s),&state)|(i,s,state)),source_claims);
    debug_assert!(dominance.values().flatten().all(|&(i,s)|confirmed.get(&i)==Some(&s)));
    DirectQuantityEvaluation{states,dominance,confirmed}
}
fn update_quantity_best(best:&mut Option<(i64,Option<usize>)>,score:i64,candidate:usize){
    match *best{
        Some((previous,_)) if previous>score=>{},
        Some((previous,_)) if previous==score=>*best=Some((score,None)),
        _=>*best=Some((score,Some(candidate))),
    }
}
// Compare a repeated written product/quantity relation with the broad
// paragraph hypothesis. A paragraph alone supports every detached
// edge; a complete alternating sequence supplies a more specific
// source relationship. Both written directions are possible. A
// missing, repeated or competing slot remains ambiguous rather than
// being assigned merely because a count is still unused.
fn repeated_item_quantity_relations(hits:&[ProductHit],planned:&[usize],events:&[Evidence],
    standalone:&[usize],claims:&[usize],edges:&[QuantityEdge],
    confirmed_direct:&[Option<usize>],references:&[Vec<usize>])->HashMap<usize,usize>{
    let mut blocks=std::collections::BTreeMap::<usize,Vec<(usize,bool,usize)>>::new();
    let mut quantities=standalone.iter().copied().collect::<BTreeSet<_>>();
    for (item,&index) in planned.iter().enumerate(){
        let h=&hits[index];
        let e=&events[h.evidence];
        blocks.entry(e.paragraph).or_default().push((e.start,true,item));
        quantities.extend(references[index].iter().copied());
    }
    for q in quantities{
        let e=&events[q];
        blocks.entry(e.paragraph).or_default().push((e.start,false,q));
    }
    // The same edge states govern every written relation. A genuinely
    // competing direct order slot remains a local pattern boundary.
    // A dominated configuration rival is not an unresolved order slot.
    let blocked_items=edges.iter().filter(|e|e.direct&&e.state==QuantityRelationState::Competing)
        .map(|e|e.item).collect::<HashSet<_>>();
    let blocked_counts=blocked_items.iter().flat_map(|&i|
        references[planned[i]].iter().copied())
        .collect::<HashSet<_>>();
    // Direct confirmation belongs to the common relationship evaluator.
    // Repetition consumes its result; it never re-evaluates direct slots.
    let dominated_owner=edges.iter().filter(|e|e.direct&&
        e.state==QuantityRelationState::Dominated&&claims[e.source]==1)
        .map(|e|(e.source,e.item)).collect::<HashMap<_,_>>();
    let anchor_owners=confirmed_direct.iter().enumerate()
        .filter_map(|(item,&source)|source.map(|source|(source,item)))
        .collect::<HashMap<_,_>>();
    // A dominated source may appear before, inside or after its
    // independently confirmed pair. It belongs to that pair only
    // when the original events are contiguous in the same paragraph.
    // Unresolved roles never enter an anchored group.
    let anchor_item=|token:(usize,bool,usize)|{
        if token.1{
            confirmed_direct[token.2].map(|_|token.2)
        }else{
            anchor_owners.get(&token.2).copied().or_else(||
                dominated_owner.get(&token.2).copied()
                    .filter(|&item|confirmed_direct[item].is_some()))
        }
    };
    let mut pairs=HashMap::new();
    for (_,mut block) in blocks{
        block.sort_unstable();
        for run in block.split(|&(_,product,index)|if product{
            blocked_items.contains(&index)
        }else{blocked_counts.contains(&index)}){
            if run.len()<4{continue;}
            let mut direction=None;
            let mut local=Vec::new();
            let mut cursor=0;
            let mut valid=true;
            while cursor<run.len(){
                // Consume one complete anchored pair as a single
                // observed relation, without deleting any source event.
                // Its own dominated occurrences can surround the pair;
                // a foreign or unresolved token always ends the group.
                let (first,second,next)=if let Some(owner)=anchor_item(run[cursor]){
                    let mut members=[None;2];
                    let mut count=0;
                    let mut next=cursor;
                    while next<run.len()&&anchor_item(run[next])==Some(owner){
                        let token=run[next];
                        if token.1||confirmed_direct[owner]==Some(token.2){
                            let Some(slot)=members.get_mut(count)else{valid=false;break;};
                            *slot=Some(token);
                            count+=1;
                        }
                        next+=1;
                    }
                    if !valid{break;}
                    let [Some(first),Some(second)]=members else{valid=false;break;};
                    (first,second,next)
                }else{
                    let Some(second)=run.get(cursor+1).copied()else{valid=false;break;};
                    if anchor_item(second).is_some(){valid=false;break;}
                    (run[cursor],second,cursor+2)
                };
                if first.1==second.1||first.0>=second.0||
                    direction.is_some_and(|d|d!=first.1){
                    valid=false;break;
                }
                direction=Some(first.1);
                let (item,source)=if first.1{(first.2,second.2)}else{(second.2,first.2)};
                let hit=&hits[planned[item]];
                let p=&events[hit.evidence];
                let q=&events[source];
                let supported_direct=confirmed_direct[item]==Some(source);
                let supported_detached=references[planned[item]].is_empty()&&
                    claims[source]==0&&standalone.contains(&source);
                if hit.scope.is_common()||!q.value.parse::<i64>().is_ok_and(|v|v>0)||
                    FieldTypeCandidate::overlaps((p.start,p.end),(q.start,q.end))||
                    !(supported_direct||supported_detached){
                    valid=false;break;
                }
                local.push((item,source));
                cursor=next;
            }
            if valid&&local.len()>=2{pairs.extend(local);}
        }
    }
    pairs
}
// Consume an already evaluated partition only if the entire written
// direct component and the semantic role observations match. A business
// display envelope, different field scope or a shared count is not a
// reason to substitute a different condition's proof.
fn project_common_direct(view:&PartitionRelationEvaluation,requests:&[(usize,Vec<usize>)],
    hits:&[ProductHit],planned:&[usize],events:&[Evidence],claims:&[usize])
    ->Option<DirectQuantityEvaluation<usize,usize>>{
    // The source view evaluates the original role input directly.
    // A different logical slot still requires its own competition.
    if requests.iter().map(|(_,sources)|sources.len()).sum::<usize>()!=view.direct.states.len(){return None;}
    let mut mapping=BTreeMap::new();
    let counts=&view.claims;
    for (item,source) in requests.iter().flat_map(|(item,sources)|
        sources.iter().map(move |&source|(*item,source))){
        let hit=&hits[planned[item]];
        let state=if hit.relation_role(source,events).is_some_and(QuantityRoleAlternatives::competes){
            QuantityRelationState::Competing
        }else{QuantityRelationState::Independent};
        let p=&events[hit.evidence];
        let q=&events[source];
        if p.line!=view.line||q.line!=view.line{return None;}
        let target=(p.start,p.end);let count=(q.start,q.end);
        let key=(target,count);
        if counts.get(&count).map_or(0,BTreeSet::len)!=claims[source]||
            !view.direct.states.contains_key(&key)||
            view.input.disputed.contains(&count)||source_pair_blocked(&view.input.boundaries,target,count)||
            source_pair_blocked(&view.input.conditional_boundaries,target,count){
            return None;
        }
        // A real source projection references the exact shared input
        // that generated this view. Do not reconstruct and compare a
        // second catalog/role graph to establish its identity.
        let same_input=match (&view.input.source_input,&hit.source_input){
            (Some(a),Some(b))=>Arc::ptr_eq(a,b),
            (None,None)=>false,
            _=>return None,
        };
        if view.input.source_input.is_some()&&!same_input{return None;}
        let mut found=false;
        for context in view.input.contexts.iter().filter(|c|c.target==target&&c.roles.contains_key(&count)){
            let role=&context.roles[&count];
            if context.extent.0!=hit.source_start||
                (if role.competes_as_configuration(){QuantityRelationState::Competing}
                    else{QuantityRelationState::Independent})!=state{return None;}
            if !same_input{
                // Synthetic legacy fixtures have no document source
                // reference. Retain the full original integrity check.
                let (observations,indices)=QuantitySourceContext::canonical_roles(
                    hit.relation_candidates().iter().enumerate(),hit.source_start);
                let canonical=|role:&[usize]|{
                    let mut v=role.iter().filter_map(|i|indices.get(i).copied()).collect::<Vec<_>>();
                    v.sort_unstable();v.dedup();v
                };
                let (order,configuration,declared)=hit.relation_role(source,events).map(|(order,configuration,declared)|
                    (canonical(order),canonical(configuration),declared)).unwrap_or_default();
                if context.observations!=observations||
                    role.order!=order||role.configuration!=configuration||role.declared_order!=declared{
                    return None;
                }
            }
            found=true;
        }
        if !found||mapping.insert(key,(item,source)).is_some(){return None;}
    }
    // The old projected graph has logical endpoints. Reuse only
    // conditions without an additional positioned overlap constraint.
    let extents=mapping.keys().flat_map(|&(t,s)|[(t,true),(s,false)]).collect::<BTreeSet<_>>();
    let spans=extents.into_iter().collect::<Vec<_>>();
    if spans.iter().enumerate().any(|(i,(a,_))|spans[i+1..].iter()
        .any(|(b,_)|FieldTypeCandidate::overlaps(*a,*b))){return None;}
    let states=view.direct.states.iter().map(|(k,&v)|(mapping[k],v)).collect();
    let dominance=view.direct.dominance.iter().map(|(k,w)|(mapping[k],w.iter().map(|v|mapping[v]).collect())).collect();
    let confirmed=view.direct.confirmed.iter().map(|(&t,&s)|mapping[&(t,s)]).collect();
    Some(DirectQuantityEvaluation{states,dominance,confirmed})
}
fn direct_order_eligible(hit:&ProductHit,quantity:&Evidence)->bool{
    (!hit.scope.is_common()||hit.each)&&quantity.value.parse::<i64>().is_ok_and(|v|v>0)
}
fn evaluate_quantity_relationships(hits:&[ProductHit],planned:&[usize],events:&[Evidence],
    claims:&[usize],references:&[Vec<usize>],standalone:&[usize],recipient:usize,
    trace:&mut Option<Vec<Value>>,geometry:&SourceGeometry<'_>,
    features:Option<&features::DocumentFeatures<'_,'_,'_>>,profile:weights::Profile,
    scores:&mut HashMap<(usize,usize),(i64,Option<bool>)>)->Vec<Option<usize>>{
    if planned.is_empty(){return Vec::new();}
    // Only the common owner constructs the unweighted direct,
    // detached and repeated competition. The business consumer
    // recommends and places items under the established weights.
    let common=features.and_then(|f|f.document.source_relations.get());
    let QuantityCompetition{direct:evaluated,edges,ineligible,confirmed_direct,repeated:repeated_pairs,
        direct_count,detached_count,source_count}=
        DocumentRelationEvaluation::quantity_competition(common,hits,planned,events,claims,references,standalone,geometry,features);
    for (item,source) in ineligible{
        if let Some(log)=trace.as_mut(){
            let hit=&hits[planned[item]];
            let product=&events[hit.evidence];let quantity=&events[source];
            log.push(json!({"kind":"quantityLink","productStartByte":product.start,
                "startByte":quantity.start,"endByte":quantity.end,"recipient":recipient,
                "normalizedScore":null,"weightVersion":profile.version,"weightProfile":profile.id,
                "scoreRole":"competitive","eligible":false,"recommended":false,"selected":false,
                "explicitEach":hit.each,"common":hit.scope.is_common(),
                "competingItemClaims":claims[source],"ambiguous":claims[source]>1}));
        }
    }
    let mut direct_best=vec![None;planned.len()];
    let mut detached_best=vec![None;planned.len()];
    let mut source_best=HashMap::<usize,Option<(i64,Option<usize>)>>::new();
    let scored=edges.into_iter().map(|edge|{
        let hit=&hits[planned[edge.item]];
        let (score,_)=*scores.entry((hit.evidence,edge.source)).or_insert_with(||quantity_score(&edge,profile));
        (edge,score)
    }).collect::<Vec<_>>();
    for &(edge,score) in &scored{
        if edge.direct{
            if edge.state==QuantityRelationState::Dominated{continue;}
            update_quantity_best(&mut direct_best[edge.item],score,edge.source);
        }else{
            update_quantity_best(&mut detached_best[edge.item],score,edge.source);
            update_quantity_best(source_best.entry(edge.source).or_default(),score,edge.item);
        }
    }
    let mut selected=confirmed_direct;
    for (edge,score) in scored{
        let hit=&hits[planned[edge.item]];
        let is_dominated=edge.state==QuantityRelationState::Dominated;
        let recommended=if is_dominated{false}else if edge.direct{
            direct_best[edge.item].and_then(|(_,i)|i)==Some(edge.source)
        }else{
            detached_best[edge.item].and_then(|(_,i)|i)==Some(edge.source)&&
                source_best.get(&edge.source).copied().flatten().and_then(|(_,i)|i)==Some(edge.item)
        };
        let repeated=repeated_pairs.get(&edge.item)==Some(&edge.source);
        let confirmed=if edge.direct{
            // A detached edge cannot overwrite this direct slot:
            // its confirmation below requires direct_count == 0.
            selected[edge.item]==Some(edge.source)
        }else{
            (references[planned[edge.item]].is_empty()||(hit.scope.is_common()&&!hit.each))&&
                direct_count[edge.item]==0&&edge.supported&&
                (repeated||
                    (!repeated_pairs.contains_key(&edge.item)&&
                        !repeated_pairs.values().any(|&q|q==edge.source)&&
                        recommended&&detached_count[edge.item]==1&&source_count.get(&edge.source)==Some(&1)))
        };
        if confirmed&&!edge.direct{selected[edge.item]=Some(edge.source);}
        if let Some(log)=trace.as_mut(){
            log.push(json!({"kind":if edge.direct{"quantityLink"}else{"detachedQuantityLink"},
                "productStartByte":events[hit.evidence].start,
                "candidateProduct":{"startByte":events[hit.evidence].start,"endByte":events[hit.evidence].end},
                "startByte":events[edge.source].start,"endByte":events[edge.source].end,
                "recipient":recipient,"candidateItem":edge.item,"normalizedScore":score,
                "weightVersion":profile.version,"weightProfile":profile.id,
                "scoreRole":"competitive","eligible":edge.supported,
                "relationshipSupported":edge.supported,"recommended":!is_dominated&&(recommended||repeated),"selected":confirmed,
                "dominatedByDeclaredOrder":evaluated.dominance.contains_key(&(edge.item,edge.source)),
                "repeatedItemQuantityRelation":repeated,
                "explicitEach":hit.each,"common":hit.scope.is_common(),"competingItemClaims":claims[edge.source],
                "ambiguous":if edge.direct{edge.state==QuantityRelationState::Competing||direct_count[edge.item]>1||claims[edge.source]>1}
                    else{!repeated&&(detached_count[edge.item]>1||source_count.get(&edge.source).copied().unwrap_or(0)>1)}}));
        }
    }
    selected
}
// Evaluate the actual projected item/quantity relations from an immutable
// composition. Reuse exactly the same plan for alternatives and output.
struct ItemQuantityPlan{
    attachments:Vec<Vec<(usize,usize)>>,
    quantity_links:Vec<Vec<Option<usize>>>,
}
fn plan_item_quantities(hits:&[ProductHit],events:&[Evidence],recipient_count:usize,
    product_owners:&[Option<usize>],detached_owners:&[Option<usize>],
    trace:&mut Option<Vec<Value>>,geometry:&SourceGeometry<'_>,
    shared:Option<&features::DocumentFeatures<'_,'_,'_>>,profile:weights::Profile,
    scores:&mut HashMap<(usize,usize),(i64,Option<bool>)>)->ItemQuantityPlan{
    let (references,claims)=DocumentRelationEvaluation::quantity_claims(hits,events);
    let mut item_hits=vec![Vec::<usize>::new();recipient_count];
    let mut attachments=vec![Vec::<(usize,usize)>::new();hits.len()];
    // Explicit common-order defaults use the final independent item
    // relations, never a temporarily empty output vector. Keep the
    // established individual-order override; evaluate every declared
    // common item against the same immutable recipient scope.
    let independent_items=hits.iter().enumerate().filter_map(|(i,h)|
        if h.scope.is_individual(){product_owners[i]}else{None}).collect::<HashSet<_>>();
    let common_scope=(0..recipient_count).filter(|idx|
        !independent_items.contains(idx)).collect::<Vec<_>>();
    for (hit_index,hit) in hits.iter().enumerate(){
        let attach_to=match hit.scope{
            ItemScope::Common=>common_scope.clone(),
            ItemScope::Individual=>product_owners[hit_index].into_iter().collect(),
            ItemScope::Competing=>Vec::new(),
        };
        for idx in attach_to{
            attachments[hit_index].push((idx,item_hits[idx].len()));
            item_hits[idx].push(hit_index);
        }
    }
    let mut standalone=vec![Vec::<usize>::new();recipient_count];
    for (i,e) in events.iter().enumerate(){
        if claims[i]==0&&e.kind=="quantity"&&e.item_id.is_none()&&
            e.value.parse::<i64>().is_ok_and(|v|v>0){
            if let Some(owner)=detached_owners[i]{standalone[owner].push(i);}
        }
    }
    let quantity_links=item_hits.iter().enumerate().map(|(idx,items)|
        evaluate_quantity_relationships(hits,items,events,&claims,&references,
            &standalone[idx],idx,trace,geometry,shared,profile,scores)).collect();
    ItemQuantityPlan{attachments,quantity_links}
}
fn composition_quantity_plan(composition:&CompositionEvaluation,hits:&[ProductHit],
    events:&[Evidence],geometry:&SourceGeometry<'_>,
    shared:Option<&features::DocumentFeatures<'_,'_,'_>>,profile:weights::Profile,
    scores:&mut HashMap<(usize,usize),(i64,Option<bool>)>)->ItemQuantityPlan{
    let project=|owner:Option<usize>|owner.and_then(|i|
        composition.candidate_to_recipient.get(i).copied().flatten());
    let products=composition.product_owners.iter().copied().map(project).collect::<Vec<_>>();
    let detached=composition.detached_owners.iter().copied().map(project).collect::<Vec<_>>();
    let count=composition.candidate_to_recipient.iter().flatten().count();
    plan_item_quantities(hits,events,count,&products,&detached,&mut None,
        geometry,shared,profile,scores)
}
// Reuse the existing quantity evaluator without the original recipient
// partition. A detached relation can be independent of that partition
// only if it survives competition with every discovered item and
// detached source, with actual paragraph/repeat support. Singleton
// fallback alone cannot prove a relationship. This is lazy and only
// used for a lost inferred link in an otherwise viable split.
fn independent_quantity_pairs(hits:&[ProductHit],events:&[Evidence],geometry:&SourceGeometry<'_>,
    shared:Option<&features::DocumentFeatures<'_,'_,'_>>,profile:weights::Profile,
    scores:&mut HashMap<(usize,usize),(i64,Option<bool>)>)->HashSet<(usize,usize)>{
    let (references,claims)=DocumentRelationEvaluation::quantity_claims(hits,events);
    let product_lines=hits.iter().map(|hit|hit.line).collect::<HashSet<_>>();
    let planned=(0..hits.len()).filter(|&i|hits[i].scope.is_individual()).collect::<Vec<_>>();
    let standalone=events.iter().enumerate().filter_map(|(i,e)|
        (e.kind=="quantity"&&claims[i]==0&&e.item_id.is_none()&&
            !product_lines.contains(&e.line)&&e.value.parse::<i64>().is_ok_and(|v|v>0))
            .then_some(i)).collect::<Vec<_>>();
    evaluate_quantity_relationships(hits,&planned,events,&claims,&references,&standalone,0,
        &mut None,geometry,shared,profile,scores).into_iter().enumerate()
        .filter_map(|(index,source)|{
            let source=source?;
            let hit=planned[index];
            let item=&hits[hit];
            let product=&events[item.evidence];
            let actual_structure=product.paragraph==events[source].paragraph||
                scores.get(&(item.evidence,source)).is_some_and(|&(_,repeat)|repeat==Some(true));
            actual_structure.then_some((hit,source))
        }).collect()
}
// Protect explicit direct pairs and independently supported detached
// pairs, not every conclusion of the fused hypothesis. Common items
// inherit their recipient scope from the existing projection policy;
// a changed inheritance within the split is not a hard source link.
fn split_preserves_item_quantities(base:&ItemQuantityPlan,split:&ItemQuantityPlan,
    allowed_rows:&[Vec<usize>],affected_rows:&[usize],hits:&[ProductHit],
    mut independently_supported:impl FnMut(usize,usize)->bool)->bool{
    base.attachments.iter().enumerate().all(|(hit,attachments)|
        attachments.iter().all(|&(row,item)|{
            let Some(source)=base.quantity_links[row][item]else{return true;};
            let preserved=split.attachments[hit].iter().any(|&(other,other_item)|
                allowed_rows[row].contains(&other)&&split.quantity_links[other][other_item]==Some(source));
            if preserved{return true;}
            if !affected_rows.contains(&row){return false;}
            let product=&hits[hit];
            if product.scope.is_common(){return true;}
            !product.quantities.contains(&source)&&!independently_supported(hit,source)
        }))
}
fn split_quantity_rows(base:&CompositionEvaluation,base_anchors:&[usize],
    split:&CompositionEvaluation,split_anchors:&[usize],parent:usize,source:usize)->Vec<Vec<usize>>{
    let mut allowed=vec![Vec::new();base.candidate_to_recipient.iter().flatten().count()];
    for (owner,&anchor) in base_anchors.iter().enumerate(){
        let Some(row)=base.candidate_to_recipient[owner]else{continue;};
        for (other,&other_anchor) in split_anchors.iter().enumerate(){
            if other_anchor==anchor||(owner==parent&&other_anchor==source){
                if let Some(next)=split.candidate_to_recipient[other]{allowed[row].push(next);}
            }
        }
    }
    // The existing anonymous fallback can have one projected row even
    // without an anchor. No named split is considered for that graph.
    allowed
}
/// Original TypeScript resolvePrice for the recognition Item shape.
/// The separate pricing migration remains authoritative for business rules.
fn legacy_recognition_price(v: &Value,client: Option<&Value>) -> Value {
    let Some(client)=client.filter(|c|
        c.get("id").and_then(Value::as_str).map_or(false,|id|!id.is_empty()))
    else {return Value::Null;};
    let tier=client.get("tier").and_then(Value::as_str).unwrap_or("");
    let price=if tier=="special" {
        let overrides=client.get("overrides");
        let variant_id=v.get("id").and_then(Value::as_str).unwrap_or("");
        let override_price=overrides.and_then(|o|o.get(variant_id))
            .filter(|x|!x.is_null());
        let prior=v.get("legacyIds").and_then(Value::as_array)
            .into_iter().flatten().find_map(|id|
                overrides.and_then(|o|o.get(id.as_str().unwrap_or("")))
                    .filter(|x|!x.is_null()));
        override_price.or(prior).or_else(||v.get("wholesale"))
    } else {v.get(tier)};
    let chosen=price.cloned().unwrap_or(Value::Null);
    if chosen.as_f64()==Some(0.0) {Value::Null} else {chosen}
}
/// Port of src/domain.ts::itemFromProduct and parser.ts single-sale-unit rule.
/// No inferred sale option or color without registered evidence.
fn apply_registered_item(
    item: &mut Value,state: &Value,client: Option<&Value>,explicit: &str
) {
    let Some(pid)=item.get("productId").and_then(Value::as_str) else {return;};
    let Some(p)=model::products(state).into_iter()
        .find(|p|p.get("id").and_then(Value::as_str)==Some(pid)) else{return;};
    let variants=p.get("variants").and_then(Value::as_array);
    let default_color=p.get("defaultColor").and_then(Value::as_str).unwrap_or("");
    let color_conflict=item.get("colorConflict").and_then(Value::as_bool)==Some(true);
    let selected_color=if color_conflict{""}else if explicit.is_empty(){default_color}else{explicit};
    let color=model::norm_color(selected_color);
    let chosen=if color_conflict{None}else{model::single_sale_variant(p,Some(&color))};
    let mut name=p.get("name").and_then(Value::as_str)
        .or_else(||p.get("code").and_then(Value::as_str)).unwrap_or("")
        .trim().to_owned();
    if variants.map_or(false,|v|v.len()>1) {
        if let Some(option)=chosen.and_then(|v|v.get("option")).and_then(Value::as_str)
            .filter(|s|!s.trim().is_empty()){
            name.push_str(" / ");
            name.push_str(option.trim());
        }
    }
    if variants.map_or(false,|xs|xs.iter().any(|v|
        v.get("source").and_then(Value::as_str)==Some("DEMO")))
        && !name.starts_with("[가상] ") {
        name=format!("[가상] {name}");
    }
    item["name"]=json!(name);
    item["color"]=json!(color);
    item["variantId"]=chosen.and_then(|v|v.get("id"))
        .cloned().unwrap_or(Value::Null);
    item["defaulted"]=json!(explicit.is_empty()&&!color_conflict);
    item["url"]=json!(chosen.and_then(|v|v.get("url"))
        .and_then(Value::as_str).unwrap_or(""));
    item["origin"]=p.get("origin").cloned()
        .unwrap_or(json!("FACTORY"));
    if let Some(catalog)=p.get("catalog"){item["catalog"]=catalog.clone();}
    item["unitPrice"]=chosen.map_or(Value::Null,|v|legacy_recognition_price(v,client));
    let mut issues:Vec<String>=item.get("issues").and_then(Value::as_array)
        .into_iter().flatten().filter_map(Value::as_str)
        .map(str::to_owned).collect();
    let invalid_color=p.get("colorStatus").and_then(Value::as_str)==Some("MISSING")
        || (p.get("saleUnit").and_then(Value::as_bool)!=Some(true)
            && ["색상 미표기",""].contains(&default_color));
    let missing_configuration=chosen.map_or(false,|v| {
        ["가방","바퀴"].iter().any(|token| {
            let pattern=regex::Regex::new(&format!(
                r"{token}\s*(?:미포함|포함|미장착|장착|없음|있음)"
            )).expect("configuration label");
            variants.into_iter().flatten().any(|other|
                pattern.is_match(other.get("option").and_then(Value::as_str).unwrap_or("")))
            && !pattern.is_match(v.get("option").and_then(Value::as_str).unwrap_or(""))
        })
    });
    let issue=if color_conflict{
        Some("발주서 색상 상충; 색상 확인 필요")
    }else if chosen.is_some() {
        if explicit.is_empty() && invalid_color {
            Some("기본 색상 확인 필요")
        } else if missing_configuration {
            Some("가방 또는 바퀴 포함 / 미포함 정보 확인 필요")
        } else {None}
    } else if p.get("requiresOption").and_then(Value::as_bool)==Some(true) {
        Some("상품 구성 미확정 / 판매 구성을 확인하세요")
    } else {
        Some("등록된 독립 상품을 다시 선택하세요")
    };
    if let Some(issue)=issue {
        if !issues.iter().any(|s|s==issue){issues.push(issue.to_owned());}
    }
    item["issues"]=json!(issues);
}

/// Product label colors use src/product-models.ts::colorLabel, which is
/// intentionally different from src/domain.ts::normalizeColor. This is a
/// display-only mapping; SKU selection continues to use canonical colors.
fn ts_candidate_color_label(value: &str) -> String {
    let lower=value.trim().to_lowercase();
    match lower.as_str() {
        "gold"|"골드"=>"골드".to_owned(),
        "rose gold"|"로즈골드"=>"로즈골드".to_owned(),
        "cosmo black"|"cosmoblack"|"코스모블랙"=>"코스모블랙".to_owned(),
        "black"|"검정"|"블랙"=>"블랙".to_owned(),
        "gray"|"grey"|"회색"|"그레이"=>"그레이".to_owned(),
        "brown"|"브라운"=>"브라운".to_owned(),
        "white"|"흰색"|"화이트"=>"화이트".to_owned(),
        "clear"|"클리어"=>"클리어".to_owned(),
        "frost"|"frosted"|"프로스트"=>"프로스트".to_owned(),
        "silver"=>"실버".to_owned(),
        "blue"=>"블루".to_owned(),
        "red"=>"레드".to_owned(),
        "색상 미표기"=>"".to_owned(),
        _=>value.to_owned(),
    }
}

/// Recover the parseLegacy-local product row without reassigning any
/// evidence. "name/phone" and table columns stay in original evidence,
/// but are not part of the Product Item.raw field.
fn ts_product_display<'a>(
    hit: &'a ProductHit, events: &[Evidence]
) -> (&'a str, usize) {
    let source=hit.raw.as_str();
    let trim_span=|begin:usize,end:usize|->(&'a str,usize) {
        let end=end.min(source.len());
        if begin>end || !source.is_char_boundary(begin) ||
            !source.is_char_boundary(end) {return (source,0);}
        let part=&source[begin..end];
        let trimmed=part.trim();
        let leading=part.find(trimmed).unwrap_or(0);
        (trimmed,begin+leading)
    };
    // A normalized spreadsheet line: item code is the second pipe cell.
    // The original parseLegacy creates that cell as a separate item line.
    if source.matches('|').count()>=4 {
        let bars:Vec<usize>=source.match_indices('|').map(|(i,_)|i).collect();
        if bars.len()>1 {
            // A numeric first column is only the line number. The TS
            // source retains the entire order row in that format.
            // A descriptive first column followed by a SKU in column 2
            // denotes the actual product field (sample 19: BB-3).
            let first=source[..bars[0]].trim();
            let numbered=!first.is_empty()
                && first.chars().all(|c|c.is_ascii_digit());
            if !numbered {
                let (cell,offset)=trim_span(bars[0]+1,bars[1]);
                if !cell.is_empty() && cell.chars().any(|c|c.is_alphabetic()) {
                    return (cell,offset);
                }
            }
        }
    }
    // The vertical column separator introduces recipient information.
    if let Some(separator)=source.find('ㅣ') {
        let (part,offset)=trim_span(0,separator);
        if !part.is_empty(){return (part,offset);}
    }
    // Mixed product+quantity+recipient+phone on one line, as in
    // original sample 18: only the product span through its quantity
    // belongs to the local Item, not the separate recipient/contact.
    let has_contact=regex::Regex::new(concat!(
        r"(?:050\d|01[016789]|02|0[3-6]\d|070)[\s().-]*\d{3,4}[\s().-]*\d{4}"
    )).expect("contact in mixed product").is_match(source);
    if has_contact && hit.quantities.len()==1 {
        let item_start=events[hit.evidence].start.saturating_sub(hit.source_start);
        let quantity_end=events[hit.quantities[0]].end.saturating_sub(hit.source_start);
        let (part,offset)=trim_span(item_start,quantity_end);
        if !part.is_empty(){return (part,offset);}
    }
    (source,0)
}

/// A standalone dispatch instruction with an explicit calendar date is
/// delivery evidence, not a product, quantity, or new recipient. Keep the
/// wording intact: do not infer a year or convert dispatch into arrival.
fn dated_dispatch_instruction(text:&str)->bool{
    static RE:std::sync::OnceLock<Regex>=std::sync::OnceLock::new();
    let re=RE.get_or_init(||Regex::new(concat!(
        r"^\s*(?:[※*■>-]+\s*)?(?:발송\s*(?:요청일|예정일|일자|일)|출고\s*(?:요청일|예정일|일자|일))?\s*[:：]?\s*",
        r"(?:[0-9]{4}\s*년\s*)?(?:0?[1-9]|1[0-2])\s*월\s*(?:0?[1-9]|[12][0-9]|3[01])\s*일",
        r"(?:\s*\([월화수목금토일](?:요일)?\))?\s*(?:에|까지|부터|이후|이전)?\s*",
        r"(?:발송|출고)(?:\s*(?:요청(?:드립니다|합니다)?|부탁(?:드립니다|합니다|드려요)?|해주세요|해\s*주세요|바랍니다|예정|필수|희망))?\s*[.!~]*\s*$"
    )).expect("dated dispatch instruction"));
    re.is_match(text)
}
fn validate_assignment_graph(raw:&str,events:&[Evidence],recipients:&[Value])->Result<(),String>{
    let items=recipients.iter().enumerate().flat_map(|(idx,row)|
        row["items"].as_array().into_iter().flatten().filter_map(move |v|
            v["id"].as_str().map(|id|(idx,id)))).collect::<HashSet<_>>();
    for e in events{
        if e.start>=e.end||raw.get(e.start..e.end).is_none(){
            return Err("recognition produced an invalid source range".into());
        }
        match (e.recipient,e.item_id.as_deref()){
            (Some(idx),item)=>{
                recipients.get(idx).ok_or("recognition produced an invalid recipient assignment")?;
                if let Some(item)=item{
                    if !items.contains(&(idx,item)){
                        return Err("recognition produced an invalid item assignment".into());
                    }
                }
            }
            (None,Some(_))=>return Err("recognition item assignment has no recipient".into()),
            _=>{}
        }
    }
    Ok(())
}
#[cfg(test)]
fn analyze(raw: &str, state: &Value, client: Option<&Value>) -> Result<Value, String> {
    analyze_with_trace(raw,state,client,false)
}
#[cfg(test)]
fn analyze_with_trace(raw:&str,state:&Value,client:Option<&Value>,include_trace:bool)->Result<Value,String>{
    analyze_with_profile(raw,state,client,include_trace,weights::BASELINE,false)
}
// A confirmed group retains its own physical evidence. The active
// isolation is a projection of these groups, not a second classification.
struct ConfirmedSenderGroup{
    origin:&'static str,
    same_dealer:bool,
    spans:Vec<DocumentSpan>,
    fields:Value,
    field_evidence:Vec<Value>,
}
impl ConfirmedSenderGroup{
    fn as_json(&self,geometry:&SourceGeometry<'_>)->Value{
        json!({"origin":self.origin,"fields":self.fields,
            "sameDealer":self.same_dealer,"fieldEvidence":self.field_evidence,
            "spans":sender_spans_json(geometry,&self.spans)})
    }
}
fn sender_spans_json(geometry:&SourceGeometry<'_>,spans:&[DocumentSpan])->Value{
    json!(spans.iter().map(|s|json!({"start":geometry.utf16(s.start),
        "end":geometry.utf16(s.end)})).collect::<Vec<_>>())
}
fn confirmed_sender_groups(rows:&[SelectedRecord<'_,'_>],inferred:&HashSet<usize>,
    context:Option<&Value>,geometry:&SourceGeometry<'_>)->Vec<ConfirmedSenderGroup>{
    let mut groups=Vec::new();
    let mut i=0;
    while i<rows.len(){
        if rows[i].unresolved||rows[i].zone!=SourceZone::Sender{i+=1;continue;}
        let start=i;
        let dealer=inferred.contains(&i);
        i+=1;
        while i<rows.len()&&!rows[i].unresolved&&rows[i].zone==SourceZone::Sender
            &&inferred.contains(&i)==dealer
            &&!rows[i].row.sender_heading.is_some_and(|h|h.name){
            i+=1;
        }
        let group=&rows[start..i];
        let field_evidence=if dealer{
            context.and_then(|c|c["records"].as_array()).into_iter().flatten()
                .filter(|r|r["record"].as_u64().is_some_and(|n|start<=n as usize&&(n as usize)<i))
                .flat_map(|r|r["matchedFields"].as_array().into_iter().flatten().cloned())
                .collect::<Vec<_>>()
        }else{sender_context::project_explicit_evidence(group,geometry)};
        let fields=sender_context::project_matched_fields(&field_evidence);
        // Explicit ownership is confirmed only by the already evaluated
        // dealer evidence within THIS group, not a different sender group.
        let records=context.and_then(|c|c["records"].as_array()).into_iter().flatten()
            .filter(|r|r["record"].as_u64().is_some_and(|n|start<=n as usize&&(n as usize)<i))
            .collect::<Vec<_>>();
        let same_name=records.iter().any(|r|r["matchedFields"].as_array().is_some_and(|facts|
            facts.iter().any(|f|f["kind"]=="name"&&!fields["name"].is_null()&&f["value"]==fields["name"])));
        let corroborated=records.iter().any(|r|r["addressCore"]==true||r["contactExact"]==true);
        let contradiction=records.iter().any(|r|r["addressContradiction"]==true);
        let same_dealer=dealer||(same_name&&corroborated&&!contradiction);
        groups.push(ConfirmedSenderGroup{
            origin:if dealer{"registeredDealer"}else{"explicitSender"},
            same_dealer,spans:sender_context::isolated_ranges(group),
            fields,field_evidence,
        });
    }
    groups
}
// Dispatch selection and source isolation are distinct: all confirmed
// groups remain isolated even when dispatch identity needs review.
fn sender_dispatch(groups:&[ConfirmedSenderGroup])->Value{
    let explicit=groups.iter().enumerate().filter(|(_,g)|g.origin=="explicitSender")
        .collect::<Vec<_>>();
    match explicit.as_slice(){
        [(i,g)]=>json!({"status":"explicit","groupIndex":i,"sameDealer":g.same_dealer}),
        [] if groups.len()==1=>json!({"status":"registeredDealer","groupIndex":0,"sameDealer":true}),
        []=>json!({"status":"registeredDealer","sameDealer":true}),
        _=>json!({"status":"ambiguous","sameDealer":false}),
    }
}
struct SenderPreparation{
    groups:Vec<ConfirmedSenderGroup>,
    spans:Vec<DocumentSpan>,
    headings:Vec<DocumentSpan>,
    fields:Value,
    context:Option<Value>,
    audit:Vec<Value>,
}
fn prepare_sender<'s>(geometry:&SourceGeometry<'_>,state:&'s Value,client:Option<&Value>,include_trace:bool,
    profile:weights::Profile,official_addresses:&[DocumentSpan],catalog:&Arc<model::Catalog<'s>>)->SenderPreparation{
    let raw=geometry.raw;
    let has_dealer=client.is_some_and(|c|matches!(c["orderType"].as_str(),Some("AGENCY"|"DEALER"))&&
        c["id"].as_str().is_some_and(|id|!id.is_empty()));
    if !has_dealer&&!raw.contains("송하인")&&!raw.contains("보내는"){
        return SenderPreparation{groups:Vec::new(),spans:Vec::new(),headings:Vec::new(),fields:json!({}),context:None,audit:Vec::new()};
    }
    let mut search=ProductSearch::with_catalog(state,client_id(client),Arc::clone(catalog));
    search.profile=profile;
    search.official_addresses=official_addresses.to_vec();
    let document=collect_document_view(geometry,&phone_regex(),&recipient_label(),&mut search,true);
    let shared=features::DocumentFeatures::build(geometry,&document);
    let mut rows=document.evaluate_rows(&search,None);
    let mut inferred=HashSet::new();
    // All sender-bearing source views compete before recipient evaluation.
    // Reuse discovered partitions; no reparsing or source-coordinate edits.
    let mut sender_context=sender_context::evaluate(state,client,&rows,geometry,&document,profile);
    if sender_context.as_ref().is_some_and(|c|c["orderType"]=="AGENCY")&&!document.incomplete{
        let mut views=vec![rows.clone()];
        for (g,group) in document.partitions.iter().enumerate(){
            if group.len()<2{continue;}
            let whole=&document.rows[group[0].rows[0]];
            if whole.ignored||whole.note.is_some()||whole.dispatch{continue;}
            if !group.iter().flat_map(|p|&p.rows).any(|&i|
                document.rows[i].explicit_zone==Some(SourceZone::Recipient)){continue;}
            for p in 1..group.len(){
                let trial=document.evaluate_row_partition(&search,None,&[(g,p)]);
                let extents=|r:&[SelectedRecord<'_,'_>]|r.iter().map(|x|
                    (x.row.line.start,x.row.line.text.len(),x.zone,x.unresolved)).collect::<Vec<_>>();
                let key=extents(&trial);
                if views.iter().any(|v|extents(v)==key){continue;}
                views.push(trial);
            }
        }
        let mut best=None;let mut tied=false;let mut comparisons=Vec::new();
        let mut evaluated=0;
        // Distinct partition views can describe the same sender spans.
        // Do not manufacture a tie from duplicate physical hypotheses.
        let mut seen=HashSet::new();
        for view in views{
            let Some(context)=sender_context::evaluate(state,client,&view,geometry,&document,profile)else{continue;};
            for (indices,comparison) in sender_context::sender_classification_candidates(&context,&view,geometry,shared.as_ref(),profile){
                let key=indices.iter().map(|&i|(view[i].row.line.start,view[i].row.line.text.len()))
                    .collect::<Vec<_>>();
                if !seen.insert(key){continue;}
                evaluated+=1;
                let preserves=indices.iter().all(|&i|!view[i].product_clause);
                if include_trace{comparisons.push(json!({"recordCount":indices.len(),
                    "comparison":comparison,"sourcePreserved":preserves}));}
                sender_context::consider_validated(&mut best,&mut tied,&comparison,preserves,
                    (view.clone(),indices,comparison.clone(),context.clone()));
            }
        }
        if !tied{
            if let Some((_,(mut view,indices,comparison,mut context)))=best{
                let mut spans=Vec::new();
                for i in indices{
                    inferred.insert(i);
                    view[i].zone=SourceZone::Sender;
                    let line=&view[i].row.line;
                    spans.push(json!({"start":geometry.utf16(line.start),
                        "end":geometry.utf16(line.start+line.text.len())}));
                }
                // The classification and isolation use exactly the same
                // indices: no subsequent field/extent ranking.
                context["hypothesisApplied"]=json!(true);
                context["competition"]=comparison;
                // Preserve the dealer-only diagnostic separately. The
                // confirmed classification below includes explicit groups.
                context["matchedDealerSpans"]=json!(spans);
                rows=view;
                sender_context=Some(context);
            }
        }
        if let Some(context)=sender_context.as_mut(){
            context["evaluatedHypotheses"]=json!(evaluated);
            context["multipleSupportedAlternatives"]=json!(tied);
            if include_trace{context["hypothesisComparisons"]=json!(comparisons);}
        }
    }
    let groups=confirmed_sender_groups(&rows,&inferred,sender_context.as_ref(),geometry);
    let headings=rows.iter().filter(|r|!r.unresolved&&r.zone==SourceZone::Sender)
        .filter_map(|r|r.row.sender_heading.map(|h|DocumentSpan::in_record(&r.row.line,h.span)))
        .collect::<Vec<_>>();
    let mut spans=groups.iter().flat_map(|g|g.spans.iter().copied()).collect::<Vec<_>>();
    spans.sort_unstable();
    let mut merged:Vec<DocumentSpan>=Vec::new();
    for span in spans{
        if let Some(last)=merged.last_mut(){
            if span.start<=last.end{last.end=last.end.max(span.end);continue;}
        }
        merged.push(span);
    }
    let spans=merged;
    // Compatibility fields are only meaningful for a single group.
    // Never manufacture a composite sender from unrelated groups.
    let fields=if groups.len()==1{groups[0].fields.clone()}else{json!({})};
    if let Some(context)=sender_context.as_mut(){
        context["classifiedSenderSpans"]=sender_spans_json(geometry,&spans);
        context["isolatedSpans"]=sender_spans_json(geometry,&spans);
    }
    let audit=if include_trace{document.occurrences.iter().filter(|c|
        spans.iter().any(|s|s.start<=c.span.start&&c.span.end<=s.end)).map(|c|
        json!({"kind":"sourceCandidate","family":c.kind,"startByte":c.span.start,
            "endByte":c.span.end,"productId":c.product,"projectedSpan":false,
            "disposition":"isolated_sender"})).collect()}else{Vec::new()};
    SenderPreparation{groups,spans,headings,fields,context:sender_context,audit}
}
#[cfg(test)]
fn analyze_with_profile(raw:&str,state:&Value,client:Option<&Value>,include_trace:bool,
    profile:weights::Profile,experiment:bool)->Result<Value,String>{
    analyze_with_sender_review(raw,state,client,include_trace,profile,experiment,None)
}
fn analyze_with_sender_review(raw:&str,state:&Value,client:Option<&Value>,include_trace:bool,
    profile:weights::Profile,experiment:bool,review:Option<&Value>)->Result<Value,String>{
    analyze_with_sender_review_bound(raw,state,client,include_trace,profile,experiment,review,None,false,|_,_|Vec::new())
}
fn analyze_with_sender_review_bound(raw:&str,state:&Value,client:Option<&Value>,include_trace:bool,
    profile:weights::Profile,experiment:bool,review:Option<&Value>,official_evidence:Option<&Value>,
    capture_address_enrichment:bool,load:impl FnOnce(&Value,Option<&str>)->Vec<StoredTypePolicy>)->Result<Value,String>{
    let original_geometry=SourceGeometry::new(raw);
    let official=official_address_spans(&original_geometry,official_evidence)?;
    // The catalog belongs to this state, not to either source coordinate space.
    let catalog=Arc::new(model::Catalog::new(state));
    let mut prepared=prepare_sender(&original_geometry,state,client,include_trace,profile,&official,&catalog);
    let spans=sender_spans_json(&original_geometry,&prepared.spans);
    let review_client_id=client.and_then(|c|c["id"].as_str()).unwrap_or("");
    let mode=client.and_then(|c|c["orderType"].as_str()).unwrap_or("");
    let scoped=review.filter(|r|r["sourceRaw"].as_str()==Some(raw)&&
        r["clientId"].as_str()==Some(review_client_id)&&r["orderType"].as_str()==Some(mode));
    if scoped.is_some_and(|r|r["spans"]!=spans){
        return Err("송하인 후보가 변경되었습니다. 발주서를 다시 분석해 주세요.".into());
    }
    let released=scoped.is_some_and(|r|r["released"]==true);
    let notice=(!prepared.spans.is_empty()).then(||json!({
        "sourceRaw":raw,"clientId":review_client_id,"orderType":mode,"spans":spans,
        "released":released,"fields":prepared.fields,
        "groups":prepared.groups.iter().map(|g|g.as_json(&original_geometry)).collect::<Vec<_>>(),
        "dispatch":sender_dispatch(&prepared.groups),
        "lines":prepared.spans.iter().map(|s|s.text(raw)).collect::<Vec<_>>()
    }));
    let mut projection_spans=prepared.spans.clone();
    if released{
        // A released explicitly labelled source must not enter the old
        // recipient zone machine as a sender heading. Remove only the
        // label, preserving all material and original coordinates.
        projection_spans.clear();
        projection_spans.extend(prepared.headings.iter().copied());
        prepared.spans.clear();
        prepared.audit.clear();
        if let Some(context)=prepared.context.as_mut(){
            context["hypothesisApplied"]=json!(false);
            context["isolatedSpans"]=json!([]);
            context["classifiedSenderSpans"]=json!([]);
            context["releasedByUser"]=json!(true);
        }
    }
    let projection=recipient_projection::Projection::new(&original_geometry,&projection_spans)?;
    let source=projection.text();
    let phone=phone_regex();
    let person_label=recipient_label();
    let mut search=ProductSearch::with_catalog(state,client_id(client),catalog);
    search.trace=include_trace;
    search.profile=profile;
    search.official_addresses=projection.project_spans(&official);
    search.capture_address_enrichment=capture_address_enrichment;
    // Only an actual projection needs a separate coordinate index.
    let projected_geometry=(!projection_spans.is_empty()).then(||SourceGeometry::new(source));
    let geometry=projected_geometry.as_ref().unwrap_or(&original_geometry);
    let document=collect_document(geometry,&phone,&person_label,&mut search);
    let shared_features=features::DocumentFeatures::build(geometry,&document);
    let structure=independent_document_structure(geometry,&document,&shared_features,&search);
    let verified_client=client.map(|_|client_id(client)).filter(|id|!id.is_empty());
    let policies=if !document.incomplete&&shared_features.is_some()&&!released{
        load(&structure["pattern"],verified_client)
    }else{Vec::new()};
    let mut result=if let Some((primary,fallback))=learning_profile::stored_blends(&policies,&structure["pattern"],verified_client){
        let evidence=json!({"documentStructure":structure});
        let replay=learning_profile::ReplayPolicy{first:&evidence,task:"type",kind:"",targets:&[],
            blend:Some(primary),fallback,compare_local:false,structural:None};
        evaluate_prepared(source,state,client,include_trace,profile,experiment,geometry,&document,
            &shared_features,&person_label,&mut search,evidence["documentStructure"].clone(),Some(&replay))?
    }else{
        evaluate_prepared(source,state,client,include_trace,profile,experiment,geometry,&document,
            &shared_features,&person_label,&mut search,structure,None)?
    };
    projection.restore(&mut result,geometry,&original_geometry)?;
    // An unresolved directory observation is not authority to enrich a
    // different candidate. Until independently scoped, withhold the
    // new multi-source path document-wide, retaining postcode blockers.
    if capture_address_enrichment&&official_evidence.is_some_and(|e|
        e["candidates"].as_array().into_iter().flatten().any(|c|
            c["kind"]=="AMBIGUOUS"||c["sourceText"].as_str().is_some_and(|s|s.contains('\n')))){
        if let Some(proofs)=result.get_mut("localAddressEnrichment").and_then(Value::as_array_mut){
            for proof in proofs{if let Some(obj)=proof.as_object_mut(){obj.remove("base");obj.remove("details");}}
        }
    }
    attach_sender_preparation(&mut result,&original_geometry,prepared);
    if let Some(notice)=notice{result["senderReview"]=notice;}
    if official_evidence.is_some(){result["officialAddressEvidenceApplied"]=json!(true);}
    Ok(result)
}
fn attach_sender_preparation(result:&mut Value,geometry:&SourceGeometry<'_>,prepared:SenderPreparation){
    if let Some(context)=prepared.context{result["senderContext"]=context;}
    if !prepared.spans.is_empty(){
        result["senderIsolationSpans"]=sender_spans_json(geometry,&prepared.spans);
    }
    if let Some(log)=result.get_mut("decisionTrace").and_then(|t|t.get_mut("entries"))
        .and_then(Value::as_array_mut){log.extend(prepared.audit);}
}
// Independent evidence is a projection of the immutable discovery
// graph. No selected record, FieldTypeSelection, ProductHit, profile,
// output row, or decision trace can enter this interface.
// Joint resolution of direct source claims uses the same two-end
// uniqueness condition as the operational direct quantity graph. The
// immutable role boundaries and competing extents are compared before
// emitting any proof. A source pair is not another weighted decision.
// Temporary, synthetic-test-only probe. Reuse the existing numeric-only
// CI diagnostic channel; no order text, catalog values or production
// trace is emitted. Tag 22100 identifies the learning relationship audit.
#[cfg(test)]
fn learning_relation_probe(stage:usize,values:&[usize]){
    if std::thread::current().name()!=Some("recognition::tests::independently_declared_order_quantity_survives_variant_role_conflict"){return;}
    let payload=values.iter().map(|v|v.to_string()).collect::<Vec<_>>().join(",");
    eprintln!("SYNTHETIC_RECIPIENT_DIAGNOSTIC choice=22100,{stage},{payload}");
}
// Source evidence uses the same direct competition operation. The
// already collected explicit boundaries are independent constraints.
fn source_pair_blocked(boundaries:&BTreeSet<((usize,usize),&'static str)>,
    target:(usize,usize),source:(usize,usize))->bool{
    let conflict=|span,kind:&str|boundaries.iter().any(|&(other,role)|
        role!=kind&&!address_contact_compatible(role,kind)&&FieldTypeCandidate::overlaps(span,other));
    conflict(source,"quantity")||conflict(target,"product")
}
#[cfg(test)]
fn resolve_source_quantity_pairs(
    boundaries:&BTreeSet<((usize,usize),&'static str)>,
    claims:&[((usize,usize),(usize,usize),QuantityRelationState)])
    ->Vec<((usize,usize),(usize,usize))>{
    let mut source_claims=BTreeMap::<_,BTreeSet<_>>::new();
    for &(target,source,_) in claims{source_claims.entry(source).or_default().insert(target);}
    let result=evaluate_direct_quantity_graph(claims,|s|source_claims.get(&s).map_or(0,BTreeSet::len),
        |t,s|Some((t,s)),|t,s|source_pair_blocked(boundaries,t,s),&BTreeMap::new());
    let mut resolved=result.confirmed.into_iter().map(|(target,source)|(source,target)).collect::<Vec<_>>();
    resolved.sort_unstable();
    resolved
}
type QuantitySourceExtent=(usize,usize);
type QuantitySourceIdentity=(String,Option<String>,QuantitySourceExtent);
type QuantityIdentityObservation=(Vec<QuantitySourceExtent>,&'static str);
// The vector index is the role's source reference. Keep the complete
// observation in that entry instead of reconstructing it from an
// identity list and a separately ordered set.
type QuantityObservationKey=(QuantitySourceIdentity,Option<QuantityIdentityObservation>);
#[derive(Clone)]
struct QuantitySourceContext{
    extent:QuantitySourceExtent,
    target:QuantitySourceExtent,
    observations:Vec<QuantityObservationKey>,
    // Membership of the record in the already collected partition
    // hypotheses. This is not the selected business partition.
    partitions:BTreeSet<(usize,usize)>,
    roles:BTreeMap<QuantitySourceExtent,QuantityRoleAlternatives>,
}
impl QuantitySourceContext{
    // Compare positions and semantic candidate identity rather than
    // variant indices belonging to a different product probe.
    fn canonical_roles<'c>(candidates:impl IntoIterator<Item=(usize,&'c model::ProductRelationCandidate)>,base:usize)
        ->(Vec<QuantityObservationKey>,BTreeMap<usize,usize>){
        let mut indexed=candidates.into_iter().filter(|(_,c)|c.relation_status.participates())
            .map(|(i,c)|{
                let mut config=c.configuration.iter().map(|&(a,b)|(base+a,base+b)).collect::<Vec<_>>();
                config.sort_unstable();config.dedup();
                (i,(c.product_id.clone(),c.variant_id.clone(),(base+c.span.0,base+c.span.1)),
                    (config,c.relation_status.label()))
            }).collect::<Vec<_>>();
        indexed.sort_by(|a,b|a.1.cmp(&b.1).then(a.2.cmp(&b.2)));
        let mut indices=BTreeMap::new();
        let mut observations=Vec::new();
        for (i,identity,evidence) in indexed{
            let observation=(identity,Some(evidence));
            if observations.last()!=Some(&observation){
                observations.push(observation);
            }
            indices.insert(i,observations.len()-1);
        }
        (observations,indices)
    }
    // An evidence extension is not a selected partition. The original
    // identities and all locally observed count roles must survive.
    // A distinct written clause or field boundary cannot be consumed
    // by an extension merely because it contains a longer text slice.
    fn extends(&self,other:&Self,raw:&str,
        boundaries:&BTreeSet<(QuantitySourceExtent,&'static str)>)->bool{
        if self.target!=other.target||self.observations!=other.observations||
            self.observations.is_empty()||self.extent==other.extent||
            self.extent.0>other.extent.0||self.extent.1<other.extent.1{return false;}
        let added=[(self.extent.0,other.extent.0),(other.extent.1,self.extent.1)];
        if added.iter().any(|&(a,b)|a<b&&(
            raw.get(a..b).is_none_or(|text|text.contains(['/', ';', '；', '|', '\n', '\r']))||
            boundaries.iter().any(|&(span,kind)|kind!="quantity"&&kind!="product"&&
                FieldTypeCandidate::overlaps((a,b),span)))){return false;}
        other.roles.iter().all(|(span,role)|self.roles.get(span).is_some_and(|r|
            r.order==role.order&&r.configuration==role.configuration&&r.declared_order==role.declared_order))
    }
}
// The source proof and logical projection supply their existing
// endpoints and role references to one competition producer. The
// distinction is in the input condition, not a second graph builder.
fn evaluate_direct_contexts<'r,I:Copy+Ord,S:Copy+Ord,C,R>(
    contexts:C,role:impl Fn(usize,S)->Option<QuantityRoleRef<'r>>,
    count_claims:Option<&BTreeMap<S,BTreeSet<I>>>,
    original_claims:impl Fn(S)->usize,
    normalize:impl Fn(&BTreeSet<I>)->Vec<I>,
    extends:impl Fn(usize,usize)->bool,
    has_role:impl Fn(usize,S)->bool,
    positions:impl Fn(I,S)->Option<(QuantitySourceExtent,QuantitySourceExtent)>,
    blocked:impl Fn(I,S)->bool)->DirectQuantityEvaluation<I,S>
where C:IntoIterator<Item=(I,R)>,R:IntoIterator<Item=S>{
    let mut observations=BTreeMap::<(I,S),Vec<(usize,QuantityRelationState)>>::new();
    let mut proposed=BTreeMap::<(I,S),BTreeSet<(I,S)>>::new();
    let mut direct_edges=Vec::new();
    let mut local=Vec::new();
    for (i,(target,sources)) in contexts.into_iter().enumerate(){
        let edges=sources.into_iter().map(|source|{
            let reference=role(i,source);
            let state=if reference.is_some_and(QuantityRoleAlternatives::competes){
                QuantityRelationState::Competing
            }else{QuantityRelationState::Independent};
            (target,source,state,reference)
        }).collect::<Vec<_>>();
        let witnesses=direct_dominance_candidates(&edges,&original_claims);
        if count_claims.is_some(){
            for &(target,source,state,_) in &edges{
                observations.entry((target,source)).or_default().push((i,state));
            }
            local.push(witnesses);
        }else{
            // Each logical slot is one observation; the supplied
            // global claim counts are authoritative. Neither the
            // source-view normalization nor extension work applies.
            direct_edges.extend(edges.into_iter().map(|(t,s,state,_)|(t,s,state)));
            proposed.extend(witnesses);
        }
    }
    let Some(count_claims)=count_claims else{
        return evaluate_direct_quantity_graph(&direct_edges,original_claims,positions,blocked,&proposed);
    };
    let mut normalized_claims=BTreeMap::<S,usize>::new();
    for (&source,targets) in count_claims{
        let distinct=normalize(targets);
        normalized_claims.insert(source,distinct.len());
        for target in distinct{
            let key=(target,source);
            let views=observations.get(&key).map(Vec::as_slice).unwrap_or(&[]);
            let state=if !views.is_empty()&&views.iter().all(|&(_,state)|state==QuantityRelationState::Independent){
                QuantityRelationState::Independent
            }else{QuantityRelationState::Competing};
            // Every observation must retain the same surviving
            // witness. Only a source context can supply an extension.
            if !views.is_empty()&&views.iter().all(|&(_,s)|s==QuantityRelationState::Competing){
                let mut common:Option<BTreeSet<(I,S)>>=None;
                for &(i,_) in views{
                    let mut witnesses=local[i].get(&key).cloned().unwrap_or_default();
                    for &(j,_) in views{
                        if j==i||!extends(j,i){continue;}
                        if let Some(others)=local[j].get(&key){
                            witnesses.extend(others.iter().copied().filter(|&(_,strong)|!has_role(i,strong)));
                        }
                    }
                    common=Some(match common{
                        None=>witnesses,
                        Some(previous)=>previous.intersection(&witnesses).copied().collect()
                    });
                }
                if let Some(witnesses)=common.filter(|v|!v.is_empty()){
                    proposed.insert(key,witnesses);
                }
            }
            direct_edges.push((target,source,state));
        }
    }
    evaluate_direct_quantity_graph(&direct_edges,|s|normalized_claims.get(&s).copied().unwrap_or(0),
        positions,blocked,&proposed)
}
fn evaluate_contextual_direct_quantities(contexts:&[QuantitySourceContext],raw:&str,
    boundaries:&BTreeSet<(QuantitySourceExtent,&'static str)>,
    count_claims:&BTreeMap<QuantitySourceExtent,BTreeSet<QuantitySourceExtent>>,
    disputed:&BTreeSet<QuantitySourceExtent>)
    ->DirectQuantityEvaluation<QuantitySourceExtent,QuantitySourceExtent>{
    type Extent=QuantitySourceExtent;
    let identity_at=|target:Extent|contexts.iter().filter(|c|c.target==target)
        .flat_map(|c|c.observations.iter().filter(move |(id,_)|id.2==target)
            .map(|(id,_)|(id.0.clone(),id.1.clone()))).collect::<BTreeSet<_>>();
    let normalize=|targets:&BTreeSet<Extent>|{
        let mut extents=targets.iter().copied().collect::<Vec<_>>();
        extents.sort_unstable_by_key(|&(a,b)|(a,std::cmp::Reverse(b)));
        let mut distinct=Vec::<Extent>::new();
        for target in extents{
            if distinct.last().is_some_and(|p|p.0<=target.0&&target.1<=p.1&&{
                let outer=identity_at(*p);
                !outer.is_empty()&&outer==identity_at(target)
            }){continue;}
            distinct.push(target);
        }
        distinct
    };
    evaluate_direct_contexts(contexts.iter().map(|c|(c.target,c.roles.keys().copied())),
        |i,s|contexts[i].roles.get(&s).map(QuantityRoleAlternatives::role_ref),
        Some(count_claims),|s|count_claims.get(&s).map_or(0,BTreeSet::len),normalize,
        |j,i|contexts[j].extends(&contexts[i],raw,boundaries),
        |i,s|contexts[i].roles.contains_key(&s),
        |t,s|Some((t,s)),|t,s|disputed.contains(&s)||source_pair_blocked(boundaries,t,s))
}
#[cfg(test)]
fn contextual_quantity_states(contexts:&[QuantitySourceContext],raw:&str,
    boundaries:&BTreeSet<(QuantitySourceExtent,&'static str)>,
    count_claims:&BTreeMap<QuantitySourceExtent,BTreeSet<QuantitySourceExtent>>)
    ->BTreeMap<(QuantitySourceExtent,QuantitySourceExtent),QuantityRelationState>{
    evaluate_contextual_direct_quantities(contexts,raw,boundaries,count_claims,&BTreeSet::new()).states
}
type PositionedRelation=(&'static str,QuantitySourceExtent,QuantitySourceExtent);
#[derive(Clone,Debug,PartialEq,Eq,PartialOrd,Ord)]
struct ScopeConditionObservation{
    scope:ItemScope,
    name_condition:Option<QuantitySourceExtent>,
    // Exact field rival observations at each written marker. A lexical
    // hypothesis is not promoted to an independent field boundary.
    marker_fields:BTreeMap<QuantitySourceExtent,BTreeSet<(&'static str,QuantitySourceExtent)>>,
}
#[derive(Default,Clone)]
struct PartitionRelationInput{
    // The original shared role input, not the business product output.
    source_input:Option<Arc<SourceItemRelations>>,
    // Configuration fragments are hypotheses of a particular layout.
    configuration_claims:BTreeMap<(usize,usize),Vec<ConfigurationBoundaryClaim>>,
    scope_observations:BTreeMap<(QuantitySourceIdentity,QuantityIdentityObservation),BTreeSet<ScopeConditionObservation>>,
    contexts:Vec<QuantitySourceContext>,
    boundaries:BTreeSet<(QuantitySourceExtent,&'static str)>,
    // The selected source slice may carry a name hypothesis. Use it
    // only within that condition, never publish it as a fixed field.
    conditional_boundaries:BTreeSet<(QuantitySourceExtent,&'static str)>,
    disputed:BTreeSet<QuantitySourceExtent>,
    non_individual:BTreeSet<QuantitySourceExtent>,
    relations:BTreeSet<PositionedRelation>,
}
impl PartitionRelationInput{
    #[cfg(test)]
    fn include(&mut self,row:&Self){
        self.contexts.extend(row.contexts.iter().cloned());
        for (&condition,claims) in &row.configuration_claims{
            self.configuration_claims.entry(condition).or_default().extend(claims.iter().cloned());
        }
        for (identity,scope) in &row.scope_observations{
            self.scope_observations.entry(identity.clone()).or_default().extend(scope.iter().cloned());
        }
        self.boundaries.extend(row.boundaries.iter().copied());
        self.conditional_boundaries.extend(row.conditional_boundaries.iter().copied());
        self.disputed.extend(row.disputed.iter().copied());
        self.non_individual.extend(row.non_individual.iter().copied());
        self.relations.extend(row.relations.iter().copied());
    }
    fn competition_boundaries(&self)->BTreeSet<(QuantitySourceExtent,&'static str)>{
        self.boundaries.union(&self.conditional_boundaries).copied().collect()
    }
    fn claims(&self)->BTreeMap<QuantitySourceExtent,BTreeSet<QuantitySourceExtent>>{
        let mut claims=BTreeMap::<_,BTreeSet<_>>::new();
        for c in &self.contexts{
            for &source in c.roles.keys(){claims.entry(source).or_default().insert(c.target);}
        }
        claims
    }
}
struct PartitionRelationEvaluation{
    line:usize,
    input:PartitionRelationInput,
    // Original source claims used by the common evaluator and its projection.
    claims:BTreeMap<QuantitySourceExtent,BTreeSet<QuantitySourceExtent>>,
    direct:DirectQuantityEvaluation<QuantitySourceExtent,QuantitySourceExtent>,
}
// A distinct projected condition retains logical item slots (which
// can be wider than independent source extents), exact semantic role
// inputs and source claim counts. Event vector indices are only local
// projection addresses, never the identity of the stored condition.
#[derive(PartialEq,Eq,PartialOrd,Ord)]
enum ScopedItemInput{
    Shared(model::SourceScopeCondition),
    // Only a legacy/synthetic item lacking a source reference carries
    // its own observation facts. It is never a learning proof.
    Legacy(Vec<SourceCandidateObservation>),
}
#[derive(PartialEq,Eq,PartialOrd,Ord)]
struct ScopedDirectItem{
    condition:Option<SourceSliceCondition>,
    extent:QuantitySourceExtent,
    source_start:usize,
    input:ScopedItemInput,
    scope:ItemScope,
    each:bool,
    // Eligible source references, not a computed competition graph.
    // The optional role is only for legacy no-input requests.
    counts:Vec<(usize,Option<QuantityRoleAlternatives>)>,
}
#[derive(PartialEq,Eq,PartialOrd,Ord)]
struct ScopedDirectCondition{
    sources:Vec<(QuantitySourceExtent,usize)>,
    items:Vec<ScopedDirectItem>,
}
impl ScopedDirectCondition{
    fn from_requests(requests:&[(usize,Vec<usize>)],hits:&[ProductHit],
        planned:&[usize],events:&[Evidence],claims:&[usize])
        ->(Self,Vec<usize>,Vec<usize>,Vec<Option<Arc<SourceItemRelations>>>){
        let mut sources=requests.iter().flat_map(|(_,counts)|counts.iter().copied())
            .collect::<BTreeSet<_>>().into_iter().collect::<Vec<_>>();
        sources.sort_unstable_by_key(|&s|(events[s].start,events[s].end,s));
        let source_indices=sources.iter().enumerate().map(|(i,&s)|(s,i)).collect::<BTreeMap<_,_>>();
        let mut items=requests.iter().map(|(item,counts)|{
            let hit=&hits[planned[*item]];
            let product=&events[hit.evidence];
            let (input,mut counts)=if let Some(input)=&hit.source_input{
                // The pre-evaluation condition and positioned slice
                // identify the shared input. No second candidate/role
                // array is needed to identify this request.
                (ScopedItemInput::Shared(input.condition.clone()),
                    counts.iter().map(|source|(source_indices[source],None)).collect::<Vec<_>>())
            }else{
                let candidates=hit.relation_candidates();
                let mut identities=candidates.iter().map(source_candidate_observation).collect::<Vec<_>>();
                identities.sort_unstable();identities.dedup();
                let indices=candidates.iter().enumerate().map(|(i,c)|
                    (i,identities.binary_search(&source_candidate_observation(c)).expect("source observation")))
                    .collect::<BTreeMap<_,_>>();
                let canonical=|role:&[usize]|{
                    let mut mapped=role.iter().filter_map(|i|indices.get(i).copied()).collect::<Vec<_>>();
                    if candidates.is_empty(){mapped=role.to_vec();}
                    mapped.sort_unstable();mapped.dedup();mapped
                };
                let roles=counts.iter().map(|&source|{
                    let index=source_indices[&source];
                    let role=hit.count_role(source).cloned().map(|mut role|{
                        role.source=index;
                        role.order=canonical(&role.order);
                        role.configuration=canonical(&role.configuration);
                        role
                    });
                    (index,role)
                }).collect();
                (ScopedItemInput::Legacy(identities),roles)
            };
            counts.sort_unstable();
            (ScopedDirectItem{condition:hit.source_condition,extent:(product.start,product.end),
                source_start:hit.source_start,input,scope:hit.scope,each:hit.each,counts},*item,hit.source_input.clone())
        }).collect::<Vec<_>>();
        items.sort_unstable_by(|a,b|a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
        let mut slots=Vec::new();let mut item_indices=Vec::new();let mut inputs=Vec::new();
        for (slot,item,input) in items{slots.push(slot);item_indices.push(item);inputs.push(input);}
        let condition=Self{sources:sources.iter().map(|&s|((events[s].start,events[s].end),claims[s])).collect(),items:slots};
        (condition,item_indices,sources,inputs)
    }
    fn evaluate(&self,inputs:&[Option<Arc<SourceItemRelations>>])->DirectQuantityEvaluation<usize,usize>{
        let role=|item:usize,source:usize|{
            let record=&self.items[item];
            let (a,b)=self.sources[source].0;
            if let Some(input)=&inputs[item]{
                a.checked_sub(record.source_start).zip(b.checked_sub(record.source_start))
                    .and_then(|span|input.count_role(span))
            }else{
                let index=record.counts.binary_search_by_key(&source,|(s,_)|*s).ok()?;
                record.counts[index].1.as_ref().map(QuantityRoleAlternatives::role_ref)
            }
        };
        // Logical slots use global claim counts, not source-position
        // overlap or learning-only field proof. They still use the
        // same relation and witness producer as the source view.
        evaluate_direct_contexts(self.items.iter().enumerate()
            .map(|(i,record)|(i,record.counts.iter().map(|(s,_)|*s))),
            role,None,|s|self.sources[s].1,|targets|targets.iter().copied().collect(),
            |_,_|false,|_,_|false,|_,_|None,|_,_|false)
    }
    fn project(result:&DirectQuantityEvaluation<usize,usize>,items:&[usize],sources:&[usize])
        ->DirectQuantityEvaluation<usize,usize>{
        let pair=|(i,s):(usize,usize)|(items[i],sources[s]);
        DirectQuantityEvaluation{
            states:result.states.iter().map(|(&key,&state)|(pair(key),state)).collect(),
            dominance:result.dominance.iter().map(|(&key,w)|
                (pair(key),w.iter().map(|&v|pair(v)).collect())).collect(),
            confirmed:result.confirmed.iter().map(|(&i,&s)|pair((i,s))).collect(),
        }
    }
}
struct DocumentRelationEvaluation{
    // Each discovered record/slice condition is evaluated once, even
    // when the record occurs in several partition alternatives.
    views:BTreeMap<SourceSliceCondition,PartitionRelationEvaluation>,
    // Distinct scoped conditions belong to the same document owner.
    // Neither the business scorer nor learning serialization can
    // perform a second direct decision for these inputs.
    scoped_direct:std::sync::Mutex<BTreeMap<ScopedDirectCondition,DirectQuantityEvaluation<usize,usize>>>,
    boundaries:BTreeSet<(QuantitySourceExtent,&'static str)>,
    relations:BTreeSet<PositionedRelation>,
}
impl DocumentRelationEvaluation{
    fn quantity_references(hit:&ProductHit,events:&[Evidence])->Vec<usize>{
        // Project allowed event references back to the common source
        // quantities. The business projection cannot fabricate a new
        // count observation. Legacy no-source hypotheses keep their
        // existing logical-slot constraints.
        let allowed=hit.quantities.iter().copied().collect::<BTreeSet<_>>();
        if let Some(input)=&hit.source_input{
            let spans=input.roles.0.iter().map(|q|
                (hit.source_start+q.start,hit.source_start+q.end)).collect::<BTreeSet<_>>();
            allowed.into_iter().filter(|&source|spans.contains(&(events[source].start,events[source].end))).collect()
        }else{allowed.into_iter().collect()}
    }
    fn quantity_claims(hits:&[ProductHit],events:&[Evidence])->(Vec<Vec<usize>>,Vec<usize>){
        let mut claims=vec![0;events.len()];
        let references=hits.iter().map(|hit|{
            let references=Self::quantity_references(hit,events);
            for &source in &references{claims[source]+=1;}
            references
        }).collect();
        (references,claims)
    }
    fn quantity_competition(common:Option<&Self>,hits:&[ProductHit],planned:&[usize],events:&[Evidence],
        claims:&[usize],references:&[Vec<usize>],standalone:&[usize],geometry:&SourceGeometry<'_>,
        features:Option<&features::DocumentFeatures<'_,'_,'_>>)->QuantityCompetition{
        let direct=Self::direct_for_projection(common,hits,planned,events,claims,references);
        let mut edges=Vec::new();
        let mut ineligible=Vec::new();
        let mut direct_count=vec![0;planned.len()];
        let mut detached_count=vec![0;planned.len()];
        let mut source_count=HashMap::new();
        for (item,&hit_index) in planned.iter().enumerate(){
            let hit=&hits[hit_index];let product=&events[hit.evidence];
            for (source,is_direct) in references[hit_index].iter().copied().map(|i|(i,true))
                .chain(standalone.iter().copied().map(|i|(i,false))){
                let quantity=&events[source];
                if is_direct&&!direct_order_eligible(hit,quantity){
                    ineligible.push((item,source));continue;
                }
                let relation=features.map_or_else(||features::relation(geometry,product.start,quantity.start),
                    |f|f.between(product.start,quantity.start));
                let repeat=features.and_then(|f|f.same_repeat_cycle(product.start,quantity.start));
                // Same original paragraph/repeat constraints; no
                // recommended score is part of source competition.
                let supported=is_direct||repeat!=Some(false)&&
                    (product.paragraph==quantity.paragraph||repeat==Some(true));
                let state=if is_direct{direct.states[&(item,source)]}else{QuantityRelationState::Independent};
                if is_direct&&state!=QuantityRelationState::Dominated{direct_count[item]+=1;}
                if !is_direct&&supported{detached_count[item]+=1;*source_count.entry(source).or_insert(0)+=1;}
                edges.push(QuantityEdge{source,item,direct:is_direct,supported,state,
                    line_distance:effective_line_distance(&relation),
                    scalar_distance:relation.scalar_delta.unsigned_abs() as usize,
                    same_paragraph:relation.same_paragraph,repeat});
            }
        }
        let mut confirmed_direct=vec![None;planned.len()];
        for (&item,&source) in &direct.confirmed{confirmed_direct[item]=Some(source);}
        let repeated=repeated_item_quantity_relations(hits,planned,events,standalone,claims,&edges,&confirmed_direct,references);
        QuantityCompetition{direct,edges,ineligible,confirmed_direct,repeated,direct_count,detached_count,source_count}
    }
    fn direct_for_projection(common:Option<&Self>,hits:&[ProductHit],planned:&[usize],
        events:&[Evidence],claims:&[usize],references:&[Vec<usize>])->DirectQuantityEvaluation<usize,usize>{
        // The business projection supplies its logical slot and
        // permitted source references. It does not supply edge states,
        // role arrays or a completed competition graph.
        let mut by_condition=BTreeMap::<(usize,Option<SourceSliceCondition>),Vec<_>>::new();
        for (item,&hit_index) in planned.iter().enumerate(){
            let hit=&hits[hit_index];
            let quantities=references[hit_index].iter().copied().filter(|&source|
                direct_order_eligible(hit,&events[source])).collect::<Vec<_>>();
            if !quantities.is_empty(){
                by_condition.entry((hit.line,hit.source_condition)).or_default().push((item,quantities));
            }
        }
        let mut result=DirectQuantityEvaluation{states:BTreeMap::new(),dominance:BTreeMap::new(),confirmed:BTreeMap::new()};
        for ((_,key),component) in by_condition{
            let shared=key.and_then(|k|common.and_then(|c|c.views.get(&k)))
                .and_then(|view|project_common_direct(view,&component,hits,planned,events,claims));
            let evaluated=if let Some(shared)=shared{shared}else{
                // Distinct scoped conditions are evaluated with the
                // original logical-slot semantics, once per input.
                // Global source claim counts keep cross-condition
                // shared quantities from becoming unique.
                let (condition,items,sources,inputs)=ScopedDirectCondition::from_requests(
                    &component,hits,planned,events,claims);
                if let Some(owner)=common{
                    let mut stored=owner.scoped_direct.lock().expect("document relation conditions");
                    let direct=stored.entry(condition).or_insert_with_key(|c|c.evaluate(&inputs));
                    ScopedDirectCondition::project(direct,&items,&sources)
                }else{
                    // An incomplete document has no independent source
                    // projection. Use the same condition evaluation.
                    ScopedDirectCondition::project(&condition.evaluate(&inputs),&items,&sources)
                }
            };
            result.states.extend(evaluated.states);
            result.dominance.extend(evaluated.dominance);
            result.confirmed.extend(evaluated.confirmed);
        }
        result
    }
}
impl PartitionRelationEvaluation{
    fn evaluate(line:usize,input:PartitionRelationInput,raw:&str)->Self{
        // Existing positioned role observations describe the competing
        // order and configuration readings. Evaluate the collected
        // record condition once, not a product of catalog alternatives.
        let claims=input.claims();
        let boundaries=input.competition_boundaries();
        let direct=evaluate_contextual_direct_quantities(&input.contexts,raw,&boundaries,
            &claims,&input.disputed);
        Self{line,input,claims,direct}
    }
    // A relation in another alternative is not a simultaneous rival.
    // It is evidence against an unconditional proof unless the
    // supporting alternative independently explains that observation.
    // Do not modify either condition's evaluation result here.
    fn supports_alternative(&self,other:&Self,target:QuantitySourceExtent,
        source:QuantitySourceExtent,raw:&str)->bool{
        if other.input.disputed.contains(&source)||
            source_pair_blocked(&other.input.boundaries,target,source){return false;}
        // A split fragment's layout may carry a configuration
        // hypothesis. It is counterevidence to an unconditional
        // independent-item proof only when another condition proves
        // the owner/count relation and contains the corresponding
        // positioned configuration observation. No claim-only veto,
        // and neither condition's direct result is modified.
        let contains=|outer:QuantitySourceExtent,inner:QuantitySourceExtent|
            outer.0<=inner.0&&inner.1<=outer.1;
        for (&(group,partition),claims) in &self.input.configuration_claims{
            if !self.input.contexts.iter().any(|c|c.target==target&&c.roles.contains_key(&source)&&
                c.partitions.contains(&(group,partition))){continue;}
            for claim in claims.iter().filter(|claim|
                contains(claim.fragment,target)&&contains(claim.fragment,source)){
                let supported=other.input.contexts.iter().any(|context|{
                    if !contains(context.target,claim.identity)||
                        !context.partitions.iter().any(|&(g,_)|g==group){return false;}
                    let Some(&count)=other.direct.confirmed.get(&context.target)else{return false;};
                    if FieldTypeCandidate::overlaps(count,claim.fragment){return false;}
                    let Some(role)=context.roles.get(&count)else{return false;};
                    context.observations.iter().enumerate().any(|(index,key)|{
                        let (identity,observation)=key;
                        if identity.0!=claim.product_id||identity.2!=claim.identity{return false;}
                        let Some((configuration,_))=observation else{return false;};
                        if !configuration.iter().any(|&span|contains(span,claim.fragment)){return false;}
                        let order=role.order.contains(&index)||
                            (role.order.is_empty()&&role.configuration.is_empty());
                        // The confirmed count survived the original shared
                        // role input; the positioned owner observation must
                        // also support that count rather than consume it.
                        order&&!role.configuration.contains(&index)
                    })
                });
                if supported{return false;}
            }
        }
        let pair=(target,source);
        for (&(t,s),&state) in &other.direct.states{
            if state==QuantityRelationState::Dominated{continue;}
            let related=FieldTypeCandidate::overlaps(t,target)||FieldTypeCandidate::overlaps(s,source)||
                FieldTypeCandidate::overlaps(t,source)||FieldTypeCandidate::overlaps(s,target);
            if !related{continue;}
            if (t,s)==pair&&other.direct.confirmed.get(&target)==Some(&source){continue;}
            // An extended evidence view can explain a weaker observation
            // only when its witness survived that view's entire competition.
            let explained=t==target&&state==QuantityRelationState::Competing&&
                self.direct.dominance.get(&(t,s)).is_some_and(|w|w.contains(&pair))&&
                other.input.contexts.iter().filter(|c|c.target==t&&c.roles.contains_key(&s)).all(|weak|
                    self.input.contexts.iter().any(|strong|
                        strong.target==target&&strong.roles.contains_key(&source)&&
                        strong.extends(weak,raw,&other.input.boundaries)));
            if !explained{return false;}
        }
        true
    }
}
fn evaluate_document_relations(document:&DocumentCandidates<'_,'_>,geometry:&SourceGeometry<'_>,
    search:&ProductSearch<'_,'_>)->DocumentRelationEvaluation{
    type Extent=QuantitySourceExtent;
    #[cfg(test)]
    for (g,group) in document.partitions.iter().enumerate(){
        for (p,partition) in group.iter().enumerate(){
            for &r in &partition.rows{
                let l=&document.rows[r].line;
                learning_relation_probe(1,&[g,p,r,l.start,l.start+l.text.len(),
                    partition.configuration_layout as usize,partition.configuration_claims.len()]);
            }
        }
    }
    // Record membership comes from the immutable discovery graph.
    let mut memberships=vec![BTreeSet::new();document.rows.len()];
    for (g,group) in document.partitions.iter().enumerate(){
        for (p,partition) in group.iter().enumerate(){
            for &r in &partition.rows{memberships[r].insert((g,p));}
        }
    }
    // Preserve the existing name-boundary slice conditions. Only the
    // independently collected record fields are shared across slices.
    // Scope/role/count observations from one slice must not be unioned
    // with a different interpretation of the same written record.
    let mut inputs=(0..document.rows.len()).map(|_|
        BTreeMap::from([(None,PartitionRelationInput::default())])).collect::<Vec<_>>();
    for (row_index,row) in document.rows.iter().enumerate(){
        let input=inputs[row_index].get_mut(&None).expect("record fields");
        let boundaries=&mut input.boundaries;
        let relations=&mut input.relations;
        let line=&row.line;
        let absolute=|(a,b):Extent|(line.start+a,line.start+b);
        if row.zone==SourceZone::Sender||row.ignored{continue;}
        let explicit=row.explicit_name;
        // Keep layout-specific claims attached to the fragment, not
        // a document-wide veto. The claim alone is never proof.
        for &(g,p) in &memberships[row_index]{
            let extent=(line.start,line.start+line.text.len());
            let claims=document.partitions[g][p].configuration_claims.iter().filter(|claim|
                extent.0<=claim.fragment.0&&claim.fragment.1<=extent.1).cloned().collect::<Vec<_>>();
            if !claims.is_empty(){input.configuration_claims.insert((g,p),claims);}
        }
        if let Some(name)=explicit{boundaries.insert((absolute(name),"name"));}
        if let Some(note)=row.note.as_ref().filter(|n|n.span.0<n.span.1){
            boundaries.insert((absolute(note.span),"note"));
            continue;
        }
        if row.dispatch{
            if let Some(span)=trim_span(line.text,0,line.text.len()){
                boundaries.insert((absolute(span),"note"));
            }
            continue;
        }
        // Consume the record's shared field constraints. The projection
        // must not recompute whether an address envelope spans multiple
        // independent destinations or a contact is inside a name.
        for &local in &row.field_constraints.addresses{
            let span=absolute(local);
            boundaries.insert((span,"address"));
            if let Some(name)=explicit{relations.insert(("recipient_ownership",span,absolute(name)));}
        }
        for &(kind,local) in &row.field_constraints.fixed{
            let span=absolute(local);
            boundaries.insert((span,kind));
            if matches!(kind,"phone"|"mobile"){
                if let Some(name)=explicit{relations.insert(("recipient_ownership",span,absolute(name)));}
            }
        }
        // Reuse all cached source slices and their original identity /
        // configuration claims. Do not re-run product or quantity scoring.
        if row.labelled_postcode{continue;}
        let fixed=input.clone();
        let mut alternatives=BTreeMap::new();
        for (&name_boundary,slice) in &row.product_slices{
            let Some(probe)=search.probes.get(slice.matching)else{continue;};
            let mut condition=fixed.clone();
            if let Some(name)=name_boundary{
                condition.conditional_boundaries.insert((absolute(name),"name"));
            }
            let relations=&mut condition.relations;
            let disputed_counts=&mut condition.disputed;
            let role_contexts=&mut condition.contexts;
            let non_individual_items=&mut condition.non_individual;
            let source_input=slice.source_relation_input(line.number,geometry,&probe.hypotheses);
            condition.source_input=Some(source_input.clone());
            let evaluated=source_input.candidates.as_ref();
            let (counts,competing,roles)=&source_input.roles;
            let at=|(a,b):Extent|absolute((slice.offset+a,slice.offset+b));
            #[cfg(test)]
            {
                let base=line.start+slice.offset;
                learning_relation_probe(2,&[line.start,line.start+line.text.len(),base,base+slice.text.len(),evaluated.len()]);
                for (i,c) in evaluated.iter().enumerate(){
                    let span=at(c.span);
                    learning_relation_probe(3,&[base,i,span.0,span.1,c.relation_status.participates() as usize]);
                    for &v in c.configuration.iter(){
                        let cfg=at(v);
                        learning_relation_probe(4,&[base,i,cfg.0,cfg.1]);
                    }
                }
                for (span,order,cfg,declared) in roles{
                    let q=at(*span);
                    learning_relation_probe(5,&[base,q.0,q.1,order.len(),cfg.len(),*declared as usize]);
                    for &i in order{learning_relation_probe(12,&[base,q.0,q.1,0,i]);}
                    for &i in cfg{learning_relation_probe(12,&[base,q.0,q.1,1,i]);}
                }
                for q in competing{
                    let span=at((q.start,q.end));
                    learning_relation_probe(6,&[base,span.0,span.1]);
                }
            }
            // Preserve exact scope-marker field and catalog
            // observations under the already discovered name slice.
            // Other lexical names overlapping that slice's chosen
            // name are alternative interpretations of the same extent.
            let mut marker_fields=BTreeMap::new();
            for marker in common_item_pattern().find_iter(slice.text){
                let local=(slice.offset+marker.start(),slice.offset+marker.end());
                let mut fields=BTreeSet::new();
                let mut add=|kind,span|{
                    if FieldTypeCandidate::overlaps(span,local)&&
                        !name_boundary.is_some_and(|name|name!=span&&
                            FieldTypeCandidate::overlaps(name,span)){
                        fields.insert((kind,absolute(span)));
                    }
                };
                for name in &row.names{add("name",name.span);}
                for address in &row.address_candidates{add("address",address.span);}
                for contact in &row.contacts{add(contact.kind,contact.span);}
                marker_fields.insert(at((marker.start(),marker.end())),fields);
            }
            for candidate in evaluated.iter().filter(|c|c.relation_status.participates()){
                let scope=evaluate_scope_markers(slice.text,row.explicit_zone==Some(SourceZone::Common),|span|{
                    let local=(slice.offset+span.0,slice.offset+span.1);
                    let protected=row.explicit_name.or(name_boundary)
                        .is_some_and(|n|FieldTypeCandidate::overlaps(n,local));
                    let uncertain=marker_fields.get(&at(span)).is_some_and(|fields|!fields.is_empty());
                    (protected,uncertain)
                },|span|catalog_scope_coverage(std::slice::from_ref(candidate),span));
                let identity=(candidate.product_id.clone(),candidate.variant_id.clone(),at(candidate.span));
                let mut configuration=candidate.configuration.iter().copied().map(at).collect::<Vec<_>>();
                configuration.sort_unstable();configuration.dedup();
                let observation=(configuration,candidate.relation_status.label());
                condition.scope_observations.entry((identity,observation)).or_default().insert(
                    ScopeConditionObservation{scope,name_condition:name_boundary.map(absolute),marker_fields:marker_fields.clone()});
            }
            for q in competing{disputed_counts.insert(at((q.start,q.end)));}
            let mut targets=evaluated.iter().filter(|c|c.relation_status.participates())
                .map(|c|c.span).collect::<Vec<_>>();
            targets.sort_unstable_by_key(|&(a,b)|(a,std::cmp::Reverse(b)));
            let mut independent=Vec::<Extent>::new();
            for target in targets{
                let same_identity=|outer:Extent,inner:Extent|{
                    let ids=|span:Extent|evaluated.iter().filter(|c|
                        c.relation_status.participates()&&c.span==span)
                        .map(|c|(&c.product_id,&c.variant_id)).collect::<BTreeSet<_>>();
                    let outer_ids=ids(outer);
                    !outer_ids.is_empty()&&outer_ids==ids(inner)
                };
                if independent.last().is_some_and(|p|p.0<=target.0&&target.1<=p.1&&
                    same_identity(*p,target)){continue;}
                independent.push(target);
            }
            // Scope constrains individual ownership, not an otherwise
            // independent item/count fact. Preserve all scope rivals
            // at the item extent instead of excluding an entire record.
            for target in independent.iter().copied().map(at){
                // Scope is a condition of individual ownership, not
                // the order count itself. Compare only the identities
                // that supply this written item, including equivalent
                // nested spellings of that same identity.
                // This is the independent ownership proof projection:
                // retain the exact scope conditions above, and do not
                // assert unconditional individual ownership if one
                // admissible observation supplies a different scope.
                if condition.scope_observations.iter().any(|((identity,_),scopes)|
                    identity.2==target&&scopes.iter().any(|observation|!observation.scope.is_individual())){
                    non_individual_items.insert(target);
                }
            }
            // The written recipient and independent item extent are
            // a distinct relation. Do not require a quantity to exist.
            if let (Some(name),[target])=(explicit,independent.as_slice()){
                let target=at(*target);
                if !FieldTypeCandidate::overlaps(target,absolute(name)){
                    relations.insert(("product_ownership",target,absolute(name)));
                }
            }
            // Preserve all direct claims and the common variant-role
            // evaluation, without reclassifying an option by a union
            // of every possible configuration span.
            for target in independent.iter().copied(){
                // Own-target order observations and positioned
                // configuration rivals are references into the one
                // source input. Unrelated catalog identities do not
                // become order-role observations of this target.
                // A count explained as configuration by every observed
                // identity of this target cannot be its order edge.
                // Keep unknown roles and every supported competing order
                // observation, rather than creating a claim for each count.
                let own=evaluated.iter().enumerate().filter_map(|(i,c)|
                    (c.relation_status.participates()&&c.span==target).then_some(i)).collect::<Vec<_>>();
                let possible_counts=counts.iter().filter(|q|q.value>0).filter_map(|q|{
                    let role=roles.iter().find(|(s,..)|*s==(q.start,q.end));
                    if role.is_some_and(|(_,order,configuration,_)|
                        QuantityRoleAlternatives::configuration_only_for(order,configuration,&own)){
                        return None;
                    }
                    Some((q,role))
                }).collect::<Vec<_>>();
                let relevant=evaluated.iter().enumerate().filter(|(index,candidate)|
                    candidate.relation_status.participates()&&
                    (candidate.span==target||possible_counts.iter().any(|(_,role)|
                        role.is_some_and(|(_,_,configuration,_)|configuration.contains(index)))));
                let (identity_observations,semantic_indices)=
                    QuantitySourceContext::canonical_roles(relevant,line.start+slice.offset);
                let canonical=|indices:&[usize],own:bool|{
                    let mut ids=indices.iter().filter(|&&i|!own||evaluated[i].span==target)
                        .filter_map(|i|semantic_indices.get(i).copied()).collect::<Vec<_>>();
                    ids.sort_unstable();ids.dedup();ids
                };
                let mut context=BTreeMap::new();
                for (q,role) in possible_counts{
                    let source=at((q.start,q.end));
                    let role=role.map(|(_,order,configuration,declared)|QuantityRoleAlternatives{
                            source:source.0,order:canonical(order,true),configuration:canonical(configuration,false),declared_order:*declared})
                        .unwrap_or(QuantityRoleAlternatives{source:source.0,order:vec![],
                            configuration:vec![],declared_order:false});
                    context.insert(source,role);
                }
                if !context.is_empty(){role_contexts.push(QuantitySourceContext{
                    extent:at((0,slice.text.len())),target:at(target),
                    observations:identity_observations,
                    partitions:memberships[row_index].clone(),roles:context
                });}
            }
            alternatives.insert(name_boundary,condition);
        }
        if !alternatives.is_empty(){inputs[row_index]=alternatives;}
    }
    let mut views=BTreeMap::new();
    let mut boundaries=BTreeSet::new();
    let mut relations=BTreeSet::new();
    // Every existing partition is a layout of disjoint record slices.
    // Direct endpoints, boundaries and ownership observations collected
    // above are confined to their record. Independent sibling records
    // cannot compete for the same extent; evaluate each row condition
    // once, and compare only the observed conflicts across alternatives.
    // Do not enumerate combinations of unrelated name-boundary slices.
    for (row,alternatives) in inputs.into_iter().enumerate(){
        if memberships[row].is_empty(){continue;}
        let line=document.rows[row].line.number;
        for (boundary,mut input) in alternatives{
            debug_assert!(input.contexts.iter().all(|c|c.partitions==memberships[row]));
            let scope=&input.non_individual;
            input.relations.retain(|(task,s,_)|*task!="product_ownership"||
                !scope.iter().any(|&other|FieldTypeCandidate::overlaps(other,*s)));
            views.insert((row,boundary),PartitionRelationEvaluation::evaluate(line,input,geometry.raw));
        }
    }
    for group in &document.partitions{
        let members=group.iter().flat_map(|p|p.rows.iter().copied()).collect::<BTreeSet<_>>();
        let local=members.iter().flat_map(|&row|
            views.range((row,None)..=(row,Some((usize::MAX,usize::MAX)))).map(|(_,view)|view))
            .collect::<Vec<_>>();
        // Compare alternatives without changing their local results.
        // Missing observation is not itself a contradictory relation.
        for &view in &local{
            for &(span,role) in &view.input.boundaries{
                if local.iter().all(|&other|!other.input.boundaries.iter().any(|&(r,k)|
                    k!=role&&!address_contact_compatible(k,role)&&FieldTypeCandidate::overlaps(r,span))){
                    boundaries.insert((span,role));
                }
            }
            for &(task,source,target) in &view.input.relations{
                let consistent=local.iter().all(|&other|{
                    let source_kind=if task=="product_ownership"{"product"}else{
                        view.input.boundaries.iter().find(|(s,_)|*s==source).map_or("",|(_,k)|*k)
                    };
                    !(task=="product_ownership"&&other.input.non_individual.iter()
                        .any(|&s|FieldTypeCandidate::overlaps(s,source)))&&
                    !other.input.relations.iter().any(|&(k,s,t)|k==task&&
                        FieldTypeCandidate::overlaps(s,source)&&t!=target)&&
                    !other.input.boundaries.iter().any(|&(s,k)|
                        (k!="name"&&FieldTypeCandidate::overlaps(s,target))||
                         (k!=source_kind&&!address_contact_compatible(k,source_kind)&&
                          FieldTypeCandidate::overlaps(s,source)))
                });
                if consistent{relations.insert((task,source,target));}
            }
            for (&target,&source) in &view.direct.confirmed{
                if local.iter().all(|&other|view.supports_alternative(other,target,source,geometry.raw)){
                    #[cfg(test)]
                    learning_relation_probe(10,&[source.0,source.1,target.0,target.1,
                        geometry.utf16(source.0),geometry.utf16(source.1),geometry.utf16(target.0),geometry.utf16(target.1)]);
                    relations.insert(("quantity_link",source,target));
                    boundaries.insert((source,"quantity"));
                    boundaries.insert((target,"product"));
                }
            }
        }
    }
    DocumentRelationEvaluation{views,scoped_direct:std::sync::Mutex::new(BTreeMap::new()),boundaries,relations}
}
impl DocumentCandidates<'_,'_>{
    fn evaluate_source_relations(&self,geometry:&SourceGeometry<'_>,search:&ProductSearch<'_,'_>)
        ->&DocumentRelationEvaluation{
        self.source_relations.get_or_init(||evaluate_document_relations(self,geometry,search))
    }
}
fn project_learning_sources(common:&DocumentRelationEvaluation,geometry:&SourceGeometry<'_>,structure:&mut Value){
    let wire=|(start,end):QuantitySourceExtent|json!({"start":geometry.utf16(start),"end":geometry.utf16(end)});
    structure["learningSourceEvidence"]["boundaries"]=json!(common.boundaries.iter().map(|&(span,kind)|{
        let mut v=wire(span);v["kind"]=json!(kind);v
    }).collect::<Vec<_>>());
    structure["learningSourceEvidence"]["relations"]=json!(common.relations.iter().map(|&(task,source,target)|
        json!({"task":task,"source":wire(source),"target":wire(target)})).collect::<Vec<_>>());
}

// Same immutable discovery graph and source-relation producer used by
// ordinary analysis and all trials. The wire projection has no policy.
fn independent_document_structure(geometry:&SourceGeometry<'_>,document:&DocumentCandidates<'_,'_>,
    shared_features:&Option<features::DocumentFeatures<'_,'_,'_>>,search:&ProductSearch<'_,'_>)->Value{
    shared_features.as_ref().map(|features|{
        let mut structure=features.learning_projection();
        project_learning_sources(document.evaluate_source_relations(geometry,search),geometry,&mut structure);
        structure
    }).unwrap_or(Value::Null)
}
// An explicit order-level selection is not the client's default.
pub(crate) fn has_explicit_sales_selection(order:&Value)->bool{
    order["salesChannelSelection"]!="AUTO"&&["businessId","salesChannelId"].iter().any(|key|
        order[*key].as_str().is_some_and(|id|!id.trim().is_empty()))
}
fn evaluate_prepared<'a,'s>(raw:&'a str,state:&'s Value,client:Option<&Value>,
    include_trace:bool,profile:weights::Profile,experiment:bool,
    geometry:&SourceGeometry<'a>,document:&DocumentCandidates<'a,'s>,
    shared_features:&Option<features::DocumentFeatures<'_,'a,'s>>,person_label:&Regex,
    search:&mut ProductSearch<'a,'s>,structure:Value,replay:Option<&learning_profile::ReplayPolicy<'_>>)->Result<Value,String>{
    let rows=document.evaluate_rows(search,shared_features.as_ref());
    let base=evaluate_record_composition(raw,state,client,include_trace,profile,experiment,
        geometry,document,shared_features,person_label,search,rows.clone(),replay)?;
    let mut result=if document.incomplete||shared_features.is_none(){base.output}else{
        compare_record_compositions(base,raw,state,client,include_trace,profile,experiment,
            geometry,document,shared_features,person_label,search,&rows,replay)?
    };
    // The exact same source evidence accompanies every selected view.
    result["documentStructure"]=structure;
    result["materialStates"]=final_material_states(&result,geometry,document);
    attach_source_material_states(&mut result);
    if search.capture_address_enrichment&&result["localAddressEnrichment"].as_array()
        .is_some_and(|proofs|proofs.iter().any(|proof|proof["base"].is_object())){
        // Material states describe presence, not absence of other
        // unresolved destinations. Use the existing immutable occurrences
        // and selected source ranges, not another address classifier.
        let unresolved=result["candidates"].as_array().into_iter().flatten().any(|c|
            c["kind"]=="address"&&c["recipientId"].is_null())
            ||document.occurrences.iter().filter(|c|matches!(c.kind,"address"|"address_detail")).any(|c|{
                let a=geometry.utf16(c.span.start) as u64;
                let b=geometry.utf16(c.span.end) as u64;
                !result["recipients"].as_array().into_iter().flatten()
                    .flat_map(|row|row["sources"].as_array().into_iter().flatten())
                    .any(|source|source["field"]=="address"&&
                        source["start"].as_u64().zip(source["end"].as_u64())
                            .is_some_and(|(x,y)|x<=a&&b<=y))
            });
        if unresolved||document.incomplete||shared_features.is_none(){
            if let Some(proofs)=result.get_mut("localAddressEnrichment").and_then(Value::as_array_mut){
                for proof in proofs{if let Some(obj)=proof.as_object_mut(){obj.remove("base");obj.remove("details");}}
            }
        }
    }
    Ok(result)
}
// Freeze the isolated input for profile replay; a different sender
// extent is a different evidence set, not a comparable weight trial.
#[cfg(test)]
fn replay_common_profiles(raw:&str,state:&Value,client:Option<&Value>,
    profiles:&[weights::Profile],observe:impl FnMut(usize,&Value))->Result<(),String>{
    let mut observe=observe;
    let mut error=None;
    replay_common_profiles_inner(raw,state,client,profiles,false,None,None,|i,out|match out{
        Ok(out)=>observe(i,out),
        Err(reason)=>{if error.is_none(){error=Some(reason.to_owned());}}
    })?;
    match error{Some(e)=>Err(e),None=>Ok(())}
}
#[cfg(test)]
fn replay_common_profiles_inner(raw:&str,state:&Value,client:Option<&Value>,
    profiles:&[weights::Profile],include_trace:bool,capture:Option<(&str,&str)>,blend:Option<learning_profile::BlendSpec<'_>>,
    observe:impl FnMut(usize,Result<&mut Value,&str>))->Result<(),String>{
    replay_common_profiles_with_current(raw,state,client,profiles,include_trace,capture,blend,None,None,None,observe)
}
fn replay_common_profiles_with_current(raw:&str,state:&Value,client:Option<&Value>,
    profiles:&[weights::Profile],include_trace:bool,capture:Option<(&str,&str)>,blend:Option<learning_profile::BlendSpec<'_>>,
    replacement_fallback:Option<learning_profile::BlendSpec<'_>>,
    current:Option<(usize,learning_profile::BlendSpec<'_>,Option<learning_profile::BlendSpec<'_>>)>,
    official_evidence:Option<&Value>,
    mut observe:impl FnMut(usize,Result<&mut Value,&str>))->Result<(),String>{
    let original_geometry=SourceGeometry::new(raw);
    let official=if official_evidence.is_some(){
        official_address_spans(&original_geometry,official_evidence)?
    }else{Vec::new()};
    let catalog=Arc::new(model::Catalog::new(state));
    let prepared=prepare_sender(&original_geometry,state,client,false,weights::BASELINE,&official,&catalog);
    let projection=recipient_projection::Projection::new(&original_geometry,&prepared.spans)?;
    let source=projection.text();
    let mut search=ProductSearch::with_catalog(state,client_id(client),Arc::clone(&catalog));
    search.trace=include_trace;
    search.official_addresses=projection.project_spans(&official);
    let projected_geometry=(!prepared.spans.is_empty()).then(||SourceGeometry::new(source));
    let geometry=projected_geometry.as_ref().unwrap_or(&original_geometry);
    let phone=phone_regex();
    let label=recipient_label();
    let document=collect_document(geometry,&phone,&label,&mut search);
    let shared=features::DocumentFeatures::build(geometry,&document);
    if document.incomplete||shared.is_none(){return Err("공통 후보 추출 불완전".into());}
    // Freeze the policy-independent source projection once. Each wire
    // result still owns its copy for original-coordinate restoration.
    let evidence=json!({"documentStructure":independent_document_structure(geometry,&document,&shared,&search)});
    let target_spans=capture.filter(|(task,_)|matches!(*task,"recipient_ownership"|"product_ownership"))
        .map(|_|features::learning_target_spans(&evidence,"name"));
    let structural=capture.filter(|(task,_)|*task!="type"&&learning_profile::type_trial(task))
        .and_then(|(task,_)|learning_profile::StructuralTypeContext::from_common(task,geometry,
            shared.as_ref()?,document.evaluate_source_relations(geometry,&search)));
    let capture=capture.filter(|(task,_)|!learning_profile::type_trial(task)||*task=="type"||structural.is_some());
    let count=search.probes.len();
    let original_probes=search.probes.keys().copied().collect::<HashSet<_>>();
    let ranges=search.source_ranges.clone();
    for (i,&profile) in profiles.iter().enumerate(){
        let mut trial=(||->Result<Value,String>{
            let prior=current.filter(|(index,_,_)|*index==i);
            // The stored approval is a baseline-weight type policy. It
            // consumes the same frozen sender projection, not new source analysis.
            let sender=if prior.is_some()||(!include_trace&&profile==weights::BASELINE){None}else{Some(prepare_sender(&original_geometry,state,client,include_trace,profile,&official,&catalog))};
            if sender.as_ref().is_some_and(|s|s.spans!=prepared.spans){
                return Err("송하인 격리 범위가 달라 공통 후보 비교 불가".into());
            }
            let policy=prior.map(|(_,spec,_)|spec).or_else(||if i+1==profiles.len(){blend}else{None});
            // Only the baseline calibration and the blended trial consume
            // categorical inputs. Feature-only trials do not build them.
            let capture=if i==0||policy.is_some(){capture}else{None};
            let replay=capture.map(|(task,kind)|
                learning_profile::ReplayPolicy{first:&evidence,task,kind,
                    targets:target_spans.as_deref().unwrap_or(&[]),blend:policy,
                    fallback:if let Some((_,_,fallback))=prior{fallback}
                        else if i+1==profiles.len()&&blend.is_some(){replacement_fallback}else{None},
                    compare_local:blend.is_some(),
                    structural:structural.as_ref()});
            search.profile=profile;
            search.trace=include_trace;
            for probe in search.probes.values_mut(){probe.evaluated=None;}
            let mut out=evaluate_prepared(source,state,client,include_trace,profile,false,geometry,&document,
                &shared,&label,&mut search,evidence["documentStructure"].clone(),replay.as_ref())?;
            if search.truncated||search.probes.len()!=count||search.source_ranges!=ranges
                ||out["recognitionComplete"]==false{return Err("공통 후보 범위 변경 또는 미완료".into());}
            projection.restore(&mut out,geometry,&original_geometry)?;
            if let Some(sender)=sender{attach_sender_preparation(&mut out,&original_geometry,sender);}
            else{
                if let Some(context)=&prepared.context{out["senderContext"]=context.clone();}
                if !prepared.spans.is_empty(){
                    out["senderIsolationSpans"]=sender_spans_json(&original_geometry,&prepared.spans);
                }
            }
            Ok(out)
        })();
        match &mut trial{
            Ok(out)=>observe(i,Ok(out)),
            Err(reason)=>{
                observe(i,Err(reason.as_str()));
                // Failed trials must not contaminate another trial's
                // frozen discovery pool. Remove only newly added probes.
                search.probes.retain(|key,_|original_probes.contains(key));
                search.source_ranges.clone_from(&ranges);
                search.truncated=false;
            }
        }
    }
    Ok(())
}

// Source facts travel with their actual row/item through ID changes.
// They are analysis-time evidence, not independently editable status.
fn attach_source_material_states(result:&mut Value){
    let states=result["materialStates"]["recipients"].as_array().cloned().unwrap_or_default();
    if let Some(recipients)=result["recipients"].as_array_mut(){
        for row in recipients{
            let Some(state)=states.iter().find(|s|s["recipientId"]==row["id"])else{continue;};
            row["sourceMaterialStates"]=json!({
                "name":state["name"],"address":state["address"],"contact":state["contact"],
                "product":state["product"]
            });
            if let Some(items)=row["items"].as_array_mut(){
                for item in items{
                    if let Some(s)=state["items"].as_array().into_iter().flatten()
                        .find(|s|s["itemId"]==item["id"]){
                        item["sourceMaterialStates"]=json!({"product":s["product"],"quantity":s["quantity"]});
                    }
                }
            }
        }
    }
}

// A blank value alone is insufficient to prove absence. Preserve every
// unresolved source role, including lexical candidates that did not
// reach projection. Scope residual roles to proven disjoint blocks;
// otherwise preserve ambiguity instead of manufacturing absence.
fn final_material_states(result:&Value,geometry:&SourceGeometry<'_>,
    document:&DocumentCandidates<'_,'_>)->Value{
    let role=|kind:&str|match kind{
        "name"=>Some("name"),"address"|"address_detail"=>Some("address"),
        "phone"|"mobile"|"contact_lexical"=>Some("contact"),
        "product"|"registered"|"alias"|"semantic"|"color"=>Some("product"),
        "quantity"=>Some("quantity"),_=>None
    };
    let rows=result["recipients"].as_array().into_iter().flatten().collect::<Vec<_>>();
    let row_sources=rows.iter().map(|row|
        row["sources"].as_array().into_iter().flatten()
        .chain(row["items"].as_array().into_iter().flatten().flat_map(|item|
            item["sources"].as_array().into_iter().flatten())).collect::<Vec<_>>()
    ).collect::<Vec<_>>();
    let sources=row_sources.iter().flatten().copied().collect::<Vec<_>>();
    let covered=|a:u64,b:u64|sources.iter().any(|s|
        s["start"].as_u64().zip(s["end"].as_u64()).is_some_and(|(x,y)|x<=a&&b<=y));
    let paragraph=|at:u64|->Option<usize>{
        let i=geometry.utf16_boundaries.binary_search_by_key(&(at as usize),|&(_,u)|u).ok()?;
        let byte=geometry.utf16_boundaries[i].0;
        let line=geometry.lines.partition_point(|line|line.start<=byte).checked_sub(1)?;
        Some(geometry.lines[line].paragraph)
    };
    let row_paragraphs=row_sources.iter().map(|sources|
        sources.iter().filter_map(|s|s["start"].as_u64().and_then(paragraph))
            .collect::<HashSet<_>>()).collect::<Vec<_>>();
    // Only the final, independently separated written blocks can
    // exclude a residual source from another delivery. Mixed or
    // unrepresented paragraphs still compete as unresolved globally.
    // Do not guess a source owner from a nearest anchor or a blank slot.
    let exclusive=rows.len()>1&&row_paragraphs.iter().all(|ps|ps.len()==1)&&
        row_paragraphs.iter().flatten().copied().collect::<HashSet<_>>().len()==rows.len()&&
        row_sources.iter().all(|sources|sources.len()>1);
    let scope=|at:u64|->Option<usize>{
        if !exclusive{return None;}
        let p=paragraph(at)?;
        row_paragraphs.iter().position(|ps|ps.contains(&p))
    };
    let mut pending=HashSet::new();
    let mut unresolved=HashSet::new();
    for c in result["candidates"].as_array().into_iter().flatten(){
        if c["recipientId"].is_null(){
            if let Some(r)=c["kind"].as_str().and_then(role){
                pending.insert((c["start"].as_u64().and_then(scope),r));
            }
        }
    }
    for c in &document.occurrences{
        if let Some(r)=role(c.kind){
            let a=geometry.utf16(c.span.start) as u64;
            let b=geometry.utf16(c.span.end) as u64;
            if !covered(a,b){unresolved.insert((scope(a),r));}
        }
    }
    let absent=|owner:usize,r:&str|if document.incomplete{"INCOMPLETE"}
        else if pending.contains(&(None,r))||pending.contains(&(Some(owner),r)){"UNASSIGNED"}
        else if unresolved.contains(&(None,r))||unresolved.contains(&(Some(owner),r)){"UNRESOLVED"}
        else{"MISSING"};
    let written=|v:&Value|v.as_str().is_some_and(|s|!s.is_empty());
    let records=rows.into_iter().enumerate().map(|(owner,row)|{
        let items=row["items"].as_array().into_iter().flatten().collect::<Vec<_>>();
        let states=items.iter().map(|item|json!({
            "itemId":item["id"],
            "product":if written(&item["productId"]){"CONFIRMED"}else{"UNRESOLVED"},
            "quantity":if item["quantityConfirmed"]==true{"CONFIRMED"}
                else if item["quantity"].is_number(){"UNRESOLVED"}else{absent(owner,"quantity")}
        })).collect::<Vec<_>>();
        json!({"recipientId":row["id"],
            "name":if written(&row["name"]){"CONFIRMED"}else{absent(owner,"name")},
            "address":if written(&row["address"]){"CONFIRMED"}else{absent(owner,"address")},
            "contact":if written(&row["phone"])||written(&row["mobile"]){"CONFIRMED"}else{absent(owner,"contact")},
            "product":if items.is_empty(){absent(owner,"product")}
                else if items.iter().all(|item|written(&item["productId"])){"CONFIRMED"}else{"UNRESOLVED"},
            "items":states})
    }).collect::<Vec<_>>();
    json!({"schemaVersion":1,"complete":!document.incomplete,"recipients":records})
}
// Compare complete, source-backed business relationships. Coordinates
// distinguish two equal names/products in different parts of an order.
// An isolated labelled name is not an independent delivery relation.
// The order-count coordinate is part of the relationship itself,
// not a string that the boundary comparator must decode.
type BoundaryRelation=(String,u64,u64,String,String,Option<(u64,u64)>);
type BoundaryRelations=BTreeSet<BoundaryRelation>;
// An anchorless projection can contain actual delivery or item facts.
// Its empty display name is not an identity shared by every such row.
fn boundary_owner_key(row:&Value)->String{
    let name=row["name"].as_str().unwrap_or("");
    if let Some(a)=row["evidence"]["start"].as_u64(){return format!("{a}:{name}");}
    let first=row["sources"].as_array().into_iter().flatten().chain(
        row["items"].as_array().into_iter().flatten().flat_map(|item|
            item["sources"].as_array().into_iter().flatten()))
        .filter_map(|s|s["start"].as_u64()).min();
    format!("unanchored:{}:{name}",first.map_or_else(||"empty".to_owned(),|a|a.to_string()))
}
fn boundary_relationships(out:&Value)->BoundaryRelations{
    let mut relations=BoundaryRelations::new();
    for row in out["recipients"].as_array().into_iter().flatten(){
        let name=row["name"].as_str().unwrap_or("");
        let owner=boundary_owner_key(row);
        let mut supported=false;
        for source in row["sources"].as_array().into_iter().flatten(){
            let field=source["field"].as_str().unwrap_or("");
            // The two editable contact slots are presentation fields.
            // Both describe the same original contact role, including
            // a second mobile number projected into the phone slot.
            // Compare identity by source extent and value, never slot.
            let role=match field{
                "phone"|"mobile"=>"contact",
                "address"|"note"=>field,
                _=>continue,
            };
            if let Some((a,b))=source["start"].as_u64().zip(source["end"].as_u64()){
                supported=true;
                relations.insert((role.to_owned(),a,b,owner.clone(),
                    source["text"].as_str().unwrap_or("").to_owned(),None));
            }
        }
        for item in row["items"].as_array().into_iter().flatten(){
            // An unresolved SKU can still have a source-backed count.
            // Retain that relationship without treating its identity as
            // confirmed; an empty id remains distinct from a registered id.
            let id=item["productId"].as_str().unwrap_or("");
            if item["quantityConfirmed"]!=true{continue;}
            let sources=item["sources"].as_array().into_iter().flatten().collect::<Vec<_>>();
            let product=sources.iter().find(|s|s["field"]=="product");
            let quantity=sources.iter().find(|s|s["field"]=="quantity");
            if let (Some(p),Some(q))=(product,quantity){
                if let (Some(a),Some(b),Some(c),Some(d))=(p["start"].as_u64(),p["end"].as_u64(),
                    q["start"].as_u64(),q["end"].as_u64()){
                    supported=true;
                    relations.insert(("item".to_owned(),a,b,owner.clone(),
                        format!("{id}:{}:{}",item["variantId"],item["quantity"]),Some((c,d))));
                }
            }
        }
        if supported{
            for source in row["sources"].as_array().into_iter().flatten().filter(|s|s["field"]=="name"){
                if let Some((a,b))=source["start"].as_u64().zip(source["end"].as_u64()){
                    relations.insert(("name".to_owned(),a,b,owner.clone(),name.to_owned(),None));
                }
            }
        }
    }
    relations
}
// A boundary hypothesis must preserve source-backed facts, not a
// tentative recipient manufactured by the old record extent. Only a
// non-explicit name whose *entire* source becomes an actual item/count
// can be displaced here. Its other facts must survive at the item's
// independently supported local owner. Never discard a delivery field.
fn boundary_owner_corrections(base:&Value,next:&Value,geometry:&SourceGeometry<'_>,
    affected:&[(u64,u64)],base_relations:&BoundaryRelations,
    next_relations:&BoundaryRelations)->HashMap<String,String>{
    let mut corrections=HashMap::new();
    let rows=base["recipients"].as_array().into_iter().flatten();
    let next_rows=next["recipients"].as_array().into_iter().flatten().collect::<Vec<_>>();
    let in_affected=|a:u64,b:u64|affected.iter().any(|&(start,end)|start<=a&&b<=end);
    let paragraph=|offset:u64|{
        geometry.lines.iter().find(|line|geometry.utf16(line.start) as u64<=offset&&
            offset<geometry.utf16(line.start+line.text.len()) as u64).map(|line|line.paragraph)
    };
    for row in rows{
        let old_key=boundary_owner_key(row);
        if row["evidence"]["start"].as_u64().is_none(){
            // An anchorless projection may contain any combination of
            // delivery and item facts. Its old item membership is not
            // evidence for or against ownership. Compare every actual
            // source relation against each independently anchored local
            // composition; the changed boundary must contribute new
            // support at that same owner. Separately anchored unnamed
            // records are not handled by this correction.
            let old=base_relations.iter().filter(|r|r.3==old_key).collect::<Vec<_>>();
            if old.is_empty()||next_rows.iter().any(|r|boundary_owner_key(r)==old_key){continue;}
            let mut targets=BTreeSet::new();
            for other in &next_rows{
                let Some(owner)=other["evidence"]["start"].as_u64()else{continue;};
                if !old.iter().any(|r|paragraph(r.1).is_some_and(|p|paragraph(owner)==Some(p))){continue;}
                let key=boundary_owner_key(other);
                let same_facts=old.iter().all(|r|{
                    let mut moved=(**r).clone();
                    moved.3=key.clone();
                    next_relations.contains(&moved)
                });
                let distinct_new_relation=next_relations.iter().any(|r|
                    r.0!="name"&&r.3==key&&in_affected(r.1,r.2)&&
                    !base_relations.iter().any(|prior|
                        prior.0==r.0&&prior.1==r.1&&prior.2==r.2&&prior.4==r.4&&prior.5==r.5));
                if same_facts&&distinct_new_relation{targets.insert(key);}
            }
            if targets.len()==1{corrections.insert(old_key,targets.into_iter().next().unwrap());}
            continue;
        }
        let Some(a)=row["evidence"]["start"].as_u64()else{continue;};
        let Some(b)=row["evidence"]["end"].as_u64()else{continue;};
        let name=row["name"].as_str().unwrap_or("");
        if name.is_empty()||!in_affected(a,b){continue;}
        let explicit=base["candidates"].as_array().into_iter().flatten().any(|c|
            c["kind"]=="name"&&c["start"]==a&&c["end"]==b&&
            c["reason"].as_str().is_some_and(|reason|reason.starts_with("명시적 수취인 이름")));
        if explicit||next_rows.iter().any(|r|r["evidence"]["start"]==a&&r["name"]==name){continue;}
        let mut targets=BTreeSet::new();
        for other in &next_rows{
            let Some(owner)=other["evidence"]["start"].as_u64()else{continue;};
            if paragraph(a)!=paragraph(owner){continue;}
            let independently_supported=other["sources"].as_array().into_iter().flatten().any(|source|
                matches!(source["field"].as_str(),Some("address"|"phone"|"mobile")));
            if !independently_supported{continue;}
            // The tentative name may cover more than one item clause.
            // Include unresolved SKU identity when the item extent and
            // quantity are actually established. Compare source coverage
            // across the whole composition, not against a single SKU.
            let mut intervals=Vec::new();
            for item in other["items"].as_array().into_iter().flatten(){
                if item["quantityConfirmed"]!=true{continue;}
                let Some(sources)=item["sources"].as_array()else{continue;};
                let product=sources.iter().find(|source|source["field"]=="product");
                let quantity=sources.iter().find(|source|source["field"]=="quantity");
                if let (Some(p),Some(q))=(product,quantity){
                    if let (Some(ps),Some(pe),Some(qs),Some(qe))=(p["start"].as_u64(),p["end"].as_u64(),
                        q["start"].as_u64(),q["end"].as_u64()){
                        let extent=(ps.min(qs),pe.max(qe));
                        if in_affected(extent.0,extent.1){intervals.push(extent);}
                    }
                }
            }
            intervals.sort_unstable();
            let whitespace=|start:u64,end:u64|{
                let byte=|offset:u64|geometry.utf16_boundaries.binary_search_by_key(&(offset as usize),|&(_,u)|u)
                    .ok().map(|i|geometry.utf16_boundaries[i].0);
                byte(start).zip(byte(end)).and_then(|(s,e)|geometry.raw.get(s..e))
                    .is_some_and(|text|text.chars().all(char::is_whitespace))
            };
            let mut cursor=a;
            for (start,end) in intervals{
                if end<=cursor||start>=b{continue;}
                if start>cursor&&!whitespace(cursor,start){break;}
                cursor=cursor.max(end);
                if cursor>=b{break;}
            }
            if cursor>=b||(cursor>a&&whitespace(cursor,b)){
                targets.insert(format!("{owner}:{}",other["name"].as_str().unwrap_or("")));
            }
        }
        if targets.len()==1{corrections.insert(format!("{a}:{name}"),targets.into_iter().next().unwrap());}
    }
    corrections
}
fn corrected_boundary_relations(relations:&BoundaryRelations,corrections:&HashMap<String,String>)->BoundaryRelations{
    relations.iter().filter_map(|r|{
        let Some(owner)=corrections.get(&r.3)else{return Some(r.clone());};
        if r.0=="name"{return None;}
        let mut corrected=r.clone();
        corrected.3=owner.clone();
        Some(corrected)
    }).collect()
}
fn boundary_diagnostic_spans(value:&Value)->Vec<Vec<u64>>{
    let mut spans=Vec::new();
    for (i,row) in value["recipients"].as_array().into_iter().flatten().enumerate(){
        let owner=i as u64;
        spans.push(vec![owner,0,row["evidence"]["start"].as_u64().unwrap_or(0),
            row["evidence"]["end"].as_u64().unwrap_or(0),
            u64::from(row["name"].as_str().is_some_and(|n|!n.is_empty()))]);
        let sources=row["sources"].as_array().into_iter().flatten().chain(
            row["items"].as_array().into_iter().flatten().flat_map(|item|
                item["sources"].as_array().into_iter().flatten()));
        for source in sources{
            let kind=match source["field"].as_str(){Some("name")=>1,Some("mobile"|"phone")=>2,
                Some("address")=>3,Some("product")=>4,Some("quantity")=>5,_=>6};
            spans.push(vec![owner,kind,source["start"].as_u64().unwrap_or(0),
                source["end"].as_u64().unwrap_or(0),0]);
        }
    }
    spans
}
// Use the common item/quantity plan and its exact scoped candidates.
// No public JSON, repeated probe evaluation or selected SKU is required.
struct BoundaryItemRelation{
    product:(usize,usize),
    order_quantity:(usize,usize),
    source_start:usize,
    candidates:Arc<[model::ProductRelationCandidate]>,
}
#[derive(Default)]
struct RecordItemRelations{
    by_line:HashMap<usize,Vec<BoundaryItemRelation>>,
}
impl RecordItemRelations{
    fn from_plan(hits:&[ProductHit],events:&[Evidence],
        attachments:&[Vec<(usize,usize)>],quantity_links:&[Vec<Option<usize>>],
        boundary_lines:&HashSet<usize>)->Self{
        let mut result=Self::default();
        if boundary_lines.is_empty(){return result;}
        for (index,hit) in hits.iter().enumerate(){
            let e=&events[hit.evidence];
            if !boundary_lines.contains(&e.line){continue;}
            let product=(e.start,e.end);
            let mut seen=HashSet::new();
            for &(row,item) in &attachments[index]{
                let Some(q)=quantity_links[row][item]else{continue;};
                if !seen.insert(q){continue;}
                let count=&events[q];
                result.by_line.entry(e.line).or_default().push(BoundaryItemRelation{
                    product,order_quantity:(count.start,count.end),source_start:hit.source_start,
                    candidates:hit.source_input.as_ref().map_or_else(||
                        hit.identity_candidates.clone(),|input|input.candidates.clone()),
                });
            }
        }
        result
    }
    // Only the exact extra item/count relation can be explained by a
    // configuration of a shared independently ordered item. Registered
    // identity alternatives are not erased by a competing configuration.
    fn explained_items(&self,other:&Self,line:usize)->BTreeSet<((usize,usize),(usize,usize))>{
        let (Some(base),Some(other))=(self.by_line.get(&line),other.by_line.get(&line))
            else{return BTreeSet::new();};
        let contains=|outer:(usize,usize),inner:(usize,usize)|
            outer.0<=inner.0&&inner.1<=outer.1;
        let same=|a:&BoundaryItemRelation,b:&BoundaryItemRelation|
            a.product==b.product&&a.order_quantity==b.order_quantity;
        let mut explained=BTreeSet::new();
        for new in other{
            if base.iter().any(|old|same(old,new)){continue;}
            // A separately positioned eligible identity is an
            // independent competitor, even when its SKU is unresolved.
            if new.candidates.iter().any(|r|r.relation_status.participates()&&
                contains(new.product,(new.source_start+r.span.0,new.source_start+r.span.1))){continue;}
            let supported=base.iter().filter(|old|other.iter().any(|candidate|same(old,candidate)))
                .any(|old|{
                    if FieldTypeCandidate::overlaps(old.product,new.product)||
                        FieldTypeCandidate::overlaps(old.order_quantity,new.order_quantity){return false;}
                    old.candidates.iter().filter(|r|r.relation_status.participates()).any(|r|{
                        let identity=(old.source_start+r.span.0,old.source_start+r.span.1);
                        contains(old.product,identity)&&r.configuration.iter().any(|&(a,b)|{
                            let config=(old.source_start+a,old.source_start+b);
                            !FieldTypeCandidate::overlaps(config,old.product)&&
                                !FieldTypeCandidate::overlaps(config,old.order_quantity)&&
                                contains(config,new.product)&&contains(config,new.order_quantity)
                        })
                    })
                });
            if supported{explained.insert((new.product,new.order_quantity));}
        }
        explained
    }
}
struct RecordComposition{
    output:Value,
    item_relations:RecordItemRelations,
    // Reuse independently established links from the composition graph.
    // The boundary comparator must not mistake a provisional whole-row
    // owner for an explicit recipient membership constraint.
    local_delivery_links:BTreeMap<(u64,u64,u64),(u64,u64)>,
    // Identity proof and whether the common plan already protects its
    // count. A counted order must not vote again as a new product fact.
    independent_products:BTreeMap<(u64,u64,String,String),bool>,
}
impl RecordComposition{
    fn relationships(&self)->BoundaryRelations{
        boundary_relationships(&self.output)
    }
    fn preserves_uncounted_products(&self,next:&Self,corrections:&HashMap<String,String>)->bool{
        self.independent_products.iter().all(|((a,b,owner,id),counted)|{
            *counted||next.independent_products.contains_key(&(
                *a,*b,corrections.get(owner).unwrap_or(owner).clone(),id.clone()))
        })
    }
}
// Compare all evaluated views with the same relation contract.
// Only a proven competing configuration consumes the exact alternative
// item/count pair; all independent delivery and item facts survive.
struct BoundaryComparison{
    corrected:BoundaryRelations,
    corrected_owners:usize,
    preserves:bool,
    new_boundary_relation:bool,
    configuration_conflict:bool,
    viable:bool,
}
fn compare_boundary_views(base:&RecordComposition,base_relations:&BoundaryRelations,
    next:&RecordComposition,next_relations:&BoundaryRelations,geometry:&SourceGeometry<'_>,
    lines:&[usize],affected:&[(u64,u64)])->BoundaryComparison{
    let corrections=boundary_owner_corrections(&base.output,&next.output,geometry,affected,
        base_relations,next_relations);
    let configuration_conflict=lines.iter().any(|&line|
        !base.item_relations.explained_items(&next.item_relations,line).is_empty());
    let explained=lines.iter().flat_map(|&line|
        next.item_relations.explained_items(&base.item_relations,line))
        .map(|(p,q)|((geometry.utf16(p.0) as u64,geometry.utf16(p.1) as u64),
            (geometry.utf16(q.0) as u64,geometry.utf16(q.1) as u64)))
        .collect::<BTreeSet<_>>();
    let remove=|r:&BoundaryRelation|r.0=="item"&&r.5.is_some_and(|q|
        explained.contains(&((r.1,r.2),q)));
    let mut corrected=corrected_boundary_relations(base_relations,&corrections);
    // A new independently supported source link inside a separated
    // record can correct an inferred whole-row owner. Keep the old
    // recipient and every unrelated fact; explicit memberships cannot
    // be replaced. Use the same comparator for every boundary view.
    let mut relocated=0usize;
    let mut replacements=Vec::new();
    for old in &corrected{
        if !matches!(old.0.as_str(),"address"|"contact")||next_relations.contains(old)||
            !affected.iter().any(|&(a,b)|a<=old.1&&old.2<=b){continue;}
        let Some(previous)=base.output["recipients"].as_array().into_iter().flatten()
            .find(|row|boundary_owner_key(row)==old.3)else{continue;};
        let Some(previous_start)=previous["evidence"]["start"].as_u64()else{continue;};
        if base.output["candidates"].as_array().into_iter().flatten().any(|c|
            c["kind"]=="name"&&c["start"]==previous_start&&
            c["reason"].as_str().is_some_and(|s|s.starts_with("명시적 수취인 이름"))){continue;}
        let Some(&old_extent)=base.local_delivery_links.get(&(old.1,old.2,previous_start))else{continue;};
        let mut targets=next_relations.iter().filter(|new|{
            if new.0!=old.0||new.1!=old.1||new.2!=old.2||new.4!=old.4||new.3==old.3{return false;}
            let Some(row)=next.output["recipients"].as_array().into_iter().flatten()
                .find(|row|boundary_owner_key(row)==new.3)else{return false;};
            let Some(anchor)=row["evidence"]["start"].as_u64()else{return false;};
            let Some(&(a,b))=next.local_delivery_links.get(&(new.1,new.2,anchor))else{return false;};
            old_extent.0<=a&&b<=old_extent.1&&(previous_start<a||previous_start>=b)&&
                next.output["recipients"].as_array().into_iter().flatten()
                    .any(|row|boundary_owner_key(row)==old.3)
        });
        if let Some(target)=targets.next(){
            if targets.next().is_none(){replacements.push((old.clone(),target.clone()));}
        }
    }
    for (old,new) in replacements{corrected.remove(&old);corrected.insert(new);relocated+=1;}
    let prior=corrected.len();
    corrected.retain(|r|!remove(r));
    let explained_relation=corrected.len()<prior;
    let preserves=corrected.is_subset(next_relations)&&base.preserves_uncounted_products(next,&corrections);
    let new_boundary_relation=next_relations.difference(&corrected).any(|r|r.0!="name"&&
        affected.iter().any(|&(a,b)|a<=r.1&&r.2<=b));
    let viable=preserves&&!configuration_conflict&&
        (explained_relation||relocated>0||(corrections.is_empty()&&*next_relations!=corrected)||new_boundary_relation);
    BoundaryComparison{corrected,corrected_owners:corrections.len()+relocated,preserves,
        new_boundary_relation,configuration_conflict,viable}
}
// An unresolved configuration attachment is not an unresolved order
// relationship. Use only the already collected lexical fragments and
// the relations common to every surviving interpretation.
#[derive(Clone)]
struct BoundaryChoice{
    group:usize,
    partition:usize,
    deferred:Vec<(usize,usize)>,
}
fn boundary_choice_rows<'d,'a,'s>(document:&'d DocumentCandidates<'a,'s>,
    search:&ProductSearch<'a,'s>,shared:Option<&features::DocumentFeatures<'_,'_,'_>>,
    choices:&[BoundaryChoice],baseline:&[SelectedRecord<'d,'a>])->Option<Vec<SelectedRecord<'d,'a>>>{
    let partitions=choices.iter().map(|c|(c.group,c.partition)).collect::<Vec<_>>();
    let mut rows=document.evaluate_row_partition_reusing(search,shared,&partitions,Some(baseline));
    for span in choices.iter().flat_map(|c|&c.deferred){
        let row=rows.iter_mut().find(|r|
            (r.row.line.start,r.row.line.start+r.row.line.text.len())==*span)?;
        if row.zone!=SourceZone::Unspecified{return None;}
        row.unresolved=true;
        row.product_clause=false;
    }
    Some(rows)
}
// Compare complete item/count pairs against the configuration links
// retained at discovery, regardless of whether the competing item has
// a catalog identity. Only a shared independently ordered owner can
// supply a configuration claim. The claims are hypotheses, not a rule
// that every registered option string must be consumed as an option.
fn conflicting_configuration_fragments(view:&RecordComposition,partition:&RecordPartition,
    line:usize)->BTreeMap<(usize,usize),BTreeSet<((usize,usize),(usize,usize))>>{
    let mut conflicts=BTreeMap::new();
    let Some(items)=view.item_relations.by_line.get(&line)else{return conflicts;};
    let contains=|outer:(usize,usize),inner:(usize,usize)|outer.0<=inner.0&&inner.1<=outer.1;
    for claim in &partition.configuration_claims{
        let owner=items.iter().any(|order|
            contains(order.product,claim.identity)&&
            !FieldTypeCandidate::overlaps(order.order_quantity,claim.fragment)&&
            order.candidates.iter().any(|r|r.product_id==claim.product_id&&
                r.relation_status.participates()&&
                (order.source_start+r.span.0,order.source_start+r.span.1)==claim.identity));
        if !owner{continue;}
        for item in items.iter().filter(|item|
            contains(claim.fragment,item.product)&&contains(claim.fragment,item.order_quantity)){
            conflicts.entry(claim.fragment).or_insert_with(BTreeSet::new)
                .insert((item.product,item.order_quantity));
        }
    }
    conflicts
}
fn common_configuration_boundary<'a,'s>(document:&DocumentCandidates<'a,'s>,
    group:usize,views:&[(usize,RecordComposition,BoundaryRelations)],maximal:&[usize],
    geometry:&SourceGeometry<'_>)->Option<BoundaryChoice>{
    let partitions=&document.partitions[group];
    let line=document.rows[partitions[0].rows[0]].line.number;
    let first=*maximal.first()?;
    if maximal.len()<2||!maximal.iter().all(|&i|
        partitions[views[i].0].configuration_layout&&views[i].2==views[first].2){
        return None;
    }
    // The common facts include owner, identity and order-count source.
    // Differing independent orders/delivery facts are not reconciled
    // by choosing one view or taking their union.
    let items=views[first].1.item_relations.by_line.get(&line)?;
    let pairs=items.iter().map(|r|(r.product,r.order_quantity))
        .collect::<BTreeSet<_>>();
    if pairs.is_empty()||!maximal.iter().all(|&i|
        views[i].1.item_relations.by_line.get(&line).is_some_and(|other|
            other.iter().map(|r|(r.product,r.order_quantity)).collect::<BTreeSet<_>>()==pairs)){
        return None;
    }
    let contains=|outer:(usize,usize),inner:(usize,usize)|
        outer.0<=inner.0&&inner.1<=outer.1;
    let mut choices=Vec::new();
    for (p,partition) in partitions.iter().enumerate().skip(1){
        if partition.configuration_layout{continue;}
        let mut represented=BTreeSet::new();
        let mut deferred=Vec::new();
        let mut complete=true;
        for &index in &partition.rows{
            let row=&document.rows[index];
            let extent=(row.line.start,row.line.start+row.line.text.len());
            if row.explicit_zone.is_some()||row.ignored||row.note.is_some()||row.dispatch||
                row.raw_address.is_some()||!row.contacts.is_empty()||row.common_hint{
                complete=false;break;
            }
            let inside=pairs.iter().filter(|&&(product,count)|
                contains(extent,product)&&contains(extent,count)).copied().collect::<Vec<_>>();
            if inside.len()==1{
                represented.insert(inside[0]);
                continue;
            }
            if !inside.is_empty()||pairs.iter().any(|&(p,q)|
                FieldTypeCandidate::overlaps(extent,p)||FieldTypeCandidate::overlaps(extent,q)){
                complete=false;break;
            }
            // Every maximal evaluated view must explain the entire
            // fragment as configuration of an independent order. The
            // configuration's owner may differ across the views.
            let explained=maximal.iter().all(|&i|
                views[i].1.item_relations.by_line.get(&line).is_some_and(|orders|
                    orders.iter().any(|order|
                        pairs.contains(&(order.product,order.order_quantity))&&
                        order.candidates.iter().filter(|r|r.relation_status.participates()).any(|r|
                            contains(order.product,(order.source_start+r.span.0,order.source_start+r.span.1))&&
                            r.configuration.iter().any(|&(a,b)|
                                contains((order.source_start+a,order.source_start+b),extent))))));
            if !explained{complete=false;break;}
            deferred.push(extent);
        }
        if complete&&represented==pairs&&!deferred.is_empty()&&
            deferred.iter().all(|&(a,b)|geometry.raw.get(a..b).is_some()){
            choices.push(BoundaryChoice{group,partition:p,deferred});
        }
    }
    // Equivalent duplicate partitions have no decision significance.
    let first=choices.first()?;
    let extents=|c:&BoundaryChoice|partitions[c.partition].rows.iter().map(|&i|{
        let r=&document.rows[i].line;(r.start,r.start+r.text.len())
    }).collect::<Vec<_>>();
    let reference=extents(first);
    choices.iter().all(|c|c.deferred==first.deferred&&extents(c)==reference)
        .then(||first.clone())
}
fn compare_record_compositions<'a,'s>(mut base:RecordComposition,raw:&'a str,state:&'s Value,client:Option<&Value>,
    include_trace:bool,profile:weights::Profile,experiment:bool,geometry:&SourceGeometry<'a>,
    document:&DocumentCandidates<'a,'s>,
    shared_features:&Option<features::DocumentFeatures<'_,'a,'s>>,person_label:&Regex,
    search:&mut ProductSearch<'a,'s>,selected:&[SelectedRecord<'_,'a>],replay:Option<&learning_profile::ReplayPolicy<'_>>)->Result<Value,String>{
    // The baseline row sequence has already been evaluated. The
    // candidate pool and selected extents are immutable throughout
    // comparison; avoid rescanning the initial partition.
     let mut base_relations=None;
    let mut winners=Vec::<(BoundaryChoice,RecordComposition,BoundaryRelations)>::new();
    let mut ambiguous=false;
    let mut comparisons=Vec::new();
    for (g,group) in document.partitions.iter().enumerate(){
        if group.len()<2{continue;}
        let whole=&document.rows[group[0].rows[0]];
         if whole.ignored||whole.note.is_some()||whole.dispatch||
            group.iter().flat_map(|p|&p.rows).any(|&i|
                matches!(document.rows[i].explicit_zone,Some(SourceZone::Sender|SourceZone::Common))){continue;}
        let original=selected.iter().filter(|s|s.row.line.number==whole.line.number)
            .map(|s|(s.row.line.start,s.row.line.text.len(),s.unresolved)).collect::<Vec<_>>();
        let mut local=Vec::<(usize,RecordComposition,BoundaryRelations)>::new();
        let mut evaluated_extents=HashSet::new();
        evaluated_extents.insert(original);
        for (p,partition) in group.iter().enumerate(){
            let extent=partition.rows.iter().map(|&i|{
                let r=&document.rows[i].line;(r.start,r.text.len(),false)
            }).collect::<Vec<_>>();
            if !evaluated_extents.insert(extent){continue;}
            let base_relations=base_relations.get_or_insert_with(||base.relationships());
            let rows=document.evaluate_row_partition_reusing(search,shared_features.as_ref(),&[(g,p)],Some(selected));
            let next=evaluate_record_composition(raw,state,client,include_trace,profile,experiment,
                geometry,document,shared_features,person_label,search,rows,replay)?;
            let relations=next.relationships();
            // Retain independent established relationships, not the
            // previous partition coordinates. A mere increase in row
            // count or isolated names cannot prove a better boundary.
            let affected=[(geometry.utf16(whole.line.start) as u64,
                geometry.utf16(whole.line.start+whole.line.text.len()) as u64)];
            let comparison=compare_boundary_views(&base,base_relations,&next,&relations,
                geometry,&[whole.line.number],&affected);
            let viable=comparison.viable;
            if include_trace{
                comparisons.push(json!({"kind":"recordCompositionAlternative",
                    "startByte":whole.line.start,"partition":p,"recordCount":partition.rows.len(),
                    "preservesRelationships":comparison.preserves,"correctedOwners":comparison.corrected_owners,
                    "baseRecipients":base.output["recipients"].as_array().map_or(0,Vec::len),
                    "nextRecipients":next.output["recipients"].as_array().map_or(0,Vec::len),
                    "baseRelationships":base_relations.len(),"nextRelationships":relations.len(),
                    "lostRelationships":comparison.corrected.difference(&relations).count(),
                    "newRelationships":relations.difference(&comparison.corrected).count(),
                    "newBoundaryRelation":comparison.new_boundary_relation,
                    "configurationConflict":comparison.configuration_conflict,"viable":viable,
                    // Numeric coordinates and role flags permit debugging
                    // synthetic fixtures without printing personal values.
                    "baseSpans":boundary_diagnostic_spans(&base.output),"nextSpans":boundary_diagnostic_spans(&next.output)}));
            }
            if viable{local.push((p,next,relations));}
        }
        // Local views may both improve an incomplete baseline. Compare
        // them with each other before deciding that the line is ambiguous.
        // No extra document evaluations or partition combinations.
        let affected=[(geometry.utf16(whole.line.start) as u64,
            geometry.utf16(whole.line.start+whole.line.text.len()) as u64)];
        // Resolve the competing source role before comparing the
        // independent relations of different layouts. Do not let an
        // unsupported extra count determine which layout wins.
        let mut choices_by_partition=HashMap::<usize,BoundaryChoice>::new();
        let mut excluded=vec![false;local.len()];
        // Evaluate all conflicts against the immutable set of
        // alternatives before replacing any view. Insertion order
        // must not affect role eligibility or the surviving evidence.
        let conflicts_by_view=local.iter().map(|(p,view,_)|
            conflicting_configuration_fragments(view,&group[*p],whole.line.number))
            .collect::<Vec<_>>();
        let contested_by_view=conflicts_by_view.iter().map(|conflicts|
            conflicts.values().flatten().copied().collect::<BTreeSet<_>>())
            .collect::<Vec<_>>();
        let explained_by_view=(0..local.len()).map(|i|{
            !contested_by_view[i].is_empty()&&(0..local.len()).any(|j|i!=j&&
                conflicts_by_view[j].is_empty()&&
                contested_by_view[i].is_subset(&local[j].1.item_relations.explained_items(
                    &local[i].1.item_relations,whole.line.number))&&
                compare_boundary_views(&local[i].1,&local[i].2,&local[j].1,&local[j].2,
                    geometry,&[whole.line.number],&affected).viable)
        }).collect::<Vec<_>>();
        for i in 0..local.len(){
            let p=local[i].0;
            let conflicts=&conflicts_by_view[i];
            if conflicts.is_empty(){continue;}
            let contested_bytes=&contested_by_view[i];
            // Reuse an already established configuration view when
            // it preserves all independent facts.
            if explained_by_view[i]{excluded[i]=true;continue;}
            let choice=BoundaryChoice{group:g,partition:p,deferred:conflicts.keys().copied().collect()};
            let Some(rows)=boundary_choice_rows(document,search,shared_features.as_ref(),std::slice::from_ref(&choice),selected)
                else{excluded[i]=true;ambiguous=true;continue;};
            let candidate=evaluate_record_composition(raw,state,client,include_trace,profile,experiment,
                geometry,document,shared_features,person_label,search,rows,replay)?;
            let candidate_relations=candidate.relationships();
            let contested=contested_bytes.iter().map(|&(p,q)|
                ((geometry.utf16(p.0) as u64,geometry.utf16(p.1) as u64),
                 (geometry.utf16(q.0) as u64,geometry.utf16(q.1) as u64)))
                .collect::<BTreeSet<_>>();
            let expected=local[i].2.iter().filter(|r|r.0!="item"||
                !r.5.is_some_and(|q|contested.contains(&((r.1,r.2),q))))
                .cloned().collect::<BoundaryRelations>();
            let preserves=candidate_relations==expected&&local[i].1.preserves_uncounted_products(
                &candidate,&HashMap::new());
            if include_trace{comparisons.push(json!({
                "kind":"recordCompositionCommonRelations","startByte":whole.line.start,
                "partition":p,"deferredFragments":choice.deferred.len(),
                "preservesCommonRelations":preserves,"configurationRoleCompetition":true}));}
            if preserves{
                local[i].1=candidate;
                local[i].2=candidate_relations;
                choices_by_partition.insert(p,choice);
            }else{excluded[i]=true;ambiguous=true;}
        }
        let mut dominated=excluded.clone();
        for i in 0..local.len(){
            if excluded[i]{continue;}
            for j in i+1..local.len(){
                if excluded[j]{continue;}
                if local[i].2==local[j].2&&
                    local[i].1.output["recipients"]==local[j].1.output["recipients"]{continue;}
                let forward=compare_boundary_views(&local[i].1,&local[i].2,&local[j].1,&local[j].2,
                    geometry,&[whole.line.number],&affected);
                let reverse=compare_boundary_views(&local[j].1,&local[j].2,&local[i].1,&local[i].2,
                    geometry,&[whole.line.number],&affected);
                if forward.viable&&!reverse.viable{dominated[i]=true;}
                if reverse.viable&&!forward.viable{dominated[j]=true;}
                if include_trace{
                    comparisons.push(json!({"kind":"recordCompositionCompetition",
                        "startByte":whole.line.start,"leftPartition":local[i].0,"rightPartition":local[j].0,
                        "leftDominated":forward.viable&&!reverse.viable,
                        "rightDominated":reverse.viable&&!forward.viable,
                        "leftConfigurationConflict":reverse.configuration_conflict,
                        "rightConfigurationConflict":forward.configuration_conflict}));
                }
            }
        }
        let maximal=(0..local.len()).filter(|&i|!dominated[i]).collect::<Vec<_>>();
        if let Some(&first)=maximal.first(){
            // If equally supported views differ only in configuration
            // ownership, a validated unresolved view can retain the
            // exact same independent facts without choosing an owner.
            let neutral=maximal.iter().copied().find(|&i|
                choices_by_partition.contains_key(&local[i].0)&&
                maximal.iter().all(|&j|local[j].2==local[i].2&&
                    (group[local[j].0].configuration_layout||
                    choices_by_partition.get(&local[j].0).is_some_and(|c|
                        c.deferred==choices_by_partition[&local[i].0].deferred))));
            if let Some(index)=neutral.or_else(||
                maximal.iter().all(|&i|local[i].2==local[first].2&&
                    local[i].1.output["recipients"]==local[first].1.output["recipients"]).then_some(first)){
                let (p,view,relations)=local.swap_remove(index);
                let choice=choices_by_partition.remove(&p).unwrap_or(BoundaryChoice{
                    group:g,partition:p,deferred:vec![]});
                winners.push((choice,view,relations));
            }else{
                ambiguous=true;
                // Reuse the existing record carrier for the disputed
                // configuration. Re-evaluate the independent fragments
                // with the same source/quantity/delivery evaluator.
                if let Some(choice)=common_configuration_boundary(document,g,&local,&maximal,geometry){
                    if let Some(rows)=boundary_choice_rows(document,search,shared_features.as_ref(),std::slice::from_ref(&choice),selected){
                        let view=evaluate_record_composition(raw,state,client,include_trace,profile,experiment,
                            geometry,document,shared_features,person_label,search,rows,replay)?;
                        let relations=view.relationships();
                        // Re-evaluation must establish precisely the
                        // common independent facts, not invent a new one.
                        let preserves=relations==local[first].2&&maximal.iter().all(|&i|
                            local[i].1.preserves_uncounted_products(&view,&HashMap::new()));
                        if include_trace{
                            comparisons.push(json!({"kind":"recordCompositionCommonRelations",
                                "startByte":whole.line.start,"partition":choice.partition,
                                "deferredFragments":choice.deferred.len(),"preservesCommonRelations":preserves}));
                        }
                        if preserves{winners.push((choice,view,relations));}
                    }
                }
            }
        }else if !local.is_empty(){ambiguous=true;}
    }
    let count=winners.len();
    let mut accepted=false;
    let mut joint_evaluated=false;
    // An unresolved local boundary does not veto another line's
    // independently validated change.
    if count>0{
        if count==1{
            base=winners.pop().unwrap().1;
            accepted=true;
        }else if count>1{
            let choices=winners.iter().map(|(choice,_,_)|choice.clone()).collect::<Vec<_>>();
            let affected=choices.iter().map(|choice|{
                let line=&document.rows[document.partitions[choice.group][0].rows[0]].line;
                (geometry.utf16(line.start) as u64,geometry.utf16(line.start+line.text.len()) as u64)
            }).collect::<Vec<_>>();
            if let Some(rows)=boundary_choice_rows(document,search,shared_features.as_ref(),&choices,selected){
            let next=evaluate_record_composition(raw,state,client,include_trace,profile,experiment,
                geometry,document,shared_features,person_label,search,rows,replay)?;
            joint_evaluated=true;
            // Re-evaluate the combined partitions. Every independent
            // relationship from the winning single hypotheses must
            // survive, rather than accumulating their scores.
            let base_relations=base_relations.as_ref().expect("evaluated boundary");
            let next_relations=next.relationships();
            let lines=choices.iter().map(|choice|
                document.rows[document.partitions[choice.group][0].rows[0]].line.number).collect::<Vec<_>>();
            // Apply exactly the same comparison against the baseline
            // and each local winner. A configuration-explained item
            // is not an independent fact to carry into the joint view.
            let preserves=|view:&RecordComposition,relations:&BoundaryRelations|{
                let comparison=compare_boundary_views(view,relations,&next,&next_relations,
                    geometry,&lines,&affected);
                comparison.preserves&&!comparison.configuration_conflict
            };
            if preserves(&base,base_relations)&&winners.iter().all(|(_,view,relations)|
                preserves(view,relations)){
                base=next;
                accepted=true;
            }else{ambiguous=true;}
            }else{ambiguous=true;}
        }
    }
    if include_trace&&!comparisons.is_empty(){
        if let Some(log)=base.output["decisionTrace"]["entries"].as_array_mut(){
            log.extend(comparisons);
            log.push(json!({"kind":"recordCompositionDecision","alternativeSelected":accepted,
                "multipleSupportedAlternatives":ambiguous,"viableBoundaryCount":count,
                "jointCompositionEvaluated":joint_evaluated,
                "jointCompositionSelected":joint_evaluated&&accepted}));
        }
    }
    Ok(base.output)
}
fn evaluate_record_composition<'a,'s>(raw:&'a str,state:&'s Value,client:Option<&Value>,
    include_trace:bool,profile:weights::Profile,experiment:bool,geometry:&SourceGeometry<'a>,
    document:&DocumentCandidates<'a,'s>,shared_features:&Option<features::DocumentFeatures<'_,'a,'s>>,
    person_label:&Regex,mut search:&mut ProductSearch<'a,'s>,
    rows:Vec<SelectedRecord<'_,'a>>,replay:Option<&learning_profile::ReplayPolicy<'_>>)->Result<RecordComposition,String>{
    let mut trace=include_trace.then(Vec::<Value>::new);
    // This is only the cache-completeness signal, not certification that
    // all competing record/zone/type hypotheses have been discovered.
    debug_assert_eq!(document.incomplete,search.truncated);
    debug_assert_eq!(document.complete_occurrences().is_some(),!search.truncated);
    let mut events:Vec<Evidence>=Vec::new();
    // Deferred facts stay outside the ownership graph until its normal
    // decisions have completed. They remain ordinary unassigned source
    // candidates for the existing manual classification path.
    let mut deferred:Vec<Evidence>=Vec::new();
    // An unresolved type is not an ineligible source relationship.
    // Keep its name hypothesis separately until the existing ownership
    // graph is assembled. It cannot itself confirm a recipient.
    let mut competing_names:Vec<Evidence>=Vec::new();
    let mut alternative_names:Vec<Evidence>=Vec::new();
    let mut product_hits:Vec<ProductHit>=Vec::new();
    // A blank memo heading establishes a continuation boundary, not evidence.
    let mut note_continuation: Option<(usize,Option<usize>)>=None;
    let mut field_selections=Vec::<Option<FieldTypeSelection>>::with_capacity(rows.len());
    let mut type_competitions=Vec::new();
    // Details are dependent source facts, not independent recipient
    // anchors or extra ownership votes. Keep the selected base span.
    let mut details=Vec::<(Evidence,DocumentSpan)>::new();
    for (record_index,selection) in rows.iter().enumerate(){
        field_selections.push(None);
        let row=selection.row;
        let line=&row.line;
        let text=line.text.trim();
        let explicit_name=row.explicit_name;
        let near_delivery=row.near_delivery;
        let after_label=row.after_label;
        if selection.unresolved{
            let end=line.start+line.text.len();
            let first=document.occurrences.partition_point(|c|c.span.start<line.start);
            for c in document.occurrences[first..].iter().take_while(|c|c.span.start<end){
                if c.span.end>end{continue;}
                let kind=match c.kind{
                    "name"|"address"|"phone"|"mobile"|"quantity"|"note"=>c.kind,
                    "registered"|"alias"|"color"|"semantic"=>"product",
                    _=>continue,
                };
                add_match(&mut deferred,line,c.span.start-line.start,c.span.end-line.start,
                    kind,c.span.text(raw).to_owned(),"레코드 경계 상충; 확인 필요");
            }
            if document.incomplete{
                // Preserve the exact unresolved source even if the probe
                // budget prevented a catalog candidate from being collected.
                let begin=line.text.len()-line.text.trim_start().len();
                if !text.is_empty(){
                    add_match(&mut deferred,line,begin,begin+text.len(),"unknown",
                        text.to_owned(),"공통 후보 수집 미완료; 확인 필요");
                }
            }
            note_continuation=None;
            continue;
        }
        if selection.zone==SourceZone::Sender{note_continuation=None;continue;}
        if row.labelled_postcode {
            note_continuation=None;
            continue;
        }
        // Parse an explicit dated dispatch instruction before recipient or
        // product heuristics. An ordinary order date or a question does not
        // become a confirmed dispatch request.
        if row.dispatch{
            let start=line.text.find(text).unwrap_or(0);
            *field_selections.last_mut().expect("selected record")=Some(
                evaluate_field_types(line.text,&[],&mut search,&mut trace,&[("note",(start,start+text.len()))],&row.quantities,None,None));
            add_match(&mut events,line,start,start+text.len(),"note",
                text.to_owned(),"발송 요청일 원문 구간");
            note_continuation=None;
            continue;
        }
        if row.ignored { continue; }
        // The TS recognizer extends a memo through subsequent non-field
        // lines in the same paragraph, stopping at any contact/address/item.
        if let Some((paragraph,previous))=note_continuation {
            let field=person_label.is_match(line.text)
                || row.note.is_some()
                || row.raw_address.is_some()
                || !row.contact_spans.is_empty()
                || (near_delivery && !other_recipient_field(text))
                || weak_recipient_hint(text)
                || (!row.quantities.is_empty()&&search.category_signal(line.text))
                || (search.probes.contains_key(line.text)&&
                    {let decision=search.decision(line.text);search.signal(line.text,&decision)});
            if !field && line.paragraph==paragraph {
                if !text.is_empty(){
                    if let Some(i)=previous{
                        events[i].end=line.start+line.text.len();
                        if !events[i].value.is_empty(){events[i].value.push('\n');}
                        events[i].value.push_str(text);
                    }else{
                        let start=line.text.len()-line.text.trim_start().len();
                        let i=add_match(&mut events,line,start,start+text.len(),"note",
                            text.to_owned(),"배송 요청사항 표제어");
                        note_continuation=Some((paragraph,Some(i)));
                    }
                }
                continue;
            }
            note_continuation=None;
        }
        if let Some(note)=&row.note{
            if note.value.is_empty()||note.span.0==note.span.1{
                note_continuation=Some((line.paragraph,None));
                continue;
            }
            let span=DocumentSpan::in_record(line,note.span);
            debug_assert!(document.contains_span("note",span));
            // The explicit note boundary is an independently established
            // type decision; do not reinterpret its payload as item fields.
            *field_selections.last_mut().expect("selected record")=Some(
                evaluate_field_types(line.text,&[],&mut search,&mut trace,&[("note",note.span)],&row.quantities,None,None));
            let i=add_match(&mut events,line,note.span.0,note.span.1,"note",
                note.value.clone(),"배송 요청사항 표제어");
            note_continuation=Some((line.paragraph,Some(i)));
            continue;
        }

        if let Some((a,b))=row.detail_span.filter(|_|selection.zone!=SourceZone::Common
            &&row.explicit_zone.is_none()&&!row.common_hint&&!selection.product_clause
            &&!text.contains([';','；','/','|'])){
            let span=DocumentSpan::in_record(line,(a,b));
            let explicit_detail=explicit_detail_span(line.text)==Some((a,b));
            // A detail can continue only the preceding selected record.
            // Even an unrecognized intervening row breaks the chain.
            let parent=record_index.checked_sub(1).and_then(|i|rows.get(i)).filter(|prior|
                !prior.unresolved&&!matches!(prior.zone,SourceZone::Sender|SourceZone::Common))
                .and_then(|prior|{
                    let p=&prior.row.line;
                    let end=p.start+p.text.len();
                    // Only the selected record's own label may occur
                    // before the detail value, never arbitrary gap text.
                    let gap_end=if explicit_detail{line.start}else{span.start};
                    if p.paragraph!=line.paragraph||p.number.abs_diff(line.number)>1||end>gap_end
                        ||!raw[end..gap_end].chars().all(|c|c.is_whitespace()||matches!(c,';'|'；'|'/')){
                        return None;
                    }
                    let inside=|e:&Evidence|p.start<=e.start&&e.end<=end;
                    if deferred.iter().chain(competing_names.iter()).any(inside){return None;}
                    if let Some((_,base))=details.last().filter(|(e,_)|inside(e)){
                        return Some(*base);
                    }
                    unique_candidate(events.iter().filter(|e|inside(e)&&e.kind=="address"
                        &&address_number(&e.value).is_some()&&raw[e.end..end].trim().is_empty()
                        &&!events.iter().any(|other|inside(other)&&other.start>=e.end
                            &&matches!(other.kind,"name"|"phone"|"mobile"|"product"|"quantity"|"note")))
                        .map(|e|DocumentSpan{start:e.start,end:e.end}))
                });
            // A rejected/ambiguous predecessor is still evidence of a
            // possible continuation, not permission to infer an item
            // from its unit numbers or to borrow another recipient.
            let unresolved_parent=parent.is_none()&&record_index.checked_sub(1)
                .and_then(|i|rows.get(i)).is_some_and(|prior|{
                    let p=&prior.row.line;
                    p.paragraph==line.paragraph&&p.number.abs_diff(line.number)<=1
                        &&p.start+p.text.len()<=line.start
                        &&(!prior.row.address_candidates.is_empty()||prior.row.detail_span.is_some())
                        &&(prior.unresolved||deferred.iter().any(|e|e.kind=="address"
                            &&p.start<=e.start&&e.end<=p.start+p.text.len()))
                });
            if parent.is_some()||explicit_detail||unresolved_parent{
                let full=&line.text[a..b];
                let mut exact_product=false;
                if let Some(probe)=search.probes.get(line.text){
                    model::visit_occurrences(&probe.hypotheses,|kind,_,_,extent|{
                        exact_product|=matches!(kind,"registered"|"alias")&&extent==(a,b);
                    });
                }
                let named=!explicit_detail&&!detail_unit_text(full)&&detail_named_text(full);
                let name_rival=named&&row.names.iter().any(|p|p.span==(a,b));
                // A bare name following only a base needs independent
                // evidence. A preceding accepted unit/section can
                // support it, unless a written name or SKU competes.
                let continued=parent.is_some_and(|base|details.last().is_some_and(|(e,p)|
                    *p==base&&e.line.abs_diff(line.number)<=1));
                if parent.is_none()||!explicit_detail&&(exact_product||!row.quantities.is_empty()
                    ||named&&(!continued||name_rival)){
                    add_match(&mut deferred,line,a,b,"address",full.to_owned(),
                        "상세주소 정보 또는 귀속 미확정; 확인 필요");
                    if !explicit_detail{
                        if name_rival{add_match(&mut deferred,line,a,b,"name",full.to_owned(),
                            "상세주소와 수취인명 상충; 확인 필요");}
                        if exact_product{add_match(&mut deferred,line,a,b,"product",full.to_owned(),
                            "상세주소와 상품 정보 상충; 확인 필요");}
                        for q in &row.quantities{add_match(&mut deferred,line,q.start,q.end,"quantity",q.value.to_string(),
                            "상세주소와 상품 정보 상충; 확인 필요");}
                    }
                    continue;
                }
                let parent=parent.expect("selected base span");
                let field=evaluate_field_types(line.text,&[],&mut search,&mut trace,
                    &[("address",(a,b))],&row.quantities,None,None);
                if field.selected.iter().any(|c|c.kind=="address"&&c.span==(a,b)){
                    details.push((Evidence{kind:"address",value:full.to_owned(),start:span.start,end:span.end,
                        line:line.number,paragraph:line.paragraph,reason:"들여쓰기된 상세주소 연속 행",
                        recipient:None,item_id:None},parent));
                    *field_selections.last_mut().expect("selected record")=Some(field);
                    continue;
                }
            }
        }

        let address=row.address;
        // Address candidates compete inside the common type assessment.
        // The collected start remains a lexical hint for cached product
        // slices; it no longer selects a destination value here.
        if let Some(log)=trace.as_mut(){
            for (kind,span) in row.address_candidates.iter().map(|c|("address",c.span))
                .chain(row.contacts.iter().map(|c|(c.kind,c.span))){
                if !row.independent_of_explicit_name(span){
                    log.push(json!({"kind":kind,"startByte":line.start+span.0,
                        "endByte":line.start+span.1,"decisionFamily":"informationType",
                        "eligible":false,"selected":false,"constraint":"explicit_name_boundary",
                        "weightProfile":profile.id}));
                }
            }
        }
        // Existing independently established field boundaries enter the
        // same type competition before any of them is projected.
        let boundaries=&row.field_constraints.fixed;
        let field_selection=if row.explicit_zone==Some(SourceZone::Common)||selection.product_clause{
                evaluate_field_types(line.text,&[],&mut search,&mut trace,boundaries,&row.quantities,Some(row),
                    replay.map(|p|(p,geometry,&mut type_competitions)))
            }else if document.incomplete&&explicit_name.is_some(){
                // Protect the explicit name and independently collected
                // delivery fields without evaluating unavailable probes.
                let proposal=NameProposal{span:explicit_name.expect("explicit name"),
                    requirement:NameRequirement::Structural};
                evaluate_field_types(line.text,&[proposal],&mut search,&mut trace,boundaries,&[],Some(row),None)
            }else{evaluate_field_types(line.text,&row.names,&mut search,&mut trace,boundaries,&row.quantities,Some(row),
                replay.map(|p|(p,geometry,&mut type_competitions)))};
        *field_selections.last_mut().expect("selected record")=Some(field_selection);
        let field_selection=field_selections.last().and_then(Option::as_ref).expect("field decision");
        for selected in field_selection.selected.iter().filter(|c|c.kind=="address"){
            let Some(candidate)=row.independent_addresses().find(|c|c.span==selected.span)else{continue;};
            if !field_selection.permits("address",candidate.span){continue;}
            let span=DocumentSpan::in_record(line,candidate.span);
            debug_assert!(document.contains_span("address",span));
            add_match(&mut events,line,candidate.span.0,candidate.span.1,"address",
                candidate.value.clone(),"배송주소 원문 구간");
            for q in &row.quantities{
                if q.start>=candidate.span.1&&line.text[candidate.span.1..q.start].trim().is_empty()&&
                    line.text[q.end..].trim().is_empty(){
                    add_match(&mut deferred,line,q.start,q.end,"quantity",q.value.to_string(),
                        "주소 뒤 수량 후보; 확인 필요");
                }
            }
        }

        // A common-product label owns the field, not a recipient name.
        // Keep its competing name hypotheses in the shared document pool.
        let name_span=field_selection.name;
        for candidate in &field_selection.recipient_alternatives{
            let (a,b)=candidate.span;
            add_match(&mut alternative_names,line,a,b,"name",line.text[a..b].to_owned(),
                "수취인 정보 유형 경합; 확인 필요");
        }
        // Keep a rejected envelope covering multiple independently
        // observed official bases available for document review.
        for &span in &row.field_constraints.invalid_addresses{
            if row.field_constraints.official_bases.iter()
                .filter(|b|span.0<=b.0&&b.1<=span.1).take(2).count()>1
                ||row.address_candidates.iter().find(|c|c.span==span)
                    .is_some_and(|c|independent_address_tail(&c.value).is_some()){
                add_match(&mut deferred,line,span.0,span.1,"address",line.text[span.0..span.1].to_owned(),
                    "독립 배송주소 상충; 확인 필요");
            }
        }
        for candidate in &field_selection.unresolved{
            let (a,b)=candidate.span;
            let value=if candidate.kind=="address"{
                row.independent_addresses().find(|c|c.span==candidate.span).map(|c|c.value.clone())
                    .unwrap_or_else(||line.text[a..b].to_owned())
            }else{line.text[a..b].to_owned()};
            let reason=if candidate.kind=="address"&&field_selection.unresolved.iter().any(|other|
                other.kind=="address"&&candidate.competes(other)){
                "독립 배송주소 상충; 확인 필요"
            }else{"정보 유형 상충; 확인 필요"};
            let destination=if candidate.kind=="name"{&mut competing_names}else{&mut deferred};
            add_match(destination,line,a,b,candidate.kind,value,reason);
        }
        if let Some((begin,end))=name_span{
            let span=DocumentSpan::in_record(line,(begin,end));
            debug_assert!(document.contains_span("name",span));
            add_match(&mut events,line,begin,end,"name",span.text(raw).to_owned(),
                if explicit_name.is_some()||after_label{"명시적 수취인 이름"}
                else{"수취인 필드 경계에서 원문 전체 보존"});
        }
        for contact in &row.contacts{
            let (a,b)=contact.span;
            if !field_selection.permits(contact.kind,contact.span)||
                name_span.is_some_and(|(start,end)|start<b&&a<end){continue;}
            debug_assert!(document.contains_span(contact.kind,DocumentSpan::in_record(line,(a,b))));
            add_match(&mut events,line,a,b,contact.kind,contact.value.clone(),"연락처 원문 구간");
        }
        let contact_spans=&row.contact_spans;
        // A name-only field cannot create a phantom product or quantity,
        // even if the name itself looks like a registered model.
        if explicit_name.is_some() || name_span.is_some_and(|(a,_)|
            line.text[..a].trim().is_empty()) || (after_label && name_span.is_some()){
            continue;
        }

        // parser.ts::logicalLines gives the address the whole line unless
        // a recognized/quantity-qualified SKU precedes the address.
        // Never infer a product from an address's five-digit postal code.
        if address.is_some()&&!row.model_before_address{continue;}
        let Some(slice)=row.product_slices.get(&name_span)else{continue;};
        // A contact-only lexical hint must not discard independently
        // positioned catalog evidence allowed by the existing field graph.
        if address.is_none() && ts_semantics::only_contact_or_identity(line.text,contact_spans) {
            let independent=search.probes.get(slice.matching).is_some_and(|probe|{
                let (identities,_)=model::quantity_role_spans(slice.matching,&probe.hypotheses);
                let mut found=false;
                model::visit_occurrences(&probe.hypotheses,|kind,_,_,(a,b)|{
                    if !matches!(kind,"registered"|"alias"){return;}
                    let span=(slice.offset+a,slice.offset+b);
                    found|=identities.binary_search(&(a,b)).is_ok()
                        &&field_selection.permits("product",span)
                        &&!contact_spans.iter().any(|&contact|
                            FieldTypeCandidate::overlaps(span,contact));
                });
                found
            });
            if !independent{continue;}
        }
        // An unresolved source role limits that source, not every
        // independent identity in the record. Require actual positioned
        // product evidence outside the conflict before entering the
        // common source-scope comparison. A broad unknown envelope
        // cannot turn the unresolved name into a fabricated item.
        if field_selection.unresolved.iter().any(|c|
            c.span.0<slice.offset+slice.text.len()&&slice.offset<c.span.1){
            let independent=search.probes.get(slice.matching).is_some_and(|p|{
                let (spans,_)=model::quantity_role_spans(slice.matching,&p.hypotheses);
                spans.iter().copied().any(|(a,b)|
                    field_selection.permits("product",(slice.offset+a,slice.offset+b)))
            });
            if !independent{continue;}
        }
        let trimmed=slice.text;
        if document.incomplete&&(!search.probes.contains_key(trimmed)
            ||!search.probes.contains_key(slice.matching)){
            add_match(&mut deferred,line,slice.offset,slice.offset+trimmed.len(),"unknown",
                trimmed.to_owned(),"공통 상품 후보 수집 미완료; 확인 필요");
            continue;
        }
        // Protect explicit non-product fields at selection, not collection.
        if is_money_or_header(trimmed)
            ||(trimmed.contains('|')&&trimmed.split('|').any(|c|matches!(c.trim(),"배송비"|"택배비"|"운임"))){
            continue;
        }
        let decision=search.decision(trimmed);
        if ts_semantics::only_contact_or_identity(trimmed,&slice.contact_spans)
            && slice.explicit_quantities.is_empty()
            && decision.pointer("/match/kind").and_then(Value::as_str)==Some("UNKNOWN") {
            continue;
        }
        if !search.signal(trimmed,&decision)&&!selection.product_clause{continue;}
        if trimmed.contains("발주일")||trimmed.contains("발송일"){continue;}
        let skip_until=slice.matching;
        // A SKU winner is not a source-role constraint. Compare every
        // positioned identity with the common field graph before choosing
        // the SKU and its source span. Reuse the exact same surviving
        // candidate pool for the quantity/configuration comparison.
        let Some((condition,scope))=search.probes.get(skip_until).and_then(|p|{
            let condition=slice.source_scope_condition(&p.hypotheses,field_selection);
            let scope=p.scoped_pool(skip_until,state,&condition)?;
            Some((condition,scope))
        })else{
            add_match(&mut deferred,line,slice.offset,slice.offset+trimmed.len(),"product",
                trimmed.to_owned(),"상품과 다른 정보의 원문 구간 상충; 확인 필요");
            continue;
        };
        // The same document-owned slice supplies the unscoped and
        // scoped relation inputs before weighted business SKU selection.
        let pool=scope.as_deref().unwrap_or(&search.probes.get(skip_until)
            .expect("prepared source pool").hypotheses);
        let source_input=slice.relation_input_for_condition(line.number,geometry,pool,&condition);
        let mut evaluated=if let Some(ref pool)=scope{
            evaluate_product_relations(skip_until,pool,include_trace,profile)
        }else{search.evaluation(skip_until)};
        evaluated.relations=source_input.candidates.clone();
        let relation_spans=evaluated.spans(line.start+slice.offset);
        let (quantity_values,competing_quantities,quantity_roles)=&source_input.roles;
        #[cfg(test)]
        {
            let base=line.start+slice.offset;
            for (span,order,cfg,declared) in quantity_roles{
                learning_relation_probe(11,&[base,base+span.0,base+span.1,order.len(),cfg.len(),*declared as usize]);
            }
        }
        let matched=evaluated.decision;
        // A number whose role competes with a product/configuration
        // remains a source candidate but is not a free detached count.
        // It cannot later be consumed by a different shipment.
        for q in competing_quantities{
            add_match(&mut deferred,line,slice.offset+q.start,slice.offset+q.end,
                "quantity",q.value.to_string(),"상품 구성과 주문 수량 상충; 확인 필요");
        }
        let offset=slice.offset;
        let term_span = matched.get("evidence").and_then(Value::as_object)
            .and_then(|o| Some((o.get("start")?.as_u64()? as usize,o.get("end")?.as_u64()? as usize)));
        // A shared written item role is distinct from competing SKU
        // occurrences. Use the already collected product slice and its
        // independent order-count/field boundaries, not a rank winner
        // or the min/max envelope of several SKU candidates.
        let role_span=if relation_spans.len()>1{
            let begin=line.start+offset;
            // A collected candidate that covers the others is a written
            // role extent (e.g. a full alias with its model substring).
            // Prefer an independently selected product field when it
            // covers the candidates. Never invent a candidate envelope.
            let covers=|(a,b):(usize,usize)|relation_spans.iter().all(|&(start,end)|
                begin+a<=start&&end<=begin+b);
            let explicit=field_selection.selected.iter().filter(|c|c.kind=="product"&&
                c.span.0>=offset&&c.span.1<=offset+skip_until.len())
                .map(|c|(c.span.0-offset,c.span.1-offset)).filter(|&span|covers(span))
                .min_by_key(|&(a,b)|b-a);
            let covering=explicit.or_else(||relation_spans.iter().map(|&(a,b)|(a-begin,b-begin))
                .find(|&span|covers(span)));
            if let Some(span)=covering{
                field_selection.permits("product",(offset+span.0,offset+span.1)).then_some(span)
            }else{
                    // Compare all existing lexical field boundaries,
                    // not the first selected/declared order count.
                    // A valid extent must cover the written identities
                    // and be compatible with every selected source role.
                    // Nested compatible prefix extents describe the
                    // same role; the narrowest independently bounded
                    // one leaves other original evidence untouched.
                    slice.quantities.iter().chain(slice.table_quantities.iter().map(|q|&q.quantity))
                        .filter(|q|q.start<=skip_until.len())
                        .filter_map(|q|trim_span(skip_until,0,q.start))
                        .chain(trim_span(skip_until,0,skip_until.len()))
                        .filter(|&(a,b)|covers((a,b))&&field_selection.permits("product",(offset+a,offset+b)))
                        .min_by_key(|&(a,b)|b-a)
                }
        }else{
            term_span.or_else(||{
                // An unregistered identity does not consume its independent
                // written count. Use the existing lexical and role evaluation:
                // one non-conflicting count, a distinct preceding item field,
                // and no remaining text after the count. Keep other unresolved
                // layouts on their existing path; never guess from a digit.
                if let ([lexical],[order])=(slice.quantities.as_slice(),quantity_values.as_slice()){
                    if lexical==order&&order.end<=skip_until.len()&&
                        skip_until[order.end..].trim().is_empty()&&
                        field_selection.permits("quantity",(offset+order.start,offset+order.end))&&
                        !quantity_roles.iter().any(|(span,_,configuration,_)|
                            *span==(order.start,order.end)&&!configuration.is_empty()){
                        if let Some(span)=trim_span(skip_until,0,order.start).filter(|&(a,b)|
                            field_selection.permits("product",(offset+a,offset+b))){
                            return Some(span);
                        }
                    }
                }
                Some((0,skip_until.len()))
            })
        };
        let Some((p_start,p_end))=role_span else{
            // Different source roles cannot be manufactured into one
            // item. Existing record-partition competition can resolve
            // their boundaries; preserve only the affected facts here.
            for &(start,end) in &relation_spans{
                let (a,b)=(start-line.start,end-line.start);
                add_match(&mut deferred,line,a,b,"product",raw[start..end].to_owned(),
                    "상품 원문 경계 상충; 확인 필요");
            }
            for q in quantity_values{
                if field_selection.permits("quantity",(offset+q.start,offset+q.end)){
                    add_match(&mut deferred,line,offset+q.start,offset+q.end,"quantity",
                        q.value.to_string(),"품목 경계 상충; 수량 확인 필요");
                }
            }
            continue;
        };
        let scope=evaluate_item_scope(trimmed,slice.offset,row.explicit_zone==Some(SourceZone::Common),
            field_selection,&evaluated.relations);
        // model spans are byte offsets inside this Rust module.
        let p_start = p_start.min(skip_until.len());
        let p_end = p_end.min(skip_until.len()).max(p_start);
        let p_start = if skip_until.is_char_boundary(p_start) { p_start } else { 0 };
        let p_end = if skip_until.is_char_boundary(p_end) { p_end } else { skip_until.len() };
        // The chosen span must be backed by the previously evaluated
        // source scope. This is a final integrity check, not the former
        // winner-first eligibility filter. Preserve conflicts for review.
        let verified_extent=relation_spans.len()>1&&role_span==Some((p_start,p_end));
        if term_span.is_some()&&!verified_extent&&!field_selection.permits("product",(offset+p_start,offset+p_end)){
            add_match(&mut deferred,line,offset+p_start,offset+p_end,"product",
                skip_until[p_start..p_end].to_owned(),"상품 원문 관계 미확정; 확인 필요");
            continue;
        }
        let mut quantity_indexes = Vec::new();
        for q in quantity_values {
            if !field_selection.permits("quantity",(offset+q.start,offset+q.end)){continue;}
            debug_assert!(document.contains_span("quantity",
                DocumentSpan::in_record(line,(offset+q.start,offset+q.end))));
            let roles=quantity_roles.iter().find(|(span,..)|*span==(q.start,q.end));
            let disputed=roles.is_some_and(|(_,order,configuration,_)|!order.is_empty()&&!configuration.is_empty());
            let source=add_match(&mut events,line,offset+q.start,offset+q.end,
                "quantity",q.value.to_string(),if disputed{"상품 구성과 주문 수량 상충; 확인 필요"}
                    else{"상품 행에 명시된 수량"});
            quantity_indexes.push(source);
        }
        // The matching slice excludes recipient text, but preserve the
        // historical product raw line for reanalysis and manual identity.
        let original_product_line=line.text[..address.unwrap_or(line.text.len())].trim();
        let product_evidence = add_match(&mut events,line,offset+p_start,offset+p_end,
            "product",original_product_line.to_owned(),"상품명/모델명/별칭 인식 근거");
        product_hits.push(ProductHit {
            source_condition:Some((row.index,name_span)),
            source_input:Some(source_input),
            evidence:product_evidence,source_start:line.start+offset,
            line:line.number,raw:original_product_line.to_owned(),
            decision:matched,identity_candidates:Arc::default(),
            quantity_roles:Vec::new(),quantities:quantity_indexes,
            // An inferred hint in the entire row is not an item-scope
            // instruction: a separately recognized name/address may
            // contain the same words. Use the item source extent, while
            // preserving explicit common field labels.
            scope,
            // order-evidence.ts:358-368: a common total is not a
            // per-recipient quantity without explicit 'each' evidence.
            each:Regex::new(r"(?i)(?:각각?|수취인마다|한\s*분당).*(?:\d+|한|두|세)\s*(?:개|대)|씩")
                .expect("each-recipient quantity").is_match(trimmed),
        });
        // TS OrderEvidence.value is the parsed product field, not the whole
        // mixed recipient/phone row or all columns from a shipment table.
        // Its evidence span still points only to the actual matched token.
        if let Some(hit)=product_hits.last() {
            // parser.ts::logicalLines splits model+quantity from an inline
            // delivery-address line. Without a detected address it retains
            // the original physical product line in candidate.value, even
            // when the line also contains a contact/person. Do not shorten
            // the top-level candidate solely because a phone was detected.
            let displayed=if address.is_some() {
                ts_product_display(hit,&events).0.to_owned()
            } else {hit.raw.clone()};
            events[product_evidence].value=displayed;
        }
    }
    // A generic quantity line is evidence but cannot itself prove which SKU was ordered.
    for (selection,field_selection) in rows.iter().zip(&field_selections){
        if selection.unresolved||selection.zone==SourceZone::Sender{continue;}
        let row=selection.row;
        let line=&row.line;
        if events.iter().any(|e| e.kind == "quantity" && e.start>=line.start
            && e.end<=line.start+line.text.len()) { continue; }
        if row.ignored { continue; }
        if product_hits.iter().any(|h| h.source_start>=line.start
            && h.source_start<line.start+line.text.len()) { continue; }
        for q in &row.quantities{
            // An independently scanned quantity must not reuse characters
            // already owned by a recognized address/name/contact/memo span.
            // Preserve separately positioned quantities in mixed-field rows.
            let span=DocumentSpan::in_record(line,(q.start,q.end));
            let (start,end)=(span.start,span.end);
            debug_assert!(document.contains_span("quantity",span));
            let overlaps_field=events.iter().chain(details.iter().map(|(e,_)|e)).any(|e|
                matches!(e.kind,"address"|"name"|"phone"|"mobile"|"note")
                    && FieldTypeCandidate::overlaps((e.start,e.end),(start,end)));
            if overlaps_field||row.labelled_postcode||field_selection.as_ref().is_some_and(|decision|
                !decision.permits("quantity",(q.start,q.end)))||row.postal_span.is_some_and(|p|
                FieldTypeCandidate::overlaps(p,(q.start,q.end)))||
                deferred.iter().any(|e|FieldTypeCandidate::overlaps((e.start,e.end),(start,end))) { continue; }
            add_match(&mut events,line,q.start,q.end,"quantity",q.value.to_string(),
                "독립 수량 원문; 상품 연결은 별도 판정");
        }
    }

    // The candidate pool contains residual text even if neither name
    // nor product evaluation selected it. Preserve an entirely unprojected
    // record for review, rather than losing an unrelated mention. Do not
    // emit residual substrings inside already represented fields or
    // explicitly excluded sender/header records.
    for selection in &rows{
        let row=selection.row;
        let line=&row.line;
        if selection.unresolved||selection.zone==SourceZone::Sender||row.ignored||
            row.labelled_postcode||row.label_only{continue;}
        // A known heading or instruction prefix is not a new candidate.
        // An instruction ending alone excludes name classification, not
        // preservation of an unresolved preceding source mention.
        if non_recipient_field_prefix(line.text){continue;}
        let Some((a,b))=trim_span(line.text,0,line.text.len())else{continue;};
        let span=DocumentSpan::in_record(line,(a,b));
        if events.iter().chain(deferred.iter()).chain(competing_names.iter())
            .chain(details.iter().map(|(e,_)|e)).any(|e|e.start<span.end&&span.start<e.end){
            continue;
        }
        if document.contains_span("unknown",span)||document.contains_span("name",span){
            add_match(&mut deferred,line,a,b,"unknown",span.text(raw).to_owned(),
                "미분류 원문; 확인 필요");
        }
    }
    // All unresolved name types enter the same source graph regardless
    // of the presence of another established name. Their type remains
    // unresolved; a positional hypothesis must not confirm the name.
    let mut provisional=HashSet::<usize>::new();
    for candidate in competing_names{
        let before=events.len();
        let index=add_evidence(&mut events,candidate);
        if index==before{provisional.insert(index);}
    }
    let mut reconsidered_names=HashSet::new();
    for candidate in alternative_names{
        let before=events.len();
        let index=add_evidence(&mut events,candidate);
        if index==before{
            provisional.insert(index);
            reconsidered_names.insert(index);
        }
    }
    // Reuse one narrowed structural view for candidate discovery and
    // delivery/product/quantity ownership. Provisional names are not
    // established type evidence for detecting the repeated layout.
    let pattern_excluded=product_hits.iter().flat_map(|hit|hit.quantities.iter().copied()
        .chain((!hit.scope.is_individual()).then_some(hit.evidence))).chain(provisional.iter().copied())
        .collect::<HashSet<_>>();
    let cycles=shared_features.as_ref().and_then(|f|f.delivery_cycles(&events,&pattern_excluded));
    let initial_names=recipient_name_candidates(&events).into_iter()
        .filter(|i|!reconsidered_names.contains(i)).collect();
    let (mut anchors,mut representatives)=recipient_composition_anchors(&events,initial_names,
        &provisional,&rows,&product_hits,shared_features.as_ref(),cycles.as_ref(),&mut trace);
    // Empty raw text has no record hypothesis or source to preserve.
    if anchors.is_empty() && raw.trim().is_empty() {
        let mut empty=json!({"recipients":[],"candidates":[],"unassigned":[]});
        if include_trace{empty["decisionTrace"]=json!({"complete":true,"entries":[]});}
        if experiment{empty["weightExperiment"]=json!({"profile":profile.id,"version":profile.version,
            "pattern":null,"complete":!document.incomplete});}
        return Ok(RecordComposition{output:empty,item_relations:RecordItemRelations::default(),
            local_delivery_links:BTreeMap::new(),independent_products:BTreeMap::new()});
    }
    let reverse_roles=competing_product_roles(raw,&events,&product_hits,&search,include_trace,profile);
    let CompositionEvaluation{delivery_index,mut owners,conflict,addresses:_,contact_conflict_sources,
        mut product_owners,mut detached_owners,detached_assessments,independent,linked,explicit,
        type_confirmed,shared_destinations,composition_supported,supported_composition,
        candidate_to_recipient,manual_document,competitions}=compare_recipient_alternatives(&mut anchors,&mut representatives,&mut events,
            &rows,&mut product_hits,&mut provisional,&reconsidered_names,reverse_roles,&geometry,
            shared_features.as_ref(),cycles.as_ref(),&mut trace,profile,replay);
    let graph_size=anchors.len().max(1);
    let candidate_anchors=anchors.clone();
    for source in contact_conflict_sources.into_iter().flatten(){
        events[source].reason="연락처 구성 상충; 확인 필요";
    }
    // Every note compares the same source-backed compositions. Prefer
    // a unique paragraph/repeat relation; if none is observed, only a
    // unique supported document composition may inherit a general note.
    // A conflicting local anchor is not permission to use that fallback.
    if shared_features.is_some(){
        for (i,e) in events.iter().enumerate().filter(|(_,e)|e.kind=="note"){
            let eligible=|owner:usize|candidate_to_recipient[owner].is_some()&&
                supported_composition[owner];
            let local=linked.iter().enumerate().filter_map(|(owner,edges)|
                (eligible(owner)&&edges.iter().any(|&j|
                    same_delivery_block(&delivery_index.cycles,&events,i,j,shared_features.as_ref())))
                    .then_some(owner)).collect::<Vec<_>>();
            let local_anchors=anchors.iter().enumerate().filter_map(|(owner,&a)|
                same_delivery_block(&delivery_index.cycles,&events,i,a,shared_features.as_ref())
                    .then_some(owner)).collect::<Vec<_>>();
            let owner=match local.as_slice(){
                [owner] if local_anchors.is_empty()||local_anchors.contains(owner)=>Some(*owner),
                [] if local_anchors.is_empty()=>unique_candidate((0..graph_size).filter(|&o|
                    eligible(o)&&!anchors.get(o).is_some_and(|&a|
                        delivery_repeat_relation(&delivery_index.cycles,&events,i,a,shared_features.as_ref())
                            .is_some_and(|(_,a,b)|a!=b))&&
                    !linked[o].iter().any(|&j|
                        delivery_repeat_relation(&delivery_index.cycles,&events,i,j,shared_features.as_ref())
                            .is_some_and(|(_,a,b)|a!=b)))),
                _=>None,
            };
            // An isolated local name without a source-backed delivery
            // relation does not acquire a note by being the only anchor.
            owners[i]=owner;
            if let Some(log)=trace.as_mut(){
                log.push(json!({"kind":"noteOwner","startByte":e.start,"endByte":e.end,
                    "localRelationships":local,"localAnchors":local_anchors,
                    "selected":owner,"reason":"confirmed_composition_relationship"}));
            }
        }
    }
    drop(delivery_index);
    // Report final composition restrictions on the earlier local
    // comparisons as well. A recommendation is not a confirmed owner.
    if let Some(log)=trace.as_mut(){
        for entry in log.iter_mut(){
            if entry["kind"]=="recipientOwner"{
                let withheld=entry["selected"].as_u64().is_some()&&
                    entry["startByte"].as_u64().zip(entry["endByte"].as_u64())
                    .is_some_and(|(start,end)|events.iter().enumerate().any(|(i,e)|
                        matches!(e.kind,"address"|"phone"|"mobile")&&
                        e.start as u64==start&&e.end as u64==end&&
                        owners[i].is_none_or(|owner|e.kind=="address"&&conflict[owner]||
                            candidate_to_recipient.get(owner).copied().flatten().is_none())));
                if manual_document||withheld{
                    entry["selected"]=Value::Null;
                    entry["ambiguous"]=json!(true);
                    entry["confirmationBlocker"]=json!("recipient_composition_unconfirmed");
                }
            }else if entry["kind"]=="productOwner"&&
                (manual_document||entry["candidateRecipient"].as_u64().is_some_and(|owner|
                    candidate_to_recipient.get(owner as usize).copied().flatten().is_none())){
                entry["selected"]=json!(false);
            }
        }
        for (owner,relations) in linked.iter().enumerate(){
            let edges=relations.iter().map(|&i|json!({"kind":events[i].kind,
                "startByte":events[i].start,"endByte":events[i].end})).collect::<Vec<_>>();
            let quantity_alternatives=detached_assessments.iter().enumerate()
                .filter(|(_,decision)|decision.eligible(owner))
                .map(|(i,decision)|json!({"startByte":events[i].start,"endByte":events[i].end,
                    "recommended":decision.recommended==Some(owner),
                    "ownerSelected":decision.selected==Some(owner),
                    "itemLinkPending":true})).collect::<Vec<_>>();
            log.push(json!({"kind":"recipientComposition","candidateRecipient":owner,
                "present":{"relationships":edges,"independentSources":&independent[owner],
                    "pendingQuantityRelationships":quantity_alternatives,
                    "sharedOrder":shared_destinations.contains(&owner)},
                "absent":{"unassignedRelationships":edges},
                "selected":candidate_to_recipient[owner].is_some(),
                "explicit":explicit.get(owner).copied().unwrap_or(false),
                "anchorKind":candidate_anchors.get(owner).map(|&a|events[a].kind),
                "representativeAlternatives":representatives.get(owner).into_iter().flatten()
                    .map(|&i|json!({"kind":events[i].kind,"startByte":events[i].start,"endByte":events[i].end}))
                    .collect::<Vec<_>>(),
                "nameTypeConfirmed":candidate_anchors.get(owner).is_some_and(|&a|
                    events[a].kind=="name"&&type_confirmed[owner])}));
        }
    }
    {
        for (i,&a) in candidate_anchors.iter().enumerate(){
            let e=&mut events[a];
            if let Some(log)=trace.as_mut(){
                log.push(json!({"kind":"recipientAnchor","startByte":e.start,"endByte":e.end,
                    "candidateRecipient":i,"explicit":explicit[i],"anchorKind":e.kind,
                    "nameTypeConfirmed":e.kind=="name"&&type_confirmed[i],
                    "independentRelationship":composition_supported[i]||shared_destinations.contains(&i),
                    "selected":candidate_to_recipient[i].is_some(),
                    "projectedRecipient":candidate_to_recipient[i],
                    "reason":if candidate_to_recipient[i].is_some(){"supported_recipient_composition"}
                        else{"recipient_composition_unconfirmed"}}));
            }
            if candidate_to_recipient[i].is_none()&&e.kind=="name"&&type_confirmed[i]{e.reason="수취인 여부 미확정; 확인 필요";}
        }
    }
    anchors=candidate_anchors.iter().enumerate().filter_map(|(i,&a)|
        candidate_to_recipient[i].map(|_|a)).collect();
    let project=|owner:Option<usize>|owner.and_then(|i|
        candidate_to_recipient.get(i).copied().flatten());
    for (i,owner) in owners.iter_mut().enumerate(){
        // A selected delivery composition does not confirm its
        // unresolved lexical name alternative.
        *owner=if provisional.contains(&i){None}else{project(*owner)};
    }
    for owner in &mut product_owners{*owner=project(*owner);}
    for owner in &mut detached_owners{*owner=project(*owner);}
    let conflict=conflict.into_iter().enumerate().filter_map(|(i,value)|
        candidate_to_recipient[i].map(|_|value)).collect::<Vec<_>>();
    let mut recipients=anchors.iter().enumerate().map(|(i,&a)|{
        let e=&events[a];
        blank_recipient(&format!("recognition:recipient:{i}"),
            if e.kind=="name"&&!provisional.contains(&a){&e.value}else{""},
            (!provisional.contains(&a)).then_some(e),&geometry)
    }).collect::<Vec<_>>();
    // An unresolved record partition with no established composition
    // retains the existing empty editing row. It is not an accepted
    // delivery: no owner is projected and its original candidates stay
    // unassigned. A document rejected after evaluating named candidates
    // continues to use the document-level manual classification route.
    let unresolved_editor=manual_document&&candidate_anchors.is_empty()&&
        rows.iter().any(|selection|selection.unresolved);
    if recipients.is_empty()&&(!manual_document||unresolved_editor){
        recipients.push(blank_recipient("recognition:recipient:0","",None,&geometry));
    }
    let mut owner_trace=Vec::new();
    let mut postcodes=vec![HashSet::<String>::new();recipients.len()];
    for index in 0..events.len() {
        let Some(row_index)=owners[index]else{
            if matches!(events[index].kind,"address"|"phone"|"mobile"|"note")&&
                events[index].reason!="연락처 구성 상충; 확인 필요"{
                events[index].reason="배송정보 귀속 미확정; 확인 필요";
            }
            continue;
        };
        if events[index].kind=="address"&&conflict[row_index]{
            events[index].reason="독립 배송주소 상충; 확인 필요";
            continue;
        }
        let rid = recipients[row_index]["id"].as_str().unwrap_or("").to_owned();
        let e = &events[index];
        let kind = e.kind;
        // The legacy learning trace represents a two-sided adjacent
        // relation only. Do not claim that a non-adjacent selection
        // belongs to that pair. Full competition is in decisionTrace;
        // its learning representation belongs to the existing issue 6.
        if matches!(kind,"address"|"phone"|"mobile"){
            let boundary=candidate_anchors.partition_point(|&i|events[i].start<=e.start);
            if boundary>0&&boundary<candidate_anchors.len(){
                let previous=&events[candidate_anchors[boundary-1]];
                let next=&events[candidate_anchors[boundary]];
                let p=candidate_to_recipient[boundary-1];
                let n=candidate_to_recipient[boundary];
                if p.is_some()&&n.is_some()&&(p==Some(row_index)||n==Some(row_index))&&
                    previous.kind=="name"&&next.kind=="name"&&previous.start<e.start&&e.start<next.start{
                    let span=|x:&Evidence|json!({"kind":x.kind,
                        "start":geometry.utf16(x.start),"end":geometry.utf16(x.end)});
                    owner_trace.push(json!({"source":span(e),"selectedAnchor":span(&events[anchors[row_index]]),
                        "candidates":[{"anchor":span(previous),"relation":"previous"},
                            {"anchor":span(next),"relation":"next"}]}));
                }
            }
        }
        let v = e.value.clone();
        let previous = recipients[row_index][kind].as_str().unwrap_or("").to_owned();
        if previous.is_empty() {
            recipients[row_index][kind] = json!(v);
        } else if kind=="address" && !address_extends(&v,&previous) {
            recipients[row_index]["address"] = if address_extends(&previous,&v){json!(v)}
                else{json!(format!("{previous} {v}"))};
        } else if kind=="note" && !previous.lines().any(|line|line==v.as_str()) && previous!=v {
            // Multiple independent delivery instructions share the existing
            // note field. Preserve order and avoid duplicate exact lines.
            recipients[row_index]["note"]=json!(format!("{previous}\n{v}"));
        } else if (kind=="phone" || kind=="mobile") && previous != v {
            let other = if kind=="phone" { "mobile" } else { "phone" };
            if recipients[row_index][other].as_str().unwrap_or("").is_empty() {
                recipients[row_index][other] = json!(v);
            }
        }
        // When two mobile contacts are present, the second is retained in
        // the alternate phone field. TS source(row,c,other) records the
        // effective destination field, while the original evidence remains
        // of kind "mobile".
        let effective_field = if (kind=="phone" || kind=="mobile")
            && !previous.is_empty() && previous != v {
            let other=if kind=="phone" {"mobile"} else {"phone"};
            if recipients[row_index][other].as_str()==Some(v.as_str()) {
                other
            } else {kind}
        } else {kind};
        // Source assignments must refer to a value actually represented
        // in the destination slot. Do not fabricate a source link even
        // if an unforeseen composition could not be projected.
        if matches!(kind,"phone"|"mobile")&&recipients[row_index][effective_field].as_str()!=Some(v.as_str()){
            events[index].reason="연락처 구성 상충; 확인 필요";
            continue;
        }
        let mut src=source_json(&geometry,e,&rid,&rid);
        src["field"]=json!(effective_field);
        recipients[row_index]["sources"].as_array_mut().expect("sources").push(src);
        recipients[row_index]["candidates"].as_array_mut().expect("candidates")
            .push(json!({"id":format!("{}:{}:{}",kind,geometry.utf16(e.start),geometry.utf16(e.end)),
                "field":effective_field,"value":e.value,"label":e.value,
                "start":geometry.utf16(e.start),"end":geometry.utf16(e.end)}));
        events[index].recipient = Some(row_index);
    }
    // Attach only to a base that the existing composition actually
    // projected. An unresolved/conflicting base cannot acquire details.
    let mut detail_tail=HashMap::<DocumentSpan,String>::new();
    let mut enrichment_links=Vec::<(usize,DocumentSpan,DocumentSpan)>::new();
    for (mut detail,parent) in details{
        let owner=(!manual_document).then(||events.iter().find(|e|
            e.kind=="address"&&e.start==parent.start&&e.end==parent.end)).flatten()
            .and_then(|base|base.recipient.map(|owner|(owner,base.value.as_str())));
        if let Some((owner,base))=owner{
            let row=&mut recipients[owner];
            let previous=row["address"].as_str().unwrap_or("");
            let tail=detail_tail.get(&parent).map(String::as_str).unwrap_or(base);
            // Do not append to a different or already extended destination.
            if previous==tail||previous.strip_suffix(tail).is_some_and(|prefix|prefix.ends_with(' ')){
                let combined=format!("{previous} {}",detail.value);
                let next_tail=format!("{tail} {}",detail.value);
                let rid=row["id"].as_str().unwrap_or("").to_owned();
                row["address"]=json!(combined);
                row["sources"].as_array_mut().expect("sources").push(source_json(&geometry,&detail,&rid,&rid));
                row["candidates"].as_array_mut().expect("candidates").push(json!({
                    "id":format!("address:{}:{}",geometry.utf16(detail.start),geometry.utf16(detail.end)),
                    "field":"address","value":detail.value,"label":detail.value,
                    "start":geometry.utf16(detail.start),"end":geometry.utf16(detail.end)}));
                detail.recipient=Some(owner);
                if search.capture_address_enrichment{
                    enrichment_links.push((owner,parent,DocumentSpan{start:detail.start,end:detail.end}));
                }
                detail_tail.insert(parent,next_tail);
            }
        }
        if detail.recipient.is_none(){detail.reason="상세주소 귀속 미확정; 확인 필요";}
        if let Some(log)=trace.as_mut(){log.push(json!({"kind":"addressDetailOwner",
            "startByte":detail.start,"endByte":detail.end,
            "base":{"startByte":parent.start,"endByte":parent.end},"selected":detail.recipient}));}
        // Existing quantity planning indexes only the independent graph.
        // Preserve the detail as an ordinary output source afterwards.
        deferred.push(detail);
    }
    // Reuse the existing postal-code boundaries after all dependent
    // details have projected, so a written code after the final detail
    // is not mistaken for a missing code. Unassigned independent
    // address events still constrain adjacent code ownership.
    let address_events=||events.iter().chain(deferred.iter().filter(|e|e.recipient.is_some()))
        .filter(|e|e.kind=="address");
    for e in address_events(){
        if let Some(row_index)=e.recipient{
            if let Some(line)=rows.iter().map(|row|&row.row.line)
                .find(|line|line.number==e.line&&line.start<=e.start
                    &&e.start<line.start+line.text.len()){
                let prefix=&raw[line.start..e.start];
                if let Some(code)=postcode::before_address(prefix){
                    postcodes[row_index].insert(code.to_owned());
                }
                let tail=&line.text[e.start-line.start..];
                if let Some((_,code))=postcode::labelled_suffix(tail){
                    postcodes[row_index].insert(code.to_owned());
                }
                // A standalone labelled code belongs only to an unambiguous
                // immediately adjacent address in the same paragraph.
                for adjacent in [e.line.checked_sub(1),e.line.checked_add(1)]
                    .into_iter().flatten().filter_map(|i|geometry.lines.get(i)){
                    if adjacent.paragraph!=line.paragraph ||
                        adjacent.number.abs_diff(line.number)!=1{continue;}
                    if let Some(code)=postcode::labelled_line(adjacent.text){
                        let owners=address_events().filter(|other|other.paragraph==adjacent.paragraph
                            && other.line.abs_diff(adjacent.number)==1).count();
                        if owners==1{postcodes[row_index].insert(code.to_owned());}
                    }
                }
            }
        }
    }
    let mut enrichment=Vec::new();
    for (owner,(row,codes)) in recipients.iter_mut().zip(postcodes).enumerate() {
        if search.capture_address_enrichment{
            let mut proof=json!({"recipientId":row["id"],"postcodeConflict":codes.len()>1});
            if codes.len()>1{
                let mut written=codes.iter().map(String::as_str).collect::<Vec<_>>();
                written.sort_unstable();
                proof["sourcePostcodes"]=json!(written);
            }
            let mut links=enrichment_links.iter().filter(|(i,_,_)|*i==owner);
            if let Some((_,base,first))=links.next(){
                let mut parts=vec![*first];
                let same_base=links.all(|(_,parent,detail)|{
                    parts.push(*detail);
                    parent==base
                });
                let candidate_id=|span:DocumentSpan|json!({"id":format!("address:{}:{}",
                    geometry.utf16(span.start),geometry.utf16(span.end))});
                // All details must have actually projected to this one
                // parent. No other independent address may share the row.
                let count=row["candidates"].as_array().into_iter().flatten()
                    .filter(|c|c["field"]=="address").count();
                if same_base&&count==parts.len()+1{
                    proof["base"]=candidate_id(*base);
                    proof["details"]=json!(parts.into_iter().map(candidate_id).collect::<Vec<_>>());
                }
            }
            enrichment.push(proof);
        }
        if codes.len()==1 {
            row["postcode"]=json!(codes.into_iter().next().unwrap());
        }
        if let Some(address) = row["address"].as_str().filter(|s| !s.is_empty()) {
            let (kind,status,parts) = address_info(address);
            if let Some(log)=trace.as_mut(){log.push(json!({"kind":"addressAssessment",
                "recipientId":row["id"],"format":kind,"completeness":status,"directoryValidation":"NOT_CHECKED"}));}
            row["addressKind"] = json!(kind);
            row["addressStatus"] = json!(status);
            row["addressParts"] = parts;
        }
    }
    let ItemQuantityPlan{attachments,quantity_links}=plan_item_quantities(
        &product_hits,&events,recipients.len(),&product_owners,&detached_owners,
        &mut trace,&geometry,shared_features.as_ref(),profile,&mut HashMap::new());
    // Only items on competing boundary lines need this view of the plan.
    let item_relations=if document.incomplete||shared_features.is_none(){
        RecordItemRelations::default()
    }else{
        RecordItemRelations::from_plan(&product_hits,&events,
            &attachments,&quantity_links,&document.boundary_lines)
    };
    for (hit_index,hit) in product_hits.iter().enumerate() {
        let attach_to=&attachments[hit_index];
        if hit.scope==ItemScope::Competing{
            events[hit.evidence].reason="공통 품목과 개별 품목 역할 상충; 확인 필요";
        }else if attach_to.is_empty()&&hit.scope.is_individual(){
            events[hit.evidence].reason="품목 귀속 미확정; 확인 필요";
        }
        for &(idx,item_at) in attach_to {
            let (display_raw,display_start)=ts_product_display(hit,&events);
            let id = format!("recognition:item:{}:{}", geometry.utf16(events[hit.evidence].start),idx);
            let rid = recipients[idx]["id"].as_str().unwrap_or("").to_owned();
            let selected_qty=quantity_links[idx][item_at];
            let unique = selected_qty.is_some();
            let quantity_value = selected_qty
                .and_then(|i|events[i].value.parse::<i64>().ok());
            let chosen = hit.decision.get("productId").and_then(Value::as_str)
                .filter(|s| !s.is_empty());
            let decision_name=hit.decision.get("name").and_then(Value::as_str)
                .filter(|s|!s.is_empty()).unwrap_or(display_raw);
            // parser.ts::parseLegacy strips numeric quantity tokens from
            // unregistered product display names (not registered SKU names).
            let name=if chosen.is_none() && !regex::Regex::new(
                    r"(?i)(?:BD\s*)?\d{3}[A-Za-z0-9-]*"
                ).expect("legacy unknown model").is_match(display_raw) {
                regex::Regex::new(r"(?i)\s*(?:\d+|세|삼)\s*(?:개|대|ea).*")
                    .expect("legacy bare quantity")
                    .replace(display_raw,"").trim().to_owned()
            } else {decision_name.to_owned()};
            let reason = hit.decision.get("recognitionReason").cloned().unwrap_or(Value::Null);
            let mut issues: Vec<String> = Vec::new();
            if chosen.is_none() {
                issues.push("제품명이 확인되지 않습니다.".into());
            }
            // analyzeEvidence.ts::attach strips unresolved single-quantity
            // notices from the Item. quantityConfirmed remains the only
            // explicit approval state; ambiguous multiple quantities persist.
            if !unique && !hit.quantities.is_empty() {
                issues.push("한 줄에 여러 상품과 수량 확인 필요".to_owned());
            }
            let mut term = if hit.scope.is_common() {json!({
                "kind":"COMMON_INHERIT",
                "term":hit.raw,
                "productIds":chosen.into_iter().collect::<Vec<_>>()
            })} else {hit.decision["match"].clone()};
            if !hit.scope.is_common() {
                // parseLegacy.ts::match.term is the entire product line for
                // registered NAME matches (not the small regex evidence).
                if term["kind"]=="NAME"
                    && term.get("aliasId").map_or(true,Value::is_null) {
                    // Source parser.ts chooses unknownModel before the
                    // full line even when the registered SKU matched.
                    let numeric=regex::Regex::new(
                        r"(?i)(?:BD\s*)?\d{3}[A-Za-z0-9-]*"
                    ).expect("legacy unknown term");
                    term["term"]=json!(numeric.find(display_raw)
                        .map(|m|m.as_str()).unwrap_or(display_raw));
                }
                // TypeScript omits undefined aliasId, not JSON null.
                if term["aliasId"].is_null() {
                    term.as_object_mut().map(|obj|obj.remove("aliasId"));
                }
            }
            let mut products=hit.decision["productCandidates"].clone();
            if let Some(candidates)=products.as_array_mut() {
                // This is the local parseLegacy(line) candidate contract.
                // Full-document offsets belong only to source evidence.
                let begin=hit.raw[..display_start].encode_utf16().count();
                let end=begin+display_raw.encode_utf16().count();
                for candidate in candidates {
                    candidate["start"]=json!(begin);
                    candidate["end"]=json!(end);
                    if let Some(pid)=candidate.get("productId").and_then(Value::as_str) {
                        if let Some(p)=model::products(state).into_iter()
                            .find(|p|p.get("id").and_then(Value::as_str)==Some(pid)) {
                            let name=p.get("name").and_then(Value::as_str).unwrap_or("");
                            let suppress=p.get("colorStatus").and_then(Value::as_str)
                                ==Some("NOT_REQUIRED");
                            let color=if suppress {String::new()} else {
                                let first=p.get("variants").and_then(Value::as_array)
                                    .and_then(|v|v.first());
                                ts_candidate_color_label(first
                                    .and_then(|v|v.get("color"))
                                    .and_then(Value::as_str).unwrap_or(""))
                            };
                            candidate["label"]=json!(format!("{name} {color}"));
                        }
                    }
                }
            }
            let mut item = json!({
                "id":id,"productId":chosen,"variantId":hit.decision["variantId"],
                "raw":display_raw,"name":name,
                "color":hit.decision["color"],"quantity":quantity_value,
                "quantityConfirmed":unique,"unitPrice":null,
                "origin":hit.decision.get("origin").and_then(Value::as_str).unwrap_or("FACTORY"),
                "defaulted":false,"issues":issues,
                "url":"","match":term,
                "productCandidates":products,"sources":[],
            });
            // An absent TypeScript optional property is not JSON null.
            if !reason.is_null() {item["recognitionReason"]=reason;}
            if let Some(conflict)=hit.decision.get("reviewConflict"){
                item["reviewConflict"]=conflict.clone();
            }
            if let Some(warning)=hit.decision.get("aliasRegistrationWarning"){
                item["aliasRegistrationWarning"]=warning.clone();
            }
            if hit.decision["colorConflict"]==true{
                item["colorConflict"]=json!(true);
                if chosen.is_none(){
                    item["issues"].as_array_mut().expect("issues")
                        .push(json!("발주서 색상 상충; 색상 확인 필요"));
                }
            }
            apply_registered_item(&mut item,state,client,
                hit.decision.get("color").and_then(Value::as_str).unwrap_or(""));
            let mut product_source=source_json(&geometry,&events[hit.evidence],&rid,&id);
            // parser.ts::productNameEvidence returns the registered model
            // token rather than the surrounding "(블랙)" color hint. Keep
            // recognition's original evidence intact; correct only the
            // Item-level source span consumed by UI highlighting.
            if chosen.is_some() {
                let evidence_text=product_source["text"].as_str().unwrap_or("");
                if evidence_text.contains('(') && evidence_text.contains(')') {
                    let original_len=evidence_text.encode_utf16().count();
                    if let Some(p)=model::products(state).into_iter().find(|p|
                        p.get("id").and_then(Value::as_str)==chosen) {
                        let mut spans:Vec<_>=model::model_names(p).iter().filter_map(|name|
                            model::find_term(&hit.raw,name,true)).collect();
                        spans.retain(|(begin,end)| {
                            *end>*begin && hit.raw[*begin..*end].encode_utf16().count()
                                <original_len
                        });
                        spans.sort_by(|a,b|
                            a.0.cmp(&b.0).then_with(||b.1.cmp(&a.1)));
                        if let Some((begin,end))=spans.first().copied() {
                            let start=hit.source_start+begin;
                            let finish=hit.source_start+end;
                            product_source["start"]=json!(geometry.utf16(start));
                            product_source["end"]=json!(geometry.utf16(finish));
                            product_source["text"]=json!(&hit.raw[begin..end]);
                            // TS analyzes product NameEvidence once and
                            // exposes the same narrowed source span in both
                            // Item.sources and the top-level evidence list.
                            // Previously Rust narrowed only Item.sources.
                            events[hit.evidence].start=start;
                            events[hit.evidence].end=finish;
                        }
                    }
                }
            }
            let mut sources=vec![product_source];
            if let Some(qi)=selected_qty {
                sources.push(source_json(&geometry,&events[qi],&rid,&id));
                events[qi].item_id=Some(id.clone());
                events[qi].recipient=Some(idx);
            }
            item["sources"] = json!(sources);
            recipients[idx]["items"].as_array_mut().expect("items").push(item);
            if events[hit.evidence].recipient.is_none() {
                events[hit.evidence].recipient=Some(idx);
                events[hit.evidence].item_id=Some(id.clone());
            }
        }
    }
    if let Some(log)=trace.as_mut(){
        for hit in &product_hits{
            // Original candidate coordinates and their own quantity
            // interpretations remain traceable after role projection.
            let candidate_refs=hit.relation_candidates();
            let role_refs=hit.quantities.iter().filter_map(|&source|
                hit.relation_role(source,&events).map(|role|(source,role))).collect::<Vec<_>>();
            if candidate_refs.len()<=1&&role_refs.is_empty(){continue;}
            let candidates=candidate_refs.iter().map(|c|json!({
                "productId":c.product_id,"variantId":c.variant_id,
                "identityEvidence":c.relation_status.label(),"applicable":c.relation_status.participates(),
                "startByte":hit.source_start+c.span.0,"endByte":hit.source_start+c.span.1,
                "configuration":c.configuration.iter().map(|&(a,b)|json!({
                    "startByte":hit.source_start+a,"endByte":hit.source_start+b})).collect::<Vec<_>>()
            })).collect::<Vec<_>>();
            let roles=role_refs.iter().map(|(source,(order,configuration,declared))|json!({
                "startByte":events[*source].start,"endByte":events[*source].end,
                "orderCandidates":order,"configurationCandidates":configuration,
                "declaredOrder":declared
            })).collect::<Vec<_>>();
            log.push(json!({"kind":"itemIdentityQuantityRoles",
                "startByte":events[hit.evidence].start,"endByte":events[hit.evidence].end,
                "candidates":candidates,"quantityRoles":roles}));
        }
    }
    for e in deferred{add_evidence(&mut events,e);}
    if manual_document{
        for e in &mut events{e.reason=MANUAL_DOCUMENT_REASON;}
    }
    validate_assignment_graph(raw,&events,&recipients)?;
    // Attach evidence to the outer rows, but do not fabricate product/quantity ownership.
    // Source order-evidence.ts sorts all evidence by source position before
    // assigning and returning candidates. A quantity inserted ahead of its
    // corresponding product in Rust must not reverse the public array order.
    let mut ordered=events.iter().collect::<Vec<_>>();
    ordered.sort_by_key(|e|(e.start,e.end));
    let mut unassigned=Vec::new();
    for e in &ordered {
        if e.recipient.is_none(){unassigned.push(e_json(&geometry,e)["id"].clone());}
    }
    let candidates: Vec<Value> = ordered.iter().map(|e| {
        let mut candidate=e_json(&geometry,e);
        if let Some(idx) = e.recipient {
            candidate["recipientId"]=recipients[idx]["id"].clone();
        }
        candidate
    }).collect();
    let mut result=json!({"recipients":recipients,"candidates":candidates,"unassigned":unassigned,
        "recipientOwnerTrace":{"schemaVersion":1,"decisions":owner_trace},
        "documentStructure":null});
    if search.capture_address_enrichment{
        result["localAddressEnrichment"]=Value::Array(enrichment);
    }
    if replay.is_some(){
        result["competitionInputs"]=Value::Array(competitions.into_iter().chain(type_competitions).map(|input|input.wire()).collect());
    }
    if document.incomplete{result["recognitionComplete"]=json!(false);}
    if let Some(mut log)=trace{
        // Every evaluated SKU probe is traceable back to its original
        // occurrence, including repeated text at distinct coordinates.
        for &(start,end) in &search.source_ranges{
            if let Some(decision)=search.probes.get(&raw[start..end]).and_then(|p|p.evaluated.as_ref()).map(|e|&e.decision){
                if let Some(candidates)=decision.get("decisionTrace"){
                    log.push(json!({"kind":"productCandidates","startByte":start,"endByte":end,
                        "outcome":decision["match"]["kind"],"selectedProductId":decision["productId"],
                        "candidates":candidates}));
                }
            }
        }
        // Preserve the disposition of every discovered candidate, including
        // candidates that never reached a product evaluation or output field.
        for c in &document.occurrences{
            let projected=events.iter().any(|e|e.start==c.span.start&&e.end==c.span.end&&
                (e.kind==c.kind||(e.kind=="product"&&matches!(c.kind,"registered"|"alias"|"color"|"semantic"))));
            log.push(json!({"kind":"sourceCandidate","family":c.kind,
                "startByte":c.span.start,"endByte":c.span.end,"productId":c.product,
                "projectedSpan":projected}));
        }
        result["decisionTrace"]=json!({"complete":!document.incomplete,"entries":log});
    }
    if experiment{
        result["weightExperiment"]=json!({"profile":profile.id,"version":profile.version,
            "pattern":shared_features.as_ref().map(|f|json!({"version":f.pattern.version,"roles":f.pattern.roles})),
            "complete":shared_features.is_some()});
    }
    let mut local_delivery_links=BTreeMap::new();
    let mut independent_products=BTreeMap::new();
    if !document.boundary_lines.is_empty(){
        // The graph has already evaluated independent membership.
        // Record source extents only; do not re-run ownership scoring.
        for (owner,sources) in independent.iter().enumerate(){
            let Some(&anchor)=candidate_anchors.get(owner)else{continue;};
            let Some(recipient)=candidate_to_recipient[owner]else{continue;};
            let name=&events[anchor];
            for &source in sources{
                let e=&events[source];
                if e.recipient!=Some(recipient)||!document.boundary_lines.contains(&e.line){continue;}
                if matches!(e.kind,"address"|"phone"|"mobile")&&source!=anchor{
                    let at=rows.partition_point(|r|r.row.line.start<=e.start).checked_sub(1);
                    if let Some(row)=at.and_then(|i|rows.get(i)).filter(|r|!r.unresolved){
                        let line=&row.row.line;
                        let end=line.start+line.text.len();
                        if line.start<=name.start&&name.end<=end&&e.end<=end{
                            local_delivery_links.insert((geometry.utf16(e.start) as u64,
                                geometry.utf16(e.end) as u64,geometry.utf16(name.start) as u64),
                                (geometry.utf16(line.start) as u64,geometry.utf16(end) as u64));
                        }
                    }
                }
                if e.kind!="product"{continue;}
                let Some((hit_index,hit))=product_hits.iter().enumerate().find(|(_,h)|h.evidence==source)else{continue;};
                let Some(id)=hit.decision["productId"].as_str().filter(|s|!s.is_empty())else{continue;};
                let counted=attachments[hit_index].iter().any(|&(row,item)|
                    row==recipient&&quantity_links[row][item].is_some());
                let Some(row)=result["recipients"].get(recipient)else{continue;};
                let owner=boundary_owner_key(row);
                // Keep identity proof coordinates, not a display envelope
                // or a provisional option value. Quantity status comes
                // from the same item plan, not a second decision.
                for c in hit.relation_candidates().iter().filter(|c|c.product_id==id&&matches!(c.relation_status,
                    model::IdentityRelationStatus::IndependentLiteral|model::IdentityRelationStatus::IndependentAlias|
                    model::IdentityRelationStatus::IndependentSemantic)){
                    let key=(geometry.utf16(hit.source_start+c.span.0) as u64,
                        geometry.utf16(hit.source_start+c.span.1) as u64,owner.clone(),id.to_owned());
                    independent_products.entry(key).and_modify(|v|*v|=counted).or_insert(counted);
                }
            }
        }
    }
    Ok(RecordComposition{output:result,item_relations,local_delivery_links,independent_products})
}

fn reanalyze(payload: &Value) -> Result<Value, String> {
    let old = payload.get("order").ok_or("reanalyze_order requires order")?;
    if !old.is_object() { return Err("order must be an object".into()); }
    let state = required_state(payload)?;
    let mut next = old.clone();
    // parser.ts::reanalyzeWithAliases only skips automatic parsing when
    // manualClassification is truthy, not merely present (false is valid).
    let manually_classified=match old.get("manualClassification") {
        None|Some(Value::Null)|Some(Value::Bool(false))=>false,
        Some(Value::Number(n))=>n.as_f64().map_or(false,|n|n!=0.0),
        Some(Value::String(s))=>!s.is_empty(),
        _=>true,
    };
    if manually_classified {return Ok(next);}
    let raw = old.get("analysisRaw").and_then(Value::as_str)
        .or_else(||old.get("raw").and_then(Value::as_str))
        .ok_or("order needs raw or analysisRaw")?;
    let client = state.get("clients").and_then(Value::as_array)
        .and_then(|xs|xs.iter().find(|c|
            c.get("id").and_then(Value::as_str)==old.get("clientId").and_then(Value::as_str)))
        .or_else(||old.get("clientSnapshot"));
    let mut client_context=client.cloned().unwrap_or_else(||json!({}));
    if let Some(mode)=old.get("orderType").filter(|v|matches!(v.as_str(),Some("AGENCY"|"DEALER"))){
        if client_context.is_object(){client_context["orderType"]=mode.clone();}
    }
    if client_context.is_object(){
        client_context["explicitSalesSelection"]=json!(has_explicit_sales_selection(old));
    }
    let snapshot=&old["confirmationSnapshot"];
    let official=if snapshot["raw"].as_str()==Some(raw){
        snapshot["recognitionBaseline"]["initialAnalysis"]["recognitionContext"].get("officialAddressEvidence")
    }else{None};
    let analysis = analyze_with_sender_review_bound(raw,state,Some(&client_context),false,
        weights::BASELINE,false,old.get("senderReview"),official,false,|_,_|Vec::new())?;
    // Null is a completed analysis with no sender, not a legacy order.
    next["senderReview"]=analysis["senderReview"].clone();
    let mut incoming = analysis["recipients"].as_array().cloned().unwrap_or_default();
    let prior = old.get("recipients").and_then(Value::as_array)
        .ok_or("order.recipients must be an array")?;
    let mut used=HashSet::<usize>::new();
    let mut recipient_rewrites=HashMap::<String,String>::new();
    let mut item_rewrites=HashMap::<String,String>::new();
    // order-evidence.ts::matchingRecipient receives the complete original
    // parsed rows, not partially updated rows from the reanalysis loop.
    let identity_rows=incoming.clone();
    for row in &mut incoming {
        let Some(index)=ts_semantics::matching_recipient(
            row,prior,&used,&identity_rows
        ) else {continue;};
        used.insert(index);
        let old_row=&prior[index];
        if let (Some(from),Some(to))=(row["id"].as_str(),old_row["id"].as_str()) {
            recipient_rewrites.insert(from.to_owned(),to.to_owned());
        }
        row["id"]=old_row["id"].clone();
        for key in ["shippingCharges","freightCode","vatDefault","vatOverride","lineVatOverrides"] {
            if let Some(v)=old_row.get(key) {row[key]=v.clone();}
        }
        let confirmed=old_row.get("confirmedFields").and_then(Value::as_array)
            .cloned().unwrap_or_default();
        if let Some(v)=old_row.get("confirmedFields") {
            row["confirmedFields"]=v.clone();
        } else if let Some(object)=row.as_object_mut(){
            object.remove("confirmedFields");
        }
        for field in confirmed.iter().filter_map(Value::as_str) {
            if ["name","address","phone","mobile","note"].contains(&field) {
                let same_address=field=="address" && row["address"]==old_row["address"];
                if let Some(value)=old_row.get(field) { row[field]=value.clone(); }
                if field=="address" {
                    if let Some(v)=old_row.get("postcode"){row["postcode"]=v.clone();}
                    else if !same_address{row.as_object_mut().unwrap().remove("postcode");}
                    if let Some(v)=old_row.get("addressStatus"){row["addressStatus"]=v.clone();}
                    if let Some(info)=old_row.get("officialAddress").filter(|info|
                        info.is_object()&&info["verifiedAddress"].as_str().is_some_and(|address|!address.is_empty())&&
                        info["postcode"].as_str().is_some_and(|code|code.len()==5&&code.bytes().all(|b|b.is_ascii_digit()))&&
                        info["verifiedAddress"]==row["address"]&&info["postcode"]==row["postcode"]){
                        row["officialAddress"]=info.clone();
                    }else if let Some(object)=row.as_object_mut(){object.remove("officialAddress");}
                    if let Some(v)=old_row.get("addressParts"){row["addressParts"]=v.clone();}
                }
            }
        }
        if let (Some(next_items),Some(old_items)) =
            (row["items"].as_array_mut(),old_row["items"].as_array()) {
            let mut consumed=HashSet::new();
            for item in next_items.iter_mut() {
                let matched:Vec<usize>=old_items.iter().enumerate().filter_map(|(i,p)|
                    (!consumed.contains(&i) && p["raw"]==item["raw"]).then_some(i)).collect();
                if matched.len()!=1 {continue;}
                let i=matched[0];
                consumed.insert(i);
                let previous=&old_items[i];
                let old_quantity_sources:Vec<_>=previous["sources"].as_array().into_iter()
                    .flatten().filter(|s|s["field"]=="quantity").map(|s|s["text"].clone()).collect();
                let new_quantity_sources:Vec<_>=item["sources"].as_array().into_iter()
                    .flatten().filter(|s|s["field"]=="quantity").map(|s|s["text"].clone()).collect();
                let changed=old_quantity_sources!=new_quantity_sources;
                let detected_quantity=item["quantity"].clone();
                let detected_confirmation=item["quantityConfirmed"].clone();
                let detected_issues=item["issues"].clone();
                let new_sources=item["sources"].clone();
                let source_material_states=item.get("sourceMaterialStates").cloned();
                let new_id=previous["id"].clone();
                if let (Some(from),Some(to))=(item["id"].as_str(),new_id.as_str()) {
                    item_rewrites.insert(from.to_owned(),to.to_owned());
                }
                if previous["manuallyConfirmed"]==true {
                    *item=previous.clone();
                }
                item["id"]=new_id.clone();
                item["sources"]=new_sources;
                if let Some(states)=source_material_states{item["sourceMaterialStates"]=states;}
                else if let Some(object)=item.as_object_mut(){object.remove("sourceMaterialStates");}
                if changed {
                    item["quantity"]=detected_quantity;
                    item["quantityConfirmed"]=detected_confirmation;
                    if let Some(issues)=item["issues"].as_array_mut(){
                        issues.retain(|v|!v.as_str().unwrap_or("").contains("수량"));
                        if let Some(new_issues)=detected_issues.as_array() {
                            issues.extend(new_issues.iter().filter(|v|v.as_str()
                                .unwrap_or("").contains("수량")).cloned());
                        }
                    }
                    if let Some(object)=item.as_object_mut(){object.remove("quantityApproval");}
                }
                if let Some(sources)=item["sources"].as_array_mut() {
                    for source in sources {
                        source["targetId"]=new_id.clone();
                        source["recipientId"]=old_row["id"].clone();
                    }
                }
            }
            // A changed product raw may deliberately prevent preserving
            // the previous Item ID. The new Item must nonetheless refer
            // to the *stable recipient* rather than the temporary analysis
            // recipient that was just replaced. Upstream TS currently
            // omits this rebinding for unmatched items (source defect).
            for item in next_items.iter_mut() {
                let item_id=item["id"].clone();
                if let Some(sources)=item["sources"].as_array_mut() {
                    for source in sources {
                        source["recipientId"]=old_row["id"].clone();
                        source["targetId"]=item_id.clone();
                    }
                }
            }
        }
        if let Some(sources)=row["sources"].as_array_mut() {
            for source in sources {source["targetId"]=old_row["id"].clone();
                source["recipientId"]=old_row["id"].clone();}
        }
    }
    // Candidate ownership has to refer to the same stable IDs as the rows.
    let mut candidates=analysis["candidates"].as_array().cloned().unwrap_or_default();
    for c in &mut candidates {
        if let Some(from)=c["recipientId"].as_str() {
            if let Some(to)=recipient_rewrites.get(from){c["recipientId"]=json!(to);}
        }
        if let Some(from)=c["itemId"].as_str() {
            if let Some(to)=item_rewrites.get(from){c["itemId"]=json!(to);}
        }
    }
    next["recipients"]=json!(incoming);
    next["analysisEvidence"]=json!(candidates);
    Ok(next)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn state() -> Value {
        json!({"products":[
            {"id":"p709","code":"709","name":"709 / 타공 상판","category":"보면대",
             "origin":"FACTORY","active":true,"variants":[{"id":"v709","color":"Black"}]},
            {"id":"p709-1","code":"709-1","name":"709-1 / 비타공 상판","category":"보면대",
             "origin":"FACTORY","active":true,"variants":[{"id":"v709-1","color":"Black"}]},
            {"id":"pgt","code":"GT-1","name":"GT-1 / 기타 스탠드","category":"기타",
             "origin":"FACTORY","active":true,"variants":[{"id":"vgt","color":"Black"}]}
        ],"aliases":[],"clients":[]})
    }

    // 201차: business expectations independent of the old decision order.
    // Use only synthetic sources and the actual production analysis entry.
    fn blind_spot_analysis(raw:&str,catalog:&Value)->Value{
        let out=analyze_with_trace(raw,catalog,None,true).expect("synthetic analysis");
        let plain=analyze(raw,catalog,None).expect("synthetic analysis without trace");
        for field in ["recipients","candidates","unassigned"]{
            assert_eq!(out[field],plain[field],"trace must not change {field}");
        }
        let units=raw.encode_utf16().collect::<Vec<_>>();
        let check=|s:&Value|{
            let a=s["start"].as_u64().expect("source start") as usize;
            let b=s["end"].as_u64().expect("source end") as usize;
            assert!(a<b&&b<=units.len(),"valid original UTF-16 extent");
            assert_eq!(String::from_utf16(&units[a..b]).unwrap(),s["text"].as_str().unwrap());
        };
        let rows=out["recipients"].as_array().unwrap();
        let unassigned=out["unassigned"].as_array().unwrap();
        for source in out["candidates"].as_array().unwrap(){
            check(source);
            if source["recipientId"].is_null(){
                assert!(unassigned.contains(&source["id"]));
            }else{
                assert!(rows.iter().any(|r|r["id"]==source["recipientId"]));
                assert!(!unassigned.contains(&source["id"]));
            }
        }
        let mut used_counts=HashSet::new();
        for row in rows{
            for source in row["sources"].as_array().unwrap(){
                check(source);
                assert_eq!(source["recipientId"],row["id"]);
                assert_eq!(source["targetId"],row["id"]);
            }
            for item in row["items"].as_array().unwrap(){
                let sources=item["sources"].as_array().unwrap();
                for source in sources{
                    check(source);
                    assert_eq!(source["recipientId"],row["id"]);
                    assert_eq!(source["targetId"],item["id"]);
                    if source["field"]=="quantity"{
                        // These fixtures have no common/each instruction.
                        assert!(used_counts.insert((source["start"].as_u64().unwrap(),
                            source["end"].as_u64().unwrap())),"count source reused");
                    }
                }
                let count=sources.iter().filter(|s|s["field"]=="quantity").count();
                assert_eq!(count,usize::from(item["quantityConfirmed"]==true));
                if count==0{assert!(item["quantity"].is_null());}
            }
        }
        out
    }

    fn blind_spot_role_diagnostic(out:&Value,case:usize){
        let entries=out["decisionTrace"]["entries"].as_array().unwrap();
        let num=|e:&Value,key:&str|e[key].as_u64().unwrap_or(0);
        let bit=|e:&Value,key:&str|usize::from(e[key]==true);
        // Only synthetic case identifiers, source coordinates, counts and flags.
        for e in entries{
            match e["kind"].as_str(){
                Some("recipientRoleAlternative")=>{
                    println!("SYNTHETIC_RECIPIENT_DIAGNOSTIC alternative={case},{},{},{},{},{},{},{},{},{}",
                        num(e,"sourceByte"),e["replacedByte"].as_u64().map_or(0,|v|v+1),
                        bit(e,"evaluated"),bit(e,"preservesIndependentRelations"),
                        bit(e,"newIndependentRelation"),bit(e,"independentNamePatternImproves"),
                        bit(e,"protectedItemQuantity"),bit(e,"independentQuantity"),bit(e,"viable"));
                    if let Some(lost)=e["lostRelations"].as_array(){
                        for link in lost{
                            println!("SYNTHETIC_RECIPIENT_DIAGNOSTIC alternative={case},99,{},{},{}",
                                link[0].as_u64().unwrap_or(0),link[1].as_u64().unwrap_or(0),
                                link[2].as_u64().map_or(0,|v|v+1));
                        }
                    }
                },
                Some("recipientRoleDecision")=>println!(
                    "SYNTHETIC_RECIPIENT_DIAGNOSTIC choice={case},98,{},{},{},{}",
                    bit(e,"alternativeSelected"),bit(e,"multipleSupportedAlternatives"),
                    num(e,"viableSourceCount"),bit(e,"jointCompositionSelected")),
                Some("recipientCompositionAlternative")=>println!(
                    "SYNTHETIC_RECIPIENT_DIAGNOSTIC representative={case},{},{},{},{},{}",
                    num(e,"startByte"),bit(e,"distinctDestination"),bit(e,"separateRepeat"),
                    bit(e,"separateItemBlocks"),bit(e,"entersOwnershipCompetition")),
                Some("recipientAnchor")=>println!(
                    "SYNTHETIC_RECIPIENT_DIAGNOSTIC anchors={case},{},{},{}",
                    num(e,"startByte"),bit(e,"selected"),bit(e,"independentRelationship")),
                _=>{}
            }
        }
    }


    #[test]
    fn blind_spot_cross_delivery_omission_does_not_move_materials(){
        let catalog=state();
        let fields=[
            ["수취인: 김가상","주소: 서울특별시 마포구 월드컵로 20","010-1234-5678","709","2개"],
            ["수취인: 박가상","주소: 부산광역시 해운대구 센텀로 10","010-2345-6789","GT-1","3개"],
            ["수취인: 이가상","주소: 경기도 의정부시 시민로 100","010-3456-7890","709-1","4개"],
        ];
        let names=["김가상","박가상","이가상"];
        let addresses=["서울특별시 마포구 월드컵로 20","부산광역시 해운대구 센텀로 10",
            "경기도 의정부시 시민로 100"];
        let ids=["p709","pgt","p709-1"];
        let mut failures=Vec::new();
        // Same three independent shipments, regular and mixed item order.
        // Preserve paragraph boundaries while deleting just one material.
        // No expected value is derived from the old implementation.
        for layout in 0..2{
            for variant in 0..16{
                let omitted=(variant>0).then(||((variant-1)/5,(variant-1)%5));
                let raw=(0..3).map(|i|{
                    let order=if layout==1&&i!=1{[3,4,0,2,1]}else{[0,1,2,3,4]};
                    order.into_iter().filter_map(|f|
                        (omitted!=Some((i,f))).then_some(fields[i][f]))
                        .collect::<Vec<_>>().join("\n")
                }).collect::<Vec<_>>().join("\n\n");
                let out=analyze_with_trace(&raw,&catalog,None,true).unwrap();
                let rows=out["recipients"].as_array().unwrap();
                let mut flags=0u32;
                if rows.len()!=3{flags|=1;}
                let mut seen=HashSet::new();
                for i in 0..3{
                    let missing=|f|omitted==Some((i,f));
                    // Use two surviving unique literal fields as alternatives
                    // for finding the expected shipment, never output row order.
                    let matches=rows.iter().filter(|r|
                        (!missing(0)&&r["name"]==names[i])||
                        (!missing(1)&&r["address"]==addresses[i])||
                        (!missing(2)&&r["mobile"]==fields[i][2])).collect::<Vec<_>>();
                    if matches.len()!=1{flags|=2<<(i*8);continue;}
                    let r=matches[0];
                    if !seen.insert(r["id"].as_str().unwrap()){flags|=2<<(i*8);}
                    if r["name"]!=if missing(0){""}else{names[i]}{flags|=4<<(i*8);}
                    if r["address"]!=if missing(1){""}else{addresses[i]}{flags|=8<<(i*8);}
                    if r["mobile"]!=if missing(2){""}else{fields[i][2]}||r["phone"]!=""{
                        flags|=16<<(i*8);
                    }
                    let items=r["items"].as_array().unwrap();
                    if missing(3){
                        if !items.is_empty(){flags|=32<<(i*8);}
                        if !out["candidates"].as_array().unwrap().iter().any(|c|
                            c["kind"]=="quantity"&&c["text"]==fields[i][4]&&c["recipientId"].is_null()){
                            flags|=64<<(i*8);
                        }
                    }else if items.len()!=1||items[0]["productId"]!=ids[i]{
                        flags|=32<<(i*8);
                    }else{
                        let expected=if missing(4){None}else{Some(i as u64+2)};
                        if items[0]["quantity"].as_u64()!=expected||
                            items[0]["quantityConfirmed"]!=expected.is_some(){
                            flags|=64<<(i*8);
                        }
                    }
                }
                // All variants are evaluated, including later cases after
                // a failure. Log synthetic case ordinals and flags only.
                println!("SYNTHETIC_RECIPIENT_DIAGNOSTIC choice=20107,{},{},{},{}",
                    layout,variant,rows.len(),flags);
                if flags!=0{
                    failures.push((layout,variant,flags));
                    // Coordinates and field role only, no names/addresses/
                    // phone or product text in CI diagnostics.
                    for c in out["candidates"].as_array().unwrap(){
                        let kind=match c["kind"].as_str(){
                            Some("name")=>1,Some("address")=>2,Some("phone"|"mobile")=>3,
                            Some("product")=>4,Some("quantity")=>5,_=>0};
                        let owner=rows.iter().position(|r|!c["recipientId"].is_null()&&
                            r["id"]==c["recipientId"]).map_or(0,|i|i+1);
                        println!("SYNTHETIC_RECIPIENT_DIAGNOSTIC choice=20108,{},{},{},{},{}",
                            layout,variant,kind,c["start"].as_u64().unwrap_or(0),owner);
                    }
                    blind_spot_role_diagnostic(&out,20107);
                }else{blind_spot_analysis(&raw,&catalog);}
            }
        }
        assert!(failures.is_empty(),"cross-delivery omission changed surviving material relations");
    }

    #[test]
    fn sole_candidate_does_not_override_independent_source_boundaries(){
        let raw="김가상\n서울특별시 마포구 월드컵로 20\n709\n\n경기도 의정부시 시민로 100\n010-3456-7890\nGT-1\n3개";
        let geometry=SourceGeometry::new(raw);
        let make=|kind:&'static str,value:&str|{
            let start=raw.find(value).unwrap();
            let p=features::position(&geometry,start);
            Evidence{kind,value:value.to_owned(),start,end:start+value.len(),
                line:p.line,paragraph:p.paragraph,reason:"test",recipient:None,item_id:None}
        };
        let events=vec![make("name","김가상"),make("address","서울특별시 마포구 월드컵로 20"),
            make("product","709"),make("address","경기도 의정부시 시민로 100"),
            make("mobile","010-3456-7890"),make("product","GT-1"),make("quantity","3개")];
        let anchors=[0];
        let profile=weights::BASELINE;
        let mut index=DeliveryOwnerIndex::build(&anchors,&events,&[],&geometry,None,None,None,profile);
        assert_eq!(sole_delivery_relation(0,1,&events,&index,None),Some("observed_local_relationship"));
        assert_eq!(sole_delivery_relation(0,2,&events,&index,None),Some("observed_local_relationship"));
        for source in 3..events.len(){
            assert_eq!(sole_delivery_relation(0,source,&events,&index,None),None);
            if source==3||source==4{
                assert_eq!(assess_recipient_owner(&anchors,&events,source,&geometry,None,
                    &index,true,true,&mut None,profile,None).selected,None);
            }
        }
        index.cycles=vec![Some(0),Some(0),Some(0),Some(1),Some(1),Some(1),Some(1)];
        for source in 3..events.len(){
            assert_eq!(sole_delivery_relation(0,source,&events,&index,None),None);
        }
        // A real single shipment may span blank lines. No requirement
        // for a complete address/contact pair or a rigid field order.
        let raw="김가상\n\n010-1234-5678";
        let geometry=SourceGeometry::new(raw);
        let events=vec![
            Evidence{kind:"name",value:"김가상".into(),start:0,end:"김가상".len(),
                line:0,paragraph:0,reason:"test",recipient:None,item_id:None},
            Evidence{kind:"mobile",value:"010-1234-5678".into(),start:raw.find("010").unwrap(),
                end:raw.len(),line:2,paragraph:1,reason:"test",recipient:None,item_id:None}];
        let index=DeliveryOwnerIndex::build(&anchors,&events,&[],&geometry,None,None,None,profile);
        assert_eq!(sole_delivery_relation(0,1,&events,&index,None),Some("compatible_document_continuation"));
    }
    #[test]
    fn omission_relations_are_independent_of_other_delivery_slots(){
        let catalog=state();
        let raw=concat!("수취인: 김가상\n주소: 서울특별시 마포구 월드컵로 20\n709\n\n",
            "수취인: 박가상\n주소: 경기도 의정부시 시민로 100\nGT-1 2개 3개");
        let out=blind_spot_analysis(raw,&catalog);
        let rows=out["recipients"].as_array().unwrap();
        assert_eq!(rows.len(),2);
        let a=rows.iter().find(|r|r["name"]=="김가상").unwrap();
        let b=rows.iter().find(|r|r["name"]=="박가상").unwrap();
        let states=out["materialStates"]["recipients"].as_array().unwrap();
        let state_a=states.iter().find(|r|r["recipientId"]==a["id"]).unwrap();
        let state_b=states.iter().find(|r|r["recipientId"]==b["id"]).unwrap();
        assert_eq!(state_a["items"][0]["quantity"],"MISSING");
        assert_ne!(state_b["items"][0]["quantity"],"MISSING");
        assert!(a["items"][0]["quantity"].is_null());
        assert!(b["items"][0]["quantity"].is_null());
        // A detached count must not acquire an unrelated item merely
        // because an intermediate owner filter removed other candidates.
        let raw="709\n\n3개";
        let geometry=SourceGeometry::new(raw);
        let events=vec![
            Evidence{kind:"product",value:"709".into(),start:0,end:3,line:0,paragraph:0,
                reason:"test",recipient:None,item_id:None},
            Evidence{kind:"quantity",value:"3".into(),start:raw.find("3개").unwrap(),
                end:raw.len(),line:2,paragraph:1,reason:"test",recipient:None,item_id:None}
        ];
        let hit=ProductHit{source_condition:None,source_input:None,evidence:0,source_start:0,line:0,raw:"709".into(),
            decision:Value::Null,identity_candidates:Arc::default(),quantity_roles:vec![],quantities:vec![],scope:ItemScope::Individual,each:false};
        for profile in weights::EXPERIMENTS{
            assert_eq!(evaluate_quantity_relationships(&[hit.clone()],&[0],&events,&[0,0],&DocumentRelationEvaluation::quantity_claims(&[hit.clone()],&events).0,&[1],0,
                &mut None,&geometry,None,profile,&mut HashMap::new()),vec![None]);
        }
    }
    #[test]
    fn common_item_scope_uses_final_individual_relations_not_emission_order(){
        let raw="709 공통\nGT-1";
        let geometry=SourceGeometry::new(raw);
        let events=vec![
            Evidence{kind:"product",value:"709".into(),start:0,end:3,line:0,paragraph:0,
                reason:"test",recipient:None,item_id:None},
            Evidence{kind:"product",value:"GT-1".into(),start:raw.find("GT-1").unwrap(),
                end:raw.len(),line:1,paragraph:0,reason:"test",recipient:None,item_id:None}
        ];
        let hit=|evidence,common|ProductHit{source_condition:None,source_input:None,evidence,source_start:events[evidence].start,
            line:events[evidence].line,raw:events[evidence].value.clone(),decision:Value::Null,identity_candidates:Arc::default(),quantity_roles:vec![],
            quantities:vec![],scope:if common{ItemScope::Common}else{ItemScope::Individual},each:false};
        for order in [false,true]{
            let (hits,owners,common)=if order{
                (vec![hit(1,false),hit(0,true)],vec![Some(0),None],1)
            }else{(vec![hit(0,true),hit(1,false)],vec![None,Some(0)],0)};
            let plan=plan_item_quantities(&hits,&events,2,&owners,&[None,None],
                &mut None,&geometry,None,weights::BASELINE,&mut HashMap::new());
            assert_eq!(plan.attachments[common],vec![(1,0)]);
            assert_eq!(plan.attachments[1-common],vec![(0,0)]);
        }
    }
    #[test]
    fn final_material_states_distinguish_absence_from_unassigned_sources(){
        let catalog=state();
        let raw="수취인: 김가상\n주소: 서울특별시 마포구 월드컵로 20\n010-1234-5678\nGT-1";
        let out=blind_spot_analysis(raw,&catalog);
        let r=&out["materialStates"]["recipients"][0];
        assert_eq!(r["name"],"CONFIRMED");
        assert_eq!(r["address"],"CONFIRMED");
        assert_eq!(r["contact"],"CONFIRMED");
        assert_eq!(r["product"],"CONFIRMED");
        assert_eq!(r["items"][0]["quantity"],"MISSING");
        assert_eq!(out["recipients"][0]["sourceMaterialStates"]["name"],"CONFIRMED");
        assert_eq!(out["recipients"][0]["items"][0]["sourceMaterialStates"]["quantity"],"MISSING");
        assert!(out["recipients"][0]["items"][0]["quantity"].is_null());
        let raw="수취인: 김가상\n주소: 서울특별시 마포구 월드컵로 20\n010-1234-5678\n3개";
        let out=blind_spot_analysis(raw,&catalog);
        assert!(out["recipients"][0]["items"].as_array().unwrap().is_empty());
        assert!(out["candidates"].as_array().unwrap().iter().any(|c|
            c["kind"]=="quantity"&&c["recipientId"].is_null()));
        assert_ne!(out["materialStates"]["recipients"][0]["product"],"CONFIRMED");
        let raw="수취인: 김가상\n주소: 서울특별시 마포구 월드컵로 20\nGT-1 2개 3개";
        let out=blind_spot_analysis(raw,&catalog);
        assert_eq!(out["materialStates"]["recipients"][0]["contact"],"MISSING");
        assert_ne!(out["materialStates"]["recipients"][0]["items"][0]["quantity"],"MISSING");
        assert_eq!(out["recipients"][0]["items"][0]["quantityConfirmed"],false);
        let plain=analyze(raw,&catalog,None).unwrap();
        assert_eq!(plain["materialStates"],out["materialStates"]);
    }
    #[test]
    fn blind_spot_single_delivery_omission_matrix(){
        let catalog=state();
        // Each field missing individually, and multiple optional fields.
        // A detached count cannot create an item where none was written.
        for mask in [0u8,1,2,4,8,16,2|4,1|4,2|4|16]{
            let raw=[
                (1,"수취인: 김가상"),(2,"주소: 서울특별시 마포구 월드컵로 20"),
                (4,"010-1234-5678"),(8,"GT-1 블랙"),(16,"3개")
            ].into_iter().filter_map(|(bit,s)|(mask&bit==0).then_some(s))
                .collect::<Vec<_>>().join("\n");
            let out=blind_spot_analysis(&raw,&catalog);
            let rows=out["recipients"].as_array().unwrap();
            // Synthetic-only diagnostics through the existing redacted CI log.
            // Code 20101: mask, row count, candidate count, unassigned count.
            println!("SYNTHETIC_RECIPIENT_DIAGNOSTIC choice=20101,{},{},{},{}",
                mask,rows.len(),out["candidates"].as_array().unwrap().len(),
                out["unassigned"].as_array().unwrap().len());
            if rows.len()!=1{blind_spot_role_diagnostic(&out,20101);}
            assert_eq!(rows.len(),1,"omission mask {mask}");
            let row=&rows[0];
            assert_eq!(row["name"],if mask&1==0{"김가상"}else{""},"mask {mask}");
            assert_eq!(row["address"],if mask&2==0{"서울특별시 마포구 월드컵로 20"}else{""},"mask {mask}");
            assert_eq!(row["mobile"],if mask&4==0{"010-1234-5678"}else{""},"mask {mask}");
            let items=row["items"].as_array().unwrap();
            if mask&8!=0{
                assert!(items.is_empty(),"missing product cannot be invented");
                assert!(out["candidates"].as_array().unwrap().iter().any(|c|
                    c["kind"]=="quantity"&&c["text"]=="3개"&&c["recipientId"].is_null()));
            }else{
                assert_eq!(items.len(),1,"mask {mask}");
                assert_eq!(items[0]["productId"],"pgt","mask {mask}");
                if mask&16==0{
                    assert_eq!(items[0]["quantity"],3,"mask {mask}");
                    assert_eq!(items[0]["quantityConfirmed"],true,"mask {mask}");
                }else{
                    assert!(items[0]["quantity"].is_null());
                    assert_eq!(items[0]["quantityConfirmed"],false);
                }
            }
        }
    }

    #[test]
    fn nameless_single_item_preserves_independent_contact(){
        // A product and a contact are independent written facts. The
        // absence of name/address must not discard either source.
        for raw in ["010-1234-5678\n\n709 2개","709 2개\n\n010-1234-5678"]{
            let out=blind_spot_analysis(raw,&state());
            let rows=out["recipients"].as_array().unwrap();
            assert_eq!(rows.len(),1);
            let row=&rows[0];
            assert_eq!(row["name"],"");
            assert_eq!(row["address"],"");
            assert_eq!(row["mobile"],"010-1234-5678");
            let items=row["items"].as_array().unwrap();
            assert_eq!(items.len(),1);
            assert_eq!(items[0]["productId"],"p709");
            assert_eq!(items[0]["quantity"],2);
            assert_eq!(items[0]["quantityConfirmed"],true);
            let units=raw.encode_utf16().collect::<Vec<_>>();
            let start=raw[..raw.find("010-1234-5678").unwrap()].encode_utf16().count();
            let observation=json!({"task":"type","source":{"start":start,"end":start+13,"text":"010-1234-5678"}});
            assert_eq!(observations::replay_field_value(&units,&out,&observation).as_deref(),Some("mobile"));
        }
    }

    #[test]
    fn blind_spot_nameless_irregular_partial_deliveries(){
        let raw=concat!(
            "주소: 서울특별시 마포구 월드컵로 20\n010-1234-5678\n709 2개\n\n",
            "GT-1 3개\n주소: 부산광역시 해운대구 센텀로 10\n\n",
            "010-3456-7890\n주소: 경기도 의정부시 시민로 100\n709-1 4개");
        let out=blind_spot_analysis(raw,&state());
        let rows=out["recipients"].as_array().unwrap();
        assert_eq!(rows.len(),3);
        for (address,mobile,id,q) in [
            ("서울특별시 마포구 월드컵로 20","010-1234-5678","p709",2),
            ("부산광역시 해운대구 센텀로 10","","pgt",3),
            ("경기도 의정부시 시민로 100","010-3456-7890","p709-1",4)
        ]{
            let row=rows.iter().find(|r|r["address"]==address).expect("independent destination");
            assert_eq!(row["name"],"");
            assert_eq!(row["mobile"],mobile);
            let items=row["items"].as_array().unwrap();
            assert_eq!(items.len(),1);
            assert_eq!(items[0]["productId"],id);
            assert_eq!(items[0]["quantity"],q);
            assert_eq!(items[0]["quantityConfirmed"],true);
        }
    }

    #[test]
    fn blind_spot_equal_field_values_do_not_merge_independent_deliveries(){
        for same_name in [true,false]{
            let second_name=if same_name{"김가상"}else{"박가상"};
            let second_address=if same_name{"부산광역시 해운대구 센텀로 10"}
                else{"서울특별시 마포구 월드컵로 20"};
            let raw=format!("수취인: 김가상\n주소: 서울특별시 마포구 월드컵로 20\n010-1234-5678\n709 2개\n\n수취인: {second_name}\n주소: {second_address}\n010-2345-6789\nGT-1 3개");
            let out=blind_spot_analysis(&raw,&state());
            let rows=out["recipients"].as_array().unwrap();
            assert_eq!(rows.len(),2);
            for (name,address,mobile,id,q) in [
                ("김가상","서울특별시 마포구 월드컵로 20","010-1234-5678","p709",2),
                (second_name,second_address,"010-2345-6789","pgt",3)
            ]{
                let r=rows.iter().find(|r|r["mobile"]==mobile).expect("distinct contact");
                assert_eq!(r["name"],name);
                assert_eq!(r["address"],address);
                assert_eq!(r["items"].as_array().unwrap().len(),1);
                assert_eq!(r["items"][0]["productId"],id);
                assert_eq!(r["items"][0]["quantity"],q);
                assert_eq!(r["items"][0]["quantityConfirmed"],true);
            }
        }
    }

    #[test]
    fn blind_spot_unresolved_identity_retains_actual_item_quantity_relation(){
        let mut catalog=state();
        catalog["aliases"]=json!([{"id":"conflicting-role","text":"GT-1 블랙","productId":"p709"}]);
        let raw="수취인: 김가상\n주소: 서울특별시 마포구 월드컵로 20\nGT-1 블랙\n010-1234-5678\n2개";
        let out=blind_spot_analysis(raw,&catalog);
        let rows=out["recipients"].as_array().unwrap();
        assert_eq!(rows.len(),1);
        let row=&rows[0];
        assert_eq!(row["name"],"김가상");
        assert_eq!(row["mobile"],"010-1234-5678");
        assert_eq!(row["address"],"서울특별시 마포구 월드컵로 20");
        let items=row["items"].as_array().unwrap();
        assert_eq!(items.len(),1);
        let item=&items[0];
        assert!(item["productId"].is_null());
        assert!(item["variantId"].is_null());
        assert!(item["productCandidates"].as_array().unwrap().len()>=2);
        assert_eq!(item["quantity"],2);
        assert_eq!(item["quantityConfirmed"],true);
    }

    #[test]
    fn blind_spot_missing_middle_quantity_preserves_independent_pairs(){
        let raw=concat!("수취인: 김가상\n주소: 서울특별시 마포구 월드컵로 20\n",
            "709 2개\nGT-1\n709-1 4개\n010-1234-5678");
        let out=blind_spot_analysis(raw,&state());
        let rows=out["recipients"].as_array().unwrap();
        assert_eq!(rows.len(),1);
        let items=rows[0]["items"].as_array().unwrap();
        assert_eq!(items.len(),3);
        for (id,q) in [("p709",Some(2)),("pgt",None),("p709-1",Some(4))]{
            let item=items.iter().find(|i|i["productId"]==id).expect("written item");
            assert_eq!(item["quantity"].as_i64(),q);
            assert_eq!(item["quantityConfirmed"],q.is_some());
        }
    }

    #[test]
    fn blind_spot_conflicting_roles_and_missing_fields_coexist(){
        let mut catalog=state();
        catalog["aliases"]=json!([{"id":"name-overlap","text":"가상상사","productId":"pgt"}]);
        let raw=concat!(
            "수취인: 김가상\n주소: 서울특별시 마포구 월드컵로 20\nGT-1 블랙\n010-1234-5678\n2개\n\n",
            "가상상사\n주소: 부산광역시 해운대구 센텀로 10\n709 3개\n\n",
            "수취인: 박가상\n주소: 경기도 의정부시 시민로 100\n010-3456-7890\n709-1 4개");
        let out=blind_spot_analysis(raw,&catalog);
        let rows=out["recipients"].as_array().unwrap();
        assert_eq!(rows.len(),3);
        // Code 20106: missing expected synthetic role is represented by
        // its fixture ordinal, not a written name or contact value.
        for (i,name) in ["김가상","가상상사","박가상"].iter().enumerate(){
            println!("SYNTHETIC_RECIPIENT_DIAGNOSTIC choice=20106,{},{}",
                i,usize::from(rows.iter().any(|r|r["name"].as_str()==Some(*name))));
        }
        blind_spot_role_diagnostic(&out,20106);
        for (name,mobile,id,q) in [("김가상","010-1234-5678","pgt",2),
            ("가상상사","","p709",3),("박가상","010-3456-7890","p709-1",4)]{
            let row=rows.iter().find(|r|r["name"]==name).expect("source recipient");
            assert_eq!(row["mobile"],mobile);
            assert_eq!(row["items"].as_array().unwrap().len(),1);
            assert_eq!(row["items"][0]["productId"],id);
            assert_eq!(row["items"][0]["quantity"],q);
            assert_eq!(row["items"][0]["quantityConfirmed"],true);
        }
    }

    #[test]
    fn blind_spot_multiple_deliveries_and_catalog_order_invariance(){
        let catalog=state();
        let raw=(0..8).map(|i|format!(
            "수취인: 가상기관{}\n주소: 서울특별시 마포구 월드컵로 {}\n010-5555-{:04}\n{} {}개",
            i+1,20+i,i+100,if i%2==0{"709"}else{"GT-1"},i+1))
            .collect::<Vec<_>>().join("\n\n");
        let out=blind_spot_analysis(&raw,&catalog);
        let rows=out["recipients"].as_array().unwrap();
        assert_eq!(rows.len(),8);
        for (i,r) in rows.iter().enumerate(){
            assert_eq!(r["name"],format!("가상기관{}",i+1));
            assert_eq!(r["items"].as_array().unwrap().len(),1);
            assert_eq!(r["items"][0]["productId"],if i%2==0{"p709"}else{"pgt"});
            assert_eq!(r["items"][0]["quantity"].as_u64(),Some((i+1) as u64));
            assert_eq!(r["items"][0]["quantityConfirmed"],true);
        }
        let mut reversed=catalog.clone();
        reversed["products"].as_array_mut().unwrap().reverse();
        let other=analyze(&raw,&reversed,None).unwrap();
        assert_eq!(out["recipients"],other["recipients"]);
    }

    #[test]
    fn common_candidates_preserve_competing_types_before_selection(){
        let state=state();
        let raw="GT-1 010-1234-5678\n709 2개 김가상 010-2345-6789\n송하인: 가상상사\n010-3456-7890";
        let mut search=ProductSearch::new(&state,"");
        let document=collect_document(&SourceGeometry::new(raw),&phone_regex(),&recipient_label(),&mut search);
        let rows=document.selected_rows(&search).into_iter().map(|r|r.row).collect::<Vec<_>>();
        assert_eq!(rows.len(),4);
        assert_eq!(&rows[0].line.text[rows[0].names[0].span.0..rows[0].names[0].span.1],"GT-1");
        assert_eq!(rows[0].names[0].requirement,NameRequirement::NotProduct);
        assert!(search.probes.get("GT-1").is_some_and(|p|p.evaluated.is_none()));
        assert!(search.probes.values().all(|p|p.evaluated.is_none()));
        assert_eq!(rows[1].quantities[0].value,2);
        assert!(rows[1].names.iter().any(|p|&rows[1].line.text[p.span.0..p.span.1]=="김가상"));
        // The collected row has no explicit zone; selected context
        // still protects the confirmed sender section.
        assert_eq!(rows[3].zone,SourceZone::Unspecified);
        assert_eq!(document.selected_rows(&search)[3].zone,SourceZone::Sender);
        assert_eq!(rows[3].contacts[0].value,"010-3456-7890");
        assert!(rows.iter().all(|r|r.line.text==&raw[r.line.start..r.line.start+r.line.text.len()]));
        let local=evaluate_field_types(rows[0].line.text,&rows[0].names,&mut search,&mut None,&[],&[],None,None);
        assert_eq!(local.name,None);
        assert!(local.recipient_alternatives.iter().any(|c|c.kind=="name"&&c.span==(0,4)));
        assert!(search.probes.get("GT-1").is_some_and(|p|p.evaluated.is_some()));
        // Exercise the normal analysis path, not just the local type
        // evaluator: the rank-losing source must reach composition
        // comparison without automatically becoming a recipient.
        let result=analyze_with_trace(raw,&state,None,true).unwrap();
        assert!(result["decisionTrace"]["entries"].as_array().unwrap().iter().any(|e|
            e["kind"]=="recipientRoleAlternative"&&e["sourceKind"]=="name"&&e["sourceByte"]==0&&
            e["evaluated"]==true));
        let plain=analyze(raw,&state,None).unwrap();
        assert_eq!(plain["recipients"],result["recipients"]);
    }
    #[test]
    fn explicit_same_line_recipient_records_keep_distinct_source_offsets(){
        let state=state();
        let raw="수취인: 김가상 010-1234-5678； 수취인: 이가상 010-2345-6789";
        let mut search=ProductSearch::new(&state,"");
        let document=collect_document(&SourceGeometry::new(raw),&phone_regex(),&recipient_label(),&mut search);
        let rows=document.selected_rows(&search).into_iter().map(|r|r.row).collect::<Vec<_>>();
        assert_eq!(rows.len(),2);
        assert_eq!(rows[0].line.number,rows[1].line.number);
        assert!(rows[0].line.start<rows[1].line.start);
        let output=analyze(raw,&state,None).unwrap();
        let recipients=output["recipients"].as_array().unwrap();
        assert_eq!(recipients.len(),2);
        assert_eq!(recipients[0]["name"],"김가상");
        assert_eq!(recipients[1]["name"],"이가상");
        assert_eq!(recipients[0]["mobile"],"010-1234-5678");
        assert_eq!(recipients[1]["mobile"],"010-2345-6789");
        let units:Vec<_>=raw.encode_utf16().collect();
        for recipient in recipients{
            for source in recipient["sources"].as_array().unwrap(){
                let a=source["start"].as_u64().unwrap() as usize;
                let b=source["end"].as_u64().unwrap() as usize;
                assert_eq!(String::from_utf16(&units[a..b]).unwrap(),source["text"].as_str().unwrap());
            }
        }
    }
    #[test]
    fn same_line_bare_product_boundaries_are_not_identity_decisions(){
        let state=state();
        let raw="709 2개 / GT-1 3개";
        let mut search=ProductSearch::new(&state,"");
        let document=collect_document(&SourceGeometry::new(raw),&phone_regex(),&recipient_label(),&mut search);
        let rows=document.selected_rows(&search).into_iter().map(|r|r.row).collect::<Vec<_>>();
        assert_eq!(rows.len(),2);
        assert_eq!(rows[0].line.number,rows[1].line.number);
        assert!(search.probes.values().all(|p|p.evaluated.is_none()));
        let result=analyze(raw,&state,None).unwrap();
        let items=result["recipients"][0]["items"].as_array().unwrap();
        assert_eq!(items.len(),2);
        assert_eq!(items[0]["productId"],"p709");
        assert_eq!(items[0]["quantity"],2);
        assert_eq!(items[1]["productId"],"pgt");
        assert_eq!(items[1]["quantity"],3);
        let ambiguous="709 2개 구성 / GT-1 3개";
        let mut other=ProductSearch::new(&state,"");
        assert_eq!(collect_document(&SourceGeometry::new(ambiguous),&phone_regex(),&recipient_label(),&mut other).selected_rows(&other).len(),2);
        let result=analyze(ambiguous,&state,None).unwrap();
        let items=result["recipients"][0]["items"].as_array().unwrap();
        assert_eq!(items.len(),2);
        assert_eq!(items[0]["productId"],"p709");
        assert!(items[0]["quantity"].is_null());
        assert_eq!(items[1]["productId"],"pgt");
        assert_eq!(items[1]["quantity"],3);
    }
    #[test]
    fn distinct_sender_groups_preserve_source_ownership_without_field_mixing(){
        let state=state();
        let raw="송하인: 가상상사\n02-123-4567\n송하인: 가상악기사\n031-234-5678\n수취인: 김가상\n서울특별시 마포구 월드컵로 20\n010-2345-6789\n709 1개";
        let out=analyze(raw,&state,None).unwrap();
        let review=&out["senderReview"];
        let groups=review["groups"].as_array().unwrap();
        assert_eq!(groups.len(),2);
        assert_eq!(groups[0]["fields"]["name"],"가상상사");
        assert_eq!(groups[0]["fields"]["phone"],"02-123-4567");
        assert_eq!(groups[1]["fields"]["name"],"가상악기사");
        assert_eq!(groups[1]["fields"]["phone"],"031-234-5678");
        assert_eq!(review["fields"],json!({}));
        assert_eq!(review["dispatch"]["status"],"ambiguous");
        assert!(review["dispatch"].get("groupIndex").is_none());
        let spans=groups.iter().flat_map(|g|g["spans"].as_array().unwrap().iter().cloned())
            .collect::<Vec<_>>();
        assert_eq!(review["spans"],json!(spans));
        assert_eq!(review["spans"],out["senderIsolationSpans"]);
        assert_eq!(out["recipients"].as_array().unwrap().len(),1);
        assert_eq!(out["recipients"][0]["name"],"김가상");
        assert_eq!(out["recipients"][0]["mobile"],"010-2345-6789");
    }
    #[test]
    fn explicit_sender_compact_heading_uses_shared_field_evidence(){
        let state=state();
        for label in ["송하인","송하인명","보내는 분","보내는분","보내는 사람","보내는사람"]{
            let raw=format!("{label}： 가상악기사 연락처: 02-1234-5678\n보내는곳: 서울특별시 마포구 월드컵로 20\n  가상빌딩 3층\n수취인: 김가상\n010-2345-6789\n709 1개");
            let out=analyze(&raw,&state,None).unwrap();
            let g=&out["senderReview"]["groups"][0];
            assert_eq!(g["fields"]["name"],"가상악기사","{label}");
            assert_eq!(g["fields"]["phone"],"02-1234-5678","{label}");
            assert_eq!(g["fields"]["address"],"서울특별시 마포구 월드컵로 20 가상빌딩 3층","{label}");
            let units=raw.encode_utf16().collect::<Vec<_>>();
            for fact in g["fieldEvidence"].as_array().unwrap(){
                let a=fact["start"].as_u64().unwrap() as usize;
                let b=fact["end"].as_u64().unwrap() as usize;
                assert!(a<b&&b<=units.len());
                assert_eq!(String::from_utf16(&units[a..b]).unwrap(),fact["text"].as_str().unwrap());
                assert!(g["spans"].as_array().unwrap().iter().any(|s|
                    s["start"].as_u64().unwrap()<=a as u64&&b as u64<=s["end"].as_u64().unwrap()));
            }
            assert_eq!(out["recipients"][0]["name"],"김가상");
        }
    }
    #[test]
    fn sender_candidates_survive_discovery_without_leaking_into_recipient_projection(){
        let state=state();
        let raw="송하인: 가상상사\n010-1111-2222\n2개\n수취인: 김가상 010-2345-6789\n709 1개";
        let mut search=ProductSearch::new(&state,"");
        let document=collect_document(&SourceGeometry::new(raw),&phone_regex(),&recipient_label(),&mut search);
        let rows=document.selected_rows(&search).into_iter().map(|r|r.row).collect::<Vec<_>>();
        let selected=document.selected_rows(&search);
        assert_eq!(selected[1].zone,SourceZone::Sender);
        assert_eq!(rows[2].quantities[0].value,2);
        assert_eq!(selected[3].zone,SourceZone::Recipient);
        let result=analyze(raw,&state,None).unwrap();
        let r=&result["recipients"][0];
        assert_eq!(r["name"],"김가상");
        assert_eq!(r["mobile"],"010-2345-6789");
        assert_eq!(r["items"][0]["quantity"],1);
        assert!(!result["candidates"].as_array().unwrap().iter()
            .any(|c|c["text"]=="2개"||c["text"]=="010-1111-2222"));
    }
    #[test]
    fn sender_review_release_and_restore_are_bound_to_original_source(){
        let mut state=state();
        state["clients"]=json!([{"id":"c","name":"가상악기사",
            "address":"경기도 성남시 분당구 불정로 6","phone":"02-123-4567","active":true}]);
        let client=json!({"id":"c","orderType":"AGENCY"});
        let raw="가상악기사\n경기도 성남시 분당구 불정로 6\n02-123-4567\n수취인: 김가상\n서울특별시 마포구 월드컵로 20\n709 1개";
        let first=analyze(raw,&state,Some(&client)).unwrap();
        let mut review=first["senderReview"].clone();
        assert_eq!(review["fields"]["name"],"가상악기사");
        assert_eq!(review["fields"]["address"],"경기도 성남시 분당구 불정로 6");
        assert_eq!(review["fields"]["phone"],"02-123-4567");
        review["released"]=json!(true);
        let released=analyze_with_sender_review(raw,&state,Some(&client),false,weights::BASELINE,false,Some(&review)).unwrap();
        assert_eq!(released["senderReview"]["released"],true);
        assert!(released.get("senderIsolationSpans").is_none());
        review["released"]=json!(false);
        let restored=analyze_with_sender_review(raw,&state,Some(&client),false,weights::BASELINE,false,Some(&review)).unwrap();
        assert_eq!(restored["recipients"],first["recipients"]);
        assert_eq!(restored["senderIsolationSpans"],first["senderIsolationSpans"]);
        review["spans"]=json!([]);
        assert!(analyze_with_sender_review(raw,&state,Some(&client),false,weights::BASELINE,false,Some(&review)).is_err());
    }
    #[test]
    fn sender_and_recipient_candidate_discovery_share_neighborhood_names(){
        let state=state();
        let raw="가상청소년문화예술진흥재단\n서울특별시 마포구 월드컵로 20\n010-2345-6789\n709 1개";
        let geometry=SourceGeometry::new(raw);
        let mut left=ProductSearch::new(&state,"");
        let mut right=ProductSearch::new(&state,"");
        let pre=collect_document_view(&geometry,&phone_regex(),&recipient_label(),&mut left,true);
        let final_view=collect_document(&geometry,&phone_regex(),&recipient_label(),&mut right);
        let names=|d:&DocumentCandidates<'_,'_>|d.occurrences.iter().filter(|c|c.kind=="name")
            .map(|c|c.span).collect::<Vec<_>>();
        assert_eq!(names(&pre),names(&final_view));
        assert!(names(&pre).iter().any(|s|s.text(raw)=="가상청소년문화예술진흥재단"));
    }
    #[test]
    fn sender_prepass_preserves_missing_contact_and_reverse_written_recipient_order(){
        let mut state=state();
        state["clients"]=json!([{"id":"c","name":"가상악기사",
            "address":"경기도 성남시 분당구 불정로 6","phone":"02-123-4567","active":true}]);
        let client=json!({"id":"c","orderType":"AGENCY"});
        let dealer="가상악기사\n경기도 성남시 분당구 불정로 6\n02-123-4567";
        for recipient in [
            "수취인: 김가상\n서울특별시 마포구 월드컵로 20\n709 1개",
            "서울특별시 마포구 월드컵로 20\n010-2345-6789\n수취인: 김가상\n709 1개"
        ]{
            let plain=analyze(recipient,&state,Some(&client)).unwrap();
            for raw in [format!("{dealer}\n{recipient}"),format!("{recipient}\n\n{dealer}")]{
                let out=analyze(&raw,&state,Some(&client)).unwrap();
                assert_eq!(out["senderReview"]["fields"]["phone"],"02-123-4567");
                assert_eq!(out["senderIsolationSpans"].as_array().unwrap().len(),3);
                for field in ["name","address","phone","mobile"]{
                    assert_eq!(out["recipients"][0][field],plain["recipients"][0][field]);
                }
                assert_eq!(out["documentStructure"]["pattern"],plain["documentStructure"]["pattern"]);
            }
        }
    }
    #[test]
    fn confirmed_dealer_identity_run_isolated_without_subrange_competition(){
        let mut state=state();
        state["clients"]=json!([{"id":"c","name":"가상악기사",
            "address":"경기도 성남시 분당구 불정로 6","phone":"02-123-4567","active":true}]);
        let client=json!({"id":"c","orderType":"AGENCY"});
        let raw="가상악기사\n경기도 성남시 분당구 불정로 6\n02-123-4567\n수취인: 김가상\n서울특별시 마포구 월드컵로 20\n709 1개";
        let out=analyze_with_trace(raw,&state,Some(&client),true).unwrap();
        assert_eq!(out["senderContext"]["competition"]["classificationUnit"],"complete_dealer_identity_run");
        assert_eq!(out["senderContext"]["evaluatedHypotheses"],1);
        assert_eq!(out["senderContext"]["classifiedSenderSpans"],out["senderIsolationSpans"]);
        assert_eq!(out["senderIsolationSpans"].as_array().unwrap().len(),3);
        let group=&out["senderReview"]["groups"][0];
        assert_eq!(group["origin"],"registeredDealer");
        let facts=group["fieldEvidence"].as_array().unwrap();
        assert_eq!(facts.len(),3);
        assert_eq!(sender_context::project_matched_fields(facts),group["fields"]);
        let units=raw.encode_utf16().collect::<Vec<_>>();
        for fact in facts{
            let a=fact["start"].as_u64().unwrap() as usize;
            let b=fact["end"].as_u64().unwrap() as usize;
            assert!(a<b);
            assert_eq!(String::from_utf16(&units[a..b]).unwrap(),fact["value"].as_str().unwrap());
        }
        assert_eq!(out["senderReview"]["fields"]["phone"],"02-123-4567");
        assert!(out["recipients"].as_array().unwrap().iter().all(|r|
            r["phone"]!="02-123-4567"&&r["mobile"]!="02-123-4567"));
        let direct=analyze(raw,&state,Some(&json!({"id":"c","orderType":"DEALER"}))).unwrap();
        assert_eq!(direct["senderContext"]["hypothesisApplied"],false);
    }
    #[test]
    fn inferred_dealer_sender_isolation_reaches_final_recipient_pattern(){
        let mut state=state();
        state["clients"]=json!([{"id":"c","name":"가상악기사","address":"경기도 성남시 분당구 불정로 6",
            "phone":"02-123-4567","active":true}]);
        let recipient="수취인: 김가상\n서울특별시 마포구 월드컵로 20\n010-2345-6789\n709 1개";
        let raw=format!("가상악기사\n경기도 성남시 분당구 불정로 6\n02-123-4567\n{recipient}");
        let client=json!({"id":"c","orderType":"AGENCY"});
        let baseline=analyze(recipient,&state,Some(&client)).unwrap();
        let out=analyze_with_trace(&raw,&state,Some(&client),true).unwrap();
        assert_eq!(out["senderContext"]["hypothesisApplied"],true);
        assert_eq!(out["senderIsolationSpans"].as_array().unwrap().len(),3);
        assert_eq!(out["documentStructure"]["pattern"],baseline["documentStructure"]["pattern"]);
        assert_eq!(out["documentStructure"]["order"],baseline["documentStructure"]["order"]);
        assert_eq!(out["recipients"].as_array().unwrap().len(),1);
        assert_eq!(out["recipients"][0]["name"],"김가상");
        assert_eq!(out["recipients"][0]["mobile"],"010-2345-6789");
        assert_eq!(out["recipients"][0]["items"][0]["quantity"],1);
        let direct=analyze(&raw,&state,Some(&json!({"id":"c","orderType":"DEALER"}))).unwrap();
        assert_eq!(direct["senderContext"]["hypothesisApplied"],false);
    }
    #[test]
    fn sender_prepass_accepts_reversed_unlabelled_and_mixed_dealer_fields(){
        let mut state=state();
        state["clients"]=json!([{"id":"c","name":"가상악기사","address":"경기도 성남시 분당구 불정로 6",
            "phone":"02-123-4567","active":true}]);
        let recipient="김가상\n서울특별시 마포구 월드컵로 20\n010-2345-6789\n709 1개";
        let dealer="가상악기사 02-123-4567\n경기도 성남시 분당구 불정로 6";
        let client=json!({"id":"c","orderType":"AGENCY"});
        let baseline=analyze(recipient,&state,Some(&client)).unwrap();
        for raw in [format!("{dealer}\n\n{recipient}"),format!("{recipient}\n\n{dealer}")]{
            let out=analyze_with_trace(&raw,&state,Some(&client),true).unwrap();
            assert_eq!(out["senderContext"]["hypothesisApplied"],true);
            assert_eq!(out["senderIsolationSpans"].as_array().unwrap().len(),2);
            assert_eq!(out["documentStructure"]["pattern"],baseline["documentStructure"]["pattern"]);
            assert_eq!(out["recipients"].as_array().unwrap().len(),1);
            assert_eq!(out["recipients"][0]["name"],"김가상");
            assert_eq!(out["recipients"][0]["mobile"],"010-2345-6789");
            assert_eq!(out["recipients"][0]["items"][0]["quantity"],1);
        }
    }
    #[test]
    fn sender_prepass_single_dealer_address_does_not_override_explicit_recipient_context(){
        let mut state=state();
        let dealer="경기도 성남시 분당구 불정로 6";
        state["clients"]=json!([{"id":"c","name":"가상악기사","address":dealer,
            "phone":"02-123-4567","active":true}]);
        let client=json!({"id":"c","orderType":"AGENCY"});
        let raw=format!("수취인: 김가상\n{dealer}\n709 1개");
        let same=analyze(&raw,&state,Some(&client)).unwrap();
        assert_eq!(same["senderContext"]["hypothesisApplied"],false);
        assert_eq!(same["recipients"][0]["address"],dealer);
        let recipient="수취인: 김가상\n서울특별시 마포구 월드컵로 20\n709 1개";
        let raw=format!("{dealer}\n\n{recipient}");
        let separate=analyze(&raw,&state,Some(&client)).unwrap();
        assert_eq!(separate["senderContext"]["hypothesisApplied"],true);
        assert_eq!(separate["senderContext"]["competition"]["supportedTypes"],1);
        assert_eq!(separate["recipients"][0]["address"],"서울특별시 마포구 월드컵로 20");
        assert_eq!(separate["recipients"][0]["items"][0]["quantity"],1);
    }
    #[test]
    fn sender_prepass_can_isolate_a_dealer_prefix_of_a_mixed_labelled_line(){
        let mut state=state();
        state["clients"]=json!([{"id":"c","name":"가상악기사",
            "address":"경기도 성남시 분당구 불정로 6","phone":"02-123-4567","active":true}]);
        let client=json!({"id":"c","orderType":"AGENCY"});
        let raw="가상악기사 02-123-4567; 수취인: 김가상\n서울특별시 마포구 월드컵로 20\n709 1개";
        let out=analyze_with_trace(raw,&state,Some(&client),true).unwrap();
        assert_eq!(out["senderContext"]["hypothesisApplied"],true);
        assert_eq!(out["recipients"][0]["name"],"김가상");
        assert_eq!(out["recipients"][0]["items"][0]["quantity"],1);
        assert!(out["senderIsolationSpans"].as_array().unwrap().iter().all(|s|
            s["end"].as_u64().unwrap()<=utf16(raw,raw.find("수취인:").unwrap()) as u64));
    }
    #[test]
    fn isolated_sender_line_does_not_increase_recipient_relation_distance(){
        let raw="김가상\n가상악기사\n010-2345-6789";
        let start=raw.find("가상악기사").unwrap();
        let original=SourceGeometry::new(raw);
        let projection=recipient_projection::Projection::new(&original,
            &[DocumentSpan{start,end:start+"가상악기사".len()}]).unwrap();
        let plain="김가상\n010-2345-6789";
        assert_eq!(projection.text(),plain);
        let geometry=SourceGeometry::new(projection.text());
        let relation=features::relation(&geometry,0,plain.find("010").unwrap());
        assert_eq!(relation.line_delta,1);
        assert_eq!(features::relation(&geometry,plain.find("010").unwrap(),0).line_delta,-1);
    }
    #[test]
    fn recipient_analysis_uses_only_projected_geometry_and_restores_source_spans(){
        let mut state=state();
        state["clients"]=json!([{"id":"c","name":"가상악기사","address":"경기도 성남시 분당구 불정로 6",
            "phone":"02-123-4567","active":true}]);
        let client=json!({"id":"c","orderType":"AGENCY"});
        let plain="수취인: 김가상\n서울특별시 마포구 월드컵로 20\n010-2345-6789\n709 1개";
        let dealer="가상악기사\n경기도 성남시 분당구 불정로 6\n02-123-4567\n";
        let base=analyze(plain,&state,Some(&client)).unwrap();
        let raw=format!("{dealer}{plain}");
        let out=analyze_with_trace(&raw,&state,Some(&client),true).unwrap();
        assert_eq!(out["senderContext"]["hypothesisApplied"],true);
        for key in ["name","address","phone","mobile","note"]{
            assert_eq!(out["recipients"][0][key],base["recipients"][0][key],"{key}");
        }
        let local=|v:&Value|v["documentStructure"]["slots"].as_array().unwrap().iter()
            .map(|s|json!([s["line"],s["scalar"],s["paragraph"],s["roles"]])).collect::<Vec<_>>();
        assert_eq!(local(&out),local(&base));
        let units=raw.encode_utf16().collect::<Vec<_>>();
        for c in out["candidates"].as_array().unwrap(){
            let a=c["start"].as_u64().unwrap() as usize;
            let b=c["end"].as_u64().unwrap() as usize;
            assert_eq!(String::from_utf16(&units[a..b]).unwrap(),c["text"].as_str().unwrap());
            assert!(a>=dealer.encode_utf16().count());
            assert_eq!(c["id"],format!("{}:{a}:{b}",c["kind"].as_str().unwrap()));
        }
        let item=&out["recipients"][0]["items"][0];
        assert_eq!(item["quantity"],1);
        assert!(item["sources"].as_array().unwrap().iter().all(|s|s["targetId"]==item["id"]));
    }
    #[test]
    fn explicit_sender_isolation_preserves_recipient_pattern_and_source_candidates(){
        let state=state();
        let recipient="수취인: 김가상\n서울특별시 마포구 월드컵로 20\n010-2345-6789\n709 1개";
        let raw=format!("송하인: 가상상사\n경기도 성남시 분당구 불정로 6\n010-1111-2222\n{recipient}");
        let baseline=analyze(recipient,&state,None).unwrap();
        let output=analyze_with_trace(&raw,&state,None,true).unwrap();
        assert_eq!(output["documentStructure"]["pattern"],baseline["documentStructure"]["pattern"]);
        assert_eq!(output["documentStructure"]["order"],baseline["documentStructure"]["order"]);
        assert_eq!(output["recipients"].as_array().unwrap().len(),1);
        assert_eq!(output["recipients"][0]["name"],"김가상");
        assert_eq!(output["recipients"][0]["address"],"서울특별시 마포구 월드컵로 20");
        assert_eq!(output["recipients"][0]["mobile"],"010-2345-6789");
        assert_eq!(output["recipients"][0]["items"][0]["quantity"],1);
        let boundary=utf16(&raw,raw.find("수취인:").unwrap()) as u64;
        assert!(output["documentStructure"]["slots"].as_array().unwrap().iter()
            .all(|s|s["start"].as_u64().unwrap()>=boundary));
        assert!(output["decisionTrace"]["entries"].as_array().unwrap().iter().any(|e|
            e["kind"]=="sourceCandidate"&&e["family"]=="address"&&
            e["startByte"].as_u64().is_some_and(|at|at<raw.find("수취인:").unwrap() as u64)));
        assert_eq!(output["senderIsolationSpans"].as_array().unwrap().len(),3);
    }
    #[test]
    fn competing_address_ranges_survive_legacy_projection(){
        let state=state();
        let first="서울특별시 마포구 월드컵로 20";
        let second="경기도 성남시 분당구 불정로 6";
        // A single complete address must not create independent district
        // or street suffix candidates merely because they match the regex.
        let single=collect_address_candidates(first,Some(0),Some(0),&phone_regex());
        assert_eq!(single.len(),1);
        assert_eq!(single[0].value,first);
        let raw=format!("수취인: 김가상\n주소: {first} / 주소: {second}\n709 1개");
        let geometry=SourceGeometry::new(&raw);
        let mut search=ProductSearch::new(&state,"");
        let document=collect_document(&geometry,&phone_regex(),&recipient_label(),&mut search);
        let row=document.selected_rows(&search)[1].row;
        assert_eq!(row.address_candidates[0].value,format!("{first} / 주소: {second}"));
        for expected in [first,second]{
            let start=raw.find(expected).unwrap();
            let span=DocumentSpan{start,end:start+expected.len()};
            assert!(document.contains_span("address",span),"{expected}");
            assert!(row.address_candidates.iter().any(|candidate|
                candidate.value==expected&&DocumentSpan::in_record(&row.line,candidate.span)==span));
        }
        assert!(search.probes.values().all(|p|p.evaluated.is_none()));
        let out=analyze_with_trace(&raw,&state,None,true).unwrap();
        let trace=out["decisionTrace"]["entries"].as_array().unwrap();
        let types=trace.iter().filter(|e|e["kind"]=="address"&&
            e["decisionFamily"]=="informationType").collect::<Vec<_>>();
        assert!(types.iter().any(|e|e["constraint"]=="multiple_independent_destinations"&&
            e["selected"]==false));
        for expected in [first,second]{
            let start=raw.find(expected).unwrap();
            assert!(types.iter().any(|e|e["startByte"]==start&&
                e["endByte"]==start+expected.len()&&e["unresolved"]==true));
        }
        let addresses=out["candidates"].as_array().unwrap().iter()
            .filter(|c|c["kind"]=="address").collect::<Vec<_>>();
        // Independent, explicitly labelled geographic destinations
        // cannot be a single deliverable address. The old assertion
        // selected the full-tail projection, not an independent truth.
        assert_eq!(addresses.len(),2);
        assert_eq!(addresses[0]["value"],first);
        assert_eq!(addresses[1]["value"],second);
        assert_eq!(out["recipients"][0]["address"],"");
        for candidate in addresses{
            assert!(candidate["recipientId"].is_null());
            assert!(out["unassigned"].as_array().unwrap().contains(&candidate["id"]));
        }
        assert_eq!(out["recipients"][0]["items"][0]["productId"],"p709");
        let units=raw.encode_utf16().collect::<Vec<_>>();
        for c in document.occurrences.iter().filter(|c|c.kind=="address"){
            assert_eq!(String::from_utf16(&units[geometry.utf16(c.span.start)..geometry.utf16(c.span.end)]).unwrap(),
                c.span.text(&raw));
        }
    }
    #[test]
    fn anchorless_boundary_owner_correction_preserves_every_source_relation(){
        let raw="김가상\n010-1234-5678\n709 1개 미등록 2개";
        let geometry=SourceGeometry::new(raw);
        let source=|field:&str,text:&str|{
            let a=raw.find(text).unwrap();
            json!({"field":field,"start":geometry.utf16(a),"end":geometry.utf16(a+text.len()),"text":text})
        };
        let item=|id:Value,p:&str,q:&str,count:usize|json!({"productId":id,"quantity":count,
            "quantityConfirmed":true,"sources":[source("product",p),source("quantity",q)]});
        let base=json!({"recipients":[
            {"name":"김가상","evidence":{"start":0,"end":3},"sources":[source("name","김가상")],"items":[]},
            {"name":"","sources":[source("mobile","010-1234-5678")],"items":[item(json!("p709"),"709","1개",1)]}]});
        let mut next=json!({"recipients":[{"name":"김가상","evidence":{"start":0,"end":3},
            "sources":[source("name","김가상"),source("mobile","010-1234-5678")],
            "items":[item(json!("p709"),"709","1개",1),item(Value::Null,"미등록","2개",2)]}]});
        let start=raw.find("709").unwrap();
        let affected=[(geometry.utf16(start) as u64,geometry.utf16(raw.len()) as u64)];
        let corrections=boundary_owner_corrections(&base,&next,&geometry,&affected,&boundary_relationships(&base),&boundary_relationships(&next));
        assert_eq!(corrections.len(),1);
        assert!(corrected_boundary_relations(&boundary_relationships(&base),&corrections)
            .is_subset(&boundary_relationships(&next)));
        // The same real relations can initially be split with the
        // registered item already at the named recipient. Item presence
        // in the anchorless row must not constrain the comparison.
        let mut contact_only=base.clone();
        contact_only["recipients"][0]["items"]=base["recipients"][1]["items"].clone();
        contact_only["recipients"][1]["items"]=json!([]);
        let corrections=boundary_owner_corrections(&contact_only,&next,&geometry,&affected,&boundary_relationships(&contact_only),&boundary_relationships(&next));
        assert_eq!(corrections.len(),1);
        assert!(corrected_boundary_relations(&boundary_relationships(&contact_only),&corrections)
            .is_subset(&boundary_relationships(&next)));
        // Without a new boundary relation the same facts do not by
        // themselves certify an ownership change.
        assert!(boundary_owner_corrections(&contact_only,&next,&geometry,&[],&boundary_relationships(&contact_only),&boundary_relationships(&next)).is_empty());
        // Losing a real contact blocks either arrangement.
        next["recipients"][0]["sources"]=json!([source("name","김가상")]);
        assert!(boundary_owner_corrections(&contact_only,&next,&geometry,&affected,&boundary_relationships(&contact_only),&boundary_relationships(&next)).is_empty());
        assert!(boundary_owner_corrections(&base,&next,&geometry,&affected,&boundary_relationships(&base),&boundary_relationships(&next)).is_empty());
        let mut distinct=base.clone();
        distinct["recipients"][1]["evidence"]=json!({"start":4,"end":17});
        assert!(boundary_owner_corrections(&distinct,&next,&geometry,&affected,&boundary_relationships(&distinct),&boundary_relationships(&next)).is_empty());
    }
    // Safe numeric diagnostics only from the two synthetic fixtures.
    fn boundary_test_diagnostics(out:&Value){
        let Some(entries)=out["decisionTrace"]["entries"].as_array()else{return;};
        for e in entries.iter().filter(|e|e["kind"]=="recordCompositionAlternative"){
            println!("SYNTHETIC_RECIPIENT_DIAGNOSTIC alternative={},{},{},{},{},{},{},{},{},{}",
                e["startByte"].as_u64().unwrap_or(0),e["partition"].as_u64().unwrap_or(0),
                e["baseRecipients"].as_u64().unwrap_or(0),e["nextRecipients"].as_u64().unwrap_or(0),
                e["baseRelationships"].as_u64().unwrap_or(0),e["nextRelationships"].as_u64().unwrap_or(0),
                e["correctedOwners"].as_u64().unwrap_or(0),e["lostRelationships"].as_u64().unwrap_or(0),
                e["newRelationships"].as_u64().unwrap_or(0),u8::from(e["viable"]==true));
            for (view,key) in [(0,"baseSpans"),(1,"nextSpans")]{
                for span in e[key].as_array().into_iter().flatten(){
                    println!("SYNTHETIC_RECIPIENT_DIAGNOSTIC representative={},{},{},{},{},{},{}",
                        e["startByte"].as_u64().unwrap_or(0),view,
                        span[0].as_u64().unwrap_or(0),span[1].as_u64().unwrap_or(0),
                        span[2].as_u64().unwrap_or(0),span[3].as_u64().unwrap_or(0),
                        span[4].as_u64().unwrap_or(0));
                }
            }
        }
        for e in entries.iter().filter(|e|e["kind"]=="recordCompositionDecision"){
            println!("SYNTHETIC_RECIPIENT_DIAGNOSTIC choice={},{},{}",
                e["viableBoundaryCount"].as_u64().unwrap_or(0),u8::from(e["alternativeSelected"]==true),
                u8::from(e["jointCompositionSelected"]==true));
        }
    }
    #[test]
    fn distinct_record_boundaries_can_change_in_one_composition(){
        let catalog=state();
        let raw=concat!(
            "수취인: 김가상\n서울특별시 마포구 월드컵로 20\n010-1234-5678\n709 1개 미등록 2개\n\n",
            "수취인: 박가상\n부산광역시 해운대구 센텀로 10\n010-2345-6789\nGT-1 3개 미등록 4개");
        let out=analyze_with_trace(raw,&catalog,None,true).unwrap();
        boundary_test_diagnostics(&out);
        let rows=out["recipients"].as_array().unwrap();
        assert_eq!(rows.len(),2);
        for (i,(name,mobile,id,quantity)) in [
            ("김가상","010-1234-5678","p709",1),("박가상","010-2345-6789","pgt",3)].into_iter().enumerate(){
            assert_eq!(rows[i]["name"],name);
            assert_eq!(rows[i]["mobile"],mobile);
            assert!(rows[i]["items"].as_array().unwrap().iter().any(|item|
                item["productId"]==id&&item["quantity"]==quantity&&item["quantityConfirmed"]==true));
        }
        assert!(out["decisionTrace"]["entries"].as_array().unwrap().iter().any(|e|
            e["kind"]=="recordCompositionDecision"&&e["jointCompositionSelected"]==true));
        assert_eq!(analyze(raw,&catalog,None).unwrap()["recipients"],out["recipients"]);
    }
    // Business correctness is independent of the stage at which an
    // independently supported count becomes available. Do not force
    // an incorrect intermediate result to demonstrate competition.
    #[test]
    fn same_line_registered_and_unregistered_orders_preserve_source_counts(){
        let catalog=state();
        let raw="수취인: 김가상\n010-1234-5678\n709 1개 미등록 2개";
        let geometry=SourceGeometry::new(raw);
        let out=blind_spot_analysis(raw,&catalog);
        boundary_test_diagnostics(&out);
        let rows=out["recipients"].as_array().unwrap();
        println!("SYNTHETIC_RECIPIENT_DIAGNOSTIC choice=21702,{}",rows.len());
        for span in boundary_diagnostic_spans(&out){
            println!("SYNTHETIC_RECIPIENT_DIAGNOSTIC representative=21702,{},{},{},{},{}",
                span[0],span[1],span[2],span[3],span[4]);
        }
        assert_eq!(rows.len(),1);
        assert_eq!(rows[0]["name"],"김가상");
        assert_eq!(rows[0]["mobile"],"010-1234-5678");
        let items=rows[0]["items"].as_array().unwrap();
        assert_eq!(items.len(),2);
        let entries=out["decisionTrace"]["entries"].as_array().unwrap();
        for (case_index,(id,product,count,quantity)) in [
            (Some("p709"),"709",1,"1개"),(None,"미등록",2,"2개")
        ].into_iter().enumerate(){
            let item=items.iter().find(|i|i["productId"].as_str()==id).expect("separate item identity");
            assert_eq!(item["quantity"],count);
            assert_eq!(item["quantityConfirmed"],true);
            let sources=item["sources"].as_array().unwrap();
            let p=sources.iter().find(|s|s["field"]=="product").expect("product source");
            let q=sources.iter().find(|s|s["field"]=="quantity").expect("count source");
            let product_start=raw.find(product).unwrap();
            let count_start=raw.find(quantity).unwrap();
            let count_end=count_start+quantity.len();
            assert_eq!(p["start"],geometry.utf16(product_start));
            assert_eq!(p["end"],geometry.utf16(product_start+product.len()));
            assert_eq!(p["text"],product);
            assert_eq!(q["start"],geometry.utf16(count_start));
            assert_eq!(q["end"],geometry.utf16(count_end));
            assert_eq!(q["text"],quantity);
            let supported=entries.iter().any(|e|
                matches!(e["kind"].as_str(),Some("quantityLink"|"detachedQuantityLink"))&&
                e["productStartByte"]==product_start&&e["startByte"]==count_start&&
                e["endByte"]==count_end&&e["selected"]==true&&
                e["relationshipSupported"]==true&&e["eligible"]==true&&e["ambiguous"]==false);
            println!("SYNTHETIC_RECIPIENT_DIAGNOSTIC choice=21703,{},{},{}",
                case_index,count,usize::from(supported));
            assert!(supported,"confirmed count needs an independent selected source edge");
        }
    }
    // Separate structural responsibility: the common evaluator must
    // actually evaluate competing extents, and improve an incomplete
    // initial composition using independently supported source links.
    // The existing multi-delivery fixture exercises that condition;
    // no incorrect intermediate SKU or count is mandated.
    #[test]
    fn downstream_item_relations_can_change_the_initial_record_partition(){
        let catalog=state();
        let raw=concat!(
            "수취인: 김가상\n서울특별시 마포구 월드컵로 20\n010-1234-5678\n709 1개 미등록 2개\n\n",
            "수취인: 박가상\n부산광역시 해운대구 센텀로 10\n010-2345-6789\nGT-1 3개 미등록 4개");
        let geometry=SourceGeometry::new(raw);
        let mut search=ProductSearch::new(&catalog,"");
        let phone=phone_regex();
        let label=recipient_label();
        let doc=collect_document(&geometry,&phone,&label,&mut search);
        let shared=features::DocumentFeatures::build(&geometry,&doc);
        let rows=doc.evaluate_rows(&search,shared.as_ref());
        let initial=evaluate_record_composition(raw,&catalog,None,true,weights::BASELINE,false,
            &geometry,&doc,&shared,&label,&mut search,rows.clone(),None).unwrap();
        let initial_relations=initial.relationships();
        let mut out=compare_record_compositions(initial,raw,&catalog,None,true,weights::BASELINE,false,
            &geometry,&doc,&shared,&label,&mut search,&rows,None).unwrap();
        boundary_test_diagnostics(&out);
        let entries=out["decisionTrace"]["entries"].as_array().unwrap();
        let viable=entries.iter().filter(|e|e["kind"]=="recordCompositionAlternative"&&
            e["viable"]==true&&e["preservesRelationships"]==true&&e["newBoundaryRelation"]==true)
            .map(|e|e["startByte"].as_u64().unwrap()).collect::<BTreeSet<_>>();
        for product in ["709","GT-1"]{
            assert!(viable.contains(&(raw.find(product).unwrap() as u64)),
                "both independently supported boundary alternatives must compete");
        }
        assert!(entries.iter().any(|e|e["kind"]=="recordCompositionDecision"&&
            e["alternativeSelected"]==true&&e["jointCompositionSelected"]==true));
        let final_relations=boundary_relationships(&out);
        assert!(final_relations.difference(&initial_relations).any(|r|r.0=="item"),
            "competition must add an independent item/count relationship");
        let result_rows=out["recipients"].as_array().unwrap();
        assert_eq!(result_rows.len(),2);
        for (i,(name,mobile,product,count,unknown_count)) in [
            ("김가상","010-1234-5678","p709",1,2),
            ("박가상","010-2345-6789","pgt",3,4)
        ].into_iter().enumerate(){
            let row=&result_rows[i];
            assert_eq!(row["name"],name);
            assert_eq!(row["mobile"],mobile);
            let items=row["items"].as_array().unwrap();
            assert_eq!(items.len(),2);
            assert!(items.iter().any(|i|i["productId"]==product&&i["quantity"]==count&&i["quantityConfirmed"]==true));
            assert!(items.iter().any(|i|i["productId"].is_null()&&i["quantity"]==unknown_count&&i["quantityConfirmed"]==true));
        }
        out["materialStates"]=final_material_states(&out,&geometry,&doc);
        attach_source_material_states(&mut out);
        let public=blind_spot_analysis(raw,&catalog);
        for field in ["recipients","candidates","unassigned"]{
            assert_eq!(public[field],out[field]);
        }
    }
    #[test]
    fn record_alternatives_reuse_discovered_candidates_in_downstream_composition(){
        let catalog=state();
        let raw="수취인: 김가상\n010-1234-5678\n709 1개 / GT-1 2개";
        let geometry=SourceGeometry::new(raw);
        let phone=phone_regex();
        let label=recipient_label();
        let mut search=ProductSearch::new(&catalog,"");
        let doc=collect_document(&geometry,&phone,&label,&mut search);
        let shared=features::DocumentFeatures::build(&geometry,&doc);
        let count=search.probes.len();
        let occurrence_count=doc.occurrences.len();
        let rows=doc.evaluate_rows(&search,shared.as_ref());
        let base=evaluate_record_composition(raw,&catalog,None,true,weights::BASELINE,false,
            &geometry,&doc,&shared,&label,&mut search,rows.clone(),None).unwrap();
        let result=compare_record_compositions(base,raw,&catalog,None,true,weights::BASELINE,false,
            &geometry,&doc,&shared,&label,&mut search,&rows,None).unwrap();
        assert_eq!(search.probes.len(),count);
        assert_eq!(doc.occurrences.len(),occurrence_count);
        let row=&result["recipients"][0];
        assert_eq!(row["name"],"김가상");
        assert_eq!(row["items"].as_array().unwrap().len(),2);
        assert!(result["decisionTrace"]["entries"].as_array().unwrap().iter().any(|e|
            e["kind"]=="recordCompositionAlternative"));
        let mut result=result;
        result["materialStates"]=final_material_states(&result,&geometry,&doc);
        attach_source_material_states(&mut result);
        assert_eq!(analyze(raw,&catalog,None).unwrap()["recipients"],result["recipients"]);
    }
    #[test]
    fn incompatible_record_boundaries_do_not_confirm_the_whole_row(){
        let state=state();
        // Both semicolon and explicit-field partitions have independently
        // supported fields but disagree on the first record's extent.
        let raw="수취인: 김가상 /; 수취인: 이가상";
        let geometry=SourceGeometry::new(raw);
        let mut search=ProductSearch::new(&state,"");
        let document=collect_document(&geometry,&phone_regex(),&recipient_label(),&mut search);
        let selected=document.selected_rows(&search);
        assert_eq!(selected.len(),1);
        assert!(selected[0].unresolved);
        let out=analyze(raw,&state,None).unwrap();
        assert_eq!(out["recipients"][0]["name"],"");
        let names=out["candidates"].as_array().unwrap().iter()
            .filter(|c|c["kind"]=="name").collect::<Vec<_>>();
        assert!(names.iter().any(|c|c["text"]=="김가상"));
        assert!(names.iter().any(|c|c["text"]=="이가상"));
        assert!(names.iter().all(|c|c["recipientId"].is_null()&&
            out["unassigned"].as_array().unwrap().contains(&c["id"])));
    }
    #[test]
    fn unchanged_record_groups_reuse_the_same_boundary_selection(){
        let catalog=state();
        let raw="수취인: 김가상\n010-2345-6789\n709 1개 미등록 2개\n\n수취인: 이가상\nGT-1 1개";
        let geometry=SourceGeometry::new(raw);
        let mut search=ProductSearch::new(&catalog,"");
        let doc=collect_document(&geometry,&phone_regex(),&recipient_label(),&mut search);
        let shared=features::DocumentFeatures::build(&geometry,&doc);
        let base=doc.evaluate_rows(&search,shared.as_ref());
        let key=|rows:&[SelectedRecord<'_,'_>]|rows.iter().map(|r|
            (r.row.line.start,r.row.line.text.len(),r.zone,r.unresolved,r.product_clause)).collect::<Vec<_>>();
        for (g,group) in doc.partitions.iter().enumerate().filter(|(_,g)|g.len()>1){
            for p in 0..group.len(){
                let expected=doc.evaluate_row_partition(&search,shared.as_ref(),&[(g,p)]);
                let reuse=doc.evaluate_row_partition_reusing(&search,shared.as_ref(),&[(g,p)],Some(&base));
                assert_eq!(key(&expected),key(&reuse));
            }
        }
    }
    #[test]
    fn delimiter_candidates_survive_missing_optional_fields_without_initial_priority(){
        let catalog=state();
        for raw in ["김가상; 이가상 010-3456-7890",
            "서울특별시 마포구 월드컵로 20 / 이가상",
            "010-2345-6789； 이가상 경기도 성남시 분당구 불정로 6"]{
            let geometry=SourceGeometry::new(raw);
            let mut search=ProductSearch::new(&catalog,"");
            let doc=collect_document(&geometry,&phone_regex(),&recipient_label(),&mut search);
            assert!(doc.partitions[0].iter().any(|p|p.rows.len()==2));
            let shared=features::DocumentFeatures::build(&geometry,&doc);
            let selected=doc.evaluate_rows(&search,shared.as_ref());
            assert_eq!(selected.len(),1,"a lexical separator is only a competing extent");
        }
    }
    #[test]
    fn boundary_contact_relationship_identity_does_not_depend_on_editable_slot(){
        let view=|slot:&str,owner:&str|json!({"recipients":[{
            "name":owner,"evidence":{"start":0,"end":3},
            "sources":[{"field":slot,"start":4,"end":17,"text":"010-2345-6789"}],
            "items":[]
        }]});
        let mobile=view("mobile","김가상");
        let phone=view("phone","김가상");
        assert_eq!(boundary_relationships(&mobile),boundary_relationships(&phone));
        assert_ne!(boundary_relationships(&mobile),boundary_relationships(&view("phone","이가상")));
        let mut changed=phone.clone();
        changed["recipients"][0]["sources"][0]["text"]=json!("010-2345-6780");
        assert_ne!(boundary_relationships(&mobile),boundary_relationships(&changed));
    }
    #[test]
    fn delimited_delivery_fields_share_the_existing_partition_evaluator(){
        let catalog=state();
        let first="김가상 서울특별시 마포구 월드컵로 20 010-2345-6789";
        let second="이가상 경기도 성남시 분당구 불정로 6 010-3456-7890";
        for separator in ["; "," / ","； "]{
            let raw=format!("{first}{separator}{second}");
            let geometry=SourceGeometry::new(&raw);
            let mut search=ProductSearch::new(&catalog,"");
            let doc=collect_document(&geometry,&phone_regex(),&recipient_label(),&mut search);
            assert!(doc.partitions[0].iter().any(|p|p.rows.len()==2));
            let out=blind_spot_analysis(&raw,&catalog);
            let rows=out["recipients"].as_array().unwrap();
            if rows.len()!=2{
                println!("SYNTHETIC_RECIPIENT_DIAGNOSTIC delimited_result={}",rows.len());
                boundary_test_diagnostics(&out);
            }
            assert_eq!(rows.len(),2,"{separator}");
            for (row,name,address,mobile) in [
                (&rows[0],"김가상","서울특별시 마포구 월드컵로 20","010-2345-6789"),
                (&rows[1],"이가상","경기도 성남시 분당구 불정로 6","010-3456-7890")
            ]{
                assert_eq!(row["name"],name);
                assert_eq!(row["address"],address);
                assert_eq!(row["mobile"],mobile);
            }
        }
    }
    #[test]
    fn competing_common_scope_keeps_source_and_quantity_unassigned(){
        use model::IdentityRelationStatus;
        let raw="GT-1 공통 2개";
        let geometry=SourceGeometry::new(raw);
        let at=raw.find("공통").unwrap();
        let candidate=|id:&str,configuration:Vec<(usize,usize)>|model::ProductRelationCandidate{
            product_id:id.to_owned(),variant_id:None,span:(0,4),
            configuration:configuration.into(),relation_status:IdentityRelationStatus::Competing,
        };
        let explained=candidate("pgt",vec![(at,at+"공통".len())]);
        let unexplained=candidate("pgt2",vec![]);
        let fields=FieldTypeSelection::default();
        assert_eq!(evaluate_item_scope(raw,0,false,&fields,&[explained.clone()]),ItemScope::Individual);
        assert_eq!(evaluate_item_scope(raw,0,false,&fields,&[unexplained.clone()]),ItemScope::Common);
        for candidates in [vec![explained.clone(),unexplained.clone()],vec![unexplained.clone(),explained.clone()]]{
            let scope=evaluate_item_scope(raw,0,false,&fields,&candidates);
            assert_eq!(scope,ItemScope::Competing);
            assert_eq!(evaluate_item_scope(raw,0,true,&fields,&candidates),ItemScope::Common);
            let q=raw.find('2').unwrap();
            let events=vec![
                Evidence{kind:"product",value:"GT-1".into(),start:0,end:4,line:0,paragraph:0,
                    reason:"test",recipient:None,item_id:None},
                Evidence{kind:"quantity",value:"2".into(),start:q,end:raw.len(),line:0,paragraph:0,
                    reason:"test",recipient:None,item_id:None}
            ];
            let hit=ProductHit{source_condition:None,source_input:None,evidence:0,source_start:0,line:0,raw:raw.into(),decision:Value::Null,
                identity_candidates:candidates.into(),quantity_roles:vec![],quantities:vec![1],scope,each:false};
            let hits=[hit];
            let plan=plan_item_quantities(&hits,&events,2,&[None],&[None,None],
                &mut None,&geometry,None,weights::BASELINE,&mut HashMap::new());
            assert!(plan.attachments[0].is_empty());
            assert!(plan.quantity_links.iter().all(Vec::is_empty));
            assert_eq!(direct_quantity_claims(&hits,events.len())[1],1);
        }
    }
    #[test]
    fn inferred_common_hint_outside_item_source_does_not_share_order(){
        let catalog=state();
        let raw="709 1개 김공통 서울특별시 마포구 월드컵로 20 010-2345-6789\n\n수취인: 이가상\n경기도 성남시 분당구 불정로 6\n010-3456-7890";
        let out=blind_spot_analysis(raw,&catalog);
        let rows=out["recipients"].as_array().unwrap();
        assert_eq!(rows.len(),2);
        assert_eq!(rows[0]["name"],"김공통");
        assert_eq!(rows[0]["items"][0]["productId"],"p709");
        assert_eq!(rows[0]["items"][0]["quantity"],1);
        assert!(rows[1]["items"].as_array().unwrap().is_empty());
    }
    #[test]
    fn explicit_order_clause_is_not_consumed_by_address_continuation(){
        let catalog=state();
        for separator in [" / ","; ","； "]{
            let raw=format!("수취인: 김가상\n서울특별시 마포구 월드컵로 20\n  2층 203호{separator}709 1개\n010-2345-6789");
            let out=blind_spot_analysis(&raw,&catalog);
            let rows=out["recipients"].as_array().unwrap();
            assert_eq!(rows.len(),1,"{separator}");
            assert_eq!(rows[0]["name"],"김가상");
            assert_eq!(rows[0]["address"],"서울특별시 마포구 월드컵로 20 2층 203호");
            assert_eq!(rows[0]["mobile"],"010-2345-6789");
            let items=rows[0]["items"].as_array().unwrap();
            assert_eq!(items.len(),1);
            assert_eq!(items[0]["productId"],"p709");
            assert_eq!(items[0]["quantity"],1);
            assert_eq!(items[0]["quantityConfirmed"],true);
        }
    }
    #[test]
    fn competing_addresses_across_rows_remain_unassigned(){
        let state=state();
        let raw="수취인: 김가상\n주소: 서울특별시 마포구 월드컵로 20\n주소: 경기도 성남시 분당구 불정로 6\n709 1개";
        let out=analyze_with_trace(raw,&state,None,true).unwrap();
        assert_eq!(out["recipients"][0]["address"],"");
        assert_eq!(out["recipients"][0]["items"][0]["productId"],"p709");
        let trace=out["decisionTrace"]["entries"].as_array().unwrap();
        assert!(trace.iter().any(|e|e["kind"]=="recipientPartitionAlternative"));
        assert!(trace.iter().any(|e|e["kind"]=="recipientPartitionDecision"&&e["splitSelected"]==false));
        let addresses=out["candidates"].as_array().unwrap().iter().filter(|c|c["kind"]=="address").collect::<Vec<_>>();
        assert_eq!(addresses.len(),2);
        assert!(addresses.iter().all(|c|c["recipientId"].is_null()&&out["unassigned"].as_array().unwrap().contains(&c["id"])));
        let detail=analyze("수취인: 김가상\n서울특별시 마포구 월드컵로 20\n  2층 203호\n709 1개",&state,None).unwrap();
        assert_eq!(detail["recipients"][0]["address"],"서울특별시 마포구 월드컵로 20 2층 203호");
    }
    #[test]
    fn partial_partition_support_is_retained_without_confirming_all_records(){
        let state=state();
        let raw="709 1개 / GT-1 2개 / 미등록 3개";
        let geometry=SourceGeometry::new(raw);
        let mut search=ProductSearch::new(&state,"");
        let doc=collect_document(&geometry,&phone_regex(),&recipient_label(),&mut search);
        let shared=features::DocumentFeatures::build(&geometry,&doc);
        let rows=doc.evaluate_rows(&search,shared.as_ref());
        assert_eq!(rows.len(),3);
        let out=analyze(raw,&state,None).unwrap();
        let items=out["recipients"][0]["items"].as_array().unwrap();
        assert_eq!(items.len(),3);
        assert_eq!(items[0]["productId"],"p709");
        assert_eq!(items[0]["quantity"],1);
        assert_eq!(items[1]["productId"],"pgt");
        assert_eq!(items[1]["quantity"],2);
        assert!(items[2]["productId"].is_null());
        assert_eq!(items[2]["quantity"],3);
    }
    #[test]
    fn candidate_discovery_does_not_inherit_rejected_zone_labels(){
        let state=state();
        let raw="송하인: 가상상사; 수취인: 김가상\n010-2345-6789";
        let geometry=SourceGeometry::new(raw);
        let mut search=ProductSearch::new(&state,"");
        let doc=collect_document(&geometry,&phone_regex(),&recipient_label(),&mut search);
        let last=doc.rows.iter().find(|r|r.line.number==1).unwrap();
        assert_eq!(last.zone,SourceZone::Unspecified);
        let rows=doc.selected_rows(&search);
        assert_eq!(rows.last().unwrap().zone,SourceZone::Unspecified);
        let out=analyze(raw,&state,None).unwrap();
        assert_eq!(out["recipients"][0]["name"],"김가상");
        assert_eq!(out["recipients"][0]["mobile"],"010-2345-6789");
    }
    #[test]
    fn blank_lines_increase_effective_relation_distance(){
        let relation=|blank_lines|features::Relation{line_delta:3,scalar_delta:10,
            utf16_delta:10,same_paragraph:false,
            gap:InterveningLines{content_lines:2-blank_lines,blank_lines,
                max_consecutive_blank_lines:blank_lines}};
        let a=relation(0);let b=relation(1);let c=relation(2);
        assert_eq!([effective_line_distance(&a),effective_line_distance(&b),
            effective_line_distance(&c)],[3,5,7]);
        let p=weights::BASELINE;
        assert!(delivery_relation_evidence(p,&a,None).score(p)>
            delivery_relation_evidence(p,&b,None).score(p));
        assert!(p.quantity_link(effective_line_distance(&b),10,false,None)>
            p.quantity_link(effective_line_distance(&c),10,false,None));
    }
    #[test]
    fn source_geometry_preserves_mixed_newlines_blank_lines_and_utf16(){
        let raw="😀가\r\n \t\r나\n\r\n끝\r";
        let geometry=SourceGeometry::new(raw);
        assert_eq!(geometry.lines.len(),6);
        assert_eq!(geometry.lines.iter().map(|line|line.text).collect::<Vec<_>>(),
            vec!["😀가"," \t","나","","끝",""]);
        assert_eq!(geometry.content_lines().map(|line|(line.number,line.paragraph)).collect::<Vec<_>>(),
            vec![(0,0),(2,1),(4,2)]);
        let rebuilt=geometry.lines.iter().map(|line|&raw[line.start..line.terminator_end]).collect::<String>();
        assert_eq!(rebuilt,raw);
        for (byte,_) in raw.char_indices(){
            assert_eq!(geometry.utf16(byte),raw[..byte].encode_utf16().count());
        }
        assert_eq!(geometry.utf16(raw.len()),raw.encode_utf16().count());
        assert_eq!(geometry.gap(0,4),InterveningLines{content_lines:1,blank_lines:2,max_consecutive_blank_lines:1});
        assert_eq!(geometry.gap(2,2),InterveningLines::default());
    }
    #[test]
    fn physical_geometry_is_independent_of_record_partition(){
        let state=state();
        let raw="수취인: 김가상 010-1234-5678；수취인: 이가상 010-2345-6789\r\n\r\n709 2개 / GT-1 3개";
        let geometry=SourceGeometry::new(raw);
        let mut search=ProductSearch::new(&state,"");
        let document=collect_document(&geometry,&phone_regex(),&recipient_label(),&mut search);
        let rows=document.selected_rows(&search).into_iter().map(|r|r.row).collect::<Vec<_>>();
        assert_eq!(geometry.lines.len(),3);
        assert_eq!(rows.len(),4);
        assert_eq!(rows.iter().map(|row|row.line.number).collect::<Vec<_>>(),vec![0,0,2,2]);
        for row in rows{
            let physical=&geometry.lines[row.line.number];
            assert!(row.line.start>=physical.start);
            assert!(row.line.start+row.line.text.len()<=physical.start+physical.text.len());
        }
        assert_eq!(geometry.gap(0,2).blank_lines,1);
    }
    #[test]
    fn physical_line_contexts_are_partition_invariant(){
        let state=state();
        let empty=json!({"products":[],"aliases":[]});
        let raw="010-1234-5678\r\n709 2개 / GT-1 3개\r\n\r\n수취인: 김가상 010-2345-6789";
        let geometry=SourceGeometry::new(raw);
        let mut split_search=ProductSearch::new(&state,"");
        let split=collect_document(&geometry,&phone_regex(),&recipient_label(),&mut split_search);
        let mut whole_search=ProductSearch::new(&empty,"");
        let whole=collect_document(&geometry,&phone_regex(),&recipient_label(),&mut whole_search);
        assert_eq!(split.selected_rows(&split_search).iter().filter(|r|r.row.line.number==1).count(),2);
        assert_eq!(whole.selected_rows(&whole_search).iter().filter(|r|r.row.line.number==1).count(),1);
        let split_contexts=physical_line_contexts(&geometry,split.selected_rows(&split_search).into_iter().map(|r|r.row));
        let whole_contexts=physical_line_contexts(&geometry,whole.selected_rows(&whole_search).into_iter().map(|r|r.row));
        assert_eq!(split_contexts,whole_contexts);
        assert!(split_contexts[1].near_delivery);
        assert_eq!(split_contexts[2],PhysicalLineContext::default());
        assert!(split.selected_rows(&split_search).iter().filter(|r|r.row.line.number==1)
            .all(|r|r.row.near_delivery==split_contexts[1].near_delivery
                &&r.row.after_label==split_contexts[1].after_label));
        // A label's next content line remains the same across blank lines.
        let label_raw="수취인:\n\n김가상\n010-2345-6789";
        let label_geometry=SourceGeometry::new(label_raw);
        let mut label_search=ProductSearch::new(&state,"");
        let labels=collect_document(&label_geometry,&phone_regex(),&recipient_label(),&mut label_search);
        let contexts=physical_line_contexts(&label_geometry,labels.selected_rows(&label_search).into_iter().map(|r|r.row));
        assert!(contexts[2].after_label);
        assert!(!contexts[3].after_label);
        assert!(contexts[2].near_delivery);
        // Distance reduces relation strength, not candidate eligibility.
        let distant="International Music\n\n\n010-2345-6789";
        let distant_geometry=SourceGeometry::new(distant);
        let mut distant_search=ProductSearch::new(&state,"");
        let doc=collect_document(&distant_geometry,&phone_regex(),&recipient_label(),&mut distant_search);
        let distant_rows=doc.selected_rows(&distant_search);
        assert!(distant_rows[0].row.names.iter().any(|n|
            &distant_rows[0].row.line.text[n.span.0..n.span.1]=="International Music"));
        assert!(weights::proximity(weights::BASELINE.decay,3,20)<
            weights::proximity(weights::BASELINE.decay,1,20));
    }
    #[test]
    fn product_hypotheses_survive_evaluation_and_cache_reuse(){
        let state=state();
        let raw="GT-1 2개";
        let mut search=ProductSearch::new(&state,"");
        search.prepare(raw);
        let before=&search.probes[raw].hypotheses as *const _;
        assert!(model::isolated_model_prefix(raw,"GT-1 ".len(),&search.probes[raw].hypotheses));
        let first=search.decision(raw);
        assert_eq!(first["productId"],"pgt");
        assert_eq!(before,&search.probes[raw].hypotheses as *const _);
        assert!(model::isolated_model_prefix(raw,"GT-1 ".len(),&search.probes[raw].hypotheses));
        assert_eq!(search.decision(raw),first);
        assert_eq!(search.probes.len(),1);
        assert!(!search.truncated);
    }
    #[test]
    fn product_probe_limit_reports_incomplete_collection(){
        let state=json!({"products":[],"aliases":[]});
        let inputs=(0..513).map(|i|format!("가상 기록 {i}")).collect::<Vec<_>>();
        let mut search=ProductSearch::new(&state,"");
        for input in &inputs{search.prepare(input);}
        assert_eq!(search.probes.len(),512);
        assert!(search.truncated);
        let expected=model::decision_json(&model::decide(&inputs[512],&state,""));
        assert_eq!(search.decision(&inputs[512]),expected);
        assert_eq!(search.probes.len(),512);
    }
    #[test]
    fn common_lexical_candidates_precede_document_evaluation(){
        let state=state();
        let raw="서울특별시 마포구 월드컵로 20 010-1234-5678\n메모: 문 앞 배송\n709 | 2 | 3 | 4 | 가상\nGT-1 5\n미분류 안내";
        let geometry=SourceGeometry::new(raw);
        let mut search=ProductSearch::new(&state,"");
        let document=collect_document(&geometry,&phone_regex(),&recipient_label(),&mut search);
        let rows=document.selected_rows(&search).into_iter().map(|r|r.row).collect::<Vec<_>>();
        assert!(search.probes.values().all(|p|p.evaluated.is_none()));
        let address=rows[0].address_candidates.first().unwrap();
        assert_eq!(address.value,"서울특별시 마포구 월드컵로 20");
        assert_eq!(rows[1].note.as_ref().unwrap().value,"문 앞 배송");
        let table=&rows[2].product_slices[&None];
        assert_eq!(table.table_quantities.iter().map(|c|c.quantity.value).collect::<Vec<_>>(),vec![2,3,4]);
        assert_eq!(rows[3].product_slices[&None].quantities[0].value,5);
        assert_eq!(rows[4].line.text,"미분류 안내");
        assert!(rows.iter().all(|r|r.line.text==&raw[r.line.start..r.line.start+r.line.text.len()]));
    }
    #[test]
    fn ordered_model_and_memo_occurrences_preserve_distinct_roles(){
        let state=state();
        let raw="수취인: 김가상\n주소: 서울특별시 마포구 월드컵로 20\n010-1234-5678\n709 1개\n메모: 709 상품은 문 앞에 부탁드립니다";
        let geometry=SourceGeometry::new(raw);
        let mut search=ProductSearch::new(&state,"");
        let document=collect_document(&geometry,&phone_regex(),&recipient_label(),&mut search);
        let expected=raw.match_indices("709").map(|(start,term)|
            DocumentSpan{start,end:start+term.len()}).collect::<BTreeSet<_>>();
        let actual=document.occurrences.iter().filter(|c|
            c.kind=="registered"&&c.product==Some("p709"))
            .map(|c|c.span).collect::<BTreeSet<_>>();
        assert_eq!(actual,expected);
        let result=analyze(raw,&state,None).unwrap();
        let rows=result["recipients"].as_array().unwrap();
        assert_eq!(rows.len(),1);
        assert_eq!(rows[0]["name"],"김가상");
        assert_eq!(rows[0]["mobile"],"010-1234-5678");
        assert_eq!(rows[0]["address"],"서울특별시 마포구 월드컵로 20");
        assert_eq!(rows[0]["note"],"709 상품은 문 앞에 부탁드립니다");
        let items=rows[0]["items"].as_array().unwrap();
        assert_eq!(items.len(),1);
        assert_eq!(items[0]["productId"],"p709");
        assert_eq!(items[0]["quantity"],1);
    }
    #[test]
    fn document_candidates_keep_all_absolute_source_spans(){
        let state=state();
        let raw="😀 가상 안내\r\n\r\nGT-1 2개 / GT-1 2개\n수취인: 김가상 010-1234-5678\n메모: 문 앞 배송\nGT-1 2개";
        let geometry=SourceGeometry::new(raw);
        let mut search=ProductSearch::new(&state,"");
        let document=collect_document(&geometry,&phone_regex(),&recipient_label(),&mut search);
        assert!(!document.incomplete);
        assert!(search.probes.values().all(|p|p.evaluated.is_none()));
        let product_spans=document.occurrences.iter()
            .filter(|c|c.kind=="registered"&&c.product==Some("pgt"))
            .map(|c|c.span).collect::<BTreeSet<_>>();
        let expected=raw.match_indices("GT-1").map(|(start,term)|
            DocumentSpan{start,end:start+term.len()}).collect::<BTreeSet<_>>();
        assert_eq!(product_spans,expected);
        assert_eq!(search.probes.keys().filter(|&&t|t=="GT-1 2개").count(),1);
        for (kind,value) in [("name","김가상"),("mobile","010-1234-5678"),
            ("note","문 앞 배송"),("quantity","2개")]{
            assert!(document.occurrences.iter().any(|c|
                c.kind==kind&&c.span.text(raw)==value),"{kind}");
        }
        let units=raw.encode_utf16().collect::<Vec<_>>();
        for c in &document.occurrences{
            let span=c.span;
            assert_eq!(String::from_utf16(&units[geometry.utf16(span.start)..geometry.utf16(span.end)])
                .unwrap(),span.text(raw));
        }
        let before=document.occurrences.clone();
        // ProductSearch is attached to this document, so evaluation must
        // borrow an actual source occurrence, not an independent literal
        // with the same text. Text equality alone cannot prove provenance.
        let start=raw.rfind("GT-1 2개").unwrap();
        let source=&raw[start..];
        assert_eq!(source,"GT-1 2개");
        assert_eq!(search.decision(source)["productId"],"pgt");
        assert_eq!(document.occurrences,before);
    }
    #[test]
    fn same_line_recipient_boundary_alternatives_survive_collection(){
        let state=state();
        let raw="수취인: 김가상 010-1234-5678； 수취인: 이가상 010-2345-6789";
        let mut search=ProductSearch::new(&state,"");
        let document=collect_document(&SourceGeometry::new(raw),&phone_regex(),&recipient_label(),&mut search);
        assert_eq!(document.selected_rows(&search).len(),2);
        assert!(document.contains_span("record_boundary",DocumentSpan{start:0,end:raw.len()}));
        for name in ["김가상","이가상"]{
            let start=raw.find(name).unwrap();
            assert!(document.contains_span("name",DocumentSpan{start,end:start+name.len()}));
        }
    }
    #[test]
    fn same_line_product_boundary_alternatives_survive_collection(){
        let state=state();
        let raw="709 2개 구성 / GT-1 3개";
        let mut search=ProductSearch::new(&state,"");
        let document=collect_document(&SourceGeometry::new(raw),&phone_regex(),&recipient_label(),&mut search);
        assert_eq!(document.selected_rows(&search).len(),2);
        for term in ["709 2개","GT-1 3개"]{
            let start=raw.find(term).unwrap();
            assert!(document.contains_span("record_boundary",DocumentSpan{start,end:start+term.len()}));
        }
    }
    #[test]
    fn mixed_zone_boundary_alternatives_survive_collection(){
        let state=state();
        let raw="송하인: 가상상사; 수취인: 김가상 010-2345-6789; 공통: GT-1 2개";
        let mut search=ProductSearch::new(&state,"");
        let document=collect_document(&SourceGeometry::new(raw),&phone_regex(),&recipient_label(),&mut search);
        for (kind,term) in [("sender_zone","송하인: 가상상사"),("recipient_zone","수취인: 김가상 010-2345-6789"),("common_zone","공통: GT-1 2개")]{
            let start=raw.find(term).unwrap();
            assert!(document.contains_span(kind,DocumentSpan{start,end:start+term.len()}));
        }
    }
    #[test]
    fn unrecognized_conflicting_and_excluded_candidates_are_preserved(){
        let mut state=state();
        state["aliases"]=json!([{"id":"conflict","text":"GT-1","productId":"p709"}]);
        let raw="GT-1 2개\n합계: GT-1 3개\n미분류문자열";
        let mut search=ProductSearch::new(&state,"");
        let document=collect_document(&SourceGeometry::new(raw),&phone_regex(),&recipient_label(),&mut search);
        for (kind,term) in [("registered","GT-1"),("alias","GT-1"),("excluded","합계: GT-1 3개"),("unknown","미분류문자열")]{
            let start=raw.find(term).unwrap();
            assert!(document.contains_span(kind,DocumentSpan{start,end:start+term.len()}),"{kind}");
        }
    }
    #[test]
    fn color_option_and_semantic_occurrences_are_preserved(){
        let mut state=state();
        state["products"].as_array_mut().unwrap().push(json!({"id":"conductor","name":"BD CONDUCTOR / 지휘자 보면대","category":"보면대","variants":[]}));
        let raw="709W / 709BK / 민판 / 지휘용 악보 스탠드";
        let mut search=ProductSearch::new(&state,"");
        let doc=collect_document(&SourceGeometry::new(raw),&phone_regex(),&recipient_label(),&mut search);
        for (kind,term) in [("color","709W"),("color","709BK"),("option","민판"),("semantic","지휘용 악보 스탠드")]{
            let start=raw.find(term).unwrap();
            assert!(doc.contains_span(kind,DocumentSpan{start,end:start+term.len()}),"{kind}");
        }
    }
    #[test]
    fn incomplete_document_candidates_are_ineligible_for_shared_features(){
        let state=json!({"products":[],"aliases":[]});
        let raw=(0..513).map(|i|format!("가상기록{i}")).collect::<Vec<_>>().join("\n");
        let mut search=ProductSearch::new(&state,"");
        let doc=collect_document(&SourceGeometry::new(&raw),&phone_regex(),&recipient_label(),&mut search);
        assert!(doc.incomplete);
        assert!(doc.complete_occurrences().is_none());
    }
    #[test]
    fn incomplete_discovery_preserves_explicit_fields_and_defers_uncached_product(){
        let state=state();
        let mut raw="수취인: 김가상\n".to_owned();
        for i in 0..513{raw.push_str(&format!("합계: {}원\n",10000+i));}
        raw.push_str("GT-1 3개");
        let out=analyze_with_profile(&raw,&state,None,true,weights::EXPERIMENTS[1],true).unwrap();
        assert_eq!(out["recognitionComplete"],false);
        assert_eq!(out["weightExperiment"]["profile"],weights::EXPERIMENTS[1].id);
        assert_eq!(out["weightExperiment"]["complete"],false);
        assert_eq!(out["recipients"][0]["name"],"김가상");
        assert!(out["recipients"][0]["items"].as_array().unwrap().is_empty());
        assert!(out["candidates"].as_array().unwrap().iter().any(|c|
            c["text"]=="GT-1 3개"&&c["recipientId"].is_null()&&
            out["unassigned"].as_array().unwrap().contains(&c["id"])));
    }
    #[test]
    fn document_candidate_discovery_reuses_catalog_and_lexical_scans(){
        let state=state();
        let raw="GT-1 2개\nGT-1 2개";
        let mut search=ProductSearch::new(&state,"");
        let doc=collect_document(&SourceGeometry::new(raw),&phone_regex(),&recipient_label(),&mut search);
        let probes=search.probes.len();
        let quantities=search.quantity_cache.len();
        for row in doc.selected_rows(&search).into_iter().map(|r|r.row){
            let decision=search.decision(row.line.text);
            assert_eq!(decision["productId"],"pgt");
            assert!(search.signal(row.line.text,&decision));
        }
        assert_eq!(search.probes.len(),probes);
        assert_eq!(search.quantity_cache.len(),quantities);
        assert!(doc.complete_occurrences().is_some());
    }
    #[test]
    fn common_document_features_preserve_candidates_and_order_before_evaluation(){
        let state=state();
        let raw="수취인: 김가상 010-2345-6789\n\n서울특별시 마포구 월드컵로 20\nGT-1 2개";
        let geometry=SourceGeometry::new(raw);
        let mut search=ProductSearch::new(&state,"");
        let document=collect_document(&geometry,&phone_regex(),&recipient_label(),&mut search);
        let shared=features::DocumentFeatures::build(&geometry,&document).unwrap();
        assert!(std::ptr::eq(shared.occurrences,document.complete_occurrences().unwrap()));
        assert!(search.probes.values().all(|p|p.evaluated.is_none()));
        assert_eq!(shared.sequence().map(|s|s.candidates.len()).sum::<usize>(),shared.occurrences.len());
        assert!(shared.slots.windows(2).all(|s|s[0].span.start<s[1].span.start));
        let first=shared.slots.iter().position(|s|s.span.start==raw.find("김가상").unwrap()).unwrap();
        let address=shared.slots.iter().position(|s|s.span.start==raw.find("서울특별시").unwrap()).unwrap();
        let relation=shared.partial_order(first,address).unwrap();
        assert_eq!(relation.line_delta,2);
        assert_eq!(relation.gap.blank_lines,1);
        assert!(!relation.same_paragraph);
        assert_eq!(shared.local.len(),2);
        assert!(shared.structural_order().count()>0);
        assert!(!shared.pattern.roles.is_empty());
        assert_eq!(shared.pattern.version,3);
        assert_eq!(shared.next_same_role.len(),shared.slots.len());
        assert!(shared.next_same_role.iter().enumerate().all(|(i,edges)|edges.iter().all(|&j|j>i)));
        assert!(shared.repeats.iter().all(|r|r.span.end<=raw.len()));
        let line=&raw[raw.rfind("GT-1").unwrap()..];
        assert_eq!(search.decision(line)["productId"],"pgt");
    }
    #[test]
    fn role_adjustment_changes_common_competition_not_eligibility(){
        let base=weights::BASELINE;
        let mut trial=base;
        trial.type_adjustments[weights::TYPE_ROLES.iter().position(|r|*r=="product").unwrap()]
            =2*weights::ratio(1,3);
        let pool=|p:weights::Profile|["name","product"].into_iter().zip([2,1])
            .map(|(kind,priority)|FieldTypeCandidate{kind,span:(0,3),priority,
                structural:false,score:p.field_type(kind,priority,1,1)}).collect::<Vec<_>>();
        let before=pool(base);let after=pool(trial);
        assert!(before[0].dominates(&before[1],&before));
        assert!(after[1].dominates(&after[0],&after));
        assert_eq!(before.iter().map(|c|(c.kind,c.span)).collect::<Vec<_>>(),
            after.iter().map(|c|(c.kind,c.span)).collect::<Vec<_>>());
    }
    #[test]
    fn direct_source_relations_resolve_competition_before_projecting_boundaries(){
        // Abstract source extents exercise a conflict in both directions
        // without inventing an invalid business order as a positive case.
        let boundaries=BTreeSet::new();
        let claims=[((0,3),(4,6),QuantityRelationState::Independent),
            ((5,8),(9,11),QuantityRelationState::Independent),
            ((15,18),(19,21),QuantityRelationState::Independent)];
        for order in [claims.to_vec(),claims.into_iter().rev().collect()]{
            assert_eq!(resolve_source_quantity_pairs(&boundaries,&order),vec![((19,21),(15,18))]);
        }
        // An unresolved rival retains its original overlap. A third
        // unrelated pair survives, even though B has two count claims.
        let mut unresolved=claims.to_vec();
        unresolved.push(((5,8),(12,14),QuantityRelationState::Competing));
        assert_eq!(resolve_source_quantity_pairs(&boundaries,&unresolved),vec![((19,21),(15,18))]);
        unresolved.reverse();
        assert_eq!(resolve_source_quantity_pairs(&boundaries,&unresolved),vec![((19,21),(15,18))]);
        // A genuinely dominated role is different from an unresolved
        // rival. Its range cannot block another independent relation.
        let mut dominated=claims;
        dominated[1].2=QuantityRelationState::Dominated;
        assert_eq!(resolve_source_quantity_pairs(&boundaries,&dominated),
            vec![((4,6),(0,3)),((19,21),(15,18))]);
        // The same direct graph is used by normal quantity evaluation.
        // A competing direct edge counts; a dominated edge does not.
        for state in [QuantityRelationState::Competing,QuantityRelationState::Dominated]{
            let edges=[(0usize,0usize,QuantityRelationState::Independent),(0,1,state)];
            let expected=if state==QuantityRelationState::Dominated{BTreeMap::from([(0,0)])}
                else{BTreeMap::new()};
            assert_eq!(resolve_direct_quantity_graph(edges,|_|1),expected);
            assert_eq!(resolve_direct_quantity_graph(edges.into_iter().rev(),|_|1),expected);
        }
        let disputed=[((15,18),(19,21),QuantityRelationState::Independent),
            ((15,18),(22,24),QuantityRelationState::Competing)];
        assert!(resolve_source_quantity_pairs(&boundaries,&disputed).is_empty());
    }
    #[test]
    fn quantity_context_extension_requires_preserved_roles_and_independent_dominance(){
        let raw="AB xx 2 q 3";
        let target=(0,2);let weak=(6,7);let strong=(10,11);
        let identity=||vec![("p".to_owned(),Some("v1".to_owned()),target),
            ("p".to_owned(),Some("v2".to_owned()),target)];
        let role=|source,order,configuration,declared_order|QuantityRoleAlternatives{source,order,configuration,declared_order};
        let context=|extended:bool,declared:bool,different_identity:bool|{
            let mut roles=BTreeMap::from([(weak,role(weak.0,vec![1],vec![0],false))]);
            if extended{roles.insert(strong,role(strong.0,vec![0,1],vec![],declared));}
            let mut identities=identity();
            if different_identity{identities[1].0="other".to_owned();}
            let observations=vec![(identities[0].clone(),Some((vec![(3,7)],"independentLiteral"))),
                (identities[1].clone(),Some((vec![],"independentLiteral")))];
            QuantitySourceContext{extent:(0,if extended{raw.len()}else{weak.1}),target,observations,
                partitions:BTreeSet::from([(0,0)]),roles}
        };
        let boundaries=BTreeSet::new();
        let claims=BTreeMap::from([(weak,BTreeSet::from([target])),(strong,BTreeSet::from([target]))]);
        for reverse in [false,true]{
            let mut contexts=vec![context(false,false,false),context(true,true,false)];
            if reverse{contexts.reverse();}
            let states=contextual_quantity_states(&contexts,raw,&boundaries,&claims);
            assert!(states[&(target,weak)]==QuantityRelationState::Dominated);
            assert!(states[&(target,strong)]==QuantityRelationState::Independent);
            let edges=states.into_iter().map(|((t,s),v)|(t,s,v)).collect::<Vec<_>>();
            assert_eq!(resolve_source_quantity_pairs(&boundaries,&edges),vec![(strong,target)]);
        }
        for (declared,different,separator) in [(false,false,false),(true,true,false),(true,false,true)]{
            let contexts=[context(false,false,false),context(true,declared,different)];
            let text=if separator{"AB xx 2;q 3"}else{raw};
            let states=contextual_quantity_states(&contexts,text,&boundaries,&claims);
            assert!(states[&(target,weak)]==QuantityRelationState::Competing);
        }
        let contexts=[context(false,false,false),context(true,true,false)];
        let boundaries=BTreeSet::from([((8,9),"name")]);
        assert!(contextual_quantity_states(&contexts,raw,&boundaries,&claims)[&(target,weak)]
            ==QuantityRelationState::Competing);
    }
    #[test]
    fn partition_competition_retains_shared_observation_without_union_of_alternatives(){
        let raw="AB CD 2 EF 3";
        let a=(0,2);let b=(3,5);let c=(8,10);
        let q=(6,7);let z=(11,12);
        let make=|target:QuantitySourceExtent,source:QuantitySourceExtent,partitions:BTreeSet<(usize,usize)>|QuantitySourceContext{
            extent:(0,raw.len()),target,
            observations:vec![((format!("p{}",target.0),None,target),None)],partitions,
            roles:BTreeMap::from([(source,QuantityRoleAlternatives{
                source:source.0,order:vec![0],configuration:vec![],declared_order:false})])};
        let a_row=PartitionRelationInput{contexts:vec![make(a,q,BTreeSet::from([(0,0),(0,1)]))],
            ..Default::default()};
        let b_row=PartitionRelationInput{contexts:vec![make(b,q,BTreeSet::from([(0,0)]))],
            ..Default::default()};
        let c_row=PartitionRelationInput{contexts:vec![make(c,z,BTreeSet::from([(0,1)]))],
            ..Default::default()};
        for reverse in [false,true]{
            let mut first=PartitionRelationInput::default();
            let mut second=PartitionRelationInput::default();
            for row in if reverse{[&b_row,&a_row]}else{[&a_row,&b_row]}{first.include(row);}
            for row in if reverse{[&c_row,&a_row]}else{[&a_row,&c_row]}{second.include(row);}
            assert_eq!(first.claims()[&q],BTreeSet::from([a,b]));
            assert_eq!(second.claims()[&q],BTreeSet::from([a]));
            // Repeated observations of A in the same condition are not
            // additional claimants.
            second.include(&a_row);
            let first=PartitionRelationEvaluation::evaluate(0,first,raw);
            let second=PartitionRelationEvaluation::evaluate(0,second,raw);
            assert!(first.direct.confirmed.is_empty());
            assert_eq!(second.direct.confirmed,BTreeMap::from([(a,q),(c,z)]));
            assert!(!second.supports_alternative(&first,a,q,raw));
            assert!(second.supports_alternative(&first,c,z,raw));
        }
        let mut first=a_row.clone();
        first.disputed.insert(q);
        first.boundaries.insert((q,"name"));
        let first=PartitionRelationEvaluation::evaluate(0,first,raw);
        let second=PartitionRelationEvaluation::evaluate(0,a_row,raw);
        assert!(first.direct.confirmed.is_empty());
        assert_eq!(second.direct.confirmed.get(&a),Some(&q));
    }
    #[test]
    fn business_consumes_matching_common_direct_condition_without_redeciding(){
        let raw="709 2개";
        let target=(0,3);let count=(4,raw.len());
        let candidates:Arc<[model::ProductRelationCandidate]>=vec![model::ProductRelationCandidate{
            product_id:"p709".into(),variant_id:None,span:target,configuration:Arc::from([]),
            relation_status:model::IdentityRelationStatus::IndependentLiteral}].into();
        let (observations,_)=QuantitySourceContext::canonical_roles(candidates.iter().enumerate(),0);
        let role=QuantityRoleAlternatives{source:1,order:vec![0],configuration:vec![],declared_order:false};
        let input=PartitionRelationInput{
            contexts:vec![QuantitySourceContext{extent:(0,raw.len()),target,observations,
                partitions:BTreeSet::from([(0,0)]),roles:BTreeMap::from([(count,role.clone())])}],
            ..Default::default()};
        let view=PartitionRelationEvaluation::evaluate(0,input,raw);
        let events=[Evidence{kind:"product",value:"709".into(),start:0,end:3,line:0,paragraph:0,
            reason:"test",recipient:None,item_id:None},
            Evidence{kind:"quantity",value:"2".into(),start:4,end:raw.len(),line:0,paragraph:0,
                reason:"test",recipient:None,item_id:None}];
        let mut hits=[ProductHit{source_condition:None,source_input:None,evidence:0,source_start:0,line:0,raw:raw.into(),decision:Value::Null,
            identity_candidates:candidates,quantity_roles:vec![role],quantities:vec![1],scope:ItemScope::Individual,each:false}];
        let edges=[(0,vec![1])];
        let projected=project_common_direct(&view,&edges,&hits,&[0],&events,&[0,1]).unwrap();
        assert_eq!(projected.confirmed,BTreeMap::from([(0,1)]));
        assert!(project_common_direct(&view,&edges,&hits,&[0],&events,&[0,2]).is_none());
        hits[0].quantity_roles[0].declared_order=true;
        assert!(project_common_direct(&view,&edges,&hits,&[0],&events,&[0,1]).is_none());
    }
    #[test]
    fn source_views_keep_collected_name_boundary_conditions_separate(){
        let catalog=state();
        let raw="709 2개 김가상 서울특별시 마포구 월드컵로 20 010-2345-6789";
        let geometry=SourceGeometry::new(raw);
        let mut search=ProductSearch::new(&catalog,"");
        let document=collect_document(&geometry,&phone_regex(),&recipient_label(),&mut search);
        let whole=&document.rows[document.partitions[0][0].rows[0]];
        let common=document.evaluate_source_relations(&geometry,&search);
        let mut observed=0;
        for (&boundary,slice) in &whole.product_slices{
            if !search.probes.contains_key(slice.matching){continue;}
            let view=&common.views[&(whole.index,boundary)];
            let extent=(whole.line.start+slice.offset,whole.line.start+slice.offset+slice.text.len());
            assert!(view.input.contexts.iter().all(|c|c.extent==extent));
            if !view.input.contexts.is_empty(){observed+=1;}
        }
        assert!(observed>=2,"exercise distinct collected source slices, not a fabricated partition");
    }
    #[test]
    fn scoped_direct_condition_reuses_result_across_projection_indices(){
        let owner=DocumentRelationEvaluation{views:BTreeMap::new(),
            scoped_direct:std::sync::Mutex::new(BTreeMap::new()),
            boundaries:BTreeSet::new(),relations:BTreeSet::new()};
        let p=Evidence{kind:"product",value:"709".into(),start:0,end:3,line:0,paragraph:0,
            reason:"test",recipient:None,item_id:None};
        let q=Evidence{kind:"quantity",value:"2".into(),start:4,end:8,line:0,paragraph:0,
            reason:"test",recipient:None,item_id:None};
        let hit=|evidence,source|ProductHit{source_condition:None,source_input:None,evidence,source_start:0,line:0,raw:"709 2개".into(),
            decision:Value::Null,identity_candidates:Arc::from([]),
            quantity_roles:vec![QuantityRoleAlternatives{source,order:vec![],configuration:vec![],declared_order:true}],
            quantities:vec![source],scope:ItemScope::Individual,each:false};
        let first=DocumentRelationEvaluation::direct_for_projection(Some(&owner),&[hit(0,1)],&[0],
            &[p.clone(),q.clone()],&[0,1],&[vec![1]]);
        let second=DocumentRelationEvaluation::direct_for_projection(Some(&owner),&[hit(1,0)],&[0],
            &[q.clone(),p.clone()],&[1,0],&[vec![0]]);
        assert_eq!(first.confirmed,BTreeMap::from([(0,1)]));
        assert_eq!(second.confirmed,BTreeMap::from([(0,0)]));
        assert_eq!(owner.scoped_direct.lock().unwrap().len(),1);
        let distinct=DocumentRelationEvaluation::direct_for_projection(Some(&owner),&[hit(1,0)],&[0],
            &[q,p],&[2,0],&[vec![0]]);
        assert!(distinct.confirmed.is_empty());
        assert_eq!(owner.scoped_direct.lock().unwrap().len(),2);
    }
    #[test]
    fn name_slice_conditions_are_not_exported_as_fixed_field_boundaries(){
        let catalog=state();
        let raw="709 2개 김가상 서울특별시 마포구 월드컵로 20 010-2345-6789";
        let geometry=SourceGeometry::new(raw);
        let mut search=ProductSearch::new(&catalog,"");
        let document=collect_document(&geometry,&phone_regex(),&recipient_label(),&mut search);
        let common=document.evaluate_source_relations(&geometry,&search);
        let mut observed=0;
        for (&(row,boundary),view) in &common.views{
            let Some((a,b))=boundary else{continue;};
            let line=&document.rows[row].line;
            let span=(line.start+a,line.start+b);
            assert!(view.input.conditional_boundaries.contains(&(span,"name")));
            if document.rows[row].explicit_name!=Some((a,b)){
                assert!(!view.input.boundaries.contains(&(span,"name")));
            }
            observed+=1;
        }
        assert!(observed>0);
    }
    #[test]
    fn direct_source_reference_requests_do_not_rebuild_or_resolve_the_same_graph(){
        let catalog=state();
        let raw="709 2개";
        let geometry=SourceGeometry::new(raw);
        let mut search=ProductSearch::new(&catalog,"");
        let document=collect_document(&geometry,&phone_regex(),&recipient_label(),&mut search);
        let row=&document.rows[document.partitions[0][0].rows[0]];
        let owner=document.evaluate_source_relations(&geometry,&search);
        let view=&owner.views[&(row.index,None)];
        let input=view.input.source_input.as_ref().unwrap().clone();
        let p=Evidence{kind:"product",value:"709".into(),start:0,end:3,line:row.line.number,paragraph:0,
            reason:"test",recipient:None,item_id:None};
        let q=Evidence{kind:"quantity",value:"2".into(),start:4,end:raw.len(),line:row.line.number,paragraph:0,
            reason:"test",recipient:None,item_id:None};
        let hit=|evidence,source|ProductHit{source_condition:Some((row.index,None)),source_input:Some(input.clone()),
            evidence,source_start:row.line.start,line:row.line.number,raw:raw.into(),decision:Value::Null,
            identity_candidates:Arc::from([]),quantity_roles:vec![],quantities:vec![source],scope:ItemScope::Individual,each:false};
        let before=DIRECT_RELATION_EVALUATIONS.with(|n|n.get());
        let first=DocumentRelationEvaluation::direct_for_projection(Some(owner),&[hit(0,1)],&[0],
            &[p.clone(),q.clone()],&[0,1],&[vec![1]]);
        assert_eq!(first.confirmed,BTreeMap::from([(0,1)]));
        assert_eq!(DIRECT_RELATION_EVALUATIONS.with(|n|n.get()),before);
        let mut logical=p;
        logical.end=raw.len();
        let first=DocumentRelationEvaluation::direct_for_projection(Some(owner),&[hit(0,1)],&[0],
            &[logical.clone(),q.clone()],&[0,1],&[vec![1]]);
        assert_eq!(first.confirmed,BTreeMap::from([(0,1)]));
        assert_eq!(DIRECT_RELATION_EVALUATIONS.with(|n|n.get()),before+1);
        let second=DocumentRelationEvaluation::direct_for_projection(Some(owner),&[hit(1,0)],&[0],
            &[q,logical],&[1,0],&[vec![0]]);
        assert_eq!(second.confirmed,BTreeMap::from([(0,0)]));
        assert_eq!(DIRECT_RELATION_EVALUATIONS.with(|n|n.get()),before+1);
    }
    #[test]
    fn canonical_count_roles_distinguish_observations_of_one_identity(){
        let span=(0,2);
        let candidate=|configuration:Vec<(usize,usize)>|model::ProductRelationCandidate{
            product_id:"p".into(),variant_id:Some("v".into()),span,configuration:configuration.into(),
            relation_status:model::IdentityRelationStatus::IndependentLiteral};
        let first=candidate(vec![]);
        let second=candidate(vec![(3,4)]);
        let (observations,index)=QuantitySourceContext::canonical_roles([second.clone(),first,second].iter().enumerate(),0);
        assert_eq!(observations.len(),2);
        assert_eq!(observations[0].0,observations[1].0);
        assert_eq!(index[&0],index[&2]);
        assert_ne!(index[&0],index[&1]);
        assert_ne!(observations[0].1,observations[1].1);
        let context=QuantitySourceContext{extent:(0,4),target:span,observations,
            partitions:BTreeSet::new(),roles:BTreeMap::from([((3,4),QuantityRoleAlternatives{
                source:3,order:vec![index[&1]],configuration:vec![index[&0]],declared_order:false})])};
        let role=&context.roles[&(3,4)];
        assert_eq!(context.observations[role.order[0]].1.as_ref().unwrap().0,vec![]);
        assert_eq!(context.observations[role.configuration[0]].1.as_ref().unwrap().0,vec![(3,4)]);
        assert!(role.competes_as_configuration());
    }
    #[test]
    fn source_item_conditions_share_inputs_before_business_selection(){
        let catalog=state();
        let raw="709 2개";
        let geometry=SourceGeometry::new(raw);
        let mut search=ProductSearch::new(&catalog,"");
        let document=collect_document(&geometry,&phone_regex(),&recipient_label(),&mut search);
        let row=&document.rows[document.partitions[0][0].rows[0]];
        let slice=&row.product_slices[&None];
        let pool=&search.probes[slice.matching].hypotheses;
        let first=slice.source_relation_input(row.line.number,&geometry,pool);
        let common=document.evaluate_source_relations(&geometry,&search);
        let view=&common.views[&(row.index,None)];
        assert!(Arc::ptr_eq(&first,view.input.source_input.as_ref().unwrap()));
        let fields=FieldTypeSelection::default();
        assert!(slice.source_scope(pool,&catalog,&fields).is_some_and(|p|p.is_none()));
        let second=slice.source_relation_input(row.line.number,&geometry,pool);
        assert!(Arc::ptr_eq(&first,&second));
        let selected_count=FieldTypeSelection{selected:vec![FieldTypeCandidate{
            kind:"quantity",span:(4,raw.len()),priority:3,score:1,structural:true}],..Default::default()};
        let lexical=model::lexical_evaluations();
        for _ in 0..2{
            let key=slice.source_scope_condition(pool,&selected_count);
            assert_eq!(key,model::SourceScopeCondition::default());
        }
        assert_eq!(model::lexical_evaluations(),lexical);
        assert!(!first.candidates.is_empty());
        assert_eq!(first.roles.0.len(),1);
        assert_eq!(slice.source_roles.lock().unwrap().len(),1);
        let shared=features::DocumentFeatures::build(&geometry,&document);
        let structure=independent_document_structure(&geometry,&document,&shared,&search);
        let result=evaluate_prepared(raw,&catalog,None,false,weights::BASELINE,false,
            &geometry,&document,&shared,&recipient_label(),&mut search,structure,None).unwrap();
        assert_eq!(result["recipients"][0]["items"][0]["quantity"],2);
        assert_eq!(result["recipients"][0]["items"][0]["quantityConfirmed"],true);
        assert_eq!(slice.source_roles.lock().unwrap().len(),1);
    }
    #[test]
    fn scoped_source_condition_is_identified_before_pool_identity_and_role_evaluation(){
        let catalog=state();
        let raw="709 2개";
        let geometry=SourceGeometry::new(raw);
        let mut search=ProductSearch::new(&catalog,"");
        let document=collect_document(&geometry,&phone_regex(),&recipient_label(),&mut search);
        let row=&document.rows[document.partitions[0][0].rows[0]];
        let slice=&row.product_slices[&None];
        let probe=&search.probes[slice.matching];
        let before=model::source_evaluation_counts();
        let roles_before=SOURCE_ROLE_EVALUATIONS.with(|n|n.get());
        let fields=FieldTypeSelection{selected:vec![FieldTypeCandidate{kind:"name",
            span:(4,raw.len()),priority:3,score:1,structural:true}],..Default::default()};
        let key=slice.source_scope_condition(&probe.hypotheses,&fields);
        assert_ne!(key,model::SourceScopeCondition::default());
        assert_eq!(model::source_evaluation_counts(),before);
        let pool=probe.scoped_pool(slice.matching,&catalog,&key).unwrap().unwrap();
        let first=slice.relation_input_for_condition(row.line.number,&geometry,&pool,&key);
        let evaluated=model::source_evaluation_counts();
        assert_eq!(evaluated,(before.0+1,before.1+1));
        assert_eq!(SOURCE_ROLE_EVALUATIONS.with(|n|n.get()),roles_before+1);
        // Scores and repeated field occurrences do not change the
        // positioned permit decisions that identify this condition.
        let mut same_fields=fields;
        same_fields.selected[0].score=100;
        same_fields.selected.push(same_fields.selected[0].clone());
        let same=slice.source_scope_condition(&probe.hypotheses,&same_fields);
        assert_eq!(key,same);
        let second_pool=probe.scoped_pool(slice.matching,&catalog,&same).unwrap().unwrap();
        let second=slice.relation_input_for_condition(row.line.number,&geometry,&second_pool,&same);
        assert!(Arc::ptr_eq(&pool,&second_pool)&&Arc::ptr_eq(&first,&second));
        assert_eq!(model::source_evaluation_counts(),evaluated);
        assert_eq!(SOURCE_ROLE_EVALUATIONS.with(|n|n.get()),roles_before+1);
        let unrestricted=slice.source_relation_input(row.line.number,&geometry,&probe.hypotheses);
        assert!(!Arc::ptr_eq(&first,&unrestricted));
    }
    #[test]
    fn configuration_fragment_comparison_requires_independent_owner_and_positioned_evidence(){
        let raw="AB 2 CD 3";
        let owner=(0,2);let owner_count=(3,4);let fragment=(5,9);
        let target=(5,7);let count=(8,9);
        let make=|target:QuantitySourceExtent,source:QuantitySourceExtent,product:&str,configuration:Vec<QuantitySourceExtent>|{
            let identity=(product.to_owned(),None,target);
            QuantitySourceContext{extent:(0,raw.len()),target,
                observations:vec![(identity,Some((configuration,"independentLiteral")))],
                partitions:BTreeSet::from([(0,0)]),roles:BTreeMap::from([(source,QuantityRoleAlternatives{
                    source:source.0,order:vec![0],configuration:vec![],declared_order:false})])}
        };
        let fragment_input=PartitionRelationInput{
            contexts:vec![make(target,count,"fragment",vec![])],
            configuration_claims:BTreeMap::from([((0,0),vec![ConfigurationBoundaryClaim{
                product_id:"owner".into(),identity:owner,fragment}])]),..Default::default()};
        let split=PartitionRelationEvaluation::evaluate(0,fragment_input,raw);
        let no_evidence=PartitionRelationEvaluation::evaluate(0,PartitionRelationInput{
            contexts:vec![make(owner,owner_count,"owner",vec![])],..Default::default()},raw);
        assert!(split.supports_alternative(&no_evidence,target,count,raw));
        let owner_input=PartitionRelationInput{contexts:vec![make(owner,owner_count,"owner",vec![fragment])],
            ..Default::default()};
        let whole=PartitionRelationEvaluation::evaluate(0,owner_input.clone(),raw);
        assert!(!split.supports_alternative(&whole,target,count,raw));
        let mut unresolved=owner_input;
        unresolved.disputed.insert(owner_count);
        let unresolved=PartitionRelationEvaluation::evaluate(0,unresolved,raw);
        assert!(split.supports_alternative(&unresolved,target,count,raw));
        assert_eq!(split.direct.confirmed,BTreeMap::from([(target,count)]));
    }
    #[test]
    fn conditional_direct_dominance_requires_witness_to_survive_joint_competition(){
        // The precise abstract dependency counterexample from audit
        // ab75e79. This is a resolver test, not a claim that lexical
        // discovery can generate these particular simultaneous roles.
        let p=(0,2);let weak=(6,7);let strong=(10,11);
        let p2=(6,8);let p3=(10,12);let q2=(14,15);let q3=(16,17);
        let unrelated=((20,22),(24,25));
        let base=[(p,weak,QuantityRelationState::Competing),(p,strong,QuantityRelationState::Independent),
            (p2,q2,QuantityRelationState::Independent),(unrelated.0,unrelated.1,QuantityRelationState::Independent)];
        let proposed=BTreeMap::from([((p,weak),BTreeSet::from([(p,strong)]))]);
        for reverse in [false,true]{
            for blocked_witness in [false,true]{
                let mut edges=base.to_vec();
                if blocked_witness{edges.push((p3,q3,QuantityRelationState::Independent));}
                if reverse{edges.reverse();}
                let result=evaluate_direct_quantity_graph(&edges,|_|1,|t,s|Some((t,s)),|_,_|false,&proposed);
                assert_eq!(result.confirmed.get(&unrelated.0),Some(&unrelated.1));
                if blocked_witness{
                    assert!(result.dominance.is_empty());
                    assert!(result.states[&(p,weak)]==QuantityRelationState::Competing);
                    assert_eq!(result.confirmed.len(),1);
                }else{
                    assert_eq!(result.dominance[&(p,weak)],BTreeSet::from([(p,strong)]));
                    assert_eq!(result.confirmed.get(&p),Some(&strong));
                    assert_eq!(result.confirmed.get(&p2),Some(&q2));
                }
            }
        }
        // An independent hard field contradiction is not erased by
        // conditional dominance.
        let result=evaluate_direct_quantity_graph(&base,|_|1,|t,s|Some((t,s)),|t,s|t==p&&s==strong,&proposed);
        assert!(result.dominance.is_empty());
        assert_eq!(result.confirmed.len(),1);
        // Even two proposed exclusions cannot mutually justify one
        // another when their witnesses are competing.
        let cycle=BTreeMap::from([((p,weak),BTreeSet::from([(p,strong)])),
            ((p,strong),BTreeSet::from([(p,weak)]))]);
        let edges=[(p,weak,QuantityRelationState::Competing),(p,strong,QuantityRelationState::Competing)];
        let result=evaluate_direct_quantity_graph(&edges,|_|1,|t,s|Some((t,s)),|_,_|false,&cycle);
        assert!(result.dominance.is_empty()&&result.confirmed.is_empty());
    }
    #[test]
    fn learning_source_projection_is_invariant_to_local_role_decision_and_profile(){
        let state=state();
        let raw="GT-1 010-1234-5678\n수취인: 김가상\n709 2개";
        let geometry=SourceGeometry::new(raw);
        let mut search=ProductSearch::new(&state,"");
        let document=collect_document(&geometry,&phone_regex(),&recipient_label(),&mut search);
        let shared=features::DocumentFeatures::build(&geometry,&document).unwrap();
        let evidence=|search:&ProductSearch<'_,'_>|{
            let mut result=shared.learning_projection();
            let relations=document.evaluate_source_relations(&geometry,search);
            project_learning_sources(relations,&geometry,&mut result);
            result["learningSourceEvidence"].clone()
        };
        let before=evidence(&search);
        let row=&document.rows[document.partitions[0][0].rows[0]];
        let original=evaluate_field_types(row.line.text,&row.names,&mut search,&mut None,&[],&[],None,None);
        assert!(original.name.is_none());
        let mut trial=weights::BASELINE;
        trial.type_adjustments[weights::TYPE_ROLES.iter().position(|r|*r=="name").unwrap()]=10_000;
        search.profile=trial;
        for probe in search.probes.values_mut(){probe.evaluated=None;}
        let changed=evaluate_field_types(row.line.text,&row.names,&mut search,&mut None,&[],&[],None,None);
        assert_ne!(original.name,changed.name,"exercise a changed decision, not only two identical results");
        assert_eq!(before,evidence(&search));
        let mut all=Vec::new();
        replay_common_profiles(raw,&state,None,&[weights::BASELINE,trial],|_,out|
            all.push(out["documentStructure"]["learningSourceEvidence"].clone())).unwrap();
        assert_eq!(all.len(),2);
        assert_eq!(all[0],all[1]);
        assert_eq!(before,all[0]);
        // Normal written counts without the extra '수량:' label must
        // use the same preselection direct-claim evidence.
        let at=|token:&str|{
            let start=raw[..raw.find(token).unwrap()].encode_utf16().count();
            json!({"start":start,"end":start+token.encode_utf16().count()})
        };
        assert!(before["relations"].as_array().unwrap().iter().any(|r|
            r["task"]=="quantity_link"&&r["source"]==at("2개")&&r["target"]==at("709")));
    }
    #[test]
    fn baseline_candidate_trace_does_not_change_business_result(){
        let state=state();
        let raw="수취인: 김가상\n서울특별시 마포구 월드컵로 20\nGT-1 2개";
        let original=analyze(raw,&state,None).unwrap();
        let mut diagnostic=analyze_with_trace(raw,&state,None,true).unwrap();
        let trace=diagnostic.as_object_mut().unwrap().remove("decisionTrace").unwrap();
        assert_eq!(original,diagnostic);
        let entries=trace["entries"].as_array().unwrap();
        for kind in ["name","recipientOwner","addressAssessment","productOwner","productCandidates","quantityLink","sourceCandidate"]{
            assert!(entries.iter().any(|e|e["kind"]==kind),"{kind}");
        }
        assert!(entries.iter().any(|e|e["kind"]=="addressAssessment"&&e["directoryValidation"]=="NOT_CHECKED"));
    }
    #[test]
    fn baseline_quantity_constraints_reject_ambiguous_and_reused_evidence(){
        assert_eq!(unique_candidate([1,2].into_iter()),None);
        assert_eq!(unique_candidate([1].into_iter()),Some(1));
        let state=state();
        let out=analyze("수취인: 김가상\nGT-1 2개 3개",&state,None).unwrap();
        assert!(out["recipients"][0]["items"][0]["quantity"].is_null());
        assert_eq!(out["recipients"][0]["items"][0]["quantityConfirmed"],false);
    }
    #[test]
    fn conflicting_explicit_colors_cannot_restore_default_sale_variant(){
        let data=json!({"products":[{"id":"p","name":"GT-1","defaultColor":"Black",
            "variants":[{"id":"v","color":"Black"}]}]});
        let mut item=json!({"productId":"p","colorConflict":true,"color":"","issues":[]});
        apply_registered_item(&mut item,&data,None,"");
        assert_eq!(item["color"],"");
        assert_eq!(item["defaulted"],false);
        assert!(item["variantId"].is_null());
        assert!(item["issues"].as_array().unwrap().iter().any(|v|
            v.as_str().is_some_and(|s|s.contains("색상 상충"))));
    }
    #[test]
    fn competing_item_claims_do_not_consume_quantity_in_projection_order(){
        let raw="가 나 2";
        let geometry=SourceGeometry::new(raw);
        let make=|kind,start,end,value:&str|Evidence{kind,value:value.to_owned(),
            start,end,line:0,paragraph:0,reason:"test",recipient:None,item_id:None};
        let events=vec![make("product",0,3,"가"),make("product",4,7,"나"),
            make("quantity",8,9,"2")];
        let make_hit=|evidence,common,each|ProductHit{source_condition:None,source_input:None,evidence,source_start:0,line:0,
            raw:raw.to_owned(),decision:Value::Null,identity_candidates:Arc::default(),quantity_roles:vec![],quantities:vec![2],scope:if common{ItemScope::Common}else{ItemScope::Individual},each};
        let first=make_hit(0,false,false);
        let second=make_hit(1,false,false);
        for hits in [vec![first.clone(),second.clone()],vec![second,first.clone()]]{
            let claims=direct_quantity_claims(&hits,events.len());
            assert_eq!(claims[2],2);
            assert_eq!(evaluate_quantity_relationships(&hits,&[0,1],&events,&claims,&DocumentRelationEvaluation::quantity_claims(&hits,&events).0,&[],0,
                &mut None,&geometry,None,weights::BASELINE,&mut HashMap::new()),vec![None,None]);
        }
        let mut shared=make_hit(0,true,true);
        shared.quantities.push(2);
        let claims=direct_quantity_claims(&[shared.clone()],events.len());
        assert_eq!(claims[2],1);
        for recipient in 0..2{
            assert_eq!(evaluate_quantity_relationships(&[shared.clone()],&[0],&events,&claims,&DocumentRelationEvaluation::quantity_claims(&[shared.clone()],&events).0,&[],recipient,
                &mut None,&geometry,None,weights::BASELINE,&mut HashMap::new()),vec![Some(2)]);
        }
        shared.each=false;
        assert_eq!(evaluate_quantity_relationships(std::slice::from_ref(&shared),&[0],&events,&claims,&DocumentRelationEvaluation::quantity_claims(std::slice::from_ref(&shared),&events).0,&[],0,
            &mut None,&geometry,None,weights::BASELINE,&mut HashMap::new()),vec![None]);
    }
    #[test]
    fn direct_and_detached_quantities_compete_before_item_projection(){
        let raw="가 2 3\n\n나";
        let geometry=SourceGeometry::new(raw);
        let make=|kind:&'static str,value:&str|{
            let start=raw.find(value).unwrap();
            let p=features::position(&geometry,start);
            Evidence{kind,value:value.to_owned(),start,end:start+value.len(),
                line:p.line,paragraph:p.paragraph,reason:"test",recipient:None,item_id:None}
        };
        let events=vec![make("product","가"),make("product","나"),
            make("quantity","2"),make("quantity","3")];
        let hit=|evidence,quantities|ProductHit{source_condition:None,source_input:None,evidence,source_start:0,line:0,
            raw:raw.to_owned(),decision:Value::Null,identity_candidates:Arc::default(),quantity_roles:vec![],quantities,scope:ItemScope::Individual,each:false};
        let hits=vec![hit(0,vec![2]),hit(1,vec![])];
        let claims=direct_quantity_claims(&hits,events.len());
        for profile in weights::EXPERIMENTS{
            let mut scores=HashMap::new();
            let mut trace=Some(Vec::new());
            assert_eq!(evaluate_quantity_relationships(&hits,&[0,1],&events,&claims,&DocumentRelationEvaluation::quantity_claims(&hits,&events).0,&[3],0,
                &mut trace,&geometry,None,profile,&mut scores),vec![Some(2),None]);
            assert!(trace.as_ref().unwrap().iter().any(|e|
                e["kind"]=="detachedQuantityLink"&&e["candidateItem"]==0&&e["recommended"]==true&&e["selected"]==false));
            assert_eq!(scores.len(),3);
            assert_eq!(evaluate_quantity_relationships(&hits,&[1,0],&events,&claims,&DocumentRelationEvaluation::quantity_claims(&hits,&events).0,&[3],0,
                &mut None,&geometry,None,profile,&mut scores),vec![None,Some(2)]);
            assert_eq!(scores.len(),3);
        }
        // A separate, uniquely supported detached quantity must still
        // resolve even when another item has an explicit direct quantity.
        let raw="가 2\n\n나 3";
        let geometry=SourceGeometry::new(raw);
        let make=|kind:&'static str,value:&str|{
            let start=raw.find(value).unwrap();
            let p=features::position(&geometry,start);
            Evidence{kind,value:value.to_owned(),start,end:start+value.len(),
                line:p.line,paragraph:p.paragraph,reason:"test",recipient:None,item_id:None}
        };
        let events=vec![make("product","가"),make("product","나"),
            make("quantity","2"),make("quantity","3")];
        for profile in weights::EXPERIMENTS{
            assert_eq!(evaluate_quantity_relationships(&hits,&[0,1],&events,&claims,&DocumentRelationEvaluation::quantity_claims(&hits,&events).0,&[3],0,
                &mut None,&geometry,None,profile,&mut HashMap::new()),vec![Some(2),Some(3)]);
        }
    }
    #[test]
    fn composition_split_cannot_drop_an_established_item_quantity_pair(){
        let raw="가\n2\n\n나\n3";
        let geometry=SourceGeometry::new(raw);
        let make=|kind:&'static str,value:&str|{
            let start=raw.find(value).unwrap();
            let p=features::position(&geometry,start);
            Evidence{kind,value:value.to_owned(),start,end:start+value.len(),
                line:p.line,paragraph:p.paragraph,reason:"test",recipient:None,item_id:None}
        };
        let events=vec![make("product","가"),make("product","나"),
            make("quantity","2"),make("quantity","3")];
        let hit=|evidence:usize|ProductHit{source_condition:None,source_input:None,evidence,source_start:events[evidence].start,line:events[evidence].line,
            raw:raw.to_owned(),decision:Value::Null,identity_candidates:Arc::default(),quantity_roles:vec![],quantities:vec![],scope:ItemScope::Individual,each:false};
        let hits=vec![hit(0),hit(1)];
        for profile in weights::EXPERIMENTS{
            let mut scores=HashMap::new();
            let base=plan_item_quantities(&hits,&events,1,&[Some(0),Some(0)],
                &[None,None,Some(0),Some(0)],&mut None,&geometry,None,profile,&mut scores);
            assert_eq!(base.quantity_links,vec![vec![Some(2),Some(3)]]);
            // The quantity and item can individually retain valid
            // recipient proposals yet no longer reach each other.
            let broken=plan_item_quantities(&hits,&events,2,&[Some(0),Some(1)],
                &[None,None,Some(0),Some(0)],&mut None,&geometry,None,profile,&mut scores);
            let independent=independent_quantity_pairs(&hits,&events,&geometry,None,profile,&mut scores);
            assert_eq!(independent,HashSet::from([(0,2),(1,3)]));
            assert!(!split_preserves_item_quantities(&base,&broken,&[vec![0,1]],&[0],&hits,
                |h,q|independent.contains(&(h,q))));
            // A genuine split carries the original pairs with it.
            let supported=plan_item_quantities(&hits,&events,2,&[Some(0),Some(1)],
                &[None,None,Some(0),Some(1)],&mut None,&geometry,None,profile,&mut scores);
            assert_eq!(supported.quantity_links,vec![vec![Some(2)],vec![Some(3)]]);
            assert!(split_preserves_item_quantities(&base,&supported,&[vec![0,1]],&[0],&hits,
                |h,q|independent.contains(&(h,q))));
            assert!(!split_preserves_item_quantities(&base,&supported,&[vec![0]],&[],&hits,
                |h,q|independent.contains(&(h,q))));
        }
    }
    #[test]
    fn composition_split_reconsiders_only_unsupported_parent_owner_links(){
        let raw="가\n709\n\n연락처\n\n나\nGT-1\n\n다";
        let geometry=SourceGeometry::new(raw);
        let make=|kind:&'static str,value:&str|{
            let start=raw.find(value).unwrap();
            let p=features::position(&geometry,start);
            Evidence{kind,value:value.to_owned(),start,end:start+value.len(),
                line:p.line,paragraph:p.paragraph,reason:"test",recipient:None,item_id:None}
        };
        let events=vec![make("name","가"),make("product","709"),
            make("phone","연락처"),make("address","나"),make("product","GT-1"),
            make("name","다")];
        let base=[0,5];let split=[0,3,5];
        let cycles=vec![None;events.len()];
        let check=|evidence,owner,next,explicit,independent|
            split_preserves_owner_link(owner,next,0,0,1,&base,&split,explicit,independent,||
                local_delivery_owner(&split,&events,evidence,&cycles,None)
                    .is_some_and(|o|o==0||o==1));
        // A context-only link has no unique paragraph or repeated
        // relationship after adding the competing anchor.
        assert!(check(2,0,None,false,false));
        // A unique local product relation cannot silently disappear.
        assert!(!check(1,0,None,false,false));
        assert!(!check(4,0,None,false,false));
        // An explicit link remains with the original record.
        assert!(!check(2,0,None,true,false));
        assert!(!check(2,0,Some(1),true,true));
        assert!(check(2,0,Some(0),true,false));
        // Reassignment requires independent child support.
        assert!(check(4,0,Some(1),false,true));
        assert!(!check(4,0,Some(1),false,false));
        assert!(!check(2,0,Some(2),false,true));
        // An unrelated composition is outside the split scope.
        assert!(!check(2,1,None,false,false));
        assert!(!check(2,1,Some(1),false,true));
        assert!(check(2,1,Some(2),false,false));
    }
    #[test]
    fn composition_split_preserves_independently_supported_quantity_pairs(){
        // The written quantity belongs to the second product's block.
        // A partition that leaves it with the first item cannot invent
        // an independent pair just because only one candidate remains.
        let raw="가\n\n나\n3";
        let geometry=SourceGeometry::new(raw);
        let make=|kind:&'static str,value:&str|{
            let start=raw.find(value).unwrap();
            let p=features::position(&geometry,start);
            Evidence{kind,value:value.to_owned(),start,end:start+value.len(),
                line:p.line,paragraph:p.paragraph,reason:"test",recipient:None,item_id:None}
        };
        let events=vec![make("product","가"),make("product","나"),make("quantity","3")];
        let hit=|evidence:usize|ProductHit{source_condition:None,source_input:None,evidence,source_start:events[evidence].start,
            line:events[evidence].line,raw:raw.to_owned(),decision:Value::Null,identity_candidates:Arc::default(),quantity_roles:vec![],
            quantities:vec![],scope:ItemScope::Individual,each:false};
        let hits=vec![hit(0),hit(1)];
        for profile in weights::EXPERIMENTS{
            let mut scores=HashMap::new();
            let base=plan_item_quantities(&hits,&events,2,&[Some(0),Some(1)],
                &[None,None,Some(0)],&mut None,&geometry,None,profile,&mut scores);
            assert_eq!(base.quantity_links,vec![vec![None],vec![None]]);
            let split=plan_item_quantities(&hits,&events,3,&[Some(0),Some(1)],
                &[None,None,None],&mut None,&geometry,None,profile,&mut scores);
            let independent=independent_quantity_pairs(&hits,&events,&geometry,None,profile,&mut scores);
            assert_eq!(independent,HashSet::from([(1,2)]));
            assert!(split_preserves_item_quantities(&base,&split,&[vec![0,2],vec![1]],
                &[0],&hits,|h,q|independent.contains(&(h,q))));
            let established=plan_item_quantities(&hits,&events,2,&[Some(0),Some(1)],
                &[None,None,Some(1)],&mut None,&geometry,None,profile,&mut scores);
            assert_eq!(established.quantity_links,vec![vec![None],vec![Some(2)]]);
            // A real independent relationship cannot be silently removed.
            assert!(!split_preserves_item_quantities(&established,&split,&[vec![0],vec![1,2]],
                &[1],&hits,|h,q|independent.contains(&(h,q))));
            // Direct non-common quantity links remain hard evidence.
            let mut direct=hits.clone();
            direct[1].quantities.push(2);
            assert!(!split_preserves_item_quantities(&established,&split,&[vec![0],vec![1,2]],
                &[1],&direct,|_,_|false));
        }
    }
    #[test]
    fn assignment_graph_rejects_invalid_source_and_owner(){
        let mut event=Evidence{kind:"quantity",value:"1".into(),start:0,end:1,line:0,
            paragraph:0,reason:"test",recipient:Some(0),item_id:Some("missing".into())};
        let recipients=vec![json!({"items":[{"id":"present"}]})];
        assert!(validate_assignment_graph("1",&[event.clone()],&recipients).is_err());
        event.item_id=Some("present".into());
        assert!(validate_assignment_graph("1",&[event.clone()],&recipients).is_ok());
        event.end=2;
        assert!(validate_assignment_graph("1",&[event],&recipients).is_err());
    }
    #[test]
    fn distinct_delivery_cycles_do_not_fall_back_to_paragraph(){
        let raw="가\n나\n다";
        let geometry=SourceGeometry::new(raw);
        let events=raw.char_indices().filter(|(_,ch)|*ch!='\n').map(|(start,ch)|{
            let p=features::position(&geometry,start);
            Evidence{kind:"address",value:ch.to_string(),start,end:start+ch.len_utf8(),
                line:p.line,paragraph:p.paragraph,reason:"test",recipient:None,item_id:None}
        }).collect::<Vec<_>>();
        let cycles=vec![Some(0),Some(1),Some(1)];
        assert!(!same_delivery_block(&cycles,&events,0,2,None));
        assert!(same_delivery_block(&cycles,&events,1,2,None));
        assert_eq!(local_delivery_owner(&[0,1],&events,2,&cycles,None),Some(1));
        assert_eq!(local_delivery_owner(&[0],&events,2,&cycles,None),None);
        assert_eq!(local_delivery_owner(&[0,1],&events,2,&[None;3],None),None);
        assert_eq!(local_delivery_owner(&[0],&events,2,&[None;3],None),Some(0));
    }
    #[test]
    fn indexed_source_gap_matches_direct_line_scan(){
        for raw in ["", "한 줄", "\n\n가\n \n\n나\n\t\n다\n",
            "가\r\n\r\n \r\n나\r다\r\r끝", " \t\n\n\n"]{
            let geometry=SourceGeometry::new(raw);
            for earlier in 0..geometry.lines.len(){
                for later in 0..geometry.lines.len(){
                    assert_eq!(geometry.gap(earlier,later),
                        intervening_lines(&geometry.lines,earlier,later));
                }
            }
        }
    }
    #[test]
    fn address_format_is_not_directory_validation(){
        assert_eq!(address_format("서울특별시 마포구 월드컵로 20"),"ROAD");
        assert_eq!(address_format("경기도 가상읍 20"),"LOT");
        assert_eq!(address_completeness("가상로 20 #","ROAD"),"INCOMPLETE");
        assert_eq!(address_completeness("가상 주소","UNKNOWN"),"INCOMPLETE");
    }
    #[test]
    fn shared_features_are_frozen_for_pattern_learning(){
        let state=state();
        let raw="수취인: 김가상\n서울특별시 마포구 월드컵로 20\nGT-1 2개";
        let first=analyze(raw,&state,None).unwrap();
        let structure=&first["documentStructure"];
        assert_eq!(structure["schemaVersion"],2);
        assert!(structure["pattern"]["roles"].as_array().is_some_and(|v|!v.is_empty()));
        let order=json!({"id":"pattern-order","learningActive":true,"confirmedAt":"2026-01-01T00:00:00Z",
            "recognitionAuditEvents":[],"confirmationSnapshot":{"raw":raw,"at":"2026-01-01T00:00:00Z",
                "recipients":first["recipients"],"recognitionBaseline":{"schemaVersion":1,
                    "auditEventIds":[],"initialAnalysis":first}}});
        let report=learning_context::summarize_confirmation(&order).unwrap();
        let facts=report["fieldContextStatistics"].as_array().unwrap();
        assert!(!facts.is_empty());
        for fact in facts{
            let key:Value=serde_json::from_str(fact["key"].as_str().unwrap()).unwrap();
            assert_eq!(key["pattern"],structure["pattern"]);
            assert_eq!(fact["counts"]["independentOrders"],1);
        }
    }
    #[test]
    fn explicit_mixed_zone_partition_changes_actual_selection(){
        let state=state();
        let raw="송하인: 가상상사 010-1111-2222; 수취인: 김가상 010-2345-6789; 공통: GT-1 2개씩\n서울특별시 마포구 월드컵로 20";
        let geometry=SourceGeometry::new(raw);
        let mut search=ProductSearch::new(&state,"");
        let document=collect_document(&geometry,&phone_regex(),&recipient_label(),&mut search);
        assert!(document.partitions[0].len()>1);
        assert!(search.probes.values().all(|p|p.evaluated.is_none()));
        let selected=document.selected_rows(&search);
        assert_eq!(selected.iter().map(|r|r.zone).collect::<Vec<_>>(),
            vec![SourceZone::Sender,SourceZone::Recipient,SourceZone::Common,SourceZone::Unspecified]);
        let out=analyze(raw,&state,None).unwrap();
        assert_eq!(out["recipients"].as_array().unwrap().len(),1);
        assert_eq!(out["recipients"][0]["name"],"김가상");
        assert_eq!(out["recipients"][0]["mobile"],"010-2345-6789");
        assert_eq!(out["recipients"][0]["items"][0]["productId"],"pgt");
        assert_eq!(out["recipients"][0]["items"][0]["quantity"],2);
        assert_eq!(out["recipients"][0]["address"],"서울특별시 마포구 월드컵로 20");
        assert!(!out["candidates"].as_array().unwrap().iter().any(|c|c["text"]=="010-1111-2222"));
    }
    #[test]
    fn explicit_recipient_boundaries_without_semicolon_reach_output(){
        let state=state();
        let raw="수취인: 김가상 010-1234-5678 수취인: 이가상 010-2345-6789";
        let out=analyze(raw,&state,None).unwrap();
        let rows=out["recipients"].as_array().unwrap();
        assert_eq!(rows.len(),2);
        assert_eq!(rows[0]["name"],"김가상");
        assert_eq!(rows[1]["name"],"이가상");
        assert_eq!(rows[0]["mobile"],"010-1234-5678");
        assert_eq!(rows[1]["mobile"],"010-2345-6789");
    }
    #[test]
    fn inline_address_keeps_alias_product_prefix(){
        let mut state=state();
        state["aliases"]=json!([{"id":"test-alias","text":"XALIAS","productId":"pgt"}]);
        let raw="수취인: 김가상\nXALIAS 2개 서울특별시 마포구 월드컵로 20";
        let out=analyze(raw,&state,None).unwrap();
        let row=&out["recipients"][0];
        assert_eq!(row["address"],"서울특별시 마포구 월드컵로 20");
        assert_eq!(row["items"][0]["productId"],"pgt");
        assert_eq!(row["items"][0]["quantity"],2);
    }
    #[test]
    fn declared_quantity_column_is_independent_of_model_position(){
        let row="EA | 2 | GT-1 | 3000 | 김가상";
        let bars=row.match_indices('|').map(|(i,_)|i).collect::<Vec<_>>();
        let quantities=ts_semantics::table_quantities(row);
        let start=row.find("GT-1").unwrap();
        let spans=[(start,start+"GT-1".len())];
        let (declared,competing)=select_table_quantity_candidates(&quantities,&bars,Some(1),&spans);
        assert_eq!(declared.iter().map(|q|q.value).collect::<Vec<_>>(),vec![2]);
        assert!(competing.is_empty());
        let (later,_)=select_table_quantity_candidates(&quantities,&bars,Some(3),&spans);
        assert_eq!(later.iter().map(|q|q.value).collect::<Vec<_>>(),vec![3000]);
        let (headerless,_)=select_table_quantity_candidates(&quantities,&bars,None,&spans);
        assert_eq!(headerless.iter().map(|q|q.value).collect::<Vec<_>>(),vec![3000]);
        let row="GT-1 | 2 | 709 | 3";
        let bars=row.match_indices('|').map(|(i,_)|i).collect::<Vec<_>>();
        let (accepted,competing)=select_table_quantity_candidates(&ts_semantics::table_quantities(row),
            &bars,None,&[(0,4),(11,14)]);
        assert_eq!(accepted.iter().map(|q|q.value).collect::<Vec<_>>(),vec![3]);
        assert_eq!(competing.iter().map(|q|q.value).collect::<Vec<_>>(),vec![2,709]);
    }
    #[test]
    fn product_identity_competes_with_existing_source_role_before_projection(){
        let raw="GT-1 709";
        let state=state();
        let mut search=ProductSearch::new(&state,"");
        search.prepare(raw);
        let mut fields=FieldTypeSelection::default();
        fields.unresolved.push(FieldTypeCandidate{kind:"name",span:(0,4),
            priority:3,score:0,structural:false});
        let original=&search.probes[raw].hypotheses;
        let scoped=model::source_scope(raw,original,&state,|kind,span|fields.permits(kind,span))
            .unwrap().unwrap();
        for profile in weights::EXPERIMENTS{
            let result=evaluate_product_probe(raw,&scoped,false,profile);
            assert_eq!(result["productId"],"p709");
            assert_eq!(result["evidence"]["start"],5);
            assert_eq!(result["evidence"]["end"],8);
        }
        // The original document pool continues to retain the excluded
        // occurrence for review; no SKU fallback consumes its characters.
        let mut seen=false;
        model::visit_occurrences(original,|_,pid,_,_|seen|=pid=="pgt");
        assert!(seen);
    }
    #[test]
    fn declared_order_count_protects_its_own_relationship_not_a_candidate_winner(){
        let raw="GT-1 2개 수량: 3개";
        let geometry=SourceGeometry::new(raw);
        let make=|kind:&'static str,value:&str,text:&str|{
            let start=raw.find(text).unwrap();
            Evidence{kind,value:value.to_owned(),start,end:start+text.len(),line:0,paragraph:0,
                reason:"test",recipient:None,item_id:None}
        };
        let events=vec![make("product","GT-1","GT-1"),make("quantity","2","2개"),make("quantity","3","3개")];
        let qs=quantity::extract(raw);
        assert!(!declared_order_quantity(raw,&qs[0]));
        assert!(declared_order_quantity(raw,&qs[1]));
        let mut hit=ProductHit{source_condition:None,source_input:None,evidence:0,source_start:0,line:0,raw:raw.into(),
            decision:Value::Null,identity_candidates:Arc::default(),quantities:vec![1,2],
            quantity_roles:vec![QuantityRoleAlternatives{source:1,order:vec![0],
                configuration:vec![1],declared_order:false},
                QuantityRoleAlternatives{source:2,order:vec![0,1],configuration:vec![],declared_order:true}],
            scope:ItemScope::Individual,each:false};
        for profile in weights::EXPERIMENTS{
            let claims=direct_quantity_claims(std::slice::from_ref(&hit),events.len());
            assert_eq!(claims[1],1);
            assert_eq!(evaluate_quantity_relationships(std::slice::from_ref(&hit),&[0],&events,&claims,&DocumentRelationEvaluation::quantity_claims(std::slice::from_ref(&hit),&events).0,
                &[],0,&mut None,&geometry,None,profile,&mut HashMap::new()),vec![Some(2)]);
        }
        // Mere uniqueness or a larger count is not independent proof.
        hit.quantity_roles[1].declared_order=false;
        let claims=direct_quantity_claims(std::slice::from_ref(&hit),events.len());
        assert_eq!(evaluate_quantity_relationships(std::slice::from_ref(&hit),&[0],&events,&claims,&DocumentRelationEvaluation::quantity_claims(std::slice::from_ref(&hit),&events).0,
            &[],0,&mut None,&geometry,None,weights::BASELINE,&mut HashMap::new()),vec![None]);
        // Two independently declared order interpretations still compete.
        hit.quantity_roles[1].declared_order=true;
        hit.quantity_roles[0].declared_order=true;
        assert_eq!(evaluate_quantity_relationships(std::slice::from_ref(&hit),&[0],&events,&claims,&DocumentRelationEvaluation::quantity_claims(std::slice::from_ref(&hit),&events).0,
            &[],0,&mut None,&geometry,None,weights::BASELINE,&mut HashMap::new()),vec![None]);
    }
    #[test]
    fn disputed_item_counts_do_not_clear_an_independent_direct_count(){
        let raw="GT-1 709 2개\nGT-1 709 3개\n709 4개";
        let geometry=SourceGeometry::new(raw);
        let mut events=Vec::new();
        for (i,line) in raw.lines().enumerate(){
            let start=raw.lines().take(i).map(|l|l.len()+1).sum::<usize>();
            let end=line.find(' ').unwrap();
            let at=line.rfind(' ').unwrap()+1;
            for (kind,a,b,value) in [("product",0,end,line[..end].to_owned()),
                ("quantity",at,line.len(),(i+2).to_string())]{
                events.push(Evidence{kind,value,start:start+a,end:start+b,line:i,paragraph:0,
                    reason:"test",recipient:None,item_id:None});
            }
        }
        let hits=(0..3).map(|i|{
            let e=&events[i*2];
            ProductHit{source_condition:None,source_input:None,evidence:i*2,source_start:e.start,line:i,raw:e.value.clone(),
                decision:Value::Null,identity_candidates:Arc::default(),
                quantity_roles:if i<2{vec![QuantityRoleAlternatives{source:i*2+1,order:vec![0],
                    configuration:vec![1],declared_order:false}]}else{vec![]},
                quantities:vec![i*2+1],scope:ItemScope::Individual,each:false}
        }).collect::<Vec<_>>();
        let claims=direct_quantity_claims(&hits,events.len());
        for profile in weights::EXPERIMENTS{
            let links=evaluate_quantity_relationships(&hits,&[0,1,2],&events,&claims,&DocumentRelationEvaluation::quantity_claims(&hits,&events).0,&[],0,
                &mut None,&geometry,None,profile,&mut HashMap::new());
            assert_eq!(links,vec![None,None,Some(5)]);
        }
    }
    #[test]
    fn contested_count_does_not_erase_independent_repeated_relations_in_same_paragraph(){
        let raw="가 2개\n나\n3개\n다\n4개";
        let geometry=SourceGeometry::new(raw);
        let make=|kind:&'static str,value:&str,text:&str|{
            let start=raw.find(text).unwrap();
            let pos=features::position(&geometry,start);
            Evidence{kind,value:value.to_owned(),start,end:start+text.len(),line:pos.line,
                paragraph:pos.paragraph,reason:"test",recipient:None,item_id:None}
        };
        let events=vec![make("product","가","가"),make("quantity","2","2개"),
            make("product","나","나"),make("quantity","3","3개"),make("product","다","다"),
            make("quantity","4","4개")];
        let hits=[0usize,2,4].into_iter().map(|evidence|ProductHit{source_condition:None,source_input:None,
            evidence,source_start:events[evidence].start,line:events[evidence].line,
            raw:events[evidence].value.clone(),decision:Value::Null,identity_candidates:Arc::default(),
            quantity_roles:if evidence==0{vec![QuantityRoleAlternatives{source:1,
                order:vec![0],configuration:vec![1],declared_order:false}]}else{vec![]},
            quantities:if evidence==0{vec![1]}else{vec![]},scope:ItemScope::Individual,each:false
        }).collect::<Vec<_>>();
        let claims=direct_quantity_claims(&hits,events.len());
        for profile in weights::EXPERIMENTS{
            assert_eq!(evaluate_quantity_relationships(&hits,&[0,1,2],&events,&claims,&DocumentRelationEvaluation::quantity_claims(&hits,&events).0,&[3,5],0,
                &mut None,&geometry,None,profile,&mut HashMap::new()),vec![None,Some(3),Some(5)]);
        }
    }
    #[test]
    fn independent_detached_count_survives_multiple_disputed_items(){
        let raw="GT-1 709 2개\nGT-1 709 3개\n\n709\n4개";
        let geometry=SourceGeometry::new(raw);
        let mut events=Vec::new();
        for (line_no,line) in geometry.lines.iter().enumerate(){
            if line.text.trim().is_empty(){continue;}
            let end=line.text.find(' ').unwrap_or(line.text.len());
            if line.text.starts_with("4개"){
                events.push(Evidence{kind:"quantity",value:"4".into(),start:line.start,
                    end:line.start+line.text.len(),line:line_no,paragraph:line.paragraph,
                    reason:"test",recipient:None,item_id:None});
                continue;
            }
            events.push(Evidence{kind:"product",value:line.text[..end].into(),start:line.start,
                end:line.start+end,line:line_no,paragraph:line.paragraph,
                reason:"test",recipient:None,item_id:None});
            if let Some(at)=line.text.rfind(' '){
                events.push(Evidence{kind:"quantity",value:if line_no==0{"2".into()}else{"3".into()},
                    start:line.start+at+1,end:line.start+line.text.len(),line:line_no,
                    paragraph:line.paragraph,reason:"test",recipient:None,item_id:None});
            }
        }
        let hits=[0usize,2,4].into_iter().enumerate().map(|(i,evidence)|{
            let e=&events[evidence];
            ProductHit{source_condition:None,source_input:None,evidence,source_start:e.start,line:e.line,raw:e.value.clone(),
                decision:Value::Null,identity_candidates:Arc::default(),
                quantity_roles:if i<2{vec![QuantityRoleAlternatives{source:evidence+1,order:vec![0],
                    configuration:vec![1],declared_order:false}]}else{vec![]},
                quantities:if i<2{vec![evidence+1]}else{vec![]},scope:ItemScope::Individual,each:false}
        }).collect::<Vec<_>>();
        let claims=direct_quantity_claims(&hits,events.len());
        for profile in weights::EXPERIMENTS{
            let links=evaluate_quantity_relationships(&hits,&[0,1,2],&events,&claims,&DocumentRelationEvaluation::quantity_claims(&hits,&events).0,&[5],0,
                &mut None,&geometry,None,profile,&mut HashMap::new());
            assert_eq!(links,vec![None,None,Some(5)]);
        }
    }
    #[test]
    fn quantity_candidate_cannot_mask_its_competing_catalog_configuration(){
        let raw="GT-1 가방 포함 2개 수량: 3개";
        let mut catalog=state();
        catalog["products"][2]["sellingUnit"]=json!("2개 구성");
        catalog["products"][2]["variants"]=json!([
            {"id":"vblack","color":"Black","option":"가방 포함 2개"},
            {"id":"vwhite","color":"White","option":"가방 포함"}
        ]);
        let pool=model::collect(raw,&catalog,"");
        let qs=quantity::extract(raw);
        let mut fields=FieldTypeSelection::default();
        fields.selected.extend(qs.iter().map(|q|FieldTypeCandidate{
            kind:"quantity",span:(q.start,q.end),priority:2,score:0,structural:false}));
        let scoped=model::source_scope(raw,&pool,&catalog,|kind,span|fields.permits(kind,span))
            .unwrap().unwrap();
        let result=evaluate_product_relations(raw,&scoped,false,weights::BASELINE);
        assert_eq!(result.decision["productId"],"pgt");
        assert!(result.relations.iter().any(|c|c.variant_id.as_deref()==Some("vblack")&&
            c.configuration.iter().any(|&(a,b)|a<=qs[0].start&&qs[0].end<=b)));
        assert!(result.relations.iter().any(|c|c.variant_id.as_deref()==Some("vwhite")&&c.configuration.is_empty()));
        assert!(!result.relations.iter().any(|c|c.configuration.iter().any(|&(a,b)|
            a<qs[1].end&&qs[1].start<b)));
        // A genuinely competing delivery field still excludes that
        // configuration occurrence. No role-specific textual bypass.
        let at=raw.find("가방").unwrap();
        fields.selected.push(FieldTypeCandidate{kind:"note",span:(at,qs[0].end),
            priority:3,score:0,structural:true});
        let scoped=model::source_scope(raw,&pool,&catalog,|kind,span|fields.permits(kind,span))
            .unwrap().unwrap();
        assert!(evaluate_product_relations(raw,&scoped,false,weights::BASELINE).relations.iter()
            .all(|c|c.configuration.is_empty()));
    }
    // B05 214차 D01-D04: challenge the current passing implementation
    // with synthetic business-level cases, before changing production.
    #[test]
    fn b05_product_cache_reuses_immutable_relation_candidates(){
        let catalog=state();
        let raw="GT-1 2개";
        let mut search=ProductSearch::new(&catalog,"");
        let first=search.evaluation(raw);
        assert_eq!(search.decision(raw),first.decision);
        let next=search.evaluation(raw);
        assert!(Arc::ptr_eq(&first.relations,&next.relations));
        assert_eq!(first.decision,next.decision);
        assert_eq!(first.relations,next.relations);
    }
    #[test]
    fn b05_d01_same_model_recommendations_do_not_decide_configuration_or_count(){
        let mut catalog=state();
        catalog["products"][2]["sellingUnit"]=json!("2개 구성");
        catalog["products"][2]["variants"]=json!([
            {"id":"vgt","color":"Black","option":"가방 포함 2개"}
        ]);
        let other=json!({"id":"pgt-other","code":"GT-1","name":"GT-1 / 기타 스탠드",
            "category":"기타","origin":"FACTORY","active":true,
            "variants":[{"id":"vgt-other","color":"Black","option":"가방 포함"}]});
        catalog["products"].as_array_mut().unwrap().push(other);
        for row in ["GT-1 가방 포함 2개 수량: 3개","GT-1 가방 포함 2개"]{
            let raw=format!("수취인: 김가상\n주소: 서울특별시 마포구 월드컵로 20\n010-1234-5678\n{row}");
            let out=blind_spot_analysis(&raw,&catalog);
            let rows=out["recipients"].as_array().unwrap();
            assert_eq!(rows.len(),1,"D01 recipient");
            let items=rows[0]["items"].as_array().unwrap();
            assert_eq!(items.len(),1,"D01 item");
            let item=&items[0];
            assert!(item["productId"].is_null(),"D01 no independent identity");
            assert!(item["variantId"].is_null(),"D01 no independent variant");
            let ids=item["productCandidates"].as_array().unwrap();
            for id in ["pgt","pgt-other"]{
                assert!(ids.iter().any(|c|c["productId"]==id),"D01 retain both identities");
            }
            let expected=if row.contains("수량:"){Some(3)}else{None};
            assert_eq!(item["quantity"].as_i64(),expected,"D01 quantity");
            assert_eq!(item["quantityConfirmed"],expected.is_some(),"D01 confirmation");
        }
    }
    #[test]
    fn b05_d02_resolved_order_anchor_keeps_independent_adjacent_detached_pair(){
        // The second item's declared count is independently established.
        // The alternative configurational number must not erase the
        // observed product/count pair for the first item. No missing
        // slot is filled from an unused number. Both order directions
        // have already been approved for repeated written relations.
        for raw in [
            "709\n3개\nGT-1 가방 포함 2개 수량: 4개",
            "GT-1 가방 포함 2개 수량: 4개\n709\n3개",
            "GT-1 수량: 4개 가방 포함 2개\n709\n3개",
            "709\n3개\nGT-1 수량: 4개 가방 포함 2개",
            "3개\n709\n수량: 4개 가방 포함 2개 GT-1",
            "가방 포함 2개 수량: 4개 GT-1\n3개\n709",
            "수량: 4개 GT-1 가방 포함 2개\n3개\n709",
        ]{
        let geometry=SourceGeometry::new(raw);
        let make=|kind:&'static str,value:&str,token:&str|{
            let start=raw.find(token).unwrap();
            let pos=features::position(&geometry,start);
            Evidence{kind,value:value.into(),start,end:start+token.len(),
                line:pos.line,paragraph:pos.paragraph,reason:"test",recipient:None,item_id:None}
        };
        let events=vec![make("product","709","709"),make("quantity","3","3개"),
            make("product","GT-1","GT-1"),make("quantity","2","2개"),make("quantity","4","4개")];
        let hits=vec![
            ProductHit{source_condition:None,source_input:None,evidence:0,source_start:events[0].start,line:events[0].line,raw:"709".into(),decision:Value::Null,
                identity_candidates:Arc::default(),quantity_roles:vec![],quantities:vec![],scope:ItemScope::Individual,each:false},
            ProductHit{source_condition:None,source_input:None,evidence:2,source_start:events[2].start,line:events[2].line,raw:geometry.lines[events[2].line].text.into(),
                decision:Value::Null,identity_candidates:Arc::default(),scope:ItemScope::Individual,each:false,
                quantities:vec![3,4],quantity_roles:vec![
                    QuantityRoleAlternatives{source:3,order:vec![0],configuration:vec![1],declared_order:false},
                    QuantityRoleAlternatives{source:4,order:vec![0,1],configuration:vec![],declared_order:true}
                ]}
        ];
        let claims=direct_quantity_claims(&hits,events.len());
        for profile in weights::EXPERIMENTS{
            let mut trace=Some(Vec::new());
            let links=evaluate_quantity_relationships(&hits,&[0,1],&events,&claims,&DocumentRelationEvaluation::quantity_claims(&hits,&events).0,&[1],0,
                &mut trace,&geometry,None,profile,&mut HashMap::new());
            assert_eq!(links[1],Some(4),"D02 declared count: {raw}");
            assert_eq!(links[0],Some(1),"D02 independent detached relationship: {raw}");
        }
        }
    }
    #[test]
    fn b05_d02_unresolved_item_is_a_local_boundary_in_both_directions(){
        for raw in [
            "가\n1개\n나\n2개\n다 3개 6개\n라\n4개\n마\n5개",
            "1개\n가\n2개\n나\n3개 다 6개\n4개\n라\n5개\n마",
        ]{
            let geometry=SourceGeometry::new(raw);
            let make=|kind:&'static str,value:&str,token:&str|{
                let start=raw.find(token).unwrap();
                let pos=features::position(&geometry,start);
                Evidence{kind,value:value.into(),start,end:start+token.len(),
                    line:pos.line,paragraph:pos.paragraph,reason:"test",recipient:None,item_id:None}
            };
            let events=vec![make("product","가","가"),make("quantity","1","1개"),
                make("product","나","나"),make("quantity","2","2개"),
                make("product","다","다"),make("quantity","3","3개"),
                make("quantity","6","6개"),make("product","라","라"),
                make("quantity","4","4개"),make("product","마","마"),
                make("quantity","5","5개")];
            let hits=[0usize,2,4,7,9].into_iter().map(|evidence|ProductHit{source_condition:None,source_input:None,
                evidence,source_start:events[evidence].start,line:events[evidence].line,
                raw:events[evidence].value.clone(),decision:Value::Null,identity_candidates:Arc::default(),
                quantity_roles:if evidence==4{vec![QuantityRoleAlternatives{source:5,
                    order:vec![0],configuration:vec![1],declared_order:false}]}else{vec![]},
                quantities:if evidence==4{vec![5,6]}else{vec![]},scope:ItemScope::Individual,each:false
            }).collect::<Vec<_>>();
            let claims=direct_quantity_claims(&hits,events.len());
            for profile in weights::EXPERIMENTS{
                assert_eq!(evaluate_quantity_relationships(&hits,&[0,1,2,3,4],&events,&claims,&DocumentRelationEvaluation::quantity_claims(&hits,&events).0,
                    &[1,3,8,10],0,&mut None,&geometry,None,profile,&mut HashMap::new()),
                    vec![Some(1),Some(3),None,Some(8),Some(10)],"{raw}");
            }
        }
    }
    #[test]
    fn b05_d02_declared_anchor_preserves_detached_count_in_full_analysis(){
        let mut catalog=state();
        catalog["products"][2]["sellingUnit"]=json!("2개 구성");
        catalog["products"][2]["variants"]=json!([
            {"id":"vblack","color":"Black","option":"가방 포함 2개"},
            {"id":"vwhite","color":"White","option":"가방 포함"}
        ]);
        for body in ["709\n3개\nGT-1 가방 포함 2개 수량: 4개",
            "GT-1 가방 포함 2개 수량: 4개\n709\n3개",
            "GT-1 수량: 4개 가방 포함 2개\n709\n3개",
            "709\n3개\nGT-1 수량: 4개 가방 포함 2개"]{
        let raw=format!("수취인: 김가상\n주소: 서울특별시 마포구 월드컵로 20\n010-1234-5678\n{body}");
        let out=blind_spot_analysis(&raw,&catalog);
        let rows=out["recipients"].as_array().unwrap();
        assert_eq!(rows.len(),1,"D02 delivery");
        let items=rows[0]["items"].as_array().unwrap();
        assert_eq!(items.len(),2,"D02 two independent items");
        for (id,count,source) in [("p709",3,"3개"),("pgt",4,"4개")]{
            let item=items.iter().find(|i|i["productId"]==id).expect("D02 identity");
            assert_eq!(item["quantity"],count,"D02 independent count {id}");
            assert_eq!(item["quantityConfirmed"],true);
            assert!(item["sources"].as_array().unwrap().iter().any(|s|
                s["field"]=="quantity"&&s["text"]==source));
        }
        assert!(out["candidates"].as_array().unwrap().iter().any(|s|
            s["kind"]=="quantity"&&s["text"]=="2개"&&s["recipientId"].is_null()),"{body}");
        }
    }
    #[test]
    fn b05_d02_boundary_competition_does_not_require_confirmed_sku(){
        let mut catalog=state();
        catalog["products"][2]["sellingUnit"]=json!("2개 구성");
        catalog["products"][2]["variants"]=json!([
            {"id":"vblack","color":"Black","option":"가방 포함 2개"},
            {"id":"vwhite","color":"White","option":"가방 포함"}
        ]);
        catalog["products"].as_array_mut().unwrap().push(json!({
            "id":"pgt-other","code":"GT-1","name":"GT-1 / 기타 스탠드",
            "category":"기타","origin":"FACTORY","active":true,
            "variants":[{"id":"vgt-other","color":"Black","option":"가방 포함"}]
        }));
        for body in ["GT-1 수량: 4개 가방 포함 2개\n709\n3개",
            "709\n3개\nGT-1 수량: 4개 가방 포함 2개"]{
            let raw=format!("수취인: 김가상\n주소: 서울특별시 마포구 월드컵로 20\n010-1234-5678\n{body}");
            let out=blind_spot_analysis(&raw,&catalog);
            let rows=out["recipients"].as_array().unwrap();
            assert_eq!(rows.len(),1);
            let items=rows[0]["items"].as_array().unwrap();
            assert_eq!(items.len(),2,"unresolved identity must not split its option");
            let gt=items.iter().find(|i|i["productId"].is_null()).expect("unresolved GT-1");
            assert_eq!(gt["quantity"],4);
            assert_eq!(gt["quantityConfirmed"],true);
            let candidates=gt["productCandidates"].as_array().unwrap();
            for id in ["pgt","pgt-other"]{
                assert!(candidates.iter().any(|c|c["productId"]==id));
            }
            let other=items.iter().find(|i|i["productId"]=="p709").expect("independent item");
            assert_eq!(other["quantity"],3);
            assert_eq!(other["quantityConfirmed"],true);
            assert!(out["candidates"].as_array().unwrap().iter().any(|c|
                c["kind"]=="quantity"&&c["text"]=="2개"&&c["recipientId"].is_null()));
        }
    }
    #[test]
    fn b05_d02_boundary_relation_competition_preserves_independent_identity_and_count(){
        use model::IdentityRelationStatus;
        let candidate=|id:&str,span,configuration:Vec<(usize,usize)>|model::ProductRelationCandidate{
            product_id:id.to_owned(),variant_id:None,span,
            configuration:configuration.into(),relation_status:IdentityRelationStatus::IndependentLiteral,
        };
        let item=|product,order_quantity,source_start,candidates:Vec<model::ProductRelationCandidate>|
            BoundaryItemRelation{product,order_quantity,source_start,candidates:candidates.into()};
        let shared=||item((0,4),(10,12),0,vec![candidate("pgt",(0,4),vec![(13,26)])]);
        let extra=|candidates|item((13,26),(24,26),13,candidates);
        let independent=||item((27,30),(31,33),27,vec![candidate("p709",(0,3),vec![])]);
        let mut base=RecordItemRelations::default();
        base.by_line.insert(0,vec![shared(),independent()]);
        let mut split=RecordItemRelations::default();
        split.by_line.insert(0,vec![shared(),extra(vec![]),independent()]);
        assert_eq!(base.explained_items(&split,0),
            [((13,26),(24,26))].into_iter().collect::<BTreeSet<_>>());
        assert!(split.explained_items(&base,0).is_empty());
        // Registration of a separate identity creates a genuine
        // competitor, not an unknown option fragment to discard.
        split.by_line.insert(0,vec![shared(),extra(vec![
            candidate("bag",(0,4),vec![])]),independent()]);
        assert!(base.explained_items(&split,0).is_empty());
        // The other view must retain the same independent order
        // relation of the product supplying the configuration.
        split.by_line.insert(0,vec![extra(vec![]),independent()]);
        assert!(base.explained_items(&split,0).is_empty());
    }
    #[test]
    fn b05_d02_configuration_layouts_preserve_both_identity_specific_neighbours(){
        let mut catalog=state();
        catalog["products"][2]["sellingUnit"]=json!("2개 구성");
        catalog["products"][2]["variants"]=json!([
            {"id":"vblack","color":"Black","option":"가방 포함 2개"}
        ]);
        for (raw,expected) in [("GT-1 4개 가방 포함 2개 709 3개",1),
            ("GT-1 4개 가방 포함 2개 GT-1 3개",2)]{
            let geometry=SourceGeometry::new(raw);
            let mut search=ProductSearch::new(&catalog,"");
            let doc=collect_document(&geometry,&phone_regex(),&recipient_label(),&mut search);
            let layouts=doc.partitions[0].iter().filter(|p|p.configuration_layout)
                .map(|p|p.rows.iter().map(|&i|doc.rows[i].line.text).collect::<Vec<_>>())
                .collect::<Vec<_>>();
            assert_eq!(layouts.len(),expected);
            assert!(layouts.iter().any(|p|p[0]=="GT-1 4개 가방 포함 2개"));
            if expected==2{
                assert!(layouts.iter().any(|p|p[1]=="가방 포함 2개 GT-1 3개"));
            }
        }
    }
    #[test]
    fn b05_d02_ambiguous_configuration_keeps_common_independent_orders(){
        for repeated in [true,false]{
            let mut catalog=state();
            let options=json!([
                {"id":"vblack","color":"Black","option":"가방 포함 2개"},
                {"id":"vwhite","color":"White","option":"가방 포함"}
            ]);
            catalog["products"][2]["sellingUnit"]=json!("2개 구성");
            catalog["products"][2]["variants"]=options.clone();
            if !repeated{
                catalog["products"][0]["sellingUnit"]=json!("2개 구성");
                catalog["products"][0]["variants"]=options.clone();
            }
            let second=if repeated{"GT-1"}else{"709"};
            let second_id=if repeated{"pgt"}else{"p709"};
            for (first_count,last_count) in [(4,3),(3,4)]{
                let raw=format!("수취인: 김가상\n주소: 서울특별시 마포구 월드컵로 20\n010-1234-5678\nGT-1 수량: {first_count}개 가방 포함 2개 {second} 수량: {last_count}개");
                let out=blind_spot_analysis(&raw,&catalog);
                let rows=out["recipients"].as_array().unwrap();
                assert_eq!(rows.len(),1,"one independently established delivery");
                let row=&rows[0];
                assert_eq!(row["name"],"김가상");
                assert_eq!(row["address"],"서울특별시 마포구 월드컵로 20");
                assert_eq!(row["mobile"],"010-1234-5678");
                let items=row["items"].as_array().unwrap();
                assert_eq!(items.len(),2,"only independent written item occurrences");
                for (id,count) in [("pgt",first_count),(second_id,last_count)]{
                    let item=items.iter().find(|i|i["productId"]==id&&i["quantity"]==count)
                        .expect("common independent item/count");
                    assert_eq!(item["quantityConfirmed"],true);
                    assert!(item["variantId"].is_null(),"unresolved option must not choose variant");
                    assert!(item["sources"].as_array().unwrap().iter().any(|s|
                        s["field"]=="quantity"&&s["text"]==format!("{count}개")));
                }
                assert!(out["candidates"].as_array().unwrap().iter().any(|c|
                    c["kind"]=="quantity"&&c["text"]=="2개"&&c["recipientId"].is_null()));
                assert!(out["decisionTrace"]["entries"].as_array().unwrap().iter().any(|e|
                    e["kind"]=="recordCompositionCommonRelations"&&e["preservesCommonRelations"]==true));
            }
        }
    }
    #[test]
    fn b05_d02_registered_configuration_role_competes_without_count_threshold(){
        for registered in [false,true]{
            let mut catalog=state();
            catalog["products"][2]["sellingUnit"]=json!("2개 구성");
            catalog["products"][2]["variants"]=json!([
                {"id":"vblack","color":"Black","option":"가방 포함 2개"},
                {"id":"vwhite","color":"White","option":"가방 포함"}
            ]);
            if registered{catalog["products"].as_array_mut().unwrap().push(json!({
                "id":"pbag","code":"가방 포함","name":"가방 포함","category":"가방",
                "origin":"FACTORY","active":true,"variants":[{"id":"vbag","color":"Black"}]
            }));}
            for (case_index,(body,independent,extra)) in [
                ("GT-1 수량: 4개 가방 포함 2개",false,false),
                ("GT-1 수량: 4개 가방 포함 2개 709 3개",false,true),
                ("GT-1 수량: 4개 / 가방 포함 2개",true,false),
                ("GT-1 수량: 4개\n가방 포함 2개",true,false),
                ("GT-1 수량: 4개 가방 포함 수량: 2개",true,false)
            ].into_iter().enumerate(){
                if independent&&!registered{continue;}
                let raw=format!("수취인: 김가상\n주소: 서울특별시 마포구 월드컵로 20\n010-1234-5678\n{body}");
                let out=blind_spot_analysis(&raw,&catalog);
                let rows=out["recipients"].as_array().unwrap();
                if rows.len()!=1{
                    println!("SYNTHETIC_RECIPIENT_DIAGNOSTIC choice=21701,{},{},{}",
                        u8::from(registered),case_index,rows.len());
                    boundary_test_diagnostics(&out);
                }
                assert_eq!(rows.len(),1,"one delivery");
                assert_eq!(rows[0]["name"],"김가상");
                assert_eq!(rows[0]["address"],"서울특별시 마포구 월드컵로 20");
                assert_eq!(rows[0]["mobile"],"010-1234-5678");
                let items=rows[0]["items"].as_array().unwrap();
                if items.len()!=1+usize::from(independent||extra){
                    println!("SYNTHETIC_RECIPIENT_DIAGNOSTIC order_count={},{},{},{}",
                        u8::from(registered),u8::from(independent),u8::from(extra),items.len());
                    boundary_test_diagnostics(&out);
                }
                assert_eq!(items.len(),1+usize::from(independent||extra),"independent orders only: {body}");
                let gt=items.iter().find(|i|i["productId"]=="pgt").expect("GT identity");
                assert_eq!(gt["quantity"],4);assert_eq!(gt["quantityConfirmed"],true);
                if independent{
                    let bag=items.iter().find(|i|i["productId"]=="pbag").expect("independent registered bag");
                    assert_eq!(bag["quantity"],2);assert_eq!(bag["quantityConfirmed"],true);
                }else{
                    assert!(out["candidates"].as_array().unwrap().iter().any(|c|
                        c["kind"]=="quantity"&&c["text"]=="2개"&&c["recipientId"].is_null()));
                    if extra{
                        let other=items.iter().find(|i|i["productId"]=="p709").expect("independent sibling");
                        assert_eq!(other["quantity"],3);assert_eq!(other["quantityConfirmed"],true);
                    }
                }
            }
        }
    }
    #[test]
    fn b05_d02_configuration_layout_preserves_independent_same_line_item(){
        let mut catalog=state();
        catalog["products"][2]["sellingUnit"]=json!("2개 구성");
        catalog["products"][2]["variants"]=json!([
            {"id":"vblack","color":"Black","option":"가방 포함 2개"},
            {"id":"vwhite","color":"White","option":"가방 포함"}
        ]);
        for body in ["GT-1 수량: 4개 가방 포함 2개 709 3개",
            "GT-1 수량: 4개 가방 포함 2개 미등록 3개"]{
            let raw=format!("수취인: 김가상\n주소: 서울특별시 마포구 월드컵로 20\n010-1234-5678\n{body}");
            let out=blind_spot_analysis(&raw,&catalog);
            let rows=out["recipients"].as_array().unwrap();
            assert_eq!(rows.len(),1);
            let items=rows[0]["items"].as_array().unwrap();
            assert_eq!(items.len(),2,"independent item must survive configuration competition");
            let gt=items.iter().find(|i|i["productId"]=="pgt").expect("GT identity");
            assert_eq!(gt["quantity"],4);
            assert_eq!(gt["quantityConfirmed"],true);
            let other=items.iter().find(|i|i["productId"]!="pgt").expect("independent item");
            if body.contains("709"){assert_eq!(other["productId"],"p709");}
            else{
                assert!(other["productId"].is_null());
                let sources=other["sources"].as_array().unwrap();
                let product=sources.iter().find(|s|s["field"]=="product").unwrap();
                let quantity=sources.iter().find(|s|s["field"]=="quantity").unwrap();
                assert_eq!(product["text"],"미등록");
                assert_eq!(quantity["text"],"3개");
                assert!(product["end"].as_u64().unwrap()<=quantity["start"].as_u64().unwrap());
            }
            assert_eq!(other["quantity"],3);
            assert_eq!(other["quantityConfirmed"],true);
            assert!(out["candidates"].as_array().unwrap().iter().any(|c|
                c["kind"]=="quantity"&&c["text"]=="2개"&&c["recipientId"].is_null()));
        }
    }
    #[test]
    fn b05_d03_unlabelled_count_after_repeated_identity_has_independent_source(){
        let mut catalog=state();
        catalog["aliases"]=json!([{"id":"same-sku-alias","text":"가상스탠드","productId":"pgt"}]);
        for row in ["가상스탠드 GT-1 블랙 3개","GT-1 블랙 가상스탠드 3개"]{
            let raw=format!("수취인: 김가상\n주소: 서울특별시 마포구 월드컵로 20\n010-1234-5678\n{row}");
            let out=blind_spot_analysis(&raw,&catalog);
            let items=out["recipients"][0]["items"].as_array().unwrap();
            assert_eq!(items.len(),1,"D03 repeated description of same identity");
            let item=&items[0];
            assert_eq!(item["productId"],"pgt","D03 identity");
            assert_eq!(item["quantity"],3,"D03 count without label");
            assert_eq!(item["quantityConfirmed"],true,"D03 confirmed");
            let sources=item["sources"].as_array().unwrap();
            let q=sources.iter().find(|x|x["field"]=="quantity").unwrap();
            assert_eq!(q["text"],"3개","D03 quantity source");
            let products=sources.iter().filter(|x|x["field"]=="product").collect::<Vec<_>>();
            assert!(!products.is_empty(),"D03 product source");
            assert!(products.iter().all(|p|p["end"].as_u64().unwrap()<=q["start"].as_u64().unwrap()||
                q["end"].as_u64().unwrap()<=p["start"].as_u64().unwrap()),"D03 independent extents");
        }
    }
    #[test]
    fn b05_d04_configuration_occurrence_cannot_consume_declared_delivery_note(){
        let mut catalog=state();
        catalog["products"][2]["sellingUnit"]=json!("2개 구성");
        catalog["products"][2]["variants"]=json!([
            {"id":"vblack","color":"Black","option":"가방 포함 2개"},
            {"id":"vwhite","color":"White","option":"가방 포함"}
        ]);
        for body in ["GT-1 3개\n메모: 가방 포함 2개","메모: 가방 포함 2개\nGT-1 3개"]{
            let raw=format!("수취인: 김가상\n주소: 서울특별시 마포구 월드컵로 20\n010-1234-5678\n{body}");
            let out=blind_spot_analysis(&raw,&catalog);
            let rows=out["recipients"].as_array().unwrap();
            assert_eq!(rows.len(),1,"D04 recipient");
            let row=&rows[0];
            assert_eq!(row["note"],"가방 포함 2개","D04 declared note");
            let items=row["items"].as_array().unwrap();
            assert_eq!(items.len(),1,"D04 item");
            assert_eq!(items[0]["productId"],"pgt","D04 identity");
            assert_eq!(items[0]["quantity"],3,"D04 order quantity");
            assert_eq!(items[0]["quantityConfirmed"],true);
            assert!(items[0]["sources"].as_array().unwrap().iter().any(|s|
                s["field"]=="quantity"&&s["text"]=="3개"),"D04 independent source");
        }
    }
    #[test]
    fn independently_declared_order_quantity_survives_variant_role_conflict(){
        let mut catalog=state();
        catalog["products"][2]["sellingUnit"]=json!("2개 구성");
        catalog["products"][2]["variants"]=json!([
            {"id":"vblack","color":"Black","option":"가방 포함 2개"},
            {"id":"vwhite","color":"White","option":"가방 포함"}
        ]);
        let raw="수취인: 김가상\n서울특별시 마포구 월드컵로 20\n010-1234-5678\nGT-1 가방 포함 2개 수량: 3개";
        let result=blind_spot_analysis(raw,&catalog);
        let items=result["recipients"][0]["items"].as_array().unwrap();
        assert_eq!(items.len(),1);
        assert_eq!(items[0]["productId"],"pgt");
        assert!(items[0]["variantId"].is_null());
        assert_eq!(items[0]["quantity"],3);
        assert_eq!(items[0]["quantityConfirmed"],true);
        assert!(items[0]["sources"].as_array().unwrap().iter().any(|s|s["field"]=="quantity"&&s["text"]=="3개"));
        assert!(result["candidates"].as_array().unwrap().iter().any(|s|s["kind"]=="quantity"&&
            s["text"]=="2개"&&s["recipientId"].is_null()));
        // The previously approved ordinary order is also the
        // end-to-end source-evidence regression, not a fabricated proof.
        let relations=result["documentStructure"]["learningSourceEvidence"]["relations"].as_array().unwrap();
        let at=|token:&str|{
            let start=raw[..raw.find(token).unwrap()].encode_utf16().count();
            json!({"start":start,"end":start+token.encode_utf16().count()})
        };
        assert!(relations.iter().any(|r|r["task"]=="quantity_link"&&r["source"]==at("3개")&&r["target"]==at("GT-1")));
        assert!(!relations.iter().any(|r|r["task"]=="quantity_link"&&r["source"]==at("2개")));
    }
    #[test]
    fn ambiguous_model_keeps_written_item_role_and_independent_count(){
        let mut catalog=state();
        catalog["aliases"]=json!([{"id":"conflicting-role","text":"GT-1 블랙","productId":"p709"}]);
        let raw="수취인: 김가상\n서울특별시 마포구 월드컵로 20\n010-1234-5678\nGT-1 블랙 2개";
        let out=blind_spot_analysis(raw,&catalog);
        let rows=out["recipients"].as_array().unwrap();
        assert_eq!(rows.len(),1);
        let items=rows[0]["items"].as_array().unwrap();
        assert_eq!(items.len(),1);
        let item=&items[0];
        assert!(item["productId"].is_null());
        assert_eq!(item["quantity"],2);
        assert_eq!(item["quantityConfirmed"],true);
        assert!(item["sources"].as_array().unwrap().iter().any(|s|s["field"]=="product"));
        assert!(item["sources"].as_array().unwrap().iter().any(|s|s["field"]=="quantity"));
    }
    #[test]
    fn variant_configuration_roles_do_not_merge_incompatible_sale_units(){
        let raw="GT-1 가방 포함 3개";
        let mut catalog=state();
        catalog["products"][2]["sellingUnit"]=json!("2개 구성");
        catalog["products"][2]["variants"]=json!([
            {"id":"vblack","color":"Black","option":"가방 포함 3개"},
            {"id":"vwhite","color":"White","option":"가방 포함"}
        ]);
        let evaluated=evaluate_product_relations(raw,&model::collect(raw,&catalog,""),false,weights::BASELINE);
        assert!(evaluated.relations.iter().any(|c|c.variant_id.as_deref()==Some("vblack")&&!c.configuration.is_empty()));
        assert!(evaluated.relations.iter().any(|c|c.variant_id.as_deref()==Some("vwhite")&&c.configuration.is_empty()));
    }
    #[test]
    fn ambiguous_identities_keep_separate_catalog_configuration_evidence(){
        let raw="GT-1 709 가방 포함 3개";
        let mut catalog=state();
        catalog["products"][0]["sellingUnit"]=json!("2개 구성");
        catalog["products"][0]["variants"]=json!([{"id":"v709","color":"Black","option":"가방 포함 3개"}]);
        let pool=model::collect(raw,&catalog,"");
        let evaluated=evaluate_product_relations(raw,&pool,false,weights::BASELINE);
        assert!(evaluated.decision["productId"].is_null());
        assert!(evaluated.relations.iter().any(|c|c.product_id=="p709"&&!c.configuration.is_empty()));
        assert!(evaluated.relations.iter().any(|c|c.product_id=="pgt"&&c.configuration.is_empty()));
    }
    #[test]
    fn quantity_role_conflict_is_positional_not_a_selected_variant_default(){
        let raw="GT-1 2개 구성 3개";
        let mut s=state();
        s["products"][2]["sellingUnit"]=json!("2개 구성");
        s["products"][2]["variants"]=json!([
            {"id":"vgt","color":"Black","option":"가방 포함"},
            {"id":"vgt2","color":"White","option":"2개 구성"}
        ]);
        let pool=model::collect(raw,&s,"");
        let (identities,config)=model::quantity_role_spans(raw,&pool);
        let q=quantity::extract(raw);
        assert_eq!(q.len(),2);
        assert!(!config.is_empty());
        assert!(quantity_role_conflict(raw,&q[0],&identities,&config));
        assert!(!quantity_role_conflict(raw,&q[1],&identities,&config));
        let raw="GT-1 3개";
        let pool=model::collect(raw,&s,"");
        let (identities,config)=model::quantity_role_spans(raw,&pool);
        assert!(!quantity_role_conflict(raw,&quantity::extract(raw)[0],&identities,&config));
    }
    #[test]
    fn table_name_discovery_keeps_quantity_boundary_hypothesis(){
        let state=state();
        let raw="709 | Black | 10000 | 2개 | 김가상 010-1234-5678";
        let mut search=ProductSearch::new(&state,"");
        let contact=phone_regex().find(raw).unwrap().start();
        let proposals=recipient_proposals(raw,None,Some(contact),true,&mut search);
        let start=raw.find("김가상").unwrap();
        let span=(start,start+"김가상".len());
        assert!(proposals.iter().any(|p|p.span==span&&p.requirement==NameRequirement::Structural));
        assert!(proposals.iter().any(|p|p.span==span&&matches!(p.requirement,NameRequirement::ProductPrefix(_))));
    }
    #[test]
    fn explicit_field_after_independent_product_preserves_both_records(){
        let state=state();
        for label in ["수취인", "이름", "recipient"]{
            let raw=format!("709 2개; {label}: 김가상");
            let geometry=SourceGeometry::new(&raw);
            let mut search=ProductSearch::new(&state,"");
            let document=collect_document(&geometry,&phone_regex(),&recipient_label(),&mut search);
            assert_eq!(document.selected_rows(&search).len(),2);
            let out=analyze(&raw,&state,None).unwrap();
            let rows=out["recipients"].as_array().unwrap();
            assert_eq!(rows.len(),1);
            assert_eq!(rows[0]["name"],"김가상");
            assert_eq!(rows[0]["items"][0]["productId"],"p709");
            assert_eq!(rows[0]["items"][0]["quantity"],2);
        }
    }
    #[test]
    fn named_and_unnamed_shipping_blocks_share_ownership_competition(){
        let raw="수취인: 김가상\n주소: 서울특별시 마포구 월드컵로 20\n010-1234-5678\n709 2개\n\n주소: 경기도 성남시 분당구 불정로 6\n010-2345-6789\nGT-1 3개";
        let out=analyze(raw,&state(),None).unwrap();
        let rows=out["recipients"].as_array().unwrap();
        assert_eq!(rows.len(),2);
        assert_eq!(rows[0]["name"],"김가상");
        assert_eq!(rows[0]["address"],"서울특별시 마포구 월드컵로 20");
        assert_eq!(rows[0]["mobile"],"010-1234-5678");
        assert_eq!(rows[0]["items"][0]["productId"],"p709");
        assert_eq!(rows[0]["items"][0]["quantity"],2);
        assert_eq!(rows[1]["name"],"");
        assert_eq!(rows[1]["address"],"경기도 성남시 분당구 불정로 6");
        assert_eq!(rows[1]["mobile"],"010-2345-6789");
        assert_eq!(rows[1]["items"][0]["productId"],"pgt");
        assert_eq!(rows[1]["items"][0]["quantity"],3);
    }
    #[test]
    fn repeated_delivery_blocks_allow_missing_name_and_address(){
        let state=state();
        for address in ["","주소: 서울특별시 마포구 월드컵로 20\n"]{
            let raw=format!("수취인: 김가상\n{address}010-1234-5678\n709 2개\n\n{address}010-2345-6789\nGT-1 3개");
            let out=analyze_with_trace(&raw,&state,None,true).unwrap();
            let rows=out["recipients"].as_array().unwrap();
            if address.is_empty(){
                let source=raw.find("010-2345-6789").unwrap();
                assert!(out["decisionTrace"]["entries"].as_array().unwrap().iter().any(|entry|
                    entry["kind"]=="recipientOwner"&&entry["startByte"].as_u64()==Some(source as u64)&&
                    entry["candidateScores"].as_array().is_some_and(|scores|scores.len()==2)),
                    "the unnamed delivery's representative must participate in actual owner comparison");
            }
            assert_eq!(rows.len(),2);
            assert_eq!(rows[0]["name"],"김가상");
            assert_eq!(rows[0]["mobile"],"010-1234-5678");
            assert_eq!(rows[0]["items"][0]["productId"],"p709");
            assert_eq!(rows[0]["items"][0]["quantity"],2);
            assert_eq!(rows[1]["name"],"");
            assert_eq!(rows[1]["mobile"],"010-2345-6789");
            assert_eq!(rows[1]["items"][0]["productId"],"pgt");
            assert_eq!(rows[1]["items"][0]["quantity"],3);
            if !address.is_empty(){
                assert_eq!(rows[0]["address"],"서울특별시 마포구 월드컵로 20");
                assert_eq!(rows[1]["address"],rows[0]["address"]);
            }else{
                assert_eq!(rows[0]["address"],"");
                assert_eq!(rows[1]["address"],"");
            }
        }
    }
    #[test]
    fn repeated_unnamed_delivery_can_compete_in_the_same_paragraph(){
        let raw="수취인: 김가상\n주소: 서울특별시 마포구 월드컵로 20\n709 2개\n주소: 경기도 성남시 분당구 불정로 6\nGT-1 3개";
        let out=analyze(raw,&state(),None).unwrap();
        let rows=out["recipients"].as_array().unwrap();
        assert_eq!(rows.len(),2);
        assert_eq!(rows[0]["name"],"김가상");
        assert_eq!(rows[0]["address"],"서울특별시 마포구 월드컵로 20");
        assert_eq!(rows[0]["items"][0]["productId"],"p709");
        assert_eq!(rows[0]["items"][0]["quantity"],2);
        assert_eq!(rows[1]["name"],"");
        assert_eq!(rows[1]["address"],"경기도 성남시 분당구 불정로 6");
        assert_eq!(rows[1]["items"][0]["productId"],"pgt");
        assert_eq!(rows[1]["items"][0]["quantity"],3);
    }
    #[test]
    fn notes_inside_distinct_repeated_deliveries_share_the_existing_cycle(){
        let raw=concat!(
            "수취인: 김가상\n주소: 서울특별시 마포구 월드컵로 20\n메모: 문 앞 배송\n709 2개\n",
            "수취인: 박가상\n주소: 경기도 성남시 분당구 불정로 6\n메모: 경비실 배송\nGT-1 3개");
        let out=analyze(raw,&state(),None).unwrap();
        let rows=out["recipients"].as_array().unwrap();
        assert_eq!(rows.len(),2);
        assert_eq!(rows[0]["name"],"김가상");
        assert_eq!(rows[0]["note"],"문 앞 배송");
        assert_eq!(rows[0]["items"][0]["quantity"],2);
        assert_eq!(rows[1]["name"],"박가상");
        assert_eq!(rows[1]["note"],"경비실 배송");
        assert_eq!(rows[1]["items"][0]["quantity"],3);
    }
    #[test]
    fn nonrepeating_delivery_blocks_share_item_and_note_relationships(){
        let raw=concat!(
            "수취인: 김가상\n주소: 서울특별시 마포구 월드컵로 20\n709 2개\n",
            "메모: 문 앞 배송\n\n",
            "010-2345-6789\nGT-1 3개\n메모: 경비실 배송");
        let out=analyze(raw,&state(),None).unwrap();
        let rows=out["recipients"].as_array().unwrap();
        assert_eq!(rows.len(),2);
        assert_eq!(rows[0]["name"],"김가상");
        assert_eq!(rows[0]["items"][0]["productId"],"p709");
        assert_eq!(rows[0]["items"][0]["quantity"],2);
        assert_eq!(rows[0]["note"],"문 앞 배송");
        assert_eq!(rows[1]["name"],"");
        assert_eq!(rows[1]["mobile"],"010-2345-6789");
        assert_eq!(rows[1]["items"][0]["productId"],"pgt");
        assert_eq!(rows[1]["items"][0]["quantity"],3);
        assert_eq!(rows[1]["note"],"경비실 배송");
    }
    #[test]
    fn names_only_are_source_candidates_not_automatic_shipments(){
        for raw in ["수취인: 김가상; 수취인: 이가상",
                    "수취인: 김가상 수취인: 이가상"]{
            let out=analyze(raw,&state(),None).unwrap();
            let candidates=out["candidates"].as_array().unwrap();
            for name in ["김가상","이가상"]{
                let candidate=candidates.iter().find(|c|c["kind"]=="name"&&c["text"]==name)
                    .expect("preserve explicitly named source");
                assert!(candidate["recipientId"].is_null());
                assert!(out["unassigned"].as_array().unwrap().contains(&candidate["id"]));
            }
            // An empty edit placeholder is allowed, not an automatically
            // constructed named shipment. C01 verifies document-level
            // rejection and the existing manual-classification UI route.
            assert!(out["recipients"].as_array().unwrap().iter().all(|r|
                r["name"]==""&&r["items"].as_array().unwrap().is_empty()));
        }
    }
    #[test]
    fn alias_identity_supports_boundary_without_selecting_sku_during_discovery(){
        let mut state=state();
        state["aliases"]=json!([{"id":"test-alias","text":"XALIAS","productId":"pgt"}]);
        let raw="709 2개 / XALIAS 3개";
        let mut search=ProductSearch::new(&state,"");
        let document=collect_document(&SourceGeometry::new(raw),&phone_regex(),&recipient_label(),&mut search);
        assert_eq!(document.selected_rows(&search).len(),2);
        assert!(search.probes.values().all(|p|p.evaluated.is_none()));
        let out=analyze(raw,&state,None).unwrap();
        let items=out["recipients"][0]["items"].as_array().unwrap();
        assert_eq!(items.len(),2);
        assert_eq!(items[0]["productId"],"p709");
        assert_eq!(items[1]["productId"],"pgt");
        assert_eq!(items[1]["quantity"],3);
    }
    #[test]
    fn seventeen_explicit_name_candidates_survive_collection(){
        let state=state();
        let raw=(0..17).map(|i|format!("수취인: 가상수취인{i}")).collect::<Vec<_>>().join("; ");
        let geometry=SourceGeometry::new(&raw);
        let mut search=ProductSearch::new(&state,"");
        let document=collect_document(&geometry,&phone_regex(),&recipient_label(),&mut search);
        assert!(!document.incomplete);
        for i in 0..17{
            let name=format!("가상수취인{i}");
            assert!(document.occurrences.iter().any(|c|c.kind=="name"&&
                c.span.text(&raw)==name),"missing candidate {i}");
        }
        // Candidate collection only; names alone do not make shipments.
    }
    #[test]
    fn a_competing_label_inside_memo_does_not_create_recipient(){
        let state=state();
        let raw="수취인: 김가상 010-1234-5678\n메모: 수취인: 이가상 010-2345-6789; 공통: GT-1 2개";
        let out=analyze(raw,&state,None).unwrap();
        let rows=out["recipients"].as_array().unwrap();
        assert_eq!(rows.len(),1);
        assert_eq!(rows[0]["name"],"김가상");
        assert!(rows[0]["items"].as_array().unwrap().is_empty());
    }
    #[test]
    fn contract_rejects_incomplete_state() {
        assert!(execute("analyze_order",json!({"raw":"709 1개","state":{}})).is_err());
        assert!(execute("invalid",json!({})).is_err());
    }
    #[test]
    fn production_reception_excludes_demo_catalogs_and_demo_variants_in_rust() {
        let mut data=state();
        data["products"].as_array_mut().unwrap().push(json!({
            "id":"demo-catalog","code":"D-700","name":"가상보면대 D-700",
            "catalog":"DEMO","category":"보면대","origin":"FACTORY",
            "active":true,"variants":[{"id":"dv","color":"Black","source":"MANUAL"}]
        }));
        data["products"].as_array_mut().unwrap().push(json!({
            "id":"demo-variant","code":"D-701","name":"가상보면대 D-701",
            "catalog":"BANDOSTAND","category":"보면대","origin":"FACTORY",
            "active":true,"variants":[{"id":"dv2","color":"Black","source":"DEMO"}]
        }));
        let raw=[
            "김가상","010-1234-5678","서울특별시 마포구 월드컵로 20",
            "709 1개","가상보면대 D-700 1개","가상보면대 D-701 1개"
        ].join("\n");
        let output=execute("analyze_order",json!({"raw":raw,"state":data})).unwrap();
        let mut recognized_real=false;
        for recipient in output["recipients"].as_array().unwrap() {
            for item in recipient["items"].as_array().unwrap() {
                assert_ne!(item["productId"],"demo-catalog");
                assert_ne!(item["productId"],"demo-variant");
                if item["productId"]=="p709" {recognized_real=true;}
            }
        }
        assert!(recognized_real,"A registered non-DEMO product must still match");
    }
    #[test]
    fn no_quantity_is_approved_without_evidence() {
        let out=execute("analyze_order",json!({"raw":"709 민판\n김가상\n010-1234-5678\n경기도 의정부시 시민로 100","state":state()})).unwrap();
        let item=&out["recipients"][0]["items"][0];
        assert_eq!(item["quantity"],Value::Null);
        assert_eq!(item["quantityConfirmed"],false);
        assert_ne!(item["productId"],"p709");
    }
    #[test]
    fn recipient_field_has_no_name_shape_or_length_restriction(){
        let names=["John Smith","BANDO Music & Sound","(주)대한악기","A/S 담당자","ABC-123",
            "홍길동님","(김가상)","수취인: 연구소","A","123","山田 太郎","🎵 Music / 2F",
            "서울 음악 연구소","BD 709 2개","국제공연예술교육지원센터(교육기획팀)(John Smith)(3층)"];
        for name in names{
            let raw=format!("수취인: {name}\n연락처: 010-1234-5678\n주소: 서울특별시 마포구 월드컵로 20\n709 1개");
            let out=execute("analyze_order",json!({"raw":raw,"state":state()})).unwrap();
            let rows=out["recipients"].as_array().unwrap();
            assert_eq!(rows.len(),1,"{name}: {out}");
            assert_eq!(rows[0]["name"],name,"{out}");
            assert_eq!(rows[0]["mobile"],"010-1234-5678");
            assert_eq!(rows[0]["items"].as_array().unwrap().len(),1);
            assert!(rows[0]["sources"].as_array().unwrap().iter().any(|v|v["field"]=="name"&&v["text"]==name));
        }
        let raw="709 1개\n수취인: John Smith 주소 서울특별시 마포구 월드컵로 20 연락처: 010-1234-5678";
        let out=execute("analyze_order",json!({"raw":raw,"state":state()})).unwrap();
        assert_eq!(out["recipients"][0]["name"],"John Smith");
        assert_eq!(out["recipients"][0]["mobile"],"010-1234-5678");
        let long="A very long international organization and department name ".repeat(8);
        let raw=format!("수취인: {}\n010-1234-5678",long.trim_end());
        let out=execute("analyze_order",json!({"raw":raw,"state":state()})).unwrap();
        assert_eq!(out["recipients"][0]["name"],long.trim_end());
    }
    #[test]
    fn structurally_bounded_unlabelled_recipient_preserves_whole_value(){
        for name in ["John Smith","BANDO Music & Sound","(주)대한악기","홍길동님","(김가상)","A/S 담당자"]{
            for raw in [format!("709 1개\n{name}\n010-1234-5678\n서울특별시 마포구 월드컵로 20"),
                format!("709 1개\n{name} 010-1234-5678 서울특별시 마포구 월드컵로 20")]{
                let out=execute("analyze_order",json!({"raw":raw,"state":state()})).unwrap();
                assert_eq!(out["recipients"].as_array().unwrap().len(),1,"{out}");
                assert_eq!(out["recipients"][0]["name"],name,"{out}");
                assert_eq!(out["recipients"][0]["mobile"],"010-1234-5678");
                assert_eq!(out["recipients"][0]["items"][0]["quantity"],1);
            }
        }
    }
    #[test]
    fn explicitly_labeled_recipient_with_title_preserves_name_and_contacts() {
        for (label, title) in [("받는 사람", "선생님"), ("수취인:", "목사"), ("", "선생님"), ("", "목사")] {
            let raw = format!(
                "배송지 주소 경기도 의정부시 시민로 100\n{label} 이가상 {title}\n연락처 031-123-4567 / 010-1234-5678\n709 1개"
            );
            let output = execute("analyze_order", json!({"raw":raw,"state":state()})).unwrap();
            let rows = output["recipients"].as_array().unwrap();
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0]["name"], format!("이가상 {title}"));
            assert_eq!(rows[0]["phone"], "031-123-4567");
            assert_eq!(rows[0]["mobile"], "010-1234-5678");
            assert_eq!(rows[0]["items"][0]["quantity"], 1);
            assert!(rows[0]["sources"].as_array().unwrap().iter().any(|source|
                source["field"] == "name" &&
                source["text"].as_str().is_some_and(|text| text == format!("이가상 {title}"))
            ));
        }
    }
    #[test]
    fn mixed_product_direction_uses_corroborated_local_shipping_block(){
        let raw=concat!(
            "709 2개\n수취인: 김가상\n010-1234-5678\n서울특별시 마포구 월드컵로 20\n\n",
            "수취인: 박가상\n010-2345-6789\n경기도 성남시 분당구 불정로 6\nGT-1 3개\n\n",
            "709-1 4개\n수취인: 이가상\n010-3456-7890\n경기도 의정부시 시민로 100");
        let out=analyze_with_trace(raw,&state(),None,true).unwrap();
        let rows=out["recipients"].as_array().unwrap();
        assert_eq!(rows.len(),3);
        for (idx,(sku,qty)) in [("p709",2),("pgt",3),("p709-1",4)].into_iter().enumerate(){
            let items=rows[idx]["items"].as_array().unwrap();
            assert_eq!(items.len(),1,"recipient {idx}");
            assert_eq!(items[0]["productId"],sku);
            assert_eq!(items[0]["quantity"],qty);
        }
        assert!(out["decisionTrace"]["entries"].as_array().unwrap().iter().any(|e|
            e["kind"]=="productOwner"&&e["selected"]==true&&e["candidateRecipient"]==1
            &&e["preferredDirection"]==false&&e["localEvidence"]=="corroborated_shipping_block"));
    }
    #[test]
    fn uniform_product_direction_survives_unequal_items_and_missing_fields(){
        let raw=concat!(
            "709 2개\nGT-1 1개\n수취인: 김가상\n010-1234-5678\n서울특별시 마포구 월드컵로 20\n\n",
            "709-1 3개\n수취인: 박가상\n010-2345-6789\n\n",
            "709 4개\n수취인: 이가상\n010-3456-7890\n경기도 의정부시 시민로 100");
        let out=analyze_with_trace(raw,&state(),None,true).unwrap();
        let rows=out["recipients"].as_array().unwrap();
        assert_eq!(rows.len(),3);
        assert_eq!(rows[0]["items"].as_array().unwrap().len(),2);
        assert_eq!(rows[1]["items"].as_array().unwrap().len(),1);
        assert_eq!(rows[1]["items"][0]["quantity"],3);
        assert_eq!(rows[2]["items"][0]["quantity"],4);
        assert!(out["decisionTrace"]["entries"].as_array().unwrap().iter().any(|e|
            e["kind"]=="productOwner"&&e["selected"]==true&&e["candidateRecipient"]==1
            &&e["directionEvidence"]=="repeated_document_direction"&&e["localEvidence"].is_null()));
    }
    #[test]
    fn local_named_product_block_survives_missing_delivery_fields(){
        let raw=concat!(
            "709 2개\n수취인: 김가상\n010-1234-5678\n서울특별시 마포구 월드컵로 20\n\n",
            "수취인: 박가상\nGT-1 3개\n\n",
            "수취인: 이가상\n010-3456-7890\n경기도 의정부시 시민로 100");
        let out=analyze_with_trace(raw,&state(),None,true).unwrap();
        let rows=out["recipients"].as_array().unwrap();
        assert_eq!(rows.len(),3);
        for (name,sku,qty) in [("김가상","p709",2),("박가상","pgt",3)]{
            let row=rows.iter().find(|r|r["name"]==name).expect("source recipient");
            let items=row["items"].as_array().unwrap();
            assert_eq!(items.len(),1);
            assert_eq!(items[0]["productId"],sku);
            assert_eq!(items[0]["quantity"],qty);
        }
        let lee=rows.iter().find(|r|r["name"]=="이가상").unwrap();
        assert!(lee["items"].as_array().unwrap().is_empty());
    }
    #[test]
    fn separate_recipients_and_utf16_spans() {
        let raw="김가상\n010-1234-5678\n경기도 의정부시 시민로 100\n709 2개\n박가상\n010-2345-6789\n서울특별시 마포구 월드컵로 20\nGT-1 1개";
        let out=execute("analyze_order",json!({"raw":raw,"state":state()})).unwrap();
        assert_eq!(out["recipients"].as_array().unwrap().len(),2);
        assert_eq!(out["recipients"][0]["items"][0]["quantity"],2);
        assert_eq!(out["recipients"][1]["items"][0]["quantity"],1);
        let contact=out["candidates"].as_array().unwrap().iter()
            .find(|v|v["kind"]=="mobile").unwrap();
        let start=contact["start"].as_u64().unwrap() as usize;
        let end=contact["end"].as_u64().unwrap() as usize;
        let encoded:Vec<u16>=raw.encode_utf16().collect();
        assert_eq!(String::from_utf16(&encoded[start..end]).unwrap(),"010-1234-5678");
    }
    #[test]
    fn address_place_name_cannot_be_reused_as_nine_item_quantity() {
        // Fictional recipient names/phones; retain the reported street and
        // apartment-name shape that previously produced "구대" => 9 stands.
        let raw="안녕하세요 직발 요청드립니다\n\n김가상\n010-1234-5678\n전남광주통합특별시 순천시 가곡길 39 (가곡동) 순천염광교회\nBD 709 (블랙) 4개\n메모 문 앞에 놓아주세요\n\n박가상\n010-2345-6789\n전라남도 순천시 팔마1길 25 (연향동, 연향3지구대주피오레) 101동 1003호\n반도 뮤직트레이 그레이 1개\n메모 문 앞에 놓아주세요";
        let output=execute("analyze_order",json!({"raw":raw,"state":state()}))
            .expect("the real Rust recognition engine must analyze this reception");
        let recipients=output["recipients"].as_array().unwrap();
        assert_eq!(recipients.len(),2,"The two customers must remain two recipients: {output}");
        let quantities=output["candidates"].as_array().unwrap().iter()
            .filter(|candidate|candidate["kind"]=="quantity")
            .collect::<Vec<_>>();
        assert_eq!(quantities.len(),2,"Only the two explicit product quantities are evidence: {output}");
        assert!(quantities.iter().any(|q|q["value"]=="4"));
        assert!(quantities.iter().any(|q|q["value"]=="1"));
        assert!(!quantities.iter().any(|q|q["value"]=="9"));
        let addresses=output["candidates"].as_array().unwrap().iter()
            .filter(|candidate|candidate["kind"]=="address")
            .collect::<Vec<_>>();
        assert!(addresses.iter().any(|a|a["text"].as_str().unwrap_or("")
            .contains("연향3지구대주피오레")),"The entire apartment name remains address evidence");
    }
    #[test]
    fn overlapping_address_cannot_emit_independent_quantity_evidence() {
        // Boundary-aware numeric extraction also must not reuse an address
        // span when an address legitimately contains a stand-like number.
        let raw="김가상\n서울특별시 마포구 월드컵로 20 한개";
        let output=execute("analyze_order",json!({"raw":raw,"state":state()})).unwrap();
        assert_eq!(output["recipients"][0]["address"],"서울특별시 마포구 월드컵로 20");
        let q=output["candidates"].as_array().unwrap().iter().find(|c|
            c["kind"]=="quantity"&&c["text"]=="한개").expect("preserve independent candidate");
        assert!(q["recipientId"].is_null());
        assert!(output["unassigned"].as_array().unwrap().contains(&q["id"]));
    }
    #[test]
    fn nearby_contacts_follow_their_recipient_block_across_blank_lines(){
        // The second consignee's address and contact are separated from
        // the first by blank lines. Distance is evidence of grouping, not
        // evidence that these are two different ordering dealers.
        let raw="김가상\n서울특별시 마포구 월드컵로 20\n010-1234-5678\n\n\n박가상\n경기도 성남시 분당구 불정로 6\n010-2345-6789";
        let result=execute("analyze_order",json!({"raw":raw,"state":state()})).unwrap();
        let recipients=result["recipients"].as_array().unwrap();
        assert_eq!(recipients.len(),2);
        assert_eq!(recipients[0]["name"],"김가상");
        assert_eq!(recipients[0]["mobile"],"010-1234-5678");
        assert_eq!(recipients[1]["name"],"박가상");
        assert_eq!(recipients[1]["mobile"],"010-2345-6789");
        assert!(recipients[0]["address"].as_str().unwrap().contains("월드컵로 20"));
        assert!(recipients[1]["address"].as_str().unwrap().contains("불정로 6"));
    }
    #[test]
    fn address_and_phone_before_next_name_use_new_paragraph_and_proximity(){
        // A second delivery may list address/phone BEFORE its addressee.
        // Its own nearby address corroborates the contact; the blank line
        // rules out simply appending both fields to the previous recipient.
        let raw="김가상\n서울특별시 마포구 월드컵로 20\n010-1234-5678\n\n경기도 성남시 분당구 불정로 6\n010-2345-6789\n박가상";
        let result=execute("analyze_order",json!({"raw":raw,"state":state()})).unwrap();
        let rows=result["recipients"].as_array().unwrap();
        assert_eq!(rows.len(),2);
        assert_eq!(rows[0]["name"],"김가상");
        assert_eq!(rows[0]["mobile"],"010-1234-5678");
        assert!(rows[0]["address"].as_str().unwrap().contains("월드컵로 20"));
        assert_eq!(rows[1]["name"],"박가상");
        assert_eq!(rows[1]["mobile"],"010-2345-6789");
        assert!(rows[1]["address"].as_str().unwrap().contains("불정로 6"));
    }
    #[test]
    fn corroborated_delivery_block_can_extend_beyond_three_lines(){
        // Distinct complete delivery information, with ordinary memo fields
        // before its explicit recipient. Distance alone cannot reject it.
        let raw="수취인: 김가상\n서울특별시 마포구 월드컵로 20\n010-1234-5678\n\n경기도 성남시 분당구 불정로 6\n010-2345-6789\n메모: 문 앞\n메모: 도착 전 연락\n메모: 부재 시 경비실\n메모: 평일 배송\n수취인: 박가상";
        let result=analyze_with_trace(raw,&state(),None,true).unwrap();
        let rows=result["recipients"].as_array().unwrap();
        assert_eq!(rows.len(),2);
        assert_eq!(rows[0]["mobile"],"010-1234-5678");
        assert_eq!(rows[0]["address"],"서울특별시 마포구 월드컵로 20");
        assert_eq!(rows[1]["mobile"],"010-2345-6789");
        assert_eq!(rows[1]["address"],"경기도 성남시 분당구 불정로 6");
        let trace=result["decisionTrace"]["entries"].as_array().unwrap();
        assert!(trace.iter().any(|e|e["kind"]=="recipientOwner"&&e["selected"]==1
            &&e["followingLineDistance"].as_u64().is_some_and(|v|v>3)
            &&e["followingScore"].as_i64()>e["previousScore"].as_i64()));
    }
    #[test]
    fn same_paragraph_independent_address_can_choose_following_recipient(){
        let raw=concat!("수취인: 김가상\n서울특별시 마포구 월드컵로 20\n010-1234-5678\n",
            "메모: 문 앞\n메모: 평일 배송\n메모: 경비실\n메모: 부재 시 연락\n",
            "경기도 성남시 분당구 불정로 6\n수취인: 박가상");
        let out=analyze_with_trace(raw,&state(),None,true).unwrap();
        let rows=out["recipients"].as_array().unwrap();
        assert_eq!(rows.len(),2);
        assert_eq!(rows[0]["address"],"서울특별시 마포구 월드컵로 20");
        assert_eq!(rows[1]["address"],"경기도 성남시 분당구 불정로 6");
        let trace=out["decisionTrace"]["entries"].as_array().unwrap();
        assert!(trace.iter().any(|e|e["kind"]=="recipientOwner"&&e["selected"]==1
            &&e["followingBlock"]==false
            &&e["followingScore"].as_i64()>e["previousScore"].as_i64()));
    }
    #[test]
    fn delivery_owner_compares_nonadjacent_and_edge_candidates(){
        // Use independent written shipping blocks to exercise internal
        // competition, not a names-only fragment as a valid order.
        let raw=concat!("수취인: 김가상\n서울특별시 마포구 월드컵로 20\n709 1개\n\n",
            "수취인: 이가상\n경기도 성남시 분당구 불정로 6\nGT-1 2개\n\n",
            "수취인: 박가상\n경기도 의정부시 시민로 100\n709 3개\n010-1234-5678");
        let geometry=SourceGeometry::new(raw);
        let make=|kind:&'static str,value:&str|{
            let start=raw.find(value).unwrap();
            let p=features::position(&geometry,start);
            Evidence{kind,value:value.to_owned(),start,end:start+value.len(),
                line:p.line,paragraph:p.paragraph,reason:"test",
                recipient:None,item_id:None}
        };
        let events=vec![make("name","김가상"),make("address","서울특별시 마포구 월드컵로 20"),
            make("name","이가상"),make("address","경기도 성남시 분당구 불정로 6"),
            make("name","박가상"),make("address","경기도 의정부시 시민로 100"),
            make("mobile","010-1234-5678")];
        for target in [3,6]{
            let mut trace=Some(Vec::new());
            let _=recipient_owner_index(&[0,2,4],&events,target,&geometry,None,&[],
                &mut trace,weights::BASELINE);
            let entries=trace.unwrap();
            assert_eq!(entries[0]["candidateRecipients"],json!([0,1,2]));
            assert_eq!(entries[0]["candidateScores"].as_array().unwrap().len(),3);
        }
    }
    #[test]
    fn address_chain_does_not_recount_direct_paragraph_or_repeat_cycle(){
        let p=weights::BASELINE;
        let direct=DeliveryRelationEvidence{distance:600,paragraph:true,cycle:Some((0,1))};
        let local=DeliveryRelationEvidence{distance:800,paragraph:true,cycle:Some((0,1))};
        let link=DeliveryRelationEvidence{distance:700,paragraph:true,cycle:Some((0,1))};
        assert_eq!(direct.score(p),2600);
        assert_eq!(address_chain_support(p,direct,local,AddressAffinity::Observed(link)),700);
        assert_eq!(address_chain_support(p,direct,local,AddressAffinity::Explicit),800);
        assert_eq!(address_chain_support(p,direct,local,AddressAffinity::Excluded),0);
        // No duplicated structure: the existing weaker-link bound stays.
        let independent=DeliveryRelationEvidence{distance:600,paragraph:false,cycle:None};
        assert_eq!(address_chain_support(p,independent,local,AddressAffinity::Observed(link)),2700);
        assert_eq!(address_chain_support(p,independent,local,AddressAffinity::Explicit),2800);
        // A different observed repeat is not the same structural fact.
        let another=DeliveryRelationEvidence{cycle:Some((1,1)),..local};
        assert_eq!(address_chain_support(p,direct,another,AddressAffinity::Explicit),1800);
    }
    #[test]
    fn unrepresented_name_source_does_not_acquire_previous_recipient(){
        let raw="김가상\n박가상";
        let geometry=SourceGeometry::new(raw);
        let events=["김가상","박가상"].into_iter().map(|value|{
            let start=raw.find(value).unwrap();
            let p=features::position(&geometry,start);
            Evidence{kind:"name",value:value.to_owned(),start,end:start+value.len(),
                line:p.line,paragraph:p.paragraph,reason:"test",recipient:None,item_id:None}
        }).collect::<Vec<_>>();
        let profile=weights::BASELINE;
        for anchor in [0,1]{
            let anchors=[anchor];
            let index=DeliveryOwnerIndex::build(&anchors,&events,&[],&geometry,None,None,None,profile);
            assert_eq!(assess_recipient_owner(&anchors,&events,anchor,&geometry,None,&index,
                true,true,&mut None,profile,None).selected,Some(0));
            assert_eq!(assess_recipient_owner(&anchors,&events,1-anchor,&geometry,None,&index,
                true,true,&mut None,profile,None).selected,None);
        }
        let index=DeliveryOwnerIndex::build(&[],&events,&[],&geometry,None,None,None,profile);
        assert_eq!(assess_recipient_owner(&[],&events,0,&geometry,None,&index,
            true,true,&mut None,profile,None).selected,None);
    }
    #[test]
    fn unrelated_omitted_address_does_not_change_direct_address_scores(){
        let raw="수취인: 김가상\n서울특별시 마포구 월드컵로 20\n수취인: 이가상\n경기도 성남시 분당구 불정로 6\n수취인: 박가상\n수취인: 최가상\n부산광역시 해운대구 센텀로 10";
        let geometry=SourceGeometry::new(raw);
        let make=|kind:&'static str,value:&str|{
            let start=raw.find(value).unwrap();
            let p=features::position(&geometry,start);
            Evidence{kind,value:value.to_owned(),start,end:start+value.len(),
                line:p.line,paragraph:p.paragraph,reason:"test",
                recipient:None,item_id:None}
        };
        let events=vec![make("name","김가상"),make("address","서울특별시 마포구 월드컵로 20"),
            make("name","이가상"),make("address","경기도 성남시 분당구 불정로 6"),
            make("name","박가상"),make("name","최가상"),
            make("address","부산광역시 해운대구 센텀로 10")];
        let mut trace=Some(Vec::new());
        recipient_owner_index(&[0,2,4,5],&events,3,&geometry,None,&[],&mut trace,weights::BASELINE);
        let entries=trace.unwrap();
        // The retired positional fill heuristic is not evaluated even
        // for diagnostics. Every real anchor still enters comparison.
        assert_eq!(entries[0]["candidateScores"].as_array().unwrap().len(),4);
        assert!(entries[0].get("candidateContext").is_none());
        // Keep physical coordinates fixed, remove only the other address
        // candidates. A missing unrelated role must not change scores.
        let reduced=vec![events[0].clone(),events[2].clone(),events[3].clone(),
            events[4].clone(),events[5].clone()];
        let mut reduced_trace=Some(Vec::new());
        recipient_owner_index(&[0,1,3,4],&reduced,2,&geometry,None,&[],
            &mut reduced_trace,weights::BASELINE);
        assert_eq!(entries[0]["candidateScores"],reduced_trace.unwrap()[0]["candidateScores"]);
    }
    #[test]
    fn repeated_detached_item_counts_use_observed_order_not_candidate_order(){
        for (raw,expected) in [("가\n2\n나\n3",vec![Some(2),Some(3)]),
            ("2\n가\n3\n나",vec![Some(2),Some(3)]),
            ("가\n나\n2\n3",vec![None,None]),
            ("가\n2\n3\n나",vec![None,None])]{
            let geometry=SourceGeometry::new(raw);
            let make=|kind:&'static str,value:&str|{
                let start=raw.find(value).unwrap();
                let p=features::position(&geometry,start);
                Evidence{kind,value:value.to_owned(),start,end:start+value.len(),line:p.line,
                    paragraph:p.paragraph,reason:"test",recipient:None,item_id:None}
            };
            let events=vec![make("product","가"),make("product","나"),
                make("quantity","2"),make("quantity","3")];
            let hits=(0..2).map(|evidence|ProductHit{source_condition:None,source_input:None,evidence,source_start:events[evidence].start,
                line:events[evidence].line,raw:events[evidence].value.clone(),decision:Value::Null,identity_candidates:Arc::default(),quantity_roles:vec![],
                quantities:vec![],scope:ItemScope::Individual,each:false}).collect::<Vec<_>>();
            let claims=direct_quantity_claims(&hits,events.len());
            for profile in weights::EXPERIMENTS{
                assert_eq!(evaluate_quantity_relationships(&hits,&[0,1],&events,&claims,&DocumentRelationEvaluation::quantity_claims(&hits,&events).0,&[2,3],0,
                    &mut None,&geometry,None,profile,&mut HashMap::new()),expected);
                let reversed=expected.iter().copied().rev().collect::<Vec<_>>();
                assert_eq!(evaluate_quantity_relationships(&hits,&[1,0],&events,&claims,&DocumentRelationEvaluation::quantity_claims(&hits,&events).0,&[3,2],0,
                    &mut None,&geometry,None,profile,&mut HashMap::new()),reversed);
            }
        }
    }
    #[test]
    fn dependent_product_roles_are_compared_in_the_same_delivery(){
        let catalog=state();
        let raw=concat!("수취인: 김가상\n서울특별시 마포구 월드컵로 20\n",
            "GT-1 블랙\n2개\n709 블랙\n3개\n010-1234-5678");
        let out=analyze_with_trace(raw,&catalog,None,true).unwrap();
        let rows=out["recipients"].as_array().unwrap();
        assert_eq!(rows.len(),1);
        let row=&rows[0];
        assert_eq!(row["name"],"김가상");
        assert_eq!(row["mobile"],"010-1234-5678");
        let items=row["items"].as_array().unwrap();
        assert_eq!(items.len(),2);
        for (id,quantity) in [("pgt",2),("p709",3)]{
            assert!(items.iter().any(|item|item["productId"]==id&&
                item["quantity"]==quantity&&item["quantityConfirmed"]==true));
        }
        assert_eq!(analyze(raw,&catalog,None).unwrap()["recipients"],out["recipients"]);
    }
    #[test]
    fn distinct_role_changes_share_one_document_composition(){
        let catalog=state();
        let raw=concat!(
            "수취인: 김가상\n서울특별시 마포구 월드컵로 20\nGT-1 블랙\n010-1234-5678\n2개\n\n",
            "수취인: 박가상\n부산광역시 해운대구 센텀로 10\n709 블랙\n010-2345-6789\n3개");
        let out=analyze_with_trace(raw,&catalog,None,true).unwrap();
        let rows=out["recipients"].as_array().unwrap();
        assert_eq!(rows.len(),2);
        for (i,(name,address,mobile,id,quantity)) in [
            ("김가상","서울특별시 마포구 월드컵로 20","010-1234-5678","pgt",2),
            ("박가상","부산광역시 해운대구 센텀로 10","010-2345-6789","p709",3)].into_iter().enumerate(){
            let row=&rows[i];
            assert_eq!(row["name"],name);
            assert_eq!(row["address"],address);
            assert_eq!(row["mobile"],mobile);
            assert_eq!(row["items"].as_array().unwrap().len(),1);
            assert_eq!(row["items"][0]["productId"],id);
            assert_eq!(row["items"][0]["quantity"],quantity);
            assert_eq!(row["items"][0]["quantityConfirmed"],true);
        }
        assert!(out["decisionTrace"]["entries"].as_array().unwrap().iter().any(|e|
            e["kind"]=="recipientRoleDecision"&&e["jointCompositionSelected"]==true));
        assert_eq!(analyze(raw,&catalog,None).unwrap()["recipients"],out["recipients"]);
    }
    #[test]
    fn role_deltas_compete_only_on_changed_relationships(){
        let base=HashMap::from([(1,10),(2,20),(3,30)]);
        let a=HashMap::from([(1,11),(2,20),(3,30)]);
        let b=HashMap::from([(1,10),(2,22),(3,30)]);
        let conflict=HashMap::from([(1,12),(2,20),(3,30)]);
        let mut changes=HashMap::new();
        assert!(merge_role_delta(&base,&a,&mut changes));
        assert!(merge_role_delta(&base,&b,&mut changes));
        assert!(!merge_role_delta(&base,&conflict,&mut changes));
        let mut next=base;
        apply_role_delta(&mut next,changes);
        assert_eq!(next,HashMap::from([(1,11),(2,22),(3,30)]));
    }
    #[test]
    fn unresolved_product_identity_can_enter_delivery_role_competition(){
        let mut catalog=state();
        catalog["aliases"]=json!([
            {"id":"conflicting-role","text":"GT-1 블랙","productId":"p709"}
        ]);
        let raw="GT-1 블랙";
        let mut search=ProductSearch::new(&catalog,"");
        let geometry=SourceGeometry::new(raw);
        let _document=collect_document(&geometry,&phone_regex(),&recipient_label(),&mut search);
        let name=Evidence{kind:"name",value:raw.to_owned(),start:0,end:raw.len(),
            line:0,paragraph:0,reason:"수취인 여부 미확정; 확인 필요",recipient:None,item_id:None};
        let alternatives=competing_product_roles(raw,std::slice::from_ref(&name),&[],
            &search,false,weights::BASELINE);
        assert_eq!(alternatives.len(),1);
        let (_,evidence,hit)=&alternatives[0];
        assert_eq!(evidence.kind,"product");
        assert_eq!((evidence.start,evidence.end),(0,raw.len()));
        assert!(hit.decision["productId"].is_null());
        assert!(hit.decision["variantId"].is_null());
        assert!(hit.decision["productCandidates"].as_array().unwrap().len()>=2);
        assert!(hit.quantities.is_empty());
        let mut explicit=name.clone();
        explicit.reason="명시적 수취인 이름";
        assert!(competing_product_roles(raw,&[explicit],&[],&search,false,
            weights::BASELINE).is_empty());
    }
    #[test]
    fn independent_quantity_reconsiders_competing_recipient_as_product(){
        let catalog=state();
        let raw="수취인: 김가상\n서울특별시 마포구 월드컵로 20\nGT-1 블랙\n010-1234-5678\n2개";
        let out=analyze_with_trace(raw,&catalog,None,true).unwrap();
        assert!(out["decisionTrace"]["entries"].as_array().unwrap().iter().any(|e|
            e["kind"]=="recipientRoleAlternative"&&e["sourceKind"]=="product"&&
            e["sourceByte"]==raw.find("GT-1").unwrap()&&e["independentQuantity"]==true&&e["viable"]==true));
        let rows=out["recipients"].as_array().unwrap();
        assert_eq!(rows.len(),1);
        let row=&rows[0];
        assert_eq!(row["name"],"김가상");
        assert_eq!(row["address"],"서울특별시 마포구 월드컵로 20");
        assert_eq!(row["mobile"],"010-1234-5678");
        assert_eq!(row["items"].as_array().unwrap().len(),1);
        let item=&row["items"][0];
        assert_eq!(item["productId"],"pgt");
        assert_eq!(item["quantity"],2);
        assert_eq!(item["quantityConfirmed"],true);
        assert_eq!(analyze(raw,&catalog,None).unwrap()["recipients"],out["recipients"]);
        let explicit=analyze("수취인: GT-1 블랙\n서울특별시 마포구 월드컵로 20\n709 2개",&catalog,None).unwrap();
        assert_eq!(explicit["recipients"][0]["name"],"GT-1 블랙");
        assert_eq!(explicit["recipients"][0]["items"][0]["productId"],"p709");
    }
    #[test]
    fn repeated_named_delivery_pattern_reconsiders_competing_product_alias(){
        let mut catalog=state();
        catalog["aliases"]=json!([{"id":"name-overlap","text":"가상상사","productId":"pgt"}]);
        let raw=concat!(
            "김가상\n서울특별시 마포구 월드컵로 20\n010-1234-5678\n709 2개\n\n",
            "가상상사\n경기도 성남시 분당구 불정로 6\n010-2345-6789\n709 1개\n\n",
            "박가상\n부산광역시 해운대구 센텀로 10\n010-3456-7890\n709 3개");
        let out=analyze_with_trace(raw,&catalog,None,true).unwrap();
        let rows=out["recipients"].as_array().unwrap();
        // Synthetic-only diagnostics: no raw text, addresses, phone
        // numbers, names, product IDs or arbitrary assertion values.
        if rows.len()!=3{
            let entries=out["decisionTrace"]["entries"].as_array().unwrap();
            let target=raw.find("가상상사").unwrap();
            let mut numbers=vec![rows.len(),target];
            for e in entries.iter().filter(|e|e["kind"]=="recipientAnchor"){
                numbers.extend([e["startByte"].as_u64().unwrap_or(0) as usize,
                    usize::from(e["selected"]==true),
                    usize::from(e["independentRelationship"]==true)]);
            }
            println!("SYNTHETIC_RECIPIENT_DIAGNOSTIC anchors={}",numbers.iter().map(usize::to_string).collect::<Vec<_>>().join(","));
            for e in entries.iter().filter(|e|e["kind"]=="recipientRoleAlternative"){
                let numbers=[e["sourceByte"].as_u64().unwrap_or(0) as usize,
                    e["replacedByte"].as_u64().map_or(0,|v|v as usize+1),
                    usize::from(e["evaluated"]==true),
                    usize::from(e["preservesIndependentRelations"]==true),
                    usize::from(e["newIndependentRelation"]==true),
                    usize::from(e["independentNamePatternImproves"]==true),
                    usize::from(e["protectedItemQuantity"]==true),
                    usize::from(e["viable"]==true)];
                println!("SYNTHETIC_RECIPIENT_DIAGNOSTIC alternative={}",numbers.iter().map(usize::to_string).collect::<Vec<_>>().join(","));
                if let Some(lost)=e["lostRelations"].as_array(){
                    for link in lost{
                        println!("SYNTHETIC_RECIPIENT_DIAGNOSTIC alternative={},{},{},{}",
                            e["sourceByte"].as_u64().unwrap_or(0),
                            link[0].as_u64().unwrap_or(0),
                            link[1].as_u64().unwrap_or(0),
                            link[2].as_u64().map_or(0,|v|v+1));
                    }
                }
            }
            for e in entries.iter().filter(|e|e["kind"]=="recipientRoleDecision"){
                println!("SYNTHETIC_RECIPIENT_DIAGNOSTIC choice={},{}",usize::from(e["alternativeSelected"]==true),
                    usize::from(e["multipleSupportedAlternatives"]==true));
            }
            for e in entries.iter().filter(|e|e["kind"]=="recipientCompositionAlternative"){
                println!("SYNTHETIC_RECIPIENT_DIAGNOSTIC representative={},{},{},{}",
                    e["startByte"].as_u64().unwrap_or(0),
                    usize::from(e["existingBlock"]==true),
                    usize::from(e["entersOwnershipCompetition"]==true),
                    usize::from(e["alternativeRepresentative"]==true));
            }
        }
        assert_eq!(rows.len(),3);
        for (i,(name,address,mobile,quantity)) in [
            ("김가상","서울특별시 마포구 월드컵로 20","010-1234-5678",2),
            ("가상상사","경기도 성남시 분당구 불정로 6","010-2345-6789",1),
            ("박가상","부산광역시 해운대구 센텀로 10","010-3456-7890",3)].into_iter().enumerate(){
            let row=&rows[i];
            assert_eq!(row["name"],name);
            assert_eq!(row["address"],address);
            assert_eq!(row["mobile"],mobile);
            let sources=row["sources"].as_array().unwrap();
            for (field,value) in [("name",name),("address",address),("mobile",mobile)]{
                assert!(sources.iter().any(|s|s["field"]==field&&s["text"]==value&&
                    s["recipientId"]==row["id"]&&s["targetId"]==row["id"]));
            }
            let items=row["items"].as_array().unwrap();
            assert_eq!(items.len(),1);
            let item=&items[0];
            assert_eq!(item["productId"],"p709");
            assert_eq!(item["quantity"],quantity);
            assert_eq!(item["quantityConfirmed"],true);
            let sources=item["sources"].as_array().unwrap();
            for (field,value) in [("product","709".to_owned()),("quantity",format!("{quantity}개"))]{
                assert!(sources.iter().any(|s|s["field"]==field&&s["text"]==value&&
                    s["recipientId"]==row["id"]&&s["targetId"]==item["id"]));
            }
        }
        assert!(out["decisionTrace"]["entries"].as_array().unwrap().iter().any(|e|
            e["kind"]=="recipientRoleAlternative"&&e["sourceByte"]==raw.find("가상상사").unwrap()&&
            e["independentNamePatternImproves"]==true&&e["viable"]==true));
        assert_eq!(analyze(raw,&catalog,None).unwrap()["recipients"],out["recipients"]);
    }
    #[test]
    fn representative_replacement_does_not_manufacture_independent_relationships(){
        // Same delivery, different representative: the old address
        // becomes an ordinary field and the new representative ceases
        // to be counted as an independent edge. No new evidence exists.
        let base=HashMap::from([(1,0),(2,0),(8,7)]);
        let next=HashMap::from([(0,1),(2,1),(8,7)]);
        assert_eq!(compare_recipient_role_links(&base,&next,1,Some(0)),(true,false));
        let mut expanded=next.clone();
        expanded.insert(3,1);
        assert_eq!(compare_recipient_role_links(&base,&expanded,1,Some(0)),(true,true));
        expanded.remove(&8);
        assert_eq!(compare_recipient_role_links(&base,&expanded,1,Some(0)),(false,true));
        let added=HashMap::from([(1,0),(2,0),(8,7),(5,4)]);
        assert_eq!(compare_recipient_role_links(&base,&added,4,None),(true,true));
    }
    #[test]
    fn proposed_delivery_representative_does_not_preassign_its_own_field(){
        let raw="김가상\n서울특별시 마포구 월드컵로 20\n\n경기도 성남시 분당구 불정로 6\n010-2345-6789";
        let geometry=SourceGeometry::new(raw);
        let make=|kind:&'static str,value:&str|{
            let start=raw.find(value).unwrap();
            let p=features::position(&geometry,start);
            Evidence{kind,value:value.to_owned(),start,end:start+value.len(),
                line:p.line,paragraph:p.paragraph,reason:"test",recipient:None,item_id:None}
        };
        let events=vec![make("name","김가상"),make("address","서울특별시 마포구 월드컵로 20"),
            make("address","경기도 성남시 분당구 불정로 6"),make("mobile","010-2345-6789")];
        let anchors=[0,2];
        let reps=vec![vec![0],vec![2]];
        for profile in weights::EXPERIMENTS{
            let index=DeliveryOwnerIndex::build(&anchors,&events,&[],&geometry,None,None,Some(&reps),profile);
            assert_eq!(index.explicit[2],None);
            let mut trace=Some(Vec::new());
            let decision=assess_recipient_owner(&anchors,&events,2,&geometry,None,&index,true,true,&mut trace,profile,None);
            assert!(!decision.constrained);
            assert!(decision.eligible(0)&&decision.eligible(1));
            assert_eq!(decision.scores.len(),2);
            assert!(!decision.independently_distinguishes(1));
            let decision=assess_recipient_owner(&anchors,&events,2,&geometry,None,&index,false,true,&mut None,profile,None);
            assert_eq!(decision.selected,None);
        }
    }
    #[test]
    fn equal_delivery_evidence_and_incomplete_analysis_do_not_confirm_an_owner(){
        let raw="김가상\n010-1234-5678\n이가상";
        let geometry=SourceGeometry::new(raw);
        let make=|kind:&'static str,value:&str|{
            let start=raw.find(value).unwrap();
            let p=features::position(&geometry,start);
            Evidence{kind,value:value.to_owned(),start,end:start+value.len(),
                line:p.line,paragraph:p.paragraph,reason:"test",
                recipient:None,item_id:None}
        };
        let events=vec![make("name","김가상"),make("mobile","010-1234-5678"),make("name","이가상")];
        // With no directional or distance coefficient, both anchors
        // share the same paragraph. Equal evidence must not be resolved
        // by a source index. Use a symmetric repeated source-position
        // case for the true tie; no production coefficient is changed.
        let mut equal=vec![make("name","김가상"),make("mobile","010-1234-5678"),make("name","이가상")];
        equal[2].start=equal[0].start;equal[2].end=equal[0].end;
        equal[2].line=equal[0].line;equal[2].paragraph=equal[0].paragraph;
        let anchors=[0,2];
        let index=DeliveryOwnerIndex::build(&anchors,&equal,&[],&geometry,None,None,None,weights::BASELINE);
        let mut trace=Some(Vec::new());
        assert_eq!(evaluate_recipient_owner(&anchors,&equal,1,&geometry,None,&index,true,true,
            &mut trace,weights::BASELINE),None);
        assert_eq!(trace.as_ref().unwrap()[0]["selected"],Value::Null);
        let index=DeliveryOwnerIndex::build(&anchors,&events,&[],&geometry,None,None,None,weights::BASELINE);
        assert_eq!(evaluate_recipient_owner(&anchors,&events,1,&geometry,None,&index,false,true,
            &mut None,weights::BASELINE),None);
    }
    #[test]
    #[ignore = "on-demand synthetic extreme-distance boundary check; not routine order regression"]
    fn recipient_proximity_can_outweigh_missing_prior_delivery(){
        // A distant name with no delivery field cannot permanently veto
        // a second name's nearby address. Explicit records are absent in
        // this unit case so the real comparative decision is exercised.
        let raw=format!("김가상{}\n\n서울시 가상로 1\n박가상","\n안내".repeat(80));
        let geometry=SourceGeometry::new(&raw);
        let address=raw.find("서울시").unwrap();
        let name=raw.find("박가상").unwrap();
        let make=|kind:&'static str,start:usize,value:&str|{
            let p=features::position(&geometry,start);
            Evidence{kind,value:value.to_owned(),start,end:start+value.len(),
                line:p.line,paragraph:p.paragraph,reason:"test",
                recipient:None,item_id:None}
        };
        let events=vec![make("name",0,"김가상"),make("address",address,"서울시 가상로 1"),
            make("name",name,"박가상")];
        let mut trace=Some(Vec::new());
        assert_eq!(recipient_owner_index(&[0,2],&events,1,&geometry,None,&[],&mut trace,weights::BASELINE),Some(1));
        let entry=&trace.unwrap()[0];
        assert!(entry["followingScore"].as_i64()>entry["previousScore"].as_i64());
    }
    #[test]
    #[ignore = "on-demand synthetic extreme-distance boundary check; not routine order regression"]
    fn initial_direction_prior_does_not_change_owner_without_observed_pattern(){
        let raw=format!("김가상{}\n\n서울시 가상로 1\n박가상","\n안내".repeat(80));
        let geometry=SourceGeometry::new(&raw);
        let make=|kind:&'static str,value:&str|{
            let start=raw.find(value).unwrap();
            let p=features::position(&geometry,start);
            Evidence{kind,value:value.to_owned(),start,end:start+value.len(),
                line:p.line,paragraph:p.paragraph,reason:"test",recipient:None,item_id:None}
        };
        let events=vec![make("name","김가상"),make("address","서울시 가상로 1"),make("name","박가상")];
        let mut base_trace=Some(Vec::new());
        let mut trial_trace=Some(Vec::new());
        let base=recipient_owner_index(&[0,2],&events,1,&geometry,None,&[],&mut base_trace,weights::BASELINE);
        let trial=recipient_owner_index(&[0,2],&events,1,&geometry,None,&[],&mut trial_trace,weights::Profile{direction:4,..weights::BASELINE});
        assert_eq!(base,Some(1));
        assert_eq!(trial,base);
        assert_eq!(base_trace.unwrap()[0]["weightProfile"],"baseline-v1");
        assert_eq!(trial_trace.as_ref().unwrap()[0]["observedNameFirst"],Value::Null);
        assert_eq!(trial_trace.unwrap()[0]["candidatePatternOrderSupport"],json!([0,0]));
    }
    #[test]
    fn trial_profiles_reach_delivery_decisions_and_preserve_quantity_ambiguity(){
        let raw="수취인: 김가상\n010-1234-5678\n서울특별시 마포구 월드컵로 20\nGT-1 2개 3개\n수취인: 박가상\n709 1개";
        for profile in weights::EXPERIMENTS{
            let out=analyze_with_profile(raw,&state(),None,true,profile,true).unwrap();
            let trace=out["decisionTrace"]["entries"].as_array().unwrap();
            assert_eq!(out["weightExperiment"]["profile"],profile.id);
            assert!(trace.iter().any(|e|e["kind"]=="recipientOwner"&&e["reason"]=="comparative_delivery_evidence"
                &&e["weightProfile"]==profile.id));
            assert!(trace.iter().any(|e|e["kind"]=="quantityLink"&&e["ambiguous"]==true
                &&e["selected"]==false&&e["scoreRole"]=="competitive"));
            assert!(out["recipients"].as_array().unwrap().iter().flat_map(|r|r["items"].as_array().unwrap())
                .any(|i|i["productId"]=="pgt"&&i["quantity"].is_null()&&i["quantityConfirmed"]==false));
        }
    }
    #[test]
    #[ignore = "on-demand synthetic extreme-distance boundary check; not routine order regression"]
    fn missing_address_is_not_an_absolute_contact_veto(){
        // Both names already exist. The first has its own contact, and
        // the second is very close to a distinct contact in its own block.
        // This tests the scoring decision, not a new lexical name rule.
        let raw=format!("김가상\n010-1111-2222{}\n\n010-2345-6789 박가상","\n안내".repeat(80));
        let geometry=SourceGeometry::new(&raw);
        let make=|kind:&'static str,value:&str|{
            let start=raw.find(value).unwrap();
            let p=features::position(&geometry,start);
            Evidence{kind,value:value.to_owned(),start,end:start+value.len(),line:p.line,
                paragraph:p.paragraph,reason:"test",recipient:None,item_id:None}
        };
        let events=vec![make("name","김가상"),make("mobile","010-1111-2222"),
            make("mobile","010-2345-6789"),make("name","박가상")];
        let mut trace=Some(Vec::new());
        assert_eq!(recipient_owner_index(&[0,3],&events,2,&geometry,None,&[],&mut trace,weights::BASELINE),Some(1));
        let entry=&trace.unwrap()[0];
        assert_eq!(entry["independentAddressSupport"],0);
        assert!(entry["followingScore"].as_i64()>entry["previousScore"].as_i64());
    }
    #[test]
    fn incomplete_explicit_recipient_does_not_invent_delivery_assignments(){
        // The adjacent contacts can provisionally belong to Kim. Park
        // has an explicit label, but no independent shipping information.
        // Do not force a second complete shipment or allocate the notes
        // to Park merely to fill the missing record.
        let raw="수취인: 김가상\n서울특별시 마포구 월드컵로 20\n010-1234-5678\n\n010-3456-7890\n메모: 문 앞\n메모: 도착 전 연락\n메모: 부재 시 경비실\n메모: 평일 배송\n수취인: 박가상";
        let result=analyze(raw,&state(),None).unwrap();
        let rows=result["recipients"].as_array().unwrap();
        let kim=rows.iter().find(|r|r["name"]=="김가상").expect("supported recipient");
        assert_eq!(kim["mobile"],"010-1234-5678");
        assert!(kim["address"].as_str().unwrap().contains("월드컵로 20"));
        assert!(rows.iter().all(|r|r["name"]=="김가상"||r["name"]=="박가상"));
        assert_eq!(rows.iter().filter(|r|r["name"]=="김가상").count(),1);
        let candidates=result["candidates"].as_array().unwrap();
        let unassigned=result["unassigned"].as_array().unwrap();
        let park_rows=rows.iter().filter(|r|r["name"]=="박가상").collect::<Vec<_>>();
        assert_eq!(park_rows.len(),1);
        assert_eq!(kim["note"],"");
        // Keep the explicit incomplete name visible, either as an
        // incomplete row or as an unresolved source candidate.
        assert!(!park_rows.is_empty()||candidates.iter().any(|c|
            c["kind"]=="name"&&c["text"]=="박가상"&&c["recipientId"].is_null()
                &&unassigned.contains(&c["id"])));
        for park in park_rows{
            for field in ["address","mobile","phone","note"]{
                assert_eq!(park[field],"","no inferred delivery field for incomplete Park");
            }
            assert!(park["items"].as_array().unwrap().is_empty());
        }
        // The second contact must remain intact. An unresolved contact
        // is acceptable; transferring it to the unsupported name is not.
        let second=candidates.iter().find(|c|
            matches!(c["kind"].as_str(),Some("phone"|"mobile"))&&c["text"]=="010-3456-7890")
            .expect("preserve the additional contact");
        if second["recipientId"].is_null(){
            assert!(unassigned.contains(&second["id"]));
            assert!(rows.iter().all(|r|r["mobile"]!="010-3456-7890"&&r["phone"]!="010-3456-7890"));
        }else{
            assert_eq!(second["recipientId"],kim["id"]);
            assert_eq!(kim["phone"],"010-3456-7890");
        }
        for memo in ["문 앞","도착 전 연락","부재 시 경비실","평일 배송"]{
            assert!(candidates.iter().any(|c|c["kind"]=="note"&&
                c["text"].as_str().is_some_and(|t|t.contains(memo))&&c["recipientId"].is_null()
                &&unassigned.contains(&c["id"])), "preserve unassigned source note");
        }
    }
    #[test]
    fn ambiguous_contact_between_recipients_remains_available_for_review(){
        // No independently established owner exists for the isolated
        // second contact. A numerical winner is a recommendation, not
        // enough to make this source a confirmed recipient field.
        let raw="김가상\n서울특별시 마포구 월드컵로 20\n010-1234-5678\n\n010-3456-7890\n박가상";
        let result=analyze_with_trace(raw,&state(),None,true).unwrap();
        let rows=result["recipients"].as_array().unwrap();
        let kim=rows.iter().find(|r|r["name"]=="김가상").expect("supported recipient");
        assert_eq!(kim["mobile"],"010-1234-5678");
        assert!(kim["address"].as_str().unwrap().contains("월드컵로 20"));
        assert!(rows.iter().all(|r|r["mobile"]!="010-3456-7890"&&r["phone"]!="010-3456-7890"));
        let candidates=result["candidates"].as_array().unwrap();
        let second=candidates.iter().find(|c|
            matches!(c["kind"].as_str(),Some("phone"|"mobile"))&&c["text"]=="010-3456-7890")
            .expect("preserve ambiguous contact");
        assert!(second["recipientId"].is_null());
        assert!(result["unassigned"].as_array().unwrap().contains(&second["id"]));
        assert!(second["reason"].as_str().unwrap_or("").contains("확인 필요"));
        let start=raw.find("010-3456-7890").unwrap();
        let entry=result["decisionTrace"]["entries"].as_array().unwrap().iter().find(|e|
            e["kind"]=="recipientOwner"&&e["startByte"]==start)
            .expect("retain ownership decision evidence");
        assert!(entry["selected"].is_null());
        assert_eq!(entry["ambiguous"],true);
    }
    #[test]
    fn second_contact_can_still_belong_to_same_recipient(){
        // Physical separation alone cannot invent a second recipient.
        let raw="김가상\n서울특별시 마포구 월드컵로 20\n010-1234-5678\n010-3456-7890";
        let result=execute("analyze_order",json!({"raw":raw,"state":state()})).unwrap();
        let recipients=result["recipients"].as_array().unwrap();
        assert_eq!(recipients.len(),1);
        assert_eq!(recipients[0]["mobile"],"010-1234-5678");
        assert_eq!(recipients[0]["phone"],"010-3456-7890");
    }
    #[test]
    fn content_blank_and_whitespace_only_lines_are_distinct_evidence() {
        let raw="김가상\n배송 전 연락\n  \n\t\n010-1234-5678";
        assert_eq!(SourceGeometry::new(raw).gap(0,4),InterveningLines {
            content_lines:1,blank_lines:2,max_consecutive_blank_lines:2,
        });
        let crlf="김가상\r\n  \r\n서울특별시 마포구 월드컵로 20";
        assert_eq!(SourceGeometry::new(crlf).gap(0,2),InterveningLines {
            content_lines:0,blank_lines:1,max_consecutive_blank_lines:1,
        });
        let geometry=SourceGeometry::new("김가상\n배송 전 연락\n010-1234-5678");
        let content=geometry.content_lines().collect::<Vec<_>>();
        assert_eq!(content.len(),3);
        assert_eq!(content[0].paragraph,content[2].paragraph,
            "ordinary content must not invent a block boundary");
    }
    #[test]
    fn whitespace_only_delimiter_keeps_address_and_phone_with_next_recipient() {
        let raw="김가상\n서울특별시 마포구 월드컵로 20\n010-1234-5678\n  \t\n경기도 성남시 분당구 불정로 6\n010-2345-6789\n박가상";
        let result=execute("analyze_order",json!({"raw":raw,"state":state()})).unwrap();
        let rows=result["recipients"].as_array().unwrap();
        assert_eq!(rows.len(),2);
        assert_eq!(rows[0]["name"],"김가상");
        assert_eq!(rows[0]["mobile"],"010-1234-5678");
        assert!(rows[0]["address"].as_str().unwrap().contains("월드컵로 20"));
        assert_eq!(rows[1]["name"],"박가상");
        assert_eq!(rows[1]["mobile"],"010-2345-6789");
        assert!(rows[1]["address"].as_str().unwrap().contains("불정로 6"));
        assert!(!rows[0]["address"].as_str().unwrap().contains("불정로 6"));
    }
    #[test]
    fn whitespace_only_lines_do_not_create_recipients_without_name_evidence() {
        let raw="김가상\n \t\n서울특별시 마포구 월드컵로 20\n\t\n010-1234-5678\n010-2345-6789";
        let result=execute("analyze_order",json!({"raw":raw,"state":state()})).unwrap();
        let rows=result["recipients"].as_array().unwrap();
        assert_eq!(rows.len(),1);
        assert_eq!(rows[0]["name"],"김가상");
        assert_eq!(rows[0]["mobile"],"010-1234-5678");
        assert_eq!(rows[0]["phone"],"010-2345-6789");
        assert!(rows[0]["address"].as_str().unwrap().contains("월드컵로 20"));
    }
    #[test]
    fn isolated_unlabelled_name_does_not_create_a_shipping_recipient(){
        // User-reviewed business meaning: the isolated name is an
        // unrelated mention or unresolved text, not a confirmed recipient.
        // The contiguous address/contact/name block belongs to Park.
        for prefix in [
            "김가상\n\n",
            "김가상\n  \t\n",
            "김가상(님은 오늘 말고 내일모레 발송 처리 해주세요\n입금은 오늘 진행됩니다)\n\n\n",
        ]{
            let raw=format!("{prefix}서울특별시 마포구 월드컵로 20\n010-1234-5678\n박가상");
            let result=execute("analyze_order",json!({"raw":raw,"state":state()})).unwrap();
            let rows=result["recipients"].as_array().unwrap();
            assert_eq!(rows.len(),1);
            assert_eq!(rows[0]["name"],"박가상");
            assert_eq!(rows[0]["mobile"],"010-1234-5678");
            assert!(rows[0]["address"].as_str().unwrap().contains("월드컵로 20"));
            let candidates=result["candidates"].as_array().unwrap();
            let unassigned=result["unassigned"].as_array().unwrap();
            assert!(candidates.iter().any(|c|
                c["text"].as_str().is_some_and(|t|t.contains("김가상"))
                    &&c["recipientId"].is_null()&&unassigned.contains(&c["id"])),
                "preserve the unrelated mention without assigning it");
        }
    }
    #[test]
    fn recipient_anchor_deferral_preserves_explicit_and_incomplete_names(){
        let raw="수취인: 김가상\n\n서울특별시 마포구 월드컵로 20\n010-1234-5678\n박가상";
        let out=analyze(raw,&state(),None).unwrap();
        // Explicit but incomplete source remains reviewable; it need
        // not be promoted into a shipping row.
        assert!(out["candidates"].as_array().unwrap().iter().any(|c|
            c["kind"]=="name"&&c["text"]=="김가상"));
        let rows=out["recipients"].as_array().unwrap();
        let park=rows.iter().find(|r|r["name"]=="박가상").expect("contiguous delivery block");
        assert_eq!(park["mobile"],"010-1234-5678");
        assert!(park["address"].as_str().unwrap().contains("월드컵로 20"));
        for kim in rows.iter().filter(|r|r["name"]=="김가상"){
            assert_eq!(kim["address"],"");
            assert_eq!(kim["mobile"],"");
            assert_eq!(kim["phone"],"");
        }
        let raw="김가상\n\n서울특별시 마포구 월드컵로 20\n010-1234-5678";
        let out=analyze(raw,&state(),None).unwrap();
        let rows=out["recipients"].as_array().unwrap();
        assert_eq!(rows.len(),1);
        assert_eq!(rows[0]["name"],"김가상");
        assert_eq!(rows[0]["mobile"],"010-1234-5678");
        assert!(rows[0]["address"].as_str().unwrap().contains("월드컵로 20"));
        let raw="김가상\n010-1234-5678\n\n박가상\n서울특별시 마포구 월드컵로 20";
        let out=analyze(raw,&state(),None).unwrap();
        let rows=out["recipients"].as_array().unwrap();
        assert_eq!(rows.len(),2);
        assert_eq!(rows[0]["name"],"김가상");
        assert_eq!(rows[0]["mobile"],"010-1234-5678");
        assert_eq!(rows[1]["name"],"박가상");
        assert!(rows[1]["address"].as_str().unwrap().contains("월드컵로 20"));
        let raw="김가상\n\n박가상\n서울특별시 마포구 월드컵로 20\n010-1234-5678\n\n709 1개";
        let out=analyze(raw,&state(),None).unwrap();
        let rows=out["recipients"].as_array().unwrap();
        assert_eq!(rows.len(),1);
        assert_eq!(rows[0]["name"],"박가상");
        assert_eq!(rows[0]["mobile"],"010-1234-5678");
        assert!(rows[0]["address"].as_str().unwrap().contains("월드컵로 20"));
        let items=rows[0]["items"].as_array().unwrap();
        assert_eq!(items.len(),1);
        assert_eq!(items[0]["productId"],"p709");
        assert_eq!(items[0]["quantity"],1);
        assert!(out["candidates"].as_array().unwrap().iter().any(|c|
            c["text"]=="김가상"&&c["recipientId"].is_null()&&
            out["unassigned"].as_array().unwrap().contains(&c["id"])));
    }
    #[test]
    fn crlf_whitespace_block_boundary_keeps_phone_ownership() {
        let raw="김가상\r\n서울특별시 마포구 월드컵로 20\r\n010-1234-5678\r\n  \t\r\n경기도 성남시 분당구 불정로 6\r\n010-2345-6789\r\n박가상";
        let result=execute("analyze_order",json!({"raw":raw,"state":state()})).unwrap();
        let rows=result["recipients"].as_array().unwrap();
        assert_eq!(rows.len(),2);
        assert_eq!(rows[0]["mobile"],"010-1234-5678");
        assert_eq!(rows[1]["mobile"],"010-2345-6789");
    }
    #[test]
    fn empty_memo_heading_is_not_zero_length_source_evidence(){
        let state=state();
        let prefix="수취인: 김가상\n서울특별시 마포구 월드컵로 20\n010-2345-6789\n709 1개\n";
        for heading in ["배송메모 :","배송메모:   ","배송메모:"]{
            let raw=format!("{prefix}{heading}\n송하인: 가상상사\n02-123-4567");
            let out=analyze(&raw,&state,None).unwrap();
            assert_eq!(out["recipients"][0]["name"],"김가상");
            assert_eq!(out["recipients"][0]["note"],"");
            assert!(!out["candidates"].as_array().unwrap().iter().any(|c|c["kind"]=="note"));
            let units=raw.encode_utf16().collect::<Vec<_>>();
            for source in out["candidates"].as_array().unwrap().iter()
                .chain(out["recipients"][0]["sources"].as_array().unwrap()){
                let a=source["start"].as_u64().unwrap() as usize;
                let b=source["end"].as_u64().unwrap() as usize;
                assert!(a<b&&b<=units.len());
                assert_eq!(String::from_utf16(&units[a..b]).unwrap(),source["text"].as_str().unwrap());
            }
        }
        let raw=format!("{prefix}배송메모 :\n문 앞에 놓아주세요");
        let out=analyze(&raw,&state,None).unwrap();
        assert_eq!(out["recipients"][0]["note"],"문 앞에 놓아주세요");
        let note=out["candidates"].as_array().unwrap().iter().find(|c|c["kind"]=="note").unwrap();
        assert_eq!(note["text"],"문 앞에 놓아주세요");
        assert!(note["start"].as_u64().unwrap()<note["end"].as_u64().unwrap());
    }
    #[test]
    fn shipping_memo_label_must_not_swallow_next_recipient_address(){
        assert_eq!(address_begin("배송지메모: 가상소매점"),None);
        assert_eq!(address_begin("배송지메시지: 경기도"),None);
        assert_eq!(address_begin("배송지: 서울특별시 마포구 월드컵로 32"),
            Some("배송지: ".len()));
        let raw="배송지메모: 가상소매점\n최가상\n010-7000-1002\n서울특별시 마포구 월드컵로 32\n709 1개";
        let result=execute("analyze_order",json!({"raw":raw,"state":state()})).unwrap();
        let rows=result["recipients"].as_array().unwrap();
        assert_eq!(rows.len(),1);
        assert_eq!(rows[0]["name"],"최가상");
        assert_eq!(rows[0]["address"],"서울특별시 마포구 월드컵로 32");
        assert_eq!(rows[0]["mobile"],"010-7000-1002");
    }
    #[test]
    fn address_heading_is_not_a_shipping_address_candidate() {
        for title in ["배송지 주소","배송지:","주소","주소:","배송주소","받는곳",
            "수취인주소","배송지 주소:"] {
            assert_eq!(address_begin(title),None,
                "{title}: an empty field label is not an address");
        }
        assert_eq!(address_begin("배송지: 경상남도 함양군 함양읍 함양여중길 18-9"),
            Some("배송지: ".len()));
        assert_eq!(address_begin("배송지 주소: 경상남도 함양군 함양읍 함양여중길 18-9"),
            Some("배송지 주소: ".len()));
        assert_eq!(address_begin("주소: (50034) 경상남도 함양군 함양읍 함양여중길 18-9"),
            Some("주소: (50034) ".len()));
        assert_eq!(address_begin("주소: 50034 경상남도 함양군 함양읍 함양여중길 18-9"),
            Some("주소: 50034 ".len()));
    }
    #[test]
    fn bracketed_postcode_is_not_part_of_delivery_address_or_evidence() {
        // Synthetic recipient and apartment name; preserve the shape of the
        // reported 5-digit bracketed postcode + Jeju road-name address.
        let address="제주특별자치도 서귀포시 대정읍 테스트로 23 (대정읍, 가상아파트) 105동 403호";
        let raw=format!(
            "안녕하세요 직발송 부탁드립니다.\n\n반도 첼로스탠드 BC-105 1\n수령자 : 김가상\n휴대전화 : 010-0000-0000\n주소 : [63644] {address}"
        );
        let expected_start=raw.find(address).unwrap();
        let result=execute("analyze_order",json!({"raw":raw,"state":state()})).unwrap();
        let rows=result["recipients"].as_array().unwrap();
        assert_eq!(rows.len(),1,"A postcode must not create another recipient: {result}");
        assert_eq!(rows[0]["address"],address);
        assert_eq!(rows[0]["postcode"],"63644");
        assert_eq!(rows[0]["addressKind"],"ROAD");
        assert_eq!(rows[0]["addressParts"]["province"],"제주특별자치도");
        assert_eq!(rows[0]["addressParts"]["detail"],
            "(대정읍, 가상아파트) 105동 403호");
        let address_evidence=result["candidates"].as_array().unwrap().iter()
            .find(|item|item["kind"]=="address").unwrap();
        assert_eq!(address_evidence["value"],address);
        assert_eq!(address_evidence["text"],address);
        assert_eq!(address_evidence["start"].as_u64().unwrap() as usize,
            raw[..expected_start].encode_utf16().count());
        assert!(!address_evidence["text"].as_str().unwrap().contains("[63644]"));
    }

    #[test]
    fn bracketed_postcode_before_inline_address_does_not_become_recipient_name() {
        let alone="[63644] ";
        assert_eq!(composite_name_before_address(alone),None);
        let prefix="김가상 [63644] ";
        assert_eq!(composite_name_before_address(prefix),Some((0,"김가상".len())));
        let prefix_old="김가상 [663644] ";
        assert_eq!(composite_name_before_address(prefix_old),Some((0,"김가상".len())));
    }

    #[test]
    fn optional_postal_markers_are_skipped_only_at_an_address_boundary() {
        let address="제주특별자치도 서귀포시 대정읍 테스트로 23 (대정읍, 가상아파트) 105동 403호";
        for marker in ["[63644]","(63644)","63644","[663644]"] {
            let line=format!("주소 : {marker} {address}");
            assert_eq!(address_begin(&line),line.find(address),
                "Postal marker {marker:?} should not enter the address source span");
            let out=execute("analyze_order",json!({
                "raw":format!("수령자: 김가상\n{line}"),"state":state()
            })).unwrap();
            assert_eq!(out["recipients"][0]["address"],address,"{marker}");
        }
        // Square brackets do not make a standalone address, and apartment
        // parentheticals must not be mistaken for postal-code delimiters.
        assert_eq!(address_begin("주소: [63644]"),None);
        assert_eq!(address_begin("주소: [663644]"),None);
        let raw=format!("수령자: 김가상\n{address}");
        let out=execute("analyze_order",json!({"raw":raw,"state":state()})).unwrap();
        assert_eq!(out["recipients"][0]["address"],address);
    }

    #[test]
    fn semantic_conductor_uses_registered_single_sku_only() {
        let state=serde_json::from_str::<Value>(include_str!(
            "../../../../../crates/bando-data-access/resources/state-seed.json"
        )).expect("catalog");
        let matched=execute("match_products",json!({
            "text":"BANDO STAND 반도 보면대 지휘용 악보 스탠드",
            "state":state
        })).unwrap();
        assert_eq!(matched["productId"],"bando-site-63");
        assert_eq!(matched["variantId"],"bando-63-single");
        assert_eq!(matched["match"]["kind"],"SEMANTIC_NAME");
        // Explicit codes win, including unknown codes; avoid inventing a
        // conductor SKU from an unrelated model's semantic description.
        for raw in ["Z-1 지휘용 악보 스탠드","709 지휘용 악보 스탠드",
            "지휘용 마이크 스탠드"] {
            let matched=execute("match_products",json!({
                "text":raw,"state":state
            })).unwrap();
            assert_ne!(matched["productId"],"bando-site-63",
                "explicit or non-score-stand evidence must not be hijacked: {raw}");
        }
        // A future catalog containing several independent conductor
        // models must leave the exact SKU ambiguous.
        let mut duplicate_state=state.clone();
        let products=duplicate_state["products"].as_array_mut().unwrap();
        let mut competitor=products.iter().find(|p|
            p["id"]=="bando-site-63").unwrap().clone();
        competitor["id"]=json!("independent-conductor");
        competitor["code"]=json!("BD DIRECTOR");
        competitor["name"]=json!("BD Director / 지휘자 보면대");
        competitor["modelCodes"]=json!(["BD Director"]);
        products.push(competitor);
        let ambiguous=execute("match_products",json!({
            "text":"지휘용 악보 스탠드","state":duplicate_state
        })).unwrap();
        assert!(ambiguous["productId"].is_null());
        assert_eq!(ambiguous["match"]["kind"],"CATEGORY");
    }
    #[test]
    fn province_name_requires_address_boundary_not_merchant_substring(){
        for merchant in ["서울악기사","대전악기사","경기악기사","전남악기사",
            "서울특별시악기사","전라남도악기사"] {
            assert_eq!(address_begin(merchant),None,
                "A business name cannot be cut into an address fragment: {merchant}");
        }
        for full_address in [
            "서울특별시 마포구 월드컵로 20",
            "대전광역시 서구 둔산로 100",
            "경기도 의정부시 시민로 100",
            "전라남도 순천시 중앙로 40",
        ] {
            assert_eq!(address_begin(full_address),Some(0),
                "Official administrative names and street structure indicate an address: {full_address}");
        }
    }
    #[test]
    fn changed_quantity_rebinds_all_item_sources_to_stable_recipient() {
        let old_raw="GT-1 2개\n김가상\n서울특별시 마포구 월드컵로 20";
        let new_raw="GT-1 3개\n김가상\n서울특별시 마포구 월드컵로 20";
        let analyzed=execute("analyze_order",json!({
            "raw":old_raw,"state":state()
        })).expect("old recognition");
        let mut order=json!({
            "raw":old_raw,"analysisRaw":new_raw,"clientId":"sample",
            "recipients":analyzed["recipients"],"status":"RECEIVED"
        });
        order["recipients"][0]["id"]=json!("stable-recipient-0");
        let result=execute("reanalyze_order",json!({
            "order":order,"state":state()
        })).expect("reanalysis after quantity edit");
        let row=&result["recipients"][0];
        assert_eq!(row["id"],"stable-recipient-0");
        let item=&row["items"][0];
        assert_eq!(item["quantity"],3);
        for span in item["sources"].as_array().unwrap() {
            assert_eq!(span["recipientId"],row["id"],
                "new item source must point to stable matched recipient");
            assert_eq!(span["targetId"],item["id"]);
        }
    }


    #[test]
    fn percussion_center_z1_actual_raw_diagnostic() {
        // Exact SKU and document structure with synthetic recipient and
        // phone. Never commit a real customer's contact to public test code.
        // Diagnostics intentionally do not change SKU catalog or matching.
        let raw="■퍼커션센터 발주서■\nㅇ품목\nZ-1(건반 스탠드) * 1EA\n\nㅇ수령정보\n서울 송파구 석촌호수로 162 가상교회\n김가상 목사\n010-1234-5678";
        let catalog=serde_json::from_str::<Value>(include_str!(
            "../../../../../crates/bando-data-access/resources/state-seed.json"
        )).expect("360 SKU seed");
        let matched=execute("match_products",json!({
            "text":"Z-1(건반 스탠드) * 1EA",
            "state":catalog
        })).expect("native product matcher");
        let analyzed=execute("analyze_order",json!({
            "raw":raw,"state":catalog
        })).expect("native complete-document analyzer");
        println!("PERCUSSION_CENTER_Z1_MATCH {}",matched);
        println!("PERCUSSION_CENTER_Z1_ANALYSIS {}",analyzed);
        let rows=analyzed["recipients"].as_array().unwrap();
        assert_eq!(rows.len(),1);
        let row=&rows[0];
        assert_eq!(row["name"],"김가상 목사");
        assert_eq!(row["address"],"서울 송파구 석촌호수로 162 가상교회");
        assert_eq!(row["mobile"],"010-1234-5678");
        let items=row["items"].as_array().unwrap();
        assert_eq!(items.len(),1);
        assert_eq!(items[0]["quantity"],1);
        assert!(items[0]["raw"].as_str().is_some_and(|v|v.contains("Z-1")));
        // Z-1 is absent from the pinned catalogue; do not invent a SKU.
        assert!(items[0]["productId"].is_null());
    }
    #[test]
    fn composite_recipient_name_preserves_unbounded_formats_as_a_whole_field() {
        let variants=[
            "청소년활동팀(1층)(김가상)",
            "(청소년활동팀)김가상",
            "청소년활동팀 김가상",
            "청소년활동팀김가상",
            "청소년활동팀(1층)김가상",
            "김가상(청소년활동팀)",
            "김가상 청소년활동팀",
            "김가상청소년활동팀",
            "김가상(1층)청소년활동팀",
            "청소년활동팀-김가상",
            "청소년활동팀/김가상",
            "청소년활동팀(행정실)(2층)김가상",
        ];
        let state=state();
        for name in variants {
            let raw=format!(
                "709 1개\n{name}  (12416) 경기도 가평군 가평읍 문화로 120 010-1234-5678"
            );
            let out=execute("analyze_order",json!({"raw":raw,"state":state}))
                .expect("production parser");
            let rows=out["recipients"].as_array().expect("recipients");
            assert_eq!(rows.len(),1,"should be one consignee: {name}");
            assert_eq!(rows[0]["name"],name,"keep entire recipient label: {name}");
            assert_eq!(rows[0]["mobile"],"010-1234-5678","phone separated: {name}");
            assert_eq!(rows[0]["items"][0]["quantity"],1);
            assert_eq!(rows[0]["candidates"].as_array().unwrap().iter()
                .filter(|c|c["field"]=="name").count(),1,
                "no duplicate short name candidates: {name}");
        }
        assert_eq!(composite_name_before_address("(김가상) (12416) "),Some((0,"(김가상)".len())));
        assert_eq!(composite_name_before_address("709 1개 (김가상) (12416) "),None);
        assert_eq!(composite_name_before_address("매장 (김가상) (12416) "),
            Some((0,"매장 (김가상)".len())));
    }
    #[test]
    fn address_headings_cannot_become_whole_recipient_names() {
        let state=state();
        for header in ["배송지 주소","배송지","배송주소","받는곳",
            "받는곳 :","수취인주소","수취인 주소","주소:","배송지 주소:","주소"] {
            let raw=format!(
                "709 1개\\n{header} 경기도 가평군 가평읍 문화로 120 010-1234-5678"
            );
            let raw=raw.replace("\\n","\n");
            let result=execute("analyze_order",json!({"raw":raw,"state":state}))
                .expect("production Rust");
            let rows=result["recipients"].as_array().unwrap();
            assert_eq!(rows.len(),1,"one delivery row: {header}");
            assert_eq!(rows[0]["name"],"","address header cannot be a person: {header}");
            assert!(rows[0]["address"].as_str().unwrap_or("").contains("문화로 120"));
        }
        // A memo/contact label isn't an address line; verify the name
        // safeguard directly without requiring address extraction.
        assert_eq!(composite_name_before_address("배송메모 :"),None);
        assert_eq!(composite_name_before_address("연락처 :"),None);
    }
    #[test]
    fn lone_parenthesized_recipient_preserves_parentheses() {
        let raw="(김가상) (12416) 경기도 가평군 가평읍 문화로 120 010-1234-5678";
        let out=execute("analyze_order",json!({"raw":raw,"state":state()})).unwrap();
        assert_eq!(out["recipients"].as_array().unwrap().len(),1);
        assert_eq!(out["recipients"][0]["name"],"(김가상)");
        assert_eq!(out["recipients"][0]["mobile"],"010-1234-5678");
        assert!(out["recipients"][0]["address"].as_str().unwrap().contains("문화로 120"));
    }
    #[test]
    fn lp_wa_type_choice_is_semantic_not_catalog_order() {
        let state=serde_json::from_str::<Value>(include_str!(
            "../../../../../crates/bando-data-access/resources/state-seed.json"
        )).expect("catalog");
        let variants=[
            ("BD-LP-WA A타입",Some("bando-site-202")),
            ("BD-LP-WA B타입",Some("bando-site-355")),
            ("BD LP-WA A 타입",Some("bando-site-202")),
            ("BD LP-WA B 타입",Some("bando-site-355")),
            ("모델명 : BD-LP-WA A타입 수량 : 1ea",Some("bando-site-202")),
            ("모델명 : BD-LP-WA B타입 수량 : 1ea",Some("bando-site-355")),
            ("BD-LP-WA",None),
            ("BD-LP-WA A타입 B타입",None),
            ("BD-LP-WA 타입A",Some("bando-site-202")),
            ("BD-LP-WA 타입B",Some("bando-site-355")),
            ("BD-LP-WA 타입: B",Some("bando-site-355")),
            ("BD-LP-WA타입B",Some("bando-site-355")),
            ("BD-LP-WA A형",None),
            ("BD-LP-WB A타입",Some("bando-site-201")),
            ("BD-LP-WB B타입",Some("bando-site-356")),
        ];
        let mut reversed=state.clone();
        reversed["products"].as_array_mut().unwrap().reverse();
        for (order,catalog) in [("default",&state),("reversed",&reversed)] {
            for (raw,expected) in variants {
                let parsed=execute("match_products",json!({
                    "text":raw,"state":catalog
                })).expect("native Rust matcher");
                println!("LP_WA_AB_DIFFERENTIAL {order} {raw} {}",
                    parsed["productId"]);
                assert_eq!(parsed["productId"].as_str(),expected,
                    "model-specific option must not depend on SKU order: {order}, {raw}");
                if expected.is_some() {
                    assert_eq!(parsed["match"]["kind"],"NAME");
                    assert!(parsed["variantId"].as_str().is_some());
                }
            }
        }
        // Even if the A product is missing from the catalog, "A타입"
        // must not silently become the B product under the same model.
        let mut missing_a=state.clone();
        missing_a["products"].as_array_mut().unwrap().retain(|p|
            p["id"]!="bando-site-202"
        );
        let parsed=execute("match_products",json!({
            "text":"BD-LP-WA A타입","state":missing_a
        })).unwrap();
        assert!(parsed["productId"].is_null(),
            "missing requested A-type must not silently fall back to B");
    }
    #[test]
    fn soundpro_bd_lp_wa_a_type_order_diagnostic() {
        // Faithful order format; use a fictional two-syllable name and
        // fictional mobile to avoid disclosing a customer in public CI.
        let raw="안녕하세요 ! 사운드프로 발주드립니다.\n\n모델명 : BD-LP-WA A타입 수량 : 1ea\n\n성함 : 가상\n번호 : 010-1234-5678\n주소 : 서울특별시 도봉구 도봉로133길 50 (쌍문동, 가상교회) 가상교회 사무실 앞";
        let state=serde_json::from_str::<Value>(include_str!(
            "../../../../../crates/bando-data-access/resources/state-seed.json"
        )).expect("catalog");
        let standalone=execute("match_products",json!({
            "text":"모델명 : BD-LP-WA A타입 수량 : 1ea","state":state
        })).expect("product matcher");
        let analyzed=execute("analyze_order",json!({
            "raw":raw,"state":state
        })).expect("document analyzer");
        println!("SOUNDPRO_LP_WA_MATCH {}",standalone);
        println!("SOUNDPRO_LP_WA_ANALYSIS {}",analyzed);
        let rows=analyzed["recipients"].as_array().unwrap();
        assert_eq!(rows.len(),1);
        let row=&rows[0];
        assert_eq!(row["name"],"가상");
        assert_eq!(row["mobile"],"010-1234-5678");
        assert_eq!(row["address"],"서울특별시 도봉구 도봉로133길 50 (쌍문동, 가상교회) 가상교회 사무실 앞");
        let items=row["items"].as_array().unwrap();
        assert_eq!(items.len(),1);
        assert_eq!(items[0]["productId"],"bando-site-202");
        assert_eq!(items[0]["variantId"],"bando-202-single");
        assert_eq!(items[0]["quantity"],1);
    }
    #[test]
    fn one_line_team_name_zip_and_phone_diagnostic() {
        // Same format as user-submitted example, with synthetic name and
        // telephone. No identifying individual is written into public CI.
        let raw="반도 Bando 409 건반 스탠드 1개\n청소년활동팀(1층)(김가상)   (12416) 경기도 가평군 가평읍 문화로 120 (가평읍, 가상 청소년 문화의 집) 1층   010-1234-5678";
        let state=serde_json::from_str::<Value>(include_str!(
            "../../../../../crates/bando-data-access/resources/state-seed.json"
        )).expect("catalog");
        let result=execute("analyze_order",json!({"raw":raw,"state":state}))
            .expect("production Rust recognition");
        println!("ONE_LINE_TEAM_ZIP_DIAGNOSTIC {}",result);
        let rows=result["recipients"].as_array().unwrap();
        assert_eq!(rows.len(),1,"a composite shipping label is one recipient");
        assert_eq!(rows[0]["name"],"청소년활동팀(1층)(김가상)");
        assert_eq!(rows[0]["mobile"],"010-1234-5678");
        assert_eq!(rows[0]["address"],
            "경기도 가평군 가평읍 문화로 120 (가평읍, 가상 청소년 문화의 집) 1층");
        assert_eq!(rows[0]["items"][0]["productId"],"bando-site-130");
        assert_eq!(rows[0]["items"][0]["quantity"],1);
        let names:Vec<_>=rows[0]["candidates"].as_array().unwrap().iter()
            .filter(|v|v["field"]=="name").collect();
        assert_eq!(names.len(),1,"do not split the same name into two candidates");
        assert_eq!(names[0]["value"],"청소년활동팀(1층)(김가상)");
    }
    #[test]
    fn narrative_conductor_order_with_repeated_recipient_label_diagnostic() {
        // Structure-preserving synthetic stand-in for a real staff sample:
        // no actual individual's name or phone is committed to public CI.
        let raw="안녕하세요? 주문드립니다.\nBANDO STAND 반도 보면대 지휘용 악보 스탠드\n\n받으시는 분\n김가상\n\n받으시는 분\n010-1234-5678\n\n배송지 주소\n50034 경상남도 함양군 함양읍 함양여중길 18-9 (함양여자중학교)\n\n오늘 발송 가능한가요? 발송하시고 송장번호 부탁드립니다.";
        let state=serde_json::from_str::<Value>(include_str!(
            "../../../../../crates/bando-data-access/resources/state-seed.json"
        )).expect("production catalog seed");
        let match_result=execute("match_products",json!({
            "text":"BANDO STAND 반도 보면대 지휘용 악보 스탠드",
            "state":state
        })).expect("Rust standalone product matching");
        let result=execute("analyze_order",json!({
            "raw":raw,"state":state
        })).expect("Rust actual document analysis");
        println!("NARRATIVE_CONDUCTOR_MATCH {}",match_result);
        println!("NARRATIVE_CONDUCTOR_ANALYSIS {}",result);
        let rows=result["recipients"].as_array().unwrap();
        assert_eq!(rows.len(),1);
        let row=&rows[0];
        assert_eq!(row["name"],"김가상");
        assert_eq!(row["mobile"],"010-1234-5678");
        assert_eq!(row["address"],
            "경상남도 함양군 함양읍 함양여중길 18-9 (함양여자중학교)");
        assert_eq!(row["addressStatus"],"COMPLETE");
        assert_eq!(row["candidates"].as_array().unwrap().iter()
            .filter(|c|c["field"]=="address").count(),1);
        let item=&row["items"][0];
        assert_eq!(item["productId"],"bando-site-63");
        assert_eq!(item["variantId"],"bando-63-single");
        assert!(item["quantity"].is_null());
        assert_eq!(item["quantityConfirmed"],false);
    }
    #[test]
    fn contact_heading_with_parenthetical_qualifier_is_not_a_recipient(){
        for heading in ["연락처(안심번호)","연락처 (안심번호)","연락처(안심번호):","TEL","휴대전화"] {
            let raw=format!("709 1개\nJohn Smith\n{heading} 0502-1234-5678\n서울특별시 마포구 월드컵로 20");
            let out=execute("analyze_order",json!({"raw":raw,"state":state()})).unwrap();
            let rows=out["recipients"].as_array().unwrap();
            assert_eq!(rows.len(),1,"{heading}: {out}");
            assert_eq!(rows[0]["name"],"John Smith");
            assert_eq!(rows[0]["phone"],"0502-1234-5678");
        }
    }
    #[test]
    fn manually_confirmed_recipient_value_survives_reanalysis(){
        let raw="수취인: John Smith\n010-1234-5678\n서울특별시 마포구 월드컵로 20";
        let analysis=execute("analyze_order",json!({"raw":raw,"state":state()})).unwrap();
        let mut order=json!({"raw":raw,"clientId":"c","recipients":analysis["recipients"],"status":"RECEIVED"});
        order["recipients"][0]["name"]=json!("(주) International Music & Sound / A/S 담당자님");
        order["recipients"][0]["confirmedFields"]=json!(["name"]);
        let out=execute("reanalyze_order",json!({"order":order,"state":state()})).unwrap();
        assert_eq!(out["recipients"][0]["name"],order["recipients"][0]["name"]);
        assert_eq!(out["recipients"][0]["id"],order["recipients"][0]["id"]);
    }
    #[test]
    fn manual_confirmations_survive_identical_order() {
        let analysis=execute("analyze_order",json!({"raw":"709 2개\n김가상\n서울특별시 마포구 월드컵로 20","state":state()})).unwrap();
        let mut order=json!({"raw":"709 2개\n김가상\n서울특별시 마포구 월드컵로 20",
            "clientId":"c","recipients":analysis["recipients"],"status":"RECEIVED"});
        order["recipients"][0]["items"][0]["manuallyConfirmed"]=json!(true);
        order["recipients"][0]["items"][0]["productId"]=json!("staff-picked");
        let out=execute("reanalyze_order",json!({"order":order,"state":state()})).unwrap();
        assert_eq!(out["recipients"][0]["items"][0]["productId"],"staff-picked");
    }
}

#[cfg(test)]
mod recipient_postcode_tests{
    use super::*;
    #[test]
    fn postal_codes_follow_their_address_not_the_order(){
        let state=json!({"products":[],"aliases":[],"clients":[]});
        let raw="수령자: 가상 수취인 A\n주소: [21534] 인천광역시 남동구 테스트로 1\n\n수령자: 가상 수취인 B\n주소: (12416) 경기도 가평군 테스트로 2\n\n수령자: 가상 수취인 C\n주소: 01234 서울특별시 중구 테스트로 3";
        let out=analyze(raw,&state,None).unwrap();
        let rows=out["recipients"].as_array().unwrap();
        assert_eq!(rows.len(),3);
        for (row,code) in rows.iter().zip(["21534","12416","01234"]){
            assert_eq!(row["postcode"],code);
            assert!(!row["address"].as_str().unwrap().contains(code));
        }
    }
    #[test]
    fn separately_labelled_code_is_not_a_product_or_recipient(){
        let state=json!({"products":[],"aliases":[],"clients":[]});
        let out=analyze("수령자: 가상\n우편번호: 01234\n주소: 서울특별시 중구 테스트로 1",&state,None).unwrap();
        assert_eq!(out["recipients"].as_array().unwrap().len(),1);
        assert_eq!(out["recipients"][0]["postcode"],"01234");
        assert!(out["recipients"][0]["items"].as_array().unwrap().is_empty());
    }
}

#[cfg(test)]
mod dated_dispatch_tests{
    use super::*;
    #[test]
    fn explicit_dispatch_date_is_preserved_with_existing_note(){
        let state=json!({"products":[],"aliases":[],"clients":[]});
        for text in ["10월12일 발송","10월 12일 발송 부탁드립니다","2026년 10월 12일 출고 요청"]{
            let raw=format!("수령자: 가상 수취인\n주소: 서울특별시 중구 테스트로 1\n메모: 문 앞\n{text}");
            let result=analyze(&raw,&state,None).unwrap();
            let rows=result["recipients"].as_array().unwrap();
            assert_eq!(rows.len(),1);
            assert_eq!(rows[0]["note"],format!("문 앞\n{text}"));
            assert!(rows[0]["items"].as_array().unwrap().is_empty());
            assert!(rows[0]["sources"].as_array().unwrap().iter()
                .any(|s|s["field"]=="note" && s["text"]==text));
        }
    }
    #[test]
    fn dispatch_recognizer_does_not_turn_questions_or_order_dates_into_instructions(){
        for text in ["발주일: 10월12일","10월12일 발송 가능한가요?","10월12일 입금",
            "10월12일 배송 완료","10월12일 709 3개"]{
            assert!(!dated_dispatch_instruction(text),"{text}");
        }
    }
    #[test]
    fn each_recipient_keeps_its_local_dispatch_date(){
        let state=json!({"products":[],"aliases":[],"clients":[]});
        let raw="수령자: 가상 수취인 A\n주소: 서울특별시 중구 테스트로 1\n10월12일 발송\n\n수령자: 가상 수취인 B\n주소: 경기도 가평군 테스트로 2\n11월13일 출고";
        let result=analyze(raw,&state,None).unwrap();
        let rows=result["recipients"].as_array().unwrap();
        assert_eq!(rows.len(),2);
        assert_eq!(rows[0]["note"],"10월12일 발송");
        assert_eq!(rows[1]["note"],"11월13일 출고");
    }
}
