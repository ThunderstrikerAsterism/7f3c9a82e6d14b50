//! Read-only selection of persisted order identity. Never resolve current defaults.
use serde_json::Value;

#[derive(Clone,Copy,Default)]
pub(super) struct Scope<'a>{
    business:Option<&'a str>,
    channel:Option<&'a str>,
}
impl<'a> Scope<'a>{
    pub(super) fn from_payload(payload:&'a Value)->Result<Self,String>{
        let scope=&payload["businessScope"];
        if scope.is_null(){return Ok(Self::default());}
        if !scope.is_object(){return Err("사업자 조회 범위를 확인하세요.".into());}
        let id=|key:&str|->Result<Option<&'a str>,String>{
            let value=&scope[key];
            if value.is_null(){Ok(None)}else{
                value.as_str().map(Some).ok_or_else(||"사업자 / 판매 경로 조회 ID를 확인하세요.".into())
            }
        };
        Ok(Self{business:id("businessId")?,channel:id("salesChannelId")?})
    }
    pub(super) fn active(self)->bool{self.business.is_some()||self.channel.is_some()}
    pub(super) fn matches(self,state:&Value,order:&Value)->bool{
        self.business.is_none_or(|id|order["businessId"].as_str().unwrap_or("")==id)
            && self.channel.is_none_or(|id|historical_scope_channel(state,order)==id)
    }
}

/// Modern identity always wins. The legacy index is read exclusively for reports.
fn historical_scope_channel<'a>(state:&'a Value,order:&'a Value)->&'a str{
    order["salesChannelId"].as_str().filter(|id|!id.trim().is_empty())
        .or_else(||order["id"].as_str().and_then(|id|
            state["settings"]["decemberBandoHistoricalOrderChannels"][id].as_str()))
        .unwrap_or("")
}

#[cfg(test)]
#[test]
fn historical_report_links_do_not_override_confirmed_order_identity(){
    let state=serde_json::json!({"settings":{"decemberBandoHistoricalOrderChannels":{"old":"agency","new":"agency"}}});
    let order=serde_json::json!({"id":"old","orderType":"AGENCY","confirmedAt":"2026-12-01"});
    let modern=serde_json::json!({"id":"new","salesChannelId":"dealer"});
    let scope=Scope{channel:Some("agency"),business:None};
    assert!(scope.matches(&state,&order));
    assert!(!scope.matches(&state,&modern));
    assert!(order.get("salesChannelId").is_none());
}

/// Read-only label for a retail order. A scoped order must not inherit the
/// synthetic legacy company party or today's default business name.
pub fn retail_order_display_name(order:&Value)->&str{
    let frozen=&order["confirmationSnapshot"]["data"];
    let nonempty=|v:&Value|v.as_str().is_some_and(|s|!s.trim().is_empty());
    for name in [&frozen["businessName"],&order["businessName"]]{
        if nonempty(name){return name.as_str().unwrap().trim();}
    }
    if [&frozen["businessId"],&frozen["salesChannelId"],&order["businessId"],&order["salesChannelId"]].into_iter().any(nonempty){
        return "소매 주문";
    }
    for client in [&order["confirmationSnapshot"]["client"],&order["clientSnapshot"]]{
        for name in [&client["displayName"],&client["name"]]{
            if nonempty(name){return name.as_str().unwrap().trim();}
        }
    }
    "소매 주문"
}
