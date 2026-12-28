//! Source-bound, read-only text evidence. No recommendation or assignment here.
use regex::Regex;
use serde_json::{json,Value};
use std::{collections::HashSet,sync::OnceLock};
use super::{category_evidence::CategoryEvidence,model::model_key};

fn compact_code(text:&str)->String{
    model_key(text).chars().filter(|c|c.is_ascii_alphanumeric()).collect()
}
pub fn input_codes(raw:&str)->Vec<String>{
    static QUANTITY:OnceLock<Regex>=OnceLock::new();
    static MODEL:OnceLock<Regex>=OnceLock::new();
    let trimmed=QUANTITY.get_or_init(||Regex::new(r"(?i)\s+\d+\s*(?:ea|pcs|개|대|세트)\s*$").expect("quantity suffix")).replace(raw,"");
    let re=MODEL.get_or_init(||Regex::new(r"(?i)[A-Z0-9]+(?:-[A-Z0-9]+)*").expect("model tokens"));
    let words=re.find_iter(&trimmed)
        .map(|m|m.as_str().to_uppercase())
        .filter(|s| !["EA","PCS","BANDO"].contains(&s.as_str()))
        .collect::<Vec<_>>();
    let mut seen=HashSet::new();
    let mut output=Vec::new();
    for i in 0..words.len(){
        for n in 1..=3.min(words.len()-i){
            let token=words[i..i+n].join("");
            let key=compact_code(&token);
            if key.len()>=2 && key.len()<=32 &&
                (key.chars().any(|c|c.is_ascii_digit())||key.len()>=3)&&
                seen.insert(key.clone()) {
                output.push(key);
            }
        }
    }
    output
}

pub struct ProductTextEvidence{
    pub categories:HashSet<String>,
    pub codes:Vec<String>,
    pub descriptors:HashSet<String>,
    pub generic:bool,
}
impl ProductTextEvidence{
    pub fn new(raw:&str,category:&CategoryEvidence)->Self{
        static QUANTITY:OnceLock<Regex>=OnceLock::new();
        static WORDS:OnceLock<Regex>=OnceLock::new();
        let categories=category.matching(raw);
        let codes=input_codes(raw);
        let remainder=category.residual(raw,&categories);
        let descriptors=WORDS.get_or_init(||Regex::new(r"[가-힣]{2,}").unwrap())
            .find_iter(&remainder).map(|w|w.as_str().to_owned()).collect();
        let category_text=QUANTITY.get_or_init(||Regex::new(r"(?i)\s*\d+\s*(?:ea|pcs|개|대|세트)\s*$").unwrap()).replace(raw,"");
        let generic=category.generic(&category_text);
        Self{categories,codes,descriptors,generic}
    }
    pub fn wire(&self,raw:&str,revision:&Value)->Value{
        let mut categories=self.categories.iter().collect::<Vec<_>>();
        categories.sort();
        let mut descriptors=self.descriptors.iter().collect::<Vec<_>>();
        descriptors.sort();
        json!({"raw":raw,"catalogRevision":revision,"categories":categories,
            "codes":self.codes,"descriptors":descriptors,"generic":self.generic})
    }
    // Draft evidence may be reused only for the same expression and catalog
    // revision. Missing/stale evidence is recomputed against current state.
    pub fn from_wire(wire:&Value,raw:&str,revision:&Value)->Option<Self>{
        if !(revision.is_u64()||revision.as_str().is_some_and(|s|!s.trim().is_empty()))||
            &wire["catalogRevision"]!=revision || wire["raw"].as_str()!=Some(raw){return None;}
        let strings=|key:&str|->Option<Vec<String>>{
            wire[key].as_array()?.iter().map(|v|v.as_str().map(str::to_owned)).collect()
        };
        Some(Self{categories:strings("categories")?.into_iter().collect(),
            codes:strings("codes")?,descriptors:strings("descriptors")?.into_iter().collect(),
            generic:wire["generic"].as_bool()?})
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn text_evidence_reuse_requires_exact_source_and_revision(){
        let cat=CategoryEvidence::new(&json!({"categories":[{"id":"c","name":"새 분류"}]}));
        let original=ProductTextEvidence::new("새 분류 3개",&cat);
        let wire=original.wire("새 분류 3개",&json!(17));
        let reused=ProductTextEvidence::from_wire(&wire,"새 분류 3개",&json!(17)).unwrap();
        assert_eq!(reused.categories,original.categories);
        assert_eq!(reused.codes,original.codes);
        assert_eq!(reused.descriptors,original.descriptors);
        assert_eq!(reused.generic,original.generic);
        assert!(ProductTextEvidence::from_wire(&wire,"새 분류 4개",&json!(17)).is_none());
        assert!(ProductTextEvidence::from_wire(&wire,"새 분류 3개",&json!(18)).is_none());
        assert!(ProductTextEvidence::from_wire(&wire,"새 분류 3개",&Value::Null).is_none());
    }
}
