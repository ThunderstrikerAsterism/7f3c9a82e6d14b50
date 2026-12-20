//! Direct-shipment policy for new RETAIL receipts only. Historical RETAIL
//! orders keep their frozen prices and approval records. The common pricing,
//! shipping, and stage reducers remain the owners of their respective data.
use serde_json::{json,Value};
use super::{field,rows,safe,set,str_field};

#[path = "direct_shipment_enabled.rs"]
mod identity;
pub use identity::enabled;

pub(super) fn catalog_price(product:&Value,variant_id:&str)->Value{
    rows(field(product,"variants")).iter()
        .find(|variant|str_field(variant,"id")==variant_id)
        .and_then(|variant|safe(field(variant,"retail")))
        .filter(|amount|*amount>0).map_or(Value::Null,|amount|json!(amount))
}

pub(super) fn default_vat(order:&mut Value)->Result<(),String>{
    let default=field(order,"applyVat").as_bool().unwrap_or(true);
    for recipient in order["recipients"].as_array_mut().ok_or("수취인 목록 오류")?{
        if field(recipient,"vatDefault").is_null(){set(recipient,"vatDefault",json!(default))?;}
        if field(recipient,"vatRateBps").is_null(){set(recipient,"vatRateBps",json!(0))?;}
    }
    Ok(())
}

pub(super) fn automatic_fee(recipient:&Value)->Option<i64>{
    if super::flag(recipient,"quickDelivery"){return None;}
    super::pricing::item_subtotal(rows(field(recipient,"items")).iter())
        .map(|total|super::amount_freight::LEGACY_DIRECT_TARIFF.fee(total))
}

/// A single automatic customer charge per recipient, even if a shipment
/// contains both origins. Physical delivery grouping remains unchanged.
/// Existing per-origin staff overrides and remote rules remain in the
/// shared shipping pipeline; final recipient-level edit wiring is separate.
pub(super) fn apply_base_freight(order:&Value,recipients:&[Value],bundles:&mut [Value])->Result<(),String>{
    apply_recipient_amount_freight(order,recipients,bundles,None,None,false)
}

/// Share the existing per-recipient allocation and remote multiplier.
/// None retains the exact historical direct-shipment tariff.
pub(super) fn apply_recipient_amount_freight(order:&Value,recipients:&[Value],bundles:&mut [Value],
    selected:Option<super::amount_freight::AmountTariff>,
    methods:Option<&super::sales_channel_policy::FulfillmentMethods>,order_scope:bool)->Result<(),String>{
    // Allocate the below-threshold base fee to one prepaid parcel recipient.
    // Use the full order even when a caller is requoting one shipment.
    let mut primary=None;
    if order_scope {
        for row in rows(field(order,"recipients")){
            if !super::flag(row,"quickDelivery")
                && super::workflow::shipment_freight_code(order,row)!="020"
                && methods.map(|m|m.actual(row)).transpose()?==Some("PARCEL")
                && rows(field(row,"items")).iter().any(|item|!str_field(item,"origin").is_empty()){
                primary=Some(field(row,"id"));
                break;
            }
        }
    }
    let subtotal=if order_scope{super::shipping::whole_order_item_subtotal(order)}else{None};
    for recipient in recipients{
        if methods.map(|m|m.actual(recipient)).transpose()?.is_some_and(|m|m!="PARCEL"){continue;}
        let id=str_field(recipient,"id");
        let mut indices=bundles.iter().enumerate().filter(|(_,bundle)|
            str_field(bundle,"recipientId")==id).map(|(i,_)|i).collect::<Vec<_>>();
        if indices.is_empty(){continue;}
        // The original retail tariff is specific to the legacy dispatch
        // policy. A custom location requires explicit freight until its
        // own tariff has been registered. Avoid partial automatic totals.
        if selected.is_none()&&indices.iter().any(|i|!matches!(str_field(&bundles[*i],"origin"),"STORE"|"FACTORY")){
            continue;
        }
        indices.sort_by_key(|i|if str_field(&bundles[*i],"origin")==str_field(recipient,"dispatchOrigin"){0}else{1});
        if super::flag(recipient,"quickDelivery"){continue;}
        let fee=if let Some(tariff)=selected{
            if order_scope&&super::workflow::shipment_freight_code(order,recipient)!="020"{
                subtotal.map(|total|if primary==Some(field(recipient,"id")){tariff.fee(total)}else{0})
            }else{
                super::pricing::item_subtotal(rows(field(recipient,"items")).iter()).map(|total|tariff.fee(total))
            }
        }else{automatic_fee(recipient)};
        for (position,index) in indices.into_iter().enumerate(){
            let base=if position==0{fee}else{fee.map(|_|0)};
            let applied=super::remote_delivery::multiply(base,recipient);
            let bundle=&mut bundles[index];
            set(bundle,"baseRecommendation",json!(base))?;
            set(bundle,"recommendation",json!(applied))?;
            set(bundle,"source",json!(if selected.is_some(){"AMOUNT_TARIFF"}else{"DIRECT_RETAIL"}))?;
            set(bundle,"reason",json!(if base.is_none(){"상품금액 확인 필요"}
                else if selected.is_some(){"수취인별 금액별 운임"}else{"수취인별 직접발송 기본 운임"}))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests{
    use super::*;
    fn row(id:&str,amount:i64)->Value{
        json!({"id":id,"items":[{"id":"i","productId":"p","variantId":"v",
            "unitPrice":amount,"quantity":1,"origin":"FACTORY"}]})
    }
    #[test]
    fn direct_retail_threshold_is_per_recipient_and_exact(){
        for (amount,expected) in [(79_999,3_000),(80_000,0),(80_001,0)]{
            assert_eq!(automatic_fee(&row("r",amount)),Some(expected));
        }
        let mut unknown=row("r",80_000);
        unknown["items"][0]["unitPrice"]=Value::Null;
        assert_eq!(automatic_fee(&unknown),None);
    }
    #[test]
    fn mixed_origins_do_not_duplicate_automatic_fee(){
        let mut r=row("r",40_000);
        r["dispatchOrigin"]=json!("FACTORY");
        r["items"].as_array_mut().unwrap().push(json!({
            "productId":"p2","variantId":"v2","unitPrice":30_000,"quantity":1,"origin":"STORE"
        }));
        let order=json!({"orderType":"RETAIL","directShipmentVersion":1,"recipients":[r,row("s",80_000)]});
        let mut bundles=vec![json!({"recipientId":"r","origin":"STORE"}),
            json!({"recipientId":"r","origin":"FACTORY"}),json!({"recipientId":"s","origin":"FACTORY"})];
        apply_base_freight(&order,rows(field(&order,"recipients")),&mut bundles).unwrap();
        assert_eq!(bundles[0]["baseRecommendation"],0);
        assert_eq!(bundles[1]["baseRecommendation"],3000);
        assert_eq!(bundles[2]["baseRecommendation"],0);
    }
    #[test]
    fn zero_rate_uses_common_vat_calculation_and_preserves_edits(){
        let mut order=json!({"orderType":"RETAIL","directShipmentVersion":1,
            "applyVat":true,"recipients":[row("r",70_000)]});
        default_vat(&mut order).unwrap();
        for checked in [true,false]{
            order["recipients"][0]["vatOverride"]=json!(checked);
            let totals=super::super::pricing::shipment_amounts(&order,&order["recipients"][0],Some(3000)).unwrap();
            assert_eq!(totals["total"],73000);
        }
        order["recipients"][0]["vatRateBps"]=json!(1000);
        order["recipients"][0]["vatOverride"]=json!(true);
        default_vat(&mut order).unwrap();
        let totals=super::super::pricing::shipment_amounts(&order,&order["recipients"][0],Some(3000)).unwrap();
        assert_eq!(totals["total"],80300);
    }
    #[test]
    fn quick_mode_resets_manual_amounts_and_excludes_parcel_combinations(){
        let mut recipient=row("r",70_000);
        recipient["shippingCharges"]=json!({"FACTORY":3000});
        let agency=json!({"orderType":"AGENCY"});
        let dealer=json!({"orderType":"DEALER"});
        let retail=json!({"orderType":"RETAIL","directShipmentVersion":1});
        assert!(super::super::shipping::parcel_combination_allowed(&agency,&recipient));
        assert!(super::super::shipping::parcel_combination_allowed(&dealer,&recipient));
        assert!(!super::super::shipping::parcel_combination_allowed(&retail,&recipient));
        super::super::set_quick_delivery(&mut recipient,true).unwrap();
        assert_eq!(recipient["shippingCharges"],json!({}));
        assert_eq!(automatic_fee(&recipient),None);
        assert!(!super::super::shipping::parcel_combination_allowed(&agency,&recipient));
        assert!(!super::super::shipping::parcel_combination_allowed(&dealer,&recipient));
        recipient["shippingCharges"]=json!({"FACTORY":25000});
        super::super::set_quick_delivery(&mut recipient,false).unwrap();
        assert_eq!(recipient["shippingCharges"],json!({}));
        assert_eq!(automatic_fee(&recipient),Some(3000));
        assert!(super::super::shipping::parcel_combination_allowed(&agency,&recipient));
    }
    #[test]
    fn legacy_orders_do_not_acquire_new_policy(){
        assert!(!enabled(&json!({"orderType":"RETAIL"})));
        assert!(!enabled(&json!({"orderType":"AGENCY","directShipmentVersion":1})));
        assert!(enabled(&json!({"orderType":"RETAIL","directShipmentVersion":1})));
        assert_eq!(catalog_price(&json!({"variants":[{"id":"v","retail":35000,"wholesale":10000}]}),"v"),35000);
    }
}
