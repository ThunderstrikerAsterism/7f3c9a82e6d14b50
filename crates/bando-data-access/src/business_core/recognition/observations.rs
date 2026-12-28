//! Read-only first/final comparison. Exact original UTF-16 spans only.
//! Missing or competing evidence is never invented as an engine error.
//! This is the first P02 slice, not a statistics writer or a classifier.
use serde_json::{json,Value};
use std::collections::{BTreeMap,BTreeSet};
use sha2::{Digest,Sha256};

pub(super) type Span=(usize,usize);
type Candidates=BTreeMap<(Span,&'static str),BTreeSet<String>>;

fn rows(v:&Value)->impl Iterator<Item=&Value>{
    v.as_array().into_iter().flatten()
}

pub(super) fn span(units:&[u16],source:&Value)->Option<Span>{
    let start=usize::try_from(source["start"].as_u64()?).ok()?;
    let end=usize::try_from(source["end"].as_u64()?).ok()?;
    if start>=end || end>units.len(){return None;}
    let actual=String::from_utf16(&units[start..end]).ok()?;
    (source["text"].as_str()==Some(actual.as_str())).then_some((start,end))
}

fn add(out:&mut Candidates,position:Span,task:&'static str,value:&str){
    if !value.is_empty(){
        out.entry((position,task)).or_default().insert(value.to_owned());
    }
}

fn linked(units:&[u16],recipients:&Value,out:&mut Candidates){
    for row in rows(recipients){
        for source in rows(&row["sources"]){
            if let (Some(s),Some(field))=(span(units,source),source["field"].as_str()){
                add(out,s,"type",field);
            }
        }
        for item in rows(&row["items"]){
            for source in rows(&item["sources"]){
                let Some(s)=span(units,source) else{continue;};
                let Some(field)=source["field"].as_str() else{continue;};
                add(out,s,"type",field);
                if field=="product"{
                    if let Some(id)=item["productId"].as_str(){add(out,s,"product",id);}
                    if let Some(id)=item["variantId"].as_str(){add(out,s,"variant",id);}
                }
                if field=="quantity" && item["quantityConfirmed"]==true{
                    if let Some(q)=item["quantity"].as_i64().filter(|q|*q>0){
                        add(out,s,"quantity",&q.to_string());
                    }
                }
            }
        }
    }
}

// The before/after source-role union is shared by field and relationship
// observations. A newly bound role is observable even if the old
// engine called it something else; missing facts remain unresolved.
fn source_facts(units:&[u16],first:&Value,final_rows:&Value)->(Candidates,Candidates){
    let mut before=Candidates::new();
    let mut after=Candidates::new();
    linked(units,&first["recipients"],&mut before);
    // Keep linked assignments as well as projected hypotheses. The
    // union enumerates sources, not the old selected role.
    for candidate in rows(&first["candidates"]){
        if let (Some(s),Some(kind))=(span(units,candidate),candidate["kind"].as_str()){
            add(&mut before,s,"type",kind);
        }
    }
    linked(units,final_rows,&mut after);
    (before,after)
}
// Common discovery is a third input, never an invented before fact.
// Include existing field families only; configuration and color
// remain product attributes rather than new standalone tasks.
pub(super) fn source_type_kind(kind:&str)->Option<&'static str>{
    Some(match kind{
        "name"=>"name","address"|"address_detail"=>"address",
        "phone"=>"phone","mobile"=>"mobile",
        "product"|"registered"|"alias"|"semantic"|"product_type"=>"product",
        "quantity"=>"quantity","note"|"dispatch"=>"note",
        _=>return None,
    })
}
fn independent_source_facts(units:&[u16],first:&Value)->Candidates{
    let evidence=&first["documentStructure"]["learningSourceEvidence"];
    let mut out=Candidates::new();
    for c in rows(&evidence["occurrences"]).chain(rows(&evidence["boundaries"])){
        let Some(s)=position(units,c)else{continue;};
        let Some(kind)=c["kind"].as_str().and_then(source_type_kind)else{continue;};
        add(&mut out,s,"type",kind);
    }
    out
}
fn relationship_sources(before:&Candidates,after:&Candidates)->BTreeMap<(Span,&'static str),BTreeSet<String>>{
    let mut result=BTreeMap::<(Span,&'static str),BTreeSet<String>>::new();
    for ((s,task),values) in before.iter().chain(after.iter()){
        if *task!="type"{continue;}
        for kind in values{
            let relation=match kind.as_str(){
                "address"|"phone"|"mobile"=>"recipient_ownership",
                "product"=>"product_ownership",
                "quantity"=>"quantity_link",
                _=>continue,
            };
            result.entry((*s,relation)).or_default().insert(kind.clone());
        }
    }
    result
}

// Ownership identity is a verified name span, never a generated row ID,
// row position or a name string shared by two destinations.
pub(super) fn position(units:&[u16],v:&Value)->Option<Span>{
    let a=usize::try_from(v["start"].as_u64()?).ok()?;
    let b=usize::try_from(v["end"].as_u64()?).ok()?;
    if a>=b || b>units.len(){return None;}
    String::from_utf16(&units[a..b]).ok()?;
    Some((a,b))
}
fn span_json(s:Span)->Value{json!({"start":s.0,"end":s.1})}
fn contact(field:&str)->bool{matches!(field,"phone"|"mobile")}
fn delivery(field:&str)->bool{field=="address"||contact(field)}
fn same_delivery_value(kind:&str,field:&str,actual:&str,original:&str)->bool{
    if actual.trim().is_empty() || original.trim().is_empty(){return false;}
    if kind=="address" && field=="address"{
        // Combined address fragments are valid only at token boundaries.
        // Do not promote a stale link after replacing the building number.
        let actual=super::address_relation::normalize(actual);
        let matches=|value:&str|{
            let value=super::address_relation::normalize(value);
            !value.is_empty()&&actual.match_indices(value.as_str()).any(|(start,text)|{
                let end=start+text.len();
                actual[..start].chars().next_back().is_none_or(char::is_whitespace)
                    && actual[end..].chars().next().is_none_or(char::is_whitespace)
            })
        };
        if matches(original){return true;}
        // Reuse the operational address normalization for a written
        // address envelope containing a separately parsed phone. Do
        // not recover the normalized value from a selected candidate.
        static PHONE:std::sync::OnceLock<regex::Regex>=std::sync::OnceLock::new();
        return super::address_text_candidate(original,0,PHONE.get_or_init(super::phone_regex))
            .is_some_and(|c|c.span==(0,original.len())&&matches(&c.value));
    }
    if contact(kind)&&contact(field){
        let digits=|s:&str|s.chars().filter(char::is_ascii_digit).collect::<String>();
        // The alternate phone field can be a valid destination for a second
        // mobile number. Ignore punctuation, not different digits.
        let expected=digits(original);
        return !expected.is_empty() && digits(actual)==expected;
    }
    false
}

struct Link<'a>{row:usize,field:&'a str,value:&'a str}
pub(super) struct OwnerIndex<'a>{
    links:BTreeMap<Span,Vec<Link<'a>>>,
    names:BTreeMap<Span,BTreeSet<usize>>,
    row_names:BTreeMap<usize,BTreeSet<Span>>,
}
impl<'a> OwnerIndex<'a>{
    fn new(units:&[u16],recipients:&'a Value)->Self{
        let mut out=Self{links:BTreeMap::new(),names:BTreeMap::new(),
            row_names:BTreeMap::new()};
        for (idx,row) in rows(recipients).enumerate(){
            for source in rows(&row["sources"]){
                let Some(s)=span(units,source) else{continue;};
                let field=source["field"].as_str().unwrap_or("");
                let value=row[field].as_str().unwrap_or("");
                out.links.entry(s).or_default().push(Link{row:idx,field,value});
                if field=="name"{
                    out.names.entry(s).or_default().insert(idx);
                    if !value.trim().is_empty() &&
                        source["text"].as_str().is_some_and(|v|v.trim()==value.trim()){
                        out.row_names.entry(idx).or_default().insert(s);
                    }
                }
            }
            // Conflicting item links to the same source are ambiguity, not
            // independent corroboration of a delivery owner.
            for item in rows(&row["items"]){
                for source in rows(&item["sources"]){
                    if let Some(s)=span(units,source){
                        out.links.entry(s).or_default().push(Link{row:idx,field:"item",value:""});
                    }
                }
            }
        }
        out
    }
    fn unique_anchor(&self,row:usize)->Option<Span>{
        let anchors=self.row_names.get(&row)?;
        if anchors.len()!=1{return None;}
        let s=*anchors.iter().next()?;
        (self.names.get(&s).is_some_and(|owners|owners.len()==1&&owners.contains(&row)))
            .then_some(s)
    }
    fn has_unique_anchor(&self,s:Span)->bool{
        self.names.get(&s).filter(|owners|owners.len()==1)
            .and_then(|owners|owners.iter().next())
            .is_some_and(|row|self.unique_anchor(*row)==Some(s))
    }
    fn owner(&self,s:Span,kind:&str,original:&str)->Option<Span>{
        self.owner_link(s,kind,original).map(|(anchor,_,_)|anchor)
    }
    fn owner_link(&self,s:Span,kind:&str,original:&str)->Option<(Span,&Link<'a>,bool)>{
        let links=self.links.get(&s)?;
        let first=links.first()?;
        if !links.iter().all(|l|l.row==first.row && l.field==first.field &&
            same_delivery_value(kind,l.field,l.value,original)){return None;}
        Some((self.unique_anchor(first.row)?,first,links.len()==1))
    }
}
fn owner_observations(units:&[u16],first:&Value,final_rows:&Value,
    sources:&BTreeMap<(Span,&'static str),BTreeSet<String>>,names:&[Span])->Vec<Value>{
    let before=OwnerIndex::new(units,&first["recipients"]);
    let after=OwnerIndex::new(units,final_rows);
    owner_observations_indexed(units,first,&before,&after,sources,names)
}
fn owner_observations_indexed(units:&[u16],first:&Value,before:&OwnerIndex<'_>,after:&OwnerIndex<'_>,
    sources:&BTreeMap<(Span,&'static str),BTreeSet<String>>,names:&[Span])->Vec<Value>{
    let trace=&first["recipientOwnerTrace"];
    let evidence=LearningSourceEvidence::new(units,first);
    let mut decisions=BTreeMap::<Span,Vec<&Value>>::new();
    if trace["schemaVersion"]==1{
        for d in rows(&trace["decisions"]){
            if let Some(s)=position(units,&d["source"]){
                decisions.entry(s).or_default().push(d);
            }
        }
    }
    let mut result=Vec::new();
    for (&(s,task),kinds) in sources{
        if task!="recipient_ownership"{continue;}
        // Read the written source and confirmed links, not the selected
        // candidate list. Multiple lexical hypotheses are not multiple
        // assignments. Conflicting actual links still fail OwnerIndex.
        let original=String::from_utf16_lossy(&units[s.0..s.1]);
        let kind=kinds.iter().find(|k|delivery(k)&&after.owner(s,k,&original).is_some())
            .or_else(||kinds.iter().find(|k|delivery(k)&&before.owner(s,k,&original).is_some()))
            .or_else(||kinds.iter().find(|k|delivery(k))).map(String::as_str).unwrap_or("");
        if !delivery(kind){continue;}
        let initial=before.owner(s,kind,&original);
        let final_anchor=after.owner(s,kind,&original);
        // Old adjacent trace is a comparison context only. Modern
        // rank uses the same common source pool for both endpoints.
        let entries=decisions.get(&s).map(Vec::as_slice).unwrap_or(&[]);
        let trace_label=|anchor:Span|->Option<String>{
            let [d]=entries else{return None;};
            let mut labels=rows(&d["candidates"]).filter(|c|
                c["anchor"]["kind"]=="name"&&position(units,&c["anchor"])==Some(anchor))
                .filter_map(|c|c["relation"].as_str()).filter(|r|matches!(*r,"previous"|"next"));
            let label=labels.next()?;
            labels.next().is_none().then(||label.to_owned())
        };
        let modern=matches!(first["documentStructure"]["learningSourceEvidence"]["version"].as_u64(),
            Some(1..=super::features::LEARNING_SOURCE_EVIDENCE_VERSION));
        let label=|anchor:Span|{
            if modern{relationship_label(names,s,anchor)}
            else{trace_label(anchor).or_else(||relationship_label(names,s,anchor))}
        };
        let initial_relation=initial.and_then(label);
        let final_relation=final_anchor.and_then(label);
        // Keep the established weak-sample scope unless independent
        // proof establishes a new relation. Trace never vetoes a
        // verifiable changed assignment.
        // Preserve the previously approved weak competition context.
        // Adjacent confirmed names alone do not establish a competing
        // original-source relationship. A trace is not a veto on a
        // changed binding; it is evidence of the old weak-sample scope.
        let weak_context=initial.is_some_and(|p|evidence.supports_relation(s,task,p,kind))||
            (entries.len()==1&&entries.iter().any(|d|{
                let cs=rows(&d["candidates"]).filter_map(|c|{
                    let p=position(units,&c["anchor"])?;
                    (c["anchor"]["kind"]=="name"&&before.has_unique_anchor(p))
                        .then_some((p,c["relation"].as_str()?))
                }).collect::<Vec<_>>();
                cs.len()==2&&cs[0].0!=cs[1].0&&cs[0].1!=cs[1].1&&
                    d["selectedAnchor"]["kind"]=="name"&&
                    initial==position(units,&d["selectedAnchor"])&&initial.is_some()
            }));
        let (outcome,reason)=match (initial,final_anchor,&initial_relation,&final_relation){
            (Some(a),Some(b),Some(_),Some(_)) if a==b&&weak_context=>
                ("unchanged_observed","same_verified_anchor"),
            (Some(a),Some(b),Some(x),Some(y)) if a!=b&&x!=y=>
                ("changed_requires_review","different_verified_anchor"),
            _=>("unresolved_evidence","untraced_or_unresolved_source"),
        };
        result.push(json!({
            "source":span_json(s),"task":"recipient_ownership","sourceKind":kind,
            "initialCandidates":initial_relation.map(|v|vec![v]),
            "finalCandidates":final_relation.map(|v|vec![v]),
            "initialAnchor":initial.map(span_json),"finalAnchor":final_anchor.map(span_json),
            "outcome":outcome,"reason":reason,
            // A comparison alone cannot prove deliberate correction.
            // Audit reconciliation remains a separate P02 requirement.
            "requiresReview":outcome!="unchanged_observed",
            "eligibleForCandidateLearning":false,
            "contexts":[]
        }));
    }
    result
}

// A changed snapshot is not itself an error label. Require an explicit
// source binding audit, same frozen recognition, and independently verified
// old/new owner anchors. Only the final confirmed direction contributes.
// Verify the actual audited target, not a row number or a matching value
// elsewhere in the order. Competing links at the same source remain ambiguous.
fn audit_target<'a>(units:&[u16],rs:&'a Value,cell:&Value,s:Span)->Option<&'a Value>{
    let rid=cell["recipientId"].as_str().filter(|v|!v.is_empty())?;
    let mut matches=rows(rs).filter(|r|r["id"].as_str()==Some(rid));
    let row=matches.next()?;
    if matches.next().is_some(){return None;}
    let target=if let Some(iid)=cell["itemId"].as_str().filter(|v|!v.is_empty()){
        let mut items=rows(&row["items"]).filter(|i|i["id"].as_str()==Some(iid));
        let item=items.next()?;
        if items.next().is_some(){return None;}
        item
    }else{row};
    let field=cell["field"].as_str()?;
    let mut links=rows(rs).flat_map(|r|std::iter::once(r).chain(rows(&r["items"])))
        .flat_map(|t|rows(&t["sources"]).map(move |source|(t,source)))
        .filter(|(_,source)|span(units,source)==Some(s));
    let (owner,source)=links.next()?;
    if links.next().is_some()||!std::ptr::eq(owner,target)||source["field"].as_str()!=Some(field){return None;}
    Some(target)
}

fn singleton(v:&Value)->Option<&str>{
    let values=v.as_array().filter(|v|v.len()==1)?;
    values[0].as_str().filter(|s|!s.trim().is_empty())
}

// Option evidence is separate from operational recognition. Only explicit
// attributes from a single associated product line may support learning.
#[derive(Default,PartialEq,Eq)]
struct OptionFeatures{
    color:Option<String>,
    configuration:BTreeMap<&'static str,bool>,
}
fn option_features(text:&str)->Option<OptionFeatures>{
    use std::sync::OnceLock;
    static COLOR:OnceLock<regex::Regex>=OnceLock::new();
    static CONFIG:OnceLock<regex::Regex>=OnceLock::new();
    let colors=COLOR.get_or_init(||regex::Regex::new(concat!(
        r"(?i)rose\s*gold|로즈골드|cosmo\s*black|코스모블랙|검정색|",
        r"black|블랙|검정|white|화이트|흰색|brown|브라운|gray|grey|그레이|회색|",
        r"chrome|크롬|gold|골드|silver|실버|red|레드|blue|블루|clear|클리어|frost|프로스트"
    )).expect("option color proof"));
    let boundary=|start:usize,end:usize|{
        !text[..start].chars().next_back().is_some_and(char::is_alphabetic)
            &&!text[end..].chars().next().is_some_and(char::is_alphabetic)
    };
    let mut found=BTreeSet::new();
    for m in colors.find_iter(text){
        if !boundary(m.start(),m.end()){continue;}
        let compact=m.as_str().split_whitespace().collect::<Vec<_>>().join(" ");
        let lower=compact.to_lowercase();
        let color=match lower.as_str(){
            "rosegold"=>"Rose Gold".to_owned(),
            _=>super::model::norm_color(&compact),
        };
        found.insert(color);
    }
    if found.len()>1{return None;}
    let mut features=OptionFeatures{color:found.into_iter().next(),configuration:BTreeMap::new()};
    let configs=CONFIG.get_or_init(||regex::Regex::new(concat!(
        r"(가방|바퀴)\s*(미포함|포함|미장착|장착|없음|있음)|",
        r"(무\s*타공|비\s*타공|민\s*판|타\s*공)"
    )).expect("configuration proof"));
    for c in configs.captures_iter(text){
        let m=c.get(0)?;
        if !boundary(m.start(),m.end()){continue;}
        let (key,value)=if let (Some(k),Some(v))=(c.get(1),c.get(2)){
            (if k.as_str()=="가방"{"bag"}else{"wheel"},
                matches!(v.as_str(),"포함"|"장착"|"있음"))
        }else{
            let v=c.get(3)?.as_str().split_whitespace().collect::<String>();
            ("holes",v=="타공")
        };
        if features.configuration.insert(key,value).is_some_and(|old|old!=value){return None;}
    }
    Some(features)
}
fn option_target(item:&Value)->Option<OptionFeatures>{
    let name=item["name"].as_str().unwrap_or("");
    let mut features=option_features(name)?;
    if let Some(color)=item["color"].as_str().filter(|c|!c.trim().is_empty()&&*c!="색상 미표기"){
        let color=super::model::norm_color(color);
        if features.color.as_ref().is_some_and(|c|c!=&color){return None;}
        features.color=Some(color);
    }
    Some(features)
}
// Unknown slash-delimited sale labels are not covered by a color proof.
// They must be separately written in the source, with full-token boundaries.
fn extra_option_labels(item:&Value)->Vec<String>{
    item["name"].as_str().unwrap_or("").split('/').skip(1).map(str::trim)
        .filter(|part|!part.is_empty()&&*part!="색상 미표기")
        .filter(|part|{
            let compact=part.split_whitespace().collect::<String>();
            let known_color=option_features(part).and_then(|v|v.color)
                .is_some_and(|c|super::model::norm_color(part)==c);
            let known_config=["가방포함","가방미포함","가방장착","가방미장착","가방있음","가방없음",
                "바퀴포함","바퀴미포함","바퀴장착","바퀴미장착","바퀴있음","바퀴없음",
                "타공","무타공","비타공","민판","타공상판","무타공상판","비타공상판","민판상판"]
                .contains(&compact.as_str());
            !known_color&&!known_config
        }).map(str::to_owned).collect()
}
fn exact_option_label(text:&str,label:&str)->bool{
    if label.chars().count()<2||label.len()>128{return false;}
    let Some((a,b))=super::model::find_term(text,label,false)else{return false;};
    !text[..a].chars().next_back().is_some_and(char::is_alphanumeric)
        &&!text[b..].chars().next().is_some_and(char::is_alphanumeric)
}

fn verified_variant(units:&[u16],s:Span,rs:&Value,target:&Value,prior:Option<&Value>)->bool{
    let start=units[..s.0].iter().rposition(|u|*u==10).map_or(0,|p|p+1);
    let end=s.1+units[s.1..].iter().position(|u|*u==10).unwrap_or(units.len()-s.1);
    let Ok(line)=String::from_utf16(&units[start..end])else{return false;};
    let products=rows(rs).flat_map(|r|rows(&r["items"])).flat_map(|i|rows(&i["sources"]))
        .filter(|source|source["field"]=="product"&&span(units,source)
            .is_some_and(|p|p.0>=start&&p.1<=end)).count();
    if products!=1{return false;}
    // A recipient/note on the same line may own the apparent option word.
    if rows(rs).flat_map(|r|rows(&r["sources"])).any(|source|
        span(units,source).is_some_and(|p|p.0<end&&p.1>start)){return false;}
    let Some(mut written)=option_features(&line)else{return false;};
    let (Ok(prefix),Ok(token))=(String::from_utf16(&units[start..s.0]),
        String::from_utf16(&units[s.0..s.1]))else{return false;};
    if let Some((color,(a,b)))=super::model::audit_attached_color(&line,target,(prefix.len(),prefix.len()+token.len())){
        if written.color.as_ref().is_some_and(|c|c!=&color){return false;}
        // A second abbreviation outside the proven model attachment is
        // ambiguous. Never use the first match alone to decide.
        let rest=format!("{} {}",&line[..a],&line[b..]);
        if rest.split(|c:char|!c.is_ascii_alphabetic()).any(|v|
            matches!(v.to_ascii_uppercase().as_str(),"B"|"BK"|"BR"|"W"|"G"|"C")){return false;}
        written.color=Some(color);
    }
    let Some(selected)=option_target(target)else{return false;};
    let labels=extra_option_labels(target);
    if written!=selected || labels.iter().any(|label|!exact_option_label(&line,label))
        || written.color.is_none()&&written.configuration.is_empty()&&labels.is_empty(){return false;}
    if let Some(prior)=prior{
        let Some(previous)=option_target(prior)else{return false;};
        let previous_labels=extra_option_labels(prior);
        if previous==selected&&previous_labels==labels{return false;}
        if super::model::model_names(prior)!=super::model::model_names(target){return false;}
        // Competing old and new explicit labels on the same line are
        // ambiguous, even when the final selected label itself is present.
        if previous_labels.iter().filter(|label|!labels.contains(label))
            .any(|label|exact_option_label(&line,label)){return false;}
    }
    true
}

// A source position, rather than generated row IDs, joins the audit chain.
// Reconstruct the observed value at every recorded transition. Equal-time
// competing transitions, gaps, and ambiguous links are never guessed.
fn unique_source_target<'a>(units:&[u16],rs:&'a Value,s:Span)->Option<(&'a Value,&'a str)>{
    let mut links=rows(rs).flat_map(|r|std::iter::once(r).chain(rows(&r["items"])))
        .flat_map(|t|rows(&t["sources"]).map(move |source|(t,source)))
        .filter(|(_,source)|span(units,source)==Some(s));
    let (target,source)=links.next()?;
    if links.next().is_some(){return None;}
    Some((target,source["field"].as_str()?))
}
fn field_state(units:&[u16],rs:&Value,s:Span,task:&str)->Option<String>{
    let (target,field)=unique_source_target(units,rs,s)?;
    match task{
        "type"=>{
            // A stale recipient source link does not prove that the final
            // value still corresponds to the classified original text.
            let original=String::from_utf16(&units[s.0..s.1]).ok()?;
            if delivery(field)&&!same_delivery_value(field,field,target[field].as_str()?,&original){return None;}
            if matches!(field,"name"|"note")&&target[field].as_str()?.trim()!=original.trim(){return None;}
            Some(field.to_owned())
        },
        "product" if field=="product"=>target["productId"].as_str().filter(|v|!v.is_empty()).map(str::to_owned),
        "variant" if field=="product"=>target["variantId"].as_str().filter(|v|!v.is_empty()).map(str::to_owned),
        "quantity" if field=="quantity"&&target["quantityConfirmed"]==true=>
            target["quantity"].as_i64().filter(|q|*q>0).map(|q|q.to_string()),
        _=>None,
    }
}

// Compare the exact selected source relationship, not only correctness.
// A different incorrect target must not masquerade as baseline fallback.
pub(super) fn replay_relationship_target(units:&[u16],result:&Value,o:&Value)->Option<Span>{
    let s=position(units,&o["source"])?;
    let task=o["task"].as_str()?;
    let rs=&result["recipients"];
    match task{
        "recipient_ownership"=>{
            let kind=o["sourceKind"].as_str()?;
            let original=String::from_utf16(&units[s.0..s.1]).ok()?;
            OwnerIndex::new(units,rs).owner(s,kind,&original)
        }
        "product_ownership"|"quantity_link"=>item_relationship(units,rs,s,task),
        _=>None,
    }
}
pub(super) fn replay_field_value(units:&[u16],result:&Value,o:&Value)->Option<String>{
    let s=position(units,&o["source"])?;
    field_state(units,&result["recipients"],s,o["task"].as_str()?)
}
// None means unconfirmed, not a confirmed but incorrect relationship.
pub(super) fn replay_resolution(units:&[u16],result:&Value,o:&Value)->Option<bool>{
    let task=o["task"].as_str()?;
    if matches!(task,"recipient_ownership"|"product_ownership"|"quantity_link"){
        let target=replay_relationship_target(units,result,o)?;
        return Some(Some(target)==position(units,&o["finalAnchor"]));
    }
    let expected=o["finalCandidates"].as_array().filter(|a|a.len()==1)
        .and_then(|a|a[0].as_str())?;
    Some(replay_field_value(units,result,o)?.as_str()==expected)
}

// Relationships require a unique source owner and a verified target.
fn item_relationship(units:&[u16],rs:&Value,s:Span,task:&str)->Option<Span>{
    let (target,field)=unique_source_target(units,rs,s)?;
    if task=="product_ownership"&&field=="product"{
        // A unique written product occurrence can belong to a recipient
        // independently of its catalog identity.
        let row=rows(rs).position(|r|rows(&r["items"]).any(|i|std::ptr::eq(i,target)))?;
        return OwnerIndex::new(units,rs).unique_anchor(row);
    }
    if task=="quantity_link"&&field=="quantity"&&target["quantityConfirmed"]==true{
        let q=target["quantity"].as_i64().filter(|v|*v>0)?;
        let text=String::from_utf16(&units[s.0..s.1]).ok()?;
        let qs=super::quantity::extract(&text);
        if qs.len()!=1||qs[0].value!=q{return None;}
        let mut products=rows(&target["sources"]).filter(|x|x["field"]=="product")
            .filter_map(|x|span(units,x));
        let p=products.next()?;
        if products.next().is_some(){return None;}
        let (item,kind)=unique_source_target(units,rs,p)?;
        return (kind=="product"&&std::ptr::eq(item,target)).then_some(p);
    }
    None
}
pub(super) fn relationship_label(targets:&[Span],s:Span,target:Span)->Option<String>{
    let direction=if target.1<=s.0{"previous"}else if s.1<=target.0{"next"}else{return None;};
    let rank=super::features::learning_target_rank(targets,s.0,target)?;
    Some(if rank==1{direction.to_owned()}else{format!("{direction}:{rank}")})
}
#[cfg(test)]
fn item_relationship_observations(units:&[u16],first:&Value,final_rows:&Value)->Vec<Value>{
    let (before,after)=source_facts(units,first,final_rows);
    let names=super::features::learning_target_spans(first,"name");
    let products=super::features::learning_target_spans(first,"product");
    item_relationships_from_sources(units,first,final_rows,&relationship_sources(&before,&after),&names,&products)
}
fn item_relationships_from_sources(units:&[u16],first:&Value,final_rows:&Value,
    sources:&BTreeMap<(Span,&'static str),BTreeSet<String>>,names:&[Span],products:&[Span])->Vec<Value>{
    let mut result=Vec::new();
    for (&(s,task),kinds) in sources{
        if !matches!(task,"product_ownership"|"quantity_link"){continue;}
        let Some(kind)=kinds.iter().next().filter(|_|kinds.len()==1)else{continue;};
        let a=item_relationship(units,&first["recipients"],s,task);
        let b=item_relationship(units,final_rows,s,task);
        let targets=if task=="quantity_link"{products}else{names};
        let before=a.and_then(|p|relationship_label(targets,s,p));
        let after=b.and_then(|p|relationship_label(targets,s,p));
        let outcome=match (&before,&after){
            (Some(_),Some(_)) if a==b=>"unchanged_observed",
            (Some(x),Some(y)) if a!=b&&x!=y=>"changed_requires_review",
            _=>"unresolved_evidence"
        };
        result.push(json!({"source":span_json(s),"sourceKind":kind,"task":task,
            "initialAnchor":a.map(span_json),"finalAnchor":b.map(span_json),
            "initialCandidates":before.map(|x|vec![x]),"finalCandidates":after.map(|x|vec![x]),
            "outcome":outcome,"eligibleForCandidateLearning":false,
            "requiresReview":outcome!="unchanged_observed"}));
    }
    result
}
struct AuditChain<'a>{
    last_change:&'a Value,
    changes:usize,
    same_client:bool,
    transition_proof:String,
}
// Include all matching audit snapshots, even when an intermediate selection
// does not match the original text. Only the final transition needs a
// source-grounded correction candidate; intermediate choices get no votes.
fn verified_chain<'a,T:Eq+std::fmt::Debug>(events:&[&'a Value],initial:T,final_value:T,
    state:impl Fn(&Value)->Option<T>)->Option<AuditChain<'a>>{
    let mut current=initial;
    let mut last_change=None;
    let mut last_at=None;
    let mut changes=0usize;
    let mut proof=Sha256::new();
    proof.update(b"bando-observation-transition-v1\0");
    let mut same_client=true;
    let mut client:Option<(&Value,&Value)>=None;
    for &event in events{
        let (before,after)=(state(&event["beforeRows"]),state(&event["afterRows"]));
        // Fail closed when the target is absent or ambiguous in any event.
        let (Some(before),Some(after))=(before,after)else{return None;};
        if before!=current{return None;}
        if before==after{continue;}
        let at=chrono::DateTime::parse_from_rfc3339(event["at"].as_str()?).ok()?;
        if last_at.as_ref().is_some_and(|last|last>=&at){return None;}
        last_at=Some(at);
        let next_client=(&event["context"]["clientId"],&event["context"]["clientSelection"]);
        if let Some(old)=client{same_client &= old==next_client;}else{client=Some(next_client);}
        // Bind the actual changed transition, not unrelated fields in
        // the complete audit event. No source or business values are stored.
        // All state types at these existing callers are strings, spans,
        // options or tuples thereof. Bind their versioned, escaped Debug
        // representation without adding a serialization dependency.
        let bytes=serde_json::to_vec(&(&event["id"],&event["at"],next_client,
            format!("{before:?}"),format!("{after:?}"))).ok()?;
        proof.update((bytes.len() as u64).to_le_bytes());
        proof.update(bytes);
        current=after;
        last_change=Some(event);
        changes+=1;
    }
    if current!=final_value{return None;}
    Some(AuditChain{last_change:last_change?,changes,same_client,transition_proof:format!("{:x}",proof.finalize())})
}

fn reconcile_field_audits(units:&[u16],initial_rows:&Value,final_rows:&Value,events:&[&Value],candidates:&BTreeMap<Span,Vec<(&Value,Value)>>,
    observations:&mut [Value]){
    for o in observations.iter_mut().filter(|v|matches!(v["task"].as_str(),Some("type"|"product"|"variant"|"quantity"))){
        let Some(s)=position(units,&o["source"])else{continue;};
        let task=o["task"].as_str().unwrap_or("");
        let relevant=candidates.get(&s).into_iter().flatten().filter(|(_,c)|{
            let field=c["target"]["field"].as_str().unwrap_or("");
            match task{
                "type"=>c["method"]=="explicit_binding"&&c["kind"]=="type_change",
                "product"|"variant"=>field=="product",
                "quantity"=>field=="quantity",
                _=>false,
            }
        }).collect::<Vec<_>>();
        let state=|rs:&Value|field_state(units,rs,s,task);
        if o["outcome"]=="unchanged_observed"{
            let initial=singleton(&o["initialCandidates"]);
            let same_fact=|rs:&Value|{
                if state(rs).as_deref()!=initial{return false;}
                if task!="variant"{return true;}
                // A value-preserving move is not a variant change, but
                // an intermediate option intervention is not untouched.
                unique_source_target(units,initial_rows,s).zip(unique_source_target(units,rs,s))
                    .is_some_and(|((a,_),(b,_))|
                        a["productId"]==b["productId"]&&option_target(a)==option_target(b)&&
                        extra_option_labels(a)==extra_option_labels(b))
            };
            let changed=events.iter().any(|e|!same_fact(&e["beforeRows"])||!same_fact(&e["afterRows"]));
            let only_other_fact=task!="type"&&relevant.iter().all(|(_,c)|
                (c["method"]=="explicit_binding"&&c["kind"]!="type_change")||
                (task=="product"&&c["beforeValue"]["productId"]==c["afterValue"]["productId"]&&
                    c["method"]!="explicit_binding"));
            if !changed&&(relevant.is_empty()||only_other_fact){continue;}
            o["outcome"]=json!("changed_requires_review");
            o["reason"]=json!("intervention_without_final_change");
            o["eligibleForCandidateLearning"]=json!(false);
            o["requiresReview"]=json!(true);
            continue;
        }
        if o["outcome"]!="changed_requires_review"{continue;}
        let (Some(initial),Some(final_value))=(singleton(&o["initialCandidates"]),singleton(&o["finalCandidates"]))
            else{continue;};
        if initial==final_value{continue;}
        let Some(chain)=verified_chain(events,initial.to_owned(),final_value.to_owned(),state)else{continue;};
        let mut last=relevant.into_iter().filter(|(event,_)|std::ptr::eq(*event,chain.last_change));
        let Some((event,candidate))=last.next()else{continue;};
        if last.next().is_some(){continue;}
        let cell=&candidate["target"];
        let Some(target)=audit_target(units,&event["afterRows"],cell,s)else{continue;};
        let verified=match task{
            "type"=>candidate["method"]=="explicit_binding"&&candidate["kind"]=="type_change"
                &&cell["field"].as_str()==Some(final_value),
            "product"=>target["productId"].as_str()==Some(final_value)
                && candidate["afterValue"]["productId"].as_str()==Some(final_value)
                &&event["sourceRaw"].as_str().is_some_and(|raw|
                    super::corrections::product_source_matches(raw,target,s.0,s.1)),
            "variant"=>target["variantId"].as_str()==Some(final_value)
                &&candidate["afterValue"]["variantId"].as_str()==Some(final_value)
                &&target["productId"].as_str().is_some_and(|id|events.iter().all(|e|
                    field_state(units,&e["beforeRows"],s,"product").as_deref()==Some(id)
                    &&field_state(units,&e["afterRows"],s,"product").as_deref()==Some(id)))
                &&unique_source_target(units,initial_rows,s).is_some_and(|(prior,_)|
                    verified_variant(units,s,&event["afterRows"],target,Some(prior))&&
                    unique_source_target(units,final_rows,s).is_some_and(|(final_item,_)|
                        option_target(final_item)==option_target(target)&&
                        extra_option_labels(final_item)==extra_option_labels(target)&&
                        verified_variant(units,s,final_rows,final_item,Some(prior)))),
            "quantity"=>target["quantityConfirmed"]==true
                &&target["quantity"].as_i64().is_some_and(|q|q>0&&q.to_string()==final_value)
                &&{
                    let qs=super::quantity::extract(&String::from_utf16_lossy(&units[s.0..s.1]));
                    qs.len()==1&&qs[0].value.to_string()==final_value
                },
            _=>false,
        };
        if !verified{continue;}
        o["outcome"]=json!("explicit_correction_observed");
        o["reason"]=json!("verified_source_grounded_field_correction");
        
        o["requiresReview"]=json!(false);
        o["negativeCandidates"]=o["initialCandidates"].clone();
        o["positiveCandidates"]=o["finalCandidates"].clone();
        o["verifiedTransitionCount"]=json!(chain.changes);
        o["auditTransitionProof"]=json!(chain.transition_proof);
        if chain.same_client{
            o["auditClientId"]=event["context"]["clientId"].clone();
            o["auditClientSelection"]=event["context"]["clientSelection"].clone();
        }
    }
}

// A known unbound source is different from an ambiguous or invalid
// binding. Reuse the existing relation resolver for a present source;
// never interpret its failed verification as an absent relation.
fn audited_source_bound(units:&[u16],rs:&Value,s:Span)->Option<bool>{
    if !rs.is_array(){return None;}
    let mut linked=false;
    for target in rows(rs).flat_map(|r|std::iter::once(r).chain(rows(&r["items"]))){
        if target.get("sources").is_some_and(|v|!v.is_array()){return None;}
        for source in rows(&target["sources"]){
            let extent=position(units,source)?;
            if extent.0<s.1&&s.0<extent.1{
                // A malformed or overlapping binding is not proof of absence.
                if extent!=s||span(units,source)!=Some(s)||linked{return None;}
                linked=true;
            }
        }
    }
    Some(linked)
}
fn audited_relation_state(units:&[u16],rs:&Value,s:Span,task:&str,kind:&str)->Option<Option<Span>>{
    if !audited_source_bound(units,rs,s)?{return Some(None);}
    let anchor=if task=="recipient_ownership"{
        let original=String::from_utf16(&units[s.0..s.1]).ok()?;
        OwnerIndex::new(units,rs).owner(s,kind,&original)
    }else{item_relationship(units,rs,s,task)};
    anchor.map(Some)
}

fn reconcile_owner_audits(payload:&Value,units:&[u16],first:&Value,observations:&mut [Value])->Result<(),String>{
    let Some(events)=payload.get("recognitionAuditEvents")else{return Ok(());};
    let events=events.as_array().ok_or("정정 감사 목록 형식 오류")?;
    if events.len()>1000{return Err("주문별 정정 감사는 최대 1000건입니다.".into());}
    let snapshot=&payload["confirmationSnapshot"];
    let Some(id)=payload["id"].as_str().filter(|s|!s.is_empty())else{return Ok(());};
    let Some(confirmed)=payload["confirmedAt"].as_str()
        .filter(|at|snapshot["at"].as_str()==Some(*at))
        .and_then(|at|chrono::DateTime::parse_from_rfc3339(at).ok())else{return Ok(());};
    let raw=snapshot["raw"].as_str().unwrap_or("");
    let mut seen=BTreeMap::<&str,&Value>::new();
    let mut candidates=BTreeMap::<Span,Vec<(&Value,Value)>>::new();
    let mut ordered=Vec::new();
    for event in events{
        if event["orderId"].as_str()!=Some(id)||event["sourceRaw"].as_str()!=Some(raw)
            || &event["initialAnalysis"]!=first || event["context"]["schemaVersion"]!=1{continue;}
        let Some(at)=event["at"].as_str().and_then(|v|chrono::DateTime::parse_from_rfc3339(v).ok())else{continue;};
        if at>confirmed{continue;}
        let Some(audit_id)=event["id"].as_str().filter(|s|!s.is_empty())else{continue;};
        if let Some(old)=seen.insert(audit_id,event){
            if old!=event{return Err("동일 정정 감사 ID의 내용이 상충합니다.".into());}
            continue;
        }
        ordered.push((at,event));
        let extracted=super::corrections::extract(event)?;
        for candidate in rows(&extracted["candidates"]){
            if let Some(s)=span(units,&candidate["source"]){
                candidates.entry(s).or_default().push((event,candidate.clone()));
            }
        }
    }
    ordered.sort_by(|a,b|a.0.cmp(&b.0));
    let ordered=ordered.into_iter().map(|(_,event)|event).collect::<Vec<_>>();
    reconcile_field_audits(units,&first["recipients"],&snapshot["recipients"],&ordered,&candidates,observations);
    // The same audited transition machinery handles the three relation
    // tasks. Only a proven absence followed by an explicit binding can
    // contribute a positive fact without a negative one.
    if audit_coverage(payload)=="verified_manifest"{
        // Learn the easy, explicitly requested type choice first. The
        // existing document-review material is retained in the confirmed
        // order; the frozen residual and audited binding must match it.
        let review=&snapshot["data"]["documentReview"];
        let requested=if review["schemaVersion"]==1&&first["materialStates"].is_object(){
            let residual=rows(&first["unassigned"]).filter_map(Value::as_str).collect::<BTreeSet<_>>();
            let materials=rows(&review["materials"]).filter_map(|m|span(units,m)).collect::<BTreeSet<_>>();
            rows(&first["candidates"]).filter(|c|c["recipientId"].is_null()&&
                c["id"].as_str().is_some_and(|id|residual.contains(id))&&
                matches!(c["kind"].as_str(),Some("name"|"product")))
                .filter_map(|c|span(units,c)).filter(|s|materials.contains(s)).collect::<BTreeSet<_>>()
        }else{BTreeSet::new()};
        for o in observations.iter_mut().filter(|o|o["task"]=="type"&&
            o["outcome"]=="unresolved_evidence"&&o["initialFactVerified"]==false&&
            o["finalFactVerified"]==true&&o["sourceOnly"]!=true){
            let Some(s)=position(units,&o["source"]).filter(|s|requested.contains(s))else{continue;};
            let Some(role)=singleton(&o["finalCandidates"])else{continue;};
            // Restrict the first implementation to the observed
            // name/product rivalry, never to an arbitrary new value.
            let roles=rows(&o["sourceHypotheses"]).filter_map(Value::as_str).collect::<BTreeSet<_>>();
            if roles!=BTreeSet::from(["name","product"])||!roles.contains(role){continue;}
            let state=|rs:&Value|{
                if !audited_source_bound(units,rs,s)?{Some(None)}
                else{field_state(units,rs,s,"type").map(Some)}
            };
            let final_role=Some(role.to_owned());
            if state(&first["recipients"])!=Some(None)||state(&snapshot["recipients"])!=Some(final_role.clone()){continue;}
            let Some(chain)=verified_chain(&ordered,None,final_role,state)else{continue;};
            // A single explicit selection is enough. Do not try to
            // reconstruct disputed, released, or repeatedly changed roles.
            if chain.changes!=1{continue;}
            let event=chain.last_change;
            let mut choices=candidates.get(&s).into_iter().flatten().filter(|(e,c)|
                std::ptr::eq(*e,event)&&c["method"]=="explicit_binding"&&c["previousTarget"].is_null()&&
                matches!(c["kind"].as_str(),Some("type_change"|"unbound_assignment"))&&c["target"]["field"]==role);
            let Some((_,choice))=choices.next()else{continue;};
            if choices.next().is_some(){continue;}
            let cell=&choice["target"];
            let Some(selected)=audit_target(units,&event["afterRows"],cell,s)else{continue;};
            let Some(final_target)=audit_target(units,&snapshot["recipients"],cell,s)else{continue;};
            if role=="product"&&(selected["productId"].as_str().is_none_or(str::is_empty)||
                selected["productId"]!=final_target["productId"]){continue;}
            o["outcome"]=json!("explicit_correction_observed");
            o["reason"]=json!("verified_requested_type");
            o["positiveCandidates"]=o["finalCandidates"].clone();
            o["verifiedTransitionCount"]=json!(chain.changes);
        o["auditTransitionProof"]=json!(chain.transition_proof);
            if chain.same_client{
                o["auditClientId"]=event["context"]["clientId"].clone();
                o["auditClientSelection"]=event["context"]["clientSelection"].clone();
            }
        }
        for o in observations.iter_mut().filter(|v|matches!(v["task"].as_str(),
            Some("recipient_ownership"|"product_ownership"|"quantity_link"))&&
            v["initialAnchor"].is_null()&&v["initialCandidates"].is_null()&&
            v["outcome"]=="unresolved_evidence"){
            let Some(s)=position(units,&o["source"])else{continue;};
            let Some(b)=position(units,&o["finalAnchor"])else{continue;};
            let task=o["task"].as_str().unwrap_or("");
            let kind=o["sourceKind"].as_str().unwrap_or("");
            if singleton(&o["finalCandidates"]).is_none(){continue;}
            let state=|rs:&Value|audited_relation_state(units,rs,s,task,kind);
            if state(&first["recipients"])!=Some(None)||state(&snapshot["recipients"])!=Some(Some(b)){continue;}
            let Some(chain)=verified_chain(&ordered,None,Some(b),state)else{continue;};
            // All changes must be bound to the same original source and
            // exact audited destination; a missing/ambiguous snapshot
            // or a silent reassignment cannot supply a learning fact.
            let valid=ordered.iter().all(|event|{
                let before=state(&event["beforeRows"]);
                let after=state(&event["afterRows"]);
                if before==after{return true;}
                if !matches!(after,Some(Some(_))){return false;}
                candidates.get(&s).into_iter().flatten().filter(|(e,c)|{
                    let cell=&c["target"];
                    let field=cell["field"].as_str().unwrap_or("");
                    let target_kind=match task{
                        "recipient_ownership"=>cell["itemId"].is_null()&&
                            (field==kind||contact(field)&&contact(kind)),
                        "product_ownership"=>cell["itemId"].is_string()&&field=="product",
                        "quantity_link"=>cell["itemId"].is_string()&&field=="quantity",
                        _=>false,
                    };
                    std::ptr::eq(*e,*event)&&c["method"]=="explicit_binding"&&target_kind&&
                        (before!=Some(None)||(c["kind"]=="unbound_assignment"&&c["previousTarget"].is_null()))&&
                        audit_target(units,&event["afterRows"],cell,s).is_some()
                }).count()==1
            });
            if !valid{continue;}
            o["outcome"]=json!("explicit_correction_observed");
            o["reason"]=json!("verified_initial_binding");
            o["requiresReview"]=json!(false);
            o["positiveCandidates"]=o["finalCandidates"].clone();
            o["verifiedTransitionCount"]=json!(chain.changes);
        o["auditTransitionProof"]=json!(chain.transition_proof);
            if chain.same_client{
                o["auditClientId"]=chain.last_change["context"]["clientId"].clone();
                o["auditClientSelection"]=chain.last_change["context"]["clientSelection"].clone();
            }
        }
    }
    for o in observations.iter_mut().filter(|v|matches!(v["task"].as_str(),Some("product_ownership"|"quantity_link"))){
        let Some(s)=position(units,&o["source"])else{continue;};
        let task=o["task"].as_str().unwrap_or("");
        let field=if task=="product_ownership"{"product"}else{"quantity"};
        let state=|rs:&Value|item_relationship(units,rs,s,task);
        let Some(a)=position(units,&o["initialAnchor"])else{continue;};
        let Some(b)=position(units,&o["finalAnchor"])else{continue;};
        let entries=candidates.get(&s).into_iter().flatten().filter(|(_,c)|
            c["method"]=="explicit_binding"&&c["target"]["field"]==field).collect::<Vec<_>>();
        if o["outcome"]=="unchanged_observed"{
            if !entries.is_empty()||ordered.iter().any(|e|state(&e["beforeRows"])!=Some(a)||state(&e["afterRows"])!=Some(a)){
                o["outcome"]=json!("changed_requires_review");
                o["eligibleForCandidateLearning"]=json!(false);o["requiresReview"]=json!(true);
            }
            continue;
        }
        if o["outcome"]!="changed_requires_review"||a==b
            ||singleton(&o["initialCandidates"]).is_none()||singleton(&o["finalCandidates"]).is_none()
            ||o["initialCandidates"]==o["finalCandidates"]{continue;}
        let Some(chain)=verified_chain(&ordered,a,b,state)else{continue;};
        if !ordered.iter().all(|event|{
            if state(&event["beforeRows"])==state(&event["afterRows"]){return true;}
            entries.iter().filter(|(e,c)|std::ptr::eq(*e,*event)
                &&c["target"]["itemId"].is_string()
                &&audit_target(units,&event["afterRows"],&c["target"],s).is_some()).count()==1
        }){continue;}
        o["outcome"]=json!("explicit_correction_observed");
        o["requiresReview"]=json!(false);
        o["negativeCandidates"]=o["initialCandidates"].clone();
        o["positiveCandidates"]=o["finalCandidates"].clone();
        o["auditTransitionProof"]=json!(chain.transition_proof);
        if chain.same_client{
            o["auditClientId"]=chain.last_change["context"]["clientId"].clone();
            o["auditClientSelection"]=chain.last_change["context"]["clientSelection"].clone();
        }
    }
    for observation in observations.iter_mut().filter(|v|v["task"]=="recipient_ownership"){
        let Some(s)=position(units,&observation["source"])else{continue;};
        let entries=candidates.get(&s).into_iter().flatten()
            .filter(|(_,c)|c["method"]=="explicit_binding").collect::<Vec<_>>();
        let kind=observation["sourceKind"].as_str().unwrap_or("");
        let original=String::from_utf16_lossy(&units[s.0..s.1]);
        let state=|rs:&Value|OwnerIndex::new(units,rs).owner(s,kind,&original);
        if observation["outcome"]=="unchanged_observed"{
            let initial=position(units,&observation["initialAnchor"]);
            if entries.is_empty()&&initial.is_some()&&!ordered.iter().any(|e|
                state(&e["beforeRows"])!=initial||state(&e["afterRows"])!=initial){continue;}
            // An explicit intervention (including a reverted edit) is not
            // an untouched observation. Do not count it as weak success.
            observation["outcome"]=json!("changed_requires_review");
            observation["eligibleForCandidateLearning"]=json!(false);
            observation["requiresReview"]=json!(true);
            observation["reason"]=json!("explicit_intervention_without_final_change");
            continue;
        }
        if observation["reason"]!="different_verified_anchor"||
            singleton(&observation["initialCandidates"]).is_none()||
            singleton(&observation["finalCandidates"]).is_none()||
            observation["initialCandidates"]==observation["finalCandidates"]{continue;}
        let (Some(initial),Some(final_anchor))=(position(units,&observation["initialAnchor"]),
            position(units,&observation["finalAnchor"]))else{continue;};
        let Some(chain)=verified_chain(&ordered,initial,final_anchor,state)else{continue;};
        // Every owner transfer must have an explicit source-binding audit.
        let mut valid=true;
        for &event in &ordered{
            if state(&event["beforeRows"])==state(&event["afterRows"]){continue;}
            let matching=entries.iter().filter(|(e,c)|
                std::ptr::eq(*e,event)&&audit_target(units,&event["afterRows"],&c["target"],s).is_some()
                && c["target"]["itemId"].is_null()
                && c["target"]["field"].as_str().is_some_and(|field|kind==field||contact(kind)&&contact(field)))
                .count();
            if matching!=1{valid=false;break;}
        }
        if !valid{continue;}
        let mut last=entries.into_iter().filter(|(event,_)|std::ptr::eq(*event,chain.last_change));
        let Some((event,candidate))=last.next()else{continue;};
        if last.next().is_some(){continue;}
        let cell=&candidate["target"];
        let field=cell["field"].as_str().unwrap_or("");
        if cell["itemId"].is_string() || !(kind==field||contact(kind)&&contact(field)){continue;}
        let new=OwnerIndex::new(units,&event["afterRows"]);
        let Some(target_id)=cell["recipientId"].as_str().filter(|s|!s.is_empty())else{continue;};
        let mut targets=rows(&event["afterRows"]).enumerate()
            .filter(|(_,r)|r["id"].as_str()==Some(target_id));
        let Some((target_index,_))=targets.next()else{continue;};
        if targets.next().is_some()||new.unique_anchor(target_index)!=Some(final_anchor){continue;}
        observation["outcome"]=json!("explicit_correction_observed");
        observation["reason"]=json!("verified_explicit_owner_reassignment");
        
        observation["requiresReview"]=json!(false);
        observation["negativeCandidates"]=observation["initialCandidates"].clone();
        observation["positiveCandidates"]=observation["finalCandidates"].clone();
        // Client-specific evidence must additionally match the audited client.
        observation["verifiedTransitionCount"]=json!(chain.changes);
        observation["auditTransitionProof"]=json!(chain.transition_proof);
        if chain.same_client{
            observation["auditClientId"]=event["context"]["clientId"].clone();
            observation["auditClientSelection"]=event["context"]["clientSelection"].clone();
        }
    }
    Ok(())
}

// The frozen manifest is the authority for which audit rows belong to
// this confirmation. Old orders lack it; their comparisons remain diagnostic
// and must not be treated as verified durable training evidence.
fn audit_coverage(payload:&Value)->&'static str{
    let baseline=&payload["confirmationSnapshot"]["recognitionBaseline"];
    let Some(events)=payload["recognitionAuditEvents"].as_array()else{return "missing_history";};
    let Some(manifest)=baseline.get("auditEventIds")else{return "legacy_unverified";};
    let Some(ids)=manifest.as_array()else{return "invalid_manifest";};
    let expected=ids.iter().filter_map(Value::as_str).collect::<BTreeSet<_>>();
    if expected.len()!=ids.len()||expected.iter().any(|id|id.trim().is_empty()){
        return "invalid_manifest";
    }
    let Some(confirmed)=payload["confirmedAt"].as_str()
        .and_then(|v|chrono::DateTime::parse_from_rfc3339(v).ok())else{return "invalid_manifest";};
    let mut actual=BTreeSet::new();
    for event in events{
        if event["orderId"]!=payload["id"] ||
            event["sourceRaw"]!=payload["confirmationSnapshot"]["raw"]{continue;}
        let Some(at)=event["at"].as_str().and_then(|v|chrono::DateTime::parse_from_rfc3339(v).ok())
            else{return "incomplete_history";};
        if at>confirmed{continue;}
        // A previous analysis of identical raw text cannot be silently
        // treated as an untouched observation.
        if event["initialAnalysis"]!=baseline["initialAnalysis"]||event["context"]["schemaVersion"]!=1{
            return "incomplete_history";
        }
        let Some(id)=event["id"].as_str()else{return "incomplete_history";};
        actual.insert(id);
    }
    if actual==expected{"verified_manifest"}else{"incomplete_history"}
}

// Diagnostic-only resource guard. Never truncate a source or an audit chain
// and then count it as a complete observation.
fn check_comparison_budget(payload:&Value,raw:&str,first:&Value,final_rows:&Value)->Result<(),String>{
    const LIMIT:&str="학습 진단 처리 한도 초과: 주문 또는 감사 범위를 분할하세요.";
    if raw.len()>128*1024{return Err(LIMIT.into());}
    let row_weight=|rs:&Value|->usize{
        rows(rs).map(|r|1usize.saturating_add(rows(&r["sources"]).count())
            .saturating_add(rows(&r["items"]).map(|i|
                1usize.saturating_add(rows(&i["sources"]).count())).fold(0usize,usize::saturating_add)))
            .fold(0usize,usize::saturating_add)
    };
    let events=rows(&payload["recognitionAuditEvents"]);
    let mut total=row_weight(&first["recipients"]).saturating_add(row_weight(final_rows));
    if let Some(live)=payload.get("currentRecipients"){
        total=total.saturating_add(row_weight(live));
        let edits=payload["postConfirmationEdits"].as_array().ok_or("확정 후 정정 이력 형식 오류")?;
        if edits.len()>1000{return Err(LIMIT.into());}
        for e in edits{
            total=total.saturating_add(row_weight(&e["before"])).saturating_add(row_weight(&e["after"]));
        }
    }
    let candidates=rows(&first["candidates"]).count();
    let traces=rows(&first["recipientOwnerTrace"]["decisions"]).count();
    let source_evidence=&first["documentStructure"]["learningSourceEvidence"];
    let evidence_count=["occurrences","boundaries","relations"].iter().map(|key|
        rows(&source_evidence[*key]).count()).fold(0usize,usize::saturating_add);
    // Never truncate a proof list and then treat the surviving rival as unique.
    if candidates>4096||traces>4096||total>16384||evidence_count>100_000{return Err(LIMIT.into());}
    let mut count=0usize;
    for event in events{
        count+=1;
        total=total.saturating_add(row_weight(&event["beforeRows"])).saturating_add(row_weight(&event["afterRows"]));
        if count>1000||total>100_000{return Err(LIMIT.into());}
    }
    // Bound repeated source/row scans and document-local candidate searches.
    if total.saturating_mul(candidates.saturating_add(traces).max(1))>16_000_000
        || total.saturating_mul(raw.len())>64*1024*1024{return Err(LIMIT.into());}
    Ok(())
}

// Compare task-specific evidence, never a whole order. Later edits are
// not verified recognition corrections, even when the value is restored.
fn observation_state(units:&[u16],rs:&Value,s:Span,task:&str,kind:&str)->Option<Value>{
    let (target,field)=unique_source_target(units,rs,s)?;
    let product=||json!([target["productId"],target["name"]]);
    let quantity=||json!([target["quantity"],target["quantityConfirmed"]]);
    match task{
        // This function revalidates an already eligible frozen observation,
        // not an initial source-to-value assertion. An exact unique source
        // may retain its role when its value is edited. Lost/reassigned
        // source links still invalidate the observation.
        "type"=>Some(json!(field)),
        "product"=>Some(json!([field_state(units,rs,s,task)?,product()])),
        "variant"=>Some(json!([field_state(units,rs,s,task)?,product(),target["color"]])),
        "quantity"=>Some(json!([field_state(units,rs,s,task)?,quantity()])),
        "recipient_ownership"=>{
            let original=String::from_utf16(&units[s.0..s.1]).ok()?;
            let owner=OwnerIndex::new(units,rs).owner(s,kind,&original)?;
            Some(json!([owner,field,target[field]]))
        },
        "product_ownership"|"quantity_link"=>Some(json!(item_relationship(units,rs,s,task)?)),
        _=>None
    }
}
// Extra business-value protection for an already independently eligible
// observation. The original resolution/anchor comparison remains separate.
// A partial address link does not establish the truth of the entire field.
#[cfg(test)]
pub(super) fn protected_business_value(units:&[u16],rs:&Value,o:&Value)->Option<Value>{
    protected_business_value_indexed(units,rs,o,&mut None)
}
fn protected_delivery_value(kind:&str,link:&Link<'_>,original:&str)->Option<Value>{
    if kind=="address"&&link.field=="address"{
        let normalize=super::address_relation::normalize;
        let actual=normalize(link.value);
        if actual!=normalize(original){
            static PHONE:std::sync::OnceLock<regex::Regex>=std::sync::OnceLock::new();
            let normalized=super::address_text_candidate(original,0,PHONE.get_or_init(super::phone_regex))?;
            if normalize(&normalized.value)!=actual{return None;}
        }
        Some(json!(["address",actual]))
    }else if contact(kind)&&contact(link.field){
        Some(json!(["contact",link.value.chars().filter(char::is_ascii_digit).collect::<String>()]))
    }else{None}
}
// Share the existing owner proof between the old resolution and exact
// value checks; the index belongs only to this one frozen/replayed result.
pub(super) fn protected_replay<'a>(units:&[u16],result:&'a Value,o:&Value,expected:Option<&Value>,
    owners:&mut Option<OwnerIndex<'a>>)->(bool,bool){
    let (resolution,exact)=protected_replay_resolution(units,result,o,expected,owners);
    (resolution==Some(true),exact)
}
// Preserve unresolved versus wrong for feature-fit denominators.
pub(super) fn protected_replay_resolution<'a>(units:&[u16],result:&'a Value,o:&Value,expected:Option<&Value>,
    owners:&mut Option<OwnerIndex<'a>>)->(Option<bool>,bool){
    let rs=&result["recipients"];
    if o["task"]=="recipient_ownership"{
        let Some(s)=position(units,&o["source"])else{return (None,false);};
        let Some(kind)=o["sourceKind"].as_str()else{return (None,false);};
        let Ok(original)=String::from_utf16(&units[s.0..s.1])else{return (None,false);};
        let Some((anchor,link,unique))=owners.get_or_insert_with(||OwnerIndex::new(units,rs))
            .owner_link(s,kind,&original)else{return (None,false);};
        let correct=Some(anchor)==position(units,&o["finalAnchor"]);
        let exact=correct&&unique&&expected.is_some_and(|value|
            protected_delivery_value(kind,link,&original).as_ref()==Some(value));
        return (Some(correct),exact);
    }
    let resolution=replay_resolution(units,result,o);
    let exact=resolution==Some(true)&&expected.is_some_and(|value|
        protected_business_value_indexed(units,rs,o,owners).as_ref()==Some(value));
    (resolution,exact)
}
pub(super) fn protected_business_value_indexed<'a>(units:&[u16],rs:&'a Value,o:&Value,
    owners:&mut Option<OwnerIndex<'a>>)->Option<Value>{
    let s=position(units,&o["source"])?;
    let task=o["task"].as_str()?;
    let compact=super::address_relation::normalize;
    match task{
        "variant"=>{
            let (target,field)=unique_source_target(units,rs,s)?;
            if field!="product"{return None;}
            let features=option_target(target)?;
            let product=target["productId"].as_str().filter(|v|!v.is_empty())?;
            let actual_color=target["color"].as_str().filter(|v|!v.trim().is_empty()&&*v!="색상 미표기")
                .map(super::model::norm_color);
            let mut labels=extra_option_labels(target).iter().map(|v|compact(v)).collect::<Vec<_>>();
            labels.sort_unstable();
            Some(json!([product,features.color,features.configuration,actual_color,labels]))
        },
        "recipient_ownership"=>{
            let kind=o["sourceKind"].as_str()?;
            let original=String::from_utf16(&units[s.0..s.1]).ok()?;
            let (_,link,unique)=owners.get_or_insert_with(||OwnerIndex::new(units,rs))
                .owner_link(s,kind,&original)?;
            // Preserve unique_source_target's stronger exact-value
            // eligibility, without a second scan of the same links.
            if !unique{return None;}
            protected_delivery_value(kind,link,&original)
        },
        _=>None
    }
}
fn revalidate_later_edits(payload:&Value,units:&[u16],observations:&mut [Value],approval:bool)->Result<(),String>{
    let Some(live)=payload.get("currentRecipients")else{return Ok(());};
    let frozen=&payload["confirmationSnapshot"]["recipients"];
    let edits=payload["postConfirmationEdits"].as_array().ok_or("확정 후 정정 이력 형식 오류")?;
    if !live.is_array()||edits.len()>1000||edits.iter().any(|e|
        !e["before"].as_array().is_some_and(|r|r.len()==1)
        ||!e["after"].as_array().is_some_and(|r|r.len()==1)){
        return Err("확정 후 정정 이력 형식 오류".into());
    }
    let mut owners=None;
    for o in observations.iter_mut().filter(|o|o["eligibleForCandidateLearning"]==true){
        let mut confirmed_changes=BTreeSet::new();
        let valid=position(units,&o["source"]).is_some_and(|s|{
            let task=o["task"].as_str().unwrap_or("");
            let kind=o["sourceKind"].as_str().unwrap_or("");
            let state=|rs:&Value|observation_state(units,rs,s,task,kind);
            let before=state(frozen);
            let mut unchanged=before.is_some()&&before==state(live);
            for edit in edits{
                let prior=state(&edit["before"]);
                let next=state(&edit["after"]);
                if prior==next{continue;}
                unchanged=false;
                // Only a known frozen fact and a committed row transition
                // can prove a change. An ambiguous target is not deletion.
                let old_row=&edit["before"][0];
                let new_row=&edit["after"][0];
                if before.is_none()||prior!=before||
                    old_row["id"].as_str().is_none_or(str::is_empty)||old_row["id"]!=new_row["id"]{continue;}
                let removed=next.is_none()&&new_row["items"].is_array()&&
                    std::iter::once(new_row).chain(rows(&new_row["items"])).all(|target|
                        target["sources"].as_array().is_some_and(|sources|sources.iter().all(|source|
                            position(units,source).is_some_and(|p|p!=s))));
                if approval&&(next.is_some()||removed){
                    if let Some(id)=edit["eventId"].as_str().filter(|v|!v.is_empty()){
                        confirmed_changes.insert(id);
                    }
                }
            }
            unchanged
        });
        if !valid{
            // Bind the actual original observation, not just its occurrence
            // or a boolean produced by a later edit.
            if !confirmed_changes.is_empty(){
                let proof=(||->Result<Value,String>{
                    let digest=super::learning_profile::evidence_observation(o,false,None,2)?;
                    let legacy=super::learning_profile::evidence_observation(o,false,None,1)?;
                    let protected=if o["finalFactVerified"]==true{
                        let exact=protected_business_value_indexed(units,frozen,o,&mut owners);
                        Some(super::learning_profile::evidence_observation(o,true,exact.as_ref(),2)?)
                    }else{None};
                    Ok(json!({"events":confirmed_changes,"digest":digest,"legacyDigest":legacy,"protectedDigest":protected}))
                })();
                // Failure to produce extra approval evidence cannot discard
                // the independently verified ordinary correction result.
                if let Ok(proof)=proof{o["confirmedUsedFactChange"]=proof;}
            }
            o["outcome"]=json!("changed_requires_review");
            o["eligibleForCandidateLearning"]=json!(false);
            o["requiresReview"]=json!(true);
            o["reason"]=json!("post_confirmation_edit_requires_review");
            if let Some(object)=o.as_object_mut(){
                object.remove("positiveCandidates");object.remove("negativeCandidates");
            }
        }
    }
    Ok(())
}

// Common source-role evidence is a discovery record, not a frozen
// classification. Preserve ambiguity: a unique hard boundary may
// corroborate a correction, but the old or new selected role is never
// used to resolve competing lexical occurrences.
fn evidence_role(kind:&str)->Option<&'static str>{
    match kind{
        "name"=>Some("name"),
        "address"|"address_detail"=>Some("address"),
        "phone"|"mobile"|"contact_lexical"=>Some("contact"),
        // Type rivals enter ambiguity checks but not identity anchors.
        "product"|"registered"|"alias"|"semantic"|"product_type"=>Some("product"),
        "quantity"=>Some("quantity"),
        "note"|"dispatch"=>Some("note"),
        "configuration"|"color"|"postcode"|"excluded"=>Some("other"),
        _=>None,
    }
}
// Index interval unions per role once. Eligibility checks must not
// rescan every original candidate for each learning observation.
struct RoleEvidenceIndex{
    exact:BTreeMap<Span,BTreeSet<&'static str>>,
    coverage:BTreeMap<&'static str,Vec<Span>>,
}
impl RoleEvidenceIndex{
    fn new(exact:BTreeMap<Span,BTreeSet<&'static str>>)->Self{
        let mut coverage=BTreeMap::<&'static str,Vec<Span>>::new();
        for (&s,roles) in &exact{
            for &role in roles{
                let spans=coverage.entry(role).or_default();
                if let Some(last)=spans.last_mut().filter(|last|s.0<=last.1){
                    last.1=last.1.max(s.1);
                }else{spans.push(s);}
            }
        }
        Self{exact,coverage}
    }
    fn conflicts(&self,s:Span,role:&str)->bool{
        self.coverage.iter().filter(|(r,_)|**r!=role&&
            !super::address_contact_compatible(r,role)).any(|(_,spans)|{
            let at=spans.partition_point(|p|p.1<=s.0);
            spans.get(at).is_some_and(|p|p.0<s.1)
        })
    }
    fn exact_role(&self,s:Span,role:&str)->bool{
        self.exact.get(&s).is_some_and(|rs|rs.len()==1&&rs.contains(role))
    }
}
struct LearningSourceEvidence{
    available:bool,
    candidates:RoleEvidenceIndex,
    boundaries:RoleEvidenceIndex,
    lexical_contacts:BTreeSet<Span>,
    relations:BTreeMap<(Span,String),BTreeSet<Span>>,
    isolated:Vec<Span>,
}
impl LearningSourceEvidence{
    fn new(units:&[u16],first:&Value)->Self{
        let wire=&first["documentStructure"]["learningSourceEvidence"];
        let available=wire["version"].as_u64()==Some(super::features::LEARNING_SOURCE_EVIDENCE_VERSION)&&["occurrences","boundaries","relations"].iter()
            .all(|key|wire[*key].is_array())&&first["recognitionComplete"]!=false&&
            ["occurrences","boundaries"].iter().all(|key|
                rows(&wire[*key]).all(|v|position(units,v).is_some()&&v["kind"].is_string()))&&
            rows(&wire["relations"]).all(|v|position(units,&v["source"]).is_some()&&
                position(units,&v["target"]).is_some()&&v["task"].is_string());
        let index=|key:&str|{
            let mut out=BTreeMap::<Span,BTreeSet<&'static str>>::new();
            for v in rows(&wire[key]){
                let Some(s)=position(units,v)else{continue;};
                let Some(role)=v["kind"].as_str().and_then(evidence_role)else{continue;};
                out.entry(s).or_default().insert(role);
            }
            out
        };
        let mut relations=BTreeMap::<(Span,String),BTreeSet<Span>>::new();
        for v in rows(&wire["relations"]){
            let (Some(s),Some(t),Some(task))=(position(units,&v["source"]),
                position(units,&v["target"]),v["task"].as_str())else{continue;};
            if matches!(task,"recipient_ownership"|"product_ownership"|"quantity_link"){
                relations.entry((s,task.to_owned())).or_default().insert(t);
            }
        }
        let isolated=rows(&first["senderIsolationSpans"]).chain(
            // Releasing a sender is a manual intervention, not an
            // untouched recipient-training sample. Preserve other spans.
            rows(if first["senderReview"]["released"]==true{
                &first["senderReview"]["spans"]
            }else{&Value::Null})).filter_map(|v|position(units,v)).collect();
        let lexical_contacts=rows(&wire["occurrences"]).filter(|v|matches!(v["kind"].as_str(),Some("phone"|"mobile")))
            .filter_map(|v|position(units,v)).collect();
        Self{available,candidates:RoleEvidenceIndex::new(index("occurrences")),
            boundaries:RoleEvidenceIndex::new(index("boundaries")),lexical_contacts,relations,isolated}
    }
    fn isolated(&self,s:Span)->bool{
        self.isolated.iter().any(|&(a,b)|a<s.1&&s.0<b)
    }
    fn conflicting_boundary(&self,s:Span,role:&str)->bool{
        self.available&&self.boundaries.conflicts(s,role)
    }
    fn supports_role(&self,s:Span,kind:&str)->bool{
        let Some(role)=evidence_role(kind)else{return false;};
        if !self.available||role=="other"||self.isolated(s)||self.conflicting_boundary(s,role){return false;}
        if self.boundaries.exact_role(s,role){return true;}
        // Without a hard boundary, require the exact source role and
        // no overlapping rival role. No score, distance, or first winner.
        // A lexical-only contact is a rival, never positive proof.
        (role!="contact"||self.lexical_contacts.contains(&s))&&
            self.candidates.exact_role(s,role)&&!self.candidates.conflicts(s,role)
    }
    // A missing proof is not a contradiction. A unique, independently
    // supported rival is a contradiction for weak and strong alike.
    fn contradicts_relation(&self,s:Span,task:&str,target:Span,kind:&str)->bool{
        let Some(targets)=self.relations.get(&(s,task.to_owned())).filter(|_|self.available)else{return false;};
        if targets.len()!=1||targets.contains(&target){return false;}
        targets.iter().any(|&rival|self.supports_relation(s,task,rival,kind))
    }
    fn supports_relation(&self,s:Span,task:&str,target:Span,kind:&str)->bool{
        if !self.supports_role(s,kind)||self.isolated(target){return false;}
        let target_kind=if task=="quantity_link"{"product"}else{"name"};
        self.supports_role(target,target_kind)&&
            self.relations.get(&(s,task.to_owned())).is_some_and(|targets|
                targets.len()==1&&targets.contains(&target))
    }
}
fn withhold(o:&mut Value,reason:&str){
    o["outcome"]=json!("changed_requires_review");
    o["eligibleForCandidateLearning"]=json!(false);
    o["requiresReview"]=json!(true);
    o["reason"]=json!(reason);
    if let Some(v)=o.as_object_mut(){v.remove("positiveCandidates");v.remove("negativeCandidates");}
}
// One eligibility gate before every consumer, including derived
// sequence/distance/repeat evidence. Do not invalidate an unrelated
// value or type merely because an ownership change lacks support.
fn verify_learning_sources(units:&[u16],first:&Value,observations:&mut [Value]){
    let evidence=LearningSourceEvidence::new(units,first);
    for o in observations.iter_mut(){
        let Some(s)=position(units,&o["source"])else{withhold(o,"invalid_learning_source");continue;};
        let task=o["task"].as_str().unwrap_or("");
        let corrected=o["outcome"]=="explicit_correction_observed";
        let kind=if task=="type"{singleton(&o["finalCandidates"]).or_else(||singleton(&o["sourceHypotheses"])).unwrap_or("")}
            else if matches!(task,"product"|"variant"|"product_ownership"){"product"}
            else if matches!(task,"quantity"|"quantity_link"){"quantity"}
            else{o["sourceKind"].as_str().unwrap_or("")};
        let anchor=position(units,&o["finalAnchor"]);
        let relation=matches!(task,"recipient_ownership"|"product_ownership"|"quantity_link");
        let isolated=evidence.isolated(s)||anchor.is_some_and(|t|evidence.isolated(t));
        let boundary_conflict=evidence_role(kind).is_some_and(|r|evidence.conflicting_boundary(s,r));
        let relation_conflict=relation&&anchor.is_some_and(|t|evidence.contradicts_relation(s,task,t,kind));
        let support=if relation{anchor.is_some_and(|t|evidence.supports_relation(s,task,t,kind))}
            else{evidence.supports_role(s,kind)};
        // Assess every observation. This is diagnostic for a missing
        // before fact or audit chain; it cannot create a negative vote.
        let requested_choice=task=="type"&&corrected&&evidence.available&&
            o["reason"]=="verified_requested_type";
        let source_status=if isolated{"isolated"}else if boundary_conflict||relation_conflict{"contradicted"}
            else if requested_choice{"user_confirmed"}else if support{"supported"}else{"unproven"};
        let candidate=matches!(o["outcome"].as_str(),Some("unchanged_observed"|"explicit_correction_observed"))
            &&o["sourceOnly"]!=true;
        let value_proven=matches!(task,"product"|"variant"|"quantity");
        let targets=if relation&&evidence.available{
            evidence.relations.get(&(s,task.to_owned())).into_iter().flatten()
                .filter(|&&t|evidence.supports_relation(s,task,t,kind))
                .copied().map(span_json).collect::<Vec<_>>()
        }else{Vec::new()};
        o["eligibleForCandidateLearning"]=json!(false);
        if candidate{
            if isolated{withhold(o,"isolated_sender_source");}
            else if boundary_conflict{withhold(o,"conflicting_source_boundary");}
            else if relation_conflict{withhold(o,"conflicting_source_relation");}
            else if corrected&&!support&&!value_proven&&!requested_choice{
                withhold(o,"independent_source_support_unavailable");
            }else{
                o["eligibleForCandidateLearning"]=json!(true);
                o["requiresReview"]=json!(false);
            }
        }
        o["sourceEvidenceStatus"]=json!(source_status);
        if relation{o["independentTargets"]=json!(targets);}
    }
}

pub(super) fn compare(payload:&Value)->Result<Value,String>{
    compare_inner(payload,false)
}
pub fn compare_for_approval(payload:&Value)->Result<Value,String>{
    compare_inner(payload,true)
}
fn compare_inner(payload:&Value,approval:bool)->Result<Value,String>{
    let snapshot=&payload["confirmationSnapshot"];
    let Some(raw)=snapshot["raw"].as_str().filter(|raw|!raw.trim().is_empty())
    else{return Ok(json!({"status":"unavailable","observations":[]}));};
    let baseline=&snapshot["recognitionBaseline"];
    let first=&baseline["initialAnalysis"];
    if baseline["schemaVersion"]!=1 || !first["recipients"].is_array()
        || !first["candidates"].is_array() || !snapshot["recipients"].is_array(){
        return Ok(json!({"status":"unavailable","observations":[]}));
    }
    check_comparison_budget(payload,raw,first,&snapshot["recipients"])?;
    let units=raw.encode_utf16().collect::<Vec<_>>();
    let (before,after)=source_facts(&units,first,&snapshot["recipients"]);
    let discovery=independent_source_facts(&units,first);
    let bound_relation_sources=relationship_sources(&before,&after);
    let mut relation_sources=bound_relation_sources.clone();
    for (key,values) in relationship_sources(&discovery,&Candidates::new()){
        relation_sources.entry(key).or_default().extend(values);
    }
    let keys=before.keys().chain(after.keys()).chain(discovery.keys()).copied().collect::<BTreeSet<_>>();
    let mut observations=Vec::new();
    for (position,task) in keys{
        let old=before.get(&(position,task));
        let new=after.get(&(position,task));
        let old_rows=&first["recipients"];
        let new_rows=&snapshot["recipients"];
        // Absence from the linked source index is already known.
        // Raw-only discovery may be large; do not rescan every order
        // row for candidates with no old or new source binding.
        let old_state=old.and_then(|_|field_state(&units,old_rows,position,task));
        let new_state=new.and_then(|_|field_state(&units,new_rows,position,task));
        let mut status;
        // The source union is diagnostic. Only independently linked
        // snapshot facts can establish the old and new selected values.
        // Multiple projected candidates must not veto a unique binding.
        if old_state.as_ref().is_some_and(|v|old.is_some_and(|cs|cs.contains(v)))&&
            new_state.as_ref().is_some_and(|v|new.is_some_and(|cs|cs.contains(v))){
            status=if old_state==new_state{"unchanged_observed"}else{"changed_requires_review"};
        }else{status="unresolved_evidence";}
        if task=="type" && old_state.as_deref().is_some_and(contact)
            && new_state.as_deref().is_some_and(contact) && old_state!=new_state{
            // Phone/mobile slots can change without a classification error.
            status="unresolved_evidence";
        }
        if task=="quantity"&&status=="unchanged_observed"{
            let qs=super::quantity::extract(&String::from_utf16_lossy(&units[position.0..position.1]));
            if qs.len()!=1||new_state.as_deref()!=Some(qs[0].value.to_string().as_str()){
                status="unresolved_evidence";
            }
        }
        if task=="variant"&&field_state(&units,old_rows,position,"product")!=
            field_state(&units,new_rows,position,"product"){status="unresolved_evidence";}
        if task=="variant"&&status=="unchanged_observed"&&
            unique_source_target(&units,old_rows,position).zip(unique_source_target(&units,new_rows,position))
                .is_none_or(|((a,_),(b,_))|a["color"]!=b["color"]){
            status="unresolved_evidence";
        }

        // A default option is not a verified source observation. Require
        // the written color and a single associated product for weak credit.
        if task=="variant"&&status=="unchanged_observed"{
            let final_rows=&snapshot["recipients"];
            let mut items=rows(final_rows).flat_map(|r|rows(&r["items"]))
                .filter(|i|rows(&i["sources"]).any(|src|src["field"]=="product"&&span(&units,src)==Some(position)));
            if items.next().is_none_or(|item|!verified_variant(&units,position,final_rows,item,None))
                || items.next().is_some(){status="unresolved_evidence";}
        }
        observations.push(json!({
            "source":{"start":position.0,"end":position.1},
            "task":task,
            "sourceHypotheses":discovery.get(&(position,task)),
            // Newly visible raw alternatives do not create a new vote
            // or inflate the existing diagnostics/structure counters.
            "sourceOnly":old.is_none()&&new.is_none(),
            "initialFactVerified":old_state.is_some(),"finalFactVerified":new_state.is_some(),
            "initialCandidates":old_state.as_ref().map(|v|vec![v]).map(|v|json!(v)).unwrap_or_else(||json!(old)),
            "finalCandidates":new_state.as_ref().map(|v|vec![v]).map(|v|json!(v)).unwrap_or_else(||json!(new)),
            "outcome":status,"eligibleForCandidateLearning":false,
            "requiresReview":status!="unchanged_observed"
        }));
    }
    let names=super::features::learning_target_spans(first,"name");
    let products=super::features::learning_target_spans(first,"product");
    observations.extend(owner_observations(&units,first,&snapshot["recipients"],&bound_relation_sources,&names));
    observations.extend(item_relationships_from_sources(&units,first,&snapshot["recipients"],&bound_relation_sources,&names,&products));
    // The absent binding is a fact from the same source index, not a
    // failed attempt to reconstruct a recipient/item from raw text.
    for ((s,task),kinds) in relation_sources{
        if bound_relation_sources.contains_key(&(s,task)){continue;}
        let kind=kinds.iter().next().filter(|_|kinds.len()==1);
        observations.push(json!({"source":span_json(s),"task":task,"sourceKind":kind,
            "sourceHypotheses":kinds,"initialAnchor":null,"finalAnchor":null,
            "initialCandidates":null,"finalCandidates":null,"outcome":"unresolved_evidence",
            "eligibleForCandidateLearning":false,"requiresReview":true}));
    }
    for o in &mut observations{
        let task=o["task"].as_str().unwrap_or("");
        if let Some(task)=match task{
            "recipient_ownership"=>Some("recipient_ownership"),
            "product_ownership"=>Some("product_ownership"),"quantity_link"=>Some("quantity_link"),_=>None,
        }{
            if let Some(s)=position(&units,&o["source"]){
                let source_only=!bound_relation_sources.contains_key(&(s,task));
                let has_initial=position(&units,&o["initialAnchor"]).is_some();
                let has_final=position(&units,&o["finalAnchor"]).is_some();
                o["sourceOnly"]=json!(source_only);
                o["initialFactVerified"]=json!(has_initial);
                o["finalFactVerified"]=json!(has_final);
            }
        }
    }
    reconcile_owner_audits(payload,&units,first,&mut observations)?;
    for o in &mut observations{
        let status=match o["outcome"].as_str(){
            Some("explicit_correction_observed")=>"verified_transition",
            Some("unchanged_observed")=>"unchanged_comparison",
            Some("changed_requires_review")=>"unverified_change",
            _=>"no_comparable_transition",
        };
        o["auditEvidenceStatus"]=json!(status);
    }
    verify_learning_sources(&units,first,&mut observations);
    // A routing default is not written SKU/variant evidence. Preserve
    // independent type, quantity and ownership observations. A genuine
    // source-grounded explicit correction remains subject to the existing audit.
    let default_positions=|recipients:&Value|{
        rows(recipients).flat_map(|row|rows(&row["items"]))
            .filter(|item|item["match"]["kind"]=="DEFAULT_BUSINESS")
            .flat_map(|item|rows(&item["sources"]))
            .filter(|source|source["field"]=="product")
            .filter_map(|source|span(&units,source)).collect::<BTreeSet<_>>()
    };
    let initial_defaults=default_positions(&first["recipients"]);
    let final_defaults=default_positions(&snapshot["recipients"]);
    for o in observations.iter_mut().filter(|o|o["eligibleForCandidateLearning"]==true
        &&matches!(o["task"].as_str(),Some("product"|"variant"))){
        if position(&units,&o["source"]).is_some_and(|s|final_defaults.contains(&s)
            ||(initial_defaults.contains(&s)&&o["outcome"]!="explicit_correction_observed")){
            withhold(o,"default_business_not_source_identity");
        }
    }
    revalidate_later_edits(payload,&units,&mut observations,approval)?;
    let coverage=audit_coverage(payload);
    if matches!(coverage,"invalid_manifest"|"incomplete_history") ||
        baseline.get("auditEventIds").is_some()&&coverage!="verified_manifest"{
        for o in &mut observations{
            if o["eligibleForCandidateLearning"]==true{
                o["outcome"]=json!("changed_requires_review");
                o["eligibleForCandidateLearning"]=json!(false);
                o["requiresReview"]=json!(true);
                o["reason"]=json!("audit_history_incomplete");
                if let Some(object)=o.as_object_mut(){
                    object.remove("positiveCandidates");
                    object.remove("negativeCandidates");
                }
            }
        }
    }
    Ok(json!({"status":"compared","auditCoverage":coverage,"observations":observations,
        "initialRecognition":first.get("recognitionContext"),
        "finalClientId":baseline.get("finalClientId"),
        "finalClientSelection":baseline.get("finalClientSelection")}))
}


#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn independent_discovery_does_not_invent_a_before_fact_or_vote(){
        let raw="709 2개";
        let first=json!({"recipients":[],"candidates":[],"documentStructure":{
            "learningSourceEvidence":{"version":super::super::features::LEARNING_SOURCE_EVIDENCE_VERSION,
                "occurrences":[{"start":0,"end":3,"kind":"registered"},{"start":4,"end":6,"kind":"quantity"}],
                "boundaries":[],"relations":[{"task":"quantity_link","source":{"start":4,"end":6},
                    "target":{"start":0,"end":3}}]}}});
        let order=json!({"confirmationSnapshot":{"raw":raw,"recipients":[],
            "recognitionBaseline":{"schemaVersion":1,"initialAnalysis":first}}});
        let result=compare(&order).unwrap();
        let type_obs=rows(&result["observations"]).filter(|o|o["task"]=="type").collect::<Vec<_>>();
        assert_eq!(type_obs.len(),2);
        assert!(type_obs.iter().all(|o|o["sourceOnly"]==true&&o["initialCandidates"].is_null()&&
            o["finalCandidates"].is_null()&&o["initialFactVerified"]==false&&
            o["eligibleForCandidateLearning"]==false&&o["sourceEvidenceStatus"]=="supported"));
        let q=rows(&result["observations"]).find(|o|o["task"]=="quantity_link").unwrap();
        assert_eq!(q["sourceOnly"],true);
        assert_eq!(q["independentTargets"],json!([{"start":0,"end":3}]));
        assert_eq!(q["eligibleForCandidateLearning"],false);
        assert!(q.get("negativeCandidates").is_none());
    }
    #[test]
    fn normalized_address_returns_match_without_accepting_changed_number(){
        let source="서울특별시 마포구 월드컵로 20";
        assert!(same_delivery_value("address","address",source,source));
        assert!(!same_delivery_value("address","address","서울특별시 마포구 월드컵로 21",source));
        let source="서울특별시 마포구 010-1234-5678 월드컵로 20";
        let phone=super::super::phone_regex();
        let normalized=super::super::address_text_candidate(source,0,&phone).unwrap();
        assert_eq!(normalized.span,(0,source.len()));
        assert!(same_delivery_value("address","address",&normalized.value,source));
        assert!(!same_delivery_value("address","address",&normalized.value.replace("20","21"),source));
    }
    #[test]
    fn all_role_transitions_share_the_relationship_source_union(){
        let roles=["name","address","phone","mobile","product","quantity","note"];
        let task=|r:&str|match r{
            "address"|"phone"|"mobile"=>Some("recipient_ownership"),
            "product"=>Some("product_ownership"),"quantity"=>Some("quantity_link"),_=>None
        };
        for old in roles{
            for new in roles{
                let mut before=Candidates::new();let mut after=Candidates::new();
                add(&mut before,(1,2),"type",old);add(&mut after,(1,2),"type",new);
                let sources=relationship_sources(&before,&after);
                let expected=[task(old),task(new)].into_iter().flatten().collect::<BTreeSet<_>>();
                assert_eq!(sources.keys().map(|(_,task)|*task).collect::<BTreeSet<_>>(),expected);
                // Collection does not assert eligibility or invent a
                // relationship on either side of a role transition.
                for (t,kind) in [(task(old),old),(task(new),new)]{
                    if let Some(t)=t{assert!(sources[&((1,2),t)].contains(kind));}
                }
            }
        }
    }
    #[test]
    fn independent_relation_contradiction_applies_to_weak_and_corrected_observations(){
        // Unit proof fixture: compare the same source facts against
        // different initial/final decisions, including no proof.
        let raw="A B 2개";
        let units=raw.encode_utf16().collect::<Vec<_>>();
        let mut first=json!({"documentStructure":{"learningSourceEvidence":{"version":super::super::features::LEARNING_SOURCE_EVIDENCE_VERSION,
            "occurrences":[{"start":0,"end":1,"kind":"registered"},
                {"start":2,"end":3,"kind":"registered"},{"start":4,"end":6,"kind":"quantity"}],
            "boundaries":[],"relations":[{"task":"quantity_link","source":{"start":4,"end":6},
                "target":{"start":2,"end":3}}]}}});
        let obs=|target:usize,corrected:bool|json!({
            "task":"quantity_link","sourceKind":"quantity","source":{"start":4,"end":6},
            "finalAnchor":{"start":target,"end":target+1},
            "initialCandidates":["previous:2"],"finalCandidates":[if target==0{"previous:2"}else{"previous"}],
            "outcome":if corrected{"explicit_correction_observed"}else{"unchanged_observed"},
            "eligibleForCandidateLearning":true});
        for corrected in [false,true]{
            let mut cases=[obs(0,corrected),obs(2,corrected)];
            verify_learning_sources(&units,&first,&mut cases);
            assert_eq!(cases[0]["eligibleForCandidateLearning"],false);
            assert_eq!(cases[0]["reason"],"conflicting_source_relation");
            assert_eq!(cases[1]["eligibleForCandidateLearning"],true);
        }
        let mut legacy=first.clone();
        legacy["documentStructure"]["learningSourceEvidence"]["version"]=json!(2);
        let mut previous=[obs(2,true)];
        verify_learning_sources(&units,&legacy,&mut previous);
        assert_eq!(previous[0]["eligibleForCandidateLearning"],false);
        assert_eq!(previous[0]["sourceEvidenceStatus"],"unproven");
        first["documentStructure"]["learningSourceEvidence"]["relations"]=json!([]);
        let mut cases=[obs(0,false),obs(2,true)];
        verify_learning_sources(&units,&first,&mut cases);
        assert_eq!(cases[0]["eligibleForCandidateLearning"],true);
        assert_eq!(cases[1]["eligibleForCandidateLearning"],false);
    }
    #[test]
    fn audited_unbound_relationships_contribute_only_verified_positive_facts(){
        let raw="수취인: 김가상 010-2345-6789 GT-1 수량: 2개";
        let state=json!({"products":[{"id":"pgt","code":"GT-1","name":"GT-1 / 기타 스탠드",
            "category":"기타","origin":"FACTORY","active":true,"variants":[{"id":"vgt","color":"Black"}]}],
            "aliases":[],"clients":[]});
        let analysis=super::super::analyze(raw,&state,None).unwrap();
        let source=|token:&str,field:&str|{
            let start=raw[..raw.find(token).unwrap()].encode_utf16().count();
            json!({"start":start,"end":start+token.encode_utf16().count(),"text":token,"field":field})
        };
        let name=source("김가상","name");
        let phone=source("010-2345-6789","mobile");
        let product=source("GT-1","product");
        let quantity=source("2개","quantity");
        let units=raw.encode_utf16().collect::<Vec<_>>();
        let full=json!([{"id":"r","name":"김가상","mobile":"010-2345-6789","sources":[name,phone],
            "items":[{"id":"i","name":"GT-1","productId":"pgt","quantity":2,"quantityConfirmed":true,
                "sources":[product,quantity]}]}]);
        for (task,src,target,field,value) in [
            ("recipient_ownership",&phone,&name,"mobile","010-2345-6789"),
            ("product_ownership",&product,&name,"product","GT-1"),
            ("quantity_link",&quantity,&product,"quantity","2")]{
            let extent=span(&units,src).unwrap();
            let anchor=span(&units,target).unwrap();
            assert!(LearningSourceEvidence::new(&units,&analysis).supports_relation(extent,task,anchor,field),
                "common source proof for {task}");
            let mut before=full.clone();
            match task{
                "recipient_ownership"=>{before[0]["sources"]=json!([name]);before[0]["mobile"]=json!("");},
                "product_ownership"=>{before[0]["items"]=json!([]);},
                _=>{before[0]["items"][0]["sources"]=json!([product]);
                    before[0]["items"][0]["quantity"]=Value::Null;
                    before[0]["items"][0]["quantityConfirmed"]=json!(false);}
            }
            let mut first=analysis.clone();
            first["recipients"]=before.clone();
            let mut block=src.clone();block["id"]=json!("b");
            let cell=json!({"recipientId":"r","itemId":if task=="recipient_ownership"{Value::Null}else{json!("i")},
                "field":field,"value":value});
            let order=json!({"id":"o","learningActive":true,"confirmedAt":"2026-01-01T00:01:00Z",
                "confirmationSnapshot":{"at":"2026-01-01T00:01:00Z","raw":raw,"recipients":full,
                    "recognitionBaseline":{"schemaVersion":1,"auditEventIds":["audit"],"initialAnalysis":first}},
                "recognitionAuditEvents":[{"id":"audit","orderId":"o","at":"2026-01-01T00:00:00Z",
                    "sourceRaw":raw,"initialAnalysis":first,"beforeRows":before,"afterRows":full,
                    "context":{"schemaVersion":1,"beforeClassification":{"blocks":[block],"assignments":{}},
                    "afterClassification":{"blocks":[block],"assignments":{"b":cell}}}}]});
            let extracted=super::super::corrections::extract(&order["recognitionAuditEvents"][0]).unwrap();
            assert!(rows(&extracted["candidates"]).any(|c|c["kind"]=="unbound_assignment"&&
                c["method"]=="explicit_binding"&&c["previousTarget"].is_null()),"{task}");
            let observation=|p:&Value|rows(&compare(p).unwrap()["observations"])
                .find(|o|o["task"]==task&&position(&units,&o["source"])==Some(extent)).unwrap().clone();
            let counts=|p:&Value|{
                let report=super::super::learning_context::summarize_confirmation(p).unwrap();
                let found=rows(&report["fieldContextStatistics"]).find(|r|
                    serde_json::from_str::<Value>(r["key"].as_str().unwrap()).unwrap()["task"]==task)
                    .map(|r|r["counts"].clone()).unwrap_or(Value::Null);
                found
            };
            let o=observation(&order);
            assert_eq!(o["initialAnchor"],Value::Null);
            assert_eq!(o["eligibleForCandidateLearning"],true,"{task}");
            assert_eq!(o["positiveCandidates"],json!(["previous"]));
            assert!(o.get("negativeCandidates").is_none());
            let c=counts(&order);
            assert_eq!(c["explicitPositiveCandidates"]["previous"],1);
            assert_eq!(c["explicitPositiveCandidateOrders"]["previous"],1);
            assert_eq!(c["explicitCorrectionCount"],1);
            assert_eq!(c["explicitNegativeCandidates"],json!({}));
            // No audit, no independent proof, or a stale prior assignment:
            // none is a verified initial unbound-to-bound transition.
            let mut missing=order.clone();missing["recognitionAuditEvents"]=json!([]);
            assert_eq!(observation(&missing)["eligibleForCandidateLearning"],false);
            let mut unsupported=order.clone();
            unsupported["confirmationSnapshot"]["recognitionBaseline"]["initialAnalysis"]
                ["documentStructure"]["learningSourceEvidence"]["relations"]=json!([]);
            unsupported["recognitionAuditEvents"][0]["initialAnalysis"]=
                unsupported["confirmationSnapshot"]["recognitionBaseline"]["initialAnalysis"].clone();
            assert_eq!(observation(&unsupported)["eligibleForCandidateLearning"],false);
            let mut stale=order.clone();
            stale["recognitionAuditEvents"][0]["context"]["beforeClassification"]["assignments"]["b"]=cell.clone();
            assert_eq!(observation(&stale)["eligibleForCandidateLearning"],false);
            // A linked but invalid prior source is not a known absence.
            let mut ambiguous=order.clone();
            let mut invalid=src.clone();invalid["text"]=json!("invalid source");
            ambiguous["confirmationSnapshot"]["recognitionBaseline"]["initialAnalysis"]["recipients"][0]["sources"]
                .as_array_mut().unwrap().push(invalid.clone());
            ambiguous["recognitionAuditEvents"][0]["beforeRows"][0]["sources"]
                .as_array_mut().unwrap().push(invalid);
            ambiguous["recognitionAuditEvents"][0]["initialAnalysis"]=
                ambiguous["confirmationSnapshot"]["recognitionBaseline"]["initialAnalysis"].clone();
            assert_eq!(observation(&ambiguous)["eligibleForCandidateLearning"],false);
            let mut edited=order.clone();
            edited["currentRecipients"]=before.clone();
            edited["postConfirmationEdits"]=json!([{"before":full,"after":before}]);
            assert_eq!(observation(&edited)["eligibleForCandidateLearning"],false);
            assert!(counts(&edited)["explicitPositiveCandidates"]["previous"].is_null());
            let mut cancelled=order.clone();cancelled["learningActive"]=json!(false);
            assert!(counts(&cancelled).is_null());
        }
    }
    #[test]
    fn common_analysis_proves_written_relationships_not_arbitrary_transfers(){
        let raw="송하인: 가상상사\n02-123-4567\n수취인: 김가상 010-2345-6789\nGT-1 수량: 2개\n\n수취인: 이가상 010-3456-7890\n709 수량: 3개";
        let state=json!({"products":[
            {"id":"pgt","code":"GT-1","name":"GT-1 / 기타 스탠드","category":"기타",
                "origin":"FACTORY","active":true,"variants":[{"id":"vgt","color":"Black"}]},
            {"id":"p709","code":"709","name":"709 / 타공 상판","category":"보면대",
                "origin":"FACTORY","active":true,"variants":[{"id":"v709","color":"Black"}]}
            ],"aliases":[],"clients":[]});
        let first=super::super::analyze(raw,&state,None).unwrap();
        let units=raw.encode_utf16().collect::<Vec<_>>();
        let evidence=LearningSourceEvidence::new(&units,&first);
        assert!(evidence.available);
        let at=|token:&str|{
            let start=raw[..raw.find(token).unwrap()].encode_utf16().count();
            (start,start+token.encode_utf16().count())
        };
        assert!(evidence.supports_role(at("김가상"),"name"));
        assert!(evidence.supports_relation(at("010-2345-6789"),"recipient_ownership",
            at("김가상"),"mobile"));
        assert!(!evidence.supports_relation(at("010-2345-6789"),"recipient_ownership",
            at("이가상"),"mobile"));
        assert!(evidence.supports_relation(at("2개"),"quantity_link",at("GT-1"),"quantity"));
        assert!(!evidence.supports_relation(at("2개"),"quantity_link",at("709"),"quantity"));
        assert!(!evidence.supports_role(at("02-123-4567"),"phone"));
    }
    #[test]
    fn unresolved_identity_does_not_erase_verified_count_value_or_item_link(){
        let raw="GT-1 3개";
        let units=raw.encode_utf16().collect::<Vec<_>>();
        let p=json!({"field":"product","start":0,"end":4,"text":"GT-1"});
        let q=json!({"field":"quantity","start":5,"end":7,"text":"3개"});
        let rs=json!([{"items":[{"id":"item","productId":null,"variantId":null,
            "quantity":3,"quantityConfirmed":true,"sources":[p,q]}]}]);
        assert_eq!(field_state(&units,&rs,(0,4),"product"),None);
        assert_eq!(field_state(&units,&rs,(0,4),"variant"),None);
        assert_eq!(field_state(&units,&rs,(5,7),"quantity"),Some("3".into()));
        assert_eq!(item_relationship(&units,&rs,(5,7),"quantity_link"),Some((0,4)));
        let mut unresolved=rs.clone();
        unresolved[0]["items"][0]["quantityConfirmed"]=json!(false);
        assert_eq!(field_state(&units,&unresolved,(5,7),"quantity"),None);
        assert_eq!(item_relationship(&units,&unresolved,(5,7),"quantity_link"),None);

        // Same variant ID and source can conceal a changed actual option.
        let raw="GT-1 Black";
        let units=raw.encode_utf16().collect::<Vec<_>>();
        let rs=json!([{"items":[{"productId":"p","variantId":"v","name":"GT-1 / Black","color":"Black",
            "sources":[{"field":"product","start":0,"end":4,"text":"GT-1"}]}]}]);
        let o=json!({"task":"variant","source":{"start":0,"end":4},"finalCandidates":["v"]});
        assert!(verified_variant(&units,(0,4),&rs,&rs[0]["items"][0],None));
        let expected=protected_business_value(&units,&rs,&o).unwrap();
        let mut display=rs.clone();
        display[0]["items"][0]["name"]=json!("GT-1 / 블랙");
        display[0]["items"][0]["color"]=json!("블랙");
        assert_eq!(protected_business_value(&units,&display,&o),Some(expected.clone()));
        let mut changed=rs.clone();
        changed[0]["items"][0]["name"]=json!("GT-1 / White");
        changed[0]["items"][0]["color"]=json!("White");
        assert_eq!(replay_resolution(&units,&json!({"recipients":changed}),&o),Some(true));
        assert_ne!(protected_business_value(&units,&changed,&o),Some(expected));
    }
    #[test]
    fn same_direction_quantity_reassignment_has_distinct_target_candidates(){
        let raw="가 A B 2개";
        let source=|token:&str,field:&str|{
            let start=raw[..raw.find(token).unwrap()].encode_utf16().count();
            json!({"start":start,"end":start+token.encode_utf16().count(),"text":token,"field":field})
        };
        let a=source("A","product");let b=source("B","product");let q=source("2개","quantity");
        let rows=json!([{"id":"r","name":"가","sources":[source("가","name")],"items":[
            {"id":"a","productId":"a","quantity":2,"quantityConfirmed":true,"sources":[a,q]},
            {"id":"b","productId":"b","sources":[b]}]}]);
        let mut final_rows=rows.clone();
        final_rows[0]["items"][0]["sources"]=json!([a]);
        final_rows[0]["items"][1]["sources"]=json!([b,q]);
        final_rows[0]["items"][1]["quantity"]=json!(2);
        final_rows[0]["items"][1]["quantityConfirmed"]=json!(true);
        let candidates=[(&a,"product"),(&b,"product"),(&q,"quantity")].into_iter()
            .map(|(s,kind)|json!({"start":s["start"],"end":s["end"],"text":s["text"],"kind":kind})).collect::<Vec<_>>();
        let first=json!({"recipients":rows,"candidates":candidates,
            "documentStructure":{"structuralSlots":[{"start":a["start"],"roles":8},{"start":b["start"],"roles":8}]}});
        let observations=item_relationship_observations(&raw.encode_utf16().collect::<Vec<_>>(),&first,&final_rows);
        let q=observations.iter().find(|o|o["task"]=="quantity_link").unwrap();
        assert_eq!(q["initialCandidates"],json!(["previous:2"]));
        assert_eq!(q["finalCandidates"],json!(["previous"]));
        assert_eq!(q["outcome"],"changed_requires_review");
        assert_eq!(q["eligibleForCandidateLearning"],false);
    }
    #[test]
    fn explicit_same_direction_reassignment_reaches_learning_statistics(){
        let raw="가 A B 2개";
        let source=|token:&str,field:&str|{
            let start=raw[..raw.find(token).unwrap()].encode_utf16().count();
            json!({"start":start,"end":start+token.encode_utf16().count(),"text":token,"field":field})
        };
        let a=source("A","product");let b=source("B","product");let q=source("2개","quantity");
        let name=source("가","name");
        let before=json!([{"id":"r","name":"가","sources":[name],"items":[
            {"id":"a","name":"A","productId":"a","quantity":2,"quantityConfirmed":true,"sources":[a,q]},
            {"id":"b","name":"B","productId":"b","sources":[b]}]}]);
        let mut after=before.clone();
        after[0]["items"][0]["sources"]=json!([a]);
        after[0]["items"][0]["quantity"]=Value::Null;
        after[0]["items"][0]["quantityConfirmed"]=json!(false);
        after[0]["items"][1]["sources"]=json!([b,q]);
        after[0]["items"][1]["quantity"]=json!(2);
        after[0]["items"][1]["quantityConfirmed"]=json!(true);
        let candidates=[(&name,"name"),(&a,"product"),(&b,"product"),(&q,"quantity")].into_iter()
            .map(|(s,kind)|json!({"start":s["start"],"end":s["end"],"text":s["text"],"kind":kind,"value":s["text"]})).collect::<Vec<_>>();
        let first=json!({"recipients":before,"candidates":candidates,
            "documentStructure":{"schemaVersion":2,"pattern":{"version":1,"roles":[1,8]},
                "slots":[],"repeats":[],"structuralSlots":[{"start":a["start"],"end":a["end"],"roles":8},
                    {"start":b["start"],"end":b["end"],"roles":8}],
                "learningSourceEvidence":{"version":super::super::features::LEARNING_SOURCE_EVIDENCE_VERSION,"occurrences":[
                    {"start":a["start"],"end":a["end"],"kind":"registered"},
                    {"start":b["start"],"end":b["end"],"kind":"registered"},
                    {"start":q["start"],"end":q["end"],"kind":"quantity"}],
                    "boundaries":[],"relations":[{"task":"quantity_link","source":q,"target":b}]}}});
        let mut block=q.clone();block["id"]=json!("q");
        let old_cell=json!({"recipientId":"r","itemId":"a","field":"quantity","value":"2"});
        let new_cell=json!({"recipientId":"r","itemId":"b","field":"quantity","value":"2"});
        let mut order=json!({"id":"o","learningActive":true,"confirmedAt":"2026-01-01T00:01:00Z",
            "confirmationSnapshot":{"at":"2026-01-01T00:01:00Z","raw":raw,"recipients":after,
                "recognitionBaseline":{"schemaVersion":1,"auditEventIds":["audit"],"initialAnalysis":first}},
            "recognitionAuditEvents":[{"id":"audit","orderId":"o","at":"2026-01-01T00:00:00Z",
                "sourceRaw":raw,"initialAnalysis":first,"beforeRows":before,"afterRows":after,
                "context":{"schemaVersion":1,"beforeClassification":{"blocks":[block],"assignments":{"q":old_cell}},
                    "afterClassification":{"blocks":[block],"assignments":{"q":new_cell}}}}]});
        let compare_result=compare(&order).unwrap();
        let q=rows(&compare_result["observations"]).find(|o|o["task"]=="quantity_link").unwrap();
        assert_eq!(q["outcome"],"explicit_correction_observed");
        assert_eq!(q["negativeCandidates"],json!(["previous:2"]));
        assert_eq!(q["positiveCandidates"],json!(["previous"]));
        let report=super::super::learning_context::summarize_confirmation(&order).unwrap();
        let row=rows(&report["fieldContextStatistics"]).find(|r|
            serde_json::from_str::<Value>(r["key"].as_str().unwrap()).unwrap()["task"]=="quantity_link").unwrap();
        assert_eq!(row["counts"]["explicitNegativeCandidates"]["previous:2"],1);
        assert_eq!(row["counts"]["explicitPositiveCandidates"]["previous"],1);
        // The exact same manual transfer and values must not learn
        // if the original source graph cannot corroborate the new link.
        let mut unsupported=order.clone();
        unsupported["confirmationSnapshot"]["recognitionBaseline"]["initialAnalysis"]
            ["documentStructure"]["learningSourceEvidence"]["relations"]=json!([]);
        unsupported["recognitionAuditEvents"][0]["initialAnalysis"]=
            unsupported["confirmationSnapshot"]["recognitionBaseline"]["initialAnalysis"].clone();
        let compared=compare(&unsupported).unwrap();
        let link=rows(&compared["observations"]).find(|o|o["task"]=="quantity_link").unwrap();
        assert_eq!(link["outcome"],"changed_requires_review");
        assert_eq!(link["eligibleForCandidateLearning"],false);
        assert!(link.get("positiveCandidates").is_none()&&link.get("negativeCandidates").is_none());
        let count=rows(&compared["observations"]).find(|o|o["task"]=="quantity").unwrap();
        assert_eq!(count["outcome"],"unchanged_observed");
        assert_eq!(count["eligibleForCandidateLearning"],true);
        order["recognitionAuditEvents"]=json!([]);
        assert!(rows(&super::super::learning_context::summarize_confirmation(&order).unwrap()["fieldContextStatistics"]).next().is_none());
    }
    #[test]
    fn later_quantity_change_retracts_only_related_verified_observations(){
        let raw="가 GT-1 2개";
        let source=|token:&str,field:&str|{
            let start=raw[..raw.find(token).unwrap()].encode_utf16().count();
            json!({"start":start,"end":start+token.encode_utf16().count(),"text":token,"field":field})
        };
        let name=source("가","name");let product=source("GT-1","product");let quantity=source("2개","quantity");
        let row=json!({"id":"r","name":"가","sources":[name],"items":[{"id":"i","name":"GT-1",
            "productId":"p","quantity":2,"quantityConfirmed":true,"sources":[product,quantity]}]});
        let mut changed=row.clone();changed["items"][0]["quantity"]=json!(3);
        let obs=|source:&Value,task:&str|json!({"source":source,"task":task,
            "outcome":"unchanged_observed","eligibleForCandidateLearning":true});
        for live in [&changed,&row]{
            let mut observations=vec![obs(&name,"type"),obs(&product,"product"),obs(&product,"product_ownership"),
                obs(&quantity,"quantity"),obs(&quantity,"quantity_link"),obs(&quantity,"type")];
            let payload=json!({"confirmationSnapshot":{"recipients":[row]},
                "currentRecipients":[live],"postConfirmationEdits":[{"before":[row],"after":[changed]}]});
            revalidate_later_edits(&payload,&raw.encode_utf16().collect::<Vec<_>>(),&mut observations,false).unwrap();
            assert!(observations[..3].iter().all(|o|o["eligibleForCandidateLearning"]==true));
            assert!(observations[3..5].iter().all(|o|o["eligibleForCandidateLearning"]==false
                &&o["outcome"]=="changed_requires_review"));
            assert_eq!(observations[5]["eligibleForCandidateLearning"],true);
        }
    }
    #[test]
    fn later_catalog_edits_preserve_independently_verified_item_relationships(){
        let raw="가 GT-1 2개 나";
        let units=raw.encode_utf16().collect::<Vec<_>>();
        let source=|token:&str,field:&str|{
            let start=raw[..raw.find(token).unwrap()].encode_utf16().count();
            json!({"start":start,"end":start+token.encode_utf16().count(),"text":token,"field":field})
        };
        let name=source("가","name");let product=source("GT-1","product");let quantity=source("2개","quantity");
        let other_name=source("나","name");
        let item=json!({"id":"i","name":"GT-1","productId":"old","variantId":"v",
            "quantity":2,"quantityConfirmed":true,"sources":[product,quantity]});
        let row=json!({"id":"r","name":"가","sources":[name],"items":[item]});
        let other=json!({"id":"s","name":"나","sources":[other_name],"items":[]});
        let initial=json!([row,other]);
        let obs=|source:&Value,task:&str|json!({"source":source,"task":task,
            "outcome":"unchanged_observed","eligibleForCandidateLearning":true});
        let observations=||vec![obs(&product,"product"),obs(&product,"variant"),
            obs(&product,"product_ownership"),obs(&quantity,"quantity_link"),obs(&quantity,"quantity"),
            obs(&product,"type"),obs(&quantity,"type")];
        for id in [json!("new"),Value::Null]{
            let mut edited=row.clone();
            edited["items"][0]["productId"]=id;
            edited["items"][0]["name"]=json!("정정 상품");
            let payload=json!({"confirmationSnapshot":{"recipients":initial},
                "currentRecipients":[edited,other],"postConfirmationEdits":[{"before":[row],"after":[edited]}]});
            let mut facts=observations();
            revalidate_later_edits(&payload,&units,&mut facts,false).unwrap();
            assert!(facts[..2].iter().all(|o|o["eligibleForCandidateLearning"]==false));
            assert!(facts[2..].iter().all(|o|o["eligibleForCandidateLearning"]==true));
        }
        let mut edited=row.clone();
        edited["items"][0]["sources"]=json!([quantity]);
        let payload=json!({"confirmationSnapshot":{"recipients":initial},
            "currentRecipients":[edited,other],"postConfirmationEdits":[{"before":[row],"after":[edited]}]});
        let mut facts=observations();revalidate_later_edits(&payload,&units,&mut facts,false).unwrap();
        assert!(facts[2..4].iter().all(|o|o["eligibleForCandidateLearning"]==false));
        assert_eq!(facts[4]["eligibleForCandidateLearning"],true);
        let mut moved=row.clone();moved["items"]=json!([]);
        let mut destination=other.clone();destination["items"]=json!([item]);
        let payload=json!({"confirmationSnapshot":{"recipients":initial},
            "currentRecipients":[moved,destination],"postConfirmationEdits":[{"before":[row],"after":[moved]},
                {"before":[other],"after":[destination]}]});
        let mut facts=observations();revalidate_later_edits(&payload,&units,&mut facts,false).unwrap();
        assert_eq!(facts[2]["eligibleForCandidateLearning"],false);
        // Only the ownership assertion is tested by this transfer. Whether
        // a row-local edit history proves continuous item-to-count linkage
        // across both rows is a separate history validation question.
    }
    #[test]
    fn later_value_edit_retains_type_only_with_unique_original_link(){
        let raw="김가상";
        let source=json!({"start":0,"end":3,"text":raw,"field":"name"});
        let row=json!({"name":raw,"sources":[source]});
        let mut changed=row.clone();
        changed["name"]=json!("박가상");
        let units=raw.encode_utf16().collect::<Vec<_>>();
        let obs=json!({"source":source,"task":"type","outcome":"unchanged_observed",
            "eligibleForCandidateLearning":true});
        for (after,expected) in [(changed.clone(),true),
            (json!({"name":"박가상","sources":[]}),false),
            (json!({"note":raw,"sources":[{"start":0,"end":3,"text":raw,"field":"note"}]}),false)]{
            let payload=json!({"confirmationSnapshot":{"recipients":[row]},
                "currentRecipients":[after],"postConfirmationEdits":[{"before":[row],"after":[after]}]});
            let mut observations=vec![obs.clone()];
            revalidate_later_edits(&payload,&units,&mut observations,false).unwrap();
            assert_eq!(observations[0]["eligibleForCandidateLearning"],json!(expected));
        }
    }
    fn field_audit_fixture(raw:&str,token:&str,old_field:&str,new_field:&str,
        before_item:Value,after_item:Value)->Value{
        let start=raw.find(token).unwrap();
        let a=raw[..start].encode_utf16().count();
        let b=a+token.encode_utf16().count();
        let mut before_item=before_item;
        let mut after_item=after_item;
        for (item,field) in [(&mut before_item,old_field),(&mut after_item,new_field)]{
            item["id"]=json!("i");
            item["sources"]=json!([{"start":a,"end":b,"text":token,"field":field}]);
        }
        let before=json!([{"id":"r","items":[before_item]}]);
        let after=json!([{"id":"r","items":[after_item]}]);
        let first=json!({"recipients":before,"candidates":[{"start":a,"end":b,"text":token,"kind":old_field}]});
        let block=json!({"id":"block","start":a,"end":b,"text":token,"field":old_field});
        let label=if new_field=="product"{after[0]["items"][0]["name"].as_str().unwrap().to_owned()}
            else{after[0]["items"][0]["quantity"].to_string()};
        json!({"id":"field-order","confirmedAt":"2026-11-27T00:00:00Z",
            "confirmationSnapshot":{"raw":raw,"at":"2026-11-27T00:00:00Z","recipients":after,
                "recognitionBaseline":{"schemaVersion":1,"initialAnalysis":first}},
            "recognitionAuditEvents":[{"id":"audit","orderId":"field-order","at":"2026-11-26T23:59:00Z",
                "sourceRaw":raw,"initialAnalysis":first,"beforeRows":before,"afterRows":after,
                "context":{"schemaVersion":1,
                    "beforeClassification":{"blocks":[block.clone()],"assignments":{}},
                    "afterClassification":{"blocks":[block],"assignments":{"block":{
                        "recipientId":"r","itemId":"i","field":new_field,"value":label
                    }}}}
            }]})
    }
    fn field_observation(p:&Value,task:&str)->Value{
        let result=compare(p).unwrap();
        let found=rows(&result["observations"]).find(|o|o["task"].as_str()==Some(task)).unwrap().clone();
        found
    }
    #[test]
    fn audited_type_correction_reaches_repeat_learning_statistics(){
        let raw="가 709 나 710";
        let mut p=field_audit_fixture(raw,"710","quantity","product",
            json!({"quantity":710,"quantityConfirmed":true}),
            json!({"name":"BD 710","productId":"new"}));
        let source=|token:&str,kind:&str|{
            let start=raw[..raw.find(token).unwrap()].encode_utf16().count();
            json!({"start":start,"end":start+token.encode_utf16().count(),"text":token,"field":kind})
        };
        let a=source("가","name");let b=source("709","product");
        let c=source("나","name");let d=source("710","quantity");
        let first_row=json!({"id":"r1","name":"가","sources":[a],"items":[{
            "id":"i1","name":"709","productId":"p709","sources":[b]}]});
        let mut before=p["recognitionAuditEvents"][0]["beforeRows"].clone();
        let mut after=p["recognitionAuditEvents"][0]["afterRows"].clone();
        for rows in [&mut before,&mut after]{
            rows[0]["name"]=json!("나");
            rows[0]["sources"]=json!([c]);
            rows.as_array_mut().unwrap().insert(0,first_row.clone());
        }
        let sources=[(&a,"name"),(&b,"product"),(&c,"name"),(&d,"quantity")];
        let candidates=sources.iter().map(|(s,k)|json!({"start":s["start"],"end":s["end"],
            "text":s["text"],"kind":k,"value":s["text"]})).collect::<Vec<_>>();
        let slots=sources.iter().map(|(s,k)|json!({"start":s["start"],"line":0,
            "scalar":s["start"],"paragraph":0,"roles":super::super::features::learning_role(k)}))
            .collect::<Vec<_>>();
        let structural=sources.iter().map(|(s,k)|json!({"start":s["start"],"end":s["end"],
            "roles":super::super::features::learning_role(k)})).collect::<Vec<_>>();
        let first=json!({"recipients":before,"candidates":candidates,"documentStructure":{
            "schemaVersion":2,"pattern":{"version":3,"roles":[1,8,1,16]},
            "slots":slots,"structuralSlots":structural,"repeats":[],
            "learningSourceEvidence":{"version":super::super::features::LEARNING_SOURCE_EVIDENCE_VERSION,
                "occurrences":[{"start":d["start"],"end":d["end"],"kind":"registered"}],
                "boundaries":[],"relations":[]}}});
        p["learningActive"]=json!(true);
        p["confirmationSnapshot"]["recipients"]=after.clone();
        p["confirmationSnapshot"]["recognitionBaseline"]["initialAnalysis"]=first.clone();
        p["confirmationSnapshot"]["recognitionBaseline"]["auditEventIds"]=json!(["audit"]);
        p["recognitionAuditEvents"][0]["initialAnalysis"]=first;
        p["recognitionAuditEvents"][0]["beforeRows"]=before;
        p["recognitionAuditEvents"][0]["afterRows"]=after;
        let compared=compare(&p).unwrap();
        assert_eq!(compared["auditCoverage"],"verified_manifest");
        assert!(rows(&compared["observations"]).any(|o|o["task"]=="type"&&
            o["initialCandidates"]==json!(["quantity"])&&o["finalCandidates"]==json!(["product"])&&
            o["outcome"]=="explicit_correction_observed"&&o["eligibleForCandidateLearning"]==true));
        let report=super::super::learning_context::summarize_confirmation(&p).unwrap();
        let repeat=rows(&report["fieldContextStatistics"]).find(|r|
            serde_json::from_str::<Value>(r["key"].as_str().unwrap()).unwrap()["task"]=="repeat").unwrap();
        assert_eq!(repeat["counts"]["explicitPositiveCandidates"]["[2,2,0]"],1);
        assert_eq!(repeat["counts"]["weakUnchangedCount"],0);
        assert_eq!(repeat["counts"]["independentOrders"],1);
        // Discovery has a competing product and quantity candidate at
        // the same original source. The initial selected assignment is
        // still quantity, and only the verified audit selects product.
        // Build the mask and per-role provenance with the common engine,
        // not by inventing a selected role in the learning projection.
        use super::super::{DocumentCandidates,DocumentOccurrence,DocumentSpan,SourceGeometry};
        let geometry=SourceGeometry::new(raw);
        let mut occurrences=vec![];
        for (word,kind,product) in [
            ("가","name",None),("709","registered",Some("p709")),
            ("나","name",None),("710","quantity",None),("710","registered",Some("new"))]{
            let start=raw.find(word).unwrap();
            occurrences.push(DocumentOccurrence{span:DocumentSpan{start,end:start+word.len()},
                kind,product,alias:None});
        }
        occurrences.sort_unstable();
        let document=DocumentCandidates{rows:vec![],partitions:vec![],boundary_lines:Default::default(),
            occurrences,incomplete:false,source_relations:std::sync::OnceLock::new()};
        let structure=super::super::features::DocumentFeatures::build(&geometry,&document)
            .unwrap().learning_projection();
        let last=structure["slots"].as_array().unwrap().last().unwrap();
        assert_eq!(last["roles"],24);
        assert_eq!(last["structuralSource"]["independentRoles"],24);
        let mut competing=p.clone();
        competing["confirmationSnapshot"]["recognitionBaseline"]["initialAnalysis"]["documentStructure"]=structure;
        competing["recognitionAuditEvents"][0]["initialAnalysis"]=
            competing["confirmationSnapshot"]["recognitionBaseline"]["initialAnalysis"].clone();
        let check=|order:&Value|{
            let report=super::super::learning_context::summarize_confirmation(order).unwrap();
            let repeat=rows(&report["fieldContextStatistics"]).find(|r|
                serde_json::from_str::<Value>(r["key"].as_str().unwrap()).unwrap()["task"]=="repeat").cloned();
            repeat
        };
        // The common discovery mask alone no longer proves the
        // semantics of a manual correction. First assert that the
        // competing roles without independent proof are held.
        let compared_without_proof=compare(&competing).unwrap();
        assert_eq!(compared_without_proof["auditCoverage"],"verified_manifest");
        assert!(rows(&compared_without_proof["observations"]).any(|o|o["task"]=="type"&&
            o["initialCandidates"]==json!(["quantity"])&&o["finalCandidates"]==json!(["product"])&&
            o["outcome"]=="changed_requires_review"&&o["eligibleForCandidateLearning"]==false));
        assert!(check(&competing).is_none());
        // Unit fixture for downstream structural learning: inject the
        // independent hard source-role record, not an initial winner.
        // Production emission is separately tested through analyze().
        competing["confirmationSnapshot"]["recognitionBaseline"]["initialAnalysis"]
            ["documentStructure"]["learningSourceEvidence"]["boundaries"]=
            json!([{"start":d["start"],"end":d["end"],"kind":"product"}]);
        competing["recognitionAuditEvents"][0]["initialAnalysis"]=
            competing["confirmationSnapshot"]["recognitionBaseline"]["initialAnalysis"].clone();
        let compared=compare(&competing).unwrap();
        assert_eq!(compared["auditCoverage"],"verified_manifest");
        assert!(rows(&compared["observations"]).any(|o|o["task"]=="type"&&
            o["initialCandidates"]==json!(["quantity"])&&o["finalCandidates"]==json!(["product"])&&
            o["outcome"]=="explicit_correction_observed"&&o["eligibleForCandidateLearning"]==true));
        let repeat=check(&competing).unwrap();
        assert_eq!(repeat["counts"]["explicitPositiveCandidates"]["[2,2,0]"],1);
        assert_eq!(repeat["counts"]["weakUnchangedCount"],0);
        assert_eq!(repeat["counts"]["independentOrders"],1);
        let mut missing=competing.clone();missing["recognitionAuditEvents"]=json!([]);
        assert!(check(&missing).is_none());
        // Membership is still mandatory. A projection without the
        // original observed role cannot be rescued by a correction.
        let mut wrong=competing.clone();
        wrong["confirmationSnapshot"]["recognitionBaseline"]["initialAnalysis"]["documentStructure"]["slots"][3]["roles"]=json!(8);
        wrong["recognitionAuditEvents"][0]["initialAnalysis"]=
            wrong["confirmationSnapshot"]["recognitionBaseline"]["initialAnalysis"].clone();
        assert!(check(&wrong).is_none());
        // An unresolved same-source competitor in the initial selected
        // candidates cannot be promoted to eligible evidence by a mask.
        let mut unresolved=competing.clone();
        let mut alternative=unresolved["confirmationSnapshot"]["recognitionBaseline"]["initialAnalysis"]["candidates"][3].clone();
        alternative["kind"]=json!("product");
        unresolved["confirmationSnapshot"]["recognitionBaseline"]["initialAnalysis"]["candidates"]
            .as_array_mut().unwrap().push(alternative);
        unresolved["recognitionAuditEvents"][0]["initialAnalysis"]=
            unresolved["confirmationSnapshot"]["recognitionBaseline"]["initialAnalysis"].clone();
        // The candidate list alone does not invalidate the uniquely
        // selected old quantity source and the verified correction.
        assert!(check(&unresolved).is_some());
        // Preserve the original ambiguity protection with two actual
        // source links, rather than two display hypotheses.
        let old_rows=&mut unresolved["confirmationSnapshot"]["recognitionBaseline"]["initialAnalysis"]["recipients"];
        let duplicate=old_rows[1]["items"][0].clone();
        old_rows[1]["items"].as_array_mut().unwrap().push(duplicate);
        unresolved["recognitionAuditEvents"][0]["beforeRows"]=old_rows.clone();
        unresolved["recognitionAuditEvents"][0]["initialAnalysis"]=
            unresolved["confirmationSnapshot"]["recognitionBaseline"]["initialAnalysis"].clone();
        assert!(check(&unresolved).is_none());
        p["recognitionAuditEvents"]=json!([]);
        assert!(rows(&super::super::learning_context::summarize_confirmation(&p).unwrap()
            ["fieldContextStatistics"]).next().is_none());
    }
    #[test]
    fn explicit_type_reassignment_is_negative_for_old_and_positive_for_new(){
        let mut p=field_audit_fixture("709","709","quantity","product",
            json!({"quantity":709,"quantityConfirmed":true}),
            json!({"name":"BD 709","productId":"new"}));
        p["learningActive"]=json!(true);
        p["confirmationSnapshot"]["recognitionBaseline"]["initialAnalysis"]["documentStructure"]=json!({
            "schemaVersion":2,"pattern":{"version":1,"roles":[8]},"slots":[{"start":0,"line":0,"scalar":0,"paragraph":0}],
            "repeats":[],"learningSourceEvidence":{"version":super::super::features::LEARNING_SOURCE_EVIDENCE_VERSION,
                "occurrences":[{"start":0,"end":3,"kind":"registered"}],"boundaries":[],"relations":[]}});
        p["recognitionAuditEvents"][0]["initialAnalysis"]=p["confirmationSnapshot"]["recognitionBaseline"]["initialAnalysis"].clone();
        p["confirmationSnapshot"]["recognitionBaseline"]["auditEventIds"]=json!(["audit"]);
        let o=field_observation(&p,"type");
        assert_eq!(o["outcome"],"explicit_correction_observed");
        assert_eq!(o["negativeCandidates"],json!(["quantity"]));
        assert_eq!(o["positiveCandidates"],json!(["product"]));
        let result=super::super::learning_context::summarize_confirmation(&p).unwrap();
        let type_row=rows(&result["fieldContextStatistics"]).find(|row|
            serde_json::from_str::<Value>(row["key"].as_str().unwrap()).unwrap()["task"]=="type").unwrap();
        assert_eq!(type_row["counts"]["explicitNegativeCandidates"]["quantity"],1);
        assert_eq!(type_row["counts"]["explicitPositiveCandidates"]["product"],1);
        // A source-less external replacement does not acquire a type
        // vote just because its exact block and audit chain match.
        for occurrences in [json!([]),json!([{"start":0,"end":3,"kind":"quantity"}]),
            json!([{"start":0,"end":3,"kind":"registered"},{"start":0,"end":3,"kind":"quantity"}])]{
            let mut unsupported=p.clone();
            unsupported["confirmationSnapshot"]["recognitionBaseline"]["initialAnalysis"]
                ["documentStructure"]["learningSourceEvidence"]["occurrences"]=occurrences;
            unsupported["recognitionAuditEvents"][0]["initialAnalysis"]=
                unsupported["confirmationSnapshot"]["recognitionBaseline"]["initialAnalysis"].clone();
            let o=field_observation(&unsupported,"type");
            assert_eq!(o["outcome"],"changed_requires_review");
            assert_eq!(o["eligibleForCandidateLearning"],false);
        }
        p["recognitionAuditEvents"]=json!([]);
        assert!(rows(&super::super::learning_context::summarize_confirmation(&p).unwrap()["fieldContextStatistics"]).next().is_none());
    }
}
