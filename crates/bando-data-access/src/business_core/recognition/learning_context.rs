//! Pattern-isolated contribution projection. Reuses the previous
//! source-grounded audit comparison and per-order normalized counters.
//! All structure comes from the current common candidate feature module.
use serde_json::{json,Value};
use std::collections::{BTreeMap,BTreeSet};
const FEATURE_VERSION:u32=2;
fn rows(v:&Value)->impl Iterator<Item=&Value>{v.as_array().into_iter().flatten()}
#[derive(Default)]
struct FieldCounts{
    observations:u64,
    orders:u64,
    weak_orders:u64,
    explicit_orders:u64,
    explicit_corrections:u64,
    pending:u64,
    unresolved:u64,
    weak:BTreeMap<String,u64>,
    positive:BTreeMap<String,u64>,
    negative:BTreeMap<String,u64>,
    weak_candidate_orders:BTreeMap<String,u64>,
    positive_candidate_orders:BTreeMap<String,u64>,
    negative_candidate_orders:BTreeMap<String,u64>,
}
impl FieldCounts{
    fn add_observation(&mut self,o:&Value){
        self.observations+=1;
        let one=|key:&str|o[key].as_array().filter(|v|v.len()==1)
            .and_then(|v|v[0].as_str()).filter(|v|!v.trim().is_empty());
        match o["outcome"].as_str(){
            Some("unchanged_observed") if o["eligibleForCandidateLearning"]==true=>{
                if let Some(v)=one("finalCandidates"){*self.weak.entry(v.to_owned()).or_default()+=1;}
                else{self.unresolved+=1;}
            }
            Some("explicit_correction_observed") if o["eligibleForCandidateLearning"]==true=>{
                match (one("negativeCandidates"),one("positiveCandidates")){
                    (Some(old),Some(new)) if old!=new=>{
                        *self.negative.entry(old.to_owned()).or_default()+=1;
                        *self.positive.entry(new.to_owned()).or_default()+=1;
                        self.explicit_corrections+=1;
                    }
                    (None,Some(new)) if (requested_type(o)||
                        o["reason"]=="verified_requested_structure")&&o.get("negativeCandidates").is_none()=>{
                        *self.positive.entry(new.to_owned()).or_default()+=1;
                        self.explicit_corrections+=1;
                    }
                    (None,Some(new)) if o["reason"]=="verified_initial_binding"&&
                        o["auditEvidenceStatus"]=="verified_transition"&&
                        o["sourceEvidenceStatus"]=="supported"&&o["initialAnchor"].is_null()&&
                        o.get("negativeCandidates").is_none()&&
                        matches!(o["task"].as_str(),Some("recipient_ownership"|"product_ownership"|"quantity_link"))=>{
                        *self.positive.entry(new.to_owned()).or_default()+=1;
                        self.explicit_corrections+=1;
                    }
                    _=>self.unresolved+=1,
                }
            }
            Some("changed_requires_review")=>self.pending+=1,
            _=>self.unresolved+=1,
        }
    }
    fn add_order(&mut self,other:Self){
        self.observations+=other.observations;
        self.orders+=1;
        self.weak_orders+=u64::from(!other.weak.is_empty());
        self.explicit_orders+=u64::from(!other.positive.is_empty()||!other.negative.is_empty());
        self.explicit_corrections+=other.explicit_corrections;
        self.pending+=other.pending;
        self.unresolved+=other.unresolved;
        fn merge(total:&mut BTreeMap<String,u64>,orders:&mut BTreeMap<String,u64>,
            local:BTreeMap<String,u64>){
            for (candidate,n) in local{
                *orders.entry(candidate.clone()).or_default()+=1;
                *total.entry(candidate).or_default()+=n;
            }
        }
        merge(&mut self.weak,&mut self.weak_candidate_orders,other.weak);
        merge(&mut self.positive,&mut self.positive_candidate_orders,other.positive);
        merge(&mut self.negative,&mut self.negative_candidate_orders,other.negative);
    }
    fn wire(&self)->Value{
        json!({"observationCount":self.observations,"independentOrders":self.orders,
            "weakIndependentOrders":self.weak_orders,"explicitCorrectionOrders":self.explicit_orders,
            "weakUnchangedCount":self.weak.values().sum::<u64>(),
            "explicitCorrectionCount":self.explicit_corrections,
            "weakCandidates":self.weak,"explicitPositiveCandidates":self.positive,
            "explicitNegativeCandidates":self.negative,
            "weakCandidateOrders":self.weak_candidate_orders,
            "explicitPositiveCandidateOrders":self.positive_candidate_orders,
            "explicitNegativeCandidateOrders":self.negative_candidate_orders,
            "pendingCorrectionCount":self.pending,"unresolvedCount":self.unresolved,
            "eligibleForAutomaticDecision":false})
    }
}


fn one<'a>(o:&'a Value,key:&str)->Option<&'a str>{
    let v=o[key].as_array().filter(|v|v.len()==1)?;
    v[0].as_str().filter(|v|!v.is_empty())
}
fn eligible(o:&Value)->bool{
    o["eligibleForCandidateLearning"]==true&&
        matches!(o["outcome"].as_str(),Some("unchanged_observed"|"explicit_correction_observed"))
}
// This reads the existing verified observation, not a second source verifier.
pub(super) fn requested_type(o:&Value)->bool{
    eligible(o)&&o["task"]=="type"&&o["reason"]=="verified_requested_type"&&
        o["auditEvidenceStatus"]=="verified_transition"&&o["sourceEvidenceStatus"]=="user_confirmed"&&
        o["initialFactVerified"]==false&&o["finalFactVerified"]==true&&
        o.get("negativeCandidates").is_none()&&one(o,"positiveCandidates")==one(o,"finalCandidates")&&
        one(o,"finalCandidates").is_some()
}
fn evidence(old:Option<Value>,new:Value,explicit:bool)->Option<Value>{
    let b=new.to_string();
    let Some(old)=old else{
        return explicit.then(||json!({"outcome":"explicit_correction_observed",
            "eligibleForCandidateLearning":true,"reason":"verified_requested_structure","positiveCandidates":[b]}));
    };
    let a=old.to_string();
    if a==b{
        if explicit{return None;}
        return Some(json!({"outcome":"unchanged_observed","eligibleForCandidateLearning":true,
            "finalCandidates":[b]}));
    }
    explicit.then(||json!({"outcome":"explicit_correction_observed","eligibleForCandidateLearning":true,
        "negativeCandidates":[a],"positiveCandidates":[b]}))
}
pub(super) fn snapshot_client_id(order:&Value)->Option<&str>{
    order["confirmationSnapshot"]["data"]["clientId"].as_str().filter(|id|!id.is_empty())
}
pub(super) fn client_context(order:&Value,compared:&Value)->Option<String>{
    let snapshot=&order["confirmationSnapshot"];
    let first=&compared["initialRecognition"];
    let id=first["clientId"].as_str().filter(|v|!v.is_empty())?;
    if first["clientBasis"]!="MANUAL"||compared["finalClientSelection"]!="MANUAL"
        ||compared["finalClientId"].as_str()!=Some(id)||snapshot_client_id(order)!=Some(id){
        return None;
    }
    if !rows(&order["recognitionAuditEvents"]).filter(|e|e["sourceRaw"]==snapshot["raw"]&&
        e["initialAnalysis"]==snapshot["recognitionBaseline"]["initialAnalysis"])
        .all(|e|e["context"]["clientId"].as_str()==Some(id)&&e["context"]["clientSelection"]=="MANUAL"){return None;}
    Some(id.to_owned())
}
fn add(groups:&mut BTreeMap<String,FieldCounts>,pattern:&Value,task:&str,feature:&Value,
    o:&Value,client:Option<&str>){
    // No general-context fallback and no global task denominator. Every
    // stored fact, including client evidence, belongs to exactly one pattern.
    for client in std::iter::once(None).chain(client.into_iter().map(Some)){
        let key=json!({"pattern":pattern,"task":task,"feature":feature,"client":client}).to_string();
        groups.entry(key).or_default().add_observation(o);
    }
}
fn pattern(structure:&Value)->Option<&Value>{
    if structure["schemaVersion"]!=FEATURE_VERSION{return None;}
    let p=&structure["pattern"];
    let roles=p["roles"].as_array()?;
    // Frozen v1/v2 and sender-isolated v3 are separate exact-key namespaces.
    // Do not regenerate old snapshots or merge their denominators.
    (matches!(p["version"].as_u64(),Some(1|2|3))&&!roles.is_empty()&&roles.len()<=4096
        &&roles.iter().all(|r|r.as_u64().is_some_and(|v|v>0&&v<=31))).then_some(p)
}
fn span_start(o:&Value)->Option<u64>{o["source"]["start"].as_u64()}
// A repeat is a source occurrence, not just its numeric shape. All
// unchanged and corrected observations pass through the same transition
// classifier before any learning count is written.
#[derive(Clone,Copy,Debug,PartialEq,Eq,PartialOrd,Ord)]
struct RepeatFact{
    start:usize,end:usize,period:usize,cycles:usize,remainder:usize,
}
impl RepeatFact{
    fn frozen(v:&Value)->Option<Self>{
        let number=|key:&str|usize::try_from(v[key].as_u64()?).ok();
        let fact=Self{start:number("start")?,end:number("end")?,period:number("period")?,
            cycles:number("cycles")?,remainder:number("remainder")?};
        (fact.start<fact.end&&fact.period>0&&fact.cycles>=2&&fact.remainder<fact.period&&
            fact.period.checked_mul(fact.cycles)?.checked_add(fact.remainder).is_some()).then_some(fact)
    }
    fn detected(r:&super::features::Repeat)->Self{
        Self{start:r.span.start,end:r.span.end,period:r.period,cycles:r.cycles,remainder:r.remainder}
    }
    fn shape(self)->String{json!([self.period,self.cycles,self.remainder]).to_string()}
    fn overlaps(self,start:usize,end:usize)->bool{self.start<end&&start<self.end}
}
#[derive(Clone,Copy)]
struct VerifiedRoleSlot{
    start:usize,end:usize,paragraph:usize,before:Option<u16>,after:u16,
    corrected:bool,client_verified:bool,
}
#[derive(Clone,Copy)]
enum RepeatTransition{Unchanged,Created,Removed}
#[derive(Clone,Copy)]
struct RepeatObservation{fact:RepeatFact,transition:RepeatTransition,client_verified:bool}
fn classify_repeat_region(region:&[VerifiedRoleSlot],legacy_frozen:Option<&BTreeSet<RepeatFact>>,
    observations:&mut Vec<RepeatObservation>){
    if region.is_empty(){return;}
    let detect=|slots:&[VerifiedRoleSlot],after:bool|{
        let input=slots.iter().map(|s|(s.start,s.end,s.paragraph,
            if after{s.after}else{s.before.expect("known repeat participant")})).collect::<Vec<_>>();
        super::features::verified_learning_repeats(&input).iter().map(RepeatFact::detected)
            .collect::<BTreeSet<_>>()
    };
    let before=detect(region,false);
    let corrected=region.iter().any(|s|s.corrected);
    let after=if corrected{detect(region,true)}else{before.clone()};
    let affected=|fact:RepeatFact|region.iter().any(|s|s.corrected&&fact.overlaps(s.start,s.end));
    let client_verified=|fact:RepeatFact|region.iter().filter(|s|fact.overlaps(s.start,s.end))
        .all(|s|s.client_verified);
    let mut new=after.difference(&before).copied().filter(|r|affected(*r))
        .collect::<BTreeSet<_>>();
    // Only legacy projections without recorded source provenance require
    // frozen-repeat corroboration. Modern verified roles determine the
    // original occurrences directly; candidate-derived repeats have no
    // authority over either side of the transition.
    let prior=if let Some(frozen)=legacy_frozen{
        let mut prior=BTreeSet::new();
        for &fact in frozen{
            if fact.start<region[0].start||fact.end>region.last().unwrap().end{continue;}
            let lo=region.partition_point(|s|s.end<=fact.start);
            let hi=region.partition_point(|s|s.start<fact.end);
            let local=&region[lo..hi];
            // A region may include an independent repeat outside this frozen
            // range. Revalidate the exact original range when the common
            // detector's region-level partition differs. Never vote against
            // a repeat merely because the detector chose a larger run.
            if local.first().is_none_or(|s|s.start!=fact.start)||
                local.last().is_none_or(|s|s.end!=fact.end){continue;}
            let before_valid=before.contains(&fact)||detect(local,false).contains(&fact);
            if before_valid{prior.insert(fact);}
        }
        prior
    }else{
        before.clone()
    };
    let mut old=BTreeSet::new();
    for fact in prior{
        let lo=region.partition_point(|s|s.end<=fact.start);
        let hi=region.partition_point(|s|s.start<fact.end);
        let local=&region[lo..hi];
        let after_valid=after.contains(&fact)||(!affected(fact))||
            detect(local,true).contains(&fact);
        if after_valid{
            // A corrected role with an unchanged repeat shape is not a
            // weak untouched observation. An enlarged corrected run is
            // one occurrence, not also its nested frozen subrun.
            if !affected(fact)&&!new.iter().any(|r|r.overlaps(fact.start,fact.end)){
                observations.push(RepeatObservation{fact,transition:RepeatTransition::Unchanged,
                    client_verified:client_verified(fact)});
            }
        }else{
            old.insert(fact);
        }
    }
    // A changed occurrence with the same projected shape supplies no
    // contradictory votes for that shape. Only match overlapping source
    // occurrences; equal shapes in distinct runs are independent facts.
    for fact in old{
        if let Some(matched)=new.iter().copied().find(|r|
            r.overlaps(fact.start,fact.end)&&r.shape()==fact.shape()){
            new.remove(&matched);
        }else{
            observations.push(RepeatObservation{fact,transition:RepeatTransition::Removed,
                client_verified:client_verified(fact)});
        }
    }
    for fact in new{
        observations.push(RepeatObservation{fact,transition:RepeatTransition::Created,
            client_verified:client_verified(fact)});
    }
}
// One source-evidence decision for repeat, order and distance. A local
// unresolved occurrence splits repeat regions but cannot erase verified
// non-overlapping endpoints of a relative order/distance observation.
struct StructuralEvidence{
    regions:Vec<Vec<VerifiedRoleSlot>>,
    dependent:BTreeSet<usize>,
    complete:bool,
}
impl Default for StructuralEvidence{
    fn default()->Self{Self{regions:Vec::new(),dependent:BTreeSet::new(),complete:true}}
}
fn verified_structure(structure:&Value,types:&[&Value],client:Option<&str>)->Option<StructuralEvidence>{
    let slots=structure["slots"].as_array()?;
    let mut by_start=BTreeMap::<usize,Vec<&Value>>::new();
    for &o in types{
        let start=span_start(o).and_then(|s|usize::try_from(s).ok())?;
        by_start.entry(start).or_default().push(o);
    }
    let positions=slots.iter().map(|s|Some((
        usize::try_from(s["start"].as_u64()?).ok()?,
        usize::try_from(s["paragraph"].as_u64()?).ok()?,
        u16::try_from(s["roles"].as_u64()?).ok()?
    ))).collect::<Option<Vec<_>>>();
    let positions=positions?;
    if !positions.windows(2).all(|w|w[0].0<w[1].0&&w[0].1<=w[1].1){return None;}
    // An observation without a frozen lexical position is a local
    // barrier, not a reason to discard independently verified runs in
    // the rest of the document. No role or paragraph is invented for it.
    let mut positions=positions.into_iter().map(|(start,paragraph,mask)|
        (start,Some((paragraph,mask)))).collect::<BTreeMap<_,_>>();
    for &start in by_start.keys(){positions.entry(start).or_insert(None);}
    // The common normalization pass supplies per-role provenance.
    // Legacy snapshots do not prove ancestry; never invent it from
    // merged token extents. Independent observations remain verifiable.
    let provenance=structure["structuralSourceVersion"]==1;
    let sources=slots.iter().filter_map(|s|Some((
        usize::try_from(s["start"].as_u64()?).ok()?,&s["structuralSource"]
    ))).collect::<BTreeMap<_,_>>();
    let number=|v:&Value,key:&str|v[key].as_u64().and_then(|n|usize::try_from(n).ok());
    let has_core_observation=|o:&Value|{
        ["initialCandidates","finalCandidates"].iter().any(|key|
            rows(&o[*key]).any(|v|v.as_str().is_some_and(|k|super::features::learning_role(k)!=0)))
    };
    let verified_parent=|nested:&Value,start:usize|->bool{
        let (Some(parent),Some(parent_end),Some(end),Some(bit))=(
            number(nested,"parentStart"),number(nested,"parentEnd"),number(nested,"end"),
            nested["role"].as_u64().and_then(|v|u16::try_from(v).ok()))else{return false;};
        if parent>=start||start>=end||end>parent_end{return false;}
        let Some([o])=by_start.get(&parent).map(Vec::as_slice)else{return false;};
        eligible(o)&&one(o,"initialCandidates").is_some_and(|k|super::features::learning_role(k)==bit)&&
            number(&o["source"],"end").is_some_and(|b|end<=b&&b<=parent_end)
    };
    let positions=positions.into_iter().collect::<Vec<_>>();
    let mut result=StructuralEvidence::default();
    let mut region=Vec::<VerifiedRoleSlot>::new();
    let mut blocked_until=0;
    let ends=rows(&structure["structuralSlots"]).filter_map(|s|Some((
        usize::try_from(s["start"].as_u64()?).ok()?,usize::try_from(s["end"].as_u64()?).ok()?
    ))).collect::<BTreeMap<_,_>>();
    for (start,meta) in positions{
        let os=by_start.get(&start).map(Vec::as_slice).unwrap_or(&[]);
        let observed_core=os.iter().any(|o|has_core_observation(o));
        let source=sources.get(&start).copied().filter(|_|provenance);
        let independent=source.and_then(|s|s["independentRoles"].as_u64());
        let nested=source.and_then(|s|s["nested"].as_array());
        // This is a read of recorded normalization, not a new candidate
        // classification. Auxiliary data cannot be a structural boundary
        // unless it carries an independently observed core role.
        let structural=meta.is_none()||meta.is_some_and(|(_,mask)|mask&31!=0)||observed_core;
        if !structural{continue;}
        // A source recorded as nested-only is accounted for by its own
        // original parent evidence, provided no separate assignment or
        // correction competes with that parent. Each exact nested
        // extent is checked; folded quantity retains its independent bit.
        if independent==Some(0)&&nested.is_some_and(|ns|!ns.is_empty()&&
            ns.iter().all(|n|verified_parent(n,start)))&&
            os.iter().all(|o|o["outcome"]=="unresolved_evidence"&&
                o["eligibleForCandidateLearning"]!=true&&
                (o["finalCandidates"].is_null()||o["finalCandidates"].as_array().is_some_and(Vec::is_empty))&&
                one(o,"initialCandidates").is_some_and(|k|nested.is_some_and(|ns|ns.iter().any(|n|
                    n["role"].as_u64()==Some(u64::from(super::features::learning_role(k)))&&
                    number(n,"end")==number(&o["source"],"end"))))){
            result.dependent.insert(start);
            continue;
        }
        let slot=(||{
            let (paragraph,mask)=meta?;
            let [o]=os else{return None;};
            if !eligible(o){return None;}
            let old=one(o,"initialCandidates").filter(|_|!requested_type(o));
            let new=one(o,"finalCandidates")?;
            // An approved requested choice has no before role. Check
            // its final role against the frozen independent candidates,
            // without synthesizing an old token or a negative vote.
            let basis=old.or_else(||(provenance&&requested_type(o)).then_some(new))?;
            let before=old.map(super::features::learning_role);
            let bit=super::features::learning_role(basis);
            let after=super::features::learning_role(new);
            let corrected=o["outcome"]=="explicit_correction_observed";
            // A lexical mask lists alternatives, not selected facts.
            // The observation has already proved the unique original
            // source assignment and (if changed) its audit chain.
            // Require the observed old role to belong to the frozen
            // candidates, not every lexical alternative to equal it.
            // No final role is selected from an unresolved mask here.
            if (bit==0&&basis!="note")||(after==0&&new!="note")||
                (bit!=0&&mask&bit==0)||(bit==0&&mask&32==0){return None;}
            // A new projection may not promote a dependent lexical
            // alternative into an independent old structural token.
            if provenance&&bit!=0&&independent.is_none_or(|bits|bits&u64::from(bit)==0){
                return None;
            }
            if requested_type(o){
                // The exact positive-only transition was verified upstream.
            }else if corrected{
                if old==Some(new)||one(o,"negativeCandidates")!=old||one(o,"positiveCandidates")!=Some(new){return None;}
            }else if old!=Some(new){return None;}
            let end=number(&o["source"],"end")?;
            if end<=start{return None;}
            Some(VerifiedRoleSlot{start,end,paragraph,before,after,corrected,
                client_verified:!corrected||(o["auditClientId"].as_str()==client&&o["auditClientSelection"]=="MANUAL")})
        })();
        // Only independent structural evidence or an unresolved core
        // observation can compete for source extent. Resolve overlap
        // before emitting a region, including the earlier participating
        // occurrence; raw next-slot positions never veto a verified span.
        let mut extent=slot.map_or(start,|s|s.end);
        for o in os{
            if let Some(end)=number(&o["source"],"end"){extent=extent.max(end);}
        }
        if slot.is_none(){
            if let Some(&end)=ends.get(&start){extent=extent.max(end);}
            if let Some(ns)=nested{for n in ns{if let Some(end)=number(n,"end"){extent=extent.max(end);}}}
        }
        let overlaps=region.last().is_some_and(|s|s.end>start);
        if slot.is_none()||start<blocked_until||overlaps{
            while region.last().is_some_and(|s|s.end>start){
                extent=extent.max(region.pop().unwrap().end);
            }
            result.complete=false;
            if !region.is_empty(){result.regions.push(std::mem::take(&mut region));}
            blocked_until=blocked_until.max(extent);
        }else if let Some(slot)=slot{
            region.push(slot);
        }
    }
    if !region.is_empty(){result.regions.push(region);}
    Some(result)
}
#[cfg(test)]
fn repeat_observations(structure:&Value,types:&[&Value],client:Option<&str>)->Vec<RepeatObservation>{
    let verified=verified_structure(structure,types,client);
    repeat_observations_from(structure,types,verified.as_ref())
}
fn repeat_observations_from(structure:&Value,types:&[&Value],verified:Option<&StructuralEvidence>)->Vec<RepeatObservation>{
    // Do not even read candidate-derived repeats for modern projections.
    // Legacy compatibility is selected by the stored source format,
    // never by the outcome of the verified repeat detector.
    let legacy_frozen=(structure["structuralSourceVersion"]!=1).then(||
        rows(&structure["repeats"]).filter_map(RepeatFact::frozen).collect::<BTreeSet<_>>());
    let mut observations=Vec::new();
    if let Some(verified)=verified{
        for region in &verified.regions{
            // Keep existing independently verified repeat runs. A new
            // positive-only type does not prove the old repeat layout.
            for known in region.split(|s|s.before.is_none()){
                classify_repeat_region(known,legacy_frozen.as_ref(),&mut observations);
            }
        }
        return observations;
    }
    // Missing modern provenance is not permission to fall back to legacy.
    let Some(frozen)=legacy_frozen else{return observations;};
    let Some(slots)=structure["slots"].as_array()else{return Vec::new();};
    let mut by_start=BTreeMap::<usize,Vec<&Value>>::new();
    for &o in types{
        let Some(start)=span_start(o).and_then(|s|usize::try_from(s).ok())else{return Vec::new();};
        by_start.entry(start).or_default().push(o);
    }
    let positions=slots.iter().map(|s|Some((
        usize::try_from(s["start"].as_u64()?).ok()?,
        usize::try_from(s["paragraph"].as_u64()?).ok()?,
        u16::try_from(s["roles"].as_u64()?).ok()?
    ))).collect::<Option<Vec<_>>>();
    let Some(_)=positions else{
        // Older snapshots do not contain the full lexical role mask.
        // They can prove unchanged frozen tokens only, never a new or
        // removed run. Every observed core occurrence within the original
        // extent must agree; a corrected interior count cannot be hidden.
        let structural=structure["structuralSlots"].as_array().unwrap_or(slots);
        for fact in frozen{
            let tokens=structural.iter().filter(|s|s["start"].as_u64().is_some_and(|v|
                fact.start as u64<=v&&v<(fact.end as u64))&&
                s["roles"].as_u64().is_some_and(|v|v&31!=0)).collect::<Vec<_>>();
            if tokens.len()!=fact.period*fact.cycles+fact.remainder{continue;}
            let verified=|o:&&Value|eligible(o)&&o["outcome"]=="unchanged_observed"&&
                one(o,"initialCandidates").is_some()&&one(o,"initialCandidates")==one(o,"finalCandidates");
            if !by_start.range(fact.start..fact.end).all(|(_,os)|os.iter().all(|o|{
                let core=["initialCandidates","finalCandidates"].iter().any(|key|
                    rows(&o[*key]).any(|v|v.as_str().is_some_and(|k|super::features::learning_role(k)!=0)));
                !core||verified(o)
            })){continue;}
            if !tokens.iter().all(|s|{
                let Some(os)=s["start"].as_u64().and_then(|v|usize::try_from(v).ok())
                    .and_then(|v|by_start.get(&v))else{return false;};
                let mut mask=0u64;
                for o in os{
                    let Some(k)=one(o,"finalCandidates")else{return false;};
                    let bit=u64::from(super::features::learning_role(k));
                    if bit==0{continue;}
                    if !verified(o)||mask&bit!=0{return false;}
                    mask|=bit;
                }
                Some(mask)==s["roles"].as_u64().map(|v|v&31)
            }){continue;}
            observations.push(RepeatObservation{fact,transition:RepeatTransition::Unchanged,client_verified:true});
        }
        return observations;
    };
    observations
}

// The only repeat counter writer. The original transition classifier
// remains the authority; the read-only evaluator consumes its facts too.
fn record_repeat(groups:&mut BTreeMap<String,FieldCounts>,p:&Value,observation:RepeatObservation,client:Option<&str>){
    let scoped=client.filter(|_|observation.client_verified);
    for scoped in std::iter::once(None).chain(scoped.into_iter().map(Some)){
        let key=json!({"pattern":p,"task":"repeat","feature":Value::Null,"client":scoped}).to_string();
        let count=groups.entry(key).or_default();
        count.observations+=1;
        let shape=observation.fact.shape();
        match observation.transition{
            RepeatTransition::Unchanged=>*count.weak.entry(shape).or_default()+=1,
            RepeatTransition::Created=>{
                *count.positive.entry(shape).or_default()+=1;count.explicit_corrections+=1;
            },
            RepeatTransition::Removed=>{
                *count.negative.entry(shape).or_default()+=1;count.explicit_corrections+=1;
            },
        }
    }
}
#[cfg(test)]
fn add_repeat_observations(groups:&mut BTreeMap<String,FieldCounts>,p:&Value,structure:&Value,
    types:&[&Value],client:Option<&str>,verified:Option<&StructuralEvidence>){
    for observation in repeat_observations_from(structure,types,verified){
        record_repeat(groups,p,observation,client);
    }
}

// Borrow the existing verified occurrence(s) at the point where the
// original producer emits a fact. Nothing is added to the ledger wire.
enum StructuralFact<'a>{
    Order{task:&'static str,observation:&'a Value,client:Option<&'a str>,members:&'a [&'a Value]},
    Repeat{observation:RepeatObservation,types:&'a [&'a Value],verified:Option<&'a StructuralEvidence>},
}
fn structural_groups(groups:&mut BTreeMap<String,FieldCounts>,p:&Value,structure:&Value,
    compared:&Value,client:Option<&str>){
    structural_facts(structure,rows(&compared["observations"]),client,None,|fact|match fact{
        StructuralFact::Order{task,observation,client,members:_}=>add(groups,p,task,&Value::Null,observation,client),
        StructuralFact::Repeat{observation,..}=>record_repeat(groups,p,observation,client),
    });
}
fn structural_facts<'a>(structure:&Value,observations:impl Iterator<Item=&'a Value>,client:Option<&str>,
    wanted:Option<&str>,mut emit:impl FnMut(StructuralFact<'_>)){
    let mut slots=BTreeMap::new();
    for slot in rows(&structure["slots"]){
        if let (Some(start),Some(line),Some(scalar),Some(paragraph))=(slot["start"].as_u64(),
            slot["line"].as_i64(),slot["scalar"].as_i64(),slot["paragraph"].as_i64()){
            slots.insert(start,(line,scalar,paragraph));
        }
    }
    // The existing structural provenance already includes raw
    // occurrences. Discovery-only diagnostics are not selected type
    // observations and must not duplicate those source slots.
    let mut types=observations.filter(|o|o["task"]=="type"&&o["sourceOnly"]!=true)
        .collect::<Vec<_>>();
    types.sort_by_key(|o|span_start(o).unwrap_or(u64::MAX));
    let verified=verified_structure(structure,&types,client);
    if wanted.is_none_or(|task|task=="repeat"){
        for observation in repeat_observations_from(structure,&types,verified.as_ref()){
            emit(StructuralFact::Repeat{observation,types:&types,verified:verified.as_ref()});
        }
    }
    if wanted==Some("repeat"){return;}
    let independent=verified.as_ref().map(|v|v.regions.iter().flatten()
        .map(|slot|slot.start as u64).collect::<BTreeSet<_>>());
    // A malformed modern projection is not a legacy projection.
    if verified.is_none()&&(structure["structuralSourceVersion"]==1||
        rows(&structure["slots"]).all(|s|s["roles"].is_number())){return;}
    let explicit=|o:&Value|o["outcome"]=="explicit_correction_observed";
    let client_for=|o:&Value|client.filter(|id|!explicit(o)||
        (o["auditClientId"].as_str()==Some(*id)&&o["auditClientSelection"]=="MANUAL"));
    let relevant=types.iter().copied().filter(|o|!verified.as_ref().is_some_and(|v|
        span_start(o).and_then(|s|usize::try_from(s).ok()).is_some_and(|s|v.dependent.contains(&s))))
        .collect::<Vec<_>>();
    // Literal notes are not repeat tokens. Validate their independent
    // source extents in one ordered pass rather than rescanning all
    // observations for every note or every downstream statistic.
    let note_masks=rows(&structure["slots"]).filter(|s|
        s["roles"].as_u64().is_some_and(|m|m&31==0&&m&32!=0))
        .filter_map(|s|s["start"].as_u64()).collect::<BTreeSet<_>>();
    let mut notes=BTreeSet::new();
    if types.iter().all(|o|span_start(o).zip(o["source"]["end"].as_u64()).is_some_and(|(a,b)|a<b)){
        let mut previous_end=0;
        for (i,o) in types.iter().enumerate(){
            let start=span_start(o).unwrap();
            let end=o["source"]["end"].as_u64().unwrap();
            if previous_end<=start&&types.get(i+1).is_none_or(|n|span_start(n).unwrap()>=end)&&
                note_masks.contains(&start)&&one(o,"initialCandidates")==Some("note")&&
                one(o,"finalCandidates")==Some("note"){
                notes.insert(start);
            }
            previous_end=previous_end.max(end);
        }
    }
    let valid=|o:&Value|{
        if !eligible(o)||(one(o,"initialCandidates").is_none()&&!requested_type(o))||
            one(o,"finalCandidates").is_none(){return false;}
        let Some(start)=span_start(o).filter(|s|slots.contains_key(s))else{return false;};
        independent.as_ref().is_none_or(|starts|starts.contains(&start)||notes.contains(&start))
    };
    if wanted.is_none_or(|task|task=="whole_order")&&
        !relevant.is_empty()&&verified.as_ref().is_none_or(|v|v.complete)&&relevant.iter().all(|o|valid(o)){
        let initial=relevant.iter().map(|o|if requested_type(o){None}else{one(o,"initialCandidates")})
            .collect::<Option<Vec<_>>>().map(|v|json!(v));
        let final_order=relevant.iter().filter_map(|o|one(o,"finalCandidates")).collect::<Vec<_>>();
        if let Some(o)=evidence(initial,json!(final_order),relevant.iter().any(|o|explicit(o))){
            let scoped=client.filter(|_|relevant.iter().all(|o|client_for(o).is_some()));
            // Preserve literal order separately from the shared canonical
            // pattern key. Quantity/line count never creates a new key here.
            emit(StructuralFact::Order{task:"whole_order",observation:&o,client:scoped,members:&relevant});
        }
    }
    if wanted==Some("whole_order"){return;}
    // Most recent VERIFIED occurrence of each role, not an adjacency
    // assertion. Missing/unresolved roles cast no vote and do not erase
    // other independent endpoints. Original coordinates are not compacted.
    let mut last=BTreeMap::<String,&Value>::new();
    for o in relevant{
        if !valid(o){continue;}
        let Some(role)=one(o,"finalCandidates")else{continue;};
        let Some(start)=span_start(o)else{continue;};
        let Some(&target)=slots.get(&start)else{continue;};
        for prior in last.values(){
            let Some(&origin)=span_start(prior).and_then(|s|slots.get(&s))else{continue;};
            let old=if requested_type(prior)||requested_type(o){None}else{
                one(prior,"initialCandidates").zip(one(o,"initialCandidates")).map(|(a,b)|json!([a,b]))
            };
            let new=json!([one(prior,"finalCandidates"),role]);
            let corrected=explicit(prior)||explicit(o);
            let scoped=client.filter(|_|client_for(prior).is_some()&&client_for(o).is_some());
            if wanted.is_none_or(|task|task=="partial_order"){
                if let Some(pair)=evidence(old.clone(),new.clone(),corrected){
                    emit(StructuralFact::Order{task:"partial_order",observation:&pair,client:scoped,members:&[prior,o]});
                }
            }
            for (metric,distance) in [("line_distance",target.0-origin.0),
                ("character_distance",target.1-origin.1),("paragraph_distance",target.2-origin.2)]{
                if wanted.is_some_and(|task|task!=metric){continue;}
                let old_value=old.as_ref().map(|v|json!([v,distance]));
                let new_value=json!([new,distance]);
                if let Some(fact)=evidence(old_value,new_value,corrected){
                    emit(StructuralFact::Order{task:metric,observation:&fact,client:scoped,members:&[prior,o]});
                }
            }
        }
        last.insert(role.to_owned(),o);
    }
}
// Validate only the mathematical sample, never a candidate or policy.
// The key alone is insufficient: every participating original extent
// and final role must be the same occurrence emitted by the producer.
// The returned strength belongs to the structural fact, not the type.
pub(super) fn structural_truth<'a>(structure:&Value,observations:impl Iterator<Item=&'a Value>,
    client:Option<&str>,task:&str,target:&Value)->Option<bool>{
    if structure["structuralSourceVersion"]!=1{return None;}
    let label=target["label"].as_str()?;
    let expected=target["structuralMembers"].as_array().filter(|v|!v.is_empty())?;
    let matches=|o:&Value,m:&Value|{
        o["source"]["start"]==m["start"]&&o["source"]["end"]==m["end"]&&
            one(o,"finalCandidates")==m["role"].as_str()
    };
    let mut result=None;
    let mut ambiguous=false;
    let mut record=|strong:bool|{
        if result.replace(strong).is_some(){ambiguous=true;}
    };
    structural_facts(structure,observations,client,Some(task),|fact|match fact{
        StructuralFact::Order{task:kind,observation,client:scoped,members}
            if kind==task&&(client.is_none()||scoped==client)=>{
            let strong=observation["outcome"]=="explicit_correction_observed";
            let key=if strong{"positiveCandidates"}else{"finalCandidates"};
            if one(observation,key)==Some(label)&&members.len()==expected.len()&&
                members.iter().zip(expected).all(|(o,m)|matches(o,m)){record(strong);}
        },
        StructuralFact::Repeat{observation,types,verified:Some(verified)} if task=="repeat"=>{
            let fact=observation.fact;
            if matches!(observation.transition,RepeatTransition::Removed)||
                client.is_some()&&!observation.client_verified||fact.shape()!=label||
                expected.first().and_then(|m|m["start"].as_u64())!=Some(fact.start as u64)||
                expected.last().and_then(|m|m["end"].as_u64())!=Some(fact.end as u64){return;}
            // Use the same verified region and exact repeat extent as
            // the producer, including any folded quantity participants.
            let mut regions=verified.regions.iter().filter(|r|
                r.first().is_some_and(|s|s.start<=fact.start)&&r.last().is_some_and(|s|s.end>=fact.end));
            let Some(region)=regions.next()else{return;};
            if regions.next().is_some(){return;}
            let lo=region.partition_point(|s|s.end<=fact.start);
            let hi=region.partition_point(|s|s.start<fact.end);
            let members=&region[lo..hi];
            if members.len()!=expected.len()||!members.iter().zip(expected).all(|(s,m)|{
                let at=types.partition_point(|o|span_start(o).unwrap_or(u64::MAX)<s.start as u64);
                types.get(at).is_some_and(|o|span_start(o)==Some(s.start as u64)&&
                    o["source"]["end"].as_u64()==Some(s.end as u64)&&matches(o,m))&&
                    types.get(at+1).is_none_or(|o|span_start(o)!=Some(s.start as u64))
            }){return;}
            record(matches!(observation.transition,RepeatTransition::Created));
        },
        _=>{},
    });
    if ambiguous{None}else{result}
}
fn contribution(order:&Value,comparison:Option<&mut Option<Value>>)->Result<Option<(BTreeMap<String,FieldCounts>,String)>,String>{
    let confirmed=order["confirmedAt"].as_str().filter(|v|!v.trim().is_empty());
    let snapshot=&order["confirmationSnapshot"];
    if order["learningActive"]!=true||confirmed.is_none()||snapshot["at"].as_str()!=confirmed
        ||order["deletedAt"].as_str().is_some_and(|v|!v.trim().is_empty()){return Ok(None);}
    let structure=&snapshot["recognitionBaseline"]["initialAnalysis"]["documentStructure"];
    let Some(p)=pattern(structure)else{return Ok(None);};
    let compared=if comparison.is_some(){super::observations::compare_for_approval(order)?}
        else{super::observations::compare(order)?};
    let coverage=compared["auditCoverage"].as_str().unwrap_or("unavailable").to_owned();
    let mut groups=BTreeMap::new();
    if compared["status"]!="compared"||coverage!="verified_manifest"{return Ok(Some((groups,coverage)));}
    let client=client_context(order,&compared);
    for o in rows(&compared["observations"]){
        // Raw hypotheses are observable, but not new approved training
        // facts or per-order candidate-count contributions.
        if o["sourceOnly"]==true{continue;}
        let Some(task)=o["task"].as_str().filter(|t|matches!(*t,"type"|"product"|"variant"|"quantity"|"recipient_ownership"|"product_ownership"|"quantity_link"))else{continue;};
        let mut scoped=client.as_deref();
        if o["outcome"]=="explicit_correction_observed"&&
            (o["auditClientId"].as_str()!=scoped||o["auditClientSelection"]!="MANUAL"){scoped=None;}
        let feature=if task=="recipient_ownership"||task=="product_ownership"||task=="quantity_link"{
            json!({"sourceKind":o["sourceKind"]})
        }else{Value::Null};
        add(&mut groups,p,task,&feature,o,scoped);
    }
    structural_groups(&mut groups,p,structure,&compared,client.as_deref());
    if let Some(out)=comparison{*out=Some(compared);}
    Ok(Some((groups,coverage)))
}
pub(super) fn statistics(payload:&Value)->Result<Value,String>{
    statistics_inner(payload,None)
}
fn statistics_inner(payload:&Value,mut comparison:Option<&mut Option<Value>>)->Result<Value,String>{
    let orders=payload["orders"].as_array().ok_or("확정 주문 목록이 없습니다.")?;
    // This is a bounded explicit batch, not a latest-250 training cohort.
    if orders.len()>250{return Err("한 번에 최대 250개 주문을 집계합니다.".into());}
    let mut seen=BTreeMap::<&str,&Value>::new();
    let mut groups=BTreeMap::<String,FieldCounts>::new();
    let mut verified=0;let mut unavailable=0;let mut incomplete=0;
    let mut without_context=0;
    for order in orders{
        let id=order["id"].as_str().filter(|s|!s.is_empty()).ok_or("확정 주문 ID 누락")?;
        if let Some(old)=seen.get(id){
            if *old!=order{return Err("동일 주문의 상충된 확정 자료입니다.".into());}
            continue;
        }
        seen.insert(id,order);
        match contribution(order,comparison.as_deref_mut())?{
            Some((local,coverage)) if coverage=="verified_manifest"=>{
                verified+=1;
                if local.is_empty(){without_context+=1;}
                for (key,count) in local{groups.entry(key).or_default().add_order(count);}
            }
            Some(_)=>incomplete+=1,
            None=>unavailable+=1,
        }
    }
    Ok(json!({"featureVersion":FEATURE_VERSION,"status":"diagnostic_only","eligibleForDurableLearning":false,
        "uniqueOrders":seen.len(),"unavailableOrders":unavailable,"ordersWithoutMatchingContext":without_context,
        "auditCoverage":{"verifiedManifestOrders":verified,"legacyUnverifiedOrders":0,"incompleteHistoryOrders":incomplete},
        "statistics":[],"fieldStatistics":[],
        "fieldContextStatistics":groups.into_iter().map(|(key,count)|json!({"key":key,"counts":count.wire()})).collect::<Vec<_>>()
    }))
}
pub(super) fn summarize_confirmation(order:&Value)->Result<Value,String>{
    statistics(&json!({"orders":[order]}))
}
// Native delta consumers reuse the verified comparison that actually
// produced the contribution, without adding it to the public report.
pub fn summarize_confirmation_with_comparison(order:&Value,approval:bool)->Result<(Value,Option<Value>),String>{
    let mut compared=None;
    let report=statistics_inner(&json!({"orders":[order]}),approval.then_some(&mut compared))?;
    Ok((report,compared))
}
#[cfg(test)]
mod tests{
    use super::*;
    fn fixture(id:&str,roles:&[u16])->Value{
        let source=json!({"start":0,"end":1,"text":"가","field":"name","targetId":"r","recipientId":"r"});
        let row=json!({"id":"r","name":"가","sources":[source],"items":[]});
        let first=json!({"recipients":[row],"candidates":[{"start":0,"end":1,"text":"가","kind":"name","value":"가"}],
            "documentStructure":{"schemaVersion":2,"pattern":{"version":1,"roles":roles},
                "slots":[{"start":0,"line":0,"paragraph":0,"scalar":0}],"repeats":[]}});
        json!({"id":id,"learningActive":true,"confirmedAt":"2026-01-01T00:00:00Z","recognitionAuditEvents":[],
            "confirmationSnapshot":{"at":"2026-01-01T00:00:00Z","raw":"가","recipients":[row],
                "recognitionBaseline":{"schemaVersion":1,"auditEventIds":[],"initialAnalysis":first}}})
    }
    #[test]
    fn repeat_uses_only_verified_local_tokens(){
        let structure=json!({"slots":[{"start":0,"line":0,"scalar":0,"paragraph":0},
            {"start":2,"line":0,"scalar":2,"paragraph":0},{"start":4,"line":1,"scalar":4,"paragraph":0},
            {"start":6,"line":1,"scalar":6,"paragraph":0},{"start":8,"line":2,"scalar":8,"paragraph":0}],
            "structuralSlots":[{"start":0,"roles":1},{"start":2,"roles":8},
                {"start":4,"roles":1},{"start":6,"roles":8},{"start":8,"roles":4}],
            "repeats":[{"start":0,"end":8,"period":2,"cycles":2,"remainder":0}]});
        let obs=|start:u64,kind:&str,valid:bool|json!({"source":{"start":start},"task":"type",
            "initialCandidates":[kind],"finalCandidates":[kind],"eligibleForCandidateLearning":valid,
            "outcome":if valid{"unchanged_observed"}else{"changed_requires_review"}});
        let mut compared=json!({"observations":[obs(0,"name",true),obs(2,"product",true),
            obs(4,"name",true),obs(6,"product",true),obs(8,"address",false)]});
        let p=json!({"version":1,"roles":[1,8,4]});
        let mut groups=BTreeMap::new();
        structural_groups(&mut groups,&p,&structure,&compared,None);
        let repeat=|groups:&BTreeMap<String,FieldCounts>|groups.iter().any(|(k,v)|
            serde_json::from_str::<Value>(k).unwrap()["task"]=="repeat"&&v.weak.values().sum::<u64>()==1);
        assert!(repeat(&groups));
        compared["observations"][1]=obs(2,"product",false);
        groups.clear();
        structural_groups(&mut groups,&p,&structure,&compared,None);
        assert!(!repeat(&groups));
    }
    #[test]
    fn verified_correction_can_create_or_remove_repeat_without_weak_duplicate(){
        let p=json!({"version":3,"roles":[1,8,4,8]});
        let case=|old:&[&str],new:&[&str],unresolved:Option<usize>,frozen:bool|{
            let slots=old.iter().enumerate().map(|(i,k)|json!({"start":2*i,"line":i,"scalar":2*i,
                "paragraph":0,"roles":super::super::features::learning_role(k)})).collect::<Vec<_>>();
            let structural=old.iter().enumerate().map(|(i,k)|json!({"start":2*i,"end":2*i+1,
                "roles":super::super::features::learning_role(k)})).collect::<Vec<_>>();
            let obs=old.iter().zip(new).enumerate().map(|(i,(&a,&b))|{
                let mut o=json!({"source":{"start":2*i,"end":2*i+1},"task":"type",
                    "initialCandidates":[a],"finalCandidates":[b],
                    "eligibleForCandidateLearning":unresolved!=Some(i),
                    "outcome":if unresolved==Some(i){"changed_requires_review"}else if a!=b{
                        "explicit_correction_observed"}else{"unchanged_observed"}});
                if a!=b{o["negativeCandidates"]=json!([a]);o["positiveCandidates"]=json!([b]);}
                o
            }).collect::<Vec<_>>();
            let repeats=if frozen{json!([{"start":0,"end":7,"period":2,"cycles":2,"remainder":0}])}
                else{json!([])};
            let structure=json!({"slots":slots,"structuralSlots":structural,"repeats":repeats});
            let mut groups=BTreeMap::new();
            structural_groups(&mut groups,&p,&structure,&json!({"observations":obs}),None);
            groups.into_iter().find(|(k,_)|serde_json::from_str::<Value>(k).unwrap()["task"]=="repeat")
                .map(|(_,v)|v)
        };
        let repeated=["name","product","name","product"];
        let irregular=["name","product","address","product"];
        let created=case(&irregular,&repeated,None,false).unwrap();
        assert_eq!(created.positive.get("[2,2,0]"),Some(&1));
        assert!(created.negative.is_empty()&&created.weak.is_empty());
        assert_eq!(created.explicit_corrections,1);
        let removed=case(&repeated,&irregular,None,true).unwrap();
        assert_eq!(removed.negative.get("[2,2,0]"),Some(&1));
        assert!(removed.positive.is_empty()&&removed.weak.is_empty());
        let mut total=FieldCounts::default();total.add_order(removed);
        assert_eq!(total.wire()["explicitCorrectionOrders"],1);
        assert_eq!(total.wire()["explicitCorrectionCount"],1);
        assert!(case(&irregular,&repeated,Some(1),false).is_none());
        assert!(case(&irregular,&repeated,Some(2),false).is_none());
        let unchanged=case(&repeated,&repeated,None,true).unwrap();
        assert_eq!(unchanged.weak.get("[2,2,0]"),Some(&1));
        assert!(unchanged.positive.is_empty()&&unchanged.negative.is_empty());
        // The core detector folds optional same-paragraph product counts
        // in both views, so count slots cannot create a second repeat.
        let with_counts=["name","product","quantity","address","product","quantity"];
        let corrected_counts=["name","product","quantity","name","product","quantity"];
        let counts=case(&with_counts,&corrected_counts,None,false).unwrap();
        assert_eq!(counts.positive.get("[2,2,0]"),Some(&1));
    }
    #[test]
    fn folded_quantity_correction_has_one_repeat_transition_and_preserves_unrelated_run(){
        let p=json!({"version":3,"roles":[1,8,2,4]});
        let old=["name","product","quantity","name","product","quantity","address","phone","address","phone"];
        let mut new=old;new[2]="address";
        let slots=old.iter().enumerate().map(|(i,k)|json!({"start":3*i,"line":i,"scalar":3*i,
            "paragraph":usize::from(i>=6),"roles":super::super::features::learning_role(k)})).collect::<Vec<_>>();
        let observations=old.iter().zip(new).enumerate().map(|(i,(&a,b))|{
            let mut o=json!({"source":{"start":3*i,"end":3*i+2},"task":"type",
                "initialCandidates":[a],"finalCandidates":[b],"eligibleForCandidateLearning":true,
                "outcome":if a==b{"unchanged_observed"}else{"explicit_correction_observed"}});
            if a!=b{o["negativeCandidates"]=json!([a]);o["positiveCandidates"]=json!([b]);}
            o
        }).collect::<Vec<_>>();
        let structural=json!([{"start":0,"end":2,"roles":1},{"start":3,"end":8,"roles":8},
            {"start":9,"end":11,"roles":1},{"start":12,"end":17,"roles":8},
            {"start":18,"end":20,"roles":4},{"start":21,"end":23,"roles":2},
            {"start":24,"end":26,"roles":4},{"start":27,"end":29,"roles":2}]);
        let structure=json!({"slots":slots,"structuralSlots":structural,"repeats":[
            {"start":0,"end":17,"period":2,"cycles":2,"remainder":0},
            {"start":18,"end":29,"period":2,"cycles":2,"remainder":0}]});
        let types=observations.iter().collect::<Vec<_>>();
        let facts=repeat_observations(&structure,&types,None);
        assert_eq!(facts.len(),2);
        assert!(facts.iter().any(|o|o.fact.start==0&&matches!(o.transition,RepeatTransition::Removed)));
        assert!(facts.iter().any(|o|o.fact.start==18&&matches!(o.transition,RepeatTransition::Unchanged)));
        assert!(!facts.iter().any(|o|o.fact.start==0&&matches!(o.transition,RepeatTransition::Unchanged)));
        let mut groups=BTreeMap::new();
        let verified=verified_structure(&structure,&types,None);
        add_repeat_observations(&mut groups,&p,&structure,&types,None,verified.as_ref());
        let counts=groups.values().next().unwrap();
        assert_eq!(counts.negative.get("[2,2,0]"),Some(&1));
        assert_eq!(counts.weak.get("[2,2,0]"),Some(&1));
        assert!(counts.positive.is_empty());
        // The same shape can legitimately have opposite evidence from
        // independent source runs, never from the same original run.
        let mut unresolved=observations.clone();
        unresolved[2]["eligibleForCandidateLearning"]=json!(false);
        unresolved[2]["outcome"]=json!("changed_requires_review");
        let types=unresolved.iter().collect::<Vec<_>>();
        let facts=repeat_observations(&structure,&types,None);
        assert_eq!(facts.len(),1);
        assert_eq!(facts[0].fact.start,18);
        assert!(matches!(facts[0].transition,RepeatTransition::Unchanged));
        // A later unrepresented observation cannot erase an independent
        // earlier repeated run or create a run across its unknown span.
        let mut extra=observations.clone();
        extra.push(json!({"source":{"start":30,"end":32},"task":"type",
            "initialCandidates":null,"finalCandidates":["name"],
            "eligibleForCandidateLearning":false,"outcome":"changed_requires_review"}));
        let types=extra.iter().collect::<Vec<_>>();
        let facts=repeat_observations(&structure,&types,None);
        assert_eq!(facts.len(),2);
        assert!(facts.iter().any(|o|o.fact.start==18&&matches!(o.transition,RepeatTransition::Unchanged)));
    }
    #[test]
    fn verified_selected_repeat_does_not_depend_on_competing_frozen_mask(){
        let old=["name","product","name","product"];
        let structure=json!({"structuralSourceVersion":1,"slots":old.iter().enumerate().map(|(i,k)|{
            let mask=if i==3{24}else{super::super::features::learning_role(k)};
            json!({"start":2*i,"line":i,"scalar":2*i,"paragraph":0,"roles":mask,
                "structuralSource":{"independentRoles":mask}})
        }).collect::<Vec<_>>(),"repeats":[]});
        let case=|last:&str|{
            let obs=old.iter().enumerate().map(|(i,&a)|{
                let b=if i==3{last}else{a};
                let mut o=json!({"task":"type","source":{"start":2*i,"end":2*i+1},
                    "initialCandidates":[a],"finalCandidates":[b],"eligibleForCandidateLearning":true,
                    "outcome":if a==b{"unchanged_observed"}else{"explicit_correction_observed"}});
                if a!=b{o["negativeCandidates"]=json!([a]);o["positiveCandidates"]=json!([b]);}
                o
            }).collect::<Vec<_>>();
            repeat_observations(&structure,&obs.iter().collect::<Vec<_>>(),None)
        };
        let unchanged=case("product");
        assert_eq!(unchanged.len(),1);
        assert!(matches!(unchanged[0].transition,RepeatTransition::Unchanged));
        let removed=case("address");
        assert_eq!(removed.len(),1);
        assert!(matches!(removed[0].transition,RepeatTransition::Removed));
    }
    #[test]
    fn modern_verified_repeat_is_invariant_to_overlapping_frozen_subruns(){
        let roles=["name","product","name","product","name","product"];
        let mut structure=json!({"structuralSourceVersion":1,"slots":roles.iter().enumerate().map(|(i,k)|{
            let mask=if i==5{24}else{super::super::features::learning_role(k)};
            json!({"start":2*i,"line":i,"scalar":2*i,"paragraph":0,"roles":mask,
                "structuralSource":{"independentRoles":mask}})
        }).collect::<Vec<_>>(),"repeats":[]});
        // Generate the competing candidate projection with the same
        // detector used for the frozen structure, rather than inventing
        // a different repetition algorithm for this regression.
        let masks=[1u16,8,1,8,1,24];
        let input=masks.iter().enumerate().map(|(i,&m)|(2*i,2*i+1,0,m)).collect::<Vec<_>>();
        let frozen=super::super::features::verified_learning_repeats(&input);
        assert_eq!(frozen.len(),1);
        let short=RepeatFact::detected(&frozen[0]);
        assert_eq!((short.start,short.end,short.period,short.cycles,short.remainder),(0,9,2,2,1));
        let short=json!({"start":short.start,"end":short.end,"period":short.period,
            "cycles":short.cycles,"remainder":short.remainder});
        let case=|structure:&Value,last:&str|{
            let obs=roles.iter().enumerate().map(|(i,&a)|{
                let b=if i==5{last}else{a};
                let mut o=json!({"task":"type","source":{"start":2*i,"end":2*i+1},
                    "initialCandidates":[a],"finalCandidates":[b],"eligibleForCandidateLearning":true,
                    "outcome":if a==b{"unchanged_observed"}else{"explicit_correction_observed"}});
                if a!=b{o["negativeCandidates"]=json!([a]);o["positiveCandidates"]=json!([b]);}
                o
            }).collect::<Vec<_>>();
            repeat_observations(structure,&obs.iter().collect::<Vec<_>>(),None)
        };
        // No frozen repeat, an overlapping short repeat, and the same
        // full repeat must yield exactly the same modern learning facts.
        for repeats in [json!([]),json!([short]),json!([{"start":0,"end":11,
            "period":2,"cycles":3,"remainder":0}]),Value::Null]{
            structure["repeats"]=repeats;
            let unchanged=case(&structure,"product");
            assert_eq!(unchanged.len(),1);
            assert_eq!(unchanged[0].fact.shape(),"[2,3,0]");
            assert!(matches!(unchanged[0].transition,RepeatTransition::Unchanged));
            let removed=case(&structure,"address");
            assert_eq!(removed.len(),1);
            assert_eq!(removed[0].fact.shape(),"[2,3,0]");
            assert!(matches!(removed[0].transition,RepeatTransition::Removed));
        }
    }
    #[test]
    fn independent_order_and_distance_survive_unassigned_nested_and_unresolved_sources(){
        let p=json!({"version":3,"roles":[1,4,2,8]});
        let structure=json!({"structuralSourceVersion":1,"slots":[
            {"start":0,"line":0,"scalar":0,"paragraph":0,"roles":1,"structuralSource":{"independentRoles":1}},
            {"start":3,"line":1,"scalar":3,"paragraph":0,"roles":4,"structuralSource":{"independentRoles":4}},
            {"start":5,"line":1,"scalar":5,"paragraph":0,"roles":4,"structuralSource":{"independentRoles":0,
                "nested":[{"end":9,"role":4,"parentStart":3,"parentEnd":10}]}},
            {"start":12,"line":2,"scalar":12,"paragraph":0,"roles":2,"structuralSource":{"independentRoles":2}},
            {"start":20,"line":3,"scalar":20,"paragraph":0,"roles":8,"structuralSource":{"independentRoles":8}}],
            "structuralSlots":[{"start":0,"end":2,"roles":1},{"start":3,"end":10,"roles":4},
                {"start":12,"end":18,"roles":2},{"start":20,"end":23,"roles":8}],"repeats":[]});
        let obs=|start:u64,end:u64,kind:&str,verified:bool|json!({"task":"type","source":{"start":start,"end":end},
            "initialCandidates":[kind],"finalCandidates":if verified{json!([kind])}else{Value::Null},
            "eligibleForCandidateLearning":verified,"outcome":if verified{"unchanged_observed"}else{"unresolved_evidence"}});
        let mut compared=json!({"observations":[obs(0,2,"name",true),obs(3,10,"address",true),
            obs(5,9,"address",false),obs(12,18,"phone",true),obs(20,23,"product",true)]});
        let run=|compared:&Value|{
            let mut groups=BTreeMap::new();
            structural_groups(&mut groups,&p,&structure,compared,None);
            groups.into_iter().map(|(k,v)|(serde_json::from_str::<Value>(&k).unwrap()["task"].as_str().unwrap().to_owned(),v))
                .collect::<BTreeMap<_,_>>()
        };
        let counts=run(&compared);
        assert_eq!(counts["whole_order"].weak.get(r#"["name","address","phone","product"]"#),Some(&1));
        assert_eq!(counts["partial_order"].weak.get(r#"["address","product"]"#),Some(&1));
        let member=|start,end,role|json!({"start":start,"end":end,"role":role});
        let pair=json!({"label":json!(["address","product"]).to_string(),
            "structuralMembers":[member(3,10,"address"),member(20,23,"product")]});
        let whole=json!({"label":json!(["name","address","phone","product"]).to_string(),
            "structuralMembers":[member(0,2,"name"),member(3,10,"address"),
                member(12,18,"phone"),member(20,23,"product")]});
        let truth=|compared:&Value,task:&str,target:&Value|
            structural_truth(&structure,rows(&compared["observations"]),None,task,target);
        assert_eq!(truth(&compared,"partial_order",&pair),Some(false));
        assert_eq!(truth(&compared,"whole_order",&whole),Some(false));
        let mut wrong_occurrence=pair.clone();
        wrong_occurrence["structuralMembers"][0]=member(5,9,"address");
        assert_eq!(truth(&compared,"partial_order",&wrong_occurrence),None);
        compared["observations"][3]=obs(12,18,"phone",false);
        let counts=run(&compared);
        assert!(!counts.contains_key("whole_order"));
        assert_eq!(truth(&compared,"whole_order",&whole),None);
        assert_eq!(truth(&compared,"partial_order",&pair),Some(false));
        assert_eq!(truth(&compared,"partial_order",&wrong_occurrence),None);
        assert_eq!(counts["partial_order"].weak.get(r#"["address","product"]"#),Some(&1));
        assert_eq!(counts["character_distance"].weak.get(r#"[["address","product"],17]"#),Some(&1));
        assert!(!counts["partial_order"].weak.keys().any(|k|k.contains("phone")));
        // A separately assigned nested range is not redundant. Neither
        // overlapping address may be promoted into a relative fact.
        compared["observations"][2]=obs(5,9,"address",true);
        let counts=run(&compared);
        assert!(!counts["partial_order"].weak.keys().any(|k|k.contains("address")));
        assert_eq!(counts["partial_order"].weak.get(r#"["name","product"]"#),Some(&1));
    }
    #[test]
    fn pattern_b_is_invariant_under_pattern_a_growth(){
        let b=fixture("b",&[1,2,4]);let a=fixture("a",&[1,4,2]);
        let base=statistics(&json!({"orders":[b]})).unwrap();
        let all=statistics(&json!({"orders":[b,a,fixture("a2",&[1,4,2]),a]})).unwrap();
        let select=|report:&Value|rows(&report["fieldContextStatistics"]).filter(|r|
            serde_json::from_str::<Value>(r["key"].as_str().unwrap()).unwrap()["pattern"]["roles"]==json!([1,2,4]))
            .cloned().collect::<Vec<_>>();
        assert!(!select(&base).is_empty());assert_eq!(select(&base),select(&all));
        assert_eq!(all["uniqueOrders"],3);
    }
    #[test]
    fn normalized_pattern_version_does_not_mix_frozen_legacy_keys(){
        let old=fixture("old",&[1,2,4]);
        let mut new=fixture("new",&[1,2,4]);
        new["confirmationSnapshot"]["recognitionBaseline"]["initialAnalysis"]
            ["documentStructure"]["pattern"]["version"]=json!(2);
        let report=statistics(&json!({"orders":[old,new]})).unwrap();
        let keys=rows(&report["fieldContextStatistics"]).map(|row|
            serde_json::from_str::<Value>(row["key"].as_str().unwrap()).unwrap())
            .collect::<Vec<_>>();
        assert!(keys.iter().any(|k|k["pattern"]["version"]==1));
        assert!(keys.iter().any(|k|k["pattern"]["version"]==2));
        assert!(rows(&report["fieldContextStatistics"]).all(|r|r["counts"]["independentOrders"]==1));
    }
    #[test]
    fn confirmed_and_corrected_learning_contributions_are_retractable(){
        let mut order=fixture("a",&[1]);
        let report=summarize_confirmation(&order).unwrap();
        assert!(rows(&report["fieldContextStatistics"]).any(|r|r["counts"]["weakUnchangedCount"]==1));
        order["learningActive"]=json!(false);
        assert!(rows(&summarize_confirmation(&order).unwrap()["fieldContextStatistics"]).next().is_none());
        order["learningActive"]=json!(true);
        order["confirmationSnapshot"]["recognitionBaseline"]["auditEventIds"]=json!(["missing"]);
        assert!(rows(&summarize_confirmation(&order).unwrap()["fieldContextStatistics"]).next().is_none());
        let mut c=FieldCounts::default();
        c.add_observation(&json!({"outcome":"explicit_correction_observed","eligibleForCandidateLearning":true,
            "negativeCandidates":["address"],"positiveCandidates":["name"]}));
        assert_eq!(c.wire()["explicitNegativeCandidates"]["address"],1);
        assert_eq!(c.wire()["explicitPositiveCandidates"]["name"],1);
        assert_eq!(c.wire()["weakUnchangedCount"],0);
    }
}
