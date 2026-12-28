//! Current readiness derived from source facts and actual order fields.
//! Source facts remain analysis-time evidence, not another editable order.
use serde_json::{json,Value};
use super::{field,rows,str_field};

pub(super) fn pending(value:&Value,role:&str)->Option<&'static str>{
    match field(field(value,"sourceMaterialStates"),role).as_str()?{
        "MISSING"=>Some("MISSING"),
        "UNASSIGNED"=>Some("UNASSIGNED"),
        "INCOMPLETE"=>Some("INCOMPLETE"),
        // Clearing a previously recognized value does not prove raw absence.
        "UNRESOLVED"|"CONFIRMED"=>Some("UNRESOLVED"),
        _=>None
    }
}
pub(super) fn quantity_pending(item:&Value)->Option<&'static str>{
    let state=pending(item,"quantity")?;
    if state=="MISSING"&&field(item,"quantity").is_number()&&
        !super::has_value(field(item,"quantityApproval")){Some("UNRESOLVED")}
    else{Some(state)}
}
fn present(row:&Value,key:&str)->bool{!str_field(row,key).trim().is_empty()}
fn status(value:&Value,role:&str,confirmed:bool)->&'static str{
    if confirmed{"CONFIRMED"}else{pending(value,role).unwrap_or("UNRESOLVED")}
}
pub fn refresh_display(recognition:&mut Value){
    // Legacy/direct records do not gain a fabricated source analysis.
    if !field(recognition,"materialStates").is_object(){return;}
    let complete=field(field(recognition,"materialStates"),"complete").clone();
    let records=rows(field(recognition,"recipients")).iter().map(|row|{
        let items=rows(field(row,"items"));
        let states=items.iter().map(|item|json!({
            "itemId":field(item,"id"),
            "product":status(item,"product",present(item,"productId")),
            "quantity":if field(item,"quantityConfirmed")==true&&
                field(item,"quantity").as_i64().is_some_and(|n|n>0&&n<=super::MAX_SAFE){"CONFIRMED"}
                else{quantity_pending(item).unwrap_or("UNRESOLVED")}
        })).collect::<Vec<_>>();
        json!({"recipientId":field(row,"id"),
            "name":status(row,"name",present(row,"name")),
            "address":status(row,"address",present(row,"address")),
            "contact":status(row,"contact",present(row,"phone")||present(row,"mobile")),
            "product":if items.is_empty(){pending(row,"product").unwrap_or("UNRESOLVED")}
                else if items.iter().all(|item|present(item,"productId")){"CONFIRMED"}else{"UNRESOLVED"},
            "items":states})
    }).collect::<Vec<_>>();
    recognition["materialStates"]=json!({"schemaVersion":1,"complete":complete,"recipients":records});
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn current_display_uses_stable_ids_and_edit_values_without_mutating_source_facts(){
        let mut recognition=json!({"materialStates":{"schemaVersion":1,"complete":true},
            "recipients":[{"id":"order:r","name":"","address":"","mobile":"",
                "sourceMaterialStates":{"name":"MISSING","address":"UNASSIGNED","contact":"INCOMPLETE","product":"CONFIRMED"},
                "items":[{"id":"order:i","productId":"p","quantity":null,"quantityConfirmed":false,
                    "sourceMaterialStates":{"product":"CONFIRMED","quantity":"MISSING"}}]}]});
        refresh_display(&mut recognition);
        assert_eq!(recognition["materialStates"]["recipients"][0]["recipientId"],"order:r");
        assert_eq!(recognition["materialStates"]["recipients"][0]["address"],"UNASSIGNED");
        assert_eq!(recognition["materialStates"]["recipients"][0]["items"][0]["quantity"],"MISSING");
        recognition["recipients"][0]["name"]=json!("가상");
        recognition["recipients"][0]["items"][0]["quantity"]=json!(2);
        recognition["recipients"][0]["items"][0]["quantityConfirmed"]=json!(true);
        refresh_display(&mut recognition);
        assert_eq!(recognition["materialStates"]["recipients"][0]["name"],"CONFIRMED");
        assert_eq!(recognition["materialStates"]["recipients"][0]["items"][0]["itemId"],"order:i");
        assert_eq!(recognition["materialStates"]["recipients"][0]["items"][0]["quantity"],"CONFIRMED");
        assert_eq!(recognition["recipients"][0]["sourceMaterialStates"]["name"],"MISSING");
        assert_eq!(recognition["recipients"][0]["items"][0]["sourceMaterialStates"]["quantity"],"MISSING");
        recognition["recipients"][0]["items"][0]["quantity"]=Value::Null;
        recognition["recipients"][0]["items"][0]["quantityConfirmed"]=json!(false);
        refresh_display(&mut recognition);
        assert_eq!(recognition["materialStates"]["recipients"][0]["items"][0]["quantity"],"MISSING");
    }
}
