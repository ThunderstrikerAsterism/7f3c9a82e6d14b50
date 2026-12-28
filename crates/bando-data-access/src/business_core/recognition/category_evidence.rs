//! Shared category-name evidence and registered membership. The live catalog
//! never derives a product's category membership from its display name.
use serde_json::Value;
use std::collections::{HashMap,HashSet};

fn text<'a>(v:&'a Value,k:&str)->&'a str{v[k].as_str().unwrap_or("")}
fn rows<'a>(v:&'a Value,k:&str)->&'a [Value]{v[k].as_array().map(Vec::as_slice).unwrap_or(&[])}
fn key(s:&str)->String{s.chars().filter(|c|!c.is_whitespace()).flat_map(char::to_lowercase).collect()}
struct Category{label:String,display:String,parent:String}
pub struct CategoryEvidence{
    nodes:HashMap<String,Category>,
    legacy:bool,
    brands:Vec<String>,
}
impl CategoryEvidence{
    pub fn new(state:&Value)->Self{
        Self::with_membership(state, |_| true)
    }
    pub(crate) fn with_membership(state:&Value,include:impl Fn(&Value)->bool)->Self{
        let legacy=!state["categories"].is_array();
        let mut nodes=HashMap::new();
        for row in rows(state,"categories"){
            let id=text(row,"id");
            let label=key(text(row,"name"));
            if !id.is_empty()&&!label.is_empty(){
                nodes.insert(id.to_owned(),Category{label,display:text(row,"name").to_owned(),parent:text(row,"parentId").to_owned()});
            }
        }
        // Old parser inputs without a structured category array can carry
        // persisted category paths. Never override the live ID-based catalog.
        if legacy{
            for p in rows(state,"products").iter().filter(|p|include(p)){
                let mut parent=String::new();
                for part in text(p,"category").split('>').map(key).filter(|s|!s.is_empty()){
                    let id=if parent.is_empty(){part.clone()}else{format!("{parent}>{part}")};
                    nodes.entry(id.clone()).or_insert(Category{display:part.clone(),label:part,parent});
                    parent=id;
                }
            }
        }
        let mut brands=rows(state,"brands").iter().flat_map(|b|{
            let mut names=vec![key(text(b,"name")),key(text(b,"korean"))];
            names.extend(rows(b,"aliases").iter().filter_map(Value::as_str).map(key));
            names
        }).filter(|s|!s.is_empty()).collect::<Vec<_>>();
        for (id,name) in [("catalog-root:BANDOSTAND","반도스탠드"),("catalog-root:BANDOMALL","반도몰")]{
            if nodes.contains_key(id){brands.push(key(name));}
        }
        for brand in brands.clone(){
            if let Some(short)=brand.strip_suffix("스탠드"){if !short.is_empty(){brands.push(short.to_owned());}}
        }
        brands.sort_by_key(|s|std::cmp::Reverse(s.len()));
        Self{nodes,legacy,brands}
    }
    fn ancestry(&self,id:&str)->HashSet<String>{
        let mut seen=HashSet::new();
        let mut cursor=id;
        while !cursor.is_empty()&&seen.insert(cursor.to_owned()){
            let Some(node)=self.nodes.get(cursor)else{break;};
            cursor=&node.parent;
        }
        seen
    }
    pub(super) fn labels<'a>(&self,ids:impl Iterator<Item=&'a str>)->Vec<String>{
        let mut names=ids.filter_map(|id|self.nodes.get(id).map(|node|node.display.clone()))
            .collect::<Vec<_>>();
        names.sort();names.dedup();names
    }
    pub fn product_ids(&self,p:&Value)->HashSet<String>{
        let mut result=HashSet::new();
        if self.legacy{
            let id=text(p,"category").split('>').map(key).filter(|s|!s.is_empty()).collect::<Vec<_>>().join(">");
            if self.nodes.contains_key(&id){result.extend(self.ancestry(&id));}
        }else{
            for id in rows(p,"categories").iter().filter_map(Value::as_str){
                if self.nodes.contains_key(id){result.extend(self.ancestry(id));}
            }
        }
        result
    }
    pub fn matching(&self,raw:&str)->HashSet<String>{
        self.matching_observed(raw,|_,_|{})
    }
    pub(super) fn is_legacy(&self)->bool{self.legacy}
    pub(super) fn matching_observed(&self,raw:&str,mut observe:impl FnMut(usize,usize))->HashSet<String>{
        let raw=key(raw);
        let mut hits=HashSet::new();
        for (id,node) in &self.nodes{
            if id.starts_with("catalog-root:")||node.label.chars().count()<2{continue;}
            for (a,matched) in raw.match_indices(node.label.as_str()){
                observe(a,a+matched.len());
                hits.insert(id.clone());
            }
        }
        hits.iter().filter(|id|!hits.iter().any(|other|other!=*id&&
            self.ancestry(other).contains(*id))).cloned().collect()
    }
    pub fn matches(&self,ids:&HashSet<String>,product:&Value)->bool{
        !ids.is_disjoint(&self.product_ids(product))
    }
    pub fn generic(&self,raw:&str)->bool{
        let raw=key(raw);
        let mut forms=vec![raw.as_str()];
        for brand in &self.brands{
            if let Some(rest)=raw.strip_prefix(brand.as_str()){forms.push(rest);}
        }
        self.nodes.iter().any(|(id,node)|!id.starts_with("catalog-root:")&&
            forms.iter().any(|form|*form==node.label.as_str()))
    }
    pub fn residual(&self,raw:&str,ids:&HashSet<String>)->String{
        let mut raw=key(raw);
        let mut labels=ids.iter().filter_map(|id|self.nodes.get(id).map(|n|n.label.as_str())).collect::<Vec<_>>();
        labels.sort_by_key(|s|std::cmp::Reverse(s.len()));
        for label in labels{raw=raw.replace(label," ");}
        raw
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use serde_json::json;
    #[test]
    fn category_names_and_ancestry_are_data_driven(){
        let mut state=json!({"categories":[
            {"id":"a","name":"신규 악기"},
            {"id":"b","name":"현악기","parentId":"a"},
            {"id":"c","name":"관악기","parentId":"a"}],
            "products":[{"id":"p","name":"X100","category":"낡은 이름","categories":["b"]}]});
        let evidence=CategoryEvidence::new(&state);
        let p=&state["products"][0];
        assert!(evidence.matches(&evidence.matching("신규 악기 3개"),p));
        assert!(evidence.matches(&evidence.matching("신규악기 현악기 3개"),p));
        assert!(!evidence.matches(&evidence.matching("관악기"),p));
        assert!(evidence.matching("낡은 이름").is_empty());
        state["categories"][1]["name"]=json!("새로운 분류");
        let evidence=CategoryEvidence::new(&state);
        assert!(evidence.matching("현악기").is_empty());
        assert!(evidence.matches(&evidence.matching("새로운분류"),&state["products"][0]));
    }
}
