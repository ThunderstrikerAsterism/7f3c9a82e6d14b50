//! Display-only monetary formatting; no business price calculation.
/// Display-only won formatting. No business price or rounding decisions live
/// in the UI layer; amounts are supplied by the Rust business engine.
pub fn display_won(amount: i64) -> String {
    format!("{}원",display_money_number(amount))
}

pub(crate) fn display_money_number(amount:i64)->String{
    let digits = amount.to_string();
    let (sign, positive) = if let Some(text) = digits.strip_prefix('-') {
        ("-", text)
    } else { ("", digits.as_str()) };
    let mut groups = String::new();
    for (index, character) in positive.chars().enumerate() {
        if index > 0 && (positive.len() - index) % 3 == 0 {
            groups.push(',');
        }
        groups.push(character);
    }
    format!("{sign}{groups}")
}


/// Freight label only; zero alone is never an exemption.
pub(crate) fn display_freight(amount:Option<i64>,exempt:bool,collect:bool)->String{
    if collect {"착불".to_owned()}
    else if exempt {"면제".to_owned()}
    else {amount.map(display_won).unwrap_or_else(||"—".to_owned())}
}
#[cfg(test)]
mod freight_tests{
    use super::*;
    #[test]
    fn freight_state_and_numeric_zero_are_distinct(){
        assert_eq!(display_freight(Some(0),true,false),"면제");
        assert_eq!(display_freight(Some(0),false,false),"0원");
        assert_eq!(display_freight(None,false,false),"—");
        assert_eq!(display_freight(Some(3500),false,false),"3,500원");
        assert_eq!(display_freight(Some(0),false,true),"착불");
    }
}

// Display names are separate from the existing dispatch execution codes.
pub(crate) fn dispatch_location_label(settings:&serde_json::Value,id:&str)->String{
    bando_data_access::dispatch_location_label(settings,id)
}
pub(crate) fn publish_dispatch_labels(ctx:&eframe::egui::Context,settings:&serde_json::Value){
    let mut choices:Vec<_>=if let Some(rows)=settings["dispatchLocations"].as_array(){
        rows.iter().filter(|row|row["active"]!=false&&matches!(row["mode"].as_str(),Some("DIRECT"|"REQUEST")))
            .filter_map(|row|row["id"].as_str().filter(|id|!id.is_empty()))
            .map(|id|(id.to_owned(),dispatch_location_label(settings,id))).collect()
    }else{
        legacy_dispatch_choices()
    };
    // Maintain the familiar factory-left, store-right order when both exist.
    choices.sort_by_key(|(id,_)|match id.as_str(){"FACTORY"=>0,"STORE"=>1,_=>2});
    let names:std::collections::HashMap<String,String>=settings["dispatchLocations"].as_array()
        .into_iter().flatten().filter_map(|row|row["id"].as_str())
        .map(|id|(id.to_owned(),dispatch_location_label(settings,id))).collect();
    let scoped:std::collections::HashMap<String,Vec<(String,String)>>=
        settings["salesChannels"].as_array().into_iter().flatten()
            .filter_map(|channel|{
                let id=channel["id"].as_str().filter(|id|!id.is_empty())?;
                let locations=if channel["active"]==false{vec![]}else{
                    choices.iter().filter(|(origin,_)|
                        bando_data_access::native_rules::sales_channel_policy::channel_allows_location(channel,origin)
                    ).cloned().collect()
                };
                Some((id.to_owned(),locations))
            }).collect();
    ctx.data_mut(|data|{
        data.insert_temp(eframe::egui::Id::new("reception-dispatch-choices-by-channel"),scoped);
        data.insert_temp(eframe::egui::Id::new("saved-dispatch-location-names"),names);
        data.insert_temp(eframe::egui::Id::new("saved-dispatch-location-choices"),choices);
    });
}
fn legacy_dispatch_choices()->Vec<(String,String)>{
    vec![("FACTORY".into(),"공장".into()),("STORE".into(),"매장".into())]
}
pub(crate) fn reception_dispatch_name(ctx:&eframe::egui::Context,id:&str)->String{
    ctx.data(|data|data.get_temp::<std::collections::HashMap<String,String>>(eframe::egui::Id::new("saved-dispatch-location-names")))
        .and_then(|names|names.get(id).cloned())
        .unwrap_or_else(||dispatch_location_label(&serde_json::Value::Null,id))
}

pub(crate) fn reception_dispatch_choices(ctx:&eframe::egui::Context,sales_channel_id:Option<&str>)->Vec<(String,String)>{
    if let Some(id)=sales_channel_id.filter(|id|!id.is_empty()){
        return ctx.data(|data|data.get_temp::<std::collections::HashMap<String,Vec<(String,String)>>>(
            eframe::egui::Id::new("reception-dispatch-choices-by-channel")))
            .and_then(|mut scoped|scoped.remove(id)).unwrap_or_default();
    }
    ctx.data(|data|data.get_temp::<Vec<(String,String)>>(eframe::egui::Id::new("saved-dispatch-location-choices")))
        .unwrap_or_else(legacy_dispatch_choices)
}
