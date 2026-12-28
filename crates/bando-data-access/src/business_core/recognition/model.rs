use super::weights::{Profile,BASELINE};
use super::category_evidence::CategoryEvidence;
use super::catalog_membership::active_catalog_record as registered;
use regex::{Regex, RegexBuilder};
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};

#[derive(Clone, Debug)]
pub(crate) struct Decision {
    pub(crate) product_id: Option<String>,
    pub(crate) variant_id: Option<String>,
    pub(crate) name: String,
    pub(crate) color: String,
    color_conflict: bool,
    alias_registration_warning: Option<String>,
    review_conflict: Option<Value>,
    pub(crate) kind: String,
    pub(crate) term: String,
    pub(crate) reason: Option<String>,
    pub(crate) candidates: Vec<Value>,
    pub(crate) alias_id: Option<String>,
    pub(crate) span: Option<(usize, usize)>,
    trace: Option<Vec<Value>>,
    pub(super) relation_candidates: Vec<ProductRelationCandidate>,
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub(super) struct ProductRelationCandidate{
    pub(super) product_id:String,
    pub(super) variant_id:Option<String>,
    pub(super) span:(usize,usize),
    pub(super) configuration:Arc<[(usize,usize)]>,
    pub(super) relation_status:IdentityRelationStatus,
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(super) enum IdentityRelationStatus{
    IndependentLiteral,
    IndependentAlias,
    IndependentSemantic,
    Competing,
    ExcludedByIndependentIdentity,
}
impl IdentityRelationStatus{
    pub(super) fn participates(self)->bool{
        self!=Self::ExcludedByIndependentIdentity
    }
    pub(super) fn label(self)->&'static str{
        match self{
            Self::IndependentLiteral=>"independentLiteral",
            Self::IndependentAlias=>"independentAlias",
            Self::IndependentSemantic=>"independentSemantic",
            Self::Competing=>"competing",
            Self::ExcludedByIndependentIdentity=>"excludedByIndependentIdentity",
        }
    }
}

fn str_field<'a>(v: &'a Value, name: &str) -> &'a str {
    v.get(name).and_then(Value::as_str).unwrap_or("")
}
pub(crate) fn products(state: &Value) -> Vec<&Value> {
    state.get("products").and_then(Value::as_array)
        .map(|v| v.iter().filter(|p| registered(p)).collect()).unwrap_or_default()
}
fn variants(p: &Value) -> Vec<&Value> {
    p.get("variants").and_then(Value::as_array)
        .map(|xs| xs.iter().collect()).unwrap_or_default()
}
// The same registered-sale-unit constraint governs the identity
// evaluator and final item projection. Multiple or configurable variants
// must not acquire a first-array-entry default.
pub(super) fn single_sale_variant<'a>(p:&'a Value,color:Option<&str>)->Option<&'a Value>{
    let variants=p.get("variants").and_then(Value::as_array)?;
    let [v]=variants.as_slice()else{return None;};
    if p.get("requiresOption").and_then(Value::as_bool)==Some(true){return None;}
    color.is_none_or(|c|norm_color(str_field(v,"color"))==c).then_some(v)
}
fn lead(p: &Value) -> &str { str_field(p, "name").split('/').next().unwrap_or("").trim() }
fn score_stand(p: &Value) -> bool {
    let c = str_field(p, "category").trim();
    c == "보면대" || c.starts_with("보면대 >")
}
fn score_model(p: &Value) -> Option<(String, bool, String)> {
    if !score_stand(p) { return None; }
    static SCORE_MODEL:OnceLock<Regex>=OnceLock::new();
    let re=SCORE_MODEL.get_or_init(||Regex::new(r"(?i)^(?:BD[\s-]*)?(\d{3})(-1)?\s*(BR|G|W)?$")
        .expect("registered music stand code"));
    let cap = re.captures(lead(p))?;
    Some((cap[1].to_owned(), cap.get(2).is_some(),
        cap.get(3).map(|m| m.as_str().to_uppercase()).unwrap_or_default()))
}
fn verified_bases(ps: &[&Value]) -> HashSet<String> {
    let mut with_holes = HashSet::new();
    let mut without = HashSet::new();
    for p in ps {
        if let Some((base, no_holes, _)) = score_model(p) {
            let name = str_field(p, "name").replace(' ', "");
            if no_holes && (name.contains("비타공상판") || name.contains("무타공상판")) {
                without.insert(base);
            } else if !no_holes && name.contains("/타공상판") {
                with_holes.insert(base);
            }
        }
    }
    with_holes.intersection(&without).cloned().collect()
}
fn top(p: &Value, verified: &HashSet<String>) -> Option<&'static str> {
    let (base, minus, _) = score_model(p)?;
    if minus { return Some("UNPERFORATED"); }
    let name = str_field(p, "name").replace(' ', "");
    if name.contains("/타공상판") || verified.contains(&base) {
        Some("PERFORATED")
    } else { None }
}
fn dependency_span(text:&str,(a,b):(usize,usize),boundary:bool)->(usize,usize){
    if !boundary{return (a,b);}
    (text[..a].char_indices().next_back().map_or(a,|(i,_)|i),
        b+text[b..].chars().next().map_or(0,char::len_utf8))
}
// Lowercasing can expand a source character. Translate a matched
// normalized interval back to the original source, including omitted
// whitespace between its endpoints.
fn normalized_dependency(text:&str,start:usize,end:usize,strip_space:bool)->(usize,usize){
    let mut offset=0;
    let mut first=None;
    let mut last=0;
    for (a,ch) in text.char_indices(){
        if strip_space&&ch.is_whitespace(){continue;}
        let len=ch.to_lowercase().map(char::len_utf8).sum::<usize>();
        if offset<end&&start<offset+len{
            first.get_or_insert(a);
            last=a+ch.len_utf8();
        }
        offset+=len;
        if offset>=end{break;}
    }
    first.map_or((0,text.len()),|a|(a,last))
}
fn no_holes(text:&str,deps:&mut Vec<(usize,usize)>)->bool {
    static NO_HOLES:OnceLock<Regex>=OnceLock::new();
    let re=NO_HOLES.get_or_init(||Regex::new(
        r"민\s*판|무\s*타공|비\s*타공|구멍\s*(?:없음|없는|안\s*뚫린)"
    ).expect("static regex"));
    let before=deps.len();
    deps.extend(re.find_iter(text).map(|m|(m.start(),m.end())));
    deps.len()!=before
}
fn with_holes(text:&str,missing:bool,deps:&mut Vec<(usize,usize)>)->bool{
    if missing{return false;}
    static WITH_HOLES:OnceLock<Regex>=OnceLock::new();
    let re=WITH_HOLES.get_or_init(||Regex::new(
        r"(?:^|[\s/,(])타\s*공|구멍\s*(?:있는|있음|뚫린)"
    ).expect("static regex"));
    let before=deps.len();
    deps.extend(re.find_iter(text).map(|m|(m.start(),m.end())));
    deps.len()!=before
}
fn is_boundary(text: &str, begin: usize, end: usize) -> bool {
    let disallow = |ch: char| ch.is_ascii_alphanumeric() || ch == '-';
    !text[..begin].chars().next_back().map_or(false, disallow)
        && !text[end..].chars().next().map_or(false, disallow)
}
// A color-code abbreviation must end at the same word/punctuation
// boundary accepted by the original TypeScript recognizer. A letter in
// "B타입"/"B 타입"/"B형"/"B Type" is an option designation, NOT Black.
// These checks apply only to model-attached color suffixes; they preserve
// standalone registered product codes and explicit color words.
fn color_suffix_boundary(text: &str, begin: usize, end: usize) -> bool {
    if !is_boundary(text, begin, end) { return false; }
    let rest=&text[end..];
    if !rest.chars().next().map_or(true,|c|
        c.is_whitespace() || ",.!*×".contains(c))
    { return false; }
    let after=rest.trim_start();
    if after.starts_with("타입") || after.starts_with('형')
        || after.get(..4).map_or(false,|part|part.eq_ignore_ascii_case("type"))
    {return false;}
    true
}
fn spell(term: &str, is_model: bool) -> String {
    let bare = if is_model {
        static BD_PREFIX:OnceLock<Regex>=OnceLock::new();
        let bd=BD_PREFIX.get_or_init(||Regex::new(r"(?i)^BD[\s-]+")
            .expect("registered code prefix"));
        bd.replace(term, "").into_owned()
    } else { term.to_owned() };
    let prefix = if is_model && bare.chars().next().map_or(false, |c| c.is_ascii_alphanumeric()) {
        r"(?:BD[\s-]*)?"
    } else { "" };
    let mut result = String::from(prefix);
    for ch in bare.chars() {
        if ch.is_whitespace() { result.push_str(r"\s*"); }
        else if ch == '/' { result.push_str(r"\s*/\s*"); }
        else { result.push_str(&regex::escape(&ch.to_string())); }
    }
    result
}
// The exact matcher remains authoritative. Only ASCII catalogue model
// codes can relax separators; keep numeric-to-numeric variant separators
// mandatory so 709-1 never becomes 7091 or consumes "709 1개".
const MODEL_DASHES:&str="-‐‑‒–—−";
fn model_separator(ch:char)->bool{
    (ch.is_whitespace()&&!matches!(ch,'\n'|'\r'|'\u{2028}'|'\u{2029}'))||MODEL_DASHES.contains(ch)
}
fn separator_code(term:&str)->Option<(String,String)>{
    const OPTIONAL:&str=r"[\p{Zs}\t]*(?:[-‐‑‒–—−][\p{Zs}\t]*)?";
    const REQUIRED:&str=r"[\p{Zs}\t]*[-‐‑‒–—−][\p{Zs}\t]*";
    let mut key=String::new();
    let mut prev=None::<char>;
    let mut separated=false;
    let mut hyphen=false;
    let mut numeric_separator=false;
    let mut pattern=format!("(?:BD{OPTIONAL})?");
    for ch in term.chars(){
        if model_separator(ch){
            if prev.is_none(){return None;}
            separated=true;
            hyphen|=MODEL_DASHES.contains(ch);
            continue;
        }
        if !ch.is_ascii_alphanumeric(){return None;}
        if let Some(previous)=prev{
            if previous.is_ascii_digit()&&ch.is_ascii_digit(){
                // A space-only numeric junction is not a recognized code
                // convention: it also describes a model followed by quantity.
                if separated&&!hyphen{return None;}
                if hyphen{pattern.push_str(REQUIRED);numeric_separator=true;}
            }else{pattern.push_str(OPTIONAL);}
        }
        key.push(ch.to_ascii_uppercase());
        pattern.push(ch);
        prev=Some(ch);separated=false;hyphen=false;
    }
    let alpha=key.bytes().filter(u8::is_ascii_alphabetic).count();
    if separated||key.len()<3||key.len()>24||(alpha==0&&!numeric_separator)||
        (alpha==key.len()&&alpha>8){return None;}
    Some((key,pattern))
}
fn separator_occurrences<'a>(text:&str,pattern:&str,cache:&'a mut TermMatches)->&'a [(usize,usize)]{
    &cache.entry(pattern.to_owned()).or_insert_with(||{
        term_regex(pattern).map_or_else(Default::default,|re|re.find_iter(text)
            .map(|m|(m.start(),m.end())).partition(|&(a,b)|is_boundary(text,a,b)
                &&!text[..a].chars().next_back().is_some_and(|c|MODEL_DASHES.contains(c))
                &&!text[b..].chars().next().is_some_and(|c|MODEL_DASHES.contains(c))))
    }).0
}
fn separator_model_matches(p:&Value,written:&str)->bool{
    model_names(p).last().and_then(|term|separator_code(term))
        .and_then(|(_,pattern)|term_regex(&pattern))
        .is_some_and(|re|re.find(written).is_some_and(|m|m.start()==0&&m.end()==written.len()))
}
// Dynamic patterns are reusable across orders, but catalog edits must not
// retain every historical spelling for the lifetime of the application.
// Limits govern retention only, never whether a pattern may be matched.
const TERM_CACHE_LIMIT:usize=16_384;
const TERM_CACHE_MAX_KEY_BYTES:usize=1024;
struct TermPatternCache{
    entries:HashMap<String,(Regex,u64)>,
    generation:u64,
    limit:usize,
}
impl TermPatternCache{
    fn new(limit:usize)->Self{
        assert!(limit>0);
        Self{entries:HashMap::new(),generation:0,limit}
    }
    fn compile(pattern:&str)->Option<Regex>{
        RegexBuilder::new(pattern).case_insensitive(true).build().ok()
    }
    fn get(&mut self,pattern:&str)->Option<Regex>{
        // Very long patterns may still match, but do not occupy the cache.
        if pattern.len()>TERM_CACHE_MAX_KEY_BYTES{return Self::compile(pattern);}
        self.generation=self.generation.wrapping_add(1);
        if let Some((regex,last_used))=self.entries.get_mut(pattern){
            *last_used=self.generation;
            return Some(regex.clone());
        }
        let compiled=Self::compile(pattern)?;
        if self.entries.len()>=self.limit{
            // Evict the least-recently-used eighth in one pass. A hit only
            // updates a counter; a full-cache miss amortizes the scan.
            let count=(self.limit/8).max(1);
            let mut ages=self.entries.values().map(|(_,age)|*age).collect::<Vec<_>>();
            let cutoff=*ages.select_nth_unstable(count-1).1;
            self.entries.retain(|_,(_,age)|*age>cutoff);
        }
        self.entries.insert(pattern.to_owned(),(compiled.clone(),self.generation));
        Some(compiled)
    }
}
fn term_regex(pattern:&str)->Option<Regex>{
    static PATTERNS:OnceLock<Mutex<TermPatternCache>>=OnceLock::new();
    let cache=PATTERNS.get_or_init(||Mutex::new(TermPatternCache::new(TERM_CACHE_LIMIT)));
    match cache.lock(){
        Ok(mut lock)=>lock.get(pattern),
        // A cache failure must not become a negative recognition result.
        Err(_)=>TermPatternCache::compile(pattern),
    }
}
pub(crate) fn find_term(text:&str,term:&str,is_model:bool)->Option<(usize,usize)>{
    if term.trim().is_empty(){return None;}
    let re=term_regex(&spell(term.trim(),is_model))?;
    let found=re.find_iter(text).find(|m|is_boundary(text,m.start(),m.end()))
        .map(|m|(m.start(),m.end()));
    found
}
// spell() can relax whitespace/slashes and an initial BD prefix, but
// every contiguous ASCII digit run remains a mandatory literal. Unicode
// case folding does not change ASCII digits. Absence proves no match;
// presence never proves identity, and the original regex/boundary checks
// still decide every possible match. Leave terms without such a run alone.
fn required_digits_present(text:&str,term:&str)->bool{
    term.split(|c:char|!c.is_ascii_digit())
        .find(|run|run.len()>=2)
        .is_none_or(|run|text.contains(run))
}
// Equivalent registered spellings share a single scan within this probe.
// Store every accepted occurrence rather than only the first match.
type TermMatches=HashMap<String,(Vec<(usize,usize)>,Vec<(usize,usize)>)>;
fn term_observations<'a>(text:&str,term:&str,is_model:bool,cache:&'a mut TermMatches)
    ->(&'a [(usize,usize)],&'a [(usize,usize)]){
    let term=term.trim();
    if term.is_empty()||!required_digits_present(text,term){return (&[],&[]);}
    let pattern=spell(term,is_model);
    let (accepted,rejected)=cache.entry(pattern.clone()).or_insert_with(||{
        term_regex(&pattern).map_or_else(Default::default,|re|
            re.find_iter(text).map(|m|(m.start(),m.end()))
                .partition(|&(a,b)|is_boundary(text,a,b)))
    });
    (accepted,rejected)
}
fn all_terms<'a>(text:&str,term:&str,is_model:bool,cache:&'a mut TermMatches)->&'a [(usize,usize)]{
    term_observations(text,term,is_model,cache).0
}
pub fn model_names(p: &Value) -> Vec<String> {
    let name = lead(p);
    if name.is_empty() { return vec![]; }
    static BD_PREFIX:OnceLock<Regex>=OnceLock::new();
    let bd=BD_PREFIX.get_or_init(||Regex::new(r"(?i)^BD[\s-]+")
        .expect("registered code prefix"));
    let bare=bd.replace(name,"");
    if bare == name { vec![name.to_owned()] }
    else { vec![name.to_owned(), bare.into_owned()] }
}
pub(crate) fn category(text:&str)->Option<&'static str>{
    category_observed(text,None)
}
fn category_observed(text:&str,mut deps:Option<&mut Vec<(usize,usize)>>)->Option<&'static str>{
    let key=text.chars().filter(|c|!c.is_whitespace()).collect::<String>().to_lowercase();
    for (category,words) in [("키보드",&["키보드스탠드","건반스탠드","키보드"][..]),
        ("마이크",&["마이크스탠드","마이크"][..]),("보면대",&["보면대","악보대"][..])]{
        let matched=words.iter().find_map(|word|key.find(word).map(|a|(a,a+word.len())));
        if let Some((a,b))=matched{
            if let Some(ref mut deps)=deps{deps.push(normalized_dependency(text,a,b,true));}
            return Some(category);
        }
    }
    None
}
fn generic(text: &str) -> bool {
    let key: String = text.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_lowercase();
    matches!(key.as_str(), "보면대" | "악보대" | "반도보면대" | "반도악보대"
        | "마이크스탠드" | "반도마이크스탠드"
        | "키보드스탠드" | "건반스탠드" | "반도키보드스탠드")
}
pub fn norm_color(source: &str) -> String {
    match source.trim().to_lowercase().as_str() {
        "black" | "블랙" | "검정" | "검정색" | "b" | "bk" => "Black",
        "white" | "화이트" | "흰색" | "w" => "White",
        "brown" | "브라운" | "br" => "Brown",
        "gray" | "grey" | "그레이" | "회색" | "g" => "Gray",
        "chrome" | "크롬" | "c" => "Chrome",
        "gold" | "골드" => "Gold",
        "rose gold" | "로즈골드" => "Rose Gold",
        "cosmo black" | "cosmoblack" | "코스모블랙" => "Cosmo Black",
        "silver" | "실버" => "Silver",
        "red" | "레드" => "Red",
        "blue" | "블루" => "Blue",
        "clear" | "클리어" => "Clear",
        "frost" | "프로스트" => "Frost",
        _ => source.trim()
    }.to_owned()
}
/// parser.ts::modelColorHint / registeredColorHint: a model-associated
/// color suffix or prefix is stronger evidence than an unqualified color word.
#[derive(Clone)]
struct ColorHint{base:String,color:String,term:String,span:(usize,usize)}
fn code_color_hints<'m>(text:&str,models:impl Iterator<Item=&'m str>,cache:&mut TermMatches)->Vec<ColorHint>{
    let mut found=Vec::new();
    static NUMBER_SUFFIX:OnceLock<Regex>=OnceLock::new();
    let number_suffix=NUMBER_SUFFIX.get_or_init(||Regex::new(concat!(
        r"(?i)(?:BD\s*)?(\d{3}(?:-\d+)?)\s*",
        r"(?:\(\s*(BK|BR|B|C|W|G|검정|블랙|크롬|화이트|그레이|브라운)\s*\)",
        r"|(BK|BR|B|C|W|G))"
    )).expect("model color suffix"));
    for c in number_suffix.captures_iter(text) {
        let Some(m)=c.get(0)else{continue;};
        if !color_suffix_boundary(text,m.start(),m.end()) {continue;}
        let Some(color)=c.get(2).or_else(||c.get(3))else{continue;};
        found.push(ColorHint{base:c[1].to_owned(),color:norm_color(color.as_str()),term:m.as_str().to_owned(),span:(m.start(),m.end())});
    }
    static NUMBER_PREFIX:OnceLock<Regex>=OnceLock::new();
    let number_prefix=NUMBER_PREFIX.get_or_init(||Regex::new(
        r"(?i)(BK|BR|B|C|W|G)\s+(?:BD\s*)?(\d{3}(?:-\d+)?)"
    ).expect("model color prefix"));
    for c in number_prefix.captures_iter(text) {
        let Some(m)=c.get(0)else{continue;};
        if is_boundary(text,m.start(),m.end()) {
            found.push(ColorHint{base:c[2].to_owned(),color:norm_color(&c[1]),term:m.as_str().to_owned(),span:(m.start(),m.end())});
        }
    }
    // The same code+color syntax also applies to alphabetic registered
    // models. The source implementation uses registered model names,
    // not unregistered fragments, as the only accepted bases.
    static COLOR_CODE:OnceLock<Regex>=OnceLock::new();
    let color_code=COLOR_CODE.get_or_init(||Regex::new(r"(?i)\s*(?:\(\s*(BK|BR|B|C|W|G)\s*\)|(BK|BR|B|C|W|G))")
        .expect("registered color suffix"));
    let mut scanned=HashSet::new();
    for model in models {
        if !scanned.insert(model){continue;}
            for &(begin,end) in all_terms(text,model,true,cache){
                if let Some(c)=color_code.captures(&text[end..]) {
                    let Some(m)=c.get(0)else{continue;};
                    if m.start()!=0 {continue;}
                    let end=end+m.end();
                    if !color_suffix_boundary(text,begin,end) {continue;}
                    let Some(color)=c.get(1).or_else(||c.get(2))else{continue;};
                    found.push(ColorHint{base:model.to_owned(),color:norm_color(color.as_str()),
                        term:text[begin..end].to_owned(),span:(begin,end)});
                }
            }
    }
    let mut seen=HashSet::new();
    found.retain(|h|seen.insert((h.base.clone(),h.color.clone(),h.span)));
    found
}
/// Learning proof uses the same attached-color candidates as recognition.
pub(super) fn audit_attached_color(text:&str,item:&Value,source:(usize,usize))->Option<(String,(usize,usize))>{
    let models=model_names(item);
    let keys=models.iter().map(|name|model_key(name)).collect::<HashSet<_>>();
    let mut hints=code_color_hints(text,models.iter().map(String::as_str),&mut TermMatches::new()).into_iter()
        .filter(|h|keys.contains(&model_key(&h.base))
            &&h.span.0<source.1&&h.span.1>source.0);
    let first=hints.next()?;
    if hints.any(|h|h.span!=first.span||h.color!=first.color){return None;}
    Some((first.color,first.span))
}
#[cfg(test)]
fn code_color_hint(text:&str,ps:&[&Value])->Option<(String,String,String)>{
    let models=ps.iter().flat_map(|p|model_names(p)).collect::<Vec<_>>();
    code_color_hints(text,models.iter().map(String::as_str),&mut TermMatches::new()).into_iter().next()
        .map(|h|(h.base,h.color,h.term))
}
pub fn written_color(text: &str) -> Option<String> {
    for word in ["rose gold","로즈골드","cosmo black","cosmoblack","코스모블랙",
        "gold","골드","black","블랙","검정","gray","grey","그레이",
        "회색","white","화이트","흰색","brown","브라운","clear",
        "클리어","frost","프로스트","silver","실버","blue",
        "블루","red","레드","pink","핑크"] {
        if find_term(text,word,false).is_some() {
            return Some(norm_color(word));
        }
    }
    None
}
pub fn model_key(source: &str) -> String {
    source.to_uppercase().chars().filter(|c|!c.is_whitespace()).collect::<String>()
        .trim_start_matches("BD").to_owned()
}
fn brand_words<'a>(state: &'a Value, bid: &str) -> Vec<&'a str> {
    if bid.is_empty(){return Vec::new();}
    state.get("brands").and_then(Value::as_array).into_iter().flatten()
        .filter(|b|str_field(b,"id")==bid)
        .flat_map(|b| {
            let mut words=vec![str_field(b,"name"),str_field(b,"korean")];
            words.extend(b.get("aliases").and_then(Value::as_array)
                .into_iter().flatten().filter_map(Value::as_str));
            words
        }).filter(|w|!w.is_empty()).collect()
}
fn brand_matches(text:&str,lower:&str,words:&[&str],deps:&mut Vec<(usize,usize)>)->bool{
    // Scope barriers must not manufacture a registered literal.
    // Contextual Unicode lowercasing (final sigma) can depend on
    // surrounding characters, so retain that source dependency.
    if words.iter().any(|w|w.contains(['#','×','■','🟥']))||text.contains('Σ'){
        deps.push((0,text.len()));
    }
    for word in words.iter().filter(|w|!w.is_empty()){
        let word=word.to_lowercase();
        if let Some(a)=lower.find(&word){
            deps.push(normalized_dependency(text,a,a+word.len(),false));
            return true;
        }
    }
    false
}
fn filter_business_candidates<'a>(
    branded:&[&Value],mut entries:Vec<Entry<'a>>
) -> Vec<Entry<'a>> {
    if !branded.is_empty() {
        entries.retain(|e|branded.iter().any(|p|str_field(p,"id")==str_field(e.p,"id")));

    }
    if entries.iter().any(|e|!variants(e.p).iter()
        .any(|v|str_field(v,"source")=="DEMO")) {
        entries.retain(|e|!variants(e.p).iter()
            .any(|v|str_field(v,"source")=="DEMO"));
    }
    entries
}
fn registered_brand_evidence<'a>(text:&str,lower:&str,state:&Value,products:&[&'a Value],
    deps:&mut Vec<(usize,usize)>)->(Vec<&'a Value>,bool){
    // A brand is one registered lexical fact, not a different judgment
    // for each product that references its ID. Keep the original
    // product order and all source dependencies.
    if !products.is_empty()&&text.contains('Σ'){deps.push((0,text.len()));}
    let ids=products.iter().map(|p|str_field(p,"brandId"))
        .filter(|id|!id.is_empty()).collect::<HashSet<_>>();
    let matching=ids.iter().copied().filter(|id|
        brand_matches(text,lower,&brand_words(state,id),deps)).collect::<HashSet<_>>();
    let branded=products.iter().copied().filter(|p|
        matching.contains(str_field(p,"brandId"))).collect::<Vec<_>>();
    // Brands already tested above cannot supply a new witness. Only
    // registrations without an evaluated product need the fallback.
    let known=!branded.is_empty()||state.get("brands").and_then(Value::as_array).map_or(false,|brands|
        brands.iter().filter(|b|!ids.contains(str_field(b,"id"))).any(|b|{
            let mut words=vec![str_field(b,"name"),str_field(b,"korean")];
            words.extend(b.get("aliases").and_then(Value::as_array)
                .into_iter().flatten().filter_map(Value::as_str));
            brand_matches(text,lower,&words,deps)
        }));
    (branded,known)
}

fn qualifiers(text: &str) -> HashSet<String> {
    qualifiers_with_model_boundaries(text,&[])
}
fn qualifiers_with_model_boundaries(text:&str,model_spans:&[(usize,usize)])->HashSet<String>{
    qualifiers_observed(text,model_spans,None)
}
fn qualifiers_observed(text:&str,model_spans:&[(usize,usize)],
    mut deps:Option<&mut Vec<(usize,usize)>>)->HashSet<String>{
    // Most historical qualifiers intentionally tolerate whitespace. Do NOT
    // concatenate whitespace for A/B type: "...LP-WA 타입B" would fabricate
    // "A타입" across the model-code boundary and select the WRONG SKU.
    let input: String = text.to_lowercase().chars().filter(|c| !c.is_whitespace()).collect();
    static QUALIFIERS:OnceLock<Regex>=OnceLock::new();
    let re=QUALIFIERS.get_or_init(||Regex::new(
        r"(?:가방|바퀴)(?:미포함|포함|미장착|장착)|민판|무타공상판|무타공|비타공상판|타공상판|\d+(?:\.\d+)?cm"
    ).expect("static regex"));
    let mut found: HashSet<String> = re.find_iter(&input).map(|m| {
        if let Some(ref mut deps)=deps{
            deps.push(normalized_dependency(text,m.start(),m.end(),true));
        }
        let t = m.as_str();
        if t == "민판" || t.starts_with("무타공") { "비타공상판".to_owned() }
        else { t.to_owned() }
    }).collect();
    // Evaluate type tokens against ORIGINAL boundaries, then normalize both
    // "A 타입" and "타입 A" to the registered name's "a타입".
    // Run opposing orders separately: in "...LP-WA 타입B", the regex
    // "A 타입" can overlap the real "타입B" while starting *inside* the
    // registered model code. A single alternation would consume that span
    // before the boundary rejection and hide the valid second candidate.
    static TYPE_EXPRESSIONS:OnceLock<[Regex;2]>=OnceLock::new();
    for type_re in TYPE_EXPRESSIONS.get_or_init(||
        [r"(?i)([ab])\s*타입",r"(?i)타입\s*[:：]?\s*([ab])"]
            .map(|expression|Regex::new(expression).expect("type expression"))) {
        for c in type_re.captures_iter(text) {
            let Some(span)=c.get(0) else {continue};
            if let Some(ref mut deps)=deps{
                deps.push(dependency_span(text,(span.start(),span.end()),true));
            }
            // Complete option tokens can begin at a registered model's end,
            // but must never consume characters belonging to that model.
            if model_spans.iter().any(|&(a,b)|a<span.end()&&span.start()<b){continue;}
            let adjacent=model_spans.iter().any(|&(_,end)|end==span.start());
            let end_ok=!text[span.end()..].chars().next()
                .is_some_and(|c|c.is_ascii_alphanumeric()||c=='-');
            if !is_boundary(text,span.start(),span.end())&&!(adjacent&&end_ok){continue;}
            if let Some(letter)=c.get(1) {
                found.insert(format!("{}타입",letter.as_str().to_ascii_lowercase()));
            }
        }
    }
    found
}
fn product_qualifiers(p:&Value,verified:&HashSet<String>)->HashSet<String>{
    let mut named=qualifiers(str_field(p,"name"));
    match top(p,verified){
        Some("PERFORATED")=>{named.insert("타공상판".into());},
        Some("UNPERFORATED")=>{named.insert("비타공상판".into());},
        _=>{}
    }
    named
}
fn configuration_compatible(p:&Value,proof:&HashSet<String>,verified:&HashSet<String>,
    color:Option<&str>)->bool{
    // The same registered sale unit must support both configuration
    // and explicit color. Never combine the options of different variants.
    if proof.is_empty(){return color_compatible(p,color);}
    let named=product_qualifiers(p,verified);
    if proof.is_subset(&named){return color_compatible(p,color);}
    variants(p).iter().any(|v|{
        if color.is_some_and(|c|norm_color(str_field(v,"color"))!=c){return false;}
        let option=qualifiers(str_field(v,"option"));
        proof.iter().all(|q|named.contains(q)||option.contains(q))
    })
}
#[cfg(test)]
fn qualifies(p:&Value,proof:&HashSet<String>,verified:&HashSet<String>)->bool{
    configuration_compatible(p,proof,verified,None)
}
fn option_score(facts:&SourceLexicalFacts,p:&Value)->usize{
    str_field(p,"name").split('/').skip(1)
        .filter(|s|!s.trim().is_empty()&&facts.descriptors.contains(s.trim())).count()
}
fn terms(p:&Value,category:&CategoryEvidence)->Vec<(String,u8,bool)>{
    let mut xs = vec![(str_field(p, "name").to_owned(), 3, false)];
    xs.extend(model_names(p).into_iter().map(|s| (s, 2, true)));
    for segment in str_field(p, "name").split('/').skip(1) {
        let s = segment.trim();
        if s.chars().any(|c| ('가'..='힣').contains(&c)) &&
            s.chars().filter(|c| !c.is_whitespace()).count() >= 4 &&
            !category.generic(s) &&
            !(category.is_legacy()&&["보면대","악보대","마이크 스탠드","키보드 스탠드","건반 스탠드"].contains(&s)) &&
            ["의자","카트","블랙","검정","화이트","실버","그레이","브라운",
                "타공 상판","비타공 상판","가방 포함","가방 미포함"].contains(&s) == false &&
            ["스탠드","트레이","홀더","마운트","발판","거치대","어댑터",
                "테이블","마그네틱","클립"].iter().any(|w| s.contains(w)) {
                xs.push((s.to_owned(), 1, false));
            }
    }
    xs.sort_by(|a,b| b.1.cmp(&a.1).then_with(|| b.0.len().cmp(&a.0.len())));
    xs
}
#[derive(Clone)]
struct Entry<'a> { p: &'a Value, priority: u8, span: (usize, usize) }
fn evidence<'a>(text:&str,p:&'a Value,terms:&[(String,u8,bool)],verified:&HashSet<String>,
    family:&mut Vec<Entry<'a>>,cache:&mut TermMatches)->Vec<Entry<'a>>{
    let mut entries=Vec::new();
    let mut seen=HashSet::new();
    for (term,priority,model) in terms{
        for &span in all_terms(text,term,*model,cache){
            if seen.insert((*priority,span)){entries.push(Entry{p,priority:*priority,span});}
        }
    }
    // The existing score-stand family fallback stays below registered
    // literal terms. Preserve its occurrences even if a literal exists.
    if let Some((base,_,_))=score_model(p){
        if verified.contains(&base)||top(p,verified)==Some("UNPERFORATED"){
            for &span in all_terms(text,&base,true,cache){
                if seen.insert((2,span)){family.push(Entry{p,priority:2,span});}
            }
        }
    }
    entries
}
// Compare the actual source evidence, not term insertion order.
// A literal model/name is an explicit identity assertion; a weaker
// description cannot silently replace an incompatible literal identity.
fn candidate_rank(text:&str,facts:&SourceLexicalFacts,e:&Entry<'_>)->(u8,usize,usize){
    (e.priority,text[e.span.0..e.span.1].chars().filter(|c|!c.is_whitespace()).count(),
        if e.priority>=2{option_score(facts,e.p)}else{0})
}
fn color_compatible(p:&Value,color:Option<&str>)->bool{
    color.is_none_or(|c|variants(p).iter().any(|v|norm_color(str_field(v,"color"))==c))
}
fn independent_literal_occurrences<'a>(text:&str,entries:&[Entry<'a>])->bool{
    let literal=entries.iter().filter(|e|e.priority>=2&&
        (e.priority==3||model_names(e.p).iter().any(|name|
            model_key(name)==model_key(&text[e.span.0..e.span.1]))
            ||separator_model_matches(e.p,&text[e.span.0..e.span.1])))
        .collect::<Vec<_>>();
    // A full model/name may contain a second model spelling; retain the
    // enclosing source interpretation, rather than manufacturing a
    // second independent item from that substring.
    let maximal=literal.iter().copied().filter(|e|!literal.iter().any(|other|
        other.span!=e.span&&other.span.0<=e.span.0&&e.span.1<=other.span.1))
        .collect::<Vec<_>>();
    maximal.iter().enumerate().any(|(i,a)|maximal[i+1..].iter().any(|b|
        str_field(a.p,"id")!=str_field(b.p,"id")&&
        (a.span.1<=b.span.0||b.span.1<=a.span.0)))
}
fn strongest_source<'a>(text:&str,facts:&SourceLexicalFacts, entries: Vec<Entry<'a>>,
    color:Option<&str>,mut compatible_for:impl FnMut(&Value,Option<&str>)->bool) -> Vec<Entry<'a>> {
    let literal=entries.iter().any(|e|e.priority>=2);
    let mut compatibility=HashMap::<&str,(bool,bool)>::new();
    for e in entries.iter().filter(|e|(e.priority>=2)==literal){
        compatibility.entry(str_field(e.p,"id")).or_insert_with(||{
            let option=compatible_for(e.p,None);
            (option,if color.is_none(){option}else{compatible_for(e.p,color)})
        });
    }
    let compatible=compatibility.values().any(|&(option,_)|option);
    let full_length=facts.full_length;
    // Evaluate explicit compatibility at the original model occurrence,
    // before ranking. A compatible color on the same written identity
    // may distinguish independent sale units; it cannot replace a
    // different, longer registered model or an independent occurrence.
    let eligible=entries.into_iter().filter(|e|(e.priority>=2)==literal
        &&(!compatible||compatibility[str_field(e.p,"id")].0)).collect::<Vec<_>>();
    let matching_spans=if color.is_some(){
        eligible.iter().filter(|e|compatibility[str_field(e.p,"id")].1).map(|e|e.span)
            .collect::<HashSet<_>>()
    }else{HashSet::new()};
    let mut score_options=HashMap::<&str,HashSet<&str>>::new();
    let ranked=eligible.into_iter().filter(|e|
        !matching_spans.contains(&e.span)||compatibility[str_field(e.p,"id")].1)
        .map(|entry|{
            score_options.entry(str_field(entry.p,"id")).or_insert_with(||{
                str_field(entry.p,"name").split('/').skip(1).map(str::trim)
                    .filter(|s|!s.is_empty()&&facts.descriptors.contains(*s)).collect()
            });
            let length=text[entry.span.0..entry.span.1].chars().filter(|c|!c.is_whitespace()).count();
            // Within one identity the descriptor score is constant.
            // Normalize written extent as before, independent of profile.
            let coverage=super::weights::ratio(length,full_length);
            (entry,coverage)
        }).collect::<Vec<_>>();
    // Score orders recommendations only. Automatic identity narrowing
    // requires strictly more specific written evidence at the same
    // occurrence, not a higher normalized score from catalog metadata.
    let explicit_literal=ranked.iter().map(|(e,_)|{
        literal&&(e.priority==3||model_names(e.p).iter().any(|name|
            model_key(name)==model_key(&text[e.span.0..e.span.1])))
    }).collect::<Vec<_>>();
    let mut representatives=HashMap::<&str,(usize,i64)>::new();
    for (i,(entry,score)) in ranked.iter().enumerate(){
        let dominated=ranked.iter().enumerate().any(|(j,(other,_))|{
            if i==j||str_field(other.p,"id")==str_field(entry.p,"id"){return false;}
            let contains=other.span.0<=entry.span.0&&entry.span.1<=other.span.1;
            // Full registered literal model/name covering a shorter
            // occurrence is independent evidence of greater specificity.
            // A longer weak description is not a stronger model identity.
            let extended=contains&&other.span!=entry.span&&explicit_literal[j];
            let a=&score_options[str_field(entry.p,"id")];
            let b=&score_options[str_field(other.p,"id")];
            let explicit_descriptors=literal&&other.span==entry.span&&
                a.is_subset(b)&&a!=b;
            extended||explicit_descriptors
        });
        if dominated{continue;}
        let id=str_field(entry.p,"id");
        let replace=representatives.get(id).is_none_or(|&(j,best)|
            *score>best||*score==best&&entry.span<ranked[j].0.span);
        if replace{representatives.insert(id,(i,*score));}
    }
    let mut indices=representatives.into_values().map(|(i,_)|i).collect::<Vec<_>>();
    indices.sort_by(|&a,&b|ranked[a].0.span.cmp(&ranked[b].0.span)
        .then_with(||str_field(ranked[a].0.p,"id").cmp(str_field(ranked[b].0.p,"id"))));
    indices.into_iter().map(|i|ranked[i].0.clone()).collect()
}
// Recommendation ordering is downstream of independent source proof.
fn rank_entries(text:&str,facts:&SourceLexicalFacts,entries:&mut [Entry<'_>],profile:Profile){
    let full_length=facts.full_length;
    entries.sort_by_cached_key(|e|{
        let length=text[e.span.0..e.span.1].chars().filter(|c|!c.is_whitespace()).count();
        let count=str_field(e.p,"name").split('/').skip(1).filter(|s|!s.trim().is_empty()).count();
        let score=profile.sku(length,if e.priority>=2{option_score(facts,e.p)}else{0},full_length,count);
        (std::cmp::Reverse(score),e.span,str_field(e.p,"id").to_owned())
    });
}
#[cfg(test)]
fn strongest<'a>(text:&str,entries:Vec<Entry<'a>>,profile:Profile,color:Option<&str>,
    compatible_for:impl FnMut(&Value,Option<&str>)->bool)->Vec<Entry<'a>>{
    let facts=SourceLexicalFacts::collect(text,entries.iter().map(|e|e.p),&mut TermMatches::new(),
        &CategoryEvidence::new(&json!({})));
    let mut entries=strongest_source(text,&facts,entries,color,compatible_for);
    rank_entries(text,&facts,&mut entries,profile);
    entries
}
fn numeric_family_reference<'a>(text:&'a str,deps:&mut Vec<(usize,usize)>)->Option<(&'a str,(usize,usize))>{
    static NUMERIC:OnceLock<Regex>=OnceLock::new();
    // The same candidate scan supplies the original right-boundary
    // decision and the dependency of candidates preceding that match.
    // A rejected right boundary can become valid under restriction.
    let numeric=NUMERIC.get_or_init(||Regex::new(
        r"(?i)(?:BD[\s-]*)?(\d{3})(\b|$)?").expect("numeric model token"));
    let mut start=0;
    while let Some(captures)=numeric.captures_at(text,start){
        let whole=captures.get(0)?;
        let span=(whole.start(),whole.end());
        deps.push(dependency_span(text,span,true));
        if captures.get(2).is_some(){
            let base=captures.get(1)?.as_str();
            // Preserve the original first right-boundary match even
            // when its additional left/right ASCII check rejects it.
            return is_boundary(text,span.0,span.1).then_some((base,span));
        }
        // A rejected token must not consume a later overlapping
        // original match (e.g. a long Unicode digit sequence).
        start=span.0+text[span.0..].chars().next()?.len_utf8();
    }
    None
}
fn name_entries<'a>(text:&str,facts:&SourceLexicalFacts,mut entries: Vec<Entry<'a>>,
    verified: &HashSet<String>,written:&Option<String>,color_conflict:bool) -> Vec<Entry<'a>> {
    if facts.holes_missing {
        entries.retain(|e| top(e.p, verified) != Some("PERFORATED"));
    } else if facts.holes_present {
        entries.retain(|e| top(e.p, verified) != Some("UNPERFORATED"));
    }
    if let Some((base,(start,end)))=facts.numeric.as_ref().map(|(base,span)|(base.as_str(),*span)){
            if verified.contains(base) {
                // Family defaults refine a bare numeric reference only.
                // A longer, independently registered model at the same
                // occurrence is literal identity evidence, not a default
                // family choice. Keep the normal candidate competition.
                let has_extended_model=entries.iter().any(|e|
                    e.priority>=2&&e.span.0<=start&&e.span.1>end&&
                    (model_names(e.p).iter().any(|name|
                        model_key(name)==model_key(&text[e.span.0..e.span.1]))
                        ||separator_model_matches(e.p,&text[e.span.0..e.span.1])));
                if has_extended_model{
                    return entries;
                }
                let desired = if facts.holes_missing { "UNPERFORATED" } else { "PERFORATED" };
                let family: Vec<_> = entries.iter()
                    .filter(|e| score_model(e.p).map_or(false, |(b,_,_)| b == base)
                        && top(e.p, verified) == Some(desired))
                    .cloned().collect();
                if !family.is_empty() {
                    let selected = if let Some(color) = written {
                        family.into_iter().filter(|e| variants(e.p).iter().any(|v|
                            norm_color(str_field(v, "color")) == *color) ||
                            norm_color(str_field(e.p, "name")) == *color).collect()
                    } else if color_conflict {
                        family
                    } else {
                        let defaults: Vec<_> = family.iter().filter(|e|
                            score_model(e.p).map_or(false, |(_,_,suffix)| suffix.is_empty()))
                            .cloned().collect();
                        if defaults.is_empty() { family } else { defaults }
                    };
                    return selected;
                }
            }
    }
    entries
}
#[derive(Clone)]
struct AliasEntry<'a>{
    alias:&'a Value,
    product:&'a Value,
    spans:Vec<(usize,usize)>,
}
fn alias_entries<'a>(text:&str,state:&'a Value,client_id:&str,by_id:&HashMap<&str,&'a Value>,
    cache:&mut TermMatches,category:&CategoryEvidence)->Vec<AliasEntry<'a>>{
    let mut aliases=Vec::new();
    for a in state.get("aliases").and_then(Value::as_array).into_iter().flatten(){
        let scope=a.get("clientId").and_then(Value::as_str);
        let alias_text=str_field(a,"text");
        if !(scope.is_none()||scope==Some(client_id))||category.generic(alias_text)||
            (category.is_legacy()&&generic(alias_text)){continue;}
        let spans=all_terms(text,str_field(a,"text"),true,cache);
        if spans.is_empty(){continue;}
        if let Some(p)=by_id.get(str_field(a,"productId")){
            aliases.push(AliasEntry{alias:a,product:*p,spans:spans.to_vec()});
        }
    }
    aliases.sort_by(|a,b|b.alias.get("clientId").and_then(Value::as_str).is_some()
        .cmp(&a.alias.get("clientId").and_then(Value::as_str).is_some())
        .then_with(||str_field(b.alias,"text").len().cmp(&str_field(a.alias,"text").len())));
    aliases
}
// Vocabulary-level normalization, not a learned guess. An unambiguous
// conductor's score stand is described as "지휘용 악보 스탠드" in customer
// orders even when the catalog uses "지휘자 보면대". Do not override explicit
// model codes, registered names, or dealer aliases. More than one active
// conductor SKU must remain an unresolved choice.
fn semantic_competing_code(text:&str,deps:&mut Vec<(usize,usize)>)->bool{
    const TOKEN:&str=r"(?i)(?:^|[\s(/])(?:BD\s*[- ]*)?(?:[A-Z]{1,7}[- ]?\d+|\d{3}(?:-\d+)?)";
    static COMPETING_CODE:OnceLock<Regex>=OnceLock::new();
    // Prefer the complete original token at each position. The
    // alternative records a boundary-sensitive candidate only when
    // that same token is not yet accepted. This is one producer.
    let re=COMPETING_CODE.get_or_init(||Regex::new(
        &format!("(?P<valid>{TOKEN}(?:\\b|\\s|$))|{TOKEN}"))
        .expect("independent model token"));
    let before=deps.len();
    let mut start=0;
    while let Some(captures)=re.captures_at(text,start){
        let Some(whole)=captures.get(0)else{break;};
        let span=(whole.start(),whole.end());
        let dependency=dependency_span(text,span,true);
        if captures.name("valid").is_some(){
            // This one surviving witness is sufficient for the
            // boolean veto. Later unrelated candidates cannot change it.
            deps.truncate(before);
            deps.push(dependency);
            return true;
        }
        deps.push(dependency);
        let Some(ch)=text[span.0..].chars().next()else{break;};
        start=span.0+ch.len_utf8();
    }
    false
}
fn conductor_semantic_entries<'a>(text:&str,ps:&[&'a Value],deps:&mut Vec<(usize,usize)>)->(Vec<Entry<'a>>,bool){
    static PHRASE:OnceLock<Regex>=OnceLock::new();
    let phrase=PHRASE.get_or_init(||Regex::new(
        r"지휘(?:자)?\s*용?\s*(?:악보\s*스탠드|보면대|악보대|뮤직\s*스탠드)"
    ).expect("conductor role with score stand"));
    let spans=phrase.find_iter(text).map(|m|(m.start(),m.end())).collect::<Vec<_>>();
    if spans.is_empty(){return (vec![],false);}
    // A separate model token is stronger evidence, even when it is not
    // registered in this catalog. Never silently reinterpret its model.
    let allowed=!semantic_competing_code(text,deps);
    let entries=ps.iter().copied()
        .filter(|p| str_field(p,"category").contains("보면대")
            && str_field(p,"name").contains("지휘자")
            && str_field(p,"name").contains("보면대"))
        .flat_map(|p|spans.iter().map(move |&span|Entry{p,priority:1,span})).collect();
    (entries,allowed)
}
// Source facts used by identity and recommendation belong to the
// existing lexical hypothesis pool. Descriptor matching shares the
// collection's term scan; context changes use this same producer.
#[derive(Clone,PartialEq,Eq)]
struct SourceLexicalFacts{
    full_length:usize,
    holes_missing:bool,
    holes_present:bool,
    category:Option<&'static str>,
    category_ids:HashSet<String>,
    numeric:Option<(String,(usize,usize))>,
    bando:bool,
    descriptors:HashSet<String>,
    // Original lexical matches, rejected boundary candidates, and
    // context on which the source judgments depend. A restriction
    // outside these dependencies cannot change the collected facts.
    dependencies:Vec<(usize,usize)>,
}
impl SourceLexicalFacts{
    fn collect<'a>(text:&str,products:impl Iterator<Item=&'a Value>,matches:&mut TermMatches,
        category_index:&CategoryEvidence)->Self{
        #[cfg(test)]
        LEXICAL_EVALUATIONS.with(|n|n.set(n.get()+1));
        let mut dependencies=Vec::new();
        let holes_missing=no_holes(text,&mut dependencies);
        let mut terms=HashSet::new();
        for p in products{
            terms.extend(str_field(p,"name").split('/').skip(1).map(str::trim).filter(|s|!s.is_empty()));
        }
        let descriptors=terms.into_iter().filter(|term|{
            if term.contains(['#','×','■','🟥']){dependencies.push((0,text.len()));}
            let (accepted,rejected)=term_observations(text,term,false,matches);
            dependencies.extend(accepted.iter().chain(rejected).map(|&span|dependency_span(text,span,true)));
            !accepted.is_empty()
        }).map(str::to_owned).collect();
        let holes_present=with_holes(text,holes_missing,&mut dependencies);
        let category_ids=category_index.matching_observed(text,|a,b|
            dependencies.push(normalized_dependency(text,a,b,true)));
        // Legacy inputs without structured categories retain the old lexical
        // fallback. The live catalog uses registered category IDs only.
        let category=if category_index.is_legacy()&&category_ids.is_empty(){
            category_observed(text,Some(&mut dependencies))
        }else{None};
        let numeric=numeric_family_reference(text,&mut dependencies).map(|(base,span)|(base.to_owned(),span));
        let bando=brand_matches(text,&text.to_lowercase(),&["반도스탠드","BANDO STAND","BANDOSTAND","반도"],&mut dependencies);
        Self{full_length:text.chars().filter(|c|!c.is_whitespace()).count(),
            holes_missing,holes_present,category,category_ids,numeric,bando,descriptors,dependencies}
    }
}
// The five candidate families are collected before any identity is
// selected. The evaluator cannot create a new catalog hypothesis.
// The common evaluator applies business constraints to source-backed candidates.
#[derive(Clone)]
pub(super) struct ProductHypotheses<'a>{
    facts:SourceLexicalFacts,
    category_index:Arc<CategoryEvidence>,
    verified:Arc<HashSet<String>>,
    names:Vec<Entry<'a>>,
    family:Vec<Entry<'a>>,
    aliases:Vec<AliasEntry<'a>>,
    lead_spans:HashMap<&'a str,(usize,usize)>,
    color_hints:Vec<ColorHint>,
    color_codes:Vec<Entry<'a>>,
    semantic:Vec<Entry<'a>>,
    semantic_allowed:bool,
    lexical:Vec<(&'static str,(usize,usize))>,
    written:Vec<(String,(usize,usize))>,
    proof:HashSet<String>,
    registered_model:bool,
    model_spans:Vec<(usize,usize)>,
    context:Option<String>,
    configuration_occurrences:HashMap<(&'a str,&'a str),Arc<[(usize,usize)]>>,
    role_spans:OnceLock<Arc<(Vec<(usize,usize)>,Vec<(usize,usize)>)>>,
    source_identity:OnceLock<Arc<SourceIdentityEvaluation<'a>>>,
    branded:Vec<&'a Value>,
    known_brand:bool,
}
// A complete lexical product prefix supports a record boundary, not
// an SKU decision. All collected identity families can supply the same
// source-boundary evidence; aliases/options may still conflict later.
pub(super) fn isolated_model_prefix(text:&str,quantity_start:usize,pool:&ProductHypotheses<'_>)->bool{
    let spans=pool.names.iter().filter(|e|e.priority>=2).map(|e|e.span)
        .chain(pool.family.iter().map(|e|e.span))
        .chain(pool.aliases.iter().flat_map(|a|a.spans.iter().copied()))
        .chain(pool.color_codes.iter().map(|e|e.span))
        .chain(pool.semantic.iter().filter(|_|pool.semantic_allowed).map(|e|e.span));
    spans.filter(|&(start,end)|start==0&&end>start&&end<=quantity_start)
        .any(|(_,end)|text.get(end..quantity_start).is_some_and(|tail|
            tail.chars().all(|c|c.is_whitespace()||c=='/')))
}
pub(super) struct Catalog<'a>{
    pub(super) category:Arc<CategoryEvidence>,
    ps:Vec<&'a Value>,
    verified:Arc<HashSet<String>>,
    terms:Vec<Vec<(String,u8,bool)>>,
    separator_codes:Vec<Option<(String,String)>>,
    model_index:HashMap<String,Vec<&'a Value>>,
    by_id:HashMap<&'a str,&'a Value>,
    configuration_terms:HashMap<*const Value,Vec<(&'a str,&'a str)>>,
}
impl<'a> Catalog<'a>{
    pub(super) fn new(state:&'a Value)->Self{
        Self::with_membership(state, |_| true)
    }
    fn with_membership(state:&'a Value,include:impl Fn(&Value)->bool)->Self{
        let ps=products(state).into_iter().filter(|p|include(p)).collect::<Vec<_>>();
        let category=Arc::new(CategoryEvidence::with_membership(state,&include));
        let verified=Arc::new(verified_bases(&ps));
        let terms=ps.iter().map(|p|terms(p,&category)).collect::<Vec<_>>();
        let separator_codes=ps.iter().map(|p|model_names(p).last().and_then(|term|
            separator_code(term))).collect();
        let mut model_index=HashMap::<String,Vec<&Value>>::new();
        let mut by_id=HashMap::new();
        for (&p,terms) in ps.iter().zip(&terms){
            by_id.entry(str_field(p,"id")).or_insert(p);
            let mut seen=HashSet::new();
            for name in registered_terms(terms){
                let key=model_key(name);
                if seen.insert(key.clone()){model_index.entry(key).or_default().push(p);}
            }
        }
        let configuration_terms=ps.iter().copied().filter_map(|p|{
            if str_field(p,"sellingUnit")!="2개 구성"{return None;}
            let terms=variants(p).into_iter().filter_map(|v|{
                let option=str_field(v,"option").trim();
                let counts=super::quantity::extract(option);
                (!counts.is_empty()&&!counts.iter().any(|q|q.start==0&&q.end==option.len()))
                    .then_some((str_field(v,"id"),option))
            }).collect::<Vec<_>>();
            (!terms.is_empty()).then_some((p as *const Value,terms))
        }).collect();
        Self{category,ps,verified,terms,separator_codes,model_index,by_id,configuration_terms}
    }
    fn models(&self)->impl Iterator<Item=&str>{
        self.terms.iter().flat_map(|terms|registered_terms(terms))
    }
}
// Registered terms already include the original model spelling followed by
// its shorter BD-stripped spelling, if any. The stable priority/length sort
// in terms() preserves that order. Do not keep a second owned model list.
fn registered_terms(terms:&[(String,u8,bool)])->impl Iterator<Item=&str>{
    terms.iter().filter(|(_,_,model)|*model).map(|(name,_,_)|name.as_str())
}
pub(super) fn collect<'a>(text:&str,state:&'a Value,client_id:&str)->ProductHypotheses<'a>{
    collect_prepared(text,state,client_id,&Catalog::new(state))
}
pub(super) fn collect_prepared<'a>(text:&str,state:&'a Value,client_id:&str,catalog:&Catalog<'a>)->ProductHypotheses<'a>{
    let ps=&catalog.ps;
    let verified=Arc::clone(&catalog.verified);
    let mut cache=TermMatches::new();
    let mut family=Vec::new();
    let mut names=ps.iter().zip(&catalog.terms).flat_map(|(&p,terms)|
        evidence(text,p,terms,&verified,&mut family,&mut cache)).collect::<Vec<_>>();
    let exact_spans=names.iter().filter(|e|e.priority>=2).map(|e|e.span).collect::<HashSet<_>>();
    let compact=text.chars().filter(|&ch|!model_separator(ch))
        .map(|ch|ch.to_ascii_uppercase()).collect::<String>();
    let mut separator_spans=Vec::new();
    for (&p,code) in ps.iter().zip(&catalog.separator_codes){
        let Some((key,pattern))=code else{continue;};
        if !compact.contains(key){continue;}
        for &span in separator_occurrences(text,pattern,&mut cache){
            // A catalogue spelling written exactly at this occurrence
            // wins; otherwise keep all normalized candidates for review.
            if !exact_spans.contains(&span){
                names.push(Entry{p,priority:2,span});
                separator_spans.push(span);
            }
        }
    }
    let aliases=alias_entries(text,state,client_id,&catalog.by_id,&mut cache,&catalog.category);
    let lead_spans=ps.iter().filter_map(|p|
        all_terms(text,lead(p),true,&mut cache).first().copied()
            .map(|span|(str_field(p,"id"),span))).collect();
    let color_hints=code_color_hints(text,catalog.models(),&mut cache);
    let color_codes=color_hints.iter().flat_map(|h|
        catalog.model_index.get(&model_key(&h.base)).into_iter().flatten().copied()
        .map(move |p|Entry{p,priority:2,span:h.span})).collect::<Vec<_>>();
    let mut dependencies=Vec::new();
    let (semantic,semantic_allowed)=conductor_semantic_entries(text,ps,&mut dependencies);
    let mut lexical=Vec::new();
    static OPTIONS:OnceLock<Regex>=OnceLock::new();
    let options=OPTIONS.get_or_init(||Regex::new(r"(?i)(?:가방|바퀴)\s*(?:미포함|포함|미장착|장착)|민판|무타공\s*상판|무타공|비타공\s*상판|타공\s*상판|\d+(?:\.\d+)?\s*cm|[ab]\s*타입|타입\s*[:：]?\s*[ab]").expect("option spans"));
    lexical.extend(options.find_iter(text).filter(|m|is_boundary(text,m.start(),m.end()))
        .map(|m|("option",(m.start(),m.end()))));
    let mut written=Vec::new();
    for word in ["rose gold","로즈골드","cosmo black","cosmoblack","코스모블랙","gold","골드","black","블랙","검정","gray","grey","그레이","회색","white","화이트","흰색","brown","브라운","clear","클리어","frost","프로스트","silver","실버","blue","블루","red","레드","pink","핑크"]{
        let spans=all_terms(text,word,false,&mut cache);
        if !spans.is_empty(){
            let color=norm_color(word);
            written.extend(spans.iter().map(|&span|(color.clone(),span)));
        }
        lexical.extend(spans.iter().map(|&span|("color_word",span)));
    }
    let model_spans=catalog.models().flat_map(|name|
        all_terms(text,name,true,&mut cache).to_vec()).chain(separator_spans).collect::<Vec<_>>();
    let registered_model=!model_spans.is_empty();
    let proof=qualifiers_observed(text,&model_spans,Some(&mut dependencies));
    let lower=text.to_lowercase();
    let (branded,known_brand)=registered_brand_evidence(text,&lower,state,ps,&mut dependencies);
    let mut configuration_occurrences=HashMap::new();
    let mut seen=HashSet::new();
    for p in names.iter().chain(&family).chain(&color_codes).chain(&semantic).map(|e|e.p)
        .chain(aliases.iter().map(|a|a.product)){
        let id=str_field(p,"id");
        if !seen.insert(id)||str_field(p,"sellingUnit")!="2개 구성"{continue;}
        if let Some(terms)=catalog.configuration_terms.get(&(p as *const Value)){
            for &(variant,option) in terms{
                let mut spans=all_terms(text,option,false,&mut cache).to_vec();
                spans.sort_unstable();spans.dedup();
                if !spans.is_empty(){
                    configuration_occurrences.insert((id,variant),Arc::from(spans));
                }
            }
        }
    }
    let mut facts=SourceLexicalFacts::collect(text,names.iter().chain(&family).chain(&color_codes)
        .chain(&semantic).map(|e|e.p).chain(aliases.iter().map(|a|a.product))
        .chain(branded.iter().copied()),&mut cache,&catalog.category);
    facts.dependencies.extend(dependencies);
    facts.dependencies.sort_unstable();
    facts.dependencies.dedup();
    ProductHypotheses{facts,category_index:Arc::clone(&catalog.category),verified,names,family,aliases,lead_spans,color_hints,color_codes,semantic,semantic_allowed,lexical,written,proof,registered_model,model_spans,context:None,configuration_occurrences,role_spans:OnceLock::new(),source_identity:OnceLock::new(),branded,known_brand}
}
impl<'a> ProductHypotheses<'a>{
    fn context_facts(&self,text:&str)->SourceLexicalFacts{
        SourceLexicalFacts::collect(text,self.names.iter().chain(&self.family).chain(&self.color_codes)
            .chain(&self.semantic).map(|e|e.p).chain(self.aliases.iter().map(|a|a.product))
            .chain(self.branded.iter().copied()),&mut TermMatches::new(),&self.category_index)
    }
}
// Borrow every currently discovered positioned identity. The document
// supplies its absolute source offset; no regex or SKU evaluation here.
pub(super) fn visit_occurrences<'s>(pool:&ProductHypotheses<'s>,
    mut visit:impl FnMut(&'static str,&'s str,Option<&'s str>,(usize,usize))){
    for (kind,entries) in [("registered",&pool.names),("family",&pool.family),("color",&pool.color_codes),
        ("semantic",&pool.semantic)]{
        for e in entries{
            visit(kind,str_field(e.p,"id"),None,e.span);
        }
    }
    for a in &pool.aliases{
        for &span in &a.spans{
            visit("alias",str_field(a.product,"id"),Some(str_field(a.alias,"id")),span);
        }
    }
}
pub(super) fn visit_lexical_occurrences(pool:&ProductHypotheses<'_>,mut visit:impl FnMut(&'static str,(usize,usize))){
    for &(kind,span) in &pool.lexical{visit(kind,span);}
    for h in &pool.color_hints{visit("color_hint",h.span);}
}
// Source-role constraints shared by product and quantity evaluation.
// No chosen SKU, representative rank, first variant or candidate display
// limit participates. Only actual registered source occurrences do.
// The source interpretation of a scope marker is shared by the
// ordinary relation evaluator and the immutable lexical hypothesis pool.
pub(super) fn scope_hint_covered(hint:(usize,usize),identity:(usize,usize),
    configuration:&[(usize,usize)])->bool{
    std::iter::once(identity).chain(configuration.iter().copied())
        .any(|(a,b)|a<=hint.0&&hint.1<=b)
}
pub(super) fn quantity_role_spans<'p>(_text:&str,pool:&'p ProductHypotheses<'_>)->(&'p [(usize,usize)],&'p [(usize,usize)]){
    let spans=pool.role_spans.get_or_init(||{
    let mut identities=Vec::new();
    let mut products=HashSet::<&str>::new();
    for entry in pool.names.iter().filter(|e|e.priority>=2)
        .chain(pool.family.iter()).chain(pool.color_codes.iter()){
        identities.push(entry.span);
        products.insert(str_field(entry.p,"id"));
    }
    for alias in &pool.aliases{
        identities.extend(alias.spans.iter().copied());
        products.insert(str_field(alias.product,"id"));
    }
    // A bare numeric option is not enough to classify an order number.
    // Use the existing sale-unit metadata and an actual, complete
    // configuration phrase at its own position, for every variant.
    let mut configuration=pool.configuration_occurrences.iter()
        .filter(|((id,_),_)|products.contains(id))
        .flat_map(|(_,spans)|spans.iter().copied()).collect::<Vec<_>>();
    identities.sort_unstable();identities.dedup();
    configuration.sort_unstable();configuration.dedup();
    Arc::new((identities,configuration))
    });
    (&spans.0,&spans.1)
}
// Retain the identity of the product that supplies a configuration
// phrase. A union of unrelated models and options is not evidence
// for a particular neighbouring record.
// Preserve the identity source and its catalog ownership for every
// complete configuration fragment. Registration is not an order decision.
pub(super) fn configuration_connections(pool:&ProductHypotheses<'_>,
    identity:(usize,usize),configuration:(usize,usize))->Vec<(String,(usize,usize))>{
    let contains=|outer:(usize,usize),inner:(usize,usize)|
        outer.0<=inner.0&&inner.1<=outer.1;
    let mut result=Vec::new();
    let mut visit=|id:&str,span:(usize,usize)|{
        if contains(identity,span)&&pool.configuration_occurrences.iter().any(|((product,_),spans)|
            *product==id&&spans.iter().any(|&s|contains(s,configuration))){
            result.push((id.to_owned(),span));
        }
    };
    for e in pool.names.iter().filter(|e|e.priority>=2)
        .chain(pool.family.iter()).chain(pool.color_codes.iter()){
        visit(str_field(e.p,"id"),e.span);
    }
    for a in &pool.aliases{
        for &span in &a.spans{visit(str_field(a.product,"id"),span);}
    }
    result.sort_unstable();result.dedup();result
}
// This condition is formed from the collected positions, not from
// evaluated catalog identities. Its owner is one immutable text probe.
// Character barriers and full occurrence exclusions are distinct: a
// rejected whole span need not reject every character in that span.
#[derive(Clone,Debug,Default,PartialEq,Eq,PartialOrd,Ord)]
pub(super) struct SourceScopeCondition{
    product:BTreeSet<(usize,usize)>,
    configuration:BTreeSet<(usize,usize)>,
}
impl SourceScopeCondition{
    pub(super) fn permits(&self,kind:&'static str,span:(usize,usize))->bool{
        !(if kind=="configuration"{&self.configuration}else{&self.product}).contains(&span)
    }
}
fn masked_source_context(text:&str,permits:impl Fn((usize,usize))->bool)->Option<String>{
    let mut context=None::<String>;
    for (start,ch) in text.char_indices(){
        let end=start+ch.len_utf8();
        if !permits((start,end)){
            let barrier=match ch.len_utf8(){1=>"#",2=>"×",3=>"■",_=>"🟥"};
            context.get_or_insert_with(||text.to_owned()).replace_range(start..end,barrier);
        }
    }
    context
}
pub(super) fn source_scope_condition(text:&str,pool:&ProductHypotheses<'_>,
    permits_role:impl Fn(&'static str,(usize,usize))->bool)->SourceScopeCondition{
    let mut key=SourceScopeCondition::default();
    let mut visit=|span|{
        if !permits_role("product",span){key.product.insert(span);}
    };
    visit_occurrences(pool,|_,_,_,span|visit(span));
    visit_lexical_occurrences(pool,|_,span|visit(span));
    let excluded_occurrence=!key.product.is_empty();
    for (start,ch) in text.char_indices(){
        let span=(start,start+ch.len_utf8());
        if !permits_role("product",span){key.product.insert(span);}
    }
    for &span in pool.configuration_occurrences.values().flat_map(|spans|spans.iter()){
        if !permits_role("configuration",span){key.configuration.insert(span);}
    }
    // Same no-op condition as source_scope. Non-triggering metadata
    // spans matter only when a restricted pool is actually needed.
    if key==SourceScopeCondition::default(){return key;}
    let mut excluded_metadata=false;
    for &span in pool.lead_spans.values().chain(pool.model_spans.iter())
        .chain(pool.written.iter().map(|(_,span)|span)){
        if !permits_role("product",span){key.product.insert(span);excluded_metadata=true;}
    }
    // A selected count is still a separate source role. Its character
    // restriction need not create a new product input if it changes
    // none of the existing lexical inputs. Do not relax occurrence,
    // configuration, rejected or unresolved field constraints.
    // This is the existing pre-evaluation key, not a comparison of
    // evaluated candidates or a second identity/role cache.
    if !excluded_occurrence&&!excluded_metadata&&key.configuration.is_empty()&&
        key.product.iter().all(|&span|permits_role("product_context",span)&&
            text.get(span.0..span.1).is_some_and(|s|s.chars().all(|c|!c.is_whitespace()))&&
            pool.facts.dependencies.iter().all(|&(a,b)|b<=span.0||span.1<=a)){
        return SourceScopeCondition::default();
    }
    key
}
#[cfg(test)]
thread_local!{
    static SOURCE_EVALUATION_COUNTS:std::cell::Cell<(usize,usize)>=const{std::cell::Cell::new((0,0))};
    static LEXICAL_EVALUATIONS:std::cell::Cell<usize>=const{std::cell::Cell::new(0)};
}
#[cfg(test)]
pub(super) fn source_evaluation_counts()->(usize,usize){
    SOURCE_EVALUATION_COUNTS.with(|counts|counts.get())
}
#[cfg(test)]
pub(super) fn lexical_evaluations()->usize{LEXICAL_EVALUATIONS.with(|n|n.get())}
// Restrict a single common hypothesis pool by source-role conflicts
// BEFORE evaluating product identity. The original pool is immutable.
// A rejected representative cannot veto another eligible occurrence.
// Returning None means every positioned identity is in conflict, not
// a new unknown product. No rank, selected SKU or display list is used.
pub(super) fn source_scope<'a>(text:&str,pool:&ProductHypotheses<'a>,state:&Value,
    permits_role:impl Fn(&'static str,(usize,usize))->bool)->Option<Option<ProductHypotheses<'a>>>{
    let permits=|span|permits_role("product",span);
    let mut any=false;
    let mut excluded=false;
    visit_occurrences(pool,|_,_,_,span|{any=true;excluded|=!permits(span);});
    visit_lexical_occurrences(pool,|_,span|{excluded|=!permits(span);});
    // A source consumed by another field is unavailable for every
    // contextual role too, even if no registered product term overlaps
    // it. Use non-whitespace barriers of matching UTF-8 width so no
    // normalized option or brand can be fabricated across the gap.
    // This string is evaluation context only; original source offsets,
    // evidence text and user-facing values still refer to text.
    let context=masked_source_context(text,permits);
    // Configuration is a positioned lexical candidate, not a second
    // textual analysis. Test its own role against the common graph.
    excluded|=pool.configuration_occurrences.values().flat_map(|spans|spans.iter())
        .any(|&span|!permits_role("configuration",span));
    if !excluded&&context.is_none(){return Some(None);}
    #[cfg(test)]
    SOURCE_EVALUATION_COUNTS.with(|counts|{let (scope,identity)=counts.get();counts.set((scope+1,identity));});
    let mut scoped=pool.clone();
    scoped.names.retain(|e|permits(e.span));
    scoped.family.retain(|e|permits(e.span));
    scoped.color_codes.retain(|e|permits(e.span));
    scoped.semantic.retain(|e|permits(e.span));
    scoped.aliases.retain_mut(|a|{
        a.spans.retain(|&span|permits(span));
        !a.spans.is_empty()
    });
    scoped.lead_spans.retain(|_,span|permits(*span));
    scoped.color_hints.retain(|h|permits(h.span));
    scoped.written.retain(|(_,span)|permits(*span));
    scoped.lexical.retain(|(_,span)|permits(*span));
    scoped.model_spans.retain(|&span|permits(span));
    scoped.registered_model=!scoped.model_spans.is_empty();
    if let Some(ref context)=context{
        scoped.facts=pool.context_facts(context);
        let deps=&mut scoped.facts.dependencies;
        scoped.proof=qualifiers_observed(context,&scoped.model_spans,Some(deps));
        let lower=context.to_lowercase();
        (scoped.branded,scoped.known_brand)=registered_brand_evidence(context,&lower,state,&scoped.branded,deps);
        scoped.semantic_allowed=!scoped.semantic.is_empty()&&
            !semantic_competing_code(context,deps);
    }
    scoped.configuration_occurrences.retain(|_,spans|{
        if spans.iter().any(|&span|!permits_role("configuration",span)){
            *spans=spans.iter().copied().filter(|&span|permits_role("configuration",span))
                .collect::<Vec<_>>().into();
        }
        !spans.is_empty()
    });
    // This scope has a different set of eligible positions. Do not
    // reuse unions from the unscoped pool.
    scoped.role_spans=OnceLock::new();
    scoped.source_identity=OnceLock::new();
    scoped.context=context;
    if any&&scoped.names.is_empty()&&scoped.family.is_empty()&&scoped.color_codes.is_empty()&&
        scoped.semantic.is_empty()&&scoped.aliases.is_empty(){return None;}
    Some(Some(scoped))
}
pub(super) fn has_any_model_name(pool:&ProductHypotheses<'_>)->bool{pool.registered_model}
pub(super) fn has_registered_model(pool:&ProductHypotheses<'_>)->bool{
    !pool.lead_spans.is_empty()
}
fn no_space(text:&str)->String {
    text.to_lowercase().chars().filter(|c|!c.is_whitespace()).collect()
}
fn compact_code(text:&str)->String {
    // Fuzzy comparison additionally ignores punctuation, unlike exact identity.
    model_key(text).chars().filter(|c|c.is_ascii_alphanumeric()).collect()
}
fn product_codes(product:&Value,names:&[String])->Vec<String>{
    let mut raw=names.iter().map(String::as_str).collect::<Vec<_>>();
    if let Some(codes)=product.get("modelCodes").and_then(Value::as_array){
        raw.extend(codes.iter().filter_map(Value::as_str));
    }
    let code=str_field(product,"code");
    // P00000XX is a shopping-mall ID, not the manufacturer's model.
    if !code.starts_with('P') || code.len() < 8 {raw.push(code);}
    let mut seen=HashSet::new();
    raw.into_iter().filter(|s| {
        let compact=s.chars().filter(|c|c.is_ascii_alphanumeric()).collect::<String>();
        static MALL_CODE:OnceLock<Regex>=OnceLock::new();
        !MALL_CODE.get_or_init(||Regex::new(r"(?i)^P[0-9A-Z]{6,}$").unwrap()).is_match(&compact)
    }).map(compact_code)
        .filter(|s|s.len()>=2&&s.len()<=32&&seen.insert(s.clone())).collect()
}

fn product_colors(product:&Value)->HashSet<String>{
    variants(product).into_iter().filter_map(|variant|{
        let color=str_field(variant,"color");
        (!matches!(color,""|"색상 미표기"|"단일")).then(||norm_color(color))
    }).collect()
}

pub struct CatalogProduct<'a>{
    pub product:&'a Value,
    pub categories:HashSet<String>,
    pub codes:Vec<String>,
    pub colors:HashSet<String>,
    pub description:String,
}
pub struct CatalogIndex<'a>{
    state:&'a Value,
    catalog:Catalog<'a>,
    pub category:Arc<CategoryEvidence>,
    pub products:Vec<CatalogProduct<'a>>,
}
impl<'a> CatalogIndex<'a>{
    pub fn new(state:&'a Value)->Self{Self::with_membership(state, |_| true)}
    pub fn for_registered_products(state:&'a Value)->Self{
        Self::with_membership(state,super::catalog_membership::registered_product)
    }
    fn with_membership(state:&'a Value,include:impl Fn(&Value)->bool)->Self{
        let catalog=Catalog::with_membership(state,&include);
        let category=Arc::clone(&catalog.category);
        let indexed=state["products"].as_array().into_iter().flatten().filter(|p|include(p)).map(|p|{
            let names=model_names(p);
            CatalogProduct{product:p,categories:category.product_ids(p),
                codes:product_codes(p,&names),colors:product_colors(p),
                description:no_space(&format!("{} {}",str_field(p,"name"),str_field(p,"subtitle")))}
        }).collect();
        Self{state,catalog,category,products:indexed}
    }
    pub fn match_text(&self,text:&str,client_id:&str)->Value{
        decision_json(&evaluate(text,&collect_prepared(text,self.state,client_id,&self.catalog)))
    }
}

pub(crate) fn decide(text:&str,state:&Value,client_id:&str)->Decision{
    evaluate(text,&collect(text,state,client_id))
}
pub(super) fn evaluate(text:&str,hypotheses:&ProductHypotheses<'_>)->Decision{
    evaluate_with_trace(text,hypotheses,false)
}
pub(super) fn evaluate_with_trace(text:&str,hypotheses:&ProductHypotheses<'_>,trace:bool)->Decision{
    evaluate_with_profile(text,hypotheses,trace,BASELINE)
}
// Nested lexical color names describe one source occurrence (e.g.
// "rose gold" contains "gold"). Separate occurrences remain competitors.
fn explicit_color<'a>(words:&'a [(String,(usize,usize))],hints:&[&'a ColorHint])->(Option<String>,bool){
    let mut colors=HashSet::<&str>::new();
    for (color,span) in words{
        if !words.iter().any(|(_,other)|other!=span&&other.0<=span.0&&span.1<=other.1){
            colors.insert(color.as_str());
        }
    }
    colors.extend(hints.iter().map(|h|h.color.as_str()));
    (if colors.len()==1{colors.iter().next().map(|c|(*c).to_owned())}else{None},colors.len()>1)
}
#[derive(Clone)]
struct SourceIdentityEvaluation<'a>{
    available:Vec<Entry<'a>>,
    rank_source:Vec<Entry<'a>>,
    identity_proof:Option<(Entry<'a>,IdentityRelationStatus)>,
    explicit:Option<String>,
    color_conflict:bool,
    first_alias:Option<&'a Value>,
    kind:&'static str,
    reason:Option<String>,
    alias_registration_warning:Option<String>,
    review_conflict:Option<Value>,
    relation_candidates:Vec<ProductRelationCandidate>,
}
// A business/legacy tie must not resolve a missing or conflicting written category.
fn category_compatible_for_tie(hypotheses:&ProductHypotheses<'_>,p:&Value)->bool{
    let facts=&hypotheses.facts;
    if !facts.category_ids.is_empty(){
        hypotheses.category_index.matches(&facts.category_ids,p)
    }else if let Some(declared)=facts.category{
        category(&format!("{} {} {}",str_field(p,"category"),str_field(p,"subtitle"),
            str_field(p,"name")))==Some(declared)
    }else{true}
}
// One independent identity/option evaluation per immutable pool.
fn evaluate_identity_source<'a>(text:&str,hypotheses:&ProductHypotheses<'a>)->SourceIdentityEvaluation<'a>{
    let source=text;
    let text=hypotheses.context.as_deref().unwrap_or(source);
    let ProductHypotheses{verified,names,family,aliases,lead_spans,color_hints,color_codes,
        semantic,semantic_allowed,written,proof,branded,known_brand,..}=hypotheses;
    let facts=&hypotheses.facts;
    let holes_missing=facts.holes_missing;
    let mut eligible_names=names.clone();
    eligible_names.extend(family.iter().filter(|e|{
        let desired=if holes_missing{"UNPERFORATED"}else{"PERFORATED"};
        top(e.p,verified)==Some(desired)
    }).cloned());
    let names=&eligible_names;
    let hints=color_hints.iter().filter(|h|{
        // Protect every full registered model occurrence, not merely
        // the first color hint or the previously selected identity.
        !names.iter().any(|e|e.priority>=2&&e.span==h.span&&model_names(e.p).iter()
            .any(|name|model_key(name)==model_key(&h.term)))
    }).collect::<Vec<_>>();
    let (explicit,color_conflict)=explicit_color(written,&hints);
    let (written_color,written_conflict)=explicit_color(written,&[]);
    // This cache belongs to this exact proof/context only. The sole
    // nonempty color argument in this evaluation is explicit.
    let mut compatibility=HashMap::<(*const Value,bool),bool>::new();
    let mut compatible_for=|p:&Value,color:Option<&str>|{
        *compatibility.entry((p as *const Value,color.is_some())).or_insert_with(||
            configuration_compatible(p,proof,verified,color))
    };
    // A product family default or a configuration written elsewhere
    // in the same unresolved record cannot erase a separate literal.
    // Compare the source occurrences before any record-wide filtering.
    let independent_literals=independent_literal_occurrences(text,names);
    // Family constraints collect the eligible pool, not the score winners.
    // Attached colors have their own positioned candidates below.
    let mut entries=if independent_literals{names.clone()}else{
        name_entries(text,facts,names.clone(),verified,&written_color,written_conflict||color_conflict)
    };
    if !hints.is_empty(){
        // Keep every eligible attached-color occurrence and every
        // independently written name. An overlapping base-model span
        // is the same occurrence, not a second order identity.
        let preferred=color_codes.iter().filter(|e|hints.iter().any(|h|e.span==h.span))
            .cloned().collect::<Vec<_>>();
        entries.retain(|e|e.priority>=2&&
            hints.iter().all(|h|e.span.1<=h.span.0||h.span.1<=e.span.0));
        entries.extend(preferred);
    }
    let legacy_brand=facts.bando&&!*known_brand&&explicit.is_none()&&!color_conflict&&proof.is_empty()&&aliases.is_empty();
    entries=if independent_literals{
        // Options and brand defaults apply to one occurrence. Until
        // the record boundary distinguishes the items, they are not
        // proof against another explicitly written occurrence.
        let no_proof=HashSet::new();
        strongest_source(text,facts,entries,None,|p,color|
            configuration_compatible(p,&no_proof,verified,color))
    }else{
        strongest_source(text,facts,filter_business_candidates(branded,entries),
            explicit.as_deref(),&mut compatible_for)
    };
    let mut semantic_name=false;
    if entries.is_empty()&&aliases.is_empty()&&*semantic_allowed&&!semantic.is_empty(){
        let filtered=strongest_source(text,facts,filter_business_candidates(branded,semantic.clone()),
            explicit.as_deref(),&mut compatible_for);
        if !filtered.is_empty(){entries=filtered;semantic_name=true;}
    }
    let mut ranked_entries=true;
    let mut branded_category=false;
    if entries.is_empty()&&aliases.is_empty()&&*known_brand{
        entries=branded.iter().copied().map(|p|Entry{p,priority:0,span:(0,text.len())}).collect();
        branded_category=true;
        ranked_entries=false;
    }
    if !independent_literals{entries.retain(|e|compatible_for(e.p,None));}
    // Positive legacy wording is a last tie-break, not a prefilter that
    // could remove a more specific registered description or category.
    if legacy_brand&&!independent_literals&&!semantic_name
        &&entries.iter().any(|e|str_field(e.p,"catalog")=="BANDOSTAND")
        &&entries.iter().any(|e|str_field(e.p,"catalog")=="BANDOMALL")
        &&entries.first().is_some_and(|first|entries.iter().all(|e|
            matches!(str_field(e.p,"catalog"),"BANDOSTAND"|"BANDOMALL")
                &&e.span==first.span&&e.priority==first.priority&&e.priority>=2
                &&(e.priority==3||model_names(e.p).iter().any(|name|
                    model_key(name)==model_key(&text[e.span.0..e.span.1])))
                &&category_compatible_for_tie(hypotheses,e.p))){
        entries.retain(|e|str_field(e.p,"catalog")=="BANDOSTAND");
    }
    let code_entries = entries.clone();
    // Existing dealer-specific scope has precedence over common aliases.
    // Within the applicable scope retain every independently registered
    // identity and occurrence. Array order is not an identity decision.
    // Dealer scope overrides a common alias for the same written
    // alias occurrence only. An independent common alias elsewhere
    // is not removed by an unrelated dealer-specific occurrence.
    let dealer_spans=aliases.iter().filter(|a|
        a.alias.get("clientId").and_then(Value::as_str).is_some())
        .flat_map(|a|a.spans.iter().copied()).collect::<HashSet<_>>();
    let scoped_aliases=aliases.iter().filter(|a|
        a.alias.get("clientId").and_then(Value::as_str).is_some()||
            a.spans.iter().any(|span|!dealer_spans.contains(span))
    ).collect::<Vec<_>>();
    let scoped_ids=scoped_aliases.iter().map(|a|str_field(a.product,"id"))
        .collect::<HashSet<_>>();
    if entries.is_empty() {
        ranked_entries=false;
        let mut seen=HashSet::new();
        // Alias ordering is used only to choose the representative span
        // of an already identical product; never to choose another SKU.
        entries=scoped_aliases.iter().filter(|a|compatible_for(a.product,None)
            &&seen.insert(str_field(a.product,"id")))
            .map(|a|Entry{p:a.product,priority:1,span:a.spans[0]}).collect();
    }
    let color_matched=entries.iter().filter(|e|compatible_for(e.p,explicit.as_deref()))
        .cloned().collect::<Vec<_>>();
    // Color/alias evidence can refine competing identities at one
    // occurrence, but cannot erase an independently written literal
    // occurrence of another item. This field needs composition review.
    let independent_models=independent_literals||code_entries.iter().enumerate().any(|(i,a)|
        a.priority>=2&&code_entries[i+1..].iter().any(|b|b.priority>=2&&
            str_field(a.p,"id")!=str_field(b.p,"id")&&
            (a.span.1<=b.span.0||b.span.1<=a.span.0)));
    let alias_matches=color_matched.iter().filter(|e|scoped_ids.contains(str_field(e.p,"id")))
        .collect::<Vec<_>>();
    let alias_selected=if alias_matches.len()==1{
        Some((*alias_matches[0]).clone())
    }else{None};
    let proof_kind=|entry:&Entry<'_>|{
        if semantic_name{Some(IdentityRelationStatus::IndependentSemantic)}
        else if entry.priority>=2{Some(IdentityRelationStatus::IndependentLiteral)}
        else if scoped_ids.contains(str_field(entry.p,"id")){
            Some(IdentityRelationStatus::IndependentAlias)
        }else{None}
    };
    // A unique independently compatible identity or a unique scoped
    // alias intersection is the existing evidence rule. This proposal
    // is not a displayed recommendation or a quantity-driven winner.
    let tentative=if independent_models{None}
        else if color_matched.len()==1{color_matched.first().cloned()}
        else if !color_conflict{
            alias_selected.filter(|e|compatible_for(e.p,explicit.as_deref()))
        }else{None};
    let mut identity_proof=tentative.as_ref().and_then(|e|
        proof_kind(e).map(|reason|(e.clone(),reason)));
    let exact: Vec<_> = if independent_models {code_entries.clone()}
        else if let Some(ref color) = explicit {
        code_entries.iter().filter(|e|compatible_for(e.p,Some(color)))
            .cloned().collect()
    } else if let Some(ref pick) = tentative {
        code_entries.iter().filter(|e| str_field(e.p,"id") == str_field(pick.p,"id"))
            .cloned().collect()
    } else { code_entries.clone() };
    let registration_error=|a:&AliasEntry<'_>|{
        exact.len()==1&&tentative.as_ref().is_some_and(|e|e.priority>=2)&&
            str_field(a.product,"id")!=str_field(exact[0].p,"id")&&
            a.spans.iter().any(|&(start,end)|exact[0].span.0<=start&&end<=exact[0].span.1)&&
            model_names(exact[0].p).iter().any(|name|
                model_key(name)==model_key(str_field(a.alias,"text")))
    };
    let bad_aliases=aliases.iter().filter(|a|registration_error(a))
        .map(|alias|format!("{} 상품에 다른 상품의 모델명({})이 별칭으로 등록되어 있습니다.",
            lead(alias.product),str_field(alias.alias,"text")))
        .collect::<std::collections::BTreeSet<_>>();
    let alias_conflict = (!exact.is_empty() && scoped_aliases.iter()
            .any(|a| !exact.iter().any(|e| str_field(e.p,"id") == str_field(a.product,"id"))&&
                !registration_error(a)))
        || (exact.is_empty() && scoped_ids.len()>1);
    let category_mismatch = tentative.as_ref().map_or(false, |pick| {
        if !facts.category_ids.is_empty(){
            let index=&hypotheses.category_index;
            let item_type=index.product_ids(pick.p);
            !item_type.is_empty()&&!index.matches(&facts.category_ids,pick.p)
        }else{
            let declared=facts.category;
            let item_type=category(&format!("{} {} {}",str_field(pick.p,"category"),
                str_field(pick.p,"subtitle"),str_field(pick.p,"name")));
            declared.is_some()&&item_type.is_some()&&declared!=item_type
        }
    });
    // Presentation evidence from the exact existing conflict operands.
    // No new candidate search, match decision or registration mutation.
    let review_conflict=if alias_conflict{
        let mut registrations=scoped_aliases.iter().filter(|a|!registration_error(a))
            .map(|a|json!({
                "scope":if a.alias.get("clientId").and_then(Value::as_str).is_some(){"거래처별 별칭"}else{"공통 별칭"},
                "term":str_field(a.alias,"text"),"product":lead(a.product)
            })).collect::<Vec<_>>();
        registrations.sort_by_key(|v|v.to_string());
        registrations.dedup();
        let mut models=exact.iter().map(|e|lead(e.p)).filter(|name|!name.is_empty()).collect::<Vec<_>>();
        models.sort_unstable();models.dedup();
        Some(json!({"registrations":registrations,"models":models}))
    }else if category_mismatch{
        tentative.as_ref().map(|pick|{
            let index=&hypotheses.category_index;
            let declared=if facts.category_ids.is_empty(){
                facts.category.into_iter().map(str::to_owned).collect::<Vec<_>>()
            }else{index.labels(facts.category_ids.iter().map(String::as_str))};
            let registered=if facts.category_ids.is_empty(){
                category(&format!("{} {} {}",str_field(pick.p,"category"),
                    str_field(pick.p,"subtitle"),str_field(pick.p,"name")))
                    .into_iter().map(str::to_owned).collect::<Vec<_>>()
            }else if index.is_legacy(){
                vec![str_field(pick.p,"category").to_owned()]
            }else{
                index.labels(pick.p["categories"].as_array().into_iter().flatten().filter_map(Value::as_str))
            };
            json!({"declared":declared,"registered":registered,"product":lead(pick.p)})
        })
    }else{None};
    let broad = (facts.category.is_some()||!facts.category_ids.is_empty()) && code_entries.is_empty() && aliases.is_empty();
    let rank_source=if !ranked_entries{Vec::new()}else if alias_conflict||category_mismatch{
        exact.clone()
    }else{entries.clone()};
    let mut available = if alias_conflict {
        let mut seen = HashSet::new();
        exact.iter().map(|e| e.p).chain(scoped_aliases.iter().filter(|a|!registration_error(a)).map(|a|a.product))
            .filter(|p| seen.insert(str_field(p,"id")))
            .map(|p| Entry {
                p, priority: 0, span: lead_spans.get(str_field(p,"id")).copied().unwrap_or((0,text.len()))
            }).collect::<Vec<_>>()
    } else if category_mismatch { exact.clone() } else { entries };
    if alias_conflict||category_mismatch||broad||branded_category{identity_proof=None;}
    if broad{available.clear();}
    let chosen=identity_proof.as_ref().map(|(entry,_)|entry);
    let recommendation_only=chosen.is_none()&&available.len()==1&&
        available[0].priority<2&&!semantic_name&&!scoped_ids.contains(str_field(available[0].p,"id"))&&
        !alias_conflict&&!category_mismatch&&!broad&&!branded_category;
    let ambiguous = chosen.is_none() && available.len() > 1;
    // Metadata must describe the selected identity, or the sole alias
    // identity if a literal conflict is being reported. An unresolved
    // multi-identity alias conflict has no single alias ID.
    let first_alias=chosen.as_ref().and_then(|e|scoped_aliases.iter().find(|a|
        str_field(a.product,"id")==str_field(e.p,"id")).map(|a|a.alias))
        .or_else(||(chosen.is_none()&&scoped_ids.len()==1).then(||scoped_aliases.first().map(|a|a.alias)).flatten());
    let kind = if alias_conflict { "CONFLICT" }
        else if category_mismatch { "CATEGORY_CONFLICT" }
        else if broad || ambiguous || branded_category || recommendation_only { "CATEGORY" }
        else if let Some(ref e) = chosen {
            if semantic_name {
                "SEMANTIC_NAME"
            } else if exact.iter().any(|x| str_field(x.p,"id") == str_field(e.p,"id")) {
                "NAME"
            } else if first_alias.and_then(|a| a.get("clientId").and_then(Value::as_str)).is_some() {
                "CLIENT_ALIAS"
            } else { "COMMON_ALIAS" }
        } else { "UNKNOWN" };
    let alias_registration_warning=(!bad_aliases.is_empty())
        .then(||bad_aliases.into_iter().collect::<Vec<_>>().join("\n"));
    let reason = if alias_conflict { Some("정확한 SKU 후보와 등록된 별칭이 서로 다른 상품을 가리킵니다.".to_owned()) }
        else if category_mismatch { Some("모델 코드와 상품 종류가 일치하는지 확인하세요.".to_owned()) }
        else if alias_registration_warning.is_some() { alias_registration_warning.clone() }
        else if broad || branded_category { Some("상품 종류는 인식했지만 모델명은 확정되지 않았습니다. 발주서에 맞는 상품을 선택하세요.".to_owned()) }
        else if recommendation_only { Some("상품 설명과 일치하는 후보가 있으나 모델명이 확정되지 않았습니다.".to_owned()) }
        else if ambiguous { Some("여러 독립 상품 후보가 있습니다. 발주서의 상품과 색상을 확인하세요.".to_owned()) }
        else if chosen.is_none() { Some("등록된 모델명 또는 별칭과 일치하지 않습니다.".to_owned()) }
        else { None };
    let independent_identity=identity_proof.as_ref().map(|(entry,reason)|
        (str_field(entry.p,"id"),*reason));
    // Identity evaluation uses the existing independent literal,
    // color, option and alias constraints. Keep the evaluated candidates
    // even when those constraints identify one product. Only independent
    // source proof, not delivery completeness or a count score, can
    // constrain the applicable identity. Distinct coordinates survive.
    let mut relation_candidates=Vec::new();
    // Index positioned identities once; never scan the catalog
    // occurrence pool again for every candidate. Weak name fragments
    // may be a displayed recommendation but not extra written items.
    let mut positioned=HashMap::<&str,Vec<(usize,usize)>>::new();
    for e in hypotheses.names.iter().filter(|e|e.priority>=2)
        .chain(hypotheses.family.iter()).chain(hypotheses.color_codes.iter())
        .chain(hypotheses.semantic.iter()){
        if e.span.0<e.span.1{
            positioned.entry(str_field(e.p,"id")).or_default().push(e.span);
        }
    }
    for alias in &hypotheses.aliases{
        positioned.entry(str_field(alias.product,"id")).or_default()
            .extend(alias.spans.iter().copied().filter(|&(a,b)|a<b));
    }
    let displayed=available.iter().map(|e|(str_field(e.p,"id"),e.span))
        .collect::<HashSet<_>>();
    for entry in &hypotheses.names{
        let id=str_field(entry.p,"id");
        if entry.priority<2&&entry.span.0<entry.span.1&&displayed.contains(&(id,entry.span)){
            positioned.entry(id).or_default().push(entry.span);
        }
    }
    for entry in &available{
        let id=str_field(entry.p,"id");
        let Some(mut positions)=positioned.remove(id)else{continue;};
        let relation_status=match independent_identity{
            Some((confirmed,status)) if confirmed==id=>status,
            Some(_)=>IdentityRelationStatus::ExcludedByIndependentIdentity,
            None=>IdentityRelationStatus::Competing,
        };
        let configs={
            let options=variants(entry.p);
            let named=product_qualifiers(entry.p,verified);
            let compatible=|v:&&Value|{
                if independent_models||color_conflict{return true;}
                if explicit.as_ref().is_some_and(|c|norm_color(str_field(v,"color"))!=*c){return false;}
                let option=qualifiers(str_field(v,"option"));
                proof.iter().all(|q|named.contains(q)||option.contains(q))
            };
            let eligible=options.iter().copied().filter(compatible).collect::<Vec<_>>();
            let eligible=if eligible.is_empty(){options}else{eligible};
            if eligible.is_empty(){vec![(None,Arc::default())]}
            else{eligible.into_iter().map(|v|{
                let variant=str_field(v,"id");
                ((!variant.is_empty()).then(||variant.to_owned()),
                    hypotheses.configuration_occurrences.get(&(id,variant)).cloned().unwrap_or_default())
            }).collect::<Vec<_>>()}
        };
        // Same-identity nested spelling spans describe one occurrence.
        // Sort by start ascending/end descending; a linear pass
        // preserves every non-contained position.
        positions.sort_unstable_by(|a,b|a.0.cmp(&b.0).then(b.1.cmp(&a.1)));
        let mut furthest=0usize;
        positions.retain(|&(_,end)|{
            if end<=furthest{false}else{furthest=end;true}
        });
        for position in positions{
            for (variant_id,configuration) in &configs{
                relation_candidates.push(ProductRelationCandidate{
                    product_id:id.to_owned(),variant_id:variant_id.clone(),span:position,
                    configuration:configuration.clone(),relation_status});
            }
        }
    }
    relation_candidates.sort_by(|a,b|a.span.cmp(&b.span).then(a.product_id.cmp(&b.product_id))
        .then(a.variant_id.cmp(&b.variant_id)));
    SourceIdentityEvaluation{available,rank_source,identity_proof,explicit,color_conflict,
        first_alias,kind,reason,alias_registration_warning,review_conflict,relation_candidates}
}
fn source_identity<'p,'a>(text:&str,pool:&'p ProductHypotheses<'a>)->&'p SourceIdentityEvaluation<'a>{
    pool.source_identity.get_or_init(||{
        #[cfg(test)]
        SOURCE_EVALUATION_COUNTS.with(|counts|{let (scope,identity)=counts.get();counts.set((scope,identity+1));});
        Arc::new(evaluate_identity_source(text,pool))
    }).as_ref()
}
// Share the already collected source facts, not a ranked SKU result.
pub(super) fn type_signal_facts(text:&str,pool:&ProductHypotheses<'_>)->(&'static str,bool){
    (source_identity(text,pool).kind,pool.facts.category.is_some()||!pool.facts.category_ids.is_empty())
}
pub(super) fn source_relation_candidates<'p>(text:&str,pool:&'p ProductHypotheses<'_>)
    ->&'p [ProductRelationCandidate]{
    &source_identity(text,pool).relation_candidates
}
pub(super) fn evaluate_with_profile(text:&str,hypotheses:&ProductHypotheses<'_>,trace:bool,profile:Profile)->Decision{
    let source=text;
    let text=hypotheses.context.as_deref().unwrap_or(source);
    let evaluated=source_identity(source,hypotheses);
    let mut available=evaluated.available.clone();
    let mut rank_source=evaluated.rank_source.clone();
    rank_entries(text,&hypotheses.facts,&mut rank_source,profile);
    let ranks=rank_source.iter().enumerate().map(|(i,e)|(str_field(e.p,"id"),i)).collect::<HashMap<_,_>>();
    available.sort_by_key(|e|ranks.get(str_field(e.p,"id")).copied().unwrap_or(usize::MAX));
    let chosen=evaluated.identity_proof.as_ref().map(|(entry,_)|entry);
    let explicit=evaluated.explicit.clone();
    let color_conflict=evaluated.color_conflict;
    let first_alias=evaluated.first_alias;
    let kind=evaluated.kind;
    let reason=evaluated.reason.clone();
    let alias_registration_warning=evaluated.alias_registration_warning.clone();
    let relation_candidates=evaluated.relation_candidates.clone();
    let ProductHypotheses{verified,aliases,color_codes,semantic,semantic_allowed,proof,branded,..}=hypotheses;
    let compatible_for=|p:&Value,color:Option<&str>|configuration_compatible(p,proof,verified,color);
    let mut candidate_json = HashMap::<String, Value>::new();
    for e in &available {
        let p = e.p;
        candidate_json.entry(str_field(p,"id").to_owned()).or_insert_with(|| json!({
            "id": format!("candidate:{}",str_field(p,"id")),
            "field": "product", "value": str_field(p,"id"), "label": str_field(p,"name"),
            "start": source[..e.span.0].encode_utf16().count(),
            "end": source[..e.span.1].encode_utf16().count(),
            "productId": str_field(p,"id"),
            "variantId": if color_conflict{None}else{
                single_sale_variant(p,explicit.as_deref()).map(|v|str_field(v,"id"))
            }
        }));
    }
    let candidates: Vec<_> = available.iter()
        .filter_map(|e| candidate_json.remove(str_field(e.p,"id"))).take(20).collect();
    let (product_id, variant_id, name) = if let Some(ref entry) = chosen {
        let p = entry.p;
        // domain.ts::itemFromProduct: only a single sale variant without
        // a configuration requirement may be selected automatically.
        let selected_variant=if color_conflict{None}else{single_sale_variant(p,explicit.as_deref())};
        (Some(str_field(p,"id").to_owned()),
            selected_variant.map(|v| str_field(v,"id").to_owned()),
            str_field(p,"name").to_owned())
    } else { (None,None,source.trim().to_owned()) };
    let span = chosen.as_ref().map(|e|e.span)
        .or_else(|| available.first().map(|e|e.span));
    // Diagnostic evidence is produced only on request; it does not
    // change ranking or expose new default fields in the existing UI.
    let candidate_trace=trace.then(||{
        let mut out=Vec::new();
        let mut seen=HashSet::new();
        for (family,entry) in hypotheses.names.iter().map(|e|("registered",e))
            .chain(hypotheses.family.iter().map(|e|("family",e)))
            .chain(color_codes.iter().map(|e|("color",e)))
            .chain(semantic.iter().map(|e|("semantic",e))){
            let id=str_field(entry.p,"id");
            if !seen.insert((family,id,entry.span)){continue;}
            out.push(json!({"family":family,"productId":id,"startByte":entry.span.0,
                "endByte":entry.span.1,"rank":candidate_rank(text,&hypotheses.facts,entry),
                "optionCompatible":compatible_for(entry.p,None),
                "colorCompatible":explicit.as_ref().is_none_or(|color|variants(entry.p).iter()
                    .any(|v|norm_color(str_field(v,"color"))==*color)),
                "inFinalPool":available.iter().any(|e|str_field(e.p,"id")==id),
                "selectedIdentity":product_id.as_deref()==Some(id),
                "semanticAllowed":family!="semantic"||*semantic_allowed}));
        }
        for a in aliases{
            let id=str_field(a.product,"id");
            for &(start,end) in &a.spans{
                out.push(json!({"family":"alias","productId":id,"aliasId":str_field(a.alias,"id"),
                    "startByte":start,"endByte":end,"clientSpecific":a.alias.get("clientId").and_then(Value::as_str).is_some(),
                    "optionCompatible":compatible_for(a.product,None),
                    "colorCompatible":explicit.as_ref().is_none_or(|color|variants(a.product).iter()
                        .any(|v|norm_color(str_field(v,"color"))==*color)),
                    "inFinalPool":available.iter().any(|e|str_field(e.p,"id")==id),
                    "selectedIdentity":product_id.as_deref()==Some(id)}));
            }
        }
        for p in branded{
            let id=str_field(p,"id");
            out.push(json!({"family":"brand","productId":id,
                "inFinalPool":available.iter().any(|e|str_field(e.p,"id")==id),
                "selectedIdentity":product_id.as_deref()==Some(id)}));
        }
        out
    });
    Decision {
        product_id, variant_id, name, color: explicit.unwrap_or_default(),color_conflict,
        alias_registration_warning,review_conflict:evaluated.review_conflict.clone(),kind: kind.to_owned(),
        term: first_alias.map(|a| str_field(a,"text").to_owned())
            .unwrap_or_else(|| span.map(|(a,b)| source[a..b].to_owned())
                .unwrap_or_else(|| source.to_owned())),
        reason, candidates, alias_id: first_alias.map(|a|str_field(a,"id").to_owned()),
        span,trace:candidate_trace,relation_candidates,
    }
}
pub(crate) fn decision_json(decision: &Decision) -> Value {
    let mut result=json!({
        "productId": decision.product_id, "variantId":decision.variant_id,
        "name": decision.name, "color": decision.color,
        "match": { "kind":decision.kind, "term":decision.term,
            "productIds": decision.candidates.iter().filter_map(|c|
                c.get("productId").and_then(Value::as_str)).collect::<Vec<_>>(),
            "aliasId": decision.alias_id
        },
        "recognitionReason":decision.reason,
        "productCandidates":decision.candidates,
        "evidence":decision.span.map(|(start,end)| json!({"start":start,"end":end}))
    });
    if decision.color_conflict{result["colorConflict"]=json!(true);}
    if let Some(warning)=decision.alias_registration_warning.as_ref().filter(|w|
        decision.reason.as_ref()!=Some(*w)||decision.product_id.is_none()){
        result["aliasRegistrationWarning"]=json!(warning);
    }
    if let Some(conflict)=&decision.review_conflict{result["reviewConflict"]=conflict.clone();}
    if let Some(trace)=&decision.trace{result["decisionTrace"]=json!(trace);}
    result
}

#[cfg(test)]
mod option_boundary_tests {
    use super::*;

    #[test]
    fn mandatory_digit_prefilter_preserves_all_original_regex_spans(){
        let terms=["BD 709-1","BD-709W","QZXSCL-003600","모델 12 / 34 cm",
            "12 34","A+12","9","12/34","12 / 색상","00000","０１２",
            "KK12","가방 포함","BD 12\t34","BD", "A1B23",""];
        let texts=["BD 709-1 2개","709-1, BD709-1","BD709W","709W",
            "QZXSCL-003600 QZXSCL-003601","모델12/34cm","모델 12 / 34 cm",
            "12 34","1234","A+12","A+12 A+12","9","12/34","12 / 색상",
            "０１２","１２","12","kK12","KK12","가방  포함","BD12\n34",
            "BD","a1b23","001200000","no match",""];
        for term in terms {
            for model in [false,true] {
                let re=TermPatternCache::compile(&spell(term.trim(),model)).unwrap();
                for raw in texts {
                    let original:Vec<_>=if term.trim().is_empty(){vec![]}else{
                        re.find_iter(raw).filter(|m|is_boundary(raw,m.start(),m.end()))
                            .map(|m|(m.start(),m.end())).collect()
                    };
                    let mut cache=TermMatches::new();
                    assert_eq!(all_terms(raw,term,model,&mut cache),original.as_slice(),
                        "term={term:?}, model={model}, raw={raw:?}");
                    if !required_digits_present(raw,term){
                        assert!(original.is_empty());
                        assert!(cache.is_empty());
                    }
                }
            }
        }
    }

    #[test]
    fn dynamic_term_cache_eviction_preserves_matching_and_bounds_retention(){
        let mut cache=TermPatternCache::new(8);
        let kept=cache.get("GT-1").unwrap();
        for i in 0..7{
            cache.get(&format!("MODEL-{i}")).unwrap();
        }
        cache.get("GT-1").unwrap();
        cache.get("MODEL-7").unwrap();
        assert!(cache.entries.contains_key("GT-1"));
        assert!(!cache.entries.contains_key("MODEL-0"));
        for i in 8..128{
            let pattern=format!("MODEL-{i}");
            assert!(cache.get(&pattern).unwrap().is_match(&pattern.to_lowercase()));
            assert!(cache.entries.len()<=8);
        }
        assert!(kept.is_match("gt-1")); // Eviction does not invalidate live handles.
        for (term,model,text) in [("GT-1",true,"BD GT-1"),
            ("가방 포함",false,"가방  포함"),("A+B",false,"A+B")]{
            let pattern=spell(term,model);
            let uncached=TermPatternCache::compile(&pattern).unwrap();
            let cached=cache.get(&pattern).unwrap();
            assert_eq!(uncached.find(text).map(|m|m.range()),
                cached.find(text).map(|m|m.range()));
        }
    }
    #[test]
    fn dynamic_term_cache_bypasses_long_patterns_and_rejects_invalid_regex(){
        let mut cache=TermPatternCache::new(2);
        let long="a".repeat(TERM_CACHE_MAX_KEY_BYTES+1);
        assert!(cache.get(&long).unwrap().is_match(&long));
        assert!(cache.entries.is_empty());
        assert!(cache.get("(").is_none());
        assert!(cache.entries.is_empty());
    }

    #[test]
    fn explicit_option_eligibility_precedes_same_tier_weighted_sku_ranking(){
        let state=json!({"products":[
            {"id":"wrong","name":"GT-1 / 기타 스탠드 / 접이식 / 가방 미포함","active":true,
                "variants":[{"id":"wrong-v","color":"Black"}]},
            {"id":"right","name":"GT-1 / 가방 포함","active":true,
                "variants":[{"id":"right-v","color":"Black"}]}
        ],"aliases":[]});
        let raw="GT-1 기타 스탠드 접이식 가방 포함";
        let pool=collect(raw,&state,"");
        assert!(pool.names.iter().any(|e|str_field(e.p,"id")=="wrong"&&e.priority==2));
        assert!(pool.names.iter().any(|e|str_field(e.p,"id")=="right"&&e.priority==2));
        for profile in super::super::weights::EXPERIMENTS{
            let decision=evaluate_with_profile(raw,&pool,true,profile);
            assert_eq!(decision.product_id.as_deref(),Some("right"),"{}",profile.id);
            assert!(decision.trace.as_ref().unwrap().iter().any(|e|
                e["productId"]=="wrong"&&e["optionCompatible"]==false&&e["selectedIdentity"]==false));
        }
    }
    #[test]
    fn source_identity_is_shared_and_independent_of_candidate_order_and_recommendation_profile(){
        let state=json!({"products":[
            {"id":"gt","name":"GT-1 / 기타 스탠드","sellingUnit":"2개 구성","variants":[
                {"id":"black","color":"Black","option":"가방 포함 2개"},
                {"id":"white","color":"White","option":"가방 포함"}]},
            {"id":"other","name":"GT-2 / 기타 스탠드","variants":[{"id":"v","color":"Black"}]}
        ],"aliases":[{"id":"alias","text":"GT-1 별칭","productId":"gt"}]});
        let raw="GT-1 가방 포함 2개 수량: 3개";
        let pool=collect(raw,&state,"");
        let expected=source_relation_candidates(raw,&pool).to_vec();
        assert!(!expected.is_empty());
        for profile in super::super::weights::EXPERIMENTS{
            assert_eq!(evaluate_with_profile(raw,&pool,false,profile).relation_candidates,expected);
        }
        // Change the discovery input before source evaluation, not
        // after a map or set has already canonicalized it.
        let mut reversed=pool.clone();
        reversed.source_identity=OnceLock::new();
        reversed.names.reverse();reversed.family.reverse();
        reversed.aliases.reverse();reversed.color_codes.reverse();reversed.semantic.reverse();
        for alias in &mut reversed.aliases{alias.spans.reverse();}
        assert_eq!(source_relation_candidates(raw,&reversed),expected.as_slice());
        let mut catalog=state.clone();
        catalog["products"].as_array_mut().unwrap().reverse();
        for p in catalog["products"].as_array_mut().unwrap(){p["variants"].as_array_mut().unwrap().reverse();}
        let fresh=collect(raw,&catalog,"");
        assert_eq!(source_relation_candidates(raw,&fresh),expected.as_slice());
    }
    #[test]
    fn incompatible_exact_model_does_not_promote_weaker_description(){
        let wrong=json!({"id":"wrong","name":"GT-1 / 가방 미포함"});
        let weak=json!({"id":"weak","name":"GT-2 / 가방 포함"});
        let raw="GT-1 가방 포함";
        let proof=qualifiers(raw);
        let verified=HashSet::new();
        for profile in super::super::weights::EXPERIMENTS{
            let selected=strongest(raw,vec![
                Entry{p:&wrong,priority:2,span:(0,4)},
                Entry{p:&weak,priority:1,span:(5,raw.len())}
            ],profile,None,|p,color|configuration_compatible(p,&proof,&verified,color));
            assert_eq!(selected.len(),1);
            assert_eq!(str_field(selected[0].p,"id"),"wrong");
            assert!(!qualifies(selected[0].p,&proof,&verified));
        }
    }
    #[test]
    fn explicit_color_is_evaluated_before_descriptive_rank(){
        let state=json!({"products":[
            {"id":"black","name":"GT-1 / 접이식","variants":[{"id":"b","color":"Black"}]},
            {"id":"white","name":"GT-1 / 가방 포함","variants":[{"id":"w","color":"White"}]}
        ],"aliases":[]});
        let raw="GT-1 접이식 화이트";
        let pool=collect(raw,&state,"");
        for profile in super::super::weights::EXPERIMENTS{
            let d=evaluate_with_profile(raw,&pool,true,profile);
            assert_eq!(d.product_id.as_deref(),Some("white"),"{}",profile.id);
        }
    }
    #[test]
    fn independent_literal_occurrences_are_not_erased_by_rank(){
        let state=json!({"products":[
            {"id":"a","name":"GT-1","variants":[]},
            {"id":"b","name":"MODEL-234","variants":[]}
        ],"aliases":[]});
        for raw in ["GT-1 MODEL-234","MODEL-234 GT-1"]{
            let d=decide(raw,&state,"");
            assert!(d.product_id.is_none(),"{raw}");
            assert_eq!(d.candidates.len(),2,"{raw}");
        }
    }
    #[test]
    fn excluded_field_context_cannot_change_independent_product_configuration(){
        let state=json!({"brands":[{"id":"brand","name":"가상브랜드"},
            {"id":"unattached","name":"별도브랜드"}],"products":[
            {"id":"plain","name":"GT-1 / 가방 미포함","variants":[{"id":"v","color":"Black"}]},
            {"id":"bag","name":"GT-1 / 가방 포함","brandId":"brand",
             "variants":[{"id":"v2","color":"White"}]},
            {"id":"other","name":"GT-2","brandId":"brand","variants":[{"id":"vo","color":"Black"}]},
            {"id":"holes","name":"709 / 타공 상판","category":"보면대",
             "variants":[{"id":"v3","color":"Black"}]},
            {"id":"solid","name":"709-1 / 비타공 상판","category":"보면대",
             "variants":[{"id":"v4","color":"Black"}]}
        ],"aliases":[]});
        let mut dependencies=Vec::new();
        let products=state["products"].as_array().unwrap().iter().collect::<Vec<_>>();
        let brand="가상브랜드";
        let (branded,known)=registered_brand_evidence(brand,brand,&state,&products,&mut dependencies);
        assert!(known);
        assert_eq!(branded.iter().map(|p|str_field(p,"id")).collect::<Vec<_>>(),vec!["bag","other"]);
        assert_eq!(dependencies,vec![(0,brand.len())]);
        let unattached=collect("별도브랜드",&state,"");
        assert!(unattached.branded.is_empty()&&unattached.known_brand);
        for profile in super::super::weights::EXPERIMENTS{
            let raw="가상브랜드 가방 포함 화이트 GT-1 가방 미포함";
            let pool=collect(raw,&state,"");
            assert!(pool.known_brand&&pool.branded.len()==2);
            let at=raw.find("GT-1").unwrap();
            let scope=source_scope(raw,&pool,&state,|_,(a,_)|a>=at).unwrap().unwrap();
            assert!(!scope.known_brand&&scope.branded.is_empty());
            let d=evaluate_with_profile(raw,&scope,false,profile);
            assert_eq!(d.product_id.as_deref(),Some("plain"));
            assert_eq!(d.span,Some((at,at+4)));
            assert_eq!(d.candidates[0]["start"],raw[..at].encode_utf16().count());
            let raw="민판 709";
            let pool=collect(raw,&state,"");
            let at=raw.find("709").unwrap();
            let scope=source_scope(raw,&pool,&state,|_,(a,_)|a>=at).unwrap().unwrap();
            assert_eq!(evaluate_with_profile(raw,&scope,false,profile).product_id.as_deref(),Some("holes"));
        }
    }
    #[test]
    fn source_scope_compares_eligible_occurrences_before_identity_selection(){
        let state=json!({"products":[
            {"id":"a","name":"GT-1","variants":[{"id":"va","color":"Black"}]},
            {"id":"b","name":"GT-2","variants":[{"id":"vb","color":"White"}]}
        ],"aliases":[{"id":"alias","text":"가상별칭","productId":"b"}]});
        let raw="GT-1 GT-2";
        let pool=collect(raw,&state,"");
        for profile in super::super::weights::EXPERIMENTS{
            assert!(evaluate_with_profile(raw,&pool,false,profile).product_id.is_none());
            let scoped=source_scope(raw,&pool,&state,|_,(a,_)|a>=5).unwrap().unwrap();
            assert_eq!(evaluate_with_profile(raw,&scoped,false,profile).product_id.as_deref(),Some("b"));
            assert!(source_scope(raw,&pool,&state,|_,_|false).is_none());
            assert!(source_scope(raw,&pool,&state,|_,_|true).unwrap().is_none());
        }
        let raw="GT-1 가상별칭";
        let pool=collect(raw,&state,"");
        let scoped=source_scope(raw,&pool,&state,|_,(a,_)|a>=5).unwrap().unwrap();
        assert_eq!(evaluate(raw,&scoped).product_id.as_deref(),Some("b"));
    }
    #[test]
    fn independent_model_occurrences_survive_family_and_option_constraints(){
        let state=json!({"products":[
            {"id":"p709","name":"709 / 타공 상판","category":"보면대",
             "variants":[{"id":"v709","color":"Black"}]},
            {"id":"p709-1","name":"709-1 / 비타공 상판","category":"보면대",
             "variants":[{"id":"v709-1","color":"Black"}]},
            {"id":"gt","name":"GT-1 / 가방 포함","category":"기타",
             "variants":[{"id":"vgt","color":"White"}]}
        ],"aliases":[]});
        for profile in super::super::weights::EXPERIMENTS{
            for raw in ["709 GT-1","GT-1 709","709 민판 GT-1",
                "GT-1 가방 포함 709","709 GT-1 화이트"]{
                let d=evaluate_with_profile(raw,&collect(raw,&state,""),true,profile);
                assert!(d.product_id.is_none(),"{raw}: {}",profile.id);
                assert!(d.candidates.iter().any(|c|c["productId"]=="gt"),"{raw}");
                assert!(d.candidates.iter().any(|c|matches!(c["productId"].as_str(),Some("p709"|"p709-1"))),"{raw}");
            }
            for (raw,expected) in [("709 2개","p709"),("709 민판 2개","p709-1"),
                ("GT-1 가방 포함 화이트 3개","gt")]{
                let d=evaluate_with_profile(raw,&collect(raw,&state,""),true,profile);
                assert_eq!(d.product_id.as_deref(),Some(expected),"{raw}");
            }
        }
    }
    #[test]
    fn color_and_scoped_alias_can_jointly_distinguish_same_model(){
        let state=json!({"products":[
            {"id":"a","name":"GT-1","variants":[{"id":"a-v","color":"White"}]},
            {"id":"b","name":"GT-1","variants":[{"id":"b-v","color":"White"}]}
        ],"aliases":[{"id":"alias","text":"가상별칭","productId":"b","clientId":"dealer"}]});
        let d=decide("GT-1 화이트 가상별칭",&state,"dealer");
        assert_eq!(d.product_id.as_deref(),Some("b"));
        assert_eq!(d.variant_id.as_deref(),Some("b-v"));
    }
    #[test]
    fn color_cannot_erase_independent_registered_item(){
        let state=json!({"products":[
            {"id":"a","name":"GT-1","variants":[{"id":"a-v","color":"Black"}]},
            {"id":"b","name":"GT-2","variants":[{"id":"b-v","color":"White"}]}
        ],"aliases":[]});
        let d=decide("GT-1 GT-2 화이트",&state,"");
        assert!(d.product_id.is_none());
        assert_eq!(d.candidates.len(),2);
    }
    #[test]
    fn product_and_variant_compatibility_preserve_registered_features(){
        let p=json!({"id":"gt","name":"GT-1 / 접이식","variants":[
            {"id":"b","color":"Black","option":"가방 포함"},
            {"id":"w","color":"White","option":"가방 미포함"}
        ]});
        let proof=qualifiers("가방 포함");
        let verified=HashSet::new();
        assert!(configuration_compatible(&p,&proof,&verified,Some("Black")));
        assert!(!configuration_compatible(&p,&proof,&verified,Some("White")));
        let state=json!({"products":[p],"aliases":[]});
        let d=decide("GT-1 가방 포함 블랙",&state,"");
        assert_eq!(d.product_id.as_deref(),Some("gt"));
        // The registered multi-variant sale rule defers automatic variant selection.
        // The independent relation still retains only the compatible sale unit.
        assert!(d.variant_id.is_none());
        assert!(d.relation_candidates.iter().any(|v|v.variant_id.as_deref()==Some("b")));
        assert!(!d.relation_candidates.iter().any(|v|v.variant_id.as_deref()==Some("w")));
        let named=json!({"name":"GT-1 / 가방 포함","variants":[]});
        assert!(configuration_compatible(&named,&proof,&verified,None));
        assert!(!configuration_compatible(&named,&proof,&verified,Some("Black")));
    }
    #[test]
    fn color_and_configuration_must_belong_to_same_registered_sale_unit(){
        let p=json!({"name":"GT-1","variants":[
            {"id":"b","color":"Black","option":"가방 포함"},
            {"id":"w","color":"White","option":"가방 미포함"}
        ]});
        let proof=qualifiers("가방 포함");
        let verified=HashSet::new();
        assert!(configuration_compatible(&p,&proof,&verified,Some("Black")));
        assert!(!configuration_compatible(&p,&proof,&verified,Some("White")));
        assert!(qualifies(&p,&proof,&verified));
        let state=json!({"products":[p],"aliases":[]});
        let d=decide("GT-1 가방 포함 화이트",&state,"");
        assert!(d.product_id.is_none());
        assert!(d.variant_id.is_none());
    }
    #[test]
    fn higher_normalized_score_alone_cannot_confirm_product(){
        let state=json!({"products":[
            {"id":"a","name":"GT-1 / 접이식","variants":[]},
            {"id":"b","name":"GT-1 / 접이식 / 기타 스탠드","variants":[]}
        ],"aliases":[]});
        let raw="GT-1 접이식";
        for profile in super::super::weights::EXPERIMENTS{
            let d=evaluate_with_profile(raw,&collect(raw,&state,""),true,profile);
            assert!(d.product_id.is_none(),"{}",profile.id);
            assert_eq!(d.candidates.len(),2);
        }
        let d=decide("GT-1 접이식 기타 스탠드",&state,"");
        assert_eq!(d.product_id.as_deref(),Some("b"));
    }
    #[test]
    fn descriptive_fragment_is_recommendation_not_identity(){
        let state=json!({"products":[
            {"id":"a","name":"GT-1 / 휴대용 기타 스탠드","variants":[]}
        ],"aliases":[]});
        let d=decide("휴대용 기타 스탠드",&state,"");
        assert!(d.product_id.is_none());
        assert_eq!(d.candidates.len(),1);
        assert_eq!(decide("GT-1",&state,"").product_id.as_deref(),Some("a"));
    }
    #[test]
    fn separator_tolerant_registered_codes_preserve_exact_codes_and_numeric_variants(){
        let mut state=json!({"products":[
            {"id":"bag","name":"SS-B / 가방","variants":[{"id":"bag-v"}]},
            {"id":"stand","name":"BD 705 / 보면대","variants":[{"id":"stand-v"}]},
            {"id":"panel","name":"BD 709-1 / 비타공 상판","variants":[{"id":"panel-v"}]}
        ],"aliases":[]});
        for (raw,written) in [("반도 SSB가방 2EA","SSB"),("반도 SS B 가방 2EA","SS B"),
            ("반도 S S B 가방 2EA","S S B"),("반도 SS‑B 가방 2EA","SS‑B"),("반도 SS - B 가방 2EA","SS - B")]{
            let d=decide(raw,&state,"");
            assert_eq!(d.product_id.as_deref(),Some("bag"),"{raw}: {:?}",d.reason);
            assert_eq!(d.variant_id.as_deref(),Some("bag-v"));
            let (a,b)=d.span.unwrap();
            assert_eq!(&raw[a..b],written);
        }
        for raw in ["XSSB 가방", "SSB2 가방","SSB-2 가방","SS\nB 가방","7091 2개","709 1개"]{
            assert!(decide(raw,&state,"").product_id.is_none(),"{raw}");
        }
        assert_eq!(decide("709 – 1 2개",&state,"").product_id.as_deref(),Some("panel"));
        state["products"].as_array_mut().unwrap().push(json!({"id":"exact","name":"SSB / 가방","variants":[{"id":"exact-v"}]}));
        assert_eq!(decide("SSB가방 2EA",&state,"").product_id.as_deref(),Some("exact"));
        assert_eq!(decide("SS-B 가방 2EA",&state,"").product_id.as_deref(),Some("bag"));
        assert!(decide("S S B 가방 2EA",&state,"").product_id.is_none());
    }
    #[test]
    fn order_analysis_recognizes_ssb_in_a_multi_recipient_order(){
        let state=json!({"products":[
            {"id":"bag","name":"SS-B / 가방","variants":[{"id":"bag-v"}]},
            {"id":"stand","name":"BD 705 / 보면대","variants":[{"id":"stand-v"}]}
        ],"aliases":[],"clients":[]});
        let raw=concat!("안녕하세요 발주입니다\n\n",
            "반도 SSB가방    2EA\n수령자: 김가상    010-0000-0000\n",
            "서울특별시 중구 가상로 12\n택배 선불\n\n",
            "반도 705 보면대    1EA\n수령자: 이가상    010-0000-0001\n",
            "서울특별시 종로구 가상길 50\n택배 선불입니다.");
        let result=super::super::execute("analyze_order",json!({"raw":raw,"state":state})).unwrap();
        let rows=result["recipients"].as_array().unwrap();
        assert_eq!(rows.len(),2,"{result}");
        let bag=rows[0]["items"].as_array().unwrap().iter()
            .find(|item|item["productId"]=="bag").expect(&result.to_string());
        assert_eq!(bag["variantId"],"bag-v","{result}");
        assert_eq!(bag["quantity"],2,"{result}");
        assert!(rows[1]["items"].as_array().unwrap().iter()
            .any(|item|item["productId"]=="stand"&&item["quantity"]==1),"{result}");
    }
    #[test]
    fn prepared_catalog_shares_model_terms_in_original_order_and_verified_set(){
        // Original lexical rule equivalence at first matches, rejected
        // right/left boundaries and overlapping potential tokens.
        let numeric=Regex::new(r"(?i)(?:BD[\s-]*)?(\d{3})(?:\b|$)").unwrap();
        let competing=Regex::new(r"(?i)(?:^|[\s(/])(?:BD\s*[- ]*)?(?:[A-Z]{1,7}[- ]?\d+|\d{3}(?:-\d+)?)(?:\b|\s|$)").unwrap();
        for raw in ["709 100개","BD-709 2개","7090 709","A709 709","709개 710","١٢٣٤ 709",
            "12345", "BD 1234","A123개 B456","BD A123개 B456","ABC123-4개","(123)","지휘자용 보면대 123개"]{
            let old=numeric.captures(raw).and_then(|c|{
                let whole=c.get(0)?;
                let span=(whole.start(),whole.end());
                is_boundary(raw,span.0,span.1).then_some((c.get(1)?.as_str(),span))
            });
            let mut deps=Vec::new();
            assert_eq!(numeric_family_reference(raw,&mut deps),old,"{raw}");
            assert_eq!(semantic_competing_code(raw,&mut Vec::new()),competing.is_match(raw),"{raw}");
        }
        let mut deps=Vec::new();
        assert_eq!(numeric_family_reference("709 100개",&mut deps),Some(("709",(0,3))));
        assert!(deps.iter().all(|&(_,end)|end<=4));

        let state=json!({"products":[
            {"id":"a","name":"BD GT-1 / 기타 거치대"},
            {"id":"b","name":"GT-1 / 화이트"},
            {"id":"c","name":"bd-709 / 타공 상판","category":"보면대"},
            {"id":"d","name":"BD 709-1 / 무타공 상판","category":"보면대"},
            {"id":"e","name":"한글 모델"},
            {"id":"f","name":""},
            {"id":"g","name":"BD","active":false},
            {"id":"h","name":"BD-BD GT-1"}
        ],"aliases":[]});
        let catalog=Catalog::new(&state);
        let expected=catalog.ps.iter().flat_map(|p|model_names(p)).collect::<Vec<_>>();
        assert_eq!(catalog.models().collect::<Vec<_>>(),
            expected.iter().map(String::as_str).collect::<Vec<_>>());
        assert!(catalog.verified.contains("709"));
        let a=collect_prepared("709 2개",&state,"",&catalog);
        let b=collect_prepared("709 민판 1개",&state,"",&catalog);
        assert!(Arc::ptr_eq(&catalog.verified,&a.verified));
        assert!(Arc::ptr_eq(&a.verified,&b.verified));
        drop(catalog);
        assert!(a.verified.contains("709"));
        assert_eq!(decision_json(&evaluate("709 민판 1개",&b)),
            decision_json(&decide("709 민판 1개",&state,"")));
    }
    #[test]
    fn prepared_catalog_indexes_preserve_scan_order_and_identity(){
        let state=json!({"products":[
            {"id":"a","name":"BD GT-1 / 블랙","variants":[{"id":"a-v","color":"Black"}]},
            {"id":"b","name":"GT-1 / 화이트","variants":[{"id":"b-v","color":"White"}]},
            {"id":"c","name":"GT-2","active":false},
            {"id":"d","name":"GT-3","variants":[]}
        ],"aliases":[{"id":"x","text":"가상별칭","productId":"d"},
            {"id":"y","text":"삭제상품","productId":"c"}]});
        let catalog=Catalog::new(&state);
        for raw in ["GT-1 W","BD GT-1 BK","GT-1 화이트 가상별칭","삭제상품"]{
            let pool=collect_prepared(raw,&state,"",&catalog);
            let expected=pool.color_hints.iter().flat_map(|h|
                catalog.ps.iter().copied().filter(move |p|model_names(p).iter()
                    .any(|name|model_key(name)==model_key(&h.base)))
                    .map(move |p|(str_field(p,"id"),h.span))).collect::<Vec<_>>();
            assert_eq!(pool.color_codes.iter().map(|e|(str_field(e.p,"id"),e.span))
                .collect::<Vec<_>>(),expected);
            assert_eq!(pool.aliases.iter().map(|a|str_field(a.product,"id")).collect::<Vec<_>>(),
                if raw.contains("가상별칭"){vec!["d"]}else{vec![]});
            assert_eq!(decision_json(&evaluate(raw,&pool)),decision_json(&decide(raw,&state,"")));
        }
    }
    #[test]
    fn product_rank_preserves_ties_and_explicit_constraints(){
        let state=json!({"products":[
            {"id":"a","name":"GT-1","variants":[{"id":"black","color":"Black"}]},
            {"id":"b","name":"GT-1","variants":[{"id":"white","color":"White"}]}
        ],"aliases":[]});
        let raw="GT-1 화이트";
        let pool=collect(raw,&state,"");
        let decision=evaluate_with_trace(raw,&pool,true);
        assert_eq!(decision.product_id.as_deref(),Some("b"));
        let trace=decision.trace.as_ref().unwrap();
        assert!(trace.iter().any(|c|c["productId"]=="a"&&c["colorCompatible"]==false));
        assert!(trace.iter().any(|c|c["productId"]=="b"&&c["selectedIdentity"]==true));
        let tie=evaluate("GT-1",&collect("GT-1",&state,""));
        assert!(tie.product_id.is_none());
        assert!(decision_json(&tie).get("decisionTrace").is_none());
    }
    #[test]
    fn collected_candidate_families_cover_evaluated_identities(){
        let state=json!({"products":[
            {"id":"a","name":"GT-1","brandId":"brand","variants":[]},
            {"id":"b","name":"GT-2","brandId":"brand","variants":[]},
            {"id":"c","name":"BD CONDUCTOR / 지휘자 보면대","category":"보면대","variants":[]},
            {"id":"d","name":"BD 709","category":"보면대",
                "variants":[{"id":"white","color":"White"}]}
        ],"brands":[{"id":"brand","name":"SyntheticBrand"}],
        "aliases":[{"id":"alias","text":"GT-1","productId":"b"}]});
        for (raw,family,expected) in [
            ("GT-1 2개","name","a"),
            ("GT-1 2개","alias","b"),
            ("지휘용 악보 스탠드","semantic","c"),
            ("709W","color","d"),
            ("SyntheticBrand","brand","a"),
        ]{
            let pool=collect(raw,&state,"");
            let names=pool.names.iter().map(|e|str_field(e.p,"id")).collect::<HashSet<_>>();
            let aliases=pool.aliases.iter().map(|a|str_field(a.product,"id")).collect::<HashSet<_>>();
            let semantics=pool.semantic.iter().map(|e|str_field(e.p,"id")).collect::<HashSet<_>>();
            let colors=pool.color_codes.iter().map(|e|str_field(e.p,"id")).collect::<HashSet<_>>();
            let brands=pool.branded.iter().map(|p|str_field(p,"id")).collect::<HashSet<_>>();
            let selected_family=match family{
                "name"=>&names,"alias"=>&aliases,"semantic"=>&semantics,"color"=>&colors,_=>&brands
            };
            assert!(selected_family.contains(expected),"missing collected family {family}");
            let all=names.into_iter().chain(aliases).chain(semantics).chain(colors).chain(brands)
                .collect::<HashSet<_>>();
            let decision=evaluate(raw,&pool);
            assert!(decision.product_id.as_deref().is_none_or(|id|all.contains(id)));
            assert!(decision.candidates.iter().all(|c|c["productId"].as_str().is_some_and(|id|all.contains(id))));
        }
    }
    #[test]
    fn collected_catalog_hypotheses_keep_competing_name_and_alias_before_selection(){
        let state=json!({"products":[
            {"id":"a","name":"GT-1","variants":[]},
            {"id":"b","name":"GT-2","variants":[]}
        ],"aliases":[{"id":"alias","text":"GT-1","productId":"b"}]});
        let batch=collect("GT-1 2개",&state,"");
        assert!(batch.names.iter().any(|e|str_field(e.p,"id")=="a"));
        assert!(batch.aliases.iter().any(|a|str_field(a.product,"id")=="b"));
        let decision=evaluate("GT-1 2개",&batch);
        assert_eq!(decision.kind,"NAME");
        assert_eq!(decision.product_id.as_deref(),Some("a"));
        assert!(decision.reason.as_deref().is_some_and(|r|r.contains("별칭으로 등록")));
        assert!(batch.names.iter().any(|e|str_field(e.p,"id")=="a"));
        assert!(batch.aliases.iter().any(|a|str_field(a.product,"id")=="b"));
        assert_eq!(decision_json(&decision),decision_json(&evaluate("GT-1 2개",&batch)));
    }
    #[test]
    fn repeated_registered_terms_and_aliases_preserve_each_occurrence(){
        let state=json!({"products":[
            {"id":"a","name":"GT-1","variants":[]},
            {"id":"b","name":"GT-2","variants":[]}
        ],"aliases":[{"id":"alias","text":"별칭가상","productId":"b"}]});
        let raw="😀 GT-1 / 별칭가상 / GT-1 / 별칭가상 / GT-10";
        let pool=collect(raw,&state,"");
        let literal=raw.match_indices("GT-1").filter(|(i,_)|!raw[i+4..].starts_with('0'))
            .map(|(i,_)|(i,i+4)).collect::<HashSet<_>>();
        assert_eq!(pool.names.iter().filter(|e|str_field(e.p,"id")=="a")
            .map(|e|e.span).collect::<HashSet<_>>(),literal);
        let aliases=raw.match_indices("별칭가상").map(|(i,t)|(i,i+t.len())).collect::<Vec<_>>();
        assert_eq!(pool.aliases.len(),1);
        assert_eq!(pool.aliases[0].spans,aliases);
        let first=decision_json(&evaluate(raw,&pool));
        assert_eq!(first["match"]["kind"],"CONFLICT");
        assert_eq!(pool.aliases[0].spans,aliases);
        assert_eq!(pool.names.iter().filter(|e|str_field(e.p,"id")=="a")
            .map(|e|e.span).collect::<HashSet<_>>(),literal);
        let repeated=collect("GT-1 / GT-1",&state,"");
        assert_eq!(evaluate("GT-1 / GT-1",&repeated).product_id.as_deref(),Some("a"));
    }
    #[test]
    fn dealer_alias_scope_does_not_erase_independent_common_occurrence(){
        let state=json!({"products":[
            {"id":"a","name":"GT-1","variants":[]},
            {"id":"b","name":"GT-2","variants":[]}
        ],"aliases":[{"id":"local","text":"가상별칭","productId":"a","clientId":"dealer"},
            {"id":"common","text":"가상별칭","productId":"b"},
            {"id":"independent","text":"다른별칭","productId":"b"}]});
        assert_eq!(decide("가상별칭",&state,"dealer").product_id.as_deref(),Some("a"));
        let decision=decide("가상별칭 다른별칭",&state,"dealer");
        assert_eq!(decision.kind,"CONFLICT");
        assert!(decision.product_id.is_none());
        assert_eq!(decision.candidates.len(),2);
    }
    #[test]
    fn independent_alias_warning_survives_another_alias_conflict(){
        let state=json!({"products":[
            {"id":"a","name":"GT-1","variants":[]},
            {"id":"b","name":"GT-2","variants":[]},
            {"id":"c","name":"GT-3","variants":[]}
        ],"aliases":[{"id":"bad","text":"GT-1","productId":"b"},
            {"id":"other","text":"가상별칭","productId":"c"}]});
        let raw="GT-1 가상별칭";
        let d=decide(raw,&state,"");
        assert_eq!(d.kind,"CONFLICT");
        assert!(d.product_id.is_none());
        assert!(decision_json(&d)["aliasRegistrationWarning"].as_str()
            .is_some_and(|s|s.contains("GT-1")&&s.contains("GT-2")));
    }
    #[test]
    fn complete_registered_model_is_not_replaced_by_bare_family_default(){
        let state:Value=serde_json::from_str(include_str!(
            "../../../../../crates/bando-data-access/resources/state-seed.json"
        )).expect("catalog");
        for profile in super::super::weights::EXPERIMENTS{
            let raw="BD 708 BR";
            let decision=evaluate_with_profile(raw,&collect(raw,&state,""),false,profile);
            assert_eq!(decision.product_id.as_deref(),Some("bando-site-40"),"{}",profile.id);
        }
    }
    #[test]
    fn explicit_colors_compete_without_vocabulary_or_hint_order(){
        let state=json!({"products":[
            {"id":"a","name":"GT-1","defaultColor":"Black","variants":[{"id":"black","color":"Black"}]},
            {"id":"b","name":"GT-1","defaultColor":"White","variants":[{"id":"white","color":"White"}]},
            {"id":"c","name":"GT-2","defaultColor":"Black","variants":[{"id":"v","color":"Black"}]}
        ],"aliases":[]});
        for raw in ["GT-1 블랙 화이트","GT-1 화이트 블랙","GT-1 BK GT-1 W"]{
            let d=decide(raw,&state,"");
            assert!(d.color_conflict,"{raw}");
            assert!(d.product_id.is_none(),"{raw}");
            assert!(d.variant_id.is_none(),"{raw}");
            assert_eq!(d.candidates.len(),2,"{raw}");
        }
        let d=decide("GT-2 블랙 화이트",&state,"");
        assert!(d.color_conflict);
        assert_eq!(d.product_id.as_deref(),Some("c"));
        assert!(d.variant_id.is_none());
        let words=vec![("Rose Gold".into(),(0,9)),("Gold".into(),(5,9))];
        assert_eq!(explicit_color(&words,&[]),(Some("Rose Gold".into()),false));
        let d=decide("GT-1 검정 블랙",&state,"");
        assert!(!d.color_conflict);
        assert_eq!(d.product_id.as_deref(),Some("a"));
    }
    #[test]
    fn automatic_sale_variant_requires_unique_compatible_unit(){
        let single=json!({"variants":[{"id":"v","color":"Black"}]});
        assert_eq!(single_sale_variant(&single,None).map(|v|str_field(v,"id")),Some("v"));
        assert!(single_sale_variant(&single,Some("White")).is_none());
        assert!(single_sale_variant(&single,Some("Black")).is_some());
        let configurable=json!({"requiresOption":true,"variants":[{"id":"v","color":"Black"}]});
        assert!(single_sale_variant(&configurable,Some("Black")).is_none());
        let multiple=json!({"variants":[{"id":"v","color":"Black"},{"id":"w","color":"White"}]});
        assert!(single_sale_variant(&multiple,Some("Black")).is_none());
    }
    #[test]
    fn type_evidence_cannot_bridge_model_code_boundary() {
        for (input,type_key,other) in [
            ("BD-LP-WA A타입","a타입","b타입"),
            ("BD-LP-WA B타입","b타입","a타입"),
            ("BD-LP-WA A 타입","a타입","b타입"),
            ("BD-LP-WA B 타입","b타입","a타입"),
            ("BD-LP-WA 타입A","a타입","b타입"),
            ("BD-LP-WA 타입B","b타입","a타입"),
            ("BD-LP-WA 타입: B","b타입","a타입"),
        ] {
            let result=qualifiers(input);
            assert!(result.contains(type_key),"type missing: {input}");
            assert!(!result.contains(other),"false type created: {input}");
        }
        // With no separator, an A suffix in the model code must not be
        // converted into an option token at the start of the next word.
        let compact=qualifiers_with_model_boundaries("BD-LP-WA타입B",&[(0,"BD-LP-WA".len())]);
        assert!(!compact.contains("a타입"));
        assert!(compact.contains("b타입"));
        assert_eq!(qualifiers("709 무타공").contains("비타공상판"),true);
    }

    #[test]
    fn b_type_is_not_black_but_true_color_abbreviations_remain_valid() {
        let state:Value=serde_json::from_str(include_str!(
            "../../../../../crates/bando-data-access/resources/state-seed.json"
        )).expect("catalog");
        let ps=products(&state);
        for input in ["BD-LP-WA B타입","BD-LP-WA B 타입",
            "BD-LP-WA B형","BD-LP-WA B Type",
            "709B타입","709 B 타입"] {
            assert!(code_color_hint(input,&ps).is_none(),
                "type designation cannot become a color code: {input}");
        }
        for input in ["709 B","709BK","BD-LP-WA BK"] {
            assert_eq!(
                code_color_hint(input,&ps).map(|(_,color,_)|color),
                Some("Black".to_owned()),"real color code must work: {input}"
            );
        }
    }
}
