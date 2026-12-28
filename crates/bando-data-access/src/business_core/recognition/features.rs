//! Shared, candidate-derived document features. No catalog search, final
//! type selection, learned scores or recipient assignment happens here.
use super::{DocumentCandidates,DocumentOccurrence,DocumentSpan,SourceGeometry,InterveningLines,Evidence};

const NAME:u16=1;
const CONTACT:u16=2;
const ADDRESS:u16=4;
const PRODUCT:u16=8;
const QUANTITY:u16=16;
const NOTE:u16=32;
const ZONE:u16=64;
const OTHER:u16=128;
const CORE:u16=NAME|CONTACT|ADDRESS|PRODUCT|QUANTITY;
const LOCAL_PERIOD_LIMIT:usize=32;
// Scope and direct-relation proof semantics changed; older proof records
// are retained for replay, not accepted as current independent proof.
pub(super) const LEARNING_SOURCE_EVIDENCE_VERSION:u64=4;

fn role(kind:&str)->u16{
    match kind{
        "name"=>NAME,
        "phone"|"mobile"|"contact_lexical"=>CONTACT,
        "address"|"address_detail"=>ADDRESS,
        "registered"|"alias"|"color"|"semantic"=>PRODUCT,
        // This type-only rival is not a product token in the frozen
        // v3 key or operational delivery layout.
        "product_type"=>0,
        "quantity"=>QUANTITY,
        "note"|"dispatch"=>NOTE,
        "sender_zone"|"recipient_zone"|"common_zone"|"record_boundary"=>ZONE,
        _=>OTHER,
    }
}

pub(super) fn learning_role(kind:&str)->u16{
    if kind=="product"{PRODUCT}else{role(kind)&CORE}
}

// Normalize the existing source projection once per document and role.
// No selected owner, score or learning policy enters this ordering.
pub(super) fn learning_target_spans(first:&serde_json::Value,target_kind:&str)->Vec<(usize,usize)>{
    let bit=learning_role(target_kind);
    if bit==0{return Vec::new();}
    let structure=&first["documentStructure"];
    let bounds=|v:&serde_json::Value|->Option<(usize,usize)>{
        let start=usize::try_from(v["start"].as_u64()?).ok()?;
        let end=usize::try_from(v["end"].as_u64()?).ok()?;
        (start<end).then_some((start,end))
    };
    let mut spans=Vec::new();
    if let Some(slots)=structure["structuralSlots"].as_array(){
        for slot in slots{
            if slot["roles"].as_u64().is_some_and(|r|r&u64::from(bit)!=0){
                if let Some(range)=bounds(slot){spans.push(range);}
            }
        }
    }
    // Modern rank uses the common discovery pool, including roles
    // that the first selected result did not project. Keep the older
    // source representation only for older snapshots.
    let evidence=&structure["learningSourceEvidence"];
    if matches!(evidence["version"].as_u64(),Some(1..=LEARNING_SOURCE_EVIDENCE_VERSION)){
        for c in evidence["occurrences"].as_array().into_iter().flatten(){
            let kind=c["kind"].as_str().unwrap_or("");
            let target=if target_kind=="product"{matches!(kind,"registered"|"alias"|"semantic"|"product")}
                else{kind==target_kind};
            if target{if let Some(range)=bounds(c){spans.push(range);}}
        }
    }else{
        // Legacy start-only slots cannot prove a distinct occurrence.
        for c in first["candidates"].as_array().into_iter().flatten(){
            if c["kind"].as_str()==Some(target_kind){
                if let Some(range)=bounds(c){spans.push(range);}
            }
        }
    }
    spans.sort_unstable_by_key(|&(a,b)|(a,std::cmp::Reverse(b)));
    let mut distinct:Vec<(usize,usize)>=Vec::new();
    for range in spans{
        // The shared detector already collapses nested alternatives.
        // Do not count an alias/suffix inside that token as a new target.
        if distinct.last().is_some_and(|r|r.0<=range.0&&range.1<=r.1){continue;}
        distinct.push(range);
    }
    distinct
}
// Relative target identity inside a frozen document, not an absolute
// offset or generated item ID. The nearest target retains the old label.
pub(super) fn learning_target_rank(distinct:&[(usize,usize)],source:usize,target:(usize,usize))->Option<usize>{
    if source==target.0{return None;}
    let mut matching=distinct.iter().filter(|r|r.0<=target.0&&target.1<=r.1);
    let anchor=*matching.next()?;
    if matching.next().is_some()||distinct.iter().any(|r|*r!=anchor&&r.0<anchor.1&&anchor.0<r.1){
        return None;
    }
    Some(if target.0<source{
        distinct.iter().filter(|r|anchor.0<=r.0&&r.0<source).count()
    }else{distinct.iter().filter(|r|source<r.0&&r.0<=anchor.0).count()})
}

/// All candidates at one start position remain alternatives; no score
/// or catalog identity is used to select a preferred information type.
#[derive(Debug,PartialEq,Eq)]
pub(super) struct FeatureSlot{
    pub(super) span:DocumentSpan,
    pub(super) line:usize,
    pub(super) paragraph:usize,
    pub(super) roles:u16,
    pub(super) candidates:std::ops::Range<usize>,
}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub(super) struct Position{
    pub(super) line:usize,
    pub(super) paragraph:usize,
    pub(super) scalar:usize,
    pub(super) utf16:usize,
}
#[derive(Debug,PartialEq,Eq)]
pub(super) struct Relation{
    pub(super) line_delta:i64,
    pub(super) scalar_delta:i64,
    pub(super) utf16_delta:i64,
    pub(super) same_paragraph:bool,
    pub(super) gap:InterveningLines,
}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
struct Token{
    roles:u16,
    span:DocumentSpan,
    paragraph:usize,
}
/// Half-open indices in the structural sequence, including an optional
/// observed incomplete final cycle. The source span is never synthesized.
#[derive(Debug,Clone,PartialEq,Eq)]
pub(super) struct Repeat{
    pub(super) start:usize,
    pub(super) end:usize,
    pub(super) period:usize,
    pub(super) cycles:usize,
    pub(super) remainder:usize,
    pub(super) span:DocumentSpan,
}
#[cfg(test)]
#[derive(Debug,PartialEq,Eq)]
pub(super) struct LocalStructure{
    pub(super) paragraph:usize,
    pub(super) slots:std::ops::Range<usize>,
    pub(super) roles:Vec<u16>,
}
/// Versioned canonical structure, not a hash of raw text. Distance,
/// multiplicity, catalog IDs, aliases, scores and contact values never
/// participate in equality. Raw features remain separately available.
#[derive(Debug,Clone,PartialEq,Eq,Hash)]
pub(super) struct PatternIdentity{
    pub(super) version:u8,
    pub(super) roles:Vec<u16>,
}
pub(super) struct DocumentFeatures<'g,'a,'s>{
    geometry:&'g SourceGeometry<'a>,
    pub(super) document:&'g DocumentCandidates<'a,'s>,
     pub(super) occurrences:&'g [DocumentOccurrence<'s>],
    pub(super) slots:Vec<FeatureSlot>,
    structural:Vec<Token>,
    structural_sources:Vec<StructuralSourceSlot>,
    pub(super) repeats:Vec<Repeat>,
    #[cfg(test)]
    pub(super) local:Vec<LocalStructure>,
    pub(super) pattern:PatternIdentity,
    // The same document-wide layout hypotheses supply direction evidence
    // and the normalized identity. Historical frozen keys are immutable.
    delivery_patterns:Vec<Vec<u16>>,
    // Compact directed adjacency. Arbitrary candidate pairs are queried
    // on demand instead of materializing the Cartesian product.
    #[cfg(test)]
    pub(super) next_same_role:Vec<Vec<usize>>,
}
fn delta(from:usize,to:usize)->i64{to as i64-from as i64}
pub(super) fn position(geometry:&SourceGeometry<'_>,offset:usize)->Position{
    let scalar=geometry.utf16_boundaries.binary_search_by_key(&offset,|&(byte,_)|byte)
        .expect("feature offset must be a source character boundary");
    let line=geometry.lines.partition_point(|line|line.start<=offset).saturating_sub(1);
    Position{line,paragraph:geometry.lines[line].paragraph,
        scalar,utf16:geometry.utf16_boundaries[scalar].1}
}
pub(super) fn relation(geometry:&SourceGeometry<'_>,from:usize,to:usize)->Relation{
    let a=position(geometry,from);
    let b=position(geometry,to);
    Relation{line_delta:delta(a.line,b.line),scalar_delta:delta(a.scalar,b.scalar),
        utf16_delta:delta(a.utf16,b.utf16),same_paragraph:a.paragraph==b.paragraph,
        gap:geometry.gap(a.line.min(b.line),a.line.max(b.line))}
}
// Ephemeral view of the common repeat detector, never persisted as a
// learned pattern. Cycle membership is source evidence, not ownership.
pub(super) struct DeliveryCycles{
    event_cycles:Vec<Option<usize>>,
    pub(super) name_direction:Option<bool>,
}
impl DeliveryCycles{
    pub(super) fn cycle_of(&self,index:usize)->Option<usize>{
        self.event_cycles.get(index).copied().flatten()
    }
}
impl<'g,'a,'s> DocumentFeatures<'g,'a,'s>{
    pub(super) fn build(geometry:&'g SourceGeometry<'a>,document:&'g DocumentCandidates<'a,'s>)->Option<Self>{
 
        let occurrences=document.complete_occurrences()?;
        let mut slots=Vec::new();
        let mut begin=0;
        while begin<occurrences.len(){
            let start=occurrences[begin].span.start;
            let mut end=begin+1;
            while end<occurrences.len()&&occurrences[end].span.start==start{end+=1;}
            let group=&occurrences[begin..end];
            let pos=position(geometry,start);
            let roles=group.iter().fold(0,|mask,c|mask|role(c.kind));
            let span=DocumentSpan{start,end:group.iter().map(|c|c.span.end).max().unwrap_or(start)};
            slots.push(FeatureSlot{span,line:pos.line,paragraph:pos.paragraph,roles,candidates:begin..end});
            begin=end;
        }
        let (structural,structural_sources)=structural_tokens(&slots,occurrences);
        let repeats=find_repeats(&structural);
        let grouped=group_delivery_roles(&structural,occurrences);
        let delivery_patterns=compatible_delivery_hypotheses(&grouped);
        let pattern=normalized_pattern(&grouped);
        #[cfg(test)]
        let local={
        let mut local=Vec::new();
        let mut start=0;
        while start<slots.len(){
            let paragraph=slots[start].paragraph;
            let end=start+slots[start..].partition_point(|s|s.paragraph==paragraph);
            let first=structural.partition_point(|t|t.paragraph<paragraph);
            let last=structural.partition_point(|t|t.paragraph<=paragraph);
            local.push(LocalStructure{paragraph,slots:start..end,
                roles:structural[first..last].iter().map(|t|t.roles).collect()});
            start=end;
        }
        local
        };
        #[cfg(test)]
        let next_same_role={
        let mut next_same_role=vec![Vec::new();slots.len()];
        let mut last:[Option<usize>;8]=[None;8];
        for (i,slot) in slots.iter().enumerate(){
            for bit in 0..8{
                if slot.roles&(1<<bit)!=0{
                    if let Some(previous)=last[bit]{next_same_role[previous].push(i);}
                    last[bit]=Some(i);
                }
            }
        }
        for edges in &mut next_same_role{edges.sort_unstable();edges.dedup();}
        next_same_role
        };
        Some(Self{geometry,document,occurrences,slots,structural,structural_sources,repeats,
            #[cfg(test)] local,
            pattern,delivery_patterns,
            #[cfg(test)] next_same_role,
        })
    }
    // Derive delivery cycles once from the existing role sequence and
    // repeat detector. A name is an optional field, not a cycle delimiter.
    // The optional-name view is accepted only when actual non-name roles
    // repeat and every written name can be located without ambiguity.
    pub(super) fn delivery_cycles(&self,events:&[Evidence],
        excluded:&std::collections::HashSet<usize>)->Option<DeliveryCycles>{
        let mut selected=events.iter().enumerate().filter_map(|(i,e)|{
            if excluded.contains(&i){return None;}
            let roles=learning_role(e.kind);
            (roles!=0).then_some((i,Token{roles,span:DocumentSpan{start:e.start,end:e.end},
                paragraph:e.paragraph}))
        }).collect::<Vec<_>>();
        selected.sort_by_key(|(_,t)|(t.span.start,t.span.end));
        // Independent paragraph compositions are an observed relation,
        // not an exact periodic template. A missing role cannot shift
        // the phase of another separately supported block.
        // Blank lines alone are insufficient: require independent
        // written destination evidence and another core role in every
        // block. Multiple names within a paragraph and standalone
        // continuation paragraphs remain for the general evaluator.
        // Use only established source roles; no missing role is filled.
        let mut blocks=Vec::<(usize,std::ops::Range<usize>)>::new();
        let mut begin=0;
        while begin<selected.len(){
            let paragraph=selected[begin].1.paragraph;
            let end=begin+selected[begin..].partition_point(|(_,t)|t.paragraph==paragraph);
            blocks.push((paragraph,begin..end));begin=end;
        }
        let independently_bounded=blocks.len()>1&&blocks.iter().all(|(_,range)|{
            let block=&selected[range.clone()];
            let roles=block.iter().fold(0,|mask,(_,t)|mask|t.roles);
            let names=block.iter().filter(|(_,t)|t.roles==NAME).count();
            let explicit=block.iter().any(|(i,t)|t.roles==NAME&&
                events[*i].reason=="명시적 수취인 이름");
            let destination=roles&(ADDRESS|CONTACT)==(ADDRESS|CONTACT);
            names<=1&&roles.count_ones()>=2&&(explicit||destination)
                &&roles&(PRODUCT|QUANTITY)!=0
        });
        if independently_bounded{
            let mut event_cycles=vec![None;events.len()];
            for (cycle,(_,range)) in blocks.iter().enumerate(){
                for &(i,_) in &selected[range.clone()]{event_cycles[i]=Some(cycle);}
            }
            // No global direction is imposed on independently supported
            // blocks. Local written order may vary between deliveries.
            return Some(DeliveryCycles{event_cycles,name_direction:None});
        }
        let evaluate=|omit_name:bool|->Option<DeliveryCycles>{
            let tokens=selected.iter().filter(|(_,t)|!omit_name||t.roles!=NAME)
                .map(|(_,t)|*t).collect::<Vec<_>>();
            let grouped=group_delivery_roles(&tokens,self.occurrences);
            let p=period(&grouped)?;
            let layout=&grouped[..p];
            let roles=layout.iter().fold(0,|bits,t|bits|t.roles);
            // A repeated single field is not a distinct delivery pattern.
            if !delivery_repeat_layout(layout){return None;}
            if omit_name&&roles&(ADDRESS|CONTACT)==0{return None;}
            let mut event_cycles=vec![None;events.len()];
            let count=grouped.len().div_ceil(p);
            let cycle=|at:usize|grouped.partition_point(|t|t.span.start<=at)
                .checked_sub(1).filter(|&i|at<grouped[i].span.end).map(|i|i/p);
            let mut paragraph_cycles=std::collections::HashMap::<usize,Vec<usize>>::new();
            for (i,t) in grouped.iter().enumerate(){
                let cs=paragraph_cycles.entry(t.paragraph).or_default();
                if cs.last().copied()!=Some(i/p){cs.push(i/p);}
            }
            let mut names=vec![0usize;count];
            for &(i,t) in &selected{
                let c=if omit_name&&t.roles==NAME{
                    // Missing-name alignment must not rotate a pattern or
                    // attach an intervening name to an arbitrary cycle.
                    let local=paragraph_cycles.get(&t.paragraph)?;
                    if local.len()==1{Some(local[0])}else{
                        // A paragraph can contain several delivery cycles.
                        // Compare all local spans: a name before/after the
                        // complete sequence has only one adjacent cycle;
                        // a name between two cycles has two explanations.
                        // Do not use a distance threshold or a default
                        // name-first order to break that ambiguity.
                        let mut preceding=None;
                        let mut following=None;
                        let mut containing=None;
                        for &c in local{
                            let begin=c*p;
                            let end=((c+1)*p).min(grouped.len());
                            let first=grouped[begin].span.start;
                            let last=grouped[end-1].span.end;
                            if last<=t.span.start{preceding=Some(c);}
                            else if t.span.end<=first{if following.is_none(){following=Some(c);}}
                            else if first<=t.span.start&&t.span.end<=last{containing=Some(c);}
                        }
                        match (containing,preceding,following){
                            (Some(c),_,_)=>Some(c),
                            (None,Some(c),None)|(None,None,Some(c))=>Some(c),
                            _=>return None,
                        }
                    }
                }else{cycle(t.span.start)};
                if t.roles==NAME{
                    let c=c?;
                    names[c]+=1;
                    if names[c]>1{return None;}
                }
                event_cycles[i]=c;
            }
            // Notes do not establish a core role or a new cycle. They
            // may consume an already observed cycle when their full span
            // lies within it. A note in the gap between cycles stays
            // unknown; do not extend the inferred layout to capture it.
            let spans=grouped.chunks(p).map(|tokens|DocumentSpan{
                start:tokens[0].span.start,
                end:tokens.iter().map(|t|t.span.end).max().unwrap_or(tokens[0].span.end),
            }).collect::<Vec<_>>();
            for (i,e) in events.iter().enumerate(){
                if e.kind!="note"||excluded.contains(&i){continue;}
                let at=spans.partition_point(|span|span.start<=e.start).checked_sub(1);
                if let Some(c)=at.filter(|&c|e.end<=spans[c].end&&
                    (c==0||spans[c-1].end<=e.start)&&
                    spans.get(c+1).is_none_or(|next|e.end<=next.start)){
                    event_cycles[i]=Some(c);
                }
            }
            let name_direction=if omit_name{None}else{
                observed_delivery_order(layout,PRODUCT).map(|name_first|!name_first)
            };
            Some(DeliveryCycles{event_cycles,name_direction})
        };
        evaluate(false).or_else(||evaluate(true))
    }
    /// The full and partial orders are views of the same slots; gaps and
    /// competing same-start roles stay visible, never resolved by this module.
    #[cfg(test)]
    pub(super) fn sequence(&self)->impl Iterator<Item=&FeatureSlot>{self.slots.iter()}
    #[cfg(test)]
    pub(super) fn partial_order(&self,from:usize,to:usize)->Option<Relation>{
        let a=self.slots.get(from)?;
        let b=self.slots.get(to)?;
        Some(self.between(a.span.start,b.span.start))
    }
    pub(super) fn between(&self,from:usize,to:usize)->Relation{relation(self.geometry,from,to)}
    // Evidence of a shared repeated cycle, not merely a shared document.
    // Unknown offsets or non-repeating sections provide no repeat vote.
    pub(super) fn repeat_relation(&self,a:usize,b:usize)->Option<(usize,usize,usize)>{
        let index=|at:usize|self.structural.partition_point(|t|t.span.start<=at)
            .checked_sub(1).filter(|&i|at<self.structural[i].span.end);
        let (a,b)=(index(a)?,index(b)?);
        let (id,r)=self.repeats.iter().enumerate().find(|(_,r)|
            r.start<=a&&a<r.end&&r.start<=b&&b<r.end)?;
        Some((id,(a-r.start)/r.period,(b-r.start)/r.period))
    }
    // A lexical repeat may describe several contacts or items inside
    // one delivery. Only a repeat of a destination-bearing composition
    // is evidence for a different delivery. Keep the original repeat
    // index and learning projection intact for material-level relations.
    pub(super) fn delivery_repeat_relation(&self,a:usize,b:usize)->Option<(usize,usize,usize)>{
        let relation=self.repeat_relation(a,b)?;
        let r=&self.repeats[relation.0];
        let layout=&self.structural[r.start..r.start+r.period];
        delivery_repeat_layout(layout).then_some(relation)
    }
    pub(super) fn same_repeat_cycle(&self,a:usize,b:usize)->Option<bool>{
        self.repeat_relation(a,b).map(|(_,a,b)|a==b)
    }
    // Infer written order from the existing structural cycles and
    // single-name paragraphs, before any individual ownership decision.
    // The general name-first tendency is an initial hypothesis only;
    // an unsupported or conflicting hypothesis contributes no owner score.
    pub(super) fn delivery_order(&self,kind:&str,initial_bonus:i64)->(bool,Option<bool>){
        let field=if kind=="product"{PRODUCT}else{role(kind)};
        let initial=initial_bonus>0;
        (initial,infer_delivery_order(&self.structural,&self.repeats,&self.delivery_patterns,field))
    }
    // This transient observation uses the same lexical tokens and pattern
    // detector as the recipient engine. Ranges describe a competing view;
    // they neither mutate the candidate pool nor assign an owner.
    pub(super) fn delivery_orders_in(&self,ranges:&[DocumentSpan])->[Option<bool>;2]{
        let tokens=self.structural.iter().copied().filter(|t|{
            let i=ranges.partition_point(|r|r.end<=t.span.start);
            ranges.get(i).is_some_and(|r|r.start<=t.span.start&&t.span.end<=r.end)
        }).collect::<Vec<_>>();
        let repeats=find_repeats(&tokens);
        let grouped=group_delivery_roles(&tokens,self.occurrences);
        let patterns=compatible_delivery_hypotheses(&grouped);
        [ADDRESS,CONTACT].map(|field|infer_delivery_order(&tokens,&repeats,&patterns,field))
    }
    // Persist only the common feature projection, not a second parser's
    // reconstruction from selected fields. Source positions are UTF-16
    // so the frozen observation/audit ledger can join them exactly.
    // Borrow the original slot/provenance pairs for learning consumers;
    // neither the source classification nor its normalization is rerun.
    pub(super) fn learning_slots(&self)->impl Iterator<Item=(&FeatureSlot,u16,u16,&[(DocumentSpan,u16,DocumentSpan)])>+'_{
        self.slots.iter().zip(&self.structural_sources)
            .map(|(slot,source)|(slot,source.learning_roles(slot),source.independent_roles,source.nested.as_slice()))
    }
    pub(super) fn learning_projection(&self)->serde_json::Value{
        use serde_json::json;
        let slots=self.slots.iter().zip(&self.structural_sources).filter(|(s,_)|s.roles!=0).map(|(s,source)|{
            let p=position(self.geometry,s.span.start);
            let nested=source.nested.iter().map(|&(span,role,parent)|json!({
                "end":self.geometry.utf16(span.end),"role":role,
                "parentStart":self.geometry.utf16(parent.start),"parentEnd":self.geometry.utf16(parent.end)
            })).collect::<Vec<_>>();
            json!({"start":p.utf16,"scalar":p.scalar,"line":p.line,
                "paragraph":p.paragraph,"roles":source.learning_roles(s),"structuralSource":{
                    "independentRoles":source.independent_roles,"foldedQuantity":source.folded_quantity,
                    "nested":nested}})
        }).collect::<Vec<_>>();
        let structural_slots=self.structural.iter().map(|t|json!({
            "start":self.geometry.utf16(t.span.start),"end":self.geometry.utf16(t.span.end),
            "roles":t.roles
        })).collect::<Vec<_>>();
        let repeats=self.repeats.iter().map(|r|json!({
            "start":self.geometry.utf16(r.span.start),"end":self.geometry.utf16(r.span.end),
            "period":r.period,"cycles":r.cycles,"remainder":r.remainder
        })).collect::<Vec<_>>();
        // Exact lexical occurrences, before any selected field/owner/SKU.
        // Keep the role family (including non-core alternatives) and its
        // extent rather than guessing a role from an aggregated slot mask.
        let occurrences=self.occurrences.iter().filter(|c|
            c.span.start<c.span.end&&
            !matches!(c.kind,"record_boundary"|"recipient_zone"|"common_zone"|"sender_zone"))
            .map(|c|json!({"start":self.geometry.utf16(c.span.start),
                "end":self.geometry.utf16(c.span.end),"kind":c.kind}))
            .collect::<Vec<_>>();
        json!({"schemaVersion":2,"pattern":{"version":self.pattern.version,"roles":self.pattern.roles},
            "structuralSourceVersion":1,"slots":slots,"structuralSlots":structural_slots,"repeats":repeats,
            "order":self.structural_order().collect::<Vec<_>>(),
            "learningSourceEvidence":{"version":LEARNING_SOURCE_EVIDENCE_VERSION,"occurrences":occurrences,"boundaries":[],"relations":[]}})
    }
    pub(super) fn structural_order(&self)->impl Iterator<Item=u16>+'_{
        self.structural.iter().map(|t|t.roles)
    }
    /// Signed distance between the nearest edges of independent source
    /// ranges. Overlapping competing candidates have zero gap.
    #[cfg(test)]
    pub(super) fn candidate_gap(&self,from:usize,to:usize)->Option<(i64,i64)>{
        let a=self.occurrences.get(from)?.span;
        let b=self.occurrences.get(to)?.span;
        let (start,end,sign)=if a.end<=b.start{(a.end,b.start,1)}
            else if b.end<=a.start{(b.end,a.start,-1)}
            else{return Some((0,0));};
        let r=self.between(start,end);
        Some((sign*r.scalar_delta,sign*r.utf16_delta))
    }
}
// Only consecutive, unambiguous same-role core fields in the same
// paragraph can share a pattern slot. Source candidates and raw repeats
// remain untouched. Explicit zone markers stop grouping; ordinary
// record-boundary proposals alone are not confirmed recipient breaks.
fn infer_delivery_order(structural:&[Token],repeats:&[Repeat],delivery_patterns:&[Vec<u16>],field:u16)->Option<bool>{
        // A compatible layout covers every observed core role in source
        // order, allowing omissions without manufacturing missing facts.
        // When all such layouts agree on a role's direction, use that
        // agreement rather than demanding an exact token repeat.
        // An uncertain role alone is not an observed endpoint.
        if !structural.iter().any(|t|t.roles==field){return None;}
        let mut compatible=delivery_patterns.iter().filter_map(|layout|{
            let name=layout.iter().position(|&r|r==NAME)?;
            let at=layout.iter().position(|&r|r==field)?;
            Some(name<at)
        });
        if let Some(first)=compatible.next(){
            // The document-wide compatible layouts are already competing
            // explanations of the written order. A disagreement is not
            // missing evidence: do not replace it with a local direction.
            return compatible.all(|order|order==first).then_some(first);
        }
        // No compatible layout supplies this role. Existing local and
        // exact-repeat observations may still supply independent evidence.
        let mut observed=None;
        let mut conflict=false;
        let mut observe=|tokens:&[Token]|{
            if let Some(order)=observed_delivery_order(tokens,field){
                if observed.is_some_and(|previous|previous!=order){conflict=true;}
                else{observed=Some(order);}
            }
        };
        for r in repeats{
            // Full cycles repeat the same roles; the phase is anchored
            // to the observed start, never rotated to favor a name.
            observe(&structural[r.start..r.start+r.period]);
        }
        let mut start=0;
        while start<structural.len(){
            let end=start+structural[start..].partition_point(|t|
                t.paragraph==structural[start].paragraph);
            observe(&structural[start..end]);
            start=end;
        }
        if conflict{None}else{observed}
}
fn group_delivery_roles(tokens:&[Token],occurrences:&[DocumentOccurrence<'_>])->Vec<Token>{
    let mut grouped:Vec<Token>=Vec::with_capacity(tokens.len());
    let mut zones=occurrences.iter().filter(|c|
        matches!(c.kind,"sender_zone"|"recipient_zone"|"common_zone")).peekable();
    for &t in tokens{
        let mut zone=false;
        while zones.peek().is_some_and(|c|c.span.start<=t.span.start){
            if let Some(c)=zones.next(){
                zone|=grouped.last().is_some_and(|p|p.span.start<c.span.start);
            }
        }
        if let Some(p)=grouped.last_mut(){
            if !zone&&p.paragraph==t.paragraph&&p.roles==t.roles&&
                matches!(t.roles,CONTACT|ADDRESS|PRODUCT){
                p.span.end=p.span.end.max(t.span.end);
                continue;
            }
        }
        grouped.push(t);
    }
    grouped
}
// The same cyclic slot matcher serves definite and competing roles.
 // Its state is only the next position in one observed template, not a
 // combination of field assignments. No name slot can be skipped: a
 // new cycle must consume a written NAME candidate. Other slots may be
 // absent, as in the previous inter-name subsequence contract.
fn matches_delivery_layout(tokens:&[Token],layout:&[u16])->bool{
    let Some(name)=layout.iter().position(|&r|r==NAME)else{return false;};
    debug_assert!(layout.len()<=CORE.count_ones() as usize);
    let mut states=1u16;
    for token in tokens{
        let mut next=0u16;
        for state in 0..=layout.len(){
            if states&(1u16<<state)==0{continue;}
            let mut slot=state%layout.len();
            for _ in 0..layout.len(){
                let role=layout[slot];
                if role&token.roles!=0{next|=1u16<<(slot+1);}
                if role==NAME{break;}
                slot=(slot+1)%layout.len();
            }
        }
        if next==0{return false;}
        states=next;
    }
    // Do not finish a record before its name was consumed. Requiring
    // the terminal phase to be after NAME preserves the old suffix
    // contract without manufacturing another recipient.
    states&!((1u16<<(name+1))-1)!=0
}
// Frozen v3 key normalization only. Never use this incomplete
// source-derived candidate generator as operational direction evidence.
// Retain the historical source-derived key contract for both existing
// and newly observed documents. No learned key migration here.
fn legacy_v3_learning_layouts(tokens:&[Token])->Vec<Vec<u16>>{
    if tokens.iter().any(|t|t.roles.count_ones()!=1||t.roles&CORE==0){return Vec::new();}
    let names=tokens.iter().enumerate().filter_map(|(i,t)|(t.roles==NAME).then_some(i)).collect::<Vec<_>>();
    if names.len()<2{return Vec::new();}
    let first=names[0];let last=*names.last().unwrap();
    let prefix=&tokens[..first];let suffix=&tokens[last+1..];
    let mut candidates=Vec::<Vec<u16>>::new();
    let mut offer=|before:&[Token],after:&[Token]|{
        let mut seen=NAME;
        let mut layout=Vec::new();
        for t in before{
            if seen&t.roles!=0{return;}
            seen|=t.roles;layout.push(t.roles);
        }
        layout.push(NAME);
        for t in after{
            if seen&t.roles!=0{return;}
            seen|=t.roles;layout.push(t.roles);
        }
        if layout.len()>1&&!candidates.contains(&layout){candidates.push(layout);}
    };
    let max_optional=CORE.count_ones() as usize-1;
    let first_gap=&tokens[first+1..names[1]];
    for cut in 0..=first_gap.len().min(max_optional){offer(prefix,&first_gap[..cut]);}
    let last_gap=&tokens[names[names.len()-2]+1..last];
    for count in 0..=last_gap.len().min(max_optional){
        offer(&last_gap[last_gap.len()-count..],suffix);
    }
    offer(prefix,suffix);
    for pair in names.windows(2){
        let gap=&tokens[pair[0]+1..pair[1]];
        if gap.len()>max_optional{continue;}
        for cut in 0..=gap.len(){offer(&gap[cut..],&gap[..cut]);}
    }
    candidates.retain(|layout|matches_delivery_layout(tokens,layout));
    candidates
}
// The grammar is finite because CORE has exactly five roles and each
// role occurs at most once per template. Cache its 260 nontrivial
// name-containing templates once. This is not a product of the
// document's token assignments or recipient owners.
fn fixed_role_layouts()->&'static [(u16,Vec<u16>)]{
    static LAYOUTS:std::sync::OnceLock<Vec<(u16,Vec<u16>)>>=std::sync::OnceLock::new();
    LAYOUTS.get_or_init(||{
        fn visit(used:u16,layout:&mut Vec<u16>,out:&mut Vec<(u16,Vec<u16>)>){
            if used&NAME!=0&&layout.len()>1{out.push((used,layout.clone()));}
            let mut available=CORE&!used;
            while available!=0{
                let role=1u16<<available.trailing_zeros();
                available&=!role;
                layout.push(role);
                visit(used|role,layout,out);
                layout.pop();
            }
        }
        let mut layouts=Vec::new();
        visit(0,&mut Vec::new(),&mut layouts);
        layouts
    }).as_slice()
}
// Operational direction hypotheses always use the same fixed
// grammar and source matcher, even when every role is definite.
// Required singleton roles cannot disappear; slots without any
// candidate source cannot enter the hypotheses. A compatible optional
// slot is not evidence of a written field or an owner assignment.
// Frozen v3 key generation is independent of these hypotheses.
fn compatible_delivery_hypotheses(tokens:&[Token])->Vec<Vec<u16>>{
    if tokens.iter().any(|t|t.roles&CORE==0)||
        tokens.iter().filter(|t|t.roles==NAME).take(2).count()<2{return Vec::new();}
    let available=tokens.iter().fold(0u16,|m,t|m|(t.roles&CORE));
    let required=tokens.iter().filter(|t|t.roles.count_ones()==1)
        .fold(0u16,|m,t|m|t.roles);
    fixed_role_layouts().iter().filter(|(roles,layout)|
        roles&!available==0&&required&!roles==0&&matches_delivery_layout(tokens,layout))
        .map(|(_,layout)|layout.clone()).collect()
}
// A block can support an order only when it contains one unambiguous
// name and all occurrences of the requested delivery role lie on one side.
fn observed_delivery_order(tokens:&[Token],field:u16)->Option<bool>{
    let mut names=tokens.iter().enumerate().filter(|(_,t)|t.roles&NAME!=0);
    let (name,token)=names.next()?;
    if token.roles!=NAME||names.next().is_some(){return None;}
    let mut before=false;
    let mut after=false;
    for (i,t) in tokens.iter().enumerate(){
        if t.roles&field==0{continue;}
        if t.roles!=field||i==name{return None;}
        before|=i<name;after|=i>name;
    }
    match (before,after){(false,true)=>Some(true),(true,false)=>Some(false),_=>None}
}
// Provenance is captured at the decision that normalizes each role.
// It is not inferred from the final token extent (which can also contain
// a folded quantity or other roles). Non-core-only slots have neither
// independent roles nor nested core sources.
#[derive(Default)]
struct StructuralSourceSlot{
    independent_roles:u16,
    folded_quantity:bool,
    nested:Vec<(DocumentSpan,u16,DocumentSpan)>,
}
impl StructuralSourceSlot{
    fn learning_roles(&self,slot:&FeatureSlot)->u16{
        self.nested.iter().fold(slot.roles|self.independent_roles,|mask,(_,role,_)|mask|*role)
    }
}
fn structural_tokens(slots:&[FeatureSlot],occurrences:&[DocumentOccurrence<'_>])
    ->(Vec<Token>,Vec<StructuralSourceSlot>){
    let mut tokens:Vec<Token>=Vec::new();
    let mut sources=Vec::with_capacity(slots.len());
    let mut role_parent:[Option<DocumentSpan>;5]=[None;5];
    let mut last_line=None;
    for slot in slots{
        if last_line!=Some(slot.line){role_parent=[None;5];last_line=Some(slot.line);}
        let mut source=StructuralSourceSlot::default();
        let mut end=slot.span.start;
        let mut type_only=0;
        for c in &occurrences[slot.candidates.clone()]{
            if c.kind=="product_type"&&c.span.start<c.span.end{
                // Preserve the old token/key projection, while the
                // existing learning provenance carries the type rival.
                if let Some(parent)=role_parent[PRODUCT.trailing_zeros() as usize]
                    .filter(|p|c.span.start<p.end&&c.span.end<=p.end){
                    source.nested.push((c.span,PRODUCT,parent));
                }else{type_only|=PRODUCT;}
            }
            let r=role(c.kind)&CORE;
            if r==0||c.span.end<=c.span.start{continue;}
            let bit=r.trailing_zeros() as usize;
            // Exactly the original normalization predicate, recording
            // the actual prior role extent rather than a token guess.
            if let Some(parent)=role_parent[bit].filter(|p|
                c.span.start<p.end&&c.span.end<=p.end){
                source.nested.push((c.span,r,parent));
            }else{
                source.independent_roles|=r;
                end=end.max(c.span.end);
            }
        }
        for c in &occurrences[slot.candidates.clone()]{
            let r=role(c.kind)&CORE;
            if r!=0{
                let bit=r.trailing_zeros() as usize;
                if role_parent[bit].is_none_or(|p|c.span.end>p.end){
                    role_parent[bit]=Some(c.span);
                }
            }
        }
        source.nested.sort_unstable();source.nested.dedup();
        if source.independent_roles!=0{
            source.folded_quantity=append_structural_token(&mut tokens,Token{
                roles:source.independent_roles,span:DocumentSpan{start:slot.span.start,end},paragraph:slot.paragraph});
        }
        source.independent_roles|=type_only;
        sources.push(source);
    }
    (tokens,sources)
}
// Shared optional quantity normalization. Learning supplies only already
// verified, disjoint source occurrences; discovery retains its nested
// candidate collection above.
fn append_structural_token(tokens:&mut Vec<Token>,token:Token)->bool{
    if token.roles==QUANTITY{
        if let Some(previous)=tokens.last_mut(){
            if previous.roles==PRODUCT&&previous.paragraph==token.paragraph{
                previous.span.end=previous.span.end.max(token.span.end);return true;
            }
        }
    }
    tokens.push(token);false
}
// Coordinates here are frozen UTF-16 source offsets, not synthetic
// sequence indices or new candidate discoveries. The common repeat
// detector only compares roles, source ordering and paragraph identity.
pub(super) fn verified_learning_repeats(slots:&[(usize,usize,usize,u16)])->Vec<Repeat>{
    let mut tokens=Vec::with_capacity(slots.len());
    for &(start,end,paragraph,roles) in slots{
        if roles==0{continue;}
        append_structural_token(&mut tokens,Token{roles,span:DocumentSpan{start,end},paragraph});
    }
    find_repeats(&tokens)
}
/// Exact shortest period for a complete sequence (including a truncated
/// final prefix), using the linear prefix-function. Require two cycles
/// before claiming a repeated structure.
fn delivery_repeat_layout(tokens:&[Token])->bool{
    // Distinct core roles in actual source slots, not competing labels
    // on a single span. No particular written ordering is required.
    let roles=tokens.iter().filter(|t|t.roles.count_ones()==1)
        .fold(0,|mask,t|mask|t.roles);
    roles.count_ones()>=2&&roles&(NAME|ADDRESS|CONTACT)!=0
}
fn period(tokens:&[Token])->Option<usize>{
    let n=tokens.len();
    if n<2{return None;}
    let mut prefix=vec![0usize;n];
    for i in 1..n{
        let mut j=prefix[i-1];
        while j>0&&tokens[i].roles!=tokens[j].roles{j=prefix[j-1];}
        if tokens[i].roles==tokens[j].roles{j+=1;}
        prefix[i]=j;
    }
    let p=n-prefix[n-1];
    (p<=n/2).then_some(p)
}
fn run(tokens:&[Token],start:usize,end:usize,p:usize)->Repeat{
    let len=end-start;
    Repeat{start,end,period:p,cycles:len/p,remainder:len%p,
        span:DocumentSpan{start:tokens[start].span.start,
            end:tokens[start..end].iter().map(|t|t.span.end).max().unwrap()}}
}
fn local_runs(tokens:&[Token],start:usize,end:usize,out:&mut Vec<Repeat>){
    if let Some(p)=period(&tokens[start..end]){
        out.push(run(tokens,start,end,p));return;
    }
    let mut i=start;
    while i+1<end{
        let limit=LOCAL_PERIOD_LIMIT.min((end-i)/2);
        let candidate=(1..=limit).find(|&p|
            (0..p).all(|j|tokens[i+j].roles==tokens[i+p+j].roles));
        if let Some(p)=candidate{
            let mut stop=i+2*p;
            while stop<end&&tokens[stop].roles==tokens[i+(stop-i)%p].roles{stop+=1;}
            out.push(run(tokens,i,stop,p));i=stop;
        }else{i+=1;}
    }
}
fn find_repeats(tokens:&[Token])->Vec<Repeat>{
    if let Some(p)=period(tokens){return vec![run(tokens,0,tokens.len(),p)];}
    // Detect exact paragraph patterns even when the period exceeds the
    // bounded local search. Fall back to a bounded scan of irregular data.
    let mut exact=Vec::new();
    let mut i=0;
    while i<tokens.len(){
        let end=i+tokens[i..].partition_point(|t|t.paragraph==tokens[i].paragraph);
        if let Some(p)=period(&tokens[i..end]){exact.push(run(tokens,i,end,p));}
        i=end;
    }
    let mut result=Vec::new();
    let mut start=0;
    for r in exact{
        local_runs(tokens,start,r.start,&mut result);
        start=r.end;result.push(r);
    }
    local_runs(tokens,start,tokens.len(),&mut result);
    result
}
// Frozen v3 serialization: only the historical unique observed
// layout can normalize optional slots. The operational hypothesis set
// must not feed this key. Older snapshots remain untouched.
fn normalized_pattern(grouped:&[Token])->PatternIdentity{
    let legacy=legacy_v3_learning_layouts(grouped);
    let roles=match legacy.as_slice(){
        [layout]=>layout.clone(),
        _=>canonical(grouped,&find_repeats(grouped)),
    };
    PatternIdentity{version:3,roles}
}
fn canonical(tokens:&[Token],repeats:&[Repeat])->Vec<u16>{
    let mut roles=Vec::new();
    let mut i=0;
    for r in repeats{
        roles.extend(tokens[i..r.start].iter().map(|t|t.roles));
        roles.extend(tokens[r.start..r.start+r.period].iter().map(|t|t.roles));
        i=r.end;
    }
    roles.extend(tokens[i..].iter().map(|t|t.roles));
    // A block's consecutive product fields are independent quantities,
    // not distinct document-writing patterns. Do not collapse other roles.
    roles.dedup_by(|a,b|*a==PRODUCT&&*b==PRODUCT);
    // Unequal item counts can hide a repeated recipient cycle in the
    // original sequence. Normalize item multiplicity before checking
    // the canonical sequence once more. Do not rewrite source repeats.
    let normalized=roles.iter().enumerate().map(|(i,&roles)|Token{
        roles,span:DocumentSpan{start:i,end:i+1},paragraph:0}).collect::<Vec<_>>();
    if let Some(p)=period(&normalized){roles.truncate(p);}
    roles
}

#[cfg(test)]
mod tests{
    use super::*;
    fn token_sequence(roles:&[u16])->Vec<Token>{
        roles.iter().enumerate().map(|(i,&roles)|Token{roles,
            span:DocumentSpan{start:i,end:i+1},paragraph:0}).collect()
    }
    #[test]
    fn relative_rank_does_not_count_nested_candidates_as_separate_targets(){
        use serde_json::json;
        let mut first=json!({"documentStructure":{"structuralSlots":[
            {"start":0,"end":5,"roles":8},{"start":8,"end":13,"roles":8}]},
            "candidates":[{"kind":"product","start":0,"end":5},
                {"kind":"product","start":2,"end":5},{"kind":"product","start":8,"end":13},
                {"kind":"product","start":8,"end":13}]});
        let targets=learning_target_spans(&first,"product");
        assert_eq!(learning_target_rank(&targets,15,(0,5)),Some(2));
        assert_eq!(learning_target_rank(&targets,15,(8,13)),Some(1));
        first["documentStructure"]=json!({"slots":[{"start":0,"roles":8},{"start":2,"roles":8},{"start":8,"roles":8}]});
        let targets=learning_target_spans(&first,"product");
        assert_eq!(learning_target_rank(&targets,15,(0,5)),Some(2));
        assert_eq!(learning_target_rank(&targets,15,(2,5)),Some(2));
    }
    #[test]
    fn common_nested_address_projection_preserves_verified_repeat_learning(){
        use serde_json::{json,Value};
        let raw="가 ABC DEF\n나 GHI JKL";
        let geometry=SourceGeometry::new(raw);
        let mut occurrences=Vec::new();
        let mut candidates=Vec::new();
        let mut recipients=Vec::new();
        for (i,(name,address,suffix)) in [("가","ABC DEF","DEF"),("나","GHI JKL","JKL")].into_iter().enumerate(){
            let mut sources=Vec::new();
            for (kind,word,linked) in [("name",name,true),("address",address,true),("address",suffix,false)]{
                let start=raw.find(word).unwrap();let end=start+word.len();
                occurrences.push(DocumentOccurrence{span:DocumentSpan{start,end},kind,product:None,alias:None});
                let a=geometry.utf16(start);let b=geometry.utf16(end);
                candidates.push(json!({"start":a,"end":b,"text":word,"kind":kind,"value":word}));
                if linked{sources.push(json!({"start":a,"end":b,"text":word,"field":kind}));}
            }
            recipients.push(json!({"id":format!("r{i}"),"name":name,"address":address,
                "sources":sources,"items":[]}));
        }
        occurrences.sort_unstable();
        let document=DocumentCandidates{rows:vec![],partitions:vec![],boundary_lines:Default::default(),
            occurrences,incomplete:false,source_relations:std::sync::OnceLock::new()};
        let features=DocumentFeatures::build(&geometry,&document).unwrap();
        let structure=features.learning_projection();
        assert_eq!(structure["slots"].as_array().unwrap().len(),6);
        assert_eq!(structure["structuralSlots"].as_array().unwrap().len(),4);
        assert_eq!(structure["structuralSourceVersion"],1);
        assert_eq!(structure["slots"][2]["structuralSource"]["independentRoles"],0);
        assert_eq!(structure["slots"][2]["structuralSource"]["nested"][0]["parentStart"],2);
        assert_eq!(structure["slots"][5]["structuralSource"]["nested"][0]["role"],ADDRESS);
        assert_eq!(structure["repeats"][0]["period"],2);
        let first=json!({"recipients":recipients,"candidates":candidates,"documentStructure":structure});
        let mut order=json!({"id":"nested","learningActive":true,"confirmedAt":"2026-01-01T00:00:00Z",
            "recognitionAuditEvents":[],"confirmationSnapshot":{"raw":raw,"at":"2026-01-01T00:00:00Z",
                "recipients":recipients,"recognitionBaseline":{"schemaVersion":1,
                    "auditEventIds":[],"initialAnalysis":first}}});
        let repeat=|order:&Value|{
            let report=super::super::learning_context::summarize_confirmation(order).unwrap();
            report["fieldContextStatistics"].as_array().unwrap().iter().find(|row|
                serde_json::from_str::<Value>(row["key"].as_str().unwrap()).unwrap()["task"]=="repeat").cloned()
        };
        let counts=repeat(&order).unwrap();
        assert_eq!(counts["counts"]["weakCandidates"]["[2,2,0]"],1);
        // The same nested source with a separate final assignment is not
        // a redundant lexical alternative. It must block that repeat.
        let suffix=&candidates[2];
        order["confirmationSnapshot"]["recipients"][0]["sources"].as_array_mut().unwrap()
            .push(json!({"start":suffix["start"],"end":suffix["end"],"text":suffix["text"],"field":"address"}));
        assert!(repeat(&order).is_none());
        // A different core role at the nested start is a competitor,
        // even when the original token covers its coordinates.
        let mut competing_occurrences=document.occurrences.clone();
        let start=raw.find("DEF").unwrap();
        competing_occurrences.push(DocumentOccurrence{span:DocumentSpan{start,end:start+3},
            kind:"registered",product:Some("p"),alias:None});
        competing_occurrences.sort_unstable();
        let competing_document=DocumentCandidates{rows:vec![],partitions:vec![],
            boundary_lines:Default::default(),occurrences:competing_occurrences,incomplete:false,source_relations:std::sync::OnceLock::new()};
        let competing=DocumentFeatures::build(&geometry,&competing_document).unwrap().learning_projection();
        assert_eq!(competing["slots"][2]["structuralSource"]["independentRoles"],PRODUCT);
        assert_eq!(competing["slots"][2]["structuralSource"]["nested"][0]["role"],ADDRESS);
        // Independent non-core hints inside a verified address are not
        // structural boundaries. They must not break the repeat.
        let mut auxiliary_occurrences=document.occurrences.clone();
        for word in ["BC","HI"]{
            let start=raw.find(word).unwrap();
            auxiliary_occurrences.push(DocumentOccurrence{span:DocumentSpan{start,end:start+word.len()},
                kind:"color_hint",product:None,alias:None});
        }
        auxiliary_occurrences.sort_unstable();
        let auxiliary_document=DocumentCandidates{rows:vec![],partitions:vec![],
            boundary_lines:Default::default(),occurrences:auxiliary_occurrences,incomplete:false,source_relations:std::sync::OnceLock::new()};
        let auxiliary=DocumentFeatures::build(&geometry,&auxiliary_document).unwrap().learning_projection();
        assert_eq!(auxiliary["structuralSlots"],structure["structuralSlots"]);
        assert_eq!(auxiliary["repeats"],structure["repeats"]);
        order["confirmationSnapshot"]["recipients"]=Value::Array(recipients.clone());
        order["confirmationSnapshot"]["recognitionBaseline"]["initialAnalysis"]["documentStructure"]=auxiliary;
        assert_eq!(repeat(&order).unwrap()["counts"]["weakCandidates"]["[2,2,0]"],1);
    }
    #[test]
    fn exact_and_incomplete_repetition_preserve_source_boundaries(){
        let tokens=token_sequence(&[PRODUCT,NAME,CONTACT,ADDRESS,PRODUCT,NAME,CONTACT,ADDRESS,PRODUCT,NAME]);
        let found=find_repeats(&tokens);
        assert_eq!(found,vec![Repeat{start:0,end:10,period:4,cycles:2,remainder:2,
            span:DocumentSpan{start:0,end:10}}]);
        assert_eq!(canonical(&tokens,&found),vec![PRODUCT,NAME,CONTACT,ADDRESS]);
        let irregular=token_sequence(&[OTHER,NAME,CONTACT,NAME,CONTACT,ADDRESS]);
        assert_eq!(find_repeats(&irregular)[0].span,DocumentSpan{start:1,end:5});
    }
    #[test]
    fn delivery_repeat_requires_a_destination_bearing_composition(){
        for roles in [vec![CONTACT],vec![PRODUCT],vec![PRODUCT,QUANTITY],
            vec![NAME|PRODUCT],vec![CONTACT|ADDRESS]]{
            assert!(!delivery_repeat_layout(&token_sequence(&roles)));
        }
        for roles in [vec![NAME,CONTACT],vec![ADDRESS,PRODUCT],vec![PRODUCT,CONTACT],
            vec![CONTACT,ADDRESS],vec![NAME,ADDRESS,CONTACT,PRODUCT]]{
            assert!(delivery_repeat_layout(&token_sequence(&roles)));
        }
    }
    #[test]
    fn pattern_identity_is_independent_of_candidate_confidence(){
        let once=token_sequence(&[NAME,CONTACT,ADDRESS,PRODUCT]);
        let twice=token_sequence(&[NAME,CONTACT,ADDRESS,PRODUCT,NAME,CONTACT,ADDRESS,PRODUCT]);
        assert_eq!(canonical(&once,&find_repeats(&once)),canonical(&twice,&find_repeats(&twice)));
        let differently_ordered=token_sequence(&[CONTACT,NAME,ADDRESS,PRODUCT]);
        assert_ne!(canonical(&once,&find_repeats(&once)),canonical(&differently_ordered,&find_repeats(&differently_ordered)));
        let uneven=token_sequence(&[NAME,CONTACT,ADDRESS,PRODUCT,PRODUCT,NAME,CONTACT,ADDRESS,PRODUCT]);
        assert_eq!(canonical(&once,&find_repeats(&once)),canonical(&uneven,&find_repeats(&uneven)));
    }
    #[test]
    fn pattern_normalizes_item_multiplicity_without_discarding_source_candidates(){
        fn check(raw:&str,fields:&[(&str,&'static str,Option<&'static str>)])->(PatternIdentity,usize){
            let geometry=SourceGeometry::new(raw);
            let mut cursor=0;
            let occurrences=fields.iter().map(|&(text,kind,product)|{
                let start=cursor+raw[cursor..].find(text).unwrap();
                let end=start+text.len();cursor=end;
                DocumentOccurrence{span:DocumentSpan{start,end},kind,product,alias:None}
            }).collect();
            let document=DocumentCandidates{rows:vec![],partitions:vec![],boundary_lines:Default::default(),occurrences,incomplete:false,source_relations:std::sync::OnceLock::new()};
            let features=DocumentFeatures::build(&geometry,&document).unwrap();
            assert_eq!(features.occurrences.len(),fields.len());
            assert_eq!(features.candidate_gap(0,1),Some((1,1)));
            assert_eq!(features.candidate_gap(1,0),Some((-1,-1)));
            (features.pattern,features.slots.len())
        }
        let a=check("N T A P Q",&[("N","name",None),("T","phone",None),("A","address",None),
            ("P","registered",Some("sku-a")),("Q","quantity",None)]);
        let b=check("N T A P Q P Q M",&[("N","name",None),("T","mobile",None),("A","address",None),
            ("P","registered",Some("sku-b")),("Q","quantity",None),("P","alias",Some("sku-c")),
            ("Q","quantity",None),("M","note",None)]);
        assert_eq!(a.0,b.0);
        assert!(a.1<b.1);
    }
    #[test]
    fn compatible_delivery_layouts_allow_omissions_and_adjacent_multiplicity(){
        let expected=vec![NAME,ADDRESS,CONTACT,PRODUCT];
        for roles in [
            vec![NAME,ADDRESS,CONTACT,PRODUCT,NAME,ADDRESS,PRODUCT],
            vec![NAME,ADDRESS,CONTACT,PRODUCT,NAME,ADDRESS,CONTACT,CONTACT,PRODUCT],
            vec![NAME,ADDRESS,PRODUCT,NAME,ADDRESS,CONTACT,PRODUCT,
                NAME,ADDRESS,CONTACT,CONTACT,PRODUCT,NAME,ADDRESS,PRODUCT],
        ]{
            let raw=token_sequence(&roles);
            let grouped=group_delivery_roles(&raw,&[]);
            let layouts=legacy_v3_learning_layouts(&grouped);
            assert_eq!(layouts,vec![expected.clone()]);
            assert_eq!(normalized_pattern(&grouped),
                PatternIdentity{version:3,roles:expected.clone()});
            let single=token_sequence(&expected);
            assert_eq!(normalized_pattern(&single),
                normalized_pattern(&grouped));
            assert_eq!(raw.len(),roles.len());
        }
        let raw=token_sequence(&[CONTACT,NAME,PRODUCT,CONTACT,CONTACT,NAME,PRODUCT,NAME,PRODUCT]);
        assert_eq!(legacy_v3_learning_layouts(&group_delivery_roles(&raw,&[])),
            vec![vec![CONTACT,NAME,PRODUCT]]);
        // Separated contacts are not normalized across a name or address.
        let raw=token_sequence(&[CONTACT,NAME,ADDRESS,CONTACT,PRODUCT]);
        assert_eq!(group_delivery_roles(&raw,&[]).len(),raw.len());
        let mut raw=token_sequence(&[CONTACT,CONTACT]);
        raw[1].paragraph=1;
        assert_eq!(group_delivery_roles(&raw,&[]).len(),2);
    }
    #[test]
    fn conflicting_document_layouts_are_not_replaced_by_local_order(){
        let raw="N\n\nA T N";
        let geometry=SourceGeometry::new(raw);
        let mut cursor=0;
        let occurrences=[("N","name"),("A","address"),("T","mobile"),("N","name")]
            .into_iter().map(|(text,kind)|{
                let start=cursor+raw[cursor..].find(text).unwrap();
                let end=start+text.len();cursor=end;
                DocumentOccurrence{span:DocumentSpan{start,end},kind,product:None,alias:None}
            }).collect();
        let document=DocumentCandidates{rows:vec![],partitions:vec![],boundary_lines:Default::default(),occurrences,incomplete:false,source_relations:std::sync::OnceLock::new()};
        let features=DocumentFeatures::build(&geometry,&document).unwrap();
        let orders=features.delivery_patterns.iter().filter_map(|layout|{
            let n=layout.iter().position(|&r|r==NAME)?;
            let t=layout.iter().position(|&r|r==CONTACT)?;
            Some(n<t)
        }).collect::<Vec<_>>();
        assert!(orders.contains(&true)&&orders.contains(&false));
        let grouped=group_delivery_roles(&features.structural,&document.occurrences);
        assert_eq!(features.pattern.roles,canonical(&grouped,&find_repeats(&grouped)));
        assert_eq!(features.pattern.version,3);
        assert_eq!(observed_delivery_order(&features.structural[1..],CONTACT),Some(false));
        assert_eq!(features.delivery_order("mobile",1),(true,None));
        assert_eq!(features.delivery_order("mobile",0),(false,None));
    }
    #[test]
    fn unrelated_type_ambiguity_preserves_independent_repeated_order(){
        for (roles,expected) in [
            (vec![NAME,ADDRESS,PRODUCT|QUANTITY,NAME,ADDRESS,PRODUCT|QUANTITY],Some(true)),
            (vec![ADDRESS,NAME,PRODUCT|QUANTITY,ADDRESS,NAME,PRODUCT|QUANTITY],Some(false)),
            (vec![NAME,ADDRESS,PRODUCT|QUANTITY,NAME|PRODUCT,ADDRESS],None),
        ]{
            let tokens=token_sequence(&roles);
            assert!(legacy_v3_learning_layouts(&tokens).is_empty());
            assert_eq!(infer_delivery_order(&tokens,&find_repeats(&tokens),&[],ADDRESS),expected);
        }
    }
    #[test]
    fn mixed_role_layouts_compare_original_intervals_without_changing_learning_identity(){
        for (roles,expected) in [
            (vec![NAME,ADDRESS,PRODUCT|QUANTITY,NAME,ADDRESS,CONTACT,PRODUCT],Some(true)),
            (vec![ADDRESS,NAME,PRODUCT|QUANTITY,ADDRESS,CONTACT,NAME,PRODUCT],Some(false)),
            (vec![NAME,ADDRESS|CONTACT,NAME,ADDRESS|CONTACT],None),
            (vec![NAME,ADDRESS,PRODUCT|QUANTITY,NAME|PRODUCT,ADDRESS],None),
        ]{
            let tokens=token_sequence(&roles);
            let hypotheses=compatible_delivery_hypotheses(&tokens);
            assert!(legacy_v3_learning_layouts(&tokens).is_empty());
            assert_eq!(infer_delivery_order(&tokens,&find_repeats(&tokens),&hypotheses,ADDRESS),expected);
            assert_eq!(normalized_pattern(&tokens),
                PatternIdentity{version:3,roles:canonical(&tokens,&find_repeats(&tokens))});
        }
        let tokens=token_sequence(&[NAME,ADDRESS,PRODUCT|QUANTITY,NAME,ADDRESS,CONTACT,PRODUCT]);
        assert!(!compatible_delivery_hypotheses(&tokens).is_empty());
    }
    #[test]
    fn competing_name_roles_use_the_same_layout_matcher(){
        // Both interpretations of the source mask are evaluated in
        // the original order. Direction agreement need not decide
        // whether the competing source is a name or product.
        for (roles,expected) in [
            (vec![NAME,ADDRESS,NAME|PRODUCT,NAME,ADDRESS,PRODUCT],Some(true)),
            (vec![ADDRESS,NAME,NAME|PRODUCT,ADDRESS,NAME,PRODUCT],Some(false)),
            (vec![NAME,ADDRESS,NAME|PRODUCT,ADDRESS,NAME,PRODUCT],None),
        ]{
            let tokens=token_sequence(&roles);
            let hypotheses=compatible_delivery_hypotheses(&tokens);
            assert!(!hypotheses.is_empty());
            assert_eq!(infer_delivery_order(&tokens,&find_repeats(&tokens),&hypotheses,ADDRESS),expected);
            assert_eq!(normalized_pattern(&tokens),PatternIdentity{version:3,roles:canonical(&tokens,&find_repeats(&tokens))});
        }
        let tokens=token_sequence(&[NAME,ADDRESS,NAME|PRODUCT,ADDRESS,NAME,PRODUCT]);
        let hypotheses=compatible_delivery_hypotheses(&tokens);
        assert!(hypotheses.contains(&vec![NAME,ADDRESS,PRODUCT]));
        assert!(hypotheses.contains(&vec![ADDRESS,NAME,PRODUCT]));
        // The same matcher permits an ambiguous token as either role
        // only where the original layout can consume it.
        let layout=[NAME,ADDRESS,PRODUCT];
        let as_item=token_sequence(&[NAME,ADDRESS,NAME|PRODUCT,NAME,ADDRESS,PRODUCT]);
        let as_name=token_sequence(&[NAME,ADDRESS,NAME|PRODUCT,ADDRESS,NAME,ADDRESS,PRODUCT]);
        assert!(matches_delivery_layout(&as_item,&layout));
        assert!(matches_delivery_layout(&as_name,&layout));
        let invalid=token_sequence(&[NAME,ADDRESS,ADDRESS,NAME,PRODUCT]);
        assert!(!matches_delivery_layout(&invalid,&layout));
    }
    #[test]
    fn fixed_competing_role_grammar_preserves_both_compatible_directions(){
        let grammar=fixed_role_layouts();
        assert_eq!(grammar.len(),260);
        let unique=grammar.iter().map(|(_,l)|l).collect::<std::collections::HashSet<_>>();
        assert_eq!(unique.len(),grammar.len());
        for (mask,layout) in grammar{
            assert_eq!(*mask,layout.iter().fold(0u16,|m,&r|m|r));
            assert_eq!(mask.count_ones() as usize,layout.len());
            assert!(mask&NAME!=0);
        }
        let tokens=token_sequence(&[NAME,NAME,ADDRESS,NAME,ADDRESS,NAME|PRODUCT,PRODUCT]);
        let forward=vec![NAME,ADDRESS,PRODUCT];
        let reverse=vec![ADDRESS,NAME,PRODUCT];
        let hypotheses=compatible_delivery_hypotheses(&tokens);
        assert!(matches_delivery_layout(&tokens,&forward));
        assert!(matches_delivery_layout(&tokens,&reverse));
        assert!(hypotheses.contains(&forward));
        assert!(hypotheses.contains(&reverse));
        assert_eq!(infer_delivery_order(&tokens,&find_repeats(&tokens),&hypotheses,ADDRESS),None);
        assert_eq!(normalized_pattern(&tokens),PatternIdentity{version:3,roles:canonical(&tokens,&find_repeats(&tokens))});
        assert!(hypotheses.iter().all(|l|!l.contains(&CONTACT)&&!l.contains(&QUANTITY)));
        // A singleton address must remain part of every compatible layout.
        assert!(hypotheses.iter().all(|l|l.contains(&ADDRESS)));
    }
    #[test]
    fn definite_role_candidates_share_fixed_grammar_without_changing_v3_key(){
        let raw="N A N A N T";
        let geometry=SourceGeometry::new(raw);
        let mut cursor=0;
        let occurrences=[("N","name"),("A","address"),("N","name"),("A","address"),("N","name"),("T","mobile")]
            .into_iter().map(|(text,kind)|{
                let start=cursor+raw[cursor..].find(text).unwrap();
                let end=start+text.len();cursor=end;
                DocumentOccurrence{span:DocumentSpan{start,end},kind,product:None,alias:None}
            }).collect();
        let doc=DocumentCandidates{rows:vec![],partitions:vec![],boundary_lines:Default::default(),occurrences,incomplete:false,source_relations:std::sync::OnceLock::new()};
        let features=DocumentFeatures::build(&geometry,&doc).unwrap();
        let grouped=group_delivery_roles(&features.structural,&doc.occurrences);
        let old=legacy_v3_learning_layouts(&grouped);
        assert_eq!(old,vec![vec![ADDRESS,NAME,CONTACT]]);
        let expected=vec![vec![NAME,CONTACT,ADDRESS],vec![NAME,ADDRESS,CONTACT],vec![ADDRESS,NAME,CONTACT]];
        assert_eq!(features.delivery_patterns.len(),expected.len());
        assert!(expected.iter().all(|l|features.delivery_patterns.contains(l)));
        assert_eq!(features.delivery_order("address",1),(true,None));
        assert_eq!(features.delivery_order("address",0),(false,None));
        assert_eq!(features.pattern,PatternIdentity{version:3,roles:old[0].clone()});
        let range=[DocumentSpan{start:0,end:raw.len()}];
        assert_eq!(features.delivery_orders_in(&range)[0],None);
    }
    #[test]
    fn written_delivery_order_can_reverse_and_preserves_multiple_contacts(){
        for (roles,expected) in [
            (vec![NAME,CONTACT,PRODUCT],Some(true)),
            (vec![CONTACT,NAME,PRODUCT],Some(false)),
            (vec![NAME,CONTACT,CONTACT,PRODUCT],Some(true)),
            (vec![CONTACT,NAME,CONTACT],None),
            (vec![NAME,CONTACT,NAME],None),
        ]{
            assert_eq!(observed_delivery_order(&token_sequence(&roles),CONTACT),expected);
        }
    }
    #[test]
    fn signed_distances_and_blank_boundaries_use_original_geometry(){
        let raw="😀가\r\n\r\n나\n다";
        let geometry=SourceGeometry::new(raw);
        let a=raw.find('가').unwrap();let b=raw.find('다').unwrap();
        let forward=relation(&geometry,a,b);let reverse=relation(&geometry,b,a);
        assert_eq!(forward.line_delta,3);
        assert_eq!(forward.scalar_delta,7);
        assert_eq!(forward.utf16_delta,7);
        assert_eq!(forward.gap.blank_lines,1);
        assert_eq!(forward.gap.content_lines,1);
        assert!(!forward.same_paragraph);
        assert_eq!(reverse.line_delta,-3);
        assert_eq!(reverse.scalar_delta,-forward.scalar_delta);
        assert_eq!(reverse.gap,forward.gap);
        assert_eq!(relation(&geometry,0,a).scalar_delta,1);
        assert_eq!(relation(&geometry,0,a).utf16_delta,2);
    }
}
