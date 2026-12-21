//! Shared query selectors. The native engine owns identity matching and accounting.
use eframe::egui::Ui;
use serde_json::{json,Value};
use std::collections::BTreeMap;

#[derive(Clone,Default,PartialEq,Eq)]
pub(crate) struct SalesChannelScope{
    channel:Option<String>,
}
impl SalesChannelScope{
    pub(crate) fn payload(&self)->Value{
        json!({"salesChannelId":self.channel})
    }
    pub(crate) fn active(&self)->bool{self.channel.is_some()}
    pub(crate) fn show(&mut self,ui:&mut Ui,directory:&Value)->bool{
        let previous=self.channel.clone();
        select(ui,"business-scope-channel",&mut self.channel,&directory["salesChannels"],
            "전체 판매 경로","판매 경로 미지정",directory["hasUnassignedSalesChannels"]==true);
        self.channel!=previous
    }
}
fn select(ui:&mut Ui,salt:&str,current:&mut Option<String>,options:&Value,all:&str,missing:&str,has_unassigned:bool){
    let Some(options)=options.as_array() else{return;};
    if !has_unassigned&&current.as_deref()==Some(""){*current=None;}
    if options.is_empty()&&!has_unassigned&&current.is_none(){return;}
    let caption=match current.as_deref(){
        None=>all,
        Some("")=>missing,
        Some(id)=>options.iter().find(|row|row["id"].as_str()==Some(id))
            .and_then(|row|row["name"].as_str()).unwrap_or(id)
    }.to_owned();
    ui.push_id(salt,|ui|{
        let width=crate::dropdown::caption_trigger_width(ui,&[all,missing],
            crate::theme::MANAGEMENT_FILTER_DROPDOWN_WIDTH);
        crate::dropdown::management_dropdown(ui,&caption,width,true,|menu|{
            crate::dropdown::management_dropdown_option(menu,current,None,all);
            if has_unassigned{
                crate::dropdown::management_dropdown_option(menu,current,Some(String::new()),missing);
            }
            for row in options{
                if let Some(id)=row["id"].as_str(){
                    crate::dropdown::management_dropdown_option(menu,current,Some(id.to_owned()),
                        row["name"].as_str().unwrap_or(id));
                }
            }
        });
    });
}

/// Include inactive directory entries and persisted historical IDs, even when
/// an entry no longer exists in the current settings. Never infer ownership.
pub(crate) fn directory(state:&Value)->Value{
    fn registered<'a>(state:&'a Value,key:&str)->BTreeMap<&'a str,&'a str>{
        let mut entries=BTreeMap::new();
        for row in state["settings"][key].as_array().into_iter().flatten(){
            if let Some(id)=row["id"].as_str().filter(|id|!id.is_empty()){
                entries.insert(id,row["name"].as_str().filter(|name|!name.is_empty()).unwrap_or(id));
            }
        }
        entries
    }
    fn historical<'a>(entries:&mut BTreeMap<&'a str,&'a str>,order:&'a Value,id_key:&str,name_key:&str){
        if let Some(id)=order[id_key].as_str().filter(|id|!id.is_empty()){
            entries.entry(id).or_insert_with(||order[name_key].as_str()
                .filter(|name|!name.is_empty()).unwrap_or(id));
        }
    }
    let mut channels=registered(state,"salesChannels");
    let retired=registered(state,"retiredSalesChannels");
    let links=&state["settings"]["decemberBandoHistoricalOrderChannels"];
    let mut has_unassigned=false;
    for order in state["orders"].as_array().into_iter().flatten(){
        if !order["deletedAt"].is_null()||
            (order["receptionVersion"]==1&&order["confirmedAt"].is_null()){continue;}
        let historical_link=order["id"].as_str().and_then(|id|links[id].as_str()).filter(|id|!id.is_empty());
        if order["salesChannelId"].as_str().is_none_or(|id|id.trim().is_empty()){
            if let Some(id)=historical_link{
                channels.entry(id).or_insert_with(||retired.get(id).copied().unwrap_or(id));
            }else{has_unassigned=true;}
        }
        if let Some((id,name))=order["salesChannelId"].as_str().and_then(|id|retired.get_key_value(id)){
            channels.entry(*id).or_insert(*name);
        }
        historical(&mut channels,order,"salesChannelId","salesChannelName");
    }
    let project=|entries:BTreeMap<&str,&str>|Value::Array(entries.into_iter()
        .map(|(id,name)|json!({"id":id,"name":name})).collect());
    json!({"salesChannels":project(channels),"hasUnassignedSalesChannels":has_unassigned})
}

#[cfg(test)]
#[test]
fn sales_channel_scope_retains_historical_channels_and_ignores_businesses(){
    let projected=directory(&json!({
        "settings":{"businessProfiles":[{"id":"b1","name":"Company"}],
            "salesChannels":[{"id":"shop","name":"Shop"}],
            "retiredSalesChannels":[{"id":"closed","name":"Closed"},{"id":"unused","name":"Unused"}]},
        "orders":[{"businessId":"b2","salesChannelId":"closed"}]
    }));
    assert!(projected.get("businessProfiles").is_none());
    assert_eq!(projected["salesChannels"],json!([{"id":"closed","name":"Closed"},{"id":"shop","name":"Shop"}]));
    assert_eq!(SalesChannelScope::default().payload(),json!({"salesChannelId":null}));
    assert_eq!(projected["hasUnassignedSalesChannels"],false);
    let linked=directory(&json!({"settings":{"decemberBandoHistoricalOrderChannels":{"old":"legacy"}},
        "orders":[{"id":"old"},{"id":"removed","deletedAt":"yesterday"}]}));
    assert_eq!(linked["hasUnassignedSalesChannels"],false);
    assert_eq!(linked["salesChannels"][0]["id"],"legacy");
    assert_eq!(directory(&json!({"orders":[{"id":"unknown"}]}))["hasUnassignedSalesChannels"],true);
    for channel in ["shop",""]{
        let scope=SalesChannelScope{channel:Some(channel.into())};
        assert!(scope.active());
        assert_eq!(scope.payload(),json!({"salesChannelId":channel}));
    }
}
