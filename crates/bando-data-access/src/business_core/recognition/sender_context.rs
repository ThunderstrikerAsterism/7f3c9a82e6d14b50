//! Selected-client evidence for the existing sender/recipient zone decision.
//! No address rewriting, new candidate classifier, or fuzzy client selection.
use serde_json::{json,Value};
use regex::Regex;
use std::sync::OnceLock;
use super::{SelectedRecord,SourceGeometry,SourceZone,DocumentSpan,DocumentCandidates,weights};
pub(super) fn isolated_ranges(rows:&[SelectedRecord<'_,'_>])->Vec<DocumentSpan>{
    let mut ranges=rows.iter().filter(|r|!r.unresolved&&r.zone==SourceZone::Sender)
        .map(|r|DocumentSpan{start:r.row.line.start,end:r.row.line.start+r.row.line.text.len()})
        .collect::<Vec<_>>();
    ranges.sort_unstable();
    // Selected records are disjoint; merge any overlap defensively for
    // the feature index without changing the underlying lexical candidates.
    let mut out:Vec<DocumentSpan>=Vec::new();
    for s in ranges{
        if let Some(last)=out.last_mut(){
            if s.start<=last.end{last.end=last.end.max(s.end);continue;}
        }
        out.push(s);
    }
    out
}
fn similarity(edits:usize,len:usize)->i64{
    if len==0{0}else{weights::SCALE-weights::ratio(edits,len)}
}
fn text<'a>(v:&'a Value,k:&str)->&'a str{v[k].as_str().unwrap_or("")}
fn compact(s:&str)->String{
    s.chars().filter(|c|c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}
fn digits(s:&str)->String{s.chars().filter(char::is_ascii_digit).collect()}
fn distance(a:&str,b:&str)->usize{
    let b=b.chars().collect::<Vec<_>>();
    let mut row=(0..=b.len()).collect::<Vec<_>>();
    for (i,c) in a.chars().enumerate(){
        let mut prev=row[0];row[0]=i+1;
        for (j,&d) in b.iter().enumerate(){
            let old=row[j+1];
            row[j+1]=(row[j]+1).min(old+1).min(prev+usize::from(c!=d));
            prev=old;
        }
    }
    row[b.len()]
}
fn admin(s:&str)->String{
    let s=match s{
        "서울특별시"|"서울시"=>"서울","부산광역시"|"부산시"=>"부산",
        "대구광역시"|"대구시"=>"대구","인천광역시"|"인천시"=>"인천",
        "광주광역시"|"광주시"=>"광주","대전광역시"|"대전시"=>"대전",
        "울산광역시"|"울산시"=>"울산","세종특별자치시"|"세종시"=>"세종",
        "경기도"=>"경기","강원특별자치도"|"강원도"=>"강원",
        "전북특별자치도"|"전라북도"=>"전북","전라남도"=>"전남",
        "충청북도"=>"충북","충청남도"=>"충남","경상북도"=>"경북","경상남도"=>"경남",
        "제주특별자치도"|"제주도"=>"제주",other=>other
    };
    let s=compact(s);
    if s.chars().count()>2&&s.ends_with(['구','군','시']){
        s[..s.char_indices().last().unwrap().0].to_owned()
    }else{s}
}
#[derive(Debug)]
struct Address{admin:Vec<String>,street:String,number:String,detail:String}
fn address_parts(s:&str)->Option<Address>{
    static RE:OnceLock<Regex>=OnceLock::new();
    let re=RE.get_or_init(||Regex::new(r"(?P<street>[가-힣A-Za-z][가-힣A-Za-z0-9\x{00B7}.\-]*?[가-힣])\s*(?P<number>[0-9]+(?:-[0-9]+)?)(?:$|[\s,(])").unwrap());
    let s=super::address_relation::normalize(s);
    let c=re.captures(&s)?;
    let m=c.get(0)?;
    let prefix=s[..m.start()].trim().trim_start_matches("주소:").trim_start_matches("주소：");
    Some(Address{admin:prefix.split_whitespace().map(admin).filter(|v|!v.is_empty()).collect(),
        street:compact(c.name("street")?.as_str()),number:c.name("number")?.as_str().to_owned(),
        detail:compact(&s[m.end()..])})
}
fn compatible_admin(a:&[String],b:&[String])->bool{
    // Missing administrative prefixes are not contradictions.
    a.is_empty()||b.is_empty()||a.ends_with(b)||b.ends_with(a)
}
fn address_evidence(a:&str,b:&str)->Value{
    if a.trim().is_empty()||b.trim().is_empty()||a.chars().count()>512||b.chars().count()>512{return Value::Null;}
    let normalized=compact(a)==compact(b);
    let (Some(a),Some(b))=(address_parts(a),address_parts(b))else{
        return json!({"normalizedExact":normalized,"parsed":false,"corroboratedCore":false});
    };
    let administrative=compatible_admin(&a.admin,&b.admin);
    let street_edits=distance(&a.street,&b.street);
    let building=a.number==b.number;
    let street_similarity=similarity(street_edits,a.street.chars().count().max(b.street.chars().count()));
    let detail=if a.detail.is_empty()||b.detail.is_empty(){"missing"}
        else if a.detail==b.detail{"same"}else{"different"};
    // A single road-character edit is evidence, never a corrected address.
    // Different numeric identifiers or explicit detail contradictions do
    // not qualify as the narrow corroborated sender hypothesis.
    let core=administrative&&building&&street_edits<=1&&
        (street_edits==0||a.street.chars().count()>=3&&b.street.chars().count()>=3)&&detail!="different";
    json!({"parsed":true,"normalizedExact":normalized,"administrativeCompatible":administrative,
        "streetEdits":street_edits,"streetSimilarity":street_similarity,
        "buildingNumberExact":building,"detail":detail,
        "similarity":if administrative&&building&&detail!="different"{street_similarity}else{0},
        "corroboratedCore":core})
}
fn best_name(value:&str,client:&Value)->Option<(bool,usize,i64)>{
    let a=compact(value);
    if a.chars().count()<2||a.chars().count()>100{return None;}
    std::iter::once(text(client,"name")).chain(["shortNames","identifiers"].into_iter().flat_map(|k|
        text(client,k).split(|c|matches!(c,','|';'|'|'|'\n'))))
        .map(compact).filter(|b|b.chars().count()>=2&&b.chars().count()<=100)
        .map(|b|{let d=distance(&a,&b);
            (a==b,d,similarity(d,a.chars().count().max(b.chars().count())))})
        .min_by_key(|&(_,d,score)|(d,-score))
}
fn lexical_identity(row:&super::LineCandidates<'_>)->Option<(usize,usize)>{
    if let Some(span)=row.explicit_name{return Some(span);}
    let first=row.names.first()?.span;
    row.names.iter().all(|n|n.span==first).then_some(first)
}
// Capture typed values during common record discovery, before ownership
// selection. Existing bounded sender fallbacks stay candidates here;
// group confirmation never searches the original text again.
pub(super) fn collect_sender_field_candidates(row:&super::LineCandidates<'_>)->Vec<super::SenderFieldCandidate>{
    let line=&row.line;
    let text=line.text.trim();
    if row.ignored||row.note.is_some()||row.dispatch{return Vec::new();}
    let mut facts=Vec::new();
    let mut add=|kind,span:(usize,usize),value:String|{
        if span.0<span.1&&!value.is_empty(){
            facts.push(super::SenderFieldCandidate{kind,span,value});
        }
    };
    let trim_start=line.text.len()-line.text.trim_start().len();
    let whole=(trim_start,trim_start+text.len());
    for a in &row.address_candidates{add("address",a.span,a.value.clone());}
    if row.address_candidates.is_empty()&&row.contacts.is_empty()&&
        !row.address_detail&&address_parts(text).is_some(){
        add("address",whole,text.to_owned());
    }
    if row.address_detail{add("address_detail",whole,text.to_owned());}
    for c in &row.contacts{add(c.kind,c.span,c.value.clone());}
    if row.labelled_postcode{
        if let Some(code)=super::postcode::labelled_line(text){
            if let Some(at)=line.text.find(code){add("postcode",(at,at+code.len()),code.to_owned());}
        }
    }
    if let Some((a,b))=row.postal_span{
        let code=line.text[a..b].trim_matches(['[',']','(',')']);
        add("postcode",(a,b),code.to_owned());
    }
    let prefix_end=row.address_candidates.iter().map(|c|c.span.0)
        .chain(row.contacts.iter().map(|c|c.span.0)).min();
    let name=if row.sender_name_label.is_some(){row.sender_name}
        else if row.sender_heading.is_some()||row.address_detail{None}
        else if let Some(end)=prefix_end{super::trim_span(line.text,0,end)}
        else if row.address_candidates.is_empty()&&row.contacts.is_empty()&&
            address_parts(text).is_none()&&row.quantities.is_empty()&&!row.labelled_postcode{
            Some(whole)
        }else{None};
    if let Some((a,b))=name{
        let value=line.text[a..b].trim_end_matches([',',';','；','/']).trim_end();
        if !value.is_empty()&&!super::other_recipient_field(value)&&
            !matches!(value,"주소"|"연락처"|"전화"|"전화번호"|"TEL")&&
            !value.ends_with(':')&&!value.ends_with('：'){
            add("name",(a,a+value.len()),value.to_owned());
        }
    }
    facts
}
// Both ownership paths serialize the same typed original-source evidence.
fn field_evidence(geometry:&SourceGeometry<'_>,line:&super::RecordSlice<'_>,
    kind:&str,value:&str,a:usize,b:usize)->Value{
    json!({"kind":kind,"value":value,"text":&line.text[a..b],
        "start":geometry.utf16(line.start+a),"end":geometry.utf16(line.start+b)})
}
// Selected records retain the same spans and values. A detail can extend
// a preceding address only within the same selected group/paragraph and
// without an intervening name, contact or item (the existing recipient
// continuation rule). Competing core addresses remain unresolved.
pub(super) fn project_explicit_evidence(rows:&[SelectedRecord<'_,'_>],geometry:&SourceGeometry<'_>)->Vec<Value>{
    let mut facts=Vec::new();
    let mut address_paragraph=None;
    for selection in rows.iter().filter(|r|!r.unresolved&&r.zone==SourceZone::Sender){
        let row=selection.row;
        let line=&row.line;
        let has_address=row.sender_fields.iter().any(|f|f.kind=="address");
        let interrupted=row.sender_fields.iter().any(|f|matches!(f.kind,"name"|"phone"|"mobile"))||
            !row.quantities.is_empty();
        if has_address{address_paragraph=Some(line.paragraph);}
        for fact in &row.sender_fields{
            if fact.kind=="address_detail"&&address_paragraph!=Some(line.paragraph){continue;}
            let (a,b)=fact.span;
            facts.push(field_evidence(geometry,line,fact.kind,&fact.value,a,b));
        }
        if interrupted{address_paragraph=None;}
    }
    facts
}
// Only serialize unambiguous field values from already selected typed
// facts. No text scanning, role reassignment or cross-group fallback.
pub(super) fn project_matched_fields(facts:&[Value])->Value{
    let mut fields=json!({});
    for kind in ["name","address","phone","mobile","postcode"]{
        let values=facts.iter().filter(|f|f["kind"]==kind)
            .filter_map(|f|f["value"].as_str()).filter(|v|!v.is_empty())
            .collect::<std::collections::BTreeSet<_>>();
        if values.len()==1{fields[kind]=json!(values.into_iter().next().unwrap());}
    }
    if let Some(address)=fields["address"].as_str(){
        let details=facts.iter().filter(|f|f["kind"]=="address_detail")
            .filter_map(|f|f["value"].as_str()).collect::<Vec<_>>();
        if !details.is_empty(){fields["address"]=json!(format!("{address} {}",details.join(" ")));}
    }
    fields
}
pub(super) fn evaluate(state:&Value,client:Option<&Value>,rows:&[SelectedRecord<'_,'_>],
    geometry:&SourceGeometry<'_>,document:&DocumentCandidates<'_,'_>,profile:weights::Profile)->Option<Value>{
    let ctx=client?;
    let id=ctx["id"].as_str().filter(|s|!s.is_empty())?;
    let mode=ctx["orderType"].as_str().filter(|m|matches!(*m,"AGENCY"|"DEALER"))?;
    let mut found=state["clients"].as_array()?.iter().filter(|c|
        c["id"].as_str()==Some(id)&&c["active"]!=false&&
        (c["deletedAt"].is_null()||c["deletedAt"].as_str()==Some("")));
    let client=found.next()?;
    if found.next().is_some(){return None;}
    let mut evidence=Vec::new();
    for (i,selection) in rows.iter().enumerate(){
        let row=selection.row;
        let line=&row.line;
        let raw=line.text.trim();
        let name_source=row.sender_name.map(|(a,b)|&line.text[a..b])
            .or_else(||row.sender_name_label.map(|(_,b)|line.text[b..].trim()))
            .unwrap_or(raw);
        let name_prefix_end=row.address_candidates.iter().map(|c|c.span.0)
            .chain(row.contacts.iter().map(|c|c.span.0)).min();
        let prefix=name_prefix_end.map(|end|line.text[..end].trim().trim_end_matches([',','/',';','；']).trim())
            .filter(|v|!v.is_empty());
        let prefix_match=prefix.and_then(|v|best_name(v,client)).filter(|(exact,_,_)|*exact);
        let name=prefix_match.or_else(||best_name(name_source,client));
        // Whole-line comparison is only corroboration when it matches the
        // full dealer name/tag, not when a short tag is a substring.
        let name_exact=name.is_some_and(|(exact,_,_)|exact);
        let mut addresses=row.address_candidates.iter().map(|c|
            address_evidence(&c.value,text(client,"address"))).filter(|v|!v.is_null()).collect::<Vec<_>>();
        // A malformed road suffix can escape the lexical address detector.
        // Compare the bounded record as evidence, never synthesize a field.
        if addresses.is_empty()&&row.contacts.is_empty()&&!row.ignored&&row.note.is_none(){
            let v=address_evidence(raw,text(client,"address"));
            if v["parsed"]==true{addresses.push(v);}
        }
        let addr=addresses.iter().any(|v|v["corroboratedCore"]==true);
        let phones=[digits(text(client,"phone")),digits(text(client,"mobile"))];
        let contacts=row.contacts.iter().map(|c|{
            let written=digits(&c.value);
            let best=phones.iter().filter(|p|p.len()>=9&&p.len()<=11)
                .map(|p|{let d=distance(&written,p);(d,similarity(d,written.len().max(p.len())))})
                .min_by_key(|&(d,s)|(d,-s));
            json!({"exact":best.is_some_and(|(d,_)|d==0),"digitEdits":best.map(|(d,_)|d),
                "similarity":best.map_or(0,|(_,s)|s)})
        }).collect::<Vec<_>>();
        let contact_exact=contacts.len()==1&&contacts[0]["exact"]==true;
        // Use the existing lexical spans. A dealer name and phone can
        // share a record; only isolate a record when its entire material
        // content is accounted for. Mixed-owner records remain available.
        let mut covered=Vec::new();
        // Typed facts are captured at the same decision that covers the
        // source. Subsequent projection must not infer their type again.
        let mut matched_fields=Vec::new();
        let fact=|kind:&str,value:&str,a:usize,b:usize|field_evidence(geometry,line,kind,value,a,b);
        let mut name_record=false;
        let mut matched_name=None;
        if name_exact{
            let value=if prefix_match.is_some(){prefix.unwrap_or(name_source)}else{name_source};
            if let Some(at)=line.text.find(value){
                covered.push((at,at+value.len()));name_record=true;
                matched_fields.push(fact("name",value,at,at+value.len()));
                matched_name=Some(DocumentSpan{start:line.start+at,end:line.start+at+value.len()});
            }
        }else if row.contacts.is_empty()&&row.address_candidates.is_empty()&&row.quantities.is_empty()&&
            lexical_identity(row).is_some_and(|(a,b)|line.text[a..b].trim()==name_source){
            name_record=true;
        }
        let mut address_record=false;
        for (candidate,v) in row.address_candidates.iter().map(|c|(c,address_evidence(&c.value,text(client,"address")))){
            if v.is_null(){continue;}
            address_record=true;
            if v["corroboratedCore"]==true||v["normalizedExact"]==true{
                covered.push(candidate.span);
                matched_fields.push(fact("address",&candidate.value,candidate.span.0,candidate.span.1));
            }
        }
        if row.address_candidates.is_empty()&&row.contacts.is_empty()&&
            address_parts(raw).is_some_and(|a|a.detail.is_empty())&&!addresses.is_empty(){
            address_record=true;
            if addresses.iter().any(|v|v["corroboratedCore"]==true||v["normalizedExact"]==true){
                let start=line.text.len()-line.text.trim_start().len();
                covered.push((start,start+raw.len()));
                matched_fields.push(fact("address",raw,start,start+raw.len()));
            }
        }
        for (candidate,v) in row.contacts.iter().zip(&contacts){
            if v["exact"]==true{
                covered.push(candidate.span);
                matched_fields.push(fact(candidate.kind,&candidate.value,candidate.span.0,candidate.span.1));
            }
        }
        covered.sort_unstable();
        let mut cursor=0;
        let mut complete=!covered.is_empty();
        let accounted_gap=|part:&str|matches!(part.trim_matches(|c:char|c.is_whitespace()||matches!(c,':'|'：'|','|'/'|';'|'；'|'('|')')).trim(),
            ""|"주소"|"송하인 주소"|"연락처"|"전화"|"전화번호"|"휴대전화"|"휴대폰"|"TEL"|"상호"|"이름");
        for &(start,end) in &covered{
            if start>cursor&&!accounted_gap(&line.text[cursor..start]){complete=false;}
            cursor=cursor.max(end);
        }
        if !accounted_gap(&line.text[cursor..]){complete=false;}
        let comparable=[
            if name_record{name.map(|(_,_,s)|s)}else{None},
            if address_record{addresses.iter().filter_map(|v|v["similarity"].as_i64()).max()}else{None},
            contacts.iter().filter(|v|!v["digitEdits"].is_null()).filter_map(|v|v["similarity"].as_i64()).max()
        ];
        let contradiction=address_record&&addresses.iter().any(|v|v["parsed"]==true&&
            (v["administrativeCompatible"]==false||v["buildingNumberExact"]==false||v["detail"]=="different"));
        // A written quantity outside the covered identity fields is an
        // independent order candidate, not part of the dealer identity.
        let independent_quantity=row.quantities.iter().any(|q|
            !covered.iter().any(|&(a,b)|a<=q.start&&q.end<=b));
        // An exact registered model/alias and a dealer name occupying
        // the same written source are competing material roles. Never
        // discard that source just because the dealer name also matches.
        let product_conflict=matched_name.is_some_and(|span|{
            let first=document.occurrences.partition_point(|c|c.span.start<span.start);
            document.occurrences[first..].iter().take_while(|c|c.span.start==span.start)
                .any(|c|c.span==span&&matches!(c.kind,"registered"|"alias"))
        });
        let eligible=!selection.unresolved&&selection.zone==SourceZone::Unspecified&&
            !row.ignored&&row.note.is_none()&&!row.dispatch&&!independent_quantity&&
            !product_conflict&&complete;
        let scores=comparable.map(|v|v.unwrap_or(0));
        if name_exact||!addresses.is_empty()||!contacts.is_empty()||name.is_some_and(|(_,d,_)|d<=1){
            evidence.push(json!({"record":i,"start":geometry.utf16(line.start),
                "end":geometry.utf16(line.start+line.text.len()),
                "zone":match selection.zone{SourceZone::Sender=>"sender",SourceZone::Recipient=>"recipient",
                    SourceZone::Common=>"common",SourceZone::Unspecified=>"unspecified"},
                "nameExact":name_exact,"nameEdits":name.map(|(_,d,_)|d),
                "similarityFeatures":scores,"comparableFeatures":comparable,
                "addressContradiction":contradiction,"weightedEvidence":profile.dealer_match_score(scores),
                "addresses":addresses,"contactMatches":contacts,"addressCore":addr,
                "contactExact":contact_exact,"coveredByDealerFields":eligible,"productConflict":product_conflict,
                "matchedFields":matched_fields,
                "coveredFieldSpans":covered.iter().map(|&(a,b)|json!({"start":geometry.utf16(line.start+a),
                    "end":geometry.utf16(line.start+b)})).collect::<Vec<_>>(),
                "direction":if mode=="AGENCY"{"sender"}else{"recipient"}}));
        }
    }
    Some(json!({"schemaVersion":1,"orderType":mode,"clientId":id,"records":evidence,
        "hypothesisApplied":false,"isolatedSpans":[],
        "evidenceWeights":profile.dealer_match,"weightProfile":profile.id}))
}
// The same profile coefficient set compares the two zone hypotheses.
// Nonmatching text is opposition to dealer identity, not a calibrated
// probability or an independent recipient label. Absence contributes zero.
fn compare_block(records:&[&Value],profile:weights::Profile)->(i64,i64,usize){
    let mut positive=[0;3];let mut negative=[0;3];let mut supported=[false;3];
    for record in records{
        for j in 0..3{
            if let Some(s)=record["comparableFeatures"][j].as_i64(){
                let s=s.clamp(0,weights::SCALE);
                positive[j]=positive[j].max(s);
                negative[j]=negative[j].max(weights::SCALE-s);
                supported[j]|=s>weights::SCALE-s;
            }
        }
    }
    (profile.dealer_match_score(positive),profile.dealer_match_score(negative),
        supported.into_iter().filter(|v|*v).count())
}
// Derive the independent destination evidence from the common row pool,
// before recipient composition. No tentative recipient assignment is used.
fn independent_destination(rows:&[SelectedRecord<'_,'_>],eligible:&[bool],
    geometry:&SourceGeometry<'_>,profile:weights::Profile)->Option<i64>{
    let outside=|i:usize|!eligible[i]&&!rows[i].unresolved&&
        !matches!(rows[i].zone,SourceZone::Sender|SourceZone::Common);
    let mut best=None;
    for (i,selection) in rows.iter().enumerate(){
        if !outside(i){continue;}
        let row=selection.row;
        if row.ignored||row.note.is_some()||row.dispatch{continue;}
        if row.explicit_zone==Some(SourceZone::Recipient)&&row.explicit_name.is_some(){
            // Explicitly written destination identity is independent.
            best=Some(best.unwrap_or(0).max(weights::SCALE));
        }
        // A lexical name alternative inside an address or a phone
        // is not independent proof of a destination identity.
        let independent_name=lexical_identity(row).is_some_and(|(a,b)|
            !row.address_candidates.iter().any(|c|a<c.span.1&&c.span.0<b)&&
            !row.contacts.iter().any(|c|a<c.span.1&&c.span.0<b));
        // Quantity presence elsewhere on the same written row is not
        // evidence against an independently sourced destination name.
        // The name must still have independent address/contact support.
        if !independent_name{continue;}
        for (j,other) in rows.iter().enumerate(){
            if !outside(j){continue;}
            let other=other.row;
            if other.ignored||other.note.is_some()||other.dispatch||
                (other.address_candidates.is_empty()&&other.contacts.is_empty()){continue;}
            if row.line.paragraph!=other.line.paragraph{continue;}
            if i!=j&&(i.min(j)+1..i.max(j)).any(|k|eligible[k]||
                rows[k].row.explicit_zone==Some(SourceZone::Recipient)){continue;}
            let relation=super::features::relation(geometry,row.line.start,other.line.start);
            let score=super::delivery_relation_evidence(profile,&relation,None).score(profile);
            best=Some(best.unwrap_or(0).max(score));
        }
    }
    best
}
// Candidate views share one source pool. Compare the evidence for moving
// each written role from the recipient side to the sender side. A missing
// role is not a competing source and never contributes a vacancy bonus.
fn ranges_for(rows:&[SelectedRecord<'_,'_>],mut included:impl FnMut(usize)->bool)->Vec<DocumentSpan>{
    rows.iter().enumerate().filter(|(i,r)|included(*i)&&!r.unresolved&&
        !matches!(r.zone,SourceZone::Sender|SourceZone::Common))
        .map(|(_,r)|DocumentSpan{start:r.row.line.start,end:r.row.line.start+r.row.line.text.len()})
        .collect()
}
fn pattern_prior(orders:[Option<bool>;2],profile:weights::Profile)->i64{
    // One initial layout preference, not a fixed direction bonus for
    // every field. Unknown and conflicting layouts are not confirmed.
    profile.sender_direction_points(0)*i64::from(orders.contains(&Some(true))&&!orders.contains(&Some(false)))
}
fn relation_at(geometry:&SourceGeometry<'_>,shared:Option<&super::features::DocumentFeatures<'_,'_,'_>>,
    from:usize,to:usize,profile:weights::Profile)->super::DeliveryRelationEvidence{
    let r=super::features::relation(geometry,from,to);
    let cycle=shared.and_then(|f|f.delivery_repeat_relation(from,to))
        .and_then(|(id,a,b)|(a==b).then_some((id,a)));
    super::delivery_relation_evidence(profile,&r,cycle)
}
fn name_offsets(row:&super::LineCandidates<'_>)->Vec<usize>{
    row.names.iter().filter(|n|!row.address_candidates.iter().any(|a|n.span.0<a.span.1&&a.span.0<n.span.1)
        &&!row.contacts.iter().any(|c|n.span.0<c.span.1&&c.span.0<n.span.1))
        .map(|n|row.line.start+n.span.0).collect()
}
// Preserve the source identity of each selected relation until the
// configuration is scored. Paragraph and cycle are observations, not
// independent votes for every edge within the same block.
#[derive(Clone,Copy)]
struct RelationVote{
    from:usize,to:usize,evidence:super::DeliveryRelationEvidence,
    paragraph:Option<usize>,
}
impl RelationVote{
    fn new(geometry:&SourceGeometry<'_>,shared:Option<&super::features::DocumentFeatures<'_,'_,'_>>,
        from:usize,to:usize,profile:weights::Profile)->Self{
        let evidence=relation_at(geometry,shared,from,to,profile);
        let paragraph=evidence.paragraph.then(||super::features::position(geometry,from).paragraph);
        Self{from,to,evidence,paragraph}
    }
    fn edge(self)->(usize,usize){(self.from.min(self.to),self.from.max(self.to))}
}
#[derive(Clone,Copy,Default)]
struct OwnerSupport{
    direct:Option<RelationVote>,
    chain:Option<(RelationVote,RelationVote)>,
    direction:i64,
}
#[derive(Default)]
struct UsedRelations{
    edges:std::collections::BTreeSet<(usize,usize)>,
    paragraphs:std::collections::BTreeSet<usize>,
    cycles:std::collections::BTreeSet<(usize,usize)>,
}
impl UsedRelations{
    fn remaining(&self,v:RelationVote)->super::DeliveryRelationEvidence{
        let mut e=v.evidence;
        if self.edges.contains(&v.edge()){e.distance=0;}
        e.paragraph=v.paragraph.is_some_and(|p|!self.paragraphs.contains(&p));
        e.cycle=e.cycle.filter(|c|!self.cycles.contains(c));
        e
    }
    fn consume(&mut self,v:RelationVote){
        self.edges.insert(v.edge());
        if let Some(p)=v.paragraph{self.paragraphs.insert(p);}
        if let Some(c)=v.evidence.cycle{self.cycles.insert(c);}
    }
}
// All direct evidence is counted first. A chain contributes only its
// distinct local edge, bounded by the affinity of the address to the
// proposed owner. The affinity is a bound, not another additive vote.
fn configuration_support(roles:&[OwnerSupport],profile:weights::Profile)->i64{
    let mut used=UsedRelations::default();
    let mut score=0;
    for support in roles{
        if let Some(direct)=support.direct{
            score+=used.remaining(direct).score(profile)+support.direction;
            used.consume(direct);
        }
    }
    for support in roles{
        if let Some((local,affinity))=support.chain{
            let direct=support.direct.map(|d|d.evidence).unwrap_or_default();
            let bound=affinity.evidence.without_shared_structure(direct).score(profile);
            score+=used.remaining(local).score(profile).min(bound);
            used.consume(local);
        }
    }
    score
}
fn owner_support(geometry:&SourceGeometry<'_>,shared:Option<&super::features::DocumentFeatures<'_,'_,'_>>,
    names:&[usize],addresses:&[usize],at:usize,contact:bool,order:Option<bool>,
    profile:weights::Profile)->OwnerSupport{
    names.iter().map(|&name|{
        let direct=RelationVote::new(geometry,shared,name,at,profile);
        let chain=if contact{addresses.iter().filter(|&&a|a!=at&&a!=name).map(|&a|{
            let local=RelationVote::new(geometry,shared,at,a,profile);
            let affinity=RelationVote::new(geometry,shared,name,a,profile);
            (local,affinity)
        }).max_by_key(|&(local,affinity)|super::address_chain_support(profile,direct.evidence,
            local.evidence,super::AddressAffinity::Observed(affinity.evidence)))}else{None};
        OwnerSupport{direct:Some(direct),chain,
            direction:profile.sender_direction_points(if contact{2}else{1})*
                i64::from(name!=at&&order==Some(name<at))}
    }).max_by_key(|s|configuration_support(&[*s],profile)).unwrap_or_default()
}
fn competing_relations(rows:&[SelectedRecord<'_,'_>],indexed:&[Option<&Value>],
    indices:&[usize],eligible:&[bool],geometry:&SourceGeometry<'_>,
    shared:Option<&super::features::DocumentFeatures<'_,'_,'_>>,
    orders:[Option<bool>;2],profile:weights::Profile)->(i64,i64){
    let mut sender_names=Vec::new();let mut sender_addresses=Vec::new();
    let mut recipient_names=Vec::new();let mut recipient_addresses=Vec::new();
    for (i,selection) in rows.iter().enumerate(){
        let row=selection.row;
        if selection.unresolved||row.ignored||row.note.is_some()||row.dispatch||
            matches!(selection.zone,SourceZone::Sender|SourceZone::Common){continue;}
        if indices.contains(&i){
            if let Some(e)=indexed[i]{
                if e["nameExact"]==true{
                    let mut offsets=name_offsets(row);
                    // A written dealer identity need not have the spelling
                    // of a personal name. Exact dealer matching remains
                    // independent lexical evidence on the same source row.
                    if offsets.is_empty(){offsets.push(row.line.start);}
                    sender_names.extend(offsets);
                }
                if e["addressCore"]==true{
                    sender_addresses.extend(row.address_candidates.iter().map(|a|row.line.start+a.span.0));
                }
            }
        }else if !eligible[i]{
            recipient_names.extend(name_offsets(row));
            recipient_addresses.extend(row.address_candidates.iter().map(|a|row.line.start+a.span.0));
        }
    }
    // Bound contributions by written role, not the number of duplicate
    // lexical proposals. Each side evaluates the same disputed coordinates.
    let mut sender=[OwnerSupport::default();2];let mut recipient=[OwnerSupport::default();2];
    for &i in indices{
        let Some(e)=indexed[i]else{continue;};
        let row=rows[i].row;
        for (role,positions) in [
            (0,if e["addressCore"]==true{row.address_candidates.iter().map(|a|row.line.start+a.span.0).collect::<Vec<_>>()}else{Vec::new()}),
            (1,if e["contactExact"]==true{row.contacts.iter().map(|c|row.line.start+c.span.0).collect::<Vec<_>>()}else{Vec::new()})
        ]{
            for at in positions{
                let ss=owner_support(geometry,shared,&sender_names,&sender_addresses,at,role==1,None,profile);
                let rs=owner_support(geometry,shared,&recipient_names,&recipient_addresses,at,role==1,orders[role],profile);
                // One comparative relationship per role: pick the most
                // strongly supported source comparison without counting
                // alternate spans as additional observations.
                let strength=|a:OwnerSupport,b:OwnerSupport|
                    configuration_support(&[a],profile).max(configuration_support(&[b],profile));
                if strength(ss,rs)>strength(sender[role],recipient[role]){
                    sender[role]=ss;recipient[role]=rs;
                }
            }
        }
    }
    (configuration_support(&sender,profile),configuration_support(&recipient,profile))
}
pub(super) fn sender_classification_candidates(context:&Value,rows:&[SelectedRecord<'_,'_>],
    geometry:&SourceGeometry<'_>,shared:Option<&super::features::DocumentFeatures<'_,'_,'_>>,
    profile:weights::Profile)->Vec<(Vec<usize>,Value)>{
    if context["orderType"]!="AGENCY"{return Vec::new();}
    let Some(records)=context["records"].as_array()else{return Vec::new();};
    let mut indexed=vec![None;rows.len()];
    for r in records{
        if let Some(i)=r["record"].as_u64().map(|i|i as usize).filter(|&i|i<rows.len()){
            indexed[i]=Some(r);
        }
    }
    let eligible=indexed.iter().map(|r|r.is_some_and(|r|r["coveredByDealerFields"]==true))
        .collect::<Vec<_>>();
    // Outside evidence excludes every potential dealer record, so it
    // is invariant across these sender subextent hypotheses.
    if !eligible.iter().any(|v|*v){return Vec::new();}
    let destination=independent_destination(rows,&eligible,geometry,profile);
    // Independent observations are frozen across all competing extents.
    // A disputed dealer field cannot supply its own recipient direction.
    let orders=shared.map(|f|f.delivery_orders_in(&ranges_for(rows,|i|!eligible[i])))
        .unwrap_or([None,None]);
    let baseline_orders=shared.map(|f|f.delivery_orders_in(&ranges_for(rows,|_|true)))
        .unwrap_or([None,None]);
    let baseline_prior=pattern_prior(baseline_orders,profile);
    let mut hypotheses=Vec::new();
    let mut start=0;
    while start<rows.len(){
        if !eligible[start]{start+=1;continue;}
        let mut end=start+1;
        while end<rows.len()&&eligible[end]&&
            rows[end].row.line.paragraph==rows[start].row.line.paragraph{end+=1;}
        // Classify the entire source-compatible dealer identity run once.
        // Subranges are not separate ownership hypotheses: excluding an
        // already supported dealer field to raise a score must not change
        // the isolation extent. Explicit recipient/common ownership and
        // unaccounted material already break eligibility. A contested
        // run remains unconfirmed rather than silently truncating it.
        let indices=(start..end).collect::<Vec<_>>();
        let block=indices.iter().map(|&i|indexed[i].unwrap()).collect::<Vec<_>>();
        let (sender,opposition,supported)=compare_block(&block,profile);
        let contradiction=block.iter().any(|r|r["addressContradiction"]==true);
        let (sender_relation,recipient_relation)=competing_relations(rows,&indexed,&indices,&eligible,geometry,shared,orders,profile);
        let candidate_orders=shared.map(|f|f.delivery_orders_in(&ranges_for(rows,|i|!indices.contains(&i))))
            .unwrap_or([None,None]);
        let pattern_delta=pattern_prior(candidate_orders,profile)-baseline_prior;
        let joint=sender-opposition+sender_relation-recipient_relation+pattern_delta;
        hypotheses.push((indices,json!({"senderEvidence":sender,
            "opposingEvidence":opposition,"supportedTypes":supported,
            "margin":sender-opposition,"senderRelationEvidence":sender_relation,
            "recipientRelationEvidence":recipient_relation,"jointMargin":joint,
            "observedRecipientDirections":orders,"candidateRecipientDirections":candidate_orders,
            "patternPriorDelta":pattern_delta,
            "independentDestinationEvidence":destination,
            "sourceCompatible":!contradiction,"probabilityCalibrated":false,
            "classificationUnit":"complete_dealer_identity_run"})));
        start=end;
    }
    hypotheses
}
pub(super) fn consider_validated<T>(best:&mut Option<(i64,T)>,tied:&mut bool,
    comparison:&Value,preserves:bool,candidate:T){
    let Some(margin)=comparison["jointMargin"].as_i64()else{return;};
    // Count is diagnostic only. Independent destination and source
    // coverage, not the number of dealer fields, support isolation.
    if !preserves||comparison["sourceCompatible"]!=true||
        comparison["independentDestinationEvidence"].as_i64().is_none()||margin<=0{return;}
    match best{
        None=>{*best=Some((margin,candidate));*tied=false;},
        Some((score,_)) if margin>*score=>{*best=Some((margin,candidate));*tied=false;},
        Some((score,_)) if margin==*score=>{*tied=true;},
        _=>{}
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn configuration_scores_shared_paragraph_cycle_and_source_edges_once(){
        let vote=|from,to,distance|RelationVote{from,to,paragraph:Some(0),
            evidence:super::super::DeliveryRelationEvidence{distance,paragraph:true,cycle:Some((0,0))}};
        let name_address=vote(0,10,800);
        let name_contact=vote(0,20,600);
        let address_contact=vote(10,20,700);
        let a=OwnerSupport{direct:Some(name_address),chain:None,direction:0};
        let c=OwnerSupport{direct:Some(name_contact),chain:Some((address_contact,name_address)),direction:0};
        assert_eq!(configuration_support(&[a,c],weights::BASELINE),4100);
        assert_eq!(configuration_support(&[c,a],weights::BASELINE),4100);
        assert_eq!(configuration_support(&[a,a],weights::BASELINE),2800);
    }
    #[test]
    fn address_evidence_distinguishes_typos_missing_and_conflicting_numbers(){
        let master="서울특별시 종로구 삼일대로 428 2층";
        for raw in ["서울시 종로구 삼일대로428 2층","서울 종로 삼일대루 428","종로구 삼일대로 428"]{
            assert_eq!(address_evidence(raw,master)["corroboratedCore"],true,"{raw}");
        }
        for raw in ["서울 중구 삼일대로 428","서울 종로구 삼일대로 426","서울 종로구 삼일대로 428 3층"]{
            assert_eq!(address_evidence(raw,master)["corroboratedCore"],false,"{raw}");
        }
    }
    #[test]
    fn dealer_zone_competition_changes_with_relative_coefficients(){
        let a=json!({"comparableFeatures":[1000,null,null]});
        let b=json!({"comparableFeatures":[null,800,null]});
        let c=json!({"comparableFeatures":[null,null,100]});
        let records=[&a,&b,&c];
        let (s,o,n)=compare_block(&records,weights::BASELINE);
        assert_eq!(n,2);assert!(s>o);
        let (s,o,_)=compare_block(&records,weights::Profile{dealer_match:[1,1,4],..weights::BASELINE});
        assert!(s<o);
        assert_eq!(compare_block(&[&a,&a,&b],weights::BASELINE),
            compare_block(&[&a,&b],weights::BASELINE));
    }
    #[test]
    fn sender_ranking_waits_for_source_validation_and_preserves_viable_ties(){
        let high=json!({"margin":900,"jointMargin":900,"supportedTypes":3,"sourceCompatible":true,"independentDestinationEvidence":1000});
        let low=json!({"margin":500,"jointMargin":500,"supportedTypes":2,"sourceCompatible":true,"independentDestinationEvidence":1000});
        let single=json!({"margin":1200,"jointMargin":1200,"supportedTypes":1,"sourceCompatible":true,"independentDestinationEvidence":null});
        for reverse in [false,true]{
            let mut best=None;let mut tied=false;
            let mut candidates=vec![(&high,false,1),(&low,true,2),(&single,true,3)];
            if reverse{candidates.reverse();}
            for (score,preserves,id) in candidates{
                consider_validated(&mut best,&mut tied,score,preserves,id);
            }
            assert_eq!(best,Some((500,2)));assert!(!tied);
            consider_validated(&mut best,&mut tied,&low,true,4);
            assert!(tied);
            consider_validated(&mut best,&mut tied,&high,true,5);
            assert_eq!(best,Some((900,5)));assert!(!tied);
            let supported_single=json!({"margin":1200,"jointMargin":1200,"supportedTypes":1,"sourceCompatible":true,"independentDestinationEvidence":1000});
            consider_validated(&mut best,&mut tied,&supported_single,true,6);
            assert_eq!(best,Some((1200,6)));assert!(!tied);
            let stronger_relation=json!({"margin":300,"jointMargin":1500,
                "sourceCompatible":true,"independentDestinationEvidence":1000});
            consider_validated(&mut best,&mut tied,&stronger_relation,true,7);
            assert_eq!(best,Some((1500,7)));assert!(!tied);
        }
    }
    #[test]
    fn selected_dealer_and_mode_control_direction_without_address_rewrite(){
        let state=json!({"products":[],"aliases":[],"clients":[
            {"id":"c","name":"가상악기사","address":"서울특별시 종로구 삼일대로 428",
             "phone":"02-123-4567","active":true}]});
        let raw="가상악기사\n서울시 종로구 삼일대루 428\n02-123-4567\n수취인: 김가상\n010-2345-6789";
        let run=|mode|super::super::execute("analyze_order",json!({"raw":raw,"state":state,
            "client":{"id":"c","orderType":mode}})).unwrap();
        let dealer=run("DEALER");
        assert_eq!(dealer["senderContext"]["hypothesisApplied"],false);
        assert!(dealer["senderContext"]["records"].as_array().unwrap().iter().all(|e|e["direction"]=="recipient"));
        let agency=run("AGENCY");
        assert!(agency["senderContext"]["records"].as_array().unwrap().iter().any(|e|e["addressCore"]==true));
        assert!(agency["senderContext"]["records"].as_array().unwrap().iter().all(|e|e["direction"]=="sender"));
    }
}
