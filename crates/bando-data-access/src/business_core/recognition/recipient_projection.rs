//! Pure recipient input projection and original-source restoration.
use super::{DocumentSpan,SourceGeometry};
use serde_json::{Value,json};
use std::borrow::Cow;
use std::collections::HashMap;

#[derive(Clone,Copy,Debug)]
struct Piece{local:usize,original:usize,len:usize}
pub(super) struct Projection<'a>{
    original:&'a str,
    text:Cow<'a,str>,
    pieces:Vec<Piece>,
}
impl<'a> Projection<'a>{
    pub(super) fn new(geometry:&SourceGeometry<'a>,spans:&[DocumentSpan])->Result<Self,String>{
        let raw=geometry.raw;
        if spans.is_empty(){return Ok(Self{original:raw,text:Cow::Borrowed(raw),pieces:Vec::new()});}
        let mut ranges=spans.to_vec();
        ranges.sort_unstable();
        for s in &ranges{
            if s.start>=s.end||raw.get(s.start..s.end).is_none(){return Err("송하인 격리 좌표 오류".into());}
        }
        // Remove complete sender lines with their terminators. Preserve
        // unrelated written blank lines. On a mixed line remove only the
        // sender span and its adjacent separator at the line edge.
        for line in &geometry.lines{
            let lo=line.start;let hi=lo+line.text.len();
            if line.text.trim().is_empty(){continue;}
            let a=lo+line.text.len()-line.text.trim_start().len();
            let b=lo+line.text.trim_end().len();
            if ranges.iter().any(|s|s.start<=a&&b<=s.end){
                ranges.push(DocumentSpan{start:lo,end:line.terminator_end});
            }else{
                let sep=|c:char|c.is_whitespace()||matches!(c,';'|'；'|'/'|'|');
                let extra=ranges.iter().filter_map(|s|{
                    if lo<=s.start&&s.end<=hi{
                        if raw[lo..s.start].chars().all(sep){
                            let tail=&raw[s.end..hi];
                            let n=tail.len()-tail.trim_start_matches(sep).len();
                            return Some(DocumentSpan{start:lo,end:s.end+n});
                        }
                        if raw[s.end..hi].chars().all(sep){
                            let before=&raw[lo..s.start];
                            return Some(DocumentSpan{start:lo+before.trim_end_matches(sep).len(),end:hi});
                        }
                    }
                    None
                }).collect::<Vec<_>>();
                ranges.extend(extra);
            }
        }
        ranges.sort_unstable();
        let mut text=String::with_capacity(raw.len());
        let mut pieces=Vec::new();
        let mut at=0;
        for s in ranges{
            if at<s.start{
                pieces.push(Piece{local:text.len(),original:at,len:s.start-at});
                text.push_str(&raw[at..s.start]);
            }
            at=at.max(s.end);
        }
        if at<raw.len(){
            pieces.push(Piece{local:text.len(),original:at,len:raw.len()-at});
            text.push_str(&raw[at..]);
        }
        Ok(Self{original:raw,text:Cow::Owned(text),pieces})
    }
    pub(super) fn text(&self)->&str{&self.text}
    // Only spans fully retained in one original piece can participate in
    // recipient analysis. Removed sender material never reenters it.
    pub(super) fn project_spans(&self,spans:&[DocumentSpan])->Vec<DocumentSpan>{
        if matches!(&self.text,Cow::Borrowed(_)){return spans.to_vec();}
        spans.iter().filter_map(|s|{
            let p=self.pieces.iter().find(|p|p.original<=s.start&&s.end<=p.original+p.len)?;
            Some(DocumentSpan{start:p.local+s.start-p.original,end:p.local+s.end-p.original})
        }).collect()
    }
    fn byte(&self,at:usize,end:bool)->Result<usize,String>{
        if at>self.text.len()||!self.text.is_char_boundary(at){return Err("분석 좌표 오류".into());}
        let found=if end&&at>0{self.pieces.iter().find(|p|p.local<at&&at<=p.local+p.len)}
            else{self.pieces.iter().find(|p|p.local<=at&&at<p.local+p.len)};
        if let Some(p)=found{return Ok(p.original+at-p.local);}
        if at==self.text.len(){return Ok(self.pieces.last().map_or(0,|p|p.original+p.len));}
        Err("원문 좌표 연결 실패".into())
    }
    fn local_byte(geometry:&SourceGeometry<'_>,v:u64)->Result<usize,String>{
        geometry.utf16_boundaries.binary_search_by_key(&(v as usize),|&(_,u)|u)
            .ok().map(|i|geometry.utf16_boundaries[i].0).ok_or_else(||"UTF-16 분석 좌표 오류".into())
    }
    fn unit(&self,local:&SourceGeometry<'_>,original:&SourceGeometry<'_>,v:u64,end:bool)->Result<u64,String>{
        Ok(original.utf16(self.byte(Self::local_byte(local,v)?,end)?) as u64)
    }
    // A source used by the UI or learning labels must remain contiguous
    // in the original. Refuse a crossing evidence span instead of
    // fabricating a link over removed sender text.
    fn span(&self,v:&mut Value,local:&SourceGeometry<'_>,original:&SourceGeometry<'_>,
        strict:bool)->Result<(),String>{
        let Some(a)=v["start"].as_u64()else{return Ok(());};
        let b=v["end"].as_u64();
        let a_byte=Self::local_byte(local,a)?;
        let original_a=self.byte(a_byte,false)?;
        if let Some(b)=b{
            let b_byte=Self::local_byte(local,b)?;
            if b_byte<a_byte{return Err("역순 분석 근거".into());}
            let original_b=if b_byte==a_byte{original_a}else{self.byte(b_byte,true)?};
            if strict&&original_b-original_a!=b_byte-a_byte{
                return Err("송하인 격리 경계를 가로지르는 근거; 원문 확인 필요".into());
            }
            if strict&&v["text"].as_str().is_some_and(|text|
                self.original.get(original_a..original_b)!=Some(text)){
                return Err("원문 근거 텍스트 불일치".into());
            }
            v["end"]=json!(original.utf16(original_b));
        }
        v["start"]=json!(original.utf16(original_a));
        Ok(())
    }
    fn source(&self,v:&mut Value,local:&SourceGeometry<'_>,original:&SourceGeometry<'_>,
        ids:&mut HashMap<String,String>)->Result<(),String>{
        let old=v["id"].as_str().or_else(||v["anchorId"].as_str()).map(str::to_owned);
        self.span(v,local,original,true)?;
        if let Some(old)=old{
            let parts=old.split(':').collect::<Vec<_>>();
            if parts.len()==3&&parts[1].parse::<u64>().is_ok()&&parts[2].parse::<u64>().is_ok(){
                if let (Some(a),Some(b))=(v["start"].as_u64(),v["end"].as_u64()){
                    ids.insert(old.clone(),format!("{}:{a}:{b}",parts[0]));
                }
            }
        }
        if v.get("line").is_some(){
            let pos=Self::local_byte(original,v["start"].as_u64().ok_or("원문 위치 누락")?)?;
            let line=original.lines.partition_point(|l|l.start<=pos).saturating_sub(1);
            v["line"]=json!(line);v["paragraph"]=json!(original.lines[line].paragraph);
        }
        Ok(())
    }
    pub(super) fn restore(&self,result:&mut Value,local:&SourceGeometry<'_>,original:&SourceGeometry<'_>)->Result<(),String>{
        if matches!(&self.text,Cow::Borrowed(_)){return Ok(());}
        let mut ids=HashMap::new();
        if let Some(rows)=result.get_mut("recipients").and_then(Value::as_array_mut){
            for row in rows{
                if let Some(e)=row.get_mut("evidence"){self.source(e,local,original,&mut ids)?;}
                for key in ["sources","candidates"]{
                    if let Some(sources)=row.get_mut(key).and_then(Value::as_array_mut){
                        for source in sources{self.source(source,local,original,&mut ids)?;}
                    }
                }
                if let Some(items)=row.get_mut("items").and_then(Value::as_array_mut){
                    for item in items{
                        if let Some(old)=item["id"].as_str(){
                            let parts=old.split(':').collect::<Vec<_>>();
                            if parts.len()==4&&parts[0]=="recognition"&&parts[1]=="item"{
                                let offset=parts[2].parse::<u64>().map_err(|_|"상품 ID 좌표 오류")?;
                                let start=self.unit(local,original,offset,false)?;
                                ids.insert(old.to_owned(),format!("recognition:item:{start}:{}",parts[3]));
                            }
                        }
                        if let Some(sources)=item.get_mut("sources").and_then(Value::as_array_mut){
                            for source in sources{self.source(source,local,original,&mut ids)?;}
                        }
                    }
                }
            }
        }
        if let Some(candidates)=result.get_mut("candidates").and_then(Value::as_array_mut){
            for c in candidates{self.source(c,local,original,&mut ids)?;}
        }
        if let Some(decisions)=result.get_mut("recipientOwnerTrace").and_then(|v|v.get_mut("decisions"))
            .and_then(Value::as_array_mut){
            for d in decisions{
                for key in ["source","selectedAnchor"]{
                    if let Some(v)=d.get_mut(key){self.span(v,local,original,true)?;}
                }
                if let Some(c)=d.get_mut("candidates").and_then(Value::as_array_mut){
                    for v in c{if let Some(a)=v.get_mut("anchor"){self.span(a,local,original,true)?;}}
                }
            }
        }
        // Source anchors remain original UTF-16. Learning line/scalar/
        // paragraph are deliberately left in the recipient-only geometry.
        if let Some(structure)=result.get_mut("documentStructure"){
            for key in ["slots","structuralSlots","repeats"]{
                if let Some(slots)=structure.get_mut(key).and_then(Value::as_array_mut){
                    for slot in slots{
                        self.span(slot,local,original,false)?;
                        if key=="slots"{
                            if let Some(nested)=slot["structuralSource"]["nested"].as_array_mut(){
                                for source in nested{
                                    for (field,end) in [("end",true),("parentStart",false),("parentEnd",true)]{
                                        let at=source[field].as_u64().ok_or("종속 원문 좌표 누락")?;
                                        source[field]=json!(self.unit(local,original,at,end)?);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        if let Some(evidence)=result.get_mut("documentStructure").and_then(|v|v.get_mut("learningSourceEvidence")){
            for key in ["occurrences","boundaries"]{
                if let Some(sources)=evidence.get_mut(key).and_then(Value::as_array_mut){
                    for source in sources{self.span(source,local,original,false)?;}
                }
            }
            if let Some(relations)=evidence.get_mut("relations").and_then(Value::as_array_mut){
                for relation in relations{
                    for key in ["source","target"]{self.span(&mut relation[key],local,original,false)?;}
                }
            }
        }
        if let Some(inputs)=result.get_mut("competitionInputs").and_then(Value::as_array_mut){
            for input in inputs{
                self.span(&mut input["source"],local,original,true)?;
                if let Some(targets)=input["targets"].as_array_mut(){
                    for target in targets{
                        self.span(target,local,original,true)?;
                        if let Some(members)=target.get_mut("structuralMembers").and_then(Value::as_array_mut){
                            for member in members{self.span(member,local,original,true)?;}
                        }
                    }
                }
            }
        }
        if let Some(trace)=result.get_mut("decisionTrace").and_then(|v|v.get_mut("entries"))
            .and_then(Value::as_array_mut){
            for entry in trace{self.trace(entry,local,original)?;}
        }
        rewrite_ids(result,&ids);
        Ok(())
    }
    fn trace(&self,v:&mut Value,local:&SourceGeometry<'_>,original:&SourceGeometry<'_>)->Result<(),String>{
        if let Some(obj)=v.as_object_mut(){
            let local_product=obj.get("kind").and_then(Value::as_str)==Some("productCandidates");
            for (key,value) in obj.iter_mut(){
                if key.ends_with("Byte"){
                    if let Some(at)=value.as_u64(){*value=json!(self.byte(at as usize,key=="endByte")?);}
                }else if local_product&&key=="candidates"{
                    // SKU diagnostics are relative to the product probe.
                    continue;
                }else if matches!(key.as_str(),"baseSpans"|"nextSpans"){
                    if let Some(rows)=value.as_array_mut(){
                        for row in rows{
                            if let Some(a)=row.as_array_mut().filter(|a|a.len()>=4){
                                let start=a[2].as_u64().unwrap_or(0);let end=a[3].as_u64().unwrap_or(0);
                                if start!=0||end!=0{
                                    a[2]=json!(self.unit(local,original,start,false)?);
                                    a[3]=json!(self.unit(local,original,end,true)?);
                                }
                            }
                        }
                    }
                }else if key=="sources"{
                    if let Some(a)=value.as_array_mut(){
                        for n in a{if let Some(at)=n.as_u64(){*n=json!(self.byte(at as usize,false)?);}}
                    }
                }else if key=="lostRelations"{
                    if let Some(rows)=value.as_array_mut(){
                        for row in rows{
                            if let Some(a)=row.as_array_mut(){
                                for n in a{if let Some(at)=n.as_u64(){*n=json!(self.byte(at as usize,false)?);}}
                            }
                        }
                    }
                }else{self.trace(value,local,original)?;}
            }
        }else if let Some(a)=v.as_array_mut(){for n in a{self.trace(n,local,original)?;}}
        Ok(())
    }
}
fn rewrite_ids(v:&mut Value,ids:&HashMap<String,String>){
    if let Some(obj)=v.as_object_mut(){
        for (k,value) in obj.iter_mut(){
            if matches!(k.as_str(),"id"|"anchorId"|"itemId"|"targetId"){
                if let Some(next)=value.as_str().and_then(|s|ids.get(s)){*value=json!(next);}
            }else if k=="unassigned"{
                if let Some(a)=value.as_array_mut(){
                    for n in a{if let Some(next)=n.as_str().and_then(|s|ids.get(s)){*n=json!(next);}}
                }
            }else if !matches!(k.as_str(),"productCandidates"|"match"){rewrite_ids(value,ids);}
        }
    }else if let Some(a)=v.as_array_mut(){for n in a{rewrite_ids(n,ids);}}
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn projection_restores_nested_source_provenance_without_changing_local_geometry(){
        let raw="송하인\n가 ABC DEF";
        let start=raw.find('가').unwrap();
        let original=SourceGeometry::new(raw);
        let p=Projection::new(&original,&[DocumentSpan{start:0,end:start-1}]).unwrap();
        assert_eq!(p.text(),"가 ABC DEF");
        let mut result=json!({"documentStructure":{"slots":[
            {"start":2,"line":0,"scalar":2,"paragraph":0,"structuralSource":{"nested":[]}},
            {"start":6,"line":0,"scalar":6,"paragraph":0,"structuralSource":{"nested":[
                {"end":9,"parentStart":2,"parentEnd":9,"role":4}]}}] }});
        let local=SourceGeometry::new(p.text());
        p.restore(&mut result,&local,&original).unwrap();
        let slots=&result["documentStructure"]["slots"];
        let prefix=raw[..start].encode_utf16().count();
        assert_eq!(slots[0]["start"],json!(prefix+2));
        assert_eq!(slots[1]["start"],json!(prefix+6));
        assert_eq!(slots[1]["scalar"],6);
        assert_eq!(slots[1]["structuralSource"]["nested"][0],
            json!({"end":prefix+9,"parentStart":prefix+2,"parentEnd":prefix+9,"role":4}));
    }
    #[test]
    fn projection_preserves_blank_lines_and_original_utf16(){
        let raw="😀김가상\r\n가상악기사\r\n\r\n010-2345-6789";
        let start=raw.find("가상악기사").unwrap();
        let original=SourceGeometry::new(raw);
        let p=Projection::new(&original,&[DocumentSpan{start,end:start+"가상악기사".len()}]).unwrap();
        assert_eq!(p.text(),"😀김가상\r\n\r\n010-2345-6789");
        let local=SourceGeometry::new(p.text());
        let at=p.text().find("010").unwrap();
        assert_eq!(p.unit(&local,&original,local.utf16(at) as u64,false).unwrap(),
            original.utf16(raw.find("010").unwrap()) as u64);
        let mut cross=json!({"start":0,"end":local.utf16(p.text().len())});
        assert!(p.span(&mut cross,&local,&original,true).is_err());
    }
}
