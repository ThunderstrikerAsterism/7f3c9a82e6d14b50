use serde_json::{json, Value};

use super::{checked_sum, field, find_by_id, flag, has_value, req, rows, safe, set, str_field, MAX_SAFE};

/// Apply only the explicit order-line override. Return false for automatic pricing.
pub(super) fn apply_manual_unit_price(item:&mut Value)->Result<bool,String>{
    let Some(price)=super::manual_unit_price(item)? else{return Ok(false);};
    set(item,"unitPrice",json!(price))?;
    Ok(true)
}

/// Retain an explicit amount only when the resolved sellable item is identical.
pub(super) fn retain_manual_unit_price(item:&mut Value,previous:&Value)->Result<(),String>{
    let same=!str_field(item,"productId").is_empty() &&
        !str_field(item,"variantId").is_empty() &&
        field(item,"productId")==field(previous,"productId") &&
        field(item,"variantId")==field(previous,"variantId");
    let retained=if same{super::manual_unit_price(previous)?}else{None};
    item.as_object_mut().ok_or("상품 데이터 오류")?.remove("manualUnitPrice");
    if let Some(amount)=retained{
        set(item,"manualUnitPrice",json!(amount))?;
        apply_manual_unit_price(item)?;
    }
    Ok(())
}

#[cfg(test)]
mod manual_price_retention_tests{
    use super::*;
    #[test]
    fn identical_catalog_identity_preserves_zero_and_positive_override(){
        for amount in [0,9900]{
            let old=json!({"productId":"p","variantId":"v","manualUnitPrice":amount});
            let mut next=json!({"productId":"p","variantId":"v","unitPrice":15000});
            retain_manual_unit_price(&mut next,&old).unwrap();
            assert_eq!(next["unitPrice"],amount);
            assert_eq!(next["manualUnitPrice"],amount);
            let mut different=json!({"productId":"p","variantId":"v2","unitPrice":20000,
                "manualUnitPrice":amount});
            retain_manual_unit_price(&mut different,&old).unwrap();
            assert!(different.get("manualUnitPrice").is_none());
            assert_eq!(different["unitPrice"],20000);
        }
    }
}

fn client_special_price<'a>(variant:Option<&Value>,variant_id:&str,client:&'a Value)->Option<&'a Value>{
    let overrides=field(client,"overrides");
    let by_id=field(overrides,variant_id);
    if has_value(by_id){return Some(by_id);}
    variant.and_then(|v|rows(field(v,"legacyIds")).iter().find_map(|id|{
        let price=field(overrides,id.as_str()?);
        has_value(price).then_some(price)
    }))
}

pub(super) fn resolve_unit_price(
    product: &Value,
    variant_id: &str,
    client: &Value,
) -> Result<Value, String> {
    if str_field(client, "id").is_empty() {
        return Ok(Value::Null);
    }
    let variant = rows(field(product, "variants"))
        .iter()
        .find(|v| str_field(v, "id") == variant_id);
    let price = if str_field(client, "tier") == "special" {
        client_special_price(variant,variant_id,client).cloned()
            .or_else(||variant.map(|v|field(v,"wholesale").clone())).unwrap_or(Value::Null)
    } else {
        let tier = str_field(client, "tier");
        variant.map(|v| field(v, tier).clone()).unwrap_or(Value::Null)
    };
    Ok(if price.as_i64() == Some(0) { Value::Null } else { price })
}

/// Legacy VAT levy for orders without explicit line rules.
pub fn vat_applies(order:&Value,recipient:&Value)->bool{
    if let Some(rules)=line_rules(recipient){
        return !rules.charge_by_trade_mode || charged_vat_choices(order,recipient).any(|selected|selected);
    }
    field(recipient,"vatOverride").as_bool()
        .or_else(||field(recipient,"vatDefault").as_bool())
        .unwrap_or_else(||flag(order,"applyVat"))
}
/// Coverage describes the policy used by the quoted order, including zero-rate VAT.
pub fn reception_vat_coverage(order:&Value)->Option<&'static str>{
    let recipients=rows(field(order,"recipients"));
    if recipients.is_empty(){return None;}
    let (mut charged,mut uncharged)=(false,false);
    for row in recipients{
        let (row_charged,row_uncharged)=reception_recipient_vat_coverage(order,row);
        charged|=row_charged;
        uncharged|=row_uncharged;
    }
    Some(if !charged{"NONE"}else if uncharged{"MIXED"}else{"ALL"})
}

pub(super) fn reception_recipient_vat_coverage(order:&Value,row:&Value)->(bool,bool){
    if line_rules(row).is_some_and(|rules|rules.charge_by_trade_mode) ||
        (line_rules(row).is_none() && has_managed_vat_choices(row)){
        charged_vat_choices(order,row).fold((false,false),|(charged,uncharged),selected|
            (charged||selected,uncharged||!selected))
    }else{
        let selected=vat_applies(order,row);
        (selected,!selected)
    }
}

pub(super) fn vat_rate(recipient:&Value)->Result<i64,String>{
    let rate=field(recipient,"vatRateBps").as_i64().unwrap_or(1000);
    if !(0..=10_000).contains(&rate){
        return Err("부가세율이 허용 범위를 벗어났습니다.".into());
    }
    Ok(rate)
}
/// Projection for a taxable line; the two trade display modes have the
/// same gross charge. All money is integer won; no float or double tax.
pub fn line_vat_amounts(input:i64,input_included:bool,trade_included:bool,rate:i64)->Option<(i64,i64,i64)>{
    let (net,vat)=line_price_parts(input,input_included,rate)?;
    let gross=checked_sum([net,vat])?;
    Some((if trade_included{gross}else{net},vat,gross))
}
fn line_price_parts(input:i64,input_included:bool,rate:i64)->Option<(i64,i64)>{
    if !(0..=MAX_SAFE).contains(&input)||!(0..=10_000).contains(&rate){return None;}
    let input128=i128::from(input);
    let rate128=i128::from(rate);
    Some(if input_included{
        let denominator=10000+rate128;
        let net=i64::try_from((input128*10000+denominator/2)/denominator).ok()?;
        (net,input-net)
    }else{
        (input,i64::try_from((input128*rate128+5000)/10000).ok()?)
    })
}
/// The new charge policy: the chosen mode controls the actual payable sum,
/// not only the displayed price. Keep the legacy projection above for orders
/// whose policy did not opt in.
pub fn line_vat_charge_amounts(input:i64,input_included:bool,charge_tax:bool,rate:i64)->Option<(i64,i64,i64)>{
    if charge_tax{line_vat_amounts(input,input_included,true,rate)}
    else{
        let (net,_)=line_price_parts(input,input_included,rate)?;
        Some((net,0,net))
    }
}

fn line_charge_projection(input:i64,input_included:bool,trade_included:bool,rate:i64,charge_by_trade_mode:bool)->Option<(i64,i64,i64)>{
    if charge_by_trade_mode{line_vat_charge_amounts(input,input_included,trade_included,rate)}
    else{line_vat_amounts(input,input_included,trade_included,rate)}
}

#[cfg(test)]
mod line_vat_tests{
    use super::*;
    #[test]
    fn both_trade_modes_keep_the_same_gross_and_round_exactly_once(){
        assert_eq!(line_vat_amounts(3000,true,false,1000),Some((2727,273,3000)));
        assert_eq!(line_vat_amounts(3000,true,true,1000),Some((3000,273,3000)));
        assert_eq!(line_vat_amounts(3000,false,false,1000),Some((3000,300,3300)));
        assert_eq!(line_vat_amounts(3000,false,true,1000),Some((3300,300,3300)));
        assert_eq!(line_vat_amounts(0,false,true,1000),Some((0,0,0)));
        assert_eq!(line_vat_amounts(3000,true,false,0),Some((3000,0,3000)));
        assert_eq!(line_vat_amounts(MAX_SAFE,false,true,1000),None);
    }
    #[test]
    fn actual_charge_matches_the_four_price_and_trade_combinations(){
        for (input,input_included) in [(10000,false),(11000,true)]{
            assert_eq!(line_vat_charge_amounts(input,input_included,false,1000),Some((10000,0,10000)));
            assert_eq!(line_vat_charge_amounts(input,input_included,true,1000),Some((11000,1000,11000)));
        }
        assert_eq!(line_vat_charge_amounts(3000,true,false,1000),Some((2727,0,2727)));
        assert_eq!(line_vat_charge_amounts(11000,false,true,750),Some((11825,825,11825)));
        assert_eq!(line_vat_charge_amounts(0,true,true,1000),Some((0,0,0)));
        assert_eq!(line_vat_charge_amounts(MAX_SAFE,false,false,1000),Some((MAX_SAFE,0,MAX_SAFE)));
    }

    #[test]
    fn opted_in_mixed_freight_and_items_charge_independently_and_survive_freeze(){
        let mut order=json!({"recipients":[{"id":"r","items":[
            {"id":"i","productId":"p","variantId":"v","unitPrice":5500,"quantity":2}
        ],"lineVatRules":{"itemInputIncluded":true,"freightInputIncluded":false,
            "itemDefaultIncluded":false,"freightDefaultIncluded":true,"chargeByTradeMode":true}}]});
        let freight=json!({"bundles":[{"recipientId":"r","billableCharge":3000}]});
        let expected=json!({"subtotal":10000,"shipping":3000,"vat":300,"total":13300});
        let projected=reception_totals(&order,false,&freight).unwrap();
        for key in ["subtotal","shipping","vat","total"]{assert_eq!(projected[key],expected[key]);}
        assert_eq!(shipment_amounts(&order,&order["recipients"][0],Some(3000)).unwrap(),expected);
        assert_eq!(reception_vat_coverage(&order),Some("MIXED"));
        assert_eq!(shipment_amounts(&order,&order["recipients"][0],Some(0)).unwrap()["total"],10000);
        assert!(shipment_amounts(&order,&order["recipients"][0],None).unwrap()["total"].is_null());
        order["recipients"][0]["lineVatOverrides"]=json!({"items":{"i":true},"freight":false});
        assert_eq!(shipment_amounts(&order,&order["recipients"][0],Some(3000)).unwrap(),
            json!({"subtotal":10000,"shipping":3000,"vat":1000,"total":14000}));
        order["pricesLocked"]=json!(true);
        order["shippingFee"]=json!(3000);
        let reopened:Value=serde_json::from_str(&serde_json::to_string(&order).unwrap()).unwrap();
        assert_eq!(totals(&reopened,&Value::Null).unwrap()["total"],14000);
        order["recipients"][0]["lineVatRules"].as_object_mut().unwrap().remove("chargeByTradeMode");
        assert_eq!(totals(&order,&Value::Null).unwrap()["total"],14300);
    }

    #[test]
    fn reception_money_reconciles_legacy_item_and_freight_rounding_with_applied_lines(){
        let order=json!({"applyVat":true});
        let mut row=json!({"items":[
            {"id":"a","unitPrice":5,"quantity":1,"productId":"p","variantId":"v"},
            {"id":"b","unitPrice":5,"quantity":1,"productId":"p","variantId":"v"}
        ]});
        let supply=Some(5);
        let mut taxable=0;
        let values=|row:&Value,index,base:&mut i64|
            reception_display_parts(&order,row,Some(&row["items"][index]),supply,base);
        assert_eq!(values(&row,0usize,&mut taxable),Some((5,1,6)));
        assert_eq!(values(&row,1usize,&mut taxable),Some((5,0,5)));
        assert_eq!(reception_display_parts(&order,&row,None,supply,&mut taxable),Some((5,1,6)));
        assert_eq!(shipment_amounts(&order,&row,supply).unwrap()["total"],17);
        row["lineVatOverrides"]=json!({"managed":true,"items":{"a":false},"freight":false});
        taxable=0;
        assert_eq!(values(&row,0usize,&mut taxable),Some((5,0,5)));
        assert_eq!(values(&row,1usize,&mut taxable),Some((5,1,6)));
        let totals=shipment_amounts(&order,&row,supply).unwrap();
        assert_eq!(totals["total"],16);
        assert_eq!(reception_workflow_freight(&order,&row,&totals),
            json!({"supplyAmount":5,"displayVatAmount":0,"chargeAmount":5}));
        assert!(shipment_amounts(&order,&row,None).unwrap()["total"].is_null());
    }

    #[test]
    fn reception_money_shows_net_tax_and_charge_for_vat_inclusive_price(){
        let order=json!({});
        let row=json!({"items":[{"id":"i","unitPrice":11000,"quantity":1,"productId":"p","variantId":"v"}],
            "lineVatRules":{"itemInputIncluded":true,"freightInputIncluded":false,
                "itemDefaultIncluded":true,"freightDefaultIncluded":false,"chargeByTradeMode":true}});
        assert_eq!(reception_display_parts(&order,&row,Some(&row["items"][0]),Some(11000),&mut 0),
            Some((10000,1000,11000)));
        let mut exempt=row.clone();
        exempt["lineVatOverrides"]=json!({"items":{"i":false}});
        assert_eq!(reception_display_parts(&order,&exempt,Some(&exempt["items"][0]),Some(11000),&mut 0),
            Some((10000,0,10000)));
    }

    #[test]
    fn vat_management_can_remove_and_restore_tax_already_in_the_catalog_price(){
        let mut order=json!({"recipients":[{"id":"r","vatOverride":true,
            "items":[{"id":"i","unitPrice":11000,"quantity":1,"productId":"p","variantId":"v"}],
            "lineVatRules":{"itemInputIncluded":true,"freightInputIncluded":false,
                "itemDefaultIncluded":true,"freightDefaultIncluded":false}}]});
        for (selected,expected_vat,expected_total) in [(false,0,10000),(true,1000,11000)]{
            let updated=super::super::manual_classification::apply(&json!({
                "action":"set_manual_vat_settings","model":{"rows":order["recipients"]},
                "value":{"scope":"none","recipientIds":[],"rateBps":1000,"managedChoices":true,
                    "recipientEdits":[{"recipientId":"r","included":selected}],
                    "lineEdits":[{"recipientId":"r","items":{}}]}})).unwrap();
            order["recipients"]=updated["model"]["rows"].clone();
            let row=&order["recipients"][0];
            assert_eq!(row["items"][0]["unitPrice"],11000);
            assert_eq!(shipment_amounts(&order,row,Some(0)).unwrap(),
                json!({"subtotal":10000,"shipping":0,"vat":expected_vat,"total":expected_total}));
            assert_eq!(reception_display_parts(&order,row,Some(&row["items"][0]),Some(11000),&mut 0),
                Some((10000,expected_vat,expected_total)));
            assert_eq!(reception_managed_vat_preview_line(11000,1000,selected,Some(true),&mut 0),
                Some((10000,expected_vat,expected_total)));
        }
    }

    #[test]
    fn pretax_product_and_tax_included_freight_do_not_double_tax(){
        let order=json!({"applyVat":false});
        let mut row=json!({"items":[{"id":"item","unitPrice":100000,
            "quantity":1,"productId":"p","variantId":"v"}],"vatDefault":false,
            "lineVatRules":{"itemInputIncluded":false,"freightInputIncluded":true,
                "itemDefaultIncluded":false,"freightDefaultIncluded":true}});
        assert_eq!(shipment_amounts(&order,&row,Some(3300)).unwrap(),
            json!({"subtotal":100000,"shipping":3000,"vat":10300,"total":113300}));
        assert!(!line_trade_included(&order,&row,Some(&row["items"][0])));
        assert!(line_trade_included(&order,&row,None));
        row["lineVatOverrides"]=json!({"items":{"item":true},"freight":false});
        assert!(line_trade_included(&order,&row,Some(&row["items"][0])));
        assert!(!line_trade_included(&order,&row,None));
        assert_eq!(shipment_amounts(&order,&row,Some(3300)).unwrap()["total"],113300);
        assert_eq!(shipment_amounts(&order,&row,Some(0)).unwrap()["total"],110000);
        assert!(shipment_amounts(&order,&row,None).unwrap()["total"].is_null());
        row.as_object_mut().unwrap().remove("lineVatRules");
        assert_eq!(shipment_amounts(&order,&row,Some(3300)).unwrap()["total"],103300);
        assert_eq!(reception_recipient_vat_coverage(&order,&row),(false,true));
        assert_eq!(reception_display_parts(&order,&row,Some(&row["items"][0]),Some(100000),&mut 0),
            Some((100000,0,100000)));
        row["lineVatOverrides"]["managed"]=json!(true);
        assert_eq!(shipment_amounts(&order,&row,Some(3300)).unwrap()["total"],113300);
        assert_eq!(reception_recipient_vat_coverage(&order,&row),(true,true));
    }
}

fn has_managed_vat_choices(row:&Value)->bool{
    row["lineVatOverrides"]["managed"]==true
}

fn line_rules(row:&Value)->Option<super::sales_channel_policy::LineVatRules>{
    let mut rules=super::sales_channel_policy::LineVatRules::parse(row.get("lineVatRules")?).ok()?;
    // An explicit staff choice uses the payable mode, even for historical
    // configured orders whose legacy switch only changed presentation.
    rules.charge_by_trade_mode|=has_managed_vat_choices(row);
    Some(rules)
}
pub(super) fn prune_line_vat_overrides(row:&mut Value){
    let ids=rows(field(row,"items")).iter().map(|item|str_field(item,"id").to_owned())
        .collect::<std::collections::HashSet<_>>();
    if let Some(items)=row.pointer_mut("/lineVatOverrides/items").and_then(Value::as_object_mut){
        items.retain(|id,choice|ids.contains(id)&&choice.is_boolean());
    }
}
fn line_trade_included(order:&Value,row:&Value,item:Option<&Value>)->bool{
    let rules=line_rules(row);
    // Old per-line presentation overrides did not affect unconfigured
    // orders. Only a new, explicitly saved management choice may do so.
    let over=if rules.is_some()||has_managed_vat_choices(row){field(row,"lineVatOverrides")}else{&Value::Null};
    let explicit=match item{
        Some(item)=>field(field(over,"items"),str_field(item,"id")).as_bool(),
        None=>field(over,"freight").as_bool(),
    };
    explicit.unwrap_or_else(||{
        if let Some(rules)=rules{
            // Existing explicit recipient editing still controls the trade
            // presentation unless an item-level decision was made.
            field(row,"vatOverride").as_bool().unwrap_or(
                if item.is_some(){rules.item_default_included}else{rules.freight_default_included})
        }else{
            vat_applies(order,row)
        }
    })
}
fn charged_vat_choices<'a>(order:&'a Value,row:&'a Value)->impl Iterator<Item=bool>+'a{
    rows(field(row,"items")).iter().filter(|item|!str_field(item,"productId").is_empty())
        .map(|item|line_trade_included(order,row,Some(item)))
        .chain(std::iter::once(line_trade_included(order,row,None)))
}
fn raw_item_amount(item:&Value)->Option<i64>{
    let unit=safe(field(item,"unitPrice"))?;
    let qty=field(item,"quantity").as_i64().filter(|n|*n>0&&*n<=MAX_SAFE)?;
    unit.checked_mul(qty).filter(|n|*n<=MAX_SAFE)
}
fn billing_parts(input:Option<i64>,input_included:bool,trade_included:bool,rate:i64,charge_by_trade_mode:bool)->Option<(i64,i64)>{
    let (_,vat,total)=line_charge_projection(input?,input_included,trade_included,rate,charge_by_trade_mode)?;
    Some((total-vat,vat))
}

pub fn billing_item_amount(recipient:&Value,item:&Value)->Option<i64>{
    let raw=raw_item_amount(item)?;
    if let Some(rules)=line_rules(recipient){
        if rules.charge_by_trade_mode{
            line_price_parts(raw,rules.item_input_included,vat_rate(recipient).ok()?).map(|(net,_)|net)
        }else{
            billing_parts(Some(raw),rules.item_input_included,false,vat_rate(recipient).ok()?,false).map(|(net,_)|net)
        }
    }else{Some(raw)}
}

pub(super) fn item_subtotal<'a>(items:impl IntoIterator<Item=&'a Value>)->Option<i64>{
    let amounts=items.into_iter().map(|item|{
        if str_field(item,"productId").is_empty() || str_field(item,"variantId").is_empty(){
            return None;
        }
        raw_item_amount(item)
    }).collect::<Option<Vec<_>>>()?;
    if amounts.is_empty(){None}else{checked_sum(amounts)}
}
fn calculate_vat(subtotal:Option<i64>,shipping:Option<i64>,enabled:bool,rate:i64)->Option<i64>{
    if !enabled{return Some(0);}
    let base=checked_sum([subtotal?,shipping?])?;
    i64::try_from((i128::from(base)*i128::from(rate)+5000)/10000)
        .ok().filter(|n|*n<=MAX_SAFE)
}
fn payable(subtotal:Option<i64>,shipping:Option<i64>,vat:Option<i64>)->Option<i64>{
    checked_sum([subtotal?,shipping?,vat?])
}
/// Legacy orders round tax once on the taxable recipient total. A running
/// allocation keeps the displayed lines consistent with that same total.
pub(super) fn reception_display_parts(
    order:&Value,row:&Value,item:Option<&Value>,raw:Option<i64>,taxable:&mut i64,
)->Option<(i64,i64,i64)>{
    let raw=raw?;
    let rate=vat_rate(row).ok()?;
    let charged=line_trade_included(order,row,item);
    match line_rules(row){
        Some(rules) if !rules.charge_by_trade_mode=>reception_vat_money_parts(raw,rate,charged,
            Some((if item.is_some(){rules.item_input_included}else{rules.freight_input_included},false)),taxable),
        rules=>reception_managed_vat_preview_line(raw,rate,charged,
            rules.map(|r|if item.is_some(){r.item_input_included}else{r.freight_input_included}),taxable),
    }
}

/// Read-only simulation of an explicit choice. Shares the same rounding and
/// input-price interpretation as the authoritative saved order.
pub fn reception_managed_vat_preview_line(
    input:i64,rate:i64,charged:bool,input_included:Option<bool>,taxable:&mut i64,
)->Option<(i64,i64,i64)>{
    reception_vat_money_parts(input,rate,charged,input_included.map(|included|(included,true)),taxable)
}

fn reception_vat_money_parts(input:i64,rate:i64,charged:bool,configured:Option<(bool,bool)>,taxable:&mut i64)
    ->Option<(i64,i64,i64)>{
    let (net,vat)=if let Some((input_included,charge_by_trade_mode))=configured{
        billing_parts(Some(input),input_included,charged,rate,charge_by_trade_mode)?
    }else if charged{
        let before=calculate_vat(Some(*taxable),Some(0),true,rate)?;
        let next=checked_sum([*taxable,input])?;
        let after=calculate_vat(Some(next),Some(0),true,rate)?;
        *taxable=next;
        (input,after.checked_sub(before)?)
    }else{(input,0)};
    Some((net,vat,checked_sum([net,vat])?))
}

/// The workflow may use a frozen totals snapshot. Show a freight split
/// only when the current item projection reconciles with that snapshot.
pub(super) fn reception_workflow_freight(order:&Value,row:&Value,amounts:&Value)->Value{
    let supply=safe(field(amounts,"shipping"));
    let breakdown=(||{
        let mut taxable=0;
        let parts=rows(field(row,"items")).iter().map(|item|
            reception_display_parts(order,row,Some(item),raw_item_amount(item),&mut taxable))
            .collect::<Option<Vec<_>>>()?;
        if checked_sum(parts.iter().map(|p|p.0))?!=safe(field(amounts,"subtotal"))?{return None;}
        let tax=safe(field(amounts,"vat"))?.checked_sub(checked_sum(parts.iter().map(|p|p.1))?)?;
        if tax<0{return None;}
        Some((tax,checked_sum([supply?,tax])?))
    })();
    json!({"supplyAmount":supply,"displayVatAmount":breakdown.map(|p|p.0),
        "chargeAmount":breakdown.map(|p|p.1)})
}

pub(super) fn reception_item_vat_selected(order:&Value,row:&Value,item:Option<&Value>)->bool{
    line_rules(row).is_some_and(|rules|!rules.charge_by_trade_mode)||line_trade_included(order,row,item)
}

fn explicit_legacy_vat(order:&Value,row:&Value,subtotal:Option<i64>,shipping:Option<i64>,rate:i64)->Option<i64>{
    let items=rows(field(row,"items"));
    let freight_included=line_trade_included(order,row,None);
    let mut taxable=items.iter().filter(|item|line_trade_included(order,row,Some(item))).peekable();
    let base=if taxable.peek().is_some(){
        subtotal?;
        checked_sum(taxable.map(raw_item_amount).collect::<Option<Vec<_>>>()?)?
    }else{0};
    calculate_vat(Some(base),if freight_included{shipping}else{Some(0)},true,rate)
}

pub(super) fn shipment_amounts(order:&Value,row:&Value,shipping:Option<i64>)->Result<Value,String>{
    let items=rows(field(row,"items"));
    let raw_subtotal=item_subtotal(items);
    let rate=vat_rate(row)?;
    let (subtotal,shipping,vat)=if let Some(rules)=line_rules(row){
        // Each sellable line is a separately rounded VAT amount. Shipping
        // belongs to the recipient even if some of its parcels split origins.
        let item_parts=if raw_subtotal.is_some(){
            items.iter().map(|item|{
                billing_parts(raw_item_amount(item),rules.item_input_included,
                    line_trade_included(order,row,Some(item)),rate,rules.charge_by_trade_mode)
            }).collect::<Option<Vec<_>>>()
        }else{None};
        let freight=billing_parts(shipping,rules.freight_input_included,
            line_trade_included(order,row,None),rate,rules.charge_by_trade_mode);
        let net_items=item_parts.as_ref().and_then(|parts|checked_sum(parts.iter().map(|p|p.0)));
        let net_freight=freight.map(|parts|parts.0);
        let vat=freight.and_then(|f|item_parts.as_ref()
            .and_then(|items|checked_sum(items.iter().map(|p|p.1).chain([f.1]))));
        (net_items,net_freight,vat)
    }else{
        let vat=if has_managed_vat_choices(row){
            explicit_legacy_vat(order,row,raw_subtotal,shipping,rate)
        }else{calculate_vat(raw_subtotal,shipping,vat_applies(order,row),rate)};
        (raw_subtotal,shipping,vat)
    };
    Ok(json!({"subtotal":subtotal,"shipping":shipping,"vat":vat,
        "total":payable(subtotal,shipping,vat)}))
}

/// Compatibility calculation for older unlinked orders with only an
/// aggregate freight amount. Do not invent per-recipient allocations.
pub(super) fn totals(order:&Value,client:&Value)->Result<Value,String>{
    let effective_client=if flag(order,"pricesLocked") && has_value(field(order,"clientSnapshot")){
        field(order,"clientSnapshot")
    }else{client};
    let recipients=rows(field(order,"recipients"));
    let row=if recipients.len()==1{&recipients[0]}else{&Value::Null};
    let subtotal=item_subtotal(recipients.iter().flat_map(|r|rows(field(r,"items")).iter()));
    let shipping=if flag(effective_client,"shippingFeeExcluded") ||
        super::workflow::shipment_freight_code(order,row)=="020"{
        json!(0)
    }else{field(order,"shippingFee").clone()};
    let charge=safe(&shipping);
    if recipients.len()==1&&(line_rules(row).is_some()||(has_managed_vat_choices(row) && !flag(order,"pricesLocked"))){
        return shipment_amounts(order,row,charge);
    }
    let vat=if flag(order,"pricesLocked") && has_value(field(order,"vatAmount")){
        field(order,"vatAmount").clone()
    }else{json!(calculate_vat(subtotal,charge,vat_applies(order,row),vat_rate(row)?))};
    let total=payable(subtotal,charge,safe(&vat));
    if subtotal.is_some() && charge.is_some() && total.is_none(){
        return Ok(json!({"subtotal":null,"shipping":shipping,"vat":null,"total":null}));
    }
    Ok(json!({"subtotal":subtotal,"shipping":shipping,"vat":vat,"total":total}))
}

pub(super) fn should_refresh(payload: &Value) -> Result<bool, String> {
    let order = req(payload, "order")?;
    let id = str_field(order, "id");
    let persisted = rows(field(payload, "persistedOrders"))
        .iter().chain(rows(field(payload, "persistedOrderIds")).iter())
        .any(|v| v.as_str() == Some(id) || str_field(v, "id") == id);
    Ok(!has_value(field(order, "confirmedAt"))
        && !has_value(field(order, "deletedAt"))
        && !flag(order, "pricesLocked")
        && !persisted)
}

/// A registered customer's active tier wins over a fixed B2B list.
/// Special prices remain per-product, with the route as their fallback.
pub fn effective_registered_reception_price_tier<'a>(route_tier:&'a str,b2b:bool,
    settings:&Value,client:&'a Value)->&'a str{
    let tier=str_field(client,"tier");
    if b2b&&!str_field(client,"id").is_empty()&&super::price_tiers::active(settings,tier){tier}
    else{route_tier}
}

pub fn registered_reception_uses_client_special_prices(b2b:bool,respect_special:Option<bool>,client:&Value)->bool{
    respect_special.unwrap_or(b2b)&&!str_field(client,"id").is_empty()&&str_field(client,"tier")=="special"
}

pub(super) fn reprice_order(payload: &Value) -> Result<Value, String> {
    let mut order = req(payload, "order")?.clone();
    if has_value(field(&order, "confirmedAt")) || flag(&order, "pricesLocked") {
        return Ok(json!({"order":order,"refreshed":false}));
    }
    // An explicit employee edit may refresh persisted orders, but never frozen orders.
    let refresh = flag(payload, "explicitEdit") || should_refresh(payload)?;
    if !refresh {
        return Ok(json!({"order":order,"refreshed":false}));
    }
    let client = req(payload, "client")?;
    let products = payload.get("products")
        .or_else(|| payload.get("state").map(|s| field(s, "products")))
        .ok_or_else(|| "상품 목록 입력이 필요합니다.".to_string())?;
    // Rust also owns the post-reprice freeze. React must not overwrite
    // returned prices with a second, independent TypeScript business rule.
    let order_id=str_field(&order,"id").to_string();
    let frozen:Vec<String>=if flag(payload,"explicitEdit") {Vec::new()} else {
        rows(field(field(field(payload,"state"),"workflow"),"shipments"))
            .iter().filter(|ship|
                str_field(ship,"orderId")==order_id &&
                (flag(ship,"transferred") ||
                 field(ship,"step").as_i64().is_some_and(|step|step>=3)))
            .map(|ship|str_field(ship,"recipientId").to_string()).collect()
    };
    let direct=super::direct_shipment_policy::enabled(&order);
    let state=field(payload,"state");
    let current=super::sales_channel_decision::current_reception_policy(state,&order,client)?;
    use super::sales_channel_policy::{PricingPolicy,TransactionType};
    let registered_tier=current.as_ref().and_then(|p|match &p.pricing{
        PricingPolicy::RegisteredTier(route_tier)=>Some(effective_registered_reception_price_tier(
            route_tier,p.transaction_type==TransactionType::B2B,&state["settings"],client)),
        _=>None,
    });
    if let Some(id)=registered_tier{
        if !super::price_tiers::active(&state["settings"],id){
            return Err("등록된 가격 단계를 선택하세요.".into());
        }
    }
    let recipients = order.get_mut("recipients").and_then(Value::as_array_mut)
        .ok_or_else(|| "수취인 목록을 확인하세요.".to_string())?;
    for recipient in recipients {
        if frozen.iter().any(|id|id==str_field(recipient,"id")) { continue; }
        let items = recipient.get_mut("items").and_then(Value::as_array_mut)
            .ok_or_else(|| "상품 목록을 확인하세요.".to_string())?;
        for item in items {
            if apply_manual_unit_price(item)? {continue;}
            let pid = str_field(item, "productId").to_string();
            let vid = str_field(item, "variantId").to_string();
            if vid.is_empty() {
                if current.is_some(){set(item,"unitPrice",Value::Null)?;}
                continue;
            }
            if let Some(product) = find_by_id(products, &pid) {
                let unit_price = match current.as_ref().map(|p|&p.pricing){
                    Some(PricingPolicy::ClientTier)=>resolve_unit_price(product,&vid,client)?,
                    Some(PricingPolicy::ManualQuote)=>Value::Null,
                    Some(PricingPolicy::RetailPrice)=>super::direct_shipment_policy::catalog_price(product,&vid),
                    Some(PricingPolicy::RegisteredTier(id))=>{
                        let variant=rows(field(product,"variants")).iter().find(|v|str_field(v,"id")==vid);
                        // Restore legacy B2B special-price priority when the route has no override.
                        let special=current.as_ref().filter(|p|registered_reception_uses_client_special_prices(
                            p.transaction_type==TransactionType::B2B,p.respect_client_special_prices,client))
                            .and_then(|_|client_special_price(variant,&vid,client))
                            .and_then(safe).filter(|n|*n>0);
                        let tier=registered_tier.unwrap_or(id);
                        if let Some(n)=special{json!(n)}
                        else if tier=="retail"{super::direct_shipment_policy::catalog_price(product,&vid)}
                        else{variant.and_then(|v|safe(field(v,tier))).filter(|n|*n>0).map_or(Value::Null,|n|json!(n))}
                    },
                    None if direct=>super::direct_shipment_policy::catalog_price(product,&vid),
                    None=>resolve_unit_price(product,&vid,client)?,
                };
                set(item, "unitPrice", unit_price)?;
                if flag(field(item, "modelProposal"), "required") {
                    if let Some(variant) = rows(field(product, "variants"))
                        .iter().find(|v| str_field(v, "id") == vid) {
                        if has_value(field(variant, "url")) {
                            set(item, "url", field(variant, "url").clone())?;
                        }
                    }
                }
            }else if current.is_some(){
                // A stale recognized price must not survive a missing master
                // when the selected policy owns the price.
                set(item,"unitPrice",Value::Null)?;
            }
        }
    }
    Ok(json!({"order":order,"refreshed":true}))
}


/// Reception billing is shipment-aware: each recipient may override VAT,
/// COD, origin and remote-area shipping independently. Never substitute a
/// partial subtotal for a final payable amount.
fn reception_totals(order:&Value,client_exempt:bool,freight:&Value)->Result<Value,String>{
    let recipients=rows(field(order,"recipients"));
    if recipients.is_empty(){
        return Ok(json!({"subtotal":null,"shipping":null,"vat":null,"total":null}));
    }
    let mut subtotals=Vec::with_capacity(recipients.len());
    let mut shippings=Vec::with_capacity(recipients.len());
    let mut vats=Vec::with_capacity(recipients.len());
    let mut pending_recipients=Vec::new();
    for recipient in recipients{
        let bundles=rows(field(freight,"bundles")).iter()
            .filter(|bundle|field(bundle,"recipientId")==field(recipient,"id"))
            .collect::<Vec<_>>();
        let shipping=if super::shipping::pending_dispatch(recipient){None}
            else if client_exempt && !flag(recipient,"quickDelivery"){Some(0)}
            else if bundles.is_empty(){None}
            else{
                bundles.iter()
                    .map(|bundle|safe(field(bundle,"billableCharge")))
                    .collect::<Option<Vec<i64>>>().and_then(checked_sum)
            };
        let amounts=shipment_amounts(order,recipient,shipping)?;
        let subtotal=safe(field(&amounts,"subtotal"));
        let shipping=safe(field(&amounts,"shipping"));
        let vat=safe(field(&amounts,"vat"));
        if subtotal.is_none() || shipping.is_none() || vat.is_none(){
            pending_recipients.push(json!({
                "recipientId":field(recipient,"id"),
                "product":subtotal.is_none(),
                "freight":shipping.is_none(),
                "vat":vat.is_none()
            }));
        }
        subtotals.push(subtotal);
        shippings.push(shipping);
        vats.push(vat);
    }
    let subtotal=subtotals.into_iter().collect::<Option<Vec<_>>>()
        .and_then(checked_sum);
    let shipping=shippings.into_iter().collect::<Option<Vec<_>>>()
        .and_then(checked_sum);
    let vat=vats.into_iter().collect::<Option<Vec<_>>>()
        .and_then(checked_sum);
    let total=payable(subtotal,shipping,vat);
    Ok(json!({
        "subtotal":subtotal,"shipping":shipping,"vat":vat,"total":total,
        "pendingRecipients":pending_recipients
    }))
}

/// Read-only pricing projection for an employee-modified, unconfirmed intake.
/// Both the UI preview and SQLite working-reception writer use THIS route.
pub(super) fn reception_quote(payload:&Value)->Result<Value,String>{
    let state=req(payload,"state")?;
    let client=req(payload,"client")?;
    let original=req(payload,"order")?;
    if has_value(field(original,"confirmedAt")) || flag(original,"pricesLocked"){
        return Err("확정된 주문은 미확정 접수 편집으로 재계산할 수 없습니다.".into());
    }
    let mut resolved=original.clone();
    super::workflow::resolve_reception_sales_channel(state,&mut resolved,client)?;
    reception_quote_resolved(&resolved,state,client)
}

// The per-recipient cache must use the WHOLE order's resolved directory.
fn reception_quote_resolved(original:&Value,state:&Value,client:&Value)->Result<Value,String>{
    let repriced=reprice_order(&json!({
        "order":original,"state":state,"client":client,
        "explicitEdit":true,"persistedOrders":[]
    }))?;
    let order=repriced.get("order").filter(|value|value.is_object())
        .ok_or("Rust 품목 재계산 결과가 없습니다.")?.clone();
    finish_reception_quote(order,state,client)
}

fn finish_reception_quote(mut order:Value,state:&Value,client:&Value)->Result<Value,String>{
    super::shipping::resolve_reception_quote_dispatch(state,&mut order)?;
    // Drafts inherit the selected dealer's default. An explicit recipient
    // override always wins. Store the resolved default for the UI and the
    // first-confirmation workflow; do not modify any confirmed order.
    let current=super::sales_channel_decision::current_reception_policy(state,&order,client)?;
    let scoped_channel=super::shipping::reception_channel(state,&order);
    if current.is_some()&&super::direct_shipment_policy::enabled(&order){
        // The quote and final host validation derive exactly the same
        // selected business, even if the caller supplied an old draft shell.
        let party=super::reception_retail_party(state,&order)?;
        set(&mut order,"clientSnapshot",party)?;
    }
    for row in order["recipients"].as_array_mut().ok_or("수취인 목록을 확인해 주세요.")?{
        row.as_object_mut().ok_or("수취인 입력을 확인해 주세요.")?.remove("lineVatRules");
        prune_line_vat_overrides(row);
    }
    let direct=super::direct_shipment_policy::enabled(&order);
    if let Some(policy)=current.as_ref(){
        // Only a selected trading partner owns this toggle. The synthetic
        // direct/retail party must continue to use the channel's default.
        let apply_vat=(!super::direct_shipment_policy::enabled(&order))
            .then(||field(client,"defaultApplyVat").as_bool()).flatten()
            .unwrap_or(policy.vat.enabled);
        set(&mut order,"applyVat",json!(apply_vat))?;
        for row in order["recipients"].as_array_mut().ok_or("수취인 목록 오류")?{
            // A mixed channel preserves the employee's per-delivery choice.
            // A fixed policy still owns the existing quick flag.
            if !policy.fulfillment_methods.is_legacy_pair(){
                let scoped=super::shipping::reception_location_methods(state,scoped_channel,row)?;
                let actual=scoped.as_ref().unwrap_or(&policy.fulfillment_methods).actual(row)?;
                super::set_quick_delivery(row,actual=="QUICK")?;
                if scoped.is_some(){set(row,"fulfillmentMethod",json!(actual))?;}
                if actual==super::sales_channel_policy::DIRECT_HANDOVER{
                    set(row,"fulfillmentMethod",json!(actual))?;
                    // A direct handover is not a carrier collect shipment,
                    // even if recognition or a legacy draft supplied 020.
                    set(row,"freightCode",json!("010"))?;
                }
            }
            set(row,"vatDefault",json!(apply_vat))?;
            if let Some(mut rules)=policy.vat.line_rules{
                if let Some(preference)=(!direct).then(||field(client,"defaultApplyVat").as_bool()).flatten(){
                    // A trading partner's preference is for items only.
                    // Freight follows its independent sales channel setting.
                    rules.item_default_included=preference;
                }
                set(row,"lineVatRules",rules.to_value())?;
            }
            // The existing VAT editor sets vatOverride and vatRateBps
            // together. Preserve that employee decision.
            if field(row,"vatOverride").as_bool().is_none()||field(row,"vatRateBps").is_null(){
                set(row,"vatRateBps",json!(policy.vat.rate_bps))?;
            }
        }
    }else if super::direct_shipment_policy::enabled(&order){
        super::direct_shipment_policy::default_vat(&mut order)?;
    }else if let Some(default)=field(client,"defaultApplyVat").as_bool(){
        set(&mut order,"applyVat",json!(default))?;
        for row in order["recipients"].as_array_mut().ok_or("수취인 목록 오류")?{
            set(row,"vatDefault",json!(default))?;
        }
    }
    let freight=super::shipping::reception_recommend_for_client(&order,state,client)?;
    let shipping=field(&freight,"total").clone();
    set(&mut order,"shippingFee",shipping)?;
    set(&mut order,"shippingVersion",field(&freight,"version").clone())?;
    let amounts=reception_totals(&order,super::shipping::reception_client_exempt(&order,state,client)?,&freight)?;
    let mut lines=Vec::new();
    let mut taxable_amounts=std::collections::HashMap::new();
    for recipient in rows(field(&order,"recipients")){
        let mut taxable=0;
        for item in rows(field(recipient,"items")){
            let amount=raw_item_amount(item);
            let included=line_trade_included(&order,recipient,Some(item));
            let monetary=line_rules(recipient).and_then(|rules|line_charge_projection(amount?,
                rules.item_input_included,included,vat_rate(recipient).ok()?,rules.charge_by_trade_mode));
            let display=reception_display_parts(&order,recipient,Some(item),amount,&mut taxable);
            lines.push(json!({
                "supplyAmount":display.map(|v|v.0),
                "displayVatAmount":display.map(|v|v.1),
                "chargeAmount":display.map(|v|v.2),
                "recipientId":field(recipient,"id"),
                "itemId":field(item,"id"),
                "productId":field(item,"productId"),
                "variantId":field(item,"variantId"),
                "quantity":field(item,"quantity"),
                "unitPrice":field(item,"unitPrice"),
                "amount":amount,
                "manualUnitPrice":field(item,"manualUnitPrice"),
                "vatIncluded":included,"lineVatConfigured":line_rules(recipient).is_some(),
                "chargeSelected":reception_item_vat_selected(&order,recipient,Some(item)),
                "vatPreviewRate":vat_rate(recipient).ok(),
                "vatPreviewInputIncluded":line_rules(recipient).map(|rules|rules.item_input_included),
                "vatAmount":monetary.map(|m|m.1),
                "transactionAmount":monetary.map(|m|m.0),"totalAmount":monetary.map(|m|m.2),
            }));
        }
        taxable_amounts.insert(str_field(recipient,"id"),taxable);
    }
    let freight_lines=rows(field(&freight,"bundles")).iter().map(|bundle|->Result<Value,String>{
        let mut line=json!({
        "recipientId":field(bundle,"recipientId"),
        "origin":field(bundle,"origin"),
        "appliedCharge":field(bundle,"appliedCharge"),
        "billableCharge":field(bundle,"billableCharge"),
        "billingReason":field(bundle,"billingReason"),
        "freightCode":field(bundle,"freightCode"),
        "source":field(bundle,"source"),
        });
        if let Some(policy)=current.as_ref(){
            // Preserve the native per-recipient total for split shipments.
            let recipient=rows(field(&order,"recipients")).iter()
                .find(|row|field(row,"id")==field(bundle,"recipientId"));
            if let Some(row)=recipient.filter(|r|str_field(r,"dispatchOriginSource")=="AUTO"&&str_field(r,"dispatchOrigin").is_empty()){
                let total=if super::shipping::pending_dispatch(row){None}else{
                    rows(field(&freight,"bundles")).iter().filter(|b|field(b,"recipientId")==field(row,"id"))
                        .map(|b|safe(field(b,"billableCharge"))).collect::<Option<Vec<_>>>().and_then(checked_sum)
                };
                line["recipientCharge"]=json!(total);
            }
            let row=recipient.unwrap_or(&Value::Null);
            let scoped=super::shipping::reception_location_methods(state,scoped_channel,row)?;
            let available=scoped.as_ref().unwrap_or(&policy.fulfillment_methods);
            line["fulfillmentMethod"]=json!(available.actual(row)?);
            if available.is_legacy_pair(){
                line["quickDeliveryEditable"]=json!(true);
            }
            if let super::sales_channel_policy::FulfillmentMethods::Choices(methods)=available{
                line["fulfillmentMethods"]=json!(methods);
            }
        }
        if let Some(row)=rows(field(&order,"recipients")).iter().find(|r|field(r,"id")==field(bundle,"recipientId")){
            let included=line_trade_included(&order,row,None);
            line["vatIncluded"]=json!(included);
            line["chargeSelected"]=json!(reception_item_vat_selected(&order,row,None));
            line["lineVatConfigured"]=json!(line_rules(row).is_some());
            let raw=if super::shipping::pending_dispatch(row){None}
            else if super::shipping::reception_client_exempt(&order,state,client)?&&!flag(row,"quickDelivery"){
                Some(0)
            }
            else{
                rows(field(&freight,"bundles")).iter().filter(|b|field(b,"recipientId")==field(row,"id"))
                    .map(|b|safe(field(b,"billableCharge"))).collect::<Option<Vec<_>>>().and_then(checked_sum)
            };
            line["vatPreviewBase"]=json!(raw);
            line["vatPreviewRate"]=json!(vat_rate(row).ok());
            line["vatPreviewInputIncluded"]=json!(line_rules(row).map(|rules|rules.freight_input_included));
            if let Some(rules)=line_rules(row){
                let monetary=raw.and_then(|amount|line_charge_projection(amount,rules.freight_input_included,
                    included,vat_rate(row).ok()?,rules.charge_by_trade_mode));
                line["vatAmount"]=json!(monetary.map(|m|m.1));
                line["transactionAmount"]=json!(monetary.map(|m|m.0));
                line["totalAmount"]=json!(monetary.map(|m|m.2));
            }
            let mut taxable=taxable_amounts.get(str_field(row,"id")).copied().unwrap_or_default();
            let display=reception_display_parts(&order,row,None,raw,&mut taxable);
            line["supplyAmount"]=json!(display.map(|v|v.0));
            line["displayVatAmount"]=json!(display.map(|v|v.1));
            line["chargeAmount"]=json!(display.map(|v|v.2));
            if line["fulfillmentMethod"].as_str().map_or(row["quickDelivery"]!=true,|m|m=="PARCEL"){
                line["senderPreview"]=super::reconciliation::delivery_sender_preview(state,&order,row,str_field(bundle,"origin"));
            }
        }
        Ok(line)
    }).collect::<Result<Vec<_>,String>>()?;
    Ok(json!({
        "order":order,"totals":amounts,"linePrices":lines,
        "freightLines":freight_lines
    }))
}

/// Ephemeral native cache for employee edit previews only. The owning host
/// keeps it in memory; neither persisted drafts nor remote callers supply
/// cached money. Full quote remains the final approval/write authority.
/// Compare complete pricing masters conservatively, and the exact recipient
/// inputs, so a changed price, tariff, VAT, address or override cannot leak.
#[derive(Default)]
pub struct ReceptionEditQuoteCache{
    master:Option<Value>,
    order_header:Option<Value>,
    entries:std::collections::HashMap<String,RecipientQuoteEntry>,
    #[cfg(test)]
    recalculations:usize,
    #[cfg(test)]
    repricings:usize,
}
struct RecipientQuoteEntry{
    input:Value,
    quote:Value,
}
impl ReceptionEditQuoteCache{
    pub fn quote(&mut self,payload:&Value)->Result<Value,String>{
        let state=req(payload,"state")?;
        let client=req(payload,"client")?;
        let original=req(payload,"order")?;
        if has_value(field(original,"confirmedAt")) || flag(original,"pricesLocked"){
            return reception_quote(payload);
        }
        let mut resolved=original.clone();
        super::workflow::resolve_reception_sales_channel(state,&mut resolved,client)?;
        let original=&resolved;
        // v2 price and downstream freight/VAT dependencies are being
        // connected in SC-07. Use the existing full authoritative quote
        // until its recipient-cache version contract is connected as well.
        if super::sales_channel_decision::selected_current_channel(state,original).is_some(){
            return reception_quote(payload);
        }
        let recipients=rows(field(original,"recipients"));
        let mut ids=std::collections::HashSet::new();
        if recipients.is_empty() || recipients.len()>100 ||
            str_field(original,"id").is_empty() ||
            recipients.iter().any(|row|{
                let id=str_field(row,"id");
                id.is_empty() || !ids.insert(id)
            }){
            return reception_quote(payload);
        }
        let mut header=original.clone();
        header.as_object_mut().ok_or("발주서 형식 오류")?.remove("recipients");
        // Recipient edits must not invalidate all other recipient cache
        // entries. Only the channel default and location eligibility are
        // shared dependencies; each recipient remains its own cache key.
        let dispatch_locations=rows(field(field(state,"settings"),"dispatchLocations")).iter()
            .map(|r|json!({"id":field(r,"id"),"active":field(r,"active"),"mode":field(r,"mode")})).collect::<Vec<_>>();
        let master=json!({"products":field(state,"products"),
            "shipping":field(state,"shipping"),"client":client,
            "dispatch":super::shipping::reception_dispatch_basis(state,&header),
            "dispatchLocations":dispatch_locations});
        // These two derived fields are overwritten by every native quote.
        if let Some(map)=header.as_object_mut(){
            map.remove("shippingFee");
            map.remove("shippingVersion");
        }
        if self.master.as_ref()!=Some(&master) || self.order_header.as_ref()!=Some(&header){
            self.entries.clear();
            self.master=Some(master);
            self.order_header=Some(header);
        }
        self.entries.retain(|id,_|ids.contains(id.as_str()));
        let mut quoted_rows=Vec::with_capacity(recipients.len());
        let mut amounts=Vec::with_capacity(recipients.len());
        let mut lines=Vec::new();
        let mut freight_lines=Vec::new();
        let mut versions=Vec::new();
        let mut pending=Vec::new();
        // Match shipping::recommend's exact version string, including key
        // ordering within each group. Do not parse/re-serialize that string.
        let epoch=field(field(state,"shipping"),"epoch").as_i64().unwrap_or(1);
        let prefix=format!("{{\"epoch\":{epoch},\"groups\":[");
        for recipient in recipients{
            let id=str_field(recipient,"id");
            if !self.entries.get(id).is_some_and(|entry|entry.input==*recipient){
                let mut single=original.clone();
                set(&mut single,"recipients",json!([recipient]))?;
                #[cfg(test)]
                {self.recalculations+=1;}
                // A freight/VAT/address-only edit cannot change the line
                // unit prices: the exact items and price master are unchanged.
                // Keep the new recipient metadata and the native priced items.
                let reusable_items=self.entries.get(id)
                    .filter(|entry|field(&entry.input,"items")==field(recipient,"items"))
                    .and_then(|entry|rows(field(field(&entry.quote,"order"),"recipients")).first())
                    .and_then(|row|row.get("items"))
                    .filter(|items|items.is_array()).cloned();
                let quote=if let Some(items)=reusable_items{
                    set(&mut single["recipients"][0],"items",items)?;
                    finish_reception_quote(single,state,client)?
                }else{
                    #[cfg(test)]
                    {self.repricings+=1;}
                    reception_quote_resolved(&single,state,client)?
                };
                self.entries.insert(id.to_owned(),RecipientQuoteEntry{
                    input:recipient.clone(),quote
                });
            }
            let quote=&self.entries.get(id).ok_or("수취인 계산 캐시 누락")?.quote;
            let quoted=rows(field(field(quote,"order"),"recipients"));
            if quoted.len()!=1{return reception_quote(payload);}
            quoted_rows.push(quoted[0].clone());
            amounts.push(field(quote,"totals").clone());
            lines.extend(rows(field(quote,"linePrices")).iter().cloned());
            freight_lines.extend(rows(field(quote,"freightLines")).iter().cloned());
            pending.extend(rows(field(field(quote,"totals"),"pendingRecipients")).iter().cloned());
            let version=str_field(field(quote,"order"),"shippingVersion");
            let Some(inner)=version.strip_prefix(&prefix).and_then(|v|v.strip_suffix("]}"))
                else{return reception_quote(payload);};
            if !inner.is_empty(){versions.push(inner.to_owned());}
        }
        let sum=|key:&str|amounts.iter().map(|amount|safe(field(amount,key)))
            .collect::<Option<Vec<_>>>().and_then(checked_sum);
        let subtotal=sum("subtotal");
        let shipping=sum("shipping");
        let vat=sum("vat");
        let total=payable(subtotal,shipping,vat);
        // shippingFee on the order is the aggregate bundle quote, not the
        // per-recipient total (a recipient with no bundles remains pending).
        let shipping_fee=if quoted_rows.iter().any(super::shipping::pending_dispatch){None}
            else if !super::direct_shipment_policy::enabled(original) && flag(client,"shippingFeeExcluded") &&
            !rows(field(original,"recipients")).iter().any(|row|flag(row,"quickDelivery")){Some(0)}
            else if freight_lines.is_empty(){None}
            else{freight_lines.iter().map(|line|safe(field(line,"billableCharge")))
                .collect::<Option<Vec<_>>>().and_then(checked_sum)};
        let mut order=original.clone();
        if let Some(default)=field(client,"defaultApplyVat").as_bool(){
            set(&mut order,"applyVat",json!(default))?;
        }
        set(&mut order,"recipients",json!(quoted_rows))?;
        set(&mut order,"shippingFee",json!(shipping_fee))?;
        set(&mut order,"shippingVersion",json!(format!("{prefix}{}]}}",versions.join(","))))?;
        Ok(json!({"order":order,
            "totals":{"subtotal":subtotal,"shipping":shipping,"vat":vat,"total":total,
                "pendingRecipients":pending},
            "linePrices":lines,"freightLines":freight_lines}))
    }
}

#[cfg(test)]
mod reception_edit_cache_tests{
    use super::*;
    #[test]
    fn recipient_cache_matches_full_quote_after_freight_vat_master_and_address_edits(){
        let mut payload=json!({
            "state":{"products":[{"id":"p","origin":"FACTORY","variants":[{"id":"v","wholesale":10000}]}],
                "shipping":{"epoch":1,"productRules":{"p":{"version":"p1","fees":{"1":3000}}}}},
            "client":{"id":"c","tier":"wholesale"},
            "order":{"id":"draft","applyVat":true,"recipients":[
                {"id":"a","address":"서울특별시 중구 세종대로 1","freightCode":"010",
                    "shippingCharges":{"FACTORY":3000},"items":[{"id":"i1","productId":"p","variantId":"v","quantity":1,"origin":"FACTORY"}]},
                {"id":"b","address":"제주특별자치도 제주시 연동 1","freightCode":"010",
                    "shippingCharges":{"FACTORY":3000},"items":[{"id":"i2","productId":"p","variantId":"v","quantity":1,"origin":"FACTORY"}]}
            ]}
        });
        let mut cache=ReceptionEditQuoteCache::default();
        assert_eq!(cache.quote(&payload).unwrap(),reception_quote(&payload).unwrap());
        let unchanged=cache.entries["b"].quote.clone();
        assert_eq!((cache.recalculations,cache.repricings),(2,2));
        payload["order"]["recipients"][0]["shippingCharges"]["FACTORY"]=json!(4000);
        assert_eq!(cache.quote(&payload).unwrap(),reception_quote(&payload).unwrap());
        assert_eq!(cache.entries["b"].quote,unchanged);
        assert_eq!((cache.recalculations,cache.repricings),(3,2));
        payload["order"]["recipients"][0]["freightCode"]=json!("020");
        payload["order"]["recipients"][0]["vatOverride"]=json!(false);
        assert_eq!(cache.quote(&payload).unwrap(),reception_quote(&payload).unwrap());
        payload["order"]["recipients"][1]["address"]=json!("서울특별시 강남구 테헤란로 1");
        assert_eq!(cache.quote(&payload).unwrap(),reception_quote(&payload).unwrap());
        payload["state"]["products"][0]["variants"][0]["wholesale"]=json!(12000);
        assert_eq!(cache.quote(&payload).unwrap(),reception_quote(&payload).unwrap());
        payload["state"]["shipping"]["epoch"]=json!(2);
        assert_eq!(cache.quote(&payload).unwrap(),reception_quote(&payload).unwrap());
        payload["order"]["recipients"][1]["items"]=json!([]);
        assert_eq!(cache.quote(&payload).unwrap(),reception_quote(&payload).unwrap());
        payload["client"]["shippingFeeExcluded"]=json!(true);
        assert_eq!(cache.quote(&payload).unwrap(),reception_quote(&payload).unwrap());
    }
}

#[cfg(test)]
mod migration_tests {
    use super::*;
    #[test]
    fn shared_vat_rule_matches_reported_order_and_preserves_explicit_overrides(){
        let order=json!({"applyVat":false,"recipients":[{
            "id":"r","vatDefault":true,"items":[
                {"productId":"p","variantId":"v","unitPrice":45000,"quantity":2}
            ]}]});
        let freight=json!({"bundles":[{"recipientId":"r","billableCharge":5200}]});
        let row=&order["recipients"][0];
        let expected=json!({"subtotal":90000,"shipping":5200,"vat":9520,"total":104720});
        assert_eq!(shipment_amounts(&order,row,Some(5200)).unwrap(),expected);
        let quote=reception_totals(&order,false,&freight).unwrap();
        for key in ["subtotal","shipping","vat","total"]{assert_eq!(quote[key],expected[key]);}
        let mut edited=row.clone();
        edited["vatRateBps"]=json!(750);
        assert_eq!(shipment_amounts(&order,&edited,Some(5200)).unwrap()["vat"],7140);
        edited["vatOverride"]=json!(false);
        assert_eq!(shipment_amounts(&order,&edited,Some(5200)).unwrap()["total"],95200);
        edited["vatOverride"]=json!(true);
        edited["vatRateBps"]=json!(1000);
        assert_eq!(shipment_amounts(&order,&edited,Some(0)).unwrap()["total"],99000);
        assert!(shipment_amounts(&order,&edited,None).unwrap()["total"].is_null());
        assert_eq!(calculate_vat(Some(5),Some(0),true,1000),Some(1));
        assert_eq!(calculate_vat(Some(4),Some(0),true,1000),Some(0));
        let mut frozen=order.clone();
        frozen["shippingFee"]=json!(5200);
        frozen["pricesLocked"]=json!(true);
        frozen["vatAmount"]=json!(1234);
        assert_eq!(totals(&frozen,&json!({})).unwrap()["vat"],1234);
    }
    #[test]
    fn selected_manual_quote_route_never_inserts_catalog_price_and_quotes_actual_tax(){
        let mut payload=json!({
            "state":{"products":[{"id":"p","origin":"FACTORY","variants":[{"id":"v","wholesale":80500}]}],
                "shipping":{"epoch":1},"settings":{
                    "businessProfiles":[{"id":"b","active":true}],
                    "dispatchLocations":[{"id":"FACTORY","mode":"REQUEST","active":true,"fulfillmentMethods":["PARCEL","QUICK"]}],
                    "salesChannels":[{"id":"manual","businessId":"b","platform":"b2b","active":true,
                        "defaultDispatchLocationId":"FACTORY",
                        "policy":{"version":2,"transactionType":"B2B","fulfillmentMethod":"PARCEL_QUICK",
                            "pricing":"MANUAL_QUOTE","sender":"RECOGNIZED_CLIENT","freight":"DELIVERY_GROUP",
                            "vat":{"enabled":true,"rateBps":1000,"lineRules":{"itemInputIncluded":true,
                                "freightInputIncluded":false,"itemDefaultIncluded":false,
                                "freightDefaultIncluded":true,"chargeByTradeMode":true}}}}]}},
            "client":{"id":"c","tier":"wholesale"},
            "order":{"id":"draft","orderType":"AGENCY","salesChannelId":"manual","salesChannelSelection":"MANUAL",
                "businessId":"b","freightCode":"010","recipients":[
                    {"id":"r","dispatchOrigin":"FACTORY","address":"서울특별시 중구 세종대로 1",
                        "shippingCharges":{"FACTORY":3000},"items":[
                            {"id":"i","productId":"p","variantId":"v","origin":"FACTORY","unitPrice":80500,"quantity":2}]}]}
        });
        let pending=reception_quote(&payload).unwrap();
        assert!(pending["linePrices"][0]["unitPrice"].is_null());
        assert!(pending["totals"]["total"].is_null());
        payload["order"]["recipients"][0]["items"][0]["manualUnitPrice"]=json!(5500);
        let ready=reception_quote(&payload).unwrap();
        assert_eq!(ready["linePrices"][0]["unitPrice"],5500);
        assert_eq!(ready["linePrices"][0]["transactionAmount"],10000);
        assert_eq!(ready["linePrices"][0]["totalAmount"],10000);
        assert_eq!(ready["linePrices"][0]["vatAmount"],0);
        assert_eq!(ready["freightLines"][0]["totalAmount"],3300);
        assert_eq!(ready["freightLines"][0]["vatAmount"],300);
        assert_eq!(ready["totals"]["total"],13300);
        assert_eq!(ready["order"]["recipients"][0]["lineVatRules"]["chargeByTradeMode"],true);
        assert_eq!(ReceptionEditQuoteCache::default().quote(&payload).unwrap(),ready);
    }
    #[test]
    fn dealer_vat_default_is_shared_by_cached_and_full_reception(){
        let mut payload=json!({
            "state":{"products":[{"id":"p","origin":"FACTORY","variants":[{"id":"v","wholesale":45000}]}],
                "shipping":{"epoch":1}},
            "client":{"id":"c","tier":"wholesale","defaultApplyVat":true},
            "order":{"id":"draft","applyVat":false,"recipients":[
                {"id":"r","dispatchOrigin":"FACTORY","address":"서울특별시 중구 세종대로 1",
                    "shippingCharges":{"FACTORY":5200},
                    "items":[{"id":"i","productId":"p","variantId":"v","origin":"FACTORY","quantity":2}]}
            ]}
        });
        let mut cache=ReceptionEditQuoteCache::default();
        let full=reception_quote(&payload).unwrap();
        assert_eq!(full["totals"]["total"],104720);
        assert_eq!(full["order"]["recipients"][0]["vatDefault"],true);
        assert_eq!(cache.quote(&payload).unwrap(),full);
        payload["order"]["recipients"][0]["vatOverride"]=json!(false);
        let edited=reception_quote(&payload).unwrap();
        assert_eq!(edited["totals"]["total"],95200);
        assert_eq!(cache.quote(&payload).unwrap(),edited);
    }
    #[test]
    fn freight_billing_reasons_distinguish_exempt_missing_collect_and_zero(){
        let mut payload=json!({
            "state":{"products":[{"id":"p","origin":"FACTORY","variants":[{"id":"v","wholesale":10000}]}],
                "shipping":{"epoch":1}},
            "client":{"id":"c","tier":"wholesale","shippingFeeExcluded":false},
            "order":{"id":"draft","freightCode":"010","applyVat":true,"recipients":[
                {"id":"r","dispatchOrigin":"FACTORY","address":"서울특별시 중구 세종대로 1",
                    "items":[{"id":"i","productId":"p","variantId":"v","origin":"FACTORY","quantity":1}]}
            ]}
        });
        let missing=reception_quote(&payload).unwrap();
        assert_eq!(missing["freightLines"][0]["billingReason"],"UNREGISTERED");
        assert!(missing["freightLines"][0]["billableCharge"].is_null());
        assert!(missing["totals"]["total"].is_null());
        payload["client"]["shippingFeeExcluded"]=json!(true);
        let waived=reception_quote(&payload).unwrap();
        assert_eq!(waived["freightLines"][0]["billingReason"],"EXEMPT");
        assert!(waived["freightLines"][0]["appliedCharge"].is_null());
        assert_eq!(waived["freightLines"][0]["billableCharge"],0);
        assert_eq!(waived["totals"]["total"],11000);
        payload["order"]["recipients"][0]["shippingCharges"]=json!({"FACTORY":3000});
        let waived_manual=reception_quote(&payload).unwrap();
        assert_eq!(waived_manual["freightLines"][0]["appliedCharge"],3000);
        assert_eq!(waived_manual["freightLines"][0]["billableCharge"],0);
        assert_eq!(waived_manual["order"]["recipients"][0]["shippingCharges"]["FACTORY"],3000);
        payload["client"]["shippingFeeExcluded"]=json!(false);
        let prepaid=reception_quote(&payload).unwrap();
        assert_eq!(prepaid["freightLines"][0]["billableCharge"],3000);
        payload["order"]["recipients"][0]["shippingCharges"]["FACTORY"]=json!(0);
        let zero=reception_quote(&payload).unwrap();
        assert_eq!(zero["freightLines"][0]["billingReason"],"CHARGED");
        assert_eq!(zero["freightLines"][0]["billableCharge"],0);
        payload["order"]["recipients"][0]["shippingCharges"]["FACTORY"]=Value::Null;
        payload["order"]["freightCode"]=json!("020");
        let collect=reception_quote(&payload).unwrap();
        assert_eq!(collect["freightLines"][0]["billingReason"],"COLLECT");
        assert_eq!(collect["freightLines"][0]["billableCharge"],0);
        assert_eq!(collect["totals"]["total"],11000);
    }
    #[test]
    fn native_reception_quote_multiplies_quantity_and_manual_price_and_freight() {
        let state=json!({"products":[{"id":"p","variants":[{"id":"v",
            "wholesale":12000}]}],"shipping":{"epoch":1}});
        let order=json!({"id":"draft","raw":"가상","orderType":"AGENCY",
            "recipients":[{"id":"r","address":"제주특별자치도 제주시 연동 1",
                "freightCode":"010","dispatchOrigin":"FACTORY",
                "shippingCharges":{"FACTORY":3000},
                "remoteDelivery":{"address":"제주특별자치도 제주시 연동 1",
                    "checked":true,"manual":true},
                "items":[{"id":"i","productId":"p","variantId":"v",
                    "quantity":2,"unitPrice":9900,"manualUnitPrice":9900,
                    "origin":"FACTORY"}]}]});
        let client=json!({"id":"c","tier":"wholesale"});
        let quote=reception_quote(&json!({"order":order,"state":state,"client":client}))
            .unwrap();
        assert_eq!(quote["linePrices"][0]["unitPrice"],9900);
        assert_eq!(quote["linePrices"][0]["amount"],19800);
        assert_eq!(quote["freightLines"][0]["appliedCharge"],6000);
        assert_eq!(quote["totals"]["subtotal"],19800);
        assert_eq!(quote["totals"]["shipping"],6000);
        assert_eq!(quote["totals"]["total"],25800);
        // The old agency and dealer routes each accept a parcel and a quick
        // delivery in the same reception. Only the parcel receives the island
        // surcharge and the customer's parcel freight exemption.
        let mut mixed = order;
        let mut quick = mixed["recipients"][0].clone();
        quick["id"] = json!("quick-recipient");
        quick["items"][0]["id"] = json!("quick-item");
        quick["quickDelivery"] = json!(true);
        quick["shippingCharges"]["FACTORY"] = json!(25000);
        mixed["recipients"].as_array_mut().unwrap().push(quick);
        let mut exempt_client = client;
        exempt_client["shippingFeeExcluded"] = json!(true);
        for order_type in ["AGENCY", "DEALER"] {
            mixed["orderType"] = json!(order_type);
            let quote = reception_quote(&json!({
                "order":mixed,"state":state,"client":exempt_client
            })).unwrap();
            assert_ne!(quote["order"]["recipients"][0]["quickDelivery"], true);
            assert_eq!(quote["order"]["recipients"][1]["quickDelivery"], true);
            let parcel = &quote["freightLines"][0];
            let quick = &quote["freightLines"][1];
            assert_eq!(parcel["recipientId"], "r");
            assert_eq!(parcel["appliedCharge"], 6000);
            assert_eq!(parcel["billableCharge"], 0);
            assert_eq!(quick["recipientId"], "quick-recipient");
            assert_eq!(quick["appliedCharge"], 25000);
            assert_eq!(quick["billableCharge"], 25000);
            assert_eq!(quote["totals"]["shipping"], 25000);
            // Exercise the selected CURRENT channel in addition to the old
            // compatibility path above. The same recipient data and expected
            // charges make accidental order-wide flag replacement visible.
            let mut selected_state=state.clone();
            selected_state["settings"]=json!({
                "businessProfiles":[{"id":"b","active":true}],
                "dispatchLocations":[{"id":"FACTORY","mode":"REQUEST","active":true,"fulfillmentMethods":["PARCEL","QUICK"]}],
                "salesChannels":[{"id":"mixed","businessId":"b","platform":"B2B 접수","active":true,
                    "defaultDispatchLocationId":"FACTORY",
                    "policy":{"version":2,"transactionType":"B2B","fulfillmentMethod":"PARCEL_QUICK",
                        "pricing":"CLIENT_TIER","sender":if order_type=="AGENCY"{"RECOGNIZED_CLIENT"}else{"REGISTERED_SENDER"},
                        "freight":"DELIVERY_GROUP","vat":{"enabled":false,"rateBps":1000}}}]
            });
            if order_type=="DEALER"{selected_state["settings"]["salesChannels"][0]["senderId"]=json!("registered-sender");}
            let mut selected=mixed.clone();
            selected["salesChannelId"]=json!("mixed");
            selected["businessId"]=json!("b");
            selected["salesChannelSelection"]=json!("MANUAL");
            let current=reception_quote(&json!({"order":selected,"state":selected_state,"client":exempt_client})).unwrap();
            assert_ne!(current["order"]["recipients"][0]["quickDelivery"],true);
            assert_eq!(current["order"]["recipients"][1]["quickDelivery"],true);
            assert_eq!(current["freightLines"][0]["fulfillmentMethod"],"PARCEL");
            assert_eq!(current["freightLines"][0]["appliedCharge"],6000);
            assert_eq!(current["freightLines"][0]["billableCharge"],0);
            assert_eq!(current["freightLines"][1]["fulfillmentMethod"],"QUICK");
            assert_eq!(current["freightLines"][1]["appliedCharge"],25000);
            assert_eq!(current["freightLines"][1]["billableCharge"],25000);
            assert_eq!(current["totals"]["shipping"],25000);

            let mut draft=selected.clone();
            draft["recipients"].as_array_mut().unwrap().truncate(1);
            let row=&mut draft["recipients"][0];
            row.as_object_mut().unwrap().remove("dispatchOrigin");
            row["shippingCharges"]=json!({"FACTORY":3000,"STORE":2500});
            row["items"].as_array_mut().unwrap().push(json!({"id":"extra","productId":"extra",
                "variantId":"extra-v","quantity":1,"manualUnitPrice":1000}));
            selected_state["products"][0]["origin"]=json!("FACTORY");
            selected_state["products"].as_array_mut().unwrap().push(json!({"id":"extra","origin":"",
                "variants":[{"id":"extra-v","wholesale":1000}]}));
            selected_state["settings"]["salesChannels"][0]["defaultDispatchLocationId"]=json!("");
            let pending=reception_quote(&json!({"order":draft,"state":selected_state,"client":exempt_client})).unwrap();
            assert_eq!(pending["totals"]["subtotal"],20800);
            assert!(pending["totals"]["total"].is_null()&&pending["order"]["shippingFee"].is_null());
            assert_eq!(pending["totals"]["pendingRecipients"][0]["freight"],true);
            assert!(super::super::issues::order_issues_with_actions(&pending["order"]).iter().any(|i|i["kind"]=="ORIGIN"));
            selected_state["settings"]["dispatchLocations"].as_array_mut().unwrap().push(
                json!({"id":"STORE","mode":"DIRECT","active":true,"fulfillmentMethods":["PARCEL"]}));
            selected_state["products"][1]["origin"]=json!("STORE");
            let split=reception_quote(&json!({"order":pending["order"],"state":selected_state,"client":{"id":"c","tier":"wholesale"}})).unwrap();
            assert_eq!(split["freightLines"].as_array().unwrap().len(),2);
            assert_eq!(split["totals"]["shipping"],11000);
            assert_eq!(split["totals"]["total"],31800);
            assert!(split["order"]["recipients"][0]["dispatchOrigin"].is_null());
            assert!(!super::super::issues::order_issues_with_actions(&split["order"]).iter().any(|i|i["kind"]=="ORIGIN"));
        }
    }
    #[test]
    fn explicit_route_projects_live_methods_to_actual_dispatch_origins(){
        let mut state=json!({"products":[{"id":"p","origin":"FACTORY","variants":[{"id":"v","wholesale":20000}]}],
            "shipping":{"epoch":1},"settings":{
                "businessProfiles":[{"id":"b","active":true}],
                "dispatchLocations":[
                    {"id":"FACTORY","mode":"REQUEST","active":true,"fulfillmentMethods":["QUICK"]},
                    {"id":"STORE","mode":"DIRECT","active":true,"fulfillmentMethods":["PARCEL"]}],
                "salesChannels":[{"id":"c","businessId":"b","platform":"B2B 접수","active":true,
                    "defaultDispatchLocationId":"STORE","dispatchLocationIds":["STORE","FACTORY"],
                    "policy":{"version":2,"transactionType":"B2B","fulfillmentMethod":"PARCEL",
                        "pricing":"CLIENT_TIER","sender":"RECOGNIZED_CLIENT","freight":"DELIVERY_GROUP",
                        "vat":{"enabled":false,"rateBps":1000}}}]}});
        let order=json!({"id":"d","orderType":"AGENCY","salesChannelId":"c","businessId":"b",
            "salesChannelSelection":"MANUAL","recipients":[{"id":"r","address":"서울 중구 세종대로 110",
                "freightCode":"010","items":[{"id":"i","productId":"p","variantId":"v","quantity":1}]}]});
        let client=json!({"id":"client","tier":"wholesale"});
        let run=|state:&Value|reception_quote(&json!({"order":order,"state":state,"client":client}));
        let quick=run(&state).unwrap();
        assert_eq!(quick["order"]["recipients"][0]["dispatchOrigin"],"FACTORY");
        assert_eq!(quick["order"]["recipients"][0]["fulfillmentMethod"],"QUICK");
        assert_eq!(quick["freightLines"][0]["fulfillmentMethods"],json!(["QUICK"]));
        state["products"][0]["origin"]=json!("");
        let parcel=run(&state).unwrap();
        assert_eq!(parcel["order"]["recipients"][0]["dispatchOrigin"],"STORE");
        assert_eq!(parcel["freightLines"][0]["fulfillmentMethods"],json!(["PARCEL"]));
        let mut split=order.clone();
        let mut second=split["recipients"][0]["items"][0].clone();
        second["id"]=json!("second");second["productId"]=json!("second");
        state["products"].as_array_mut().unwrap().push(json!({"id":"second","origin":"FACTORY",
            "variants":[{"id":"v","wholesale":20000}]}));
        second["sources"]=json!([{"recipientId":"r","targetId":"second","field":"item"}]);
        split["recipients"][0]["items"].as_array_mut().unwrap().push(second);
        split["manualClassification"]=json!({"assignments":{
            "item-range":{"recipientId":"r","itemId":"second","field":"item"},
            "address-range":{"recipientId":"r","field":"address"}
        }});
        let split_quote=|state:&Value|reception_quote(&json!({"order":split,"state":state,"client":client}));
        let consolidated=split_quote(&state).unwrap();
        assert_eq!(consolidated["order"]["recipients"].as_array().unwrap().len(),1);
        assert_eq!(consolidated["order"]["recipients"][0]["dispatchOrigin"],"FACTORY");
        assert_eq!(consolidated["order"]["recipients"][0]["items"].as_array().unwrap().len(),2);
        state["products"][0]["origin"]=json!("STORE");
        let divided=split_quote(&state).unwrap();
        let rows=divided["order"]["recipients"].as_array().unwrap();
        assert_eq!(rows.len(),2);
        assert_ne!(rows[0]["id"],rows[1]["id"]);
        assert_eq!(rows[0]["address"],rows[1]["address"]);
        assert_eq!(rows[0]["dispatchOrigin"],"STORE");
        assert_eq!(rows[1]["dispatchOrigin"],"FACTORY");
        assert_eq!(rows[0]["fulfillmentMethod"],"PARCEL");
        assert_eq!(rows[1]["fulfillmentMethod"],"QUICK");
        assert_eq!(rows[1]["dispatchSplitFrom"],"r");
        assert_eq!(rows[0]["items"].as_array().unwrap().len(),1);
        assert_eq!(rows[1]["items"].as_array().unwrap().len(),1);
        assert_eq!(rows[0]["items"][0]["id"],"i");
        assert_eq!(rows[1]["items"][0]["id"],"second");
        assert_eq!(rows[1]["items"][0]["sources"][0]["recipientId"],rows[1]["id"]);
        assert_eq!(divided["order"]["manualClassification"]["assignments"]["item-range"]["recipientId"],rows[1]["id"]);
        assert_eq!(divided["order"]["manualClassification"]["assignments"]["address-range"]["recipientId"],"r");
        assert_eq!(divided["freightLines"].as_array().unwrap().len(),2);
        let repeat=reception_quote(&json!({"order":divided["order"],"state":state,"client":client})).unwrap();
        assert_eq!(repeat["order"]["recipients"],divided["order"]["recipients"],"splitting is idempotent");
        state["settings"]["dispatchLocations"][1]["fulfillmentMethods"]=json!(["QUICK"]);
        let same_method=split_quote(&state).unwrap();
        assert_eq!(same_method["order"]["recipients"].as_array().unwrap().len(),2,"equal methods do not make different origins equivalent");
        state["products"][1]["origin"]=json!("STORE");
        let both_fixed=split_quote(&state).unwrap();
        assert_eq!(both_fixed["order"]["recipients"].as_array().unwrap().len(),1);
        assert_eq!(both_fixed["freightLines"].as_array().unwrap().len(),1);
        state["products"][0]["origin"]=json!("");
        assert_eq!(run(&state).unwrap()["freightLines"][0]["fulfillmentMethod"],"QUICK");
        state["settings"]["salesChannels"][0]["dispatchLocationIds"]=json!(["FACTORY"]);
        assert!(run(&state).is_err(),"representative must stay inside the selected list");
    }
    #[test]
    fn two_recipients_with_complete_freight_and_mixed_vat_get_order_total(){
        let state=json!({"products":[{"id":"p","variants":[{"id":"v",
            "wholesale":59000}]}],"shipping":{"epoch":1}});
        let order=json!({"id":"draft","raw":"가상","orderType":"AGENCY",
            "applyVat":false,"recipients":[
              {"id":"r1","address":"제주특별자치도 제주시 연동 1",
                "freightCode":"010","dispatchOrigin":"FACTORY",
                "shippingCharges":{"FACTORY":3000},
                "remoteDelivery":{"address":"제주특별자치도 제주시 연동 1",
                    "checked":true,"manual":true},
                "vatOverride":true,
                "items":[{"id":"i1","productId":"p","variantId":"v",
                    "quantity":4,"unitPrice":59000,"manualUnitPrice":59000,
                    "origin":"FACTORY"}]},
              {"id":"r2","address":"서울특별시 중구 세종대로 1",
                "freightCode":"010","dispatchOrigin":"STORE",
                "shippingCharges":{"STORE":2500},
                "vatOverride":false,
                "items":[{"id":"i2","productId":"p","variantId":"v",
                    "quantity":1,"unitPrice":59000,"manualUnitPrice":59000,
                    "origin":"STORE"}]}
            ]});
        let client=json!({"id":"c","tier":"wholesale"});
        let quote=reception_quote(&json!({"order":order,"state":state,"client":client}))
            .unwrap();
        assert_eq!(quote["linePrices"][0]["amount"],236000);
        assert_eq!(quote["linePrices"][1]["amount"],59000);
        assert_eq!(quote["totals"]["subtotal"],295000);
        assert_eq!(quote["totals"]["shipping"],8500);
        assert_eq!(quote["totals"]["vat"],24200);
        assert_eq!(quote["totals"]["total"],327700);
        assert_eq!(quote["totals"]["pendingRecipients"],json!([]));
    }
    #[test]
    fn seven_point_five_percent_applies_only_to_selected_shipment(){
        let order=json!({"applyVat":false,"recipients":[
            {"id":"a","vatOverride":true,"vatRateBps":750,"items":[
                {"productId":"p","variantId":"v","unitPrice":10000,"quantity":1}]},
            {"id":"b","vatOverride":false,"vatRateBps":750,"items":[
                {"productId":"p","variantId":"v","unitPrice":10000,"quantity":1}]}
        ]});
        let freight=json!({"bundles":[
            {"recipientId":"a","billableCharge":4000},
            {"recipientId":"b","billableCharge":3000}]});
        let total=reception_totals(&order,false,&freight).unwrap();
        assert_eq!(total["vat"],1050);
        assert_eq!(total["total"],28050);
    }
    #[test]
    fn incomplete_second_recipient_does_not_show_false_final_total(){
        let order=json!({"applyVat":false,"recipients":[
            {"id":"r1","items":[{"productId":"p","variantId":"v",
                "quantity":4,"unitPrice":59000}]},
            {"id":"r2","items":[{"productId":"p","variantId":"v",
                "quantity":1,"unitPrice":59000}]}
        ]});
        let freight=json!({"bundles":[
            {"recipientId":"r1","billableCharge":6000},
            {"recipientId":"r2","billableCharge":null}
        ]});
        let amounts=reception_totals(&order,false,&freight).unwrap();
        assert_eq!(amounts["subtotal"],295000);
        assert_eq!(amounts["shipping"],Value::Null);
        assert_eq!(amounts["total"],Value::Null);
        assert_eq!(amounts["pendingRecipients"],json!([{
            "recipientId":"r2","product":false,"freight":true,"vat":false
        }]));
        // When the final shipping charge becomes known, the same Rust quote
        // returns the complete order total automatically.
        let completed=json!({"bundles":[
            {"recipientId":"r1","billableCharge":6000},
            {"recipientId":"r2","billableCharge":2500}
        ]});
        let complete=reception_totals(&order,false,&completed).unwrap();
        assert_eq!(complete["total"],303500);
        assert_eq!(complete["pendingRecipients"],json!([]));
    }
    #[test]
    fn manual_unit_price_survives_reprice_but_auto_lines_follow_catalog() {
        let state=json!({"products":[{"id":"p","variants":[{"id":"v",
            "wholesale":12000}]}],"workflow":{"shipments":[]}});
        let order=json!({"id":"draft","recipients":[{"id":"r","items":[
            {"id":"a","productId":"p","variantId":"v",
             "unitPrice":9900,"manualUnitPrice":9900,"quantity":2},
            {"id":"b","productId":"p","variantId":"v",
             "unitPrice":8000,"quantity":1}
        ]}]});
        let result=reprice_order(&json!({"order":order,"state":state,
            "client":{"id":"c","tier":"wholesale"},"explicitEdit":true}))
            .unwrap()["order"].clone();
        assert_eq!(result["recipients"][0]["items"][0]["unitPrice"],9900);
        assert_eq!(result["recipients"][0]["items"][1]["unitPrice"],12000);
        assert_eq!(totals(&json!({"recipients":result["recipients"],
            "shippingFee":3000,"applyVat":false}),
            &json!({"id":"c"})).unwrap()["subtotal"],31800);
    }
    #[test]
    fn passive_catalog_reprice_keeps_frozen_shipments_at_original_price() {
        let state=json!({
            "products":[{"id":"p","variants":[{"id":"v","wholesale":12000}]}],
            "workflow":{"shipments":[
                {"orderId":"o","recipientId":"frozen","transferred":true,"step":1},
                {"orderId":"o","recipientId":"confirmed","transferred":false,"step":3},
                {"orderId":"other","recipientId":"open","transferred":true,"step":3}
            ]}
        });
        let order=json!({
            "id":"o","recipients":[
                {"id":"frozen","items":[{"id":"i1","productId":"p","variantId":"v","unitPrice":8000}]},
                {"id":"confirmed","items":[{"id":"i2","productId":"p","variantId":"v","unitPrice":9000}]},
                {"id":"open","items":[{"id":"i3","productId":"p","variantId":"v","unitPrice":10000}]}
            ]
        });
        let client=json!({"id":"dealer","tier":"wholesale"});
        let next=reprice_order(&json!({"state":state,"order":order,"client":client,
            "persistedOrders":[]})).unwrap();
        assert_eq!(next["refreshed"],true);
        assert_eq!(next["order"]["recipients"][0]["items"][0]["unitPrice"],8000);
        assert_eq!(next["order"]["recipients"][1]["items"][0]["unitPrice"],9000);
        assert_eq!(next["order"]["recipients"][2]["items"][0]["unitPrice"],12000);
    }
}

#[cfg(test)]
mod current_channel_pricing_tests{
    use super::*;
    fn state()->Value{
        json!({"settings":{"businessProfiles":[{"id":"b","active":true}],
            "salesChannels":[{"id":"chosen","businessId":"b","platform":"오프라인","active":true,
                "policy":{"version":2,"transactionType":"B2B","fulfillmentMethod":"PICKUP",
                    "pricing":"CLIENT_TIER","sender":null,"freight":null,
                    "vat":{"enabled":false,"rateBps":1000}}}]},
            "products":[{"id":"p","variants":[{"id":"v","retail":35000,"wholesale":10000,"semi":20000}]}]})
    }
    fn order()->Value{
        json!({"id":"o","orderType":"AGENCY","salesChannelId":"chosen",
            "recipients":[{"id":"r","items":[{"productId":"p","variantId":"v","unitPrice":1},
                {"productId":"p","variantId":"v","manualUnitPrice":0,"unitPrice":1},
                {"productId":"missing","variantId":"v","unitPrice":1}]}]})
    }
    fn quote(state:&Value,order:&Value,client:&Value)->Result<Value,String>{
        reprice_order(&json!({"state":state,"order":order,"client":client,"explicitEdit":true}))
    }
    #[test]
    fn selected_v2_prices_reuse_catalog_and_preserve_manual_amounts(){
        let mut state=state();
        let mut order=order();
        let client=json!({"id":"c","tier":"special","overrides":{"v":12345}});
        for (pricing,expected) in [(json!("CLIENT_TIER"),12345),
            (json!("RETAIL_PRICE"),35000),(json!({"kind":"REGISTERED_TIER","tierId":"retail"}),12345),
            (json!({"kind":"REGISTERED_TIER","tierId":"semi"}),12345)]{
            state["settings"]["salesChannels"][0]["policy"]["pricing"]=pricing;
            let result=quote(&state,&order,&client).unwrap();
            let items=&result["order"]["recipients"][0]["items"];
            assert_eq!(items[0]["unitPrice"],expected);
            assert_eq!(items[1]["unitPrice"],0);
            assert!(items[2]["unitPrice"].is_null());
        }
        // The old direct-retail shell cannot overwrite a v2 registered tier.
        order["orderType"]=json!("RETAIL");
        order["directShipmentVersion"]=json!(1);
        state["settings"]["salesChannels"][0]["policy"]["transactionType"]=json!("B2C");
        assert_eq!(quote(&state,&order,&Value::Null).unwrap()["order"]["recipients"][0]["items"][0]["unitPrice"],20000);
        state["settings"]["salesChannels"][0]["policy"]["pricing"]=json!({"kind":"REGISTERED_TIER","tierId":"price4"});
        assert!(quote(&state,&order,&client).is_err());
        state["settings"]["priceTiers"]=json!([{"id":"price4","active":true}]);
        assert!(quote(&state,&order,&client).unwrap()["order"]["recipients"][0]["items"][0]["unitPrice"].is_null());
    }
    #[test]
    fn registered_b2b_route_prefers_identified_customer_tier_without_changing_route(){
        let mut state=state();
        let order=order();
        let policy=&mut state["settings"]["salesChannels"][0]["policy"];
        policy["pricing"]=json!({"kind":"REGISTERED_TIER","tierId":"wholesale"});
        state["settings"]["priceTiers"]=json!([{"id":"price4","active":true}]);
        state["products"][0]["variants"][0]["price4"]=json!(24000);
        for (client,expected) in [
            (json!({"id":"retail-customer","tier":"retail"}),35000),
            (json!({"id":"wholesale-customer","tier":"wholesale"}),10000),
            (json!({"id":"semi-customer","tier":"semi"}),20000),
            (json!({"id":"custom-customer","tier":"price4"}),24000),
            (json!({"id":"unassigned-customer"}),10000),
            (json!({"id":"inactive-tier-customer","tier":"price5"}),10000),
            (json!({"tier":"retail"}),10000),
            (Value::Null,10000),
        ]{
            let result=quote(&state,&order,&client).unwrap();
            let quoted=&result["order"];
            assert_eq!(quoted["salesChannelId"],"chosen");
            assert_eq!(quoted["orderType"],"AGENCY");
            assert_eq!(quoted["recipients"][0]["items"][0]["unitPrice"],expected);
            assert_eq!(quoted["recipients"][0]["items"][1]["unitPrice"],0);
        }
        let client=json!({"id":"retail-customer","tier":"retail"});
        state["products"][0]["variants"][0]["retail"]=Value::Null;
        assert!(quote(&state,&order,&client).unwrap()["order"]["recipients"][0]["items"][0]["unitPrice"].is_null());
        state["settings"]["salesChannels"][0]["policy"]["pricing"]=json!("MANUAL_QUOTE");
        assert!(quote(&state,&order,&client).unwrap()["order"]["recipients"][0]["items"][0]["unitPrice"].is_null());
        let mut locked=order.clone();
        locked["pricesLocked"]=json!(true);
        assert_eq!(quote(&state,&locked,&client).unwrap()["order"],locked);
    }

    #[test]
    fn agency_reception_quote_bills_customer_grade_with_same_route_and_freight(){
        let mut state=state();
        state["settings"]["dispatchLocations"]=json!([{"id":"FACTORY","mode":"REQUEST",
            "active":true,"fulfillmentMethods":["PARCEL","QUICK"]}]);
        let route=&mut state["settings"]["salesChannels"][0];
        route["defaultDispatchLocationId"]=json!("FACTORY");
        route["policy"]["fulfillmentMethod"]=json!("PARCEL_QUICK");
        route["policy"]["sender"]=json!("RECOGNIZED_CLIENT");
        route["policy"]["freight"]=json!("DELIVERY_GROUP");
        route["policy"]["pricing"]=json!({"kind":"REGISTERED_TIER","tierId":"wholesale"});
        state["products"][0]["origin"]=json!("FACTORY");
        let order=json!({"id":"o","orderType":"AGENCY","salesChannelId":"chosen","businessId":"b",
            "salesChannelSelection":"MANUAL","recipients":[{"id":"r","dispatchOrigin":"FACTORY",
                "quickDelivery":true,"fulfillmentMethod":"QUICK","freightCode":"010",
                "shippingCharges":{"FACTORY":3500},"items":[{"id":"i","productId":"p","variantId":"v","quantity":1}]}]});
        for (tier,subtotal) in [("retail",35000),("wholesale",10000),("semi",20000),("",10000)]{
            let client=json!({"id":"customer","tier":tier});
            let result=reception_quote(&json!({"state":state,"order":order,"client":client})).unwrap();
            assert_eq!(result["order"]["salesChannelId"],"chosen");
            assert_eq!(result["totals"]["subtotal"],subtotal);
            assert_eq!(result["totals"]["shipping"],3500);
            assert_eq!(result["totals"]["vat"],0);
            assert_eq!(result["totals"]["total"],subtotal+3500);
        }
    }

    #[test]
    fn registered_b2b_route_uses_special_price_by_default_and_keeps_fallback(){
        let mut state=state();
        let order=order();
        state["products"][0]["variants"][0]["legacyIds"]=json!(["old-v"]);
        let pricing=json!({"kind":"REGISTERED_TIER","tierId":"semi"});
        state["settings"]["salesChannels"][0]["policy"]["pricing"]=pricing.clone();
        for (client,expected) in [
            (json!({"id":"c","tier":"special","overrides":{"v":12345,"old-v":13000}}),12345),
            (json!({"id":"c","tier":"special","overrides":{"old-v":13000}}),13000),
            (json!({"id":"c","tier":"special","overrides":{}}),20000),
            (json!({"id":"c","tier":"special","overrides":{"v":0}}),20000),
            (json!({"id":"c","tier":"wholesale","overrides":{"v":12345}}),10000),
            (Value::Null,20000)
        ]{
            let result=quote(&state,&order,&client).unwrap();
            let items=&result["order"]["recipients"][0]["items"];
            assert_eq!(items[0]["unitPrice"],expected);
            assert_eq!(items[1]["unitPrice"],0);
        }
        let client=json!({"id":"c","tier":"special","overrides":{"v":12345}});
        for (respect,expected) in [(false,20000),(true,12345)]{
            state["settings"]["salesChannels"][0]["policy"]["pricing"]["respectClientSpecialPrices"]=json!(respect);
            assert_eq!(quote(&state,&order,&client).unwrap()["order"]["recipients"][0]["items"][0]["unitPrice"],expected);
        }
        state["settings"]["salesChannels"][0]["policy"]["transactionType"]=json!("B2C");
        state["settings"]["salesChannels"][0]["policy"]["pricing"]=pricing;
        assert_eq!(quote(&state,&order,&client).unwrap()["order"]["recipients"][0]["items"][0]["unitPrice"],20000);
    }
    #[test]
    fn invalid_current_identity_does_not_fall_back_and_frozen_order_is_unchanged(){
        let mut state=state();
        let mut order=order();
        let client=json!({"id":"c","tier":"wholesale"});
        state["settings"]["salesChannels"][0]["active"]=json!(false);
        assert!(quote(&state,&order,&client).is_err());
        state["settings"]["salesChannels"][0]["active"]=json!(true);
        order["salesChannelSelection"]=json!("AUTO");
        let decision=super::super::workflow::resolve_reception_sales_channel(&state,&mut order,&client).unwrap();
        assert_eq!(decision["status"],"INVALID_SELECTION");
        assert_eq!(order["salesChannelId"],"chosen");
        assert!(quote(&state,&order,&client).is_err());
        order["pricesLocked"]=json!(true);
        let result=quote(&state,&order,&client).unwrap();
        assert_eq!(result["order"],order);
        assert_eq!(result["refreshed"],false);
    }
}

#[cfg(test)]
mod current_channel_freight_vat_tests{
    use super::*;
    fn state()->Value{
        json!({"settings":{"businessProfiles":[{"id":"b","active":true}],
            "salesChannels":[{"id":"c","businessId":"b","platform":"오프라인","active":true,"senderId":"s",
                "policy":{"version":2,"transactionType":"B2C","fulfillmentMethod":"PARCEL",
                    "pricing":"RETAIL_PRICE","sender":"REGISTERED_SENDER",
                    "freight":{"kind":"REGISTERED_TARIFF","tariffId":"selected"},"vat":{"enabled":true,"rateBps":750}}}]},
            "products":[{"id":"p","name":"테스트","origin":"STORE","variants":[{"id":"v","retail":40000}]}],
            "shipping":{"epoch":1,"groups":[],"combinations":[],"productRules":{},
                "amountTariffs":[{"id":"selected","active":true,"current":{"version":"selected-v1","freeThreshold":80000,"baseFee":4200}},
                    {"id":"other","active":true,"current":{"version":"other-v1","freeThreshold":20000,"baseFee":100}}]}})
    }
    fn order()->Value{
        json!({"id":"o","orderType":"AGENCY","salesChannelId":"c","freightCode":"010",
            "recipients":[{"id":"r","name":"테스트","items":[{"id":"i","productId":"p","variantId":"v","origin":"STORE","quantity":1}]}]})
    }
    #[test]
    fn current_retail_party_uses_selected_business_not_legacy_sender(){
        let mut state=state();
        state["settings"]["senderName"]=json!("구형 송하인");
        state["settings"]["senderAddress"]=json!("구형 송하인 주소");
        state["settings"]["businessProfiles"][0]["name"]=json!("등록 사업자");
        state["settings"]["businessProfiles"][0]["address"]=json!("사업자 주소");
        let mut order=order();
        order["orderType"]=json!("RETAIL");
        order["directShipmentVersion"]=json!(1);
        let legacy=super::super::direct_shipment_party(&state);
        let expected=super::super::reception_retail_party(&state,&order).unwrap();
        assert_eq!(expected["name"],"등록 사업자");
        assert_eq!(expected["address"],"사업자 주소");
        for key in ["id","tier","payment","shippingFeeExcluded","overrides"]{
            assert_eq!(expected[key],legacy[key]);
        }
        order["clientSnapshot"]=legacy.clone();
        let quoted=reception_quote(&json!({"state":&state,"order":&order,"client":legacy})).unwrap();
        assert_eq!(quoted["order"]["clientSnapshot"],expected);
        state["settings"]["salesChannels"][0]["active"]=json!(false);
        assert!(super::super::reception_retail_party(&state,&order).is_err());
        order.as_object_mut().unwrap().remove("salesChannelId");
        assert_eq!(super::super::reception_retail_party(&state,&order).unwrap(),legacy);
    }
    #[test]
    fn reception_vat_coverage_respects_overrides_even_at_zero_rate(){
        let mut order=json!({"applyVat":true,"recipients":[
            {"vatRateBps":0},{"vatDefault":false,"vatOverride":true}
        ]});
        assert_eq!(reception_vat_coverage(&order),Some("ALL"));
        order["recipients"][1]["vatOverride"]=json!(false);
        assert_eq!(reception_vat_coverage(&order),Some("MIXED"));
        order["recipients"][0]["vatOverride"]=json!(false);
        assert_eq!(reception_vat_coverage(&order),Some("NONE"));
        assert_eq!(reception_vat_coverage(&json!({})),None);
    }
    #[test]
    fn selected_client_vat_precedes_channel_and_manual_choice_precedes_both(){
        let mut state=state();
        let mut order=order();
        let mut client=json!({"id":"c1","tier":"wholesale","defaultApplyVat":false});
        let quote=|s:&Value,o:&Value,c:&Value|reception_quote(&json!({"state":s,"order":o,"client":c}));
        let off=quote(&state,&order,&client).unwrap();
        assert_eq!(off["order"]["applyVat"],false);
        assert_eq!(off["order"]["recipients"][0]["vatDefault"],false);
        assert_eq!(off["totals"]["vat"],0);

        let vat_policy=&mut state["settings"]["salesChannels"][0]["policy"]["vat"];
        vat_policy["enabled"]=json!(false);
        vat_policy["rateBps"]=json!(1000);
        client["defaultApplyVat"]=json!(true);
        let on=quote(&state,&order,&client).unwrap();
        assert_eq!(on["order"]["applyVat"],true);
        assert_eq!(on["order"]["recipients"][0]["vatDefault"],true);
        assert_eq!(on["totals"]["vat"],4420);
        assert_eq!(on["totals"]["total"],48620);

        order["recipients"][0]["vatOverride"]=json!(false);
        order["recipients"][0]["vatRateBps"]=json!(2000);
        let manual=quote(&state,&order,&client).unwrap();
        assert_eq!(manual["order"]["recipients"][0]["vatOverride"],false);
        assert_eq!(manual["order"]["recipients"][0]["vatRateBps"],2000);
        assert_eq!(manual["totals"]["vat"],0);
        order["pricesLocked"]=json!(true);
        assert!(quote(&state,&order,&client).is_err());
    }
    #[test]
    fn line_vat_quote_uses_channel_then_partner_then_each_row_choice(){
        let mut state=state();
        let mut order=order();
        let mut client=json!({"id":"c1","tier":"wholesale"});
        let policy=&mut state["settings"]["salesChannels"][0]["policy"]["vat"];
        policy["rateBps"]=json!(1000);
        policy["lineRules"]=json!({"itemInputIncluded":false,"freightInputIncluded":true,
            "itemDefaultIncluded":false,"freightDefaultIncluded":true});
        let quote=|s:&Value,o:&Value,c:&Value|reception_quote(&json!({"state":s,"order":o,"client":c})).unwrap();
        let default=quote(&state,&order,&client);
        assert_eq!(default["linePrices"][0]["vatIncluded"],false);
        assert_eq!(default["linePrices"][0]["transactionAmount"],40000);
        assert_eq!(default["freightLines"][0]["vatIncluded"],true);
        assert_eq!(default["freightLines"][0]["transactionAmount"],4200);
        assert_eq!(default["totals"]["total"],48200);
        client["defaultApplyVat"]=json!(false);
        let partner_separate=quote(&state,&order,&client);
        assert_eq!(partner_separate["linePrices"][0]["vatIncluded"],false);
        assert_eq!(partner_separate["freightLines"][0]["vatIncluded"],true);
        assert_eq!(partner_separate["freightLines"][0]["transactionAmount"],4200);

        let settings=&mut state["settings"]["salesChannels"][0]["policy"]["vat"]["lineRules"];
        settings["itemDefaultIncluded"]=json!(true);
        settings["freightDefaultIncluded"]=json!(false);
        let explicit_false=quote(&state,&order,&client);
        assert_eq!(explicit_false["linePrices"][0]["vatIncluded"],false);
        assert_eq!(explicit_false["freightLines"][0]["vatIncluded"],false);

        client["defaultApplyVat"]=Value::Null;
        let inherited=quote(&state,&order,&client);
        assert_eq!(inherited["linePrices"][0]["vatIncluded"],true);
        assert_eq!(inherited["freightLines"][0]["vatIncluded"],false);
        client["defaultApplyVat"]=json!(true);
        state["settings"]["salesChannels"][0]["policy"]["vat"]["lineRules"]["itemDefaultIncluded"]=json!(false);
        let partner=quote(&state,&order,&client);
        assert_eq!(partner["linePrices"][0]["transactionAmount"],44000);
        assert_eq!(partner["freightLines"][0]["vatIncluded"],false);
        assert_eq!(partner["freightLines"][0]["transactionAmount"],3818);
        assert_eq!(partner["totals"]["total"],48200);

        state["settings"]["salesChannels"][0]["policy"]["vat"]["lineRules"]["freightDefaultIncluded"]=json!(true);
        order["recipients"][0]["lineVatOverrides"]=json!({"freight":false,"items":{"i":false}});
        let manual=quote(&state,&order,&client);
        assert_eq!(manual["freightLines"][0]["vatIncluded"],false);
        assert_eq!(manual["linePrices"][0]["transactionAmount"],40000);
        assert_eq!(manual["freightLines"][0]["transactionAmount"],3818);
        assert_eq!(manual["freightLines"][0]["vatAmount"],382);
        assert_eq!(manual["totals"]["total"],48200);
        assert_eq!(manual["order"]["recipients"][0]["lineVatOverrides"],
            order["recipients"][0]["lineVatOverrides"]);
    }
    #[test]
    fn warm_quote_reads_changed_line_vat_rules_with_same_draft(){
        let mut state=state();
        let order=order();
        let client=json!({"id":"c1","tier":"wholesale"});
        let policy=&mut state["settings"]["salesChannels"][0]["policy"]["vat"];
        policy["rateBps"]=json!(1000);
        policy["lineRules"]=json!({"itemInputIncluded":false,"freightInputIncluded":true,
            "itemDefaultIncluded":false,"freightDefaultIncluded":true});
        let mut cache=ReceptionEditQuoteCache::default();
        let input=|s:&Value|json!({"state":s,"order":order,"client":client});
        let original=cache.quote(&input(&state)).unwrap();
        assert_eq!(original["totals"]["total"],48200);
        assert_eq!(original["linePrices"][0]["transactionAmount"],40000);
        assert_eq!(original["freightLines"][0]["transactionAmount"],4200);

        let changed=&mut state["settings"]["salesChannels"][0]["policy"]["vat"]["lineRules"];
        changed["itemDefaultIncluded"]=json!(true);
        changed["freightDefaultIncluded"]=json!(false);
        changed["freightInputIncluded"]=json!(false);
        let payload=input(&state);
        let next=cache.quote(&payload).unwrap();
        assert_eq!(next,reception_quote(&payload).unwrap());
        assert_eq!(next["totals"]["total"],48620);
        assert_eq!(next["linePrices"][0]["transactionAmount"],44000);
        assert_eq!(next["freightLines"][0]["transactionAmount"],4200);
        assert_eq!(next["freightLines"][0]["vatAmount"],420);
    }
    #[test]
    fn selected_amount_tariff_and_vat_feed_common_quote(){
        let mut state=state();
        let mut order=order();
        let client=json!({"id":"c1","tier":"wholesale","shippingFeeExcluded":true});
        let quote=|s:&Value,o:&Value|reception_quote(&json!({"state":s,"order":o,"client":client}));
        let first=quote(&state,&order).unwrap();
        assert_eq!(first["totals"]["subtotal"],40000);
        assert_eq!(first["totals"]["shipping"],4200);
        assert_eq!(first["totals"]["vat"],3315);
        assert_eq!(first["totals"]["total"],47515);
        assert!(first["order"]["shippingVersion"].as_str().unwrap().contains("selected-v1"));
        order["recipients"][0]["vatOverride"]=json!(false);
        order["recipients"][0]["vatRateBps"]=json!(2000);
        let manual=quote(&state,&order).unwrap();
        assert_eq!(manual["totals"]["vat"],0);
        assert_eq!(manual["order"]["recipients"][0]["vatRateBps"],2000);
        order["recipients"][0]["items"][0]["quantity"]=json!(2);
        assert_eq!(quote(&state,&order).unwrap()["totals"]["shipping"],0);
        state["shipping"]["amountTariffs"][0]["active"]=json!(false);
        assert!(quote(&state,&order).is_err());
    }
}
