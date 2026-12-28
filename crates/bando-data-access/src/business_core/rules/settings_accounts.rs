//! One native settings-account rule for both the React Tauri command and
//! the isolated egui settings editor. UI and persistence do not duplicate it.
use serde_json::{json,Value};
use std::collections::{HashMap,HashSet};
type Finding=(Vec<String>,Value,String);

#[path="sales_channel_platform.rs"]
mod sales_channel_platform;
pub use sales_channel_platform::{sales_channel_platform_key,platform_allowed_for_transaction,CURRENT_PLATFORMS};


pub fn validate(state: &Value) -> Result<(), String> {
    diagnostics(state).into_iter().next().map_or(Ok(()),|(_,_,message)|Err(message))
}

/// Optional client directory links use the existing independent registries.
pub fn validate_client_directory(settings:&Value,client:&Value)->Result<(),String>{
    let exists=|key:&str,id:&str|settings[key].as_array().is_some_and(|rows|
        rows.iter().any(|row|row["id"].as_str()==Some(id)));
    if let Some(value)=client.get("businessAccountIds").filter(|v|!v.is_null()){
        let map=value.as_object().ok_or("사업자별 추천 계좌 형식 오류")?;
        for (business,account) in map{
            let id=account.as_str().filter(|id|!id.is_empty()).ok_or("사업자별 추천 계좌 ID 오류")?;
            if business.is_empty()||!exists("businessProfiles",business){
                return Err("거래처의 추천 계좌에 연결된 사업자가 등록되어 있지 않습니다.".into());
            }
            if !exists("accounts",id){
                return Err("거래처의 사업자별 추천 계좌가 등록되어 있지 않습니다.".into());
            }
        }
    }
    Ok(())
}

/// Complete findings. Unidentifiable and duplicate IDs cannot be exempted.
pub(crate) fn diagnostics(state:&Value)->Vec<Finding>{
    let mut out=Vec::new();
    let Some(accounts)=state["settings"]["accounts"].as_array()else{
        out.push((vec![],Value::Null,"입금 계좌 목록 형식 오류".into()));
        return out;
    };
    let mut counts=HashMap::new();
    for account in accounts{
        if let Some(id)=account["id"].as_str(){*counts.entry(id).or_insert(0usize)+=1;}
    }
    let mut ids=HashSet::new();
    for account in accounts{
        let Some(id)=account["id"].as_str()else{
            out.push((vec![],Value::Null,"계좌 ID 오류".into()));continue;
        };
        if id.is_empty()||!ids.insert(id){
            out.push((vec![],Value::Null,"입금 계좌 ID가 중복되거나 비어 있습니다.".into()));
        }
        for field in ["bank","number","holder"]{
            if account[field].as_str().unwrap_or("").trim().is_empty(){
                let key=if !id.is_empty()&&counts.get(id)==Some(&1){
                    vec!["account-field".into(),id.into(),field.into()]
                }else{vec![]};
                let evidence=match &account[field]{
                    Value::Null=>json!({"present":account.get(field).is_some()}),
                    Value::String(s)=>json!(s),
                    _=>{out.push((vec![],Value::Null,"은행명, 계좌번호, 예금주를 모두 입력한 뒤 저장하세요.".into()));continue;}
                };
                out.push((key,evidence,"은행명, 계좌번호, 예금주를 모두 입력한 뒤 저장하세요.".into()));
            }
        }
    }
    let mut check_id=|key:Vec<String>,value:&Value,message:&str|{
        if let Some(id)=value.as_str().filter(|x|!x.is_empty()){
            if !ids.contains(id){out.push((key,json!(id),message.into()));}
        }
    };
    let Some(clients)=state["clients"].as_array()else{
        out.push((vec![],Value::Null,"거래처 데이터 형식 오류".into()));return out;
    };
    let mut client_counts=HashMap::new();
    for client in clients{
        if let Some(id)=client["id"].as_str(){*client_counts.entry(id).or_insert(0usize)+=1;}
    }
    for client in clients{
        if !client["deletedAt"].is_null(){continue;}
        let key=client["id"].as_str().filter(|id|!id.is_empty()&&client_counts.get(id)==Some(&1))
            .map(|id|vec!["client-account".into(),id.into()]).unwrap_or_default();
        check_id(key,&client["preferredAccountId"],"거래처에서 사용하는 입금 계좌는 삭제할 수 없습니다. 거래처의 주 사용 계좌부터 변경하세요.");
        if let Some(map)=client["businessAccountIds"].as_object(){
            for (business,account) in map{
                let key=client["id"].as_str().filter(|id|!id.is_empty()&&client_counts.get(id)==Some(&1))
                    .map(|id|vec!["client-business-account".into(),id.into(),business.clone()]).unwrap_or_default();
                check_id(key,account,"거래처에서 사용하는 사업자별 추천 계좌는 삭제할 수 없습니다.");
            }
        }
    }
    out
}


#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn an_active_client_prevents_deletion_of_its_account() {
        let value=json!({"settings":{"accounts":[]},
            "clients":[{"preferredAccountId":"client-bank","deletedAt":null}]});
        assert!(validate(&value).unwrap_err().contains("거래처에서 사용"));
    }
    #[test]
    fn archived_clients_do_not_reserve_an_account() {
        let value=json!({"settings":{"accounts":[]},
            "clients":[{"preferredAccountId":"client-bank","deletedAt":"2026-01-01"}]});
        assert!(validate(&value).is_ok());
    }
}
