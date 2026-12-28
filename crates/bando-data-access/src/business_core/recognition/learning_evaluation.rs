//! Shared diagnostic calibration and blending mathematics.
//! No candidate extraction, classification, source scoring or operational
//! approval. The previous numerical approval policy remains test-only.
#[cfg(test)]
use serde_json::{json,Value};
pub(super) const MIN_CALIBRATION_ORDERS:usize=5;
pub(super) const MIN_BLEND_ORDERS:usize=10;
const SHADOW_TEMPERATURES:[f64;5]=[1.0,0.5,0.75,1.5,2.0];
const SHADOW_SMOOTHING:[f64;5]=[0.0,0.01,0.05,0.10,0.20];

pub(super) struct ShadowCalibrationSample{pub(super) distribution:Vec<f64>,pub(super) actual:usize}
pub(super) struct BlendSample{pub(super) legacy:Vec<f64>,pub(super) shadow:Vec<f64>,pub(super) actual:usize}
pub(super) fn shadow_transform(raw:&[f64],temperature:f64,smoothing:f64)->Vec<f64>{
    let power=raw.iter().map(|p|p.powf(1.0/temperature)).collect::<Vec<_>>();
    let sum=power.iter().sum::<f64>();
    let uniform=smoothing/raw.len() as f64;
    power.into_iter().map(|p|(1.0-smoothing)*p/sum+uniform).collect()
}
pub(super) fn multiclass_brier(p:&[f64],actual:usize)->f64{
    p.iter().enumerate().map(|(i,x)|(x-if i==actual{1.0}else{0.0}).powi(2)).sum()
}
#[derive(Default)]
pub(super) struct ShadowFit{orders:usize,losses:[f64;25]}
impl ShadowFit{
    pub(super) fn add_order(&mut self,samples:&[ShadowCalibrationSample]){
        if samples.is_empty(){return;}
        self.orders+=1;
        let mut sums=[0.0;25];
        for v in samples{
            for (i,t) in SHADOW_TEMPERATURES.iter().enumerate(){
                let power=v.distribution.iter().map(|p|p.powf(1.0/t)).collect::<Vec<_>>();
                let total=power.iter().sum::<f64>();
                for (j,s) in SHADOW_SMOOTHING.iter().enumerate(){
                    let uniform=s/power.len() as f64;
                    sums[i*5+j]+=power.iter().enumerate().map(|(k,p)|
                        ((1.0-s)*p/total+uniform-if k==v.actual{1.0}else{0.0}).powi(2)).sum::<f64>();
                }
            }
        }
        for (loss,sum) in self.losses.iter_mut().zip(sums){*loss+=sum/samples.len() as f64;}
    }
    pub(super) fn parameters_with_loss(&self)->Option<((f64,f64),f64)>{
        if self.orders<MIN_CALIBRATION_ORDERS{return None;}
        // Prefer identity on exact ties. No tuning on evaluation orders.
        let mut best=0;
        for i in 1..self.losses.len(){
            if self.losses[i]+1e-10<self.losses[best]{best=i;}
        }
        Some(((SHADOW_TEMPERATURES[best/5],SHADOW_SMOOTHING[best%5]),self.losses[best]))
    }
    pub(super) fn parameters(&self)->Option<(f64,f64)>{
        self.parameters_with_loss().map(|(p,_)|p)
    }
}

pub(super) fn blend_distribution(a:&[f64],b:&[f64],w:f64)->Vec<f64>{
    a.iter().zip(b).map(|(x,y)|(1.0-w)*x+w*y).collect()
}
#[derive(Default)]
pub(super) struct BlendFit{orders:usize,loss:[f64;11]}
impl BlendFit{
    pub(super) fn add_order(&mut self,samples:&[BlendSample]){
        if samples.is_empty(){return;}
        self.orders+=1;
        for (i,loss) in self.loss.iter_mut().enumerate(){
            let w=i as f64/10.0;
            *loss+=samples.iter().map(|s|s.legacy.iter().zip(&s.shadow).enumerate().map(|(j,(a,b))|
                ((1.0-w)*a+w*b-if j==s.actual{1.0}else{0.0}).powi(2)).sum::<f64>())
                .sum::<f64>()/samples.len() as f64;
        }
    }
    pub(super) fn weight(&self)->Option<f64>{
        if self.orders<MIN_BLEND_ORDERS{return None;}
        let mut best=0;
        for i in 1..11{if self.loss[i]+1e-10<self.loss[best]{best=i;}}
        Some(best as f64/10.0)
    }
}

#[cfg(test)]
fn governance_alpha(look:u64)->f64{
    // Per-monitoring-episode alpha budget: sum 1/(k(k+1)) = 1.
    // Four simultaneous one-sided/two-sided summaries per look.
    0.05/(4.0*look.max(1) as f64*(look.max(1) as f64+1.0))
}
#[cfg(test)]
fn governance_verdict(report:&Value,alpha:f64)->&'static str{
    if report["status"]!="paired_model_replay_diagnostic_only"||report["currentSourceDigestsVerified"]!=true||
        report["sameFrozenInputs"]!=true||report["missingOrInactiveOrders"]!=0||
        report["inferencePolicyVersion"]!=1||report["inferenceAlpha"].as_f64()!=Some(alpha){return "insufficient";}
    let get=|label:&str,min:u64|->Option<(f64,f64,u64,u64)>{
        let mut rows=report["groups"].as_array()?.iter().filter(|r|r["sourceKind"]=="all"&&r["legacyRoute"]=="all"&&
            r["contextLevel"]=="all"&&r["labelKind"]==label);
        let m=&rows.next()?["metrics"];
        if rows.next().is_some()||m["pairedOrders"].as_u64()?<min||m["pairedCoverage"].as_f64()?<0.8{return None;}
        let old=m["fallbackBaselineAgreement"].as_f64()?;let new=m["fallbackCandidateAgreement"].as_f64()?;
        let paired=m["pairedDelta"].as_f64()?;
        if ![old,new,paired].iter().all(|v|v.is_finite()){return None;}
        Some((new-old,paired,m["baselineOnlyAgrees"].as_u64()?,m["candidateOnlyAgrees"].as_u64()?))
    };
    let Some((u,up,ul,uw))=get("unchanged_proxy",30)else{return "insufficient";};
    let Some((c,cp,cl,cw))=get("explicit_correction",10)else{return "insufficient";};
    let inf=|label:&str,key:&str,field:&str|->Option<f64>{
        let m=report["groups"].as_array()?.iter().find(|r|r["sourceKind"]=="all"&&r["legacyRoute"]=="all"&&
            r["contextLevel"]=="all"&&r["labelKind"]==label)?;
        let v=&m["metrics"][key];
        if v["alpha"].as_f64()!=Some(alpha){return None;}
        v[field].as_f64().filter(|x|x.is_finite()&&(0.0..=1.0).contains(x))
    };
    let bound=|label:&str,key:&str,side:&str|->Option<f64>{
        let m=report["groups"].as_array()?.iter().find(|r|r["sourceKind"]=="all"&&r["legacyRoute"]=="all"&&
            r["contextLevel"]=="all"&&r["labelKind"]==label)?;
        let v=&m["metrics"][key];
        if v["alpha"].as_f64()!=Some(alpha){return None;}
        v["orderMeanInterval"][side].as_f64().filter(|x|x.is_finite()&&(-1.0..=1.0).contains(x))
    };
    let harmed=|label:&str|["fallbackOrderInference","pairedOrderInference"].iter().all(|key|
        bound(label,key,"upper").is_some_and(|x|x<0.0)&&
        inf(label,key,"oneSidedDeteriorationSignP").is_some_and(|p|p<=alpha));
    if (u<=-0.02&&ul>=uw.saturating_add(3)&&harmed("unchanged_proxy"))||
        (c<=-0.10&&cl>=cw.saturating_add(3)&&harmed("explicit_correction")){return "rollback";}
    let safe= ["fallbackOrderInference","pairedOrderInference"].iter().all(|key|
        inf("unchanged_proxy",key,"orderHarmUpper").is_some_and(|x|x<=0.05));
    let superior=["fallbackOrderInference","pairedOrderInference"].iter().all(|key|
        bound("explicit_correction",key,"lower").is_some_and(|x|x>0.0)&&
        inf("explicit_correction",key,"oneSidedImprovementSignP").is_some_and(|p|p<=alpha));
    if safe&&superior&&u>=-1e-10&&up>=-1e-10&&c>=0.05-1e-10&&cp>=0.05-1e-10&&cw>=cl.saturating_add(3){return "promote";}
    if safe&&u>=-1e-10&&up>=-1e-10&&c>=-1e-10&&cp>=-1e-10{return "stable";}
    "insufficient"
}

pub(super) fn valid_distribution(v:&[f64],n:usize)->bool{
    n>=2&&n<=4097&&v.len()==n&&v.iter().all(|p|p.is_finite()&&(0.0..=1.0).contains(p))
        &&(v.iter().sum::<f64>()-1.0).abs()<1e-8
}
#[cfg(test)]
#[derive(Default)]
struct ModelPairCounts{
    eligible:u64,baseline_covered:u64,candidate_covered:u64,paired:u64,
    both_agree:u64,baseline_only:u64,candidate_only:u64,both_disagree:u64,
    fallback_baseline_agrees:u64,fallback_candidate_agrees:u64,
    orders:u64,paired_orders:u64,macro_baseline:f64,macro_candidate:f64,
    order_deltas:Vec<f64>,paired_order_deltas:Vec<f64>,
}
// Each observation is a whole-order mean in [-1,1]. Hoeffding does
// not assume normally distributed errors or independent lines in an order.
#[cfg(test)]
fn order_delta_interval(values:&[f64],alpha:f64)->Value{
    if values.is_empty()||!(0.0..1.0).contains(&alpha){
        return json!({"orders":values.len(),"mean":null,"lower":null,"upper":null});
    }
    let n=values.len() as f64;
    let mean=values.iter().sum::<f64>()/n;
    let radius=(2.0*(2.0/alpha).ln()/n).sqrt();
    json!({"orders":values.len(),"mean":mean,"lower":(mean-radius).max(-1.0),
        "upper":(mean+radius).min(1.0),"confidenceLevel":1.0-alpha,
        "method":"bounded_order_mean_hoeffding_two_sided",
        "assumes_independent_orders":true})
}
// Exact binomial tail evaluated in log space, including n=250.
#[cfg(test)]
fn binomial_tail(n:usize,k:usize,p:f64,upper:bool)->f64{
    if p<=0.0{return if !upper||k==0{1.0}else{0.0};}
    if p>=1.0{return if if upper{n>=k}else{n<=k}{1.0}else{0.0};}
    let mut log_choose=0.0;let mut sum=0.0;
    let log_p=p.ln();let log_q=(-p).ln_1p();
    for i in 0..=n{
        if (upper&&i>=k)||(!upper&&i<=k){
            sum+=(log_choose+i as f64*log_p+(n-i) as f64*log_q).exp();
        }
        if i<n{log_choose+=((n-i) as f64).ln()-((i+1) as f64).ln();}
    }
    sum.clamp(0.0,1.0)
}
// One-sided exact upper confidence bound for the probability that an
// entire order's mean agreement deteriorates, not a field-level error rate.
#[cfg(test)]
fn order_harm_upper(n:usize,harm:usize,alpha:f64)->Option<f64>{
    if n==0||harm>n||!(0.0..1.0).contains(&alpha){return None;}
    if harm==n{return Some(1.0);}
    let (mut lo,mut hi)=(0.0,1.0);
    for _ in 0..60{
        let mid=(lo+hi)/2.0;
        if binomial_tail(n,harm,mid,false)>alpha{lo=mid;}else{hi=mid;}
    }
    Some(hi)
}
#[cfg(test)]
fn order_inference(values:&[f64],alpha:f64)->Value{
    let wins=values.iter().filter(|v|**v>1e-10).count();
    let losses=values.iter().filter(|v|**v< -1e-10).count();
    let discordant=wins+losses;
    json!({"orderMeanInterval":order_delta_interval(values,alpha),
        "improvedOrders":wins,"worsenedOrders":losses,"tiedOrders":values.len()-discordant,
        "oneSidedImprovementSignP":(discordant>0).then(||binomial_tail(discordant,wins,0.5,true)),
        "oneSidedDeteriorationSignP":(discordant>0).then(||binomial_tail(discordant,losses,0.5,true)),
        "orderHarmUpper":order_harm_upper(values.len(),losses,alpha),
        "alpha":alpha,"representativeLabelsVerified":false})
}
#[cfg(test)]
impl ModelPairCounts{
    fn observe(&mut self,old:&str,actual:&str,a:Option<&str>,b:Option<&str>){
        self.eligible+=1;
        self.baseline_covered+=u64::from(a.is_some());self.candidate_covered+=u64::from(b.is_some());
        self.fallback_baseline_agrees+=u64::from(a.unwrap_or(old)==actual);
        self.fallback_candidate_agrees+=u64::from(b.unwrap_or(old)==actual);
        if let (Some(a),Some(b))=(a,b){
            self.paired+=1;
            match (a==actual,b==actual){
                (true,true)=>self.both_agree+=1,(true,false)=>self.baseline_only+=1,
                (false,true)=>self.candidate_only+=1,(false,false)=>self.both_disagree+=1,
            }
        }
    }
    fn merge_order(&mut self,o:Self){
        if o.eligible==0{return;}
        self.orders+=1;self.eligible+=o.eligible;self.baseline_covered+=o.baseline_covered;
        self.candidate_covered+=o.candidate_covered;self.paired+=o.paired;
        self.both_agree+=o.both_agree;self.baseline_only+=o.baseline_only;
        self.candidate_only+=o.candidate_only;self.both_disagree+=o.both_disagree;
        self.fallback_baseline_agrees+=o.fallback_baseline_agrees;
        self.fallback_candidate_agrees+=o.fallback_candidate_agrees;
        self.order_deltas.push((o.fallback_candidate_agrees as f64-o.fallback_baseline_agrees as f64)/o.eligible as f64);
        if o.paired>0{
            self.paired_order_deltas.push((o.candidate_only as f64-o.baseline_only as f64)/o.paired as f64);
            self.paired_orders+=1;
            self.macro_baseline+=(o.both_agree+o.baseline_only) as f64/o.paired as f64;
            self.macro_candidate+=(o.both_agree+o.candidate_only) as f64/o.paired as f64;}
    }
    fn wire(&self)->Value{
        let div=|v:f64,n:u64|(n>0).then(||v/n as f64);
        json!({"eligibleObservations":self.eligible,"baselineCovered":self.baseline_covered,
            "candidateCovered":self.candidate_covered,"pairedObservations":self.paired,
            "pairedCoverage":div(self.paired as f64,self.eligible),
            "bothAgree":self.both_agree,"baselineOnlyAgrees":self.baseline_only,
            "candidateOnlyAgrees":self.candidate_only,"bothDisagree":self.both_disagree,
            "baselineAgreement":div((self.both_agree+self.baseline_only) as f64,self.paired),
            "candidateAgreement":div((self.both_agree+self.candidate_only) as f64,self.paired),
            "pairedDelta":div(self.candidate_only as f64-self.baseline_only as f64,self.paired),
            "fallbackBaselineAgreement":div(self.fallback_baseline_agrees as f64,self.eligible),
            "fallbackCandidateAgreement":div(self.fallback_candidate_agrees as f64,self.eligible),
            "independentOrders":self.orders,"pairedOrders":self.paired_orders,
            "orderMacroBaselineAgreement":div(self.macro_baseline,self.paired_orders),
            "orderMacroCandidateAgreement":div(self.macro_candidate,self.paired_orders)})
    }
    fn wire_with_inference(&self,alpha:f64)->Value{
        let mut v=self.wire();
        v["fallbackOrderInference"]=order_inference(&self.order_deltas,alpha);
        v["pairedOrderInference"]=order_inference(&self.paired_order_deltas,alpha);
        v
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn calibration_and_blending_preserve_valid_probability_mass(){
        let p=vec![0.7,0.2,0.1];
        for t in SHADOW_TEMPERATURES{
            for s in SHADOW_SMOOTHING{
                assert!(valid_distribution(&shadow_transform(&p,t,s),3));
            }
        }
        let mut fit=ShadowFit::default();
        for _ in 0..MIN_CALIBRATION_ORDERS{
            fit.add_order(&[ShadowCalibrationSample{distribution:p.clone(),actual:0}]);
        }
        let (t,s)=fit.parameters().unwrap();
        assert!(multiclass_brier(&shadow_transform(&p,t,s),0)<=multiclass_brier(&p,0)+1e-10);
        let b=vec![0.1,0.8,0.1];
        for i in 0..=10{assert!(valid_distribution(&blend_distribution(&p,&b,i as f64/10.0),3));}
    }
    #[test]
    fn blend_grid_can_reverse_baseline_and_prefers_baseline_on_tie(){
        let mut f=BlendFit::default();
        for _ in 0..MIN_BLEND_ORDERS{f.add_order(&[BlendSample{legacy:vec![0.7,0.3],
            shadow:vec![0.7,0.3],actual:0}]);}
        assert_eq!(f.weight(),Some(0.0));
        let mut f=BlendFit::default();
        for _ in 0..MIN_BLEND_ORDERS{f.add_order(&[BlendSample{legacy:vec![0.9,0.1],
            shadow:vec![0.1,0.9],actual:1}]);}
        assert_eq!(f.weight(),Some(1.0));
        assert!(blend_distribution(&[0.9,0.1],&[0.1,0.9],1.0)[1]>0.5);
    }
    #[test]
    fn paired_metrics_do_not_drop_uncovered_observations(){
        let mut report=ModelPairCounts::default();
        let mut first=ModelPairCounts::default();
        first.observe("name","product",Some("name"),Some("product"));
        first.observe("name","name",Some("name"),None);
        report.merge_order(first);
        let r=report.wire_with_inference(governance_alpha(1));
        assert_eq!(r["eligibleObservations"],2);
        assert_eq!(r["pairedObservations"],1);
        assert_eq!(r["fallbackBaselineAgreement"],0.5);
        assert_eq!(r["fallbackCandidateAgreement"],1.0);
        assert_eq!(governance_verdict(&json!({}),governance_alpha(1)),"insufficient");
    }
    #[test]
    fn removed_independent_evaluator_has_no_dispatch_or_capture(){
        for op in ["evaluate_learning_distributions","evaluate_learning_governance"]{
            assert!(super::super::execute(op,json!({})).unwrap_err().contains("unknown recognition operation"));
        }
        let state=json!({"products":[],"aliases":[],"clients":[]});
        let raw="수취인: 김가상";
        let original=super::super::execute("analyze_order",json!({"raw":raw,"state":state})).unwrap();
        let after=super::super::execute("analyze_order",json!({"raw":raw,"state":state,
            "includeLearningEvaluation":true})).unwrap();
        assert_eq!(original,after);
        assert!(after.get("learningBaseEvaluation").is_none());
    }
}
