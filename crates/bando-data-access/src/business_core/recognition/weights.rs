//! Fixed baseline configuration and normalized evidence scores.
//! Experimental profiles are diagnostic; the active baseline is unchanged.
//! Hard business constraints must be applied before these soft scores.
pub(super) const SCALE:i64=1000;
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(super) enum Decay{Linear,Reciprocal,Exponential}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(super) struct Profile{
    pub(super) id:&'static str,
    pub(super) version:u16,
    pub(super) decay:Decay,
    pub(super) direction:i64,
    pub(super) distance:i64,
    pub(super) paragraph:i64,
    pub(super) repetition:i64,
    pub(super) type_priority:i64,
    pub(super) type_length:i64,
    // Per-role additive term, zero in the existing baseline.
    pub(super) type_adjustments:[i64;7],
    pub(super) sku_length:i64,
    pub(super) sku_option:i64,
    pub(super) quantity_distance:i64,
    pub(super) quantity_local:i64,
    // Name, address and contact match coefficients. Keep unit weights
    // until sender/recipient correction labels support optimization.
    pub(super) dealer_match:[i64;3],
    // Test-only independent points: layout prior, address direction,
    // contact direction. No persistent or production profile changes.
    #[cfg(test)]
    pub(super) sender_direction_trial:Option<[i64;3]>,
}
pub(super) const BASELINE:Profile=Profile{id:"baseline-v1",version:1,decay:Decay::Reciprocal,
    direction:1,distance:1,paragraph:0,repetition:0,type_priority:1,type_length:0,
    type_adjustments:[0;7],sku_length:1,sku_option:1,quantity_distance:1,quantity_local:1,
    dealer_match:[1;3],
    #[cfg(test)]
    sender_direction_trial:None};
impl Profile{
    // The actual production relation calculation, shared by every
    // delivery/item owner and the existing profile unit check.
    pub(super) fn relation_score(self,distance_score:i64,same_paragraph:bool,same_cycle:bool)->i64{
        distance_score+(1+self.paragraph)*flag(same_paragraph)
            +(1+self.repetition)*flag(same_cycle)
    }
    pub(super) fn observed_direction(self,preferred:bool)->i64{
        self.direction*flag(preferred)
    }
    pub(super) fn sender_direction_points(self,role:usize)->i64{
        #[cfg(test)]
        if let Some(points)=self.sender_direction_trial{return points[role];}
        let _=role;
        self.direction*SCALE
    }
    pub(super) fn name(self,priority:u8,length:usize,line_length:usize)->i64{
        // Proposal insertion order is not a written document feature.
        self.type_priority*ratio(priority as usize,3)
            +self.type_length*ratio(length,line_length)
    }
    pub(super) fn field_type(self,kind:&str,priority:u8,length:usize,line_length:usize)->i64{
        self.name(priority,length,line_length)
            + TYPE_ROLES.iter().position(|role|*role==kind).map_or(0,|i|self.type_adjustments[i])
    }
    pub(super) fn dealer_match_score(self,features:[i64;3])->i64{
        self.dealer_match.iter().zip(features).map(|(w,f)|*w*f).sum()
    }
    pub(super) fn quantity_link(self,line_distance:usize,char_distance:usize,same_paragraph:bool,same_cycle:Option<bool>)->i64{
        self.quantity_distance*proximity(self.decay,line_distance,char_distance)
            +self.quantity_local*flag(same_paragraph)+self.repetition*flag(same_cycle==Some(true))
    }
    pub(super) fn sku(self,length:usize,options:usize,full_length:usize,option_count:usize)->i64{
        self.sku_length*ratio(length,full_length)+self.sku_option*ratio(options,option_count)
    }
}
pub(super) fn flag(value:bool)->i64{if value{SCALE}else{0}}
pub(super) fn ratio(value:usize,total:usize)->i64{
    if total==0{return 0;}
    ((value.min(total) as u128*SCALE as u128)/total as u128) as i64
}
pub(super) fn decay(kind:Decay,distance:usize,scale:usize)->i64{
    let scale=scale.max(1);
    match kind{
        Decay::Linear=>SCALE-ratio(distance,scale.saturating_mul(4)),
        Decay::Reciprocal=>((scale as u128*SCALE as u128)/(scale as u128+distance as u128)) as i64,
        Decay::Exponential=>((-(distance as f64)/(scale as f64)).exp()*SCALE as f64).round() as i64,
    }
}
pub(super) fn proximity(kind:Decay,lines:usize,characters:usize)->i64{
    (decay(kind,lines,3)+decay(kind,characters,40))/2
}
pub(super) const EXPERIMENTS:[Profile;4]=[
    BASELINE,
    Profile{id:"linear-v1",decay:Decay::Linear,direction:4,distance:2,paragraph:1,repetition:1,
        type_priority:4,type_length:1,sku_length:4,sku_option:1,quantity_distance:3,quantity_local:1,..BASELINE},
    Profile{id:"reciprocal-v1",decay:Decay::Reciprocal,direction:2,distance:3,paragraph:2,repetition:2,
        type_priority:3,type_length:2,sku_length:2,sku_option:2,quantity_distance:2,quantity_local:2,..BASELINE},
    Profile{id:"exponential-v1",decay:Decay::Exponential,direction:2,distance:3,paragraph:1,repetition:3,
        type_priority:2,type_length:1,sku_length:1,sku_option:3,quantity_distance:1,quantity_local:3,..BASELINE},
];
pub(super) const TYPE_ROLES:[&str;7]=["name","address","phone","mobile","note","product","quantity"];
// Finite diagnostic search using existing coefficient values and related
// combinations. Role adjustment steps derive from the existing priority
// score unit. No probability, global-optimality or approval claim.
pub(super) fn training_trials()->Vec<Profile>{
    let mut out=vec![BASELINE];
    let mut push=|mut p:Profile|{
        p.id=BASELINE.id;
        if !out.contains(&p){out.push(p);}
    };
    macro_rules! vary{
        ($($field:ident),+)=>{
            for trial in EXPERIMENTS{
                push(Profile{$($field:trial.$field,)+..BASELINE});
            }
        };
    }
    vary!(decay);vary!(direction);vary!(distance);vary!(paragraph);
    vary!(repetition);vary!(type_priority);vary!(type_length);
    vary!(sku_length);vary!(sku_option);vary!(quantity_distance);vary!(quantity_local);
    vary!(direction,distance);vary!(paragraph,repetition);
    vary!(type_priority,type_length);vary!(sku_length,sku_option);
    vary!(quantity_distance,quantity_local);
    for trial in EXPERIMENTS{push(trial);}
    let unit=ratio(1,3);
    for role in 0..TYPE_ROLES.len(){
        for step in [-2,-1,1,2]{
            let mut p=BASELINE;
            p.type_adjustments[role]=step*unit;
            push(p);
        }
    }
    for p in out.iter_mut().skip(1){p.id="learning-trial-v1";}
    out
}
pub(super) fn parameters(p:Profile)->serde_json::Value{
    serde_json::json!({"version":p.version,"decay":match p.decay{
        Decay::Linear=>"linear",Decay::Reciprocal=>"reciprocal",Decay::Exponential=>"exponential"},
        "direction":p.direction,"distance":p.distance,"paragraph":p.paragraph,
        "repetition":p.repetition,"typePriority":p.type_priority,"typeLength":p.type_length,
        "typeAdjustments":TYPE_ROLES.iter().zip(p.type_adjustments)
            .map(|(&kind,score)|(kind,score)).collect::<std::collections::BTreeMap<_,_>>(),
        "skuLength":p.sku_length,"skuOption":p.sku_option,
        "quantityDistance":p.quantity_distance,"quantityLocal":p.quantity_local,
        "dealerMatch":{"name":p.dealer_match[0],"address":p.dealer_match[1],"contact":p.dealer_match[2]}})
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn normalized_weight_features_are_bounded_and_distance_decays(){
        for kind in [Decay::Linear,Decay::Reciprocal,Decay::Exponential]{
            assert_eq!(decay(kind,0,3),SCALE);
            let values=(0..200).map(|n|decay(kind,n,3)).collect::<Vec<_>>();
            assert!(values.iter().all(|v|(0..=SCALE).contains(v)));
            assert!(values.windows(2).all(|v|v[0]>=v[1]));
        }
        assert_eq!(ratio(0,0),0);
        assert_eq!(ratio(usize::MAX,usize::MAX),SCALE);
        assert_eq!(ratio(1,2),500);
        assert_ne!(decay(Decay::Linear,3,3),decay(Decay::Reciprocal,3,3));
    }
    #[test]
    fn dealer_match_coefficients_are_independent(){
        let p=BASELINE;
        let features=[1000,800,1000];
        assert_eq!(p.dealer_match_score(features),2800);
        assert_eq!(Profile{dealer_match:[1,2,1],..p}.dealer_match_score(features),3600);
        assert_eq!(Profile{dealer_match:[0;3],..p}.dealer_match_score(features),0);
    }
    #[test]
    fn role_adjustments_use_the_same_formula_without_baseline_lock(){
        let p=BASELINE;
        for role in TYPE_ROLES{
            assert_eq!(p.field_type(role,1,1,1),p.name(1,1,1));
        }
        let mut trial=p;
        let product=TYPE_ROLES.iter().position(|r|*r=="product").unwrap();
        trial.type_adjustments[product]=2*ratio(1,3);
        assert!(p.field_type("name",2,1,1)>p.field_type("product",1,1,1));
        assert!(trial.field_type("product",1,1,1)>trial.field_type("name",2,1,1));
        assert_eq!(trial.field_type("address",3,1,1),p.field_type("address",3,1,1));
    }
    #[test]
    fn training_search_preserves_joint_trials_and_unmodified_baseline(){
        let trials=training_trials();
        assert_eq!(trials[0],BASELINE);
        assert!(trials.iter().any(|p|p.direction!=BASELINE.direction&&p.distance!=BASELINE.distance));
        assert!(trials.iter().any(|p|p.type_adjustments.iter().any(|&v|v>0)));
        assert!(trials.iter().any(|p|p.type_adjustments.iter().any(|&v|v<0)));
        let keys=trials.iter().map(|p|parameters(*p).to_string()).collect::<std::collections::BTreeSet<_>>();
        assert_eq!(keys.len(),trials.len());
        assert!(trials.iter().skip(1).all(|p|p.id!="baseline-v1"));
    }
    #[test]
    fn experimental_weight_profiles_keep_version_and_component_bounds(){
        for p in EXPERIMENTS{
            assert_eq!(p.version,1);
            assert!(p.relation_score(p.distance*proximity(p.decay,0,0),true,true)
                +p.observed_direction(true)>=p.relation_score(p.distance*proximity(p.decay,8,100),false,false)
                +p.observed_direction(false));
            assert!(p.name(3,10,10)>=p.name(1,2,10));
            assert!(p.sku(8,2,8,2)>=p.sku(1,0,8,2));
            assert!(p.quantity_link(0,3,true,Some(true))>p.quantity_link(4,50,false,Some(false)));
        }
        let ids=EXPERIMENTS.iter().map(|p|p.id).collect::<std::collections::HashSet<_>>();
        assert_eq!(ids.len(),EXPERIMENTS.len());
    }
}
