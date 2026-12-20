//! SC-01/02: typed policy contract and read-only legacy migration defaults.
//! No order mutation, registry lookup, persistence or runtime activation.
//! A parsed policy is structurally valid, not proof that referenced masters
//! exist or that the new workflow is ready to run.

use serde_json::{json, Value};

pub const VERSION: u64 = 1;

/// Persisted legacy intake identity; not an authentication credential.
pub const LEGACY_DIRECT_ROUTE: &str = "DIRECT_SHIPMENT_V1";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkflowPolicy { ClientOrder, DirectShipment }
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PricingPolicy { ClientTier, RetailPrice, RegisteredTier(String), ManualQuote }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaymentPolicy { ClientTerms, DirectSettlement }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SenderPolicy { RecognizedClient, BusinessDefault, RegisteredSender }
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FreightPolicy { DeliveryGroup, DeliveryGroupWithFreeParcel { minimum: i64 }, RegisteredTariff(String) }
impl FreightPolicy {
    pub(super) fn uses_delivery_group(&self)->bool{
        matches!(self,Self::DeliveryGroup|Self::DeliveryGroupWithFreeParcel{..})
    }
    fn validate(&self)->Result<(),String>{
        match self{
            Self::RegisteredTariff(id)=>{reference_id(&json!(id))?;}
            Self::DeliveryGroupWithFreeParcel{minimum} if !(1..=super::MAX_SAFE).contains(minimum)=>
                return Err("택배 무료배송 금액을 확인하세요.".into()),
            _=>{}
        }
        Ok(())
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VatPolicy {
    pub enabled: bool,
    pub rate_bps: u32,
    pub line_rules: Option<LineVatRules>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LineVatRules {
    pub item_input_included: bool,
    pub freight_input_included: bool,
    pub item_default_included: bool,
    pub freight_default_included: bool,
    pub charge_by_trade_mode: bool,
}
impl LineVatRules {
    pub(super) fn parse(value:&Value)->Result<Self,String>{
        let mut keys=vec!["itemInputIncluded","freightInputIncluded",
            "itemDefaultIncluded","freightDefaultIncluded"];
        if value.get("chargeByTradeMode").is_some(){keys.push("chargeByTradeMode");}
        exact_keys(value,&keys)?;
        let flag=|key:&str| value[key].as_bool().ok_or_else(||"부가세 포함 여부를 확인해 주세요.".to_owned());
        Ok(Self{
            item_input_included:flag("itemInputIncluded")?,
            freight_input_included:flag("freightInputIncluded")?,
            item_default_included:flag("itemDefaultIncluded")?,
            freight_default_included:flag("freightDefaultIncluded")?,
            charge_by_trade_mode:if value.get("chargeByTradeMode").is_some(){
                flag("chargeByTradeMode")?
            }else{false},
        })
    }
    pub(super) fn to_value(self)->Value{
        let mut value=json!({"itemInputIncluded":self.item_input_included,
            "freightInputIncluded":self.freight_input_included,
            "itemDefaultIncluded":self.item_default_included,
            "freightDefaultIncluded":self.freight_default_included});
        if self.charge_by_trade_mode{value["chargeByTradeMode"]=json!(true);}
        value
    }
}
impl VatPolicy {
    fn to_value(self)->Value{
        let mut value=json!({"enabled":self.enabled,"rateBps":self.rate_bps});
        if let Some(rules)=self.line_rules{value["lineRules"]=rules.to_value();}
        value
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SalesChannelPolicy {
    pub workflow: WorkflowPolicy,
    pub pricing: PricingPolicy,
    pub payment: PaymentPolicy,
    pub sender: SenderPolicy,
    pub freight: FreightPolicy,
    pub vat: VatPolicy,
}

fn exact_keys(value: &Value, keys: &[&str]) -> Result<(), String> {
    let map = value.as_object().ok_or("판매 경로 정책 형식 오류")?;
    if map.len() != keys.len() || keys.iter().any(|key| !map.contains_key(*key)) {
        return Err("판매 경로 정책 항목을 확인하세요.".into());
    }
    Ok(())
}

fn reference_id(value: &Value) -> Result<&str, String> {
    value.as_str().filter(|id| !id.is_empty() && id.trim() == *id)
        .ok_or_else(|| "판매 경로 정책 연결 ID를 확인하세요.".into())
}

fn parse_pricing(value:&Value,current:bool)->Result<PricingPolicy,String>{
        let pricing = match value["pricing"].as_str() {
            Some("CLIENT_TIER") => PricingPolicy::ClientTier,
            Some("RETAIL_PRICE") => PricingPolicy::RetailPrice,
            Some("MANUAL_QUOTE") if current => PricingPolicy::ManualQuote,
            _ if value["pricing"].is_object() => {
                let option = &value["pricing"];
                let mut keys=vec!["kind","tierId"];
                if current&&option.get("respectClientSpecialPrices").is_some(){
                    keys.push("respectClientSpecialPrices");
                    if !option["respectClientSpecialPrices"].is_boolean(){
                        return Err("거래처별 가격 설정을 확인하세요.".into());
                    }
                }
                exact_keys(option,&keys)?;
                if option["kind"] != "REGISTERED_TIER" {
                    return Err("가격 기준을 확인하세요.".into());
                }
                PricingPolicy::RegisteredTier(reference_id(&option["tierId"])?.into())
            }
            _ => return Err("가격 기준을 확인하세요.".into()),
        };
    Ok(pricing)
}
pub(super) fn parse_freight(value:&Value)->Result<FreightPolicy,String>{
        let freight = match value["freight"].as_str() {
            Some("DELIVERY_GROUP") => FreightPolicy::DeliveryGroup,
            _ if value["freight"]["kind"]=="DELIVERY_GROUP_WITH_FREE_PARCEL" => {
                let option=&value["freight"];
                exact_keys(option,&["kind","minimum"])?;
                let minimum=option["minimum"].as_i64().filter(|n|(1..=super::MAX_SAFE).contains(n))
                    .ok_or("택배 무료배송 금액을 확인하세요.")?;
                FreightPolicy::DeliveryGroupWithFreeParcel{minimum}
            }
            _ if value["freight"].is_object() => {
                let option = &value["freight"];
                exact_keys(option, &["kind", "tariffId"])?;
                if option["kind"] != "REGISTERED_TARIFF" {
                    return Err("운임 정책을 확인하세요.".into());
                }
                FreightPolicy::RegisteredTariff(reference_id(&option["tariffId"])?.into())
            }
            _ => return Err("운임 정책을 확인하세요.".into()),
        };
    Ok(freight)
}
fn parse_vat(value:&Value)->Result<VatPolicy,String>{
        let vat = &value["vat"];
        let line_rules=if let Some(rules)=vat.get("lineRules"){
            exact_keys(vat,&["enabled","rateBps","lineRules"])?;
            Some(LineVatRules::parse(rules)?)
        }else{
            exact_keys(vat,&["enabled","rateBps"])?;
            None
        };
        let enabled = vat["enabled"].as_bool().ok_or("부가세 적용 여부를 확인하세요.")?;
        let rate_bps = vat["rateBps"].as_u64().filter(|n| *n <= 10_000)
            .ok_or("부가세율이 허용 범위를 벗어났습니다.")? as u32;
    Ok(VatPolicy{enabled,rate_bps,line_rules})
}
fn pricing_value(pricing:&PricingPolicy)->Value{
    match pricing {
        PricingPolicy::ClientTier=>json!("CLIENT_TIER"),
        PricingPolicy::RetailPrice=>json!("RETAIL_PRICE"),
        PricingPolicy::ManualQuote=>json!("MANUAL_QUOTE"),
        PricingPolicy::RegisteredTier(id)=>json!({"kind":"REGISTERED_TIER","tierId":id}),
    }
}
fn freight_value(freight:&FreightPolicy)->Value{
    match freight{
        FreightPolicy::DeliveryGroup=>json!("DELIVERY_GROUP"),
        FreightPolicy::DeliveryGroupWithFreeParcel{minimum}=>json!({
            "kind":"DELIVERY_GROUP_WITH_FREE_PARCEL","minimum":minimum
        }),
        FreightPolicy::RegisteredTariff(id)=>json!({"kind":"REGISTERED_TARIFF","tariffId":id}),
    }
}

/// Version 1 is retained for existing records and explicit legacy staging.
impl SalesChannelPolicy {
    /// Parse the versioned policy object only. Unknown versions, fields and
    /// option codes never silently acquire legacy defaults.
    pub fn parse(value: &Value) -> Result<Self, String> {
        exact_keys(value, &["version", "workflow", "pricing", "payment", "sender", "freight", "vat"])?;
        if value["version"].as_u64() != Some(VERSION) {
            return Err("지원하지 않는 판매 경로 정책 버전입니다.".into());
        }
        let workflow = match value["workflow"].as_str() {
            Some("CLIENT_ORDER") => WorkflowPolicy::ClientOrder,
            Some("DIRECT_SHIPMENT") => WorkflowPolicy::DirectShipment,
            _ => return Err("업무 처리 방식을 확인하세요.".into()),
        };
        let pricing = parse_pricing(value,false)?;
        let payment = match value["payment"].as_str() {
            Some("CLIENT_TERMS") => PaymentPolicy::ClientTerms,
            Some("DIRECT_SETTLEMENT") => PaymentPolicy::DirectSettlement,
            _ => return Err("결제 기준을 확인하세요.".into()),
        };
        let sender = match value["sender"].as_str() {
            Some("RECOGNIZED_CLIENT") => SenderPolicy::RecognizedClient,
            Some("BUSINESS_DEFAULT") => SenderPolicy::BusinessDefault,
            Some("REGISTERED_SENDER") => SenderPolicy::RegisteredSender,
            _ => return Err("송하인 기준을 확인하세요.".into()),
        };
        let freight = parse_freight(value)?;
        let vat = parse_vat(value)?;
        let policy = Self { workflow, pricing, payment, sender, freight, vat };
        policy.validate()?;
        Ok(policy)
    }

    /// Structural and cross-policy validation, not master-record validation.
    pub fn validate(&self) -> Result<(), String> {
        match (self.workflow, self.payment) {
            (WorkflowPolicy::ClientOrder, PaymentPolicy::ClientTerms) |
            (WorkflowPolicy::DirectShipment, PaymentPolicy::DirectSettlement) => {}
            _ => return Err("업무 처리 방식과 결제 기준이 일치하지 않습니다.".into()),
        }
        if self.workflow == WorkflowPolicy::DirectShipment &&
            (self.pricing == PricingPolicy::ClientTier || self.sender == SenderPolicy::RecognizedClient) {
            return Err("거래처 없는 주문에는 거래처 기준 정책을 적용할 수 없습니다.".into());
        }
        if self.vat.rate_bps > 10_000 {
            return Err("부가세율이 허용 범위를 벗어났습니다.".into());
        }
        if let PricingPolicy::RegisteredTier(id) = &self.pricing {
            reference_id(&json!(id))?;
        }
        self.freight.validate()?;
        Ok(())
    }

    /// Canonical storage shape. The channel's existing senderId is separate.
    pub fn to_value(&self) -> Result<Value, String> {
        self.validate()?;
        Ok(json!({
            "version": VERSION,
            "workflow": match self.workflow {
                WorkflowPolicy::ClientOrder => "CLIENT_ORDER",
                WorkflowPolicy::DirectShipment => "DIRECT_SHIPMENT",
            },
            "pricing": pricing_value(&self.pricing),
            "payment": match self.payment {
                PaymentPolicy::ClientTerms => "CLIENT_TERMS",
                PaymentPolicy::DirectSettlement => "DIRECT_SETTLEMENT",
            },
            "sender": match self.sender {
                SenderPolicy::RecognizedClient => "RECOGNIZED_CLIENT",
                SenderPolicy::BusinessDefault => "BUSINESS_DEFAULT",
                SenderPolicy::RegisteredSender => "REGISTERED_SENDER",
            },
            "freight": freight_value(&self.freight),
            "vat": self.vat.to_value(),
        }))
    }
}

/// New policy shape, without a redundant payment selector.
pub const CURRENT_VERSION:u64=2;
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum TransactionType{B2B,B2C}
pub const DIRECT_HANDOVER:&str="DIRECT_HANDOVER";
pub const FULFILLMENT_METHODS:[(&str,&str);5]=[
    ("PARCEL","택배"),("CARGO","화물"),(DIRECT_HANDOVER,"직접 인계"),
    ("QUICK","퀵 배송"),("OTHER","기타"),
];
/// Historical codes remain readable with their original evidence and captions.
const HISTORICAL_HANDOVER:[(&str,&str);2]=[("SELF_DELIVERY","직접 전달"),("PICKUP","방문 수령")];
pub fn fulfillment_label(method:&str)->Option<&'static str>{
    FULFILLMENT_METHODS.iter().chain(HISTORICAL_HANDOVER.iter())
        .find(|(code,_)|*code==method).map(|(_,label)|*label)
}
pub fn canonical_fulfillment(method:&str)->&str{
    if matches!(method,"SELF_DELIVERY"|"PICKUP"){DIRECT_HANDOVER}else{method}
}
pub fn is_noncarrier_handover(method:&str)->bool{
    matches!(method,"CARGO"|"SELF_DELIVERY"|"PICKUP"|"DIRECT_HANDOVER"|"OTHER")
}
/// The canonical direct handover requires no carrier address or automatic
/// customer freight. Historical pickup keeps its previous behavior.
pub fn optional_delivery_address(method:&str)->bool{matches!(method,"PICKUP"|"DIRECT_HANDOVER")}
/// Keep distinct historical actual methods distinct unless a new unified
/// capability participates in the comparison.
fn same_location_method(a:&str,b:&str)->bool{
    a==b||(a==DIRECT_HANDOVER||b==DIRECT_HANDOVER)&&canonical_fulfillment(a)==canonical_fulfillment(b)
}
/// This is a channel capability, not an actual delivery method or location code.
pub const PARCEL_QUICK:&str="PARCEL_QUICK";
pub fn policy_has_parcel(method:&str)->bool{matches!(method,"PARCEL"|PARCEL_QUICK)}
pub fn valid_policy_fulfillment(method:&str)->bool{
    method==PARCEL_QUICK||fulfillment_label(method).is_some()
}
pub fn shipment_fulfillment_method(method:&str,quick:bool)->&str{
    if method==PARCEL_QUICK{if quick{"QUICK"}else{"PARCEL"}}else{method}
}
/// A default location may support either permitted method; the actual
/// shipment location is validated against its selected method on transfer.
pub fn dispatch_supports_channel_fulfillment(row:&Value,method:&str)->bool{
    if method==PARCEL_QUICK{
        dispatch_supports_fulfillment(row,"PARCEL")||dispatch_supports_fulfillment(row,"QUICK")
    }else{dispatch_supports_fulfillment(row,method)}
}
/// One shared capability predicate for settings and actual fulfillment.
pub fn dispatch_supports_fulfillment(row:&Value,method:&str)->bool{
    fulfillment_label(method).is_some()&&
        row["fulfillmentMethods"].as_array().is_some_and(|methods|
            methods.iter().any(|value|value.as_str().is_some_and(|code|same_location_method(code,method))))
}

/// Only explicitly configured routes restrict origin membership. Legacy rows
/// without a list retain the previous unrestricted catalog-origin behavior.
pub fn channel_allows_location(channel:&Value,id:&str)->bool{
    match channel.get("dispatchLocationIds"){
        None=>true,
        Some(value)=>!id.is_empty()&&value.as_array().is_some_and(|ids|ids.iter().any(|v|v.as_str()==Some(id))),
    }
}

/// An explicit route has one representative and at least one active location
/// with registered capabilities. Preserve legacy rows that have no list.
pub const INTERVIEW_INTAKE_SOURCES:&[&str]=&[
    "kakao","sms","phone","in_person","paper","email","order_document","offline",
    "cafe24","smartstore","coupang","other","online",
];

pub fn uses_interview_intake(channel:&Value)->bool{
    let Some(sources)=channel["intakeSources"].as_array()else{return false;};
    if sources.is_empty(){return false;}
    let mut seen=std::collections::HashSet::new();
    sources.iter().all(|source|source.as_str().is_some_and(|key|
        INTERVIEW_INTAKE_SOURCES.contains(&key)&&seen.insert(key)))
}

pub const INTERVIEW_REGISTRATION_METHODS:[&str;3]=["clipboard","file","direct"];

/// Older routes retain the existing reception behavior until configured.
pub fn channel_allows_registration_method(channel:&Value,method:&str)->bool{
    INTERVIEW_REGISTRATION_METHODS.contains(&method)&&match channel.get("registrationMethods"){
        None=>true,
        Some(value)=>value.as_array().is_some_and(|methods|methods.iter().any(|v|v.as_str()==Some(method))),
    }
}

pub fn channel_location_methods(channel:&Value,locations:&[Value])->Result<Option<Vec<String>>,String>{
    let Some(value)=channel.get("dispatchLocationIds")else{return Ok(None);};
    let ids=value.as_array().filter(|ids|!ids.is_empty()).ok_or("사용할 출고지를 하나 이상 선택하세요.")?;
    let mut selected=Vec::new();
    let mut seen=std::collections::HashSet::new();
    for id in ids{
        let id=id.as_str().filter(|id|!id.is_empty()&&seen.insert(*id)).ok_or("사용할 출고지 목록을 확인하세요.")?;
        let row=locations.iter().find(|r|r["id"].as_str()==Some(id)&&r["active"]!=false)
            .ok_or("사용 중인 출고지를 선택하세요.")?;
        if !FULFILLMENT_METHODS.iter().any(|(method,_)|dispatch_supports_fulfillment(row,method)){
            return Err("입출고지 관리에서 상품 인계 방식을 설정하세요.".into());
        }
        selected.push(row);
    }
    let no_default=uses_interview_intake(channel)&&seen.len()>1&&channel["defaultDispatchLocationId"]=="";
    if !no_default&&!channel["defaultDispatchLocationId"].as_str().is_some_and(|id|seen.contains(id)){
        return Err("사용할 출고지 중에서 대표 출고지를 선택하세요.".into());
    }
    Ok(Some(FULFILLMENT_METHODS.iter().filter(|(method,_)|
        selected.iter().any(|row|dispatch_supports_fulfillment(row,method)))
        .map(|(method,_)|(*method).to_owned()).collect()))
}

/// The stored policy stays compatible with the existing order snapshots.
/// For an explicitly configured route, live location capabilities are the source.
pub fn project_channel_location_methods(channel:&mut Value,locations:&[Value])->Result<(),String>{
    let Some(methods)=channel_location_methods(channel,locations)?else{return Ok(());};
    if channel["policy"]["version"]!=CURRENT_VERSION{return Err("판매 경로 정책을 확인하세요.".into());}
    let parcel=methods.iter().any(|method|method=="PARCEL");
    if !parcel{

        channel["policy"]["sender"]=Value::Null;
        channel["policy"]["freight"]=Value::Null;
        channel["senderId"]=json!("");
    }
    channel["policy"].as_object_mut().expect("current policy object").remove("fulfillmentMethod");
    channel["policy"]["fulfillmentMethods"]=json!(methods);
    Ok(())
}

pub fn read_location_channel_policy(settings:&Value,channel:&Value)->Result<Option<ChannelPolicy>,String>{
    if channel.get("dispatchLocationIds").is_none(){return read_channel_policy(channel);}
    let mut effective=channel.clone();
    project_channel_location_methods(&mut effective,settings["dispatchLocations"].as_array().map(Vec::as_slice).unwrap_or(&[]))?;
    read_channel_policy(&effective)
}

/// A policy is a set of allowed methods; a recipient selects one actual method.
/// Legacy scalar policies and frozen evidence retain their exact stored shape.
#[derive(Clone,Debug,PartialEq,Eq)]
pub enum FulfillmentMethods{
    Legacy(String),
    Choices(Vec<String>),
}
impl FulfillmentMethods{
    pub fn parse(value:&Value)->Result<Self,String>{
        match (value.get("fulfillmentMethod"),value.get("fulfillmentMethods")){
            (Some(old),None)=>{
                let method=old.as_str().filter(|m|valid_policy_fulfillment(m))
                    .ok_or("상품 인계 방식을 선택하세요.")?;
                Ok(Self::Legacy(method.to_owned()))
            }
            (None,Some(selected))=>{
                let entries=selected.as_array().filter(|rows|!rows.is_empty())
                    .ok_or("상품 인계 방식을 하나 이상 선택하세요.")?;
                let mut methods=Vec::new();
                for entry in entries{
                    let code=entry.as_str().filter(|code|fulfillment_label(code).is_some())
                        .ok_or("상품 인계 방식 선택값을 확인하세요.")?;
                    if methods.iter().any(|m:&String|m==code){
                        return Err("상품 인계 방식 선택값이 중복되었습니다.".into());
                    }
                    methods.push(code.to_owned());
                }
                Ok(Self::Choices(methods))
            }
            _=>Err("상품 인계 방식 설정 형식을 확인하세요.".into()),
        }
    }
    pub fn has(&self,code:&str)->bool{
        match self{
            Self::Legacy(method)=>if method==PARCEL_QUICK{matches!(code,"PARCEL"|"QUICK")}else{method==code},
            Self::Choices(methods)=>methods.iter().any(|m|m==code),
        }
    }
    /// The settings projection has five choices; historical actual codes
    /// remain exact in frozen policies.
    pub fn has_choice(&self,code:&str)->bool{
        self.has(code)||code==DIRECT_HANDOVER&&(self.has("SELF_DELIVERY")||self.has("PICKUP"))
    }
    pub fn is_legacy_pair(&self)->bool{matches!(self,Self::Legacy(method) if method==PARCEL_QUICK)}
    pub fn legacy_intake_default(key:&str)->Self{
        if key=="DEALER"{Self::Choices(vec!["PARCEL".into(),"QUICK".into(),DIRECT_HANDOVER.into()])}
        else{Self::Legacy(PARCEL_QUICK.into())}
    }
    pub fn actual<'a>(&'a self,row:&Value)->Result<&'a str,String>{
        self.actual_with_quick(row,row["quickDelivery"]==true)
    }
    pub fn actual_with_quick<'a>(&'a self,row:&Value,quick:bool)->Result<&'a str,String>{
        match self{
            Self::Legacy(method)=>Ok(shipment_fulfillment_method(method,quick)),
            Self::Choices(methods)=>{
                if let Some(selected)=row.get("fulfillmentMethod").filter(|v|!v.is_null()){
                    return methods.iter().find(|m|selected.as_str().is_some_and(|code|
                        code==m.as_str()||m.as_str()==DIRECT_HANDOVER&&canonical_fulfillment(code)==DIRECT_HANDOVER))
                        .map(String::as_str).ok_or_else(||"배송 건의 상품 인계 방식을 확인하세요.".into());
                }
                // Match the old parcel/quick behavior when a prior draft has
                // no explicit method. Otherwise use the first selected method.
                let preferred=if quick&&self.has("QUICK"){"QUICK"}else{"PARCEL"};
                methods.iter().find(|m|m.as_str()==preferred).or_else(||methods.first())
                    .map(String::as_str).ok_or_else(||"상품 인계 방식을 선택하세요.".into())
            }
        }
    }
    pub fn supports_location(&self,row:&Value)->bool{
        FULFILLMENT_METHODS.iter().chain(HISTORICAL_HANDOVER.iter())
            .any(|(method,_)|self.has(method)&&dispatch_supports_fulfillment(row,method))
    }
    pub fn write_to(&self,value:&mut Value){
        match self{
            Self::Legacy(method)=>value["fulfillmentMethod"]=json!(method),
            Self::Choices(methods)=>value["fulfillmentMethods"]=json!(methods),
        }
    }
    pub fn validate(&self)->Result<(),String>{
        let mut value=json!({});self.write_to(&mut value);
        Self::parse(&value).map(|_|())
    }
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct CurrentSalesChannelPolicy{
    pub transaction_type:TransactionType,
    pub explicit_order_type:Option<&'static str>,

    pub fulfillment_methods:FulfillmentMethods,
    pub pricing:PricingPolicy,
    pub respect_client_special_prices:Option<bool>,
    pub sender:Option<SenderPolicy>,
    pub freight:Option<FreightPolicy>,
    pub vat:VatPolicy,
}
impl CurrentSalesChannelPolicy{
    pub fn reception_order_type(&self)->&'static str{
        if let Some(order_type)=self.explicit_order_type{return order_type;}
        match (self.transaction_type,self.sender){
            (TransactionType::B2C,_)=>"RETAIL",
            (_,Some(SenderPolicy::RecognizedClient))=>"AGENCY",
            _=>"DEALER",
        }
    }
    pub fn parse(value:&Value)->Result<Self,String>{
        let method_key=if value.get("fulfillmentMethods").is_some(){"fulfillmentMethods"}else{"fulfillmentMethod"};
        let mut keys=vec!["version","transactionType",method_key,"pricing","sender","freight","vat"];
        // Read older rows without applying or writing the retired override.
        if value.get("b2bIntakeKind").is_some(){keys.push("b2bIntakeKind");}
        if value.get("orderType").is_some(){keys.push("orderType");}
        exact_keys(value,&keys)?;
        if value["version"].as_u64()!=Some(CURRENT_VERSION){return Err("지원하지 않는 판매 경로 정책 버전입니다.".into());}
        let transaction_type=match value["transactionType"].as_str(){
            Some("B2B")=>TransactionType::B2B,Some("B2C")=>TransactionType::B2C,
            _=>return Err("거래 유형을 선택하세요.".into()),
        };
        let explicit_order_type=match value.get("orderType"){
            None=>None,
            Some(value)=>Some(match value.as_str(){
                Some("RETAIL") if transaction_type==TransactionType::B2C=>"RETAIL",
                Some("AGENCY") if transaction_type==TransactionType::B2B=>"AGENCY",
                Some("DEALER") if transaction_type==TransactionType::B2B=>"DEALER",
                _=>return Err("주문 유형과 거래 유형을 확인하세요.".into()),
            }),
        };
        let fulfillment_methods=FulfillmentMethods::parse(value)?;
        let sender=match value["sender"].as_str(){
            Some("RECOGNIZED_CLIENT")=>Some(SenderPolicy::RecognizedClient),
            Some("REGISTERED_SENDER")=>Some(SenderPolicy::RegisteredSender),
            None if value["sender"].is_null()=>None,
            _=>return Err("송하인을 선택하세요.".into()),
        };
        let freight=if value["freight"].is_null(){None}else{Some(parse_freight(value)?)};
        let policy=Self{transaction_type,explicit_order_type,fulfillment_methods,pricing:parse_pricing(value,true)?,
            respect_client_special_prices:value["pricing"]["respectClientSpecialPrices"].as_bool(),
            sender,freight,vat:parse_vat(value)?};
        policy.validate()?;
        Ok(policy)
    }
    pub fn validate(&self)->Result<(),String>{
        self.fulfillment_methods.validate()?;
        if let Some(order_type)=self.explicit_order_type{
            let compatible=matches!((order_type,self.transaction_type),
                ("RETAIL",TransactionType::B2C)|("AGENCY"|"DEALER",TransactionType::B2B));
            let expected_sender=if order_type=="AGENCY"{SenderPolicy::RecognizedClient}
                else{SenderPolicy::RegisteredSender};
            if !compatible||(self.fulfillment_methods.has("PARCEL")&&self.sender!=Some(expected_sender)){
                return Err("주문 유형과 송하인 설정을 확인하세요.".into());
            }
        }
        if self.transaction_type==TransactionType::B2C&&
            (self.pricing==PricingPolicy::ClientTier||self.sender==Some(SenderPolicy::RecognizedClient)){
            return Err("소비자 판매에는 거래처 기준 정책을 적용할 수 없습니다.".into());
        }
        if self.sender==Some(SenderPolicy::BusinessDefault){
            return Err("판매 경로에서 송하인을 직접 선택하세요.".into());
        }
        if self.fulfillment_methods.has("PARCEL"){
            if self.sender.is_none()||self.freight.is_none(){return Err("택배 송하인과 운임 기준을 선택하세요.".into());}
        }else if self.sender.is_some()||self.freight.is_some(){
            return Err("택배를 사용하지 않는 경로에 택배 송하인 또는 운임 정책을 지정할 수 없습니다.".into());
        }
        if self.vat.rate_bps>10_000{return Err("부가세율이 허용 범위를 벗어났습니다.".into());}
        if let PricingPolicy::RegisteredTier(id)=&self.pricing{reference_id(&json!(id))?;}
        else if self.respect_client_special_prices.is_some(){
            return Err("거래처별 가격 설정을 확인하세요.".into());
        }
        if let Some(freight)=&self.freight{freight.validate()?;}
        Ok(())
    }
    pub fn to_value(&self)->Result<Value,String>{
        self.validate()?;
        let mut value=json!({"version":CURRENT_VERSION,
            "transactionType":match self.transaction_type{TransactionType::B2B=>"B2B",TransactionType::B2C=>"B2C"},
            "pricing":pricing_value(&self.pricing),
            "sender":match self.sender{
                Some(SenderPolicy::RecognizedClient)=>json!("RECOGNIZED_CLIENT"),
                Some(SenderPolicy::RegisteredSender)=>json!("REGISTERED_SENDER"),
                Some(SenderPolicy::BusinessDefault)=>return Err("판매 경로에서 송하인을 직접 선택하세요.".into()),
                None=>Value::Null,
            },
            "freight":self.freight.as_ref().map(freight_value).unwrap_or(Value::Null),
            "vat":self.vat.to_value()});
        self.fulfillment_methods.write_to(&mut value);
        if let Some(order_type)=self.explicit_order_type{value["orderType"]=json!(order_type);}
        if let Some(respect)=self.respect_client_special_prices{
            value["pricing"]["respectClientSpecialPrices"]=json!(respect);
        }

        Ok(value)
    }
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub enum ChannelPolicy{Legacy(SalesChannelPolicy),Current(CurrentSalesChannelPolicy)}
impl ChannelPolicy{
    pub fn to_value(&self)->Result<Value,String>{
        match self{Self::Legacy(p)=>p.to_value(),Self::Current(p)=>p.to_value()}
    }
    pub fn pricing(&self)->&PricingPolicy{
        match self{Self::Legacy(p)=>&p.pricing,Self::Current(p)=>&p.pricing}
    }
    pub fn freight(&self)->Option<&FreightPolicy>{
        match self{Self::Legacy(p)=>Some(&p.freight),Self::Current(p)=>p.freight.as_ref()}
    }
}
/// An upgrade may register the old button before all policy references are
/// known. Only its reserved identity, explicit slot and inactive state
/// qualify; it is never an executable channel or a partial v2 policy.
pub fn pending_legacy_intake_route(channel:&Value)->Option<&str>{
    if channel["active"]!=false||channel.get("policy").is_some(){return None;}
    reserved_legacy_intake_slot(channel)
}

/// Exact historic row IDs. A configured route may retain provenance even
/// after policy edits; callers still own their state/evidence checks.
pub fn legacy_intake_id(key:&str)->String{format!("legacy-intake:{key}")}
pub fn legacy_scoped_intake_id(group:&str,key:&str)->Option<String>{
    (matches!(key,"AGENCY"|"DEALER")&&
        super::catalog_membership::LEGACY_GROUPS.iter().any(|(id,_)|*id==group))
        .then(||format!("legacy-intake:{group}:{key}"))
}
pub fn reserved_legacy_intake_slot(channel:&Value)->Option<&str>{
    let key=channel["legacyIntakeRoute"].as_str()?;
    if !LEGACY_TEMPLATES.iter().any(|(slot,_)|*slot==key){return None;}
    let id=channel["id"].as_str()?;
    let scoped=channel["businessId"].as_str().is_some_and(|id|!id.trim().is_empty())&&
        super::catalog_membership::LEGACY_GROUPS.iter().any(|(group,_)|
            legacy_scoped_intake_id(group,key).as_deref()==Some(id));
    (id==legacy_intake_id(key)||scoped).then_some(key)
}

/// Stored migration identity. It is not an editable channel policy.
/// Preserve it even if the operator subsequently changes the ordinary policy.
pub fn legacy_intake_route(channel:&Value)->Result<Option<&str>,String>{
    let Some(value)=channel.get("legacyIntakeRoute")else{return Ok(None);};
    let key=value.as_str().ok_or("기존 접수 버튼 연결 형식 오류")?;
    if key.is_empty(){return Ok(None);}
    if pending_legacy_intake_route(channel)==Some(key){return Ok(Some(key));}
    let policy=&channel["policy"];
    if policy["version"].as_u64()!=Some(CURRENT_VERSION){
        return Err("신규 판매 경로에 기존 접수 버튼을 연결하세요.".into());
    }
    if !matches!(key,"AGENCY"|"DEALER"|LEGACY_DIRECT_ROUTE){
        return Err("이관 판매 경로 식별 정보가 올바르지 않습니다.".into());
    }
    Ok(Some(key))
}

/// Only an explicit migration identity with compatible current policy may
/// replace a fixed legacy entry point. Other valid policies are independent
/// routes, without losing provenance or constraining the editable fields.
pub fn compatible_legacy_intake_route<'a>(channel:&'a Value,policy:&CurrentSalesChannelPolicy)
    ->Result<Option<&'a str>,String>{
    let slot=legacy_intake_route(channel)?;
    let methods=&policy.fulfillment_methods;
    let compatible=methods.is_legacy_pair()||
        matches!(methods,FulfillmentMethods::Choices(codes) if methods.has("PARCEL")&&methods.has("QUICK")&&
            (codes.len()==2||slot==Some("DEALER")&&codes.len()==3&&(methods.has("SELF_DELIVERY")||methods.has(DIRECT_HANDOVER))));
    if !compatible{return Ok(None);}
    Ok(slot.filter(|key|matches!((*key,policy.transaction_type,policy.sender),
        ("AGENCY",TransactionType::B2B,Some(SenderPolicy::RecognizedClient))|
        ("DEALER",TransactionType::B2B,Some(SenderPolicy::RegisteredSender))|
        (LEGACY_DIRECT_ROUTE,TransactionType::B2C,Some(SenderPolicy::RegisteredSender)))))
    // New receipts use the selected v2 policy and explicit payment choice
    // after freight approval. Historical orders retain their original path.
}

/// Missing policy is unconfigured; version 1 retains its original meaning.
pub fn read_channel_policy(channel:&Value)->Result<Option<ChannelPolicy>,String>{
    if !channel.is_object(){return Err("판매 경로 형식 오류".into());}
    legacy_intake_route(channel)?;
    let interview=uses_interview_intake(channel);
    if channel.get("intakeSources").is_some()&&(!interview||channel["policy"]["version"].as_u64()!=Some(CURRENT_VERSION)){
        return Err("주문을 받는 곳과 주문 유형을 확인하세요.".into());
    }
    if let Some(methods)=channel.get("registrationMethods"){
        let mut seen=std::collections::HashSet::new();
        if !interview||!methods.as_array().is_some_and(|items|!items.is_empty()&&items.iter().all(|item|
            item.as_str().is_some_and(|key|INTERVIEW_REGISTRATION_METHODS.contains(&key)&&seen.insert(key)))) {
            return Err("받은 주문을 등록하는 방법을 확인하세요.".into());
        }
    }
    let Some(value)=channel.get("policy")else{return Ok(None);};
    let policy=match value["version"].as_u64(){
        Some(VERSION)=>ChannelPolicy::Legacy(SalesChannelPolicy::parse(value)?),
        Some(CURRENT_VERSION)=>ChannelPolicy::Current(CurrentSalesChannelPolicy::parse(value)?),
        _=>return Err("지원하지 않는 판매 경로 정책 버전입니다.".into()),
    };
    let sender=match &policy{ChannelPolicy::Legacy(p)=>Some(p.sender),ChannelPolicy::Current(p)=>p.sender};
    match (sender,channel.get("senderId")){
        (Some(SenderPolicy::RegisteredSender),None) if interview=>{}
        (Some(SenderPolicy::RegisteredSender),Some(id)) if interview&&id==""=>{}
        (Some(SenderPolicy::RegisteredSender),Some(id))=>{reference_id(id)?;}
        (Some(SenderPolicy::RegisteredSender),None)=>return Err("등록 송하인을 선택하세요.".into()),
        (_,None)=>{}
        (_,Some(id)) if id.as_str()==Some("")=>{}
        _=>return Err("송하인 기준과 연결 송하인이 일치하지 않습니다.".into()),
    }
    Ok(Some(policy))
}

/// Legacy identity is intentionally distinct from a new-channel policy.
/// Historical retail used a different external-payment/queue path and
/// must never acquire the direct-shipment V1 defaults.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LegacyOrderKind { Agency, Dealer, DirectShipmentV1, HistoricalRetail, Unspecified }

pub fn classify_legacy_order(order: &Value) -> Result<LegacyOrderKind, String> {
    if !order.is_object() { return Err("주문 형식 오류".into()); }
    let kind = match order.get("orderType") {
        None | Some(Value::Null) => "",
        Some(value) => value.as_str().ok_or("기존 주문 유형 형식 오류")?,
    };
    let marker = order.get("directShipmentVersion").filter(|v| !v.is_null());
    match (kind, marker) {
        ("AGENCY", None) => Ok(LegacyOrderKind::Agency),
        ("DEALER", None) => Ok(LegacyOrderKind::Dealer),
        ("RETAIL", _) if super::is_direct_shipment(order) => Ok(LegacyOrderKind::DirectShipmentV1),
        ("RETAIL", None) => Ok(LegacyOrderKind::HistoricalRetail),
        ("", None) => Ok(LegacyOrderKind::Unspecified),
        _ => Err("기존 주문 유형 또는 직접발송 버전을 확인하세요.".into()),
    }
}

/// Suggested defaults for NEW channels, not a re-interpretation of the
/// actual sender, prices, VAT, freight or payment on any historical order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MigrationFreight { DeliveryGroup, RegisterLegacyDirectTariff }
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MigrationDefaults {
    pub transaction_type:TransactionType,
    pub workflow: WorkflowPolicy,
    pub pricing: PricingPolicy,
    pub payment: PaymentPolicy,
    pub sender: SenderPolicy,
    pub freight: MigrationFreight,
    pub vat: VatPolicy,
}

pub fn migration_defaults(kind: LegacyOrderKind) -> Option<MigrationDefaults> {
    match kind {
        LegacyOrderKind::Agency | LegacyOrderKind::Dealer => Some(MigrationDefaults {
            transaction_type:TransactionType::B2B,
            workflow: WorkflowPolicy::ClientOrder,
            pricing: PricingPolicy::ClientTier,
            payment: PaymentPolicy::ClientTerms,
            sender: if kind == LegacyOrderKind::Agency { SenderPolicy::RecognizedClient } else { SenderPolicy::BusinessDefault },
            freight: MigrationFreight::DeliveryGroup,
            vat: VatPolicy { enabled: false, rate_bps: 1000, line_rules: None },
        }),
        LegacyOrderKind::DirectShipmentV1 => Some(MigrationDefaults {
            transaction_type:TransactionType::B2C,
            workflow: WorkflowPolicy::DirectShipment,
            pricing: PricingPolicy::RetailPrice,
            payment: PaymentPolicy::DirectSettlement,
            sender: SenderPolicy::BusinessDefault,
            // The existing direct tariff must be registered in SC-04.
            // No synthetic tariff ID or second copy of its amounts.
            freight: MigrationFreight::RegisterLegacyDirectTariff,
            vat: VatPolicy { enabled: true, rate_bps: 0, line_rules: None },
        }),
        LegacyOrderKind::HistoricalRetail | LegacyOrderKind::Unspecified => None,
    }
}

/// Explicit template selection only: never infer an old route from a channel
/// name, platform, or product. No orders or registry rows are modified here.
pub const LEGACY_TEMPLATES:[(&str,&str);3]=[
    ("AGENCY","대리발송"),("DEALER","대리점 납품"),(LEGACY_DIRECT_ROUTE,"직접발송")
];
pub fn legacy_template_policy(key:&str)->Result<SalesChannelPolicy,String>{
    let kind=match key{
        "AGENCY"=>LegacyOrderKind::Agency,
        "DEALER"=>LegacyOrderKind::Dealer,
        LEGACY_DIRECT_ROUTE=>LegacyOrderKind::DirectShipmentV1,
        _=>return Err("이전할 기존 업무 경로를 선택하세요.".into()),
    };
    let defaults=migration_defaults(kind).ok_or("이전할 업무 정책이 없습니다.")?;
    Ok(SalesChannelPolicy{
        workflow:defaults.workflow,pricing:defaults.pricing,payment:defaults.payment,sender:defaults.sender,
        freight:match defaults.freight{
            MigrationFreight::DeliveryGroup=>FreightPolicy::DeliveryGroup,
            MigrationFreight::RegisterLegacyDirectTariff=>FreightPolicy::RegisteredTariff(super::amount_freight::LEGACY_DIRECT_TARIFF_ID.into()),
        },
        vat:defaults.vat,
    })
}

/// Single current-policy interpretation of the historical intake defaults.
/// Callers must separately establish real sender, tariff and business
/// references before persisting; the editor may leave those fields unset.
pub fn current_legacy_template_policy(key:&str)->Result<CurrentSalesChannelPolicy,String>{
    let template=legacy_template_policy(key)?;
    Ok(CurrentSalesChannelPolicy{
        transaction_type:match template.workflow{
            WorkflowPolicy::ClientOrder=>TransactionType::B2B,
            WorkflowPolicy::DirectShipment=>TransactionType::B2C,
        },

        explicit_order_type:None,
        fulfillment_methods:FulfillmentMethods::legacy_intake_default(key),
        pricing:template.pricing,
        respect_client_special_prices:None,
        sender:Some(if key=="AGENCY"{SenderPolicy::RecognizedClient}else{SenderPolicy::RegisteredSender}),
        freight:Some(template.freight),vat:template.vat,
    })
}

/// Stage a policy on the explicitly selected existing or new channel row.
/// Preserve every other field. Existing explicit sender overrides need
/// separate review: never discard them while applying a template.
pub fn stage_legacy_channel(row:&Value,key:&str)->Result<Value,String>{
    if !row.is_object(){return Err("판매 경로 형식 오류".into());}
    let policy=legacy_template_policy(key)?.to_value()?;
    if let Some(previous)=row.get("policy"){
        if previous==&policy{return Ok(row.clone());}
        return Err("이미 등록된 업무 정책을 이전 기능으로 덮어쓸 수 없습니다.".into());
    }
    let mut next=row.clone();
    next["policy"]=policy;
    read_channel_policy(&next)?;
    Ok(next)
}

#[cfg(test)]
#[test]
fn stage_legacy_channel_is_explicit_non_destructive_and_idempotent(){
    let old=json!({"id":"c","name":"임의 명칭","businessId":"b","platform":"B2B 접수","accountId":"a","active":true});
    let next=stage_legacy_channel(&old,"AGENCY").unwrap();
    assert!(old.get("policy").is_none());
    for (key,value) in old.as_object().unwrap(){assert_eq!(&next[key],value);}
    assert_eq!(stage_legacy_channel(&next,"AGENCY").unwrap(),next);
    assert!(stage_legacy_channel(&next,"DEALER").is_err());
    assert!(stage_legacy_channel(&old,"RETAIL").is_err());
    let mut conflict=old.clone();conflict["senderId"]=json!("existing");
    assert!(stage_legacy_channel(&conflict,"DEALER").is_err());
    let direct=stage_legacy_channel(&old,LEGACY_DIRECT_ROUTE).unwrap();
    assert_eq!(direct["policy"]["freight"]["tariffId"],super::amount_freight::LEGACY_DIRECT_TARIFF_ID);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn client_policy() -> Value {
        json!({"version":1,"workflow":"CLIENT_ORDER","pricing":"CLIENT_TIER",
            "payment":"CLIENT_TERMS","sender":"RECOGNIZED_CLIENT","freight":"DELIVERY_GROUP",
            "vat":{"enabled":false,"rateBps":1000}})
    }

    #[test]
    fn channel_policy_round_trip_and_missing_policy_are_distinct() {
        let policy = client_policy();
        assert_eq!(SalesChannelPolicy::parse(&policy).unwrap().to_value().unwrap(), policy);
        assert_eq!(read_channel_policy(&json!({"name":"가상 판매 경로","senderId":"old"})).unwrap(), None);
        assert!(read_channel_policy(&json!({"policy":null})).is_err());
        let mut configured = client_policy();
        configured["pricing"] = json!({"kind":"REGISTERED_TIER","tierId":"price4"});
        configured["freight"] = json!({"kind":"REGISTERED_TARIFF","tariffId":"tariff-1"});
        configured["sender"] = json!("REGISTERED_SENDER");
        let channel = json!({"policy":configured,"senderId":"sender-1"});
        let parsed = read_channel_policy(&channel).unwrap().unwrap();
        assert_eq!(parsed.to_value().unwrap(), channel["policy"]);
    }

    #[test]
    fn policy_shape_and_version_fail_closed() {
        for (key, value) in [
            ("version", json!(2)), ("version", json!("1")), ("workflow", json!("UNKNOWN")),
            ("pricing", json!({"kind":"REGISTERED_TIER","tierId":" "})),
            ("freight", json!({"kind":"REGISTERED_TARIFF","tariffId":""})),
            ("vat", json!({"enabled":true,"rateBps":10001})),
            ("vat", json!({"enabled":"true","rateBps":0})),
        ] {
            let mut policy = client_policy();
            policy[key] = value;
            assert!(SalesChannelPolicy::parse(&policy).is_err(), "{key}");
        }
        let mut policy = client_policy();
        policy["unknown"] = json!(true);
        assert!(SalesChannelPolicy::parse(&policy).is_err());
        policy.as_object_mut().unwrap().remove("unknown");
        policy.as_object_mut().unwrap().remove("payment");
        assert!(SalesChannelPolicy::parse(&policy).is_err());
    }

    #[test]
    fn incompatible_direct_workflow_and_hidden_sender_are_rejected() {
        let mut policy = client_policy();
        policy["workflow"] = json!("DIRECT_SHIPMENT");
        assert!(SalesChannelPolicy::parse(&policy).is_err());
        policy["payment"] = json!("DIRECT_SETTLEMENT");
        assert!(SalesChannelPolicy::parse(&policy).is_err());
        policy["pricing"] = json!("RETAIL_PRICE");
        assert!(SalesChannelPolicy::parse(&policy).is_err());
        policy["sender"] = json!("BUSINESS_DEFAULT");
        assert!(SalesChannelPolicy::parse(&policy).is_ok());
        assert!(read_channel_policy(&json!({"policy":policy.clone(),"senderId":"stale"})).is_err());
        policy["sender"] = json!("REGISTERED_SENDER");
        assert!(read_channel_policy(&json!({"policy":policy.clone()})).is_err());
        assert!(read_channel_policy(&json!({"policy":policy,"senderId":"sender-1"})).is_ok());
    }

    #[test]
    fn legacy_identity_preserves_historical_retail_and_rejects_unknown_markers() {
        for (order, expected) in [
            (json!({"orderType":"AGENCY"}), LegacyOrderKind::Agency),
            (json!({"orderType":"DEALER"}), LegacyOrderKind::Dealer),
            (json!({"orderType":"RETAIL","directShipmentVersion":1}), LegacyOrderKind::DirectShipmentV1),
            (json!({"orderType":"RETAIL"}), LegacyOrderKind::HistoricalRetail),
            (json!({"orderType":"RETAIL","directShipmentVersion":null}), LegacyOrderKind::HistoricalRetail),
            (json!({}), LegacyOrderKind::Unspecified),
        ] {
            let before = order.clone();
            assert_eq!(classify_legacy_order(&order).unwrap(), expected);
            assert_eq!(order, before);
        }
        for order in [json!({"orderType":"RETAIL","directShipmentVersion":2}),
            json!({"orderType":"RETAIL","directShipmentVersion":"1"}),
            json!({"orderType":"AGENCY","directShipmentVersion":1}),
            json!({"orderType":"UNKNOWN"}), json!({"orderType":false})] {
            assert!(classify_legacy_order(&order).is_err());
        }
    }

    #[test]
    fn migration_defaults_never_reassign_historical_orders_or_invent_tariff() {
        let agency = migration_defaults(LegacyOrderKind::Agency).unwrap();
        let dealer = migration_defaults(LegacyOrderKind::Dealer).unwrap();
        assert_eq!(agency.transaction_type,TransactionType::B2B);
        assert_eq!(dealer.transaction_type,TransactionType::B2B);
        assert_eq!(agency.sender, SenderPolicy::RecognizedClient);
        assert_eq!(dealer.sender, SenderPolicy::BusinessDefault);
        assert_eq!(agency.workflow, dealer.workflow);
        assert_eq!(agency.pricing, dealer.pricing);
        assert_eq!(agency.vat, VatPolicy { enabled:false, rate_bps:1000, line_rules:None });
        assert_eq!(dealer.vat, agency.vat);
        let direct = migration_defaults(LegacyOrderKind::DirectShipmentV1).unwrap();
        assert_eq!(direct.transaction_type,TransactionType::B2C);
        assert_eq!(direct.freight, MigrationFreight::RegisterLegacyDirectTariff);
        assert_eq!(direct.payment, PaymentPolicy::DirectSettlement);
        assert_eq!(direct.vat, VatPolicy { enabled:true, rate_bps:0, line_rules:None });
        assert!(migration_defaults(LegacyOrderKind::HistoricalRetail).is_none());
        assert!(migration_defaults(LegacyOrderKind::Unspecified).is_none());
    }
}

#[cfg(test)]
#[test]
fn current_policy_round_trips_without_payment_and_keeps_legacy_meaning(){
    let current=json!({"version":2,"transactionType":"B2B","fulfillmentMethod":"PARCEL",
        "pricing":"CLIENT_TIER","sender":"RECOGNIZED_CLIENT","freight":"DELIVERY_GROUP",
        "vat":{"enabled":true,"rateBps":1000}});
    let row=json!({"policy":current});
    assert_eq!(read_channel_policy(&row).unwrap().unwrap().to_value().unwrap(),row["policy"]);
    let mut mixed=row.clone();
    mixed["policy"]["fulfillmentMethod"]=json!(PARCEL_QUICK);
    assert_eq!(read_channel_policy(&mixed).unwrap().unwrap().to_value().unwrap(),mixed["policy"]);
    mixed["legacyIntakeRoute"]=json!("AGENCY");
    assert_eq!(legacy_intake_route(&mixed).unwrap(),Some("AGENCY"));
    assert!(read_channel_policy(&mixed).is_ok());
    let compatible=|row:&Value|{
        let Some(ChannelPolicy::Current(policy))=read_channel_policy(row).unwrap()else{panic!("current policy required");};
        compatible_legacy_intake_route(row,&policy).unwrap().map(str::to_owned)
    };
    assert_eq!(compatible(&mixed).as_deref(),Some("AGENCY"));
    let mut edited=mixed.clone();
    edited["legacyIntakeRoute"]=json!(LEGACY_DIRECT_ROUTE);
    assert_eq!(compatible(&edited),None);
    let mut direct=edited.clone();
    direct["policy"]["transactionType"]=json!("B2C");
    direct["policy"]["pricing"]=json!("RETAIL_PRICE");
    direct["policy"]["sender"]=json!("REGISTERED_SENDER");
    direct["senderId"]=json!("s");
    assert_eq!(legacy_intake_route(&direct).unwrap(),Some(LEGACY_DIRECT_ROUTE));
    assert_eq!(compatible(&direct).as_deref(),Some(LEGACY_DIRECT_ROUTE));
    let mut nonmixed_direct=direct.clone();
    nonmixed_direct["policy"]["fulfillmentMethod"]=json!("PARCEL");
    assert_eq!(compatible(&nonmixed_direct),None);
    assert_eq!(legacy_intake_route(&nonmixed_direct).unwrap(),Some(LEGACY_DIRECT_ROUTE));
    edited["legacyIntakeRoute"]=json!("AGENCY");
    edited["policy"]["fulfillmentMethod"]=json!("PARCEL");
    assert_eq!(compatible(&edited),None);
    assert_eq!(legacy_intake_route(&edited).unwrap(),Some("AGENCY"));
    edited["legacyIntakeRoute"]=json!("UNKNOWN");
    assert!(read_channel_policy(&edited).is_err());
    assert_eq!(shipment_fulfillment_method(PARCEL_QUICK,false),"PARCEL");
    assert_eq!(shipment_fulfillment_method(PARCEL_QUICK,true),"QUICK");
    assert!(!dispatch_supports_fulfillment(&json!({"fulfillmentMethods":[PARCEL_QUICK]}),PARCEL_QUICK));
    mixed["policy"]["freight"]=Value::Null;
    assert!(read_channel_policy(&mixed).is_err());
    let legacy=stage_legacy_channel(&json!({"id":"old"}),"DEALER").unwrap();
    assert!(matches!(read_channel_policy(&legacy).unwrap(),Some(ChannelPolicy::Legacy(_))));
    assert_eq!(read_channel_policy(&legacy).unwrap().unwrap().to_value().unwrap(),legacy["policy"]);
    for (key,value) in [("payment",json!("CLIENT_TERMS")),("transactionType",json!("OTHER")),
        ("sender",json!("BUSINESS_DEFAULT")),("fulfillmentMethod",json!("PICKUP")),
        ("version",json!(3)),("freight",Value::Null)]{
        let mut bad=row.clone();bad["policy"][key]=value;
        assert!(read_channel_policy(&bad).is_err(),"{key}");
    }
    let mut nonparcel=row.clone();
    nonparcel["policy"]["transactionType"]=json!("B2C");
    nonparcel["policy"]["pricing"]=json!("RETAIL_PRICE");
    nonparcel["policy"]["fulfillmentMethod"]=json!("PICKUP");
    nonparcel["policy"]["sender"]=Value::Null;
    nonparcel["policy"]["freight"]=Value::Null;
    assert_eq!(read_channel_policy(&nonparcel).unwrap().unwrap().to_value().unwrap(),nonparcel["policy"]);
    nonparcel["senderId"]=json!("hidden");
    assert!(read_channel_policy(&nonparcel).is_err());
}

#[cfg(test)]
#[test]
fn multiple_fulfillment_capabilities_preserve_legacy_and_reject_invalid_choices(){
    let original=json!({"version":2,"transactionType":"B2B","fulfillmentMethods":["PARCEL","QUICK","SELF_DELIVERY"],
        "pricing":"CLIENT_TIER","sender":"REGISTERED_SENDER","freight":"DELIVERY_GROUP",
        "vat":{"enabled":false,"rateBps":1000}});
    let policy=CurrentSalesChannelPolicy::parse(&original).unwrap();
    assert_eq!(policy.to_value().unwrap(),original);
    let methods=&policy.fulfillment_methods;
    assert_eq!(methods.actual(&json!({})).unwrap(),"PARCEL");
    assert_eq!(methods.actual(&json!({"quickDelivery":true})).unwrap(),"QUICK");
    assert_eq!(methods.actual(&json!({"fulfillmentMethod":"SELF_DELIVERY"})).unwrap(),"SELF_DELIVERY");
    assert!(methods.actual(&json!({"fulfillmentMethod":"PICKUP"})).is_err());
    assert!(methods.supports_location(&json!({"fulfillmentMethods":["SELF_DELIVERY"]})));
    assert!(!methods.supports_location(&json!({"fulfillmentMethods":["PICKUP"]})));
    let unified=FulfillmentMethods::legacy_intake_default("DEALER");
    assert_eq!(unified.actual(&json!({"fulfillmentMethod":"PICKUP"})).unwrap(),DIRECT_HANDOVER);
    assert_eq!(unified.actual(&json!({"fulfillmentMethod":"SELF_DELIVERY"})).unwrap(),DIRECT_HANDOVER);
    assert!(unified.supports_location(&json!({"fulfillmentMethods":["PICKUP"]})));
    assert!(methods.supports_location(&json!({"fulfillmentMethods":[DIRECT_HANDOVER]})));
    assert!(unified.has_choice(DIRECT_HANDOVER));
    assert_eq!(FULFILLMENT_METHODS.len(),5);
    for invalid in [json!([]),json!(["PARCEL","PARCEL"]),json!(["PARCEL_QUICK"]),json!(["UNKNOWN"]),json!("PARCEL")]{
        let mut bad=original.clone();bad["fulfillmentMethods"]=invalid;
        assert!(CurrentSalesChannelPolicy::parse(&bad).is_err());
    }
    let mut dual=original.clone();dual["fulfillmentMethod"]=json!("PARCEL");
    assert!(CurrentSalesChannelPolicy::parse(&dual).is_err());
    let mut legacy=original.clone();
    legacy.as_object_mut().unwrap().remove("fulfillmentMethods");
    legacy["fulfillmentMethod"]=json!("PARCEL_QUICK");
    let parsed=CurrentSalesChannelPolicy::parse(&legacy).unwrap();
    assert_eq!(parsed.to_value().unwrap(),legacy);
    assert_eq!(parsed.fulfillment_methods.actual(&json!({"quickDelivery":true})).unwrap(),"QUICK");
}

#[cfg(test)]
mod interview_policy_tests{
    use super::*;

    #[test]
    fn stored_interview_policy_round_trips_manual_quote_and_vat_opt_in(){
        let mut row=json!({"intakeSources":["kakao","sms"],"policy":{
            "version":2,"transactionType":"B2B","orderType":"AGENCY","fulfillmentMethods":["QUICK"],
            "pricing":"MANUAL_QUOTE","sender":null,"freight":null,"vat":{"enabled":true,"rateBps":1000,
                "lineRules":{"itemInputIncluded":false,"freightInputIncluded":false,
                    "itemDefaultIncluded":false,"freightDefaultIncluded":true,"chargeByTradeMode":true}}
        }});
        let parsed=read_channel_policy(&row).unwrap().unwrap();
        assert_eq!(parsed.pricing(),&PricingPolicy::ManualQuote);
        assert_eq!(parsed.to_value().unwrap(),row["policy"]);
        let ChannelPolicy::Current(policy)=parsed else{panic!("expected current policy")};
        assert_eq!(policy.reception_order_type(),"AGENCY");
        assert!(policy.vat.line_rules.unwrap().charge_by_trade_mode);
        row["policy"]["orderType"]=json!("RETAIL");
        assert!(read_channel_policy(&row).is_err());
        row["policy"]["orderType"]=json!("AGENCY");
        row["policy"]["vat"]["lineRules"]["chargeByTradeMode"]=json!("true");
        assert!(read_channel_policy(&row).is_err());
    }

    #[test]
    fn interview_registered_tier_preserves_optional_client_prices_only(){
        let mut policy=json!({"version":2,"transactionType":"B2B","orderType":"DEALER",
            "fulfillmentMethods":["QUICK"],"pricing":{"kind":"REGISTERED_TIER","tierId":"wholesale",
            "respectClientSpecialPrices":true},"sender":null,"freight":null,
            "vat":{"enabled":false,"rateBps":1000}});
        let parsed=CurrentSalesChannelPolicy::parse(&policy).unwrap();
        assert_eq!(parsed.respect_client_special_prices,Some(true));
        assert_eq!(parsed.to_value().unwrap(),policy);
        policy["pricing"]["respectClientSpecialPrices"]=json!(false);
        let parsed=CurrentSalesChannelPolicy::parse(&policy).unwrap();
        assert_eq!(parsed.respect_client_special_prices,Some(false));
        assert_eq!(parsed.to_value().unwrap(),policy);
        policy["pricing"]["respectClientSpecialPrices"]=json!("yes");
        assert!(CurrentSalesChannelPolicy::parse(&policy).is_err());
        policy["pricing"].as_object_mut().unwrap().remove("respectClientSpecialPrices");
        let parsed=CurrentSalesChannelPolicy::parse(&policy).unwrap();
        assert_eq!(parsed.respect_client_special_prices,None);
        assert_eq!(parsed.to_value().unwrap(),policy);
    }

    #[test]
    fn interview_multiple_origins_may_leave_default_explicitly_blank(){
        let locations=vec![json!({"id":"STORE","fulfillmentMethods":["PARCEL"]}),
            json!({"id":"FACTORY","fulfillmentMethods":["QUICK"]})];
        let mut row=json!({"intakeSources":["sms"],"dispatchLocationIds":["STORE","FACTORY"],
            "defaultDispatchLocationId":""});
        assert_eq!(channel_location_methods(&row,&locations).unwrap().unwrap(),
            vec!["PARCEL".to_owned(),"QUICK".to_owned()]);
        row.as_object_mut().unwrap().remove("intakeSources");
        assert!(channel_location_methods(&row,&locations).is_err());
        row["intakeSources"]=json!(["sms"]);
        row["dispatchLocationIds"]=json!(["STORE"]);
        assert!(channel_location_methods(&row,&locations).is_err());
        row["defaultDispatchLocationId"]=json!("STORE");
        assert!(channel_location_methods(&row,&locations).is_ok());
    }

    #[test]
    fn interview_registered_sender_can_be_chosen_on_order_only(){
        let mut row=json!({"intakeSources":["cafe24"],"senderId":"","policy":{
            "version":2,"transactionType":"B2C","orderType":"RETAIL","fulfillmentMethods":["PARCEL"],
            "pricing":"RETAIL_PRICE","sender":"REGISTERED_SENDER","freight":"DELIVERY_GROUP",
            "vat":{"enabled":true,"rateBps":1000}
        }});
        assert!(read_channel_policy(&row).is_ok());
        row.as_object_mut().unwrap().remove("intakeSources");
        assert!(read_channel_policy(&row).is_err());
    }
}
