//! Native freight management read-side. All amounts, active-rule versions and
//! combination validity come from the existing Tauri Rust business state and
//! rules::shipping_manager_view. No preview DB or hard-coded rate is treated as
//! operational freight. Write actions are a separate migration step.
use crate::ui_layout::geometry::SharedAllocationExt as _;
use crate::{
    category_manager::ProductCategoryPaths,
    cell_navigation,
    gateway::{BandoGateway, ReadOperation},
    management_queries,
    settings_help, theme, typography,
};
use crate::catalog_query_bridge::registered_product;
use eframe::egui::{self, Ui};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use serde_json::{json, Value};
use std::sync::{
    mpsc::{self, Receiver, TryRecvError},
    Arc,
};

// Temporary presentation-only switch. Keep shipping.groups[*].history
// writes and archived records intact until the user chooses the final UI.
/// Present dates in Korea business time, independently of the PC clock.
fn basis_date(label:&Value)->String{
    label.as_str().and_then(|at|freight_korea_datetime(at,"%Y.%m.%d"))
        .unwrap_or_else(||"미확인".into())
}

fn basis_period(period:&Value)->String{
    format!("{} ~ {}",basis_date(&period["from"]),if period["until"].is_null(){
        "현재".to_owned()
    }else{basis_date(&period["until"])})
}

#[cfg(test)]
fn freight_basis_date(shipping:&Value)->Option<String>{
    let epoch=shipping["epoch"].as_i64().unwrap_or(1).to_string();
    let stored=shipping["basisStartedAtByEpoch"].get(&epoch);
    let at=match stored{
        None|Some(Value::Null) if epoch=="1"=>Some(bando_data_access::INITIAL_BASIS_STARTED_AT),
        Some(value)=>value.as_str(),
        None=>None,
    };
    at.and_then(|at|freight_korea_datetime(at,"%Y.%m.%d"))
}
#[cfg(test)]
fn freight_basis_label(shipping:&Value)->String{
    format!("운임_기준_시작일_{}",freight_basis_date(shipping)
        .map(|date|date.replace('.',"_")).as_deref().unwrap_or("미확인"))
}

#[cfg(test)]
#[test]
fn freight_basis_label_uses_korean_start_date_and_never_guesses(){
    assert_eq!(freight_basis_label(&serde_json::json!({"epoch":1})),
        "운임_기준_시작일_2026_12_01");
    assert_eq!(freight_basis_label(&serde_json::json!({"epoch":2})),
        "운임_기준_시작일_미확인");
    assert_eq!(freight_basis_label(&serde_json::json!({"epoch":1,"basisStartedAtByEpoch":{"1":"2026-12-02T00:00:00+09:00"}})),
        "운임_기준_시작일_2026_12_02");
    let shipping=serde_json::json!({"epoch":2,"basisStartedAtByEpoch":{
        "1":"2026-12-27T15:00:00Z","2":"2027-12-31T15:00:00Z"}});
    assert_eq!(freight_basis_label(&shipping),"운임_기준_시작일_2028_01_01");
}

const SHOW_PREVIOUS_GROUP_FREIGHT_HISTORY: bool = false;

#[derive(Clone, Copy, PartialEq, Eq)]
enum FreightTab {
    Groups,
    Rates,
    History,
}
impl FreightTab {
    const ALL: [Self; 3] = [Self::Groups, Self::Rates, Self::History];
    const LABELS: [&'static str; 3] = ["배송 그룹 편성", "배송 그룹 관리", "조합 / 기준 이력"];
}

struct BasisChooser {
    origin:String,
    name:String,
    selected:i64,
    periods:Option<i64>,
}

// Sort only meaningful text columns. No sorting control on selection or
// the per-product action column; default keeps unassigned groups first.
#[derive(Clone,Copy,PartialEq,Eq)]
enum FreightSortColumn { Product, ColorOption, Category, ShippingGroup }

#[derive(Clone,Copy,PartialEq,Eq)]
enum FreightSortDirection { Ascending, Descending }

#[derive(Clone,Copy,PartialEq,Eq)]
struct FreightSort {
    column: FreightSortColumn,
    direction: FreightSortDirection,
}

impl FreightSort {
    fn column_at(index:usize)->Option<FreightSortColumn>{
        match index {
            1=>Some(FreightSortColumn::Product),
            2=>Some(FreightSortColumn::ColorOption),
            3=>Some(FreightSortColumn::Category),
            4=>Some(FreightSortColumn::ShippingGroup),
            _=>None,
        }
    }

    /// One header click advances: default -> ascending -> descending ->
    /// default. Clicking a different column begins with ascending.
    fn next(previous:Option<Self>,column:FreightSortColumn)->Option<Self>{
        match previous {
            Some(Self{column:active,direction:FreightSortDirection::Ascending})
                if active==column=>Some(Self{
                    column,direction:FreightSortDirection::Descending
                }),
            Some(Self{column:active,direction:FreightSortDirection::Descending})
                if active==column=>None,
            _=>Some(Self{column,direction:FreightSortDirection::Ascending}),
        }
    }
}

// Group management reuses the assignment table's 3-step sort interaction.
// Sorting changes presentation only, not the stored order of shipping groups.
#[derive(Clone,Copy,PartialEq,Eq)]
enum RateSortColumn { Group, Bundle }

#[derive(Clone,Copy,PartialEq,Eq)]
struct RateSort {
    column:RateSortColumn,
    direction:FreightSortDirection,
}
impl RateSort {
    fn column_at(index:usize)->Option<RateSortColumn>{
        match index {
            0=>Some(RateSortColumn::Group),
            1=>Some(RateSortColumn::Bundle),
            _=>None,
        }
    }
    fn next(previous:Option<Self>,column:RateSortColumn)->Option<Self>{
        match previous {
            Some(Self{column:active,direction:FreightSortDirection::Ascending})
                if active==column=>Some(Self{
                    column,direction:FreightSortDirection::Descending
                }),
            Some(Self{column:active,direction:FreightSortDirection::Descending})
                if active==column=>None,
            _=>Some(Self{column,direction:FreightSortDirection::Ascending}),
        }
    }
}

// History sort is visual only. Reset returns to newest-first order and the
// original group-version order remains untouched.
#[derive(Clone,Copy,PartialEq,Eq)]
enum HistorySortColumn { Combination, Charge, Actual, Basis }
#[derive(Clone,Copy,PartialEq,Eq)]
struct HistorySort {
    column:HistorySortColumn,
    direction:FreightSortDirection,
}
impl HistorySort {
    fn column_at(index:usize)->Option<HistorySortColumn>{
        match index {
            0=>Some(HistorySortColumn::Combination),
            1=>Some(HistorySortColumn::Charge),
            2=>Some(HistorySortColumn::Actual),
            3=>Some(HistorySortColumn::Basis),
            _=>None,
        }
    }
    fn next(previous:Option<Self>,column:HistorySortColumn)->Option<Self>{
        match previous {
            Some(Self{column:active,direction:FreightSortDirection::Ascending})
                if active==column=>Some(Self{
                    column,direction:FreightSortDirection::Descending
                }),
            Some(Self{column:active,direction:FreightSortDirection::Descending})
                if active==column=>None,
            _=>Some(Self{column,direction:FreightSortDirection::Ascending}),
        }
    }
}

/// Compute keys before comparing: sorting large tables must not rebuild
/// category paths or variant labels on each comparison.
fn freight_sort_key(
    product:&Value,column:FreightSortColumn,groups:&[Value],
    category_paths:&ProductCategoryPaths
)->(String,String){
    let value=match column {
        FreightSortColumn::Product=>{
            let model=model_label(text(product,"name"));
            let subtitle=text(product,"subtitle").trim();
            if subtitle.is_empty()||subtitle==text(product,"name"){
                model.to_owned()
            }else{format!("{model} / {subtitle}")}
        },
        FreightSortColumn::ColorOption=>variant_colors(product),
        FreightSortColumn::Category=>category_paths.for_product(product).to_owned(),
        FreightSortColumn::ShippingGroup=>{
            let assigned=text(product,"shippingGroupId");
            if assigned.is_empty(){"그룹 미지정".to_owned()}
            else{group_name(groups,assigned).to_owned()}
        },
    };
    (value.to_lowercase(),text(product,"id").to_owned())
}

pub(crate) fn freight_dispatch_locations(state:&Value)->Vec<(String,String)>{
    let settings=&state["settings"];
    let registered=rows(&settings["dispatchLocations"]);
    if settings["dispatchLocations"].is_null(){
        return ["FACTORY","STORE"].into_iter().map(|id|
            (id.to_owned(),crate::display_format::dispatch_location_label(settings,id))).collect();
    }
    registered.iter().filter(|row|row["active"]!=false)
        .map(|row|text(row,"id"))
        .filter(|id|!id.is_empty()&&bando_data_access::active_dispatch_location(state,id))
        .map(|id|(id.to_owned(),crate::display_format::dispatch_location_label(settings,id))).collect()
}
fn text<'a>(row: &'a Value, key: &str) -> &'a str {
    row.get(key).and_then(Value::as_str).unwrap_or("")
}
/// Shared geometry for header and item rows. Each label/control uses this
/// exact column rectangle; no intrinsic egui Grid sizing can shift a column.


/// These table cells use the shared 16pt semantic regular-data roles.
/// Only headings and explicit final results retain strong emphasis.

fn rows(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or(&[])
}
fn active(row: &Value) -> bool {
    row.get("deletedAt").is_none_or(Value::is_null)
}
fn model_label(name:&str)->&str {
    let name=name.trim_start();
    let name=name.strip_prefix("[가상]").unwrap_or(name).trim_start();
    let strip=name.get(..2).is_some_and(|prefix|prefix.eq_ignore_ascii_case("BD"));
    if strip {
        let rest=&name[2..];
        if rest.starts_with(char::is_whitespace) ||
            rest.starts_with(|c:char|c.is_ascii_digit()) {
            return rest.trim_start();
        }
    }
    name
}
use crate::product_option_display::{product_label as variant_colors, variant_label};
fn as_fee(value: &Value) -> String {
    value.as_i64().map(crate::display_format::display_won)
        .unwrap_or_else(|| "미등록".to_owned())
}
fn combination_contents(record:&Value,products:&[Value])->Option<Vec<Vec<String>>>{
    let (origin,parts)=text(record,"key").split_once('|')?;
    if origin.is_empty(){return None;}
    let mut result=Vec::new();
    for part in parts.split('|'){
        let (sku,count)=part.rsplit_once(':')?;
        let (pid,vid)=sku.split_once('@')?;
        let quantity=count.parse::<i64>().ok().filter(|n|*n!=0)?;
        if pid.is_empty()||vid.is_empty()||vid.contains('@'){return None;}
        let label=products.iter().find(|p|text(p,"id")==pid)
            .map(|p|{
                let name=text(p,"name").trim();
                let option=rows(&p["variants"]).iter().find(|v|text(v,"id")==vid)
                    .map(|v|variant_label(p,v)).unwrap_or_default();
                match (name.is_empty(),option.is_empty()){
                    (false,false)=>format!("{name} / {option}"),
                    (false,true)=>name.to_owned(),
                    _=>"상품명 미확인".to_owned(),
                }
            }).unwrap_or_else(||"등록 상품을 찾을 수 없음".to_owned());
        result.push(vec![label,format!("{quantity}개")]);
    }
    Some(result)
}

fn combination_status(current:Option<bool>)->&'static str{
    match current{
        Some(true)=>"자동 운임 추천에 사용 가능",
        Some(false)=>"과거 이력",
        None=>"운임 기준 조회 중",
    }
}

fn freight_korea_datetime(value:&str,format:&str)->Option<String>{
    chrono::DateTime::parse_from_rfc3339(value).ok().map(|date|
        date.with_timezone(&chrono::FixedOffset::east_opt(9*3600).expect("KST"))
            .format(format).to_string())
}

fn group_name<'a>(groups: &'a [Value], id: &str) -> &'a str {
    groups.iter().find(|g| active(g) && text(g, "id") == id)
        .map(|g| text(g, "name")).unwrap_or("그룹 미지정")
}

/// The read-only tariff summary is derived from the group's effective Rust
/// record, never independently recomputed at the product level.
 fn group_bundle_summary(rule: &Value) -> String {
    if rule["maxConfirmed"] == true {
        rule["maxBundle"].as_i64()
            .map(|n| format!("{n}개"))
            .unwrap_or_else(|| "확인 필요".to_owned())
    } else {
        "확인 필요".to_owned()
    }
}
/// Read-only membership projection from the SAME registered product records
/// used by 배송 그룹 편성. Never infer membership from tariff data or the
/// previous group version. The join key is the persisted shippingGroupId.
fn group_product_labels(products:&[&Value])->BTreeMap<String,Vec<String>>{
    let mut result:BTreeMap<String,Vec<String>>=BTreeMap::new();
    for product in products {
        let group_id=text(product,"shippingGroupId");
        if group_id.is_empty(){continue;}
        let model=model_label(text(product,"name"));
        let subtitle=text(product,"subtitle").trim();
        let name=if subtitle.is_empty()||subtitle==text(product,"name"){
            model.to_owned()
        }else{
            format!("{model} / {subtitle}")
        };
        let label=if name.trim().is_empty(){
            text(product,"code").to_owned()
        }else{name};
        if label.trim().is_empty(){continue;}
        result.entry(group_id.to_owned()).or_default().push(label);
    }
    for names in result.values_mut(){
        names.sort_by_cached_key(|name|name.to_lowercase());
    }
    result
}

/// The same membership labels as the management table, restricted to the
/// opened group. The existing projection cache is invalidated on publication.
fn rate_editor_members(
    cache:&mut crate::screen_refresh::ViewProjectionCache<String,Vec<String>>,
    state:Option<&Value>,group_id:Option<&str>
)->Option<Arc<Vec<String>>>{
    let group_id=group_id?;
    let state=state?;
    Some(cache.get(group_id.to_owned(),||{
        let shipping=&state["shipping"];
        let Some(group)=rows(&shipping["groups"]).iter().find(|g|text(g,"id")==group_id&&active(g))else{return Vec::new();};
        let origin=bando_data_access::shipping_group_origin(group);
        let products=rows(&state["products"]).iter().filter(|product|registered_product(product)&&
            bando_data_access::shipping_group_id_at(product,shipping,origin)==group_id)
            .map(|product|{
                let mut projected=product.clone(); projected["shippingGroupId"]=json!(group_id); projected
            }).collect::<Vec<_>>();
        group_product_labels(&products.iter().collect::<Vec<_>>()).remove(group_id).unwrap_or_default()
    }))
}

/// Fit as many actual product names as possible on the unwrapped table row.
/// Any remainder is explicitly counted. Hover shows the COMPLETE membership
/// list rather than a truncated cell string. The estimate uses egui's exact
/// 16pt management-cell glyph metrics, never character counts.
struct RateEditor {
    id: String,
    name: String,
    original_name: String,
    original: Value,
    max_bundle: Option<i64>,
    max_bundle_text: String,
    fees: BTreeMap<i64, String>,
    notes: String,
    error: Option<String>,
    ask_discard: bool,
    product: bool,
}
impl RateEditor {
    fn new(id:&str,name:&str,rule:&Value)->Self {
        let fees=Self::confirmed_fees(rule).into_iter()
            .map(|(count,amount)|(count,amount.to_string())).collect();
        let max_bundle=rule["maxBundle"].as_i64();
        let mut editor=Self{
            id:id.to_owned(),name:name.to_owned(),original_name:name.to_owned(),original:rule.clone(),
            max_bundle,max_bundle_text:max_bundle.map(|n|n.to_string()).unwrap_or_default(),
            fees,notes:text(rule,"notes").to_owned(),
            error:None,ask_discard:false,product:false
        };
        editor.ensure_fee_rows();
        editor
    }
    fn new_product(id:&str,name:&str,rule:&Value)->Self {
        let mut editor=Self::new(id,name,rule);
        editor.product=true;
        editor
    }
    fn confirmed_fees(rule:&Value)->BTreeMap<i64,i64>{
        rule["fees"].as_object().into_iter().flatten().filter_map(|(key,value)|{
            Some((key.parse::<i64>().ok()?,value.as_i64()?))
        }).collect()
    }
    fn visible_count(&self)->usize{
        self.max_bundle.unwrap_or(0)
            .clamp(0,bando_data_access::shipping_action::MAX_BUNDLE_QUANTITY) as usize
    }
    fn ensure_fee_rows(&mut self){
        for count in 1..=self.visible_count() as i64{
            self.fees.entry(count).or_default();
        }
    }
    fn sync_max_bundle(&mut self){
        self.max_bundle=self.max_bundle_text.trim().parse::<i64>().ok();
        // Keep hidden drafts until save, so decreasing and increasing the
        // quantity again during the same edit never destroys entered fees.
        self.ensure_fee_rows();
    }
    fn active_fee(&self,count:i64)->bool{
        self.max_bundle.is_none_or(|max|count<=max)
    }
    fn dirty(&self)->bool{(!self.product&&self.name!=self.original_name)||self.rate_dirty()}
    fn rate_dirty(&self)->bool{
        if self.original["maxBundle"].as_i64()!=self.max_bundle
            || text(&self.original,"notes")!=self.notes {return true;}
        let old=Self::confirmed_fees(&self.original);
        let new=self.fees.iter().filter(|(count,_)|self.active_fee(**count))
            .filter_map(|(count,value)|crate::input::parse_money_input(value)
                .map(|amount|(*count,amount))).collect::<BTreeMap<_,_>>();
        old!=new
    }
    fn write_action(&self)->Result<(String,Value),String>{
        if !self.product&&self.name!=self.original_name{
            let name=self.name.trim();
            if name.is_empty(){return Err("배송 그룹명을 입력하세요.".into());}
            let mut data=json!({"groupId":self.id,"name":name});
            if self.rate_dirty(){data["rule"]=self.draft()?;}
            return Ok(("edit_group".into(),data));
        }
        let rule=self.draft()?;
        let operation=if self.product {"save_product_rule"}else{"save_group_rule"};
        let data=if self.product {
            json!({"productId":self.id,"rule":rule})
        }else{
            json!({"groupId":self.id,"rule":rule})
        };
        Ok((operation.to_owned(),data))
    }
    fn draft(&self)->Result<Value,String>{
        let mut rule=self.original.clone();
        rule["maxBundle"]=self.max_bundle.map_or(Value::Null,|v|json!(v));
        rule["notes"]=json!(self.notes);
        let mut fees=serde_json::Map::new();
        for (count,amount) in &self.fees {
            if !self.active_fee(*count){continue;}
            let raw=amount.trim();
            if self.max_bundle.is_none() && raw.is_empty(){continue;}
            let value=if raw.is_empty() {
                Value::Null
            }else{
                let amount=crate::input::parse_money_input(raw)
                    .ok_or("올바른 운임을 입력하세요.")?;
                if !(0..=9_007_199_254_740_991).contains(&amount){
                    return Err("올바른 운임을 입력하세요.".into());
                }
                json!(amount)
            };
            fees.insert(count.to_string(),value);
        }
        rule["fees"]=Value::Object(fees);
        Ok(rule)
    }
}

#[cfg(test)]
#[test]
fn freight_group_and_combination_cell_click_opens_existing_record(){
    use crate::ui_test_support::{test_context,TRACE};
    let groups=vec![json!({"id":"g","name":"검증 그룹","current":{"maxBundle":2,"maxConfirmed":true}})];
    let projection=json!({"editableRules":{"g":{"maxBundle":2,"fees":{"1":3000,"2":4000},"notes":""}},
        "currentCombinations":{"c":true}});
    let shipping=json!({"combinations":[{"id":"c","description":"검증 조합","charge":3000,"actual":2800}]});
    for history in [false,true]{
        let ctx=test_context();
        let screen=egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1500.0,900.0));
        let mut editor=None;
        let mut exception=None;
        let mut create=false;
        let mut rate_sort=None;
        let mut history_sort=None;
        let mut search=String::new();
        let mut error=None;
        let mut render=|events:Vec<egui::Event>|{
            TRACE.with(|trace|*trace.borrow_mut()=Some(Vec::new()));
            let _=ctx.run(egui::RawInput{screen_rect:Some(screen),events,..Default::default()},|ctx|{
                egui::CentralPanel::default().show(ctx,|ui|{
                    if history{
                        FreightManager::show_history(ui,&shipping,&projection,&mut exception,&mut history_sort,"FACTORY",true,&mut false);
                    }else{
                        FreightManager::show_rates(ui,&groups,&[],&projection,&mut create,&mut editor,
                            &mut rate_sort,&mut search,&mut error,true);
                    }
                });
            });
            TRACE.with(|trace|trace.borrow_mut().take()).unwrap().into_iter()
                .find(|(name,_)|*name=="data row").map(|(_,rect)|rect)
        };
        let mut rect=egui::Rect::NOTHING;
        for _ in 0..4{rect=render(vec![]).expect("existing freight row");}
        let point=egui::pos2(rect.left()+40.0,rect.center().y);
        render(vec![egui::Event::PointerMoved(point)]);
        for pressed in [true,false]{
            render(vec![egui::Event::PointerMoved(point),egui::Event::PointerButton{
                pos:point,button:egui::PointerButton::Primary,pressed,modifiers:egui::Modifiers::NONE
            }]);
        }
        drop(render);
        if history{assert_eq!(exception,Some(("c".into(),"3000".into())));}
        else{assert_eq!(editor.as_ref().map(|e|e.id.as_str()),Some("g"));}
    }
}
#[cfg(test)]
#[test]
fn group_and_combination_tables_open_details_without_action_columns(){
    let source=include_str!("freight_manager.rs");
    let rate=source.split("\n    fn show_rates(").nth(1).unwrap().split("\n    fn rate_dialog(").next().unwrap();
    let history=source.split("\n    fn show_history(").nth(1).unwrap().split("\nfn group_history_fee_summary(").next().unwrap();
    assert!(rate.contains("\"그룹명\",\"묶음 한도\",\"소속 상품\""));
    assert!(rate.contains("freight-group-detail"));
    assert!(history.contains("\"조합\",\"청구 운임\",\"발생 운임\",\"기준\""));
    assert!(history.contains("freight-history-detail"));
    for table in [rate,history]{assert!(!table.contains("show_management_menu("));}
}
#[cfg(test)]
#[test]
fn group_editor_renames_and_changes_rates_in_one_command(){
    let rule=json!({"maxBundle":1,"fees":{"1":2900},"notes":""});
    let mut editor=RateEditor::new("g","old",&rule);
    assert!(!editor.dirty());
    editor.name="new".into();
    let (action,data)=editor.write_action().unwrap();
    assert_eq!(action,"edit_group");
    assert_eq!(data,json!({"groupId":"g","name":"new"}));
    editor.fees.insert(1,"3500".into());
    let (action,data)=editor.write_action().unwrap();
    assert_eq!(action,"edit_group");
    assert_eq!(data["name"],"new");
    assert_eq!(data["rule"]["fees"]["1"],3500);
    editor.name.clear();
    assert!(editor.write_action().is_err());
}
#[cfg(test)]
#[test]
fn rate_editor_generates_ranges_preserves_drafts_and_saves_only_active_counts(){
    let rule=json!({"maxBundle":4,"fees":{"1":2900,"2":3600,"4":4750},"notes":""});
    let mut editor=RateEditor::new("g","test",&rule);
    assert_eq!(editor.visible_count(),4);
    assert_eq!(editor.fees[&3],"");
    assert!(!editor.dirty());
    editor.max_bundle_text="12".into();
    editor.sync_max_bundle();
    assert_eq!(editor.visible_count(),12);
    assert_eq!(editor.fees[&4],"4750");
    assert_eq!(editor.draft().unwrap()["fees"]["12"],Value::Null);
    editor.fees.insert(12,"9000".into());
    editor.max_bundle_text="2".into();
    editor.sync_max_bundle();
    let draft=editor.draft().unwrap();
    assert_eq!(draft["fees"]["2"],3600);
    assert!(draft["fees"].get("4").is_none());
    assert!(draft["fees"].get("12").is_none());
    editor.max_bundle_text="12".into();
    editor.sync_max_bundle();
    assert_eq!(editor.fees[&12],"9000");
    assert_eq!(editor.draft().unwrap()["fees"]["12"],9000);
}

struct AmountTariffEditor {
    id:Option<String>,
    name:String,
    threshold:String,
    fee:String,
    original:Option<bando_data_access::native_rules::amount_freight::AmountTariff>,
    confirm_delete:bool,
}
impl AmountTariffEditor {
    fn new(id:&str,name:&str,original:bando_data_access::native_rules::amount_freight::AmountTariff)->Self{
        Self{id:Some(id.into()),name:name.into(),threshold:original.free_threshold.to_string(),fee:original.base_fee.to_string(),original:Some(original),confirm_delete:false}
    }
    fn create()->Self{Self{id:None,name:String::new(),threshold:String::new(),fee:String::new(),original:None,confirm_delete:false}}
    fn rule(&self)->Option<Value>{
        let threshold=crate::input::parse_money_input(&self.threshold)?;
        let fee=crate::input::parse_money_input(&self.fee)?;
        if self.name.trim().is_empty()||self.original.is_some_and(|old|threshold==old.free_threshold&&fee==old.base_fee){return None;}
        Some(json!({"freeThreshold":threshold,"baseFee":fee}))
    }
    fn dirty(&self)->bool{
        self.original.is_some_and(|old|crate::input::parse_money_input(&self.threshold)!=Some(old.free_threshold)||crate::input::parse_money_input(&self.fee)!=Some(old.base_fee))
    }
    fn action(&self,rule:Value)->(String,Value){
        match &self.id{
            Some(id)=>("save_amount_tariff".into(),json!({"tariffId":id,"rule":rule})),
            None=>("create_amount_tariff".into(),json!({"name":self.name.trim(),"rule":rule})),
        }
    }
}

pub struct FreightManager {
    tab: FreightTab,
    tab_snapshots:crate::view_state::NavigationSnapshots<3>,
    gateway: Arc<dyn BandoGateway>,
    write_receiver: Option<Receiver<Result<Value,String>>>,
    write_action: Option<String>,
    notice: Option<String>,
    pending: BTreeMap<String,String>,
    selected: BTreeSet<String>,
    bulk_group: Option<String>,
    bulk_feedback: Option<String>,
    new_name: String,
    dispatch_location:String,
    create_group_open: bool,
    delete_target: Option<String>,
    rate_editor: Option<RateEditor>,
    basis_target: Option<BasisChooser>,
    amount_editor: Option<AmountTariffEditor>,
    exception_target: Option<(String,String)>,
    product_reset_target: Option<String>,
    requested_tab: Option<FreightTab>,
    saving_for_tab: bool,
    refresh_job: crate::screen_refresh::ReadRefresh<(Value,Value)>,
    deferred_refresh: Option<(Value,Value)>,
    state: Option<Value>,
    display_cache:crate::screen_refresh::ViewProjectionCache<String,(Vec<Value>,Vec<Value>,ProductCategoryPaths,usize)>,
    rate_members_cache:crate::screen_refresh::ViewProjectionCache<String,Vec<String>>,
    assignment_cache:crate::screen_refresh::ViewProjectionCache<(String,String,Option<FreightSort>),Vec<usize>>,
    projection: Option<Value>,
    error: Option<String>,
    search: String,
    group_filter: String,
    sort: Option<FreightSort>,
    rate_sort: Option<RateSort>,
    rate_search: String,
    history_sort: Option<HistorySort>,
}
/// Short-lived reception session; never shares an unsaved management-tab
/// draft. The renderer and revision-checked writer are exactly the same.
pub(crate) struct ReceptionRateEditor{
    manager:FreightManager,
    target:Value,
    initialized:bool,
}
impl ReceptionRateEditor{
    pub(crate) fn new(gateway:Arc<dyn BandoGateway>,ctx:egui::Context,target:Value)->Self{
        Self{manager:FreightManager::new(gateway,ctx),target,initialized:false}
    }

    /// None = open; Some(false) = cancelled; Some(true) = verified master save.
    pub(crate) fn show(&mut self,ctx:&egui::Context,area:egui::Rect)->Option<bool>{
        let manager=&mut self.manager;
        let was_writing=manager.busy();
        manager.poll(ctx.clone());
        if self.initialized&&manager.rate_editor.is_none(){
            return Some(manager.notice.is_some());
        }
        if !self.initialized&&manager.state.is_some()&&manager.error.is_none(){
            self.initialized=true;
            if let Err(error)=manager.open_reception_target(&self.target){
                manager.error=Some(error);
                self.initialized=false;
            }
        }
        if manager.rate_editor.is_none(){
            let mut close=false;
            crate::popup::modal_backdrop(ctx,"freight-reception-loading-backdrop",false);
            crate::popup::modal_window(ctx,"운임 기준 설정","freight-reception-loading",area)
                .min_width(crate::popup::modal_bounded_content_width(area.width(),340.0))
                .show(ctx,|modal|{
                    crate::popup::modal_flow_workspace(modal,|workspace|{
                        close=workspace.header("운임 기준 설정","닫기",true);
                        workspace.body_region(|body|{
                            body.add(egui::Label::new(typography::body(
                                manager.error.as_deref().unwrap_or("운임 기준을 불러오는 중입니다.")
                            )).wrap());
                        });
                    });
                });
            return if close{Some(false)}else{None};
        }
        let enabled=manager.gateway.shipping_write_enabled()&&!manager.refresh_job.required()&&!manager.busy();
        let writing=manager.busy();
        if was_writing&&!writing&&manager.error.is_some(){
            if let Some(editor)=manager.rate_editor.as_mut(){editor.ask_discard=false;}
        }
        crate::floating_notice::sync(ctx,"freight.error","freight.action",
            crate::floating_notice::Tone::Error,manager.error.as_deref());
        let editor=manager.rate_editor.as_mut().expect("open rate editor");
        let members=rate_editor_members(&mut manager.rate_members_cache,manager.state.as_ref(),
            (!editor.product).then_some(editor.id.as_str()));
        let mut action=None;
        let (close,_)=FreightManager::render_rate_editor(ctx,area,editor,
            members.as_deref().map(Vec::as_slice).unwrap_or(&[]),enabled,writing,false,&mut action);
        if close{return Some(false);}
        if let Some((kind,data))=action{manager.write(kind,data,ctx.clone());}
        None
    }
}

impl FreightManager {
    fn fetch(refresh:&mut crate::screen_refresh::ReadRefresh<(Value,Value)>,
        gateway:Arc<dyn BandoGateway>,ctx:egui::Context){
        refresh.submit_required(ctx,move||management_queries::load_freight(gateway.as_ref()));
    }
    pub fn refresh(&mut self,ctx:egui::Context) {
        if !self.busy() && !self.dirty()
            && !self.has_other_modal() && !self.has_rate_modal() {
            self.error=None;
            self.notice=None;
            self.deferred_refresh=None;
            // Re-entry supersedes a read begun before leaving the page.
            Self::fetch(&mut self.refresh_job,Arc::clone(&self.gateway),ctx);
        }
    }
    fn refresh_after_conflict(&mut self,ctx:egui::Context) {
        // Keep local drafts while loading the authoritative newer revision.
        // Never reissue the failed write automatically.
        self.deferred_refresh=None;
        Self::fetch(&mut self.refresh_job,Arc::clone(&self.gateway),ctx);
    }
    pub fn new(gateway: Arc<dyn BandoGateway>, ctx: egui::Context) -> Self {
        let mut refresh_job=crate::screen_refresh::ReadRefresh::default();
        Self::fetch(&mut refresh_job,Arc::clone(&gateway),ctx);
        Self {
            tab: FreightTab::Groups,
            tab_snapshots:crate::view_state::NavigationSnapshots::new(0),
            gateway,
            write_receiver: None,
            write_action: None,
            notice: None,
            pending: BTreeMap::new(),
            selected: BTreeSet::new(),
            bulk_group: None,
            bulk_feedback: None,
            new_name: String::new(),
            dispatch_location:"FACTORY".into(),
            create_group_open: false,
            delete_target: None,
            rate_editor: None,
            basis_target: None,
            amount_editor: None,
            exception_target: None,
            product_reset_target: None,
            requested_tab: None,
            saving_for_tab: false,
            refresh_job,
            deferred_refresh: None,
            state: None,
            display_cache:Default::default(),assignment_cache:Default::default(),
            rate_members_cache:Default::default(),
            projection: None,
            error: None,
            search: String::new(),
            group_filter: String::new(),
            sort: None,
            rate_sort: None,
            rate_search: String::new(),
            history_sort: None,
        }
    }

    /// The fresh master snapshot must match the button's product and group.
    fn open_reception_target(&mut self,target:&Value)->Result<(),String>{
        let state=self.state.as_ref().ok_or("운임 기준을 읽지 못했습니다.")?;
        let projection=self.projection.as_ref().ok_or("운임 기준을 읽지 못했습니다.")?;
        let pid=text(target,"productId");
        let product=rows(&state["products"]).iter().find(|p|text(p,"id")==pid&&bando_data_access::selectable_product(p))
            .ok_or("상품을 찾을 수 없습니다. 확인할 내용을 다시 확인하세요.")?;
        let origin=target["origin"].as_str().unwrap_or_else(||text(product,"origin"));
        let gid=bando_data_access::shipping_group_id_at(product,&state["shipping"],origin);
        if gid!=text(target,"groupId"){
            return Err("배송 그룹 소속이 변경되었습니다. 확인할 내용을 다시 확인하세요.".into());
        }
        let editor=if gid.is_empty(){
            let initial=if let Some(rule)=projection["productViews"][pid]["editableRule"].as_object(){
                Value::Object(rule.clone())
            }else{
                let result=self.gateway.execute(ReadOperation::DefaultProductRule,
                    json!({"action":"default_product_rule","versionId":"unsaved",
                        "now":chrono::Utc::now().to_rfc3339()}))?;
                result.get("rule").filter(|rule|rule.is_object()).cloned()
                    .ok_or("기본 운임 기준을 읽지 못했습니다.")?
            };
            RateEditor::new_product(pid,text(product,"name"),&initial)
        }else{
            let group=rows(&state["shipping"]["groups"]).iter()
                .find(|g|text(g,"id")==gid&&active(g)).ok_or("배송 그룹을 찾을 수 없습니다.")?;
            let rule=projection["editableRules"].get(gid).filter(|rule|rule.is_object())
                .ok_or("그룹 운임 기준을 읽지 못했습니다.")?;
            RateEditor::new(gid,text(group,"name"),rule)
        };
        self.rate_editor=Some(editor);
        Ok(())
    }

    fn pending_changes(&self)->serde_json::Map<String,Value>{
        let mut updates=serde_json::Map::new();
        let Some(state)=self.state.as_ref() else {return updates;};
        let Some(products)=state["products"].as_array() else {return updates;};
        for (id,group) in &self.pending {
            if let Some(product)=products.iter().find(|p|text(p,"id")==id.as_str()){
                if bando_data_access::shipping_group_id_at(product,&state["shipping"],&self.dispatch_location)!=group.as_str(){
                    updates.insert(id.clone(),json!(group));
                }
            }
        }
        updates
    }
    pub fn dirty(&self)->bool{
        !self.pending_changes().is_empty() || !self.new_name.trim().is_empty() ||
            self.rate_editor.as_ref().is_some_and(|editor|editor.dirty())
    }
    pub fn busy(&self)->bool{self.write_receiver.is_some()}
    pub fn can_save_dirty(&self)->bool{
        self.gateway.shipping_write_enabled() && !self.refresh_job.required() && !self.busy() &&
            self.new_name.trim().is_empty() &&
            (self.rate_editor.as_ref().is_some_and(|editor|editor.dirty()) ||
                !self.pending_changes().is_empty())
    }
    fn has_other_modal(&self)->bool{
        self.create_group_open || self.amount_editor.is_some() ||
            self.delete_target.is_some() || self.basis_target.is_some() ||
            self.exception_target.is_some() ||
            self.product_reset_target.is_some()
    }
    pub fn blocks_navigation(&self)->bool{
        self.busy() || self.has_other_modal() || self.requested_tab.is_some()
    }
    pub fn has_rate_modal(&self)->bool{self.rate_editor.is_some()}
    pub fn last_error(&self)->Option<&str>{self.error.as_deref()}

    pub(crate) fn suspend_navigation(&mut self,now:std::time::Instant){self.tab_snapshots.suspend(now);}
    fn sync_tab_navigation(&mut self){
        if !self.tab_snapshots.visit(self.tab as usize,std::time::Instant::now()){return;}
        match self.tab{
            FreightTab::Groups=>{self.search.clear();self.group_filter.clear();self.sort=None;}
            FreightTab::Rates=>{self.rate_search.clear();self.rate_sort=None;}
            FreightTab::History=>{self.history_sort=None;}
        }
    }
    pub(crate) fn reset_navigation(&mut self){
        if self.dirty()||self.blocks_navigation(){return;}
        self.tab=FreightTab::Groups;self.tab_snapshots=crate::view_state::NavigationSnapshots::new(0);
        self.search.clear();self.group_filter.clear();
        self.sort=None;self.rate_sort=None;self.rate_search.clear();self.history_sort=None;
        self.selected.clear();self.bulk_group=None;self.bulk_feedback=None;
    }
    pub fn discard_drafts(&mut self){
        self.pending.clear();
        self.selected.clear();
        self.bulk_group=None;
        self.bulk_feedback=None;
        self.new_name.clear();
        self.create_group_open=false;
        self.rate_editor=None;
        self.delete_target=None;
        self.basis_target=None;
        self.amount_editor=None;
        self.exception_target=None;
        self.product_reset_target=None;
        self.requested_tab=None;
        self.saving_for_tab=false;
    }
    pub fn save_pending(&mut self, ctx:egui::Context)->bool{
        if self.busy() ||
            self.rate_editor.as_ref().is_some_and(|editor|editor.dirty()) ||
            !self.new_name.trim().is_empty(){
            return false;
        }
        let changes=self.pending_changes();
        if changes.is_empty(){return true;}
        self.write("assign_products".into(),json!({"assignments":changes}),ctx);
        self.busy()
    }
    pub fn save_dirty(&mut self,ctx:egui::Context)->bool{
        if !self.can_save_dirty(){return false;}
        if let Some(editor)=self.rate_editor.as_mut().filter(|editor|editor.dirty()){
            match editor.write_action(){
                Ok((action,payload))=>{
                    self.write(action,payload,ctx);
                    self.busy()
                }
                Err(message)=>{
                    editor.error=Some(message.clone());
                    self.error=Some(message);
                    false
                }
            }
        }else{
            self.save_pending(ctx)
        }
    }

    fn publish_snapshot(&mut self,state:Value,projection:Value){
        self.state=Some(state);
        self.projection=Some(projection);
        self.display_cache.invalidate();
        self.assignment_cache.invalidate();
        self.rate_members_cache.invalidate();
        self.refresh_job.verified();
        self.error=None;
    }

    fn accept_refresh(&mut self,state:Value,projection:Value)->Result<(),String>{
        let incoming=state["revision"].as_u64().ok_or("운임 조회 리비전 누락")?;
        let current=self.state.as_ref().and_then(|s|s["revision"].as_u64());
        if current.is_some_and(|r|incoming<r){
            // Do not unlock the editor on an obsolete response.
            return Err("이전 운임 조회 결과입니다. 최신 정보를 다시 조회하세요.".into());
        }
        if self.state.is_some() && (self.busy()||self.dirty()||self.has_other_modal()||self.has_rate_modal()){
            self.refresh_job.require();
            self.deferred_refresh=Some((state,projection));
        }else{
            self.publish_snapshot(state,projection);
        }
        Ok(())
    }

    fn poll(&mut self,ctx:egui::Context) {
        match self.refresh_job.poll(){
            Some(Ok((state,projection)))=>{
                if let Err(error)=self.accept_refresh(state,projection){self.error=Some(error);}
            }
            Some(Err(error))=>self.error=Some(error),
            None=>{}
        }
        if !self.busy()&&!self.dirty()&&!self.has_other_modal()&&!self.has_rate_modal(){
            if let Some((state,projection))=self.deferred_refresh.take(){
                if let Err(error)=self.accept_refresh(state,projection){self.error=Some(error);}
            }
        }
        if let Some(receiver)=self.write_receiver.as_ref(){
            match receiver.try_recv(){
                Ok(Ok(result))=>{
                    if result["state"].is_object() && result["projection"].is_object(){
                        // A verified write supersedes reads started before it.
                        self.refresh_job.cancel();
                        self.deferred_refresh=None;
                        self.publish_snapshot(result["state"].clone(),result["projection"].clone());
                        self.error=None;
                        let action=self.write_action.take().unwrap_or_default();
                        self.notice=Some(match action.as_str(){
                            "create_group"=>"새 배송 그룹을 등록했습니다.",
                            "rename_group"=>"배송 그룹명을 변경했습니다.",
                            "edit_group"=>"배송 그룹 변경사항을 저장했습니다.",
                            "delete_group"=>"그룹을 삭제하고 과거 운임 기록을 보존했습니다.",
                            "assign_products"=>"배송 그룹 지정을 저장했습니다.",
                            "save_group_rule"=>"운임표를 저장했습니다. 변경 전 기준은 이력으로 보존됩니다.",
                            "save_product_rule"=>"기본 운임을 저장했습니다. 이전 기준은 이력으로 보존합니다.",
                            "reset_product_freight_rule"=>"새 운임 기준을 시작했습니다. 확인된 운임을 다시 입력하세요.",
                            "create_dispatch_basis"=>"새 운임 기준을 만들었습니다.",
                            "apply_dispatch_basis"=>"선택한 운임 기준을 적용했습니다.",
                            "revise_combination"=>"새 예외 운임을 저장하고 이전 값을 이력으로 보존했습니다.",
                            _=>"운임 변경사항을 저장했습니다."
                        }.into());
                        match action.as_str(){
                            "create_group"=>{
                                self.new_name.clear();

                                self.create_group_open=false;
                            },
                            "delete_group"=>{self.delete_target=None;self.rate_editor=None;},
                            "assign_products"=>{
                                self.pending.clear();
                                self.selected.clear();
                                self.bulk_group=None;
                                self.bulk_feedback=None;
                            }
                            "edit_group"|"save_group_rule"|"save_product_rule"=>self.rate_editor=None,
                            "reset_product_freight_rule"=>self.product_reset_target=None,
                            "apply_dispatch_basis"=>self.basis_target=None,
                            "save_amount_tariff"|"create_amount_tariff"|"set_amount_tariff_active"|"delete_amount_tariff"=>self.amount_editor=None,
                            "revise_combination"=>self.exception_target=None,
                            _=>{}
                        }
                        if self.saving_for_tab{
                            if !self.dirty(){
                                self.rate_editor=None;
                                if let Some(target)=self.requested_tab.take(){
                                    self.tab=target;
                                }
                                self.saving_for_tab=false;
                            }
                        }
                    }else{
                        self.error=Some("운임은 저장했지만 화면을 갱신하지 못했습니다.\n운임을 다시 조회해 주세요.".into());
                    }
                    self.write_receiver=None;
                }
                Ok(Err(error))=>{
                    let conflict=error.contains("다른 작업에서 데이터가 수정되었습니다.")||
                        (matches!(self.write_action.as_deref(),Some("save_amount_tariff"|"create_amount_tariff"|"set_amount_tariff_active"|"delete_amount_tariff"|
                            "create_dispatch_basis"|"apply_dispatch_basis"))&&error.contains("운임 기준 또는 배송 그룹 구성이 변경되었습니다."));
                    self.error=Some(if conflict {
                        "운임 책정 기준이 변경되었습니다.\n편집을 취소한 후 다시 시도해 주세요.".into()
                    }else{error});
                    self.write_receiver=None;
                    self.write_action=None;
                    self.saving_for_tab=false;
                    if conflict {
                        self.refresh_after_conflict(ctx);
                    }
                }
                Err(TryRecvError::Disconnected)=>{
                    self.error=Some("운임 저장 여부를 확인할 수 없습니다.\n운임을 다시 조회해 주세요.".into());
                    self.write_receiver=None;
                    self.write_action=None;
                    self.saving_for_tab=false;
                }
                Err(TryRecvError::Empty)=>{}
            }
        }
    }

    fn write(&mut self, action: String, mut data: Value, ctx:egui::Context) {
        if self.refresh_job.required() || self.write_receiver.is_some() || !self.gateway.shipping_write_enabled(){
            return;
        }
        if matches!(action.as_str(),"assign_products"|"create_group"){
            data["dispatchLocationId"]=json!(self.dispatch_location);
        }
        crate::floating_notice::dispatch_pointer(&ctx,"freight.action");
        let Some(revision)=self.state.as_ref()
            .and_then(|s|s["revision"].as_u64()) else {
                self.error=Some("최신 운임을 불러오지 못했습니다. 다시 조회해 주세요.".into());
                return;
            };
        if let Some(state)=self.state.as_ref(){
            data["expectedScope"]=json!(bando_data_access::management_scope_token(state,"shipping"));
        }
        let gateway=Arc::clone(&self.gateway);
        let requested=action.clone();
        let (sender,receiver)=mpsc::channel();
        self.write_action=Some(action);
        self.notice=None;
        self.error=None;
        self.write_receiver=Some(receiver);
        std::thread::spawn(move||{
            let result=gateway.mutate_shipping(revision,&requested,data);
            let _=sender.send(result);
            ctx.request_repaint();
        });
    }

    pub fn show_page(&mut self, ui: &mut Ui) {
        let page_origin_y=ui.cursor().top();
        let work_area=ui.max_rect().intersect(ui.clip_rect());
        // Non-floating, always legible scrollbar geometry for every freight
        // management tab. This is scoped to the freight page, not global nav.
        crate::scrollbar::apply_management_scroll_role(ui,crate::scrollbar::ManagementScrollRole::Standard);
        self.poll(ui.ctx().clone());
        crate::floating_notice::sync(
            ui.ctx(),"freight.result","freight.action",
            crate::floating_notice::Tone::Success,self.notice.as_deref()
        );
        crate::floating_notice::sync(
            ui.ctx(),"freight.error","freight.action",
            crate::floating_notice::Tone::Error,self.error.as_deref()
        );
        if self.saving_for_tab && !self.busy() && self.dirty() &&
            !self.save_dirty(ui.ctx().clone()) {
            self.saving_for_tab=false;
        }
        // The workspace shell already provides 6pt above this page.
        // Add only the missing amount: heading top is 16pt below the
        // global navigation, not 16pt ON TOP of the shell's existing 6pt.
        let (selected_tab,_,_)=crate::ui_layout::management_page_header(ui,"운임 관리",&[
            (FreightTab::LABELS[0], self.tab == FreightTab::Groups, true),
            (FreightTab::LABELS[1], self.tab == FreightTab::Rates, true),
            (FreightTab::LABELS[2], self.tab == FreightTab::History, true),
        ],|heading|{
            settings_help::icon(heading,"운임 관리");
            {
                let options=self.state.as_ref().map(freight_dispatch_locations).unwrap_or_default();
                if !options.iter().any(|(id,_)|id==&self.dispatch_location)&&!options.is_empty(){
                    self.dispatch_location=options[0].0.clone();
                }
                let old=self.dispatch_location.clone();
                let caption=options.iter().find(|(id,_)|id==&old)
                    .map(|(_,name)|name.as_str()).unwrap_or("출고지");
                let can_switch=options.len()>1&&self.write_receiver.is_none()&&self.pending.is_empty()&&
                    !self.create_group_open&&self.rate_editor.is_none()&&self.delete_target.is_none()&&
                    self.product_reset_target.is_none()&&self.basis_target.is_none()&&
                    self.exception_target.is_none()&&!self.refresh_job.required();
                crate::dropdown::management_dropdown(heading,caption,theme::MANAGEMENT_FILTER_DROPDOWN_WIDTH,
                    can_switch,|choices|{
                        for (id,name) in &options{
                            crate::dropdown::management_dropdown_option(choices,&mut self.dispatch_location,id.clone(),name);
                        }
                    });
                if old!=self.dispatch_location{
                    self.selected.clear();
                    self.bulk_group=None;
                    self.bulk_feedback=None;
                    self.group_filter.clear();
                    self.assignment_cache.invalidate();
                }
            }
            if let Some(state)=self.state.as_ref(){
                let active=bando_data_access::dispatch_basis(&state["shipping"],&self.dispatch_location);
                heading.with_layout(egui::Layout::right_to_left(egui::Align::Center),|right|{
                    right.label(typography::caption(&format!("적용 중: 기준 {active}")));
                });
            }
        });
        if let Some(index) = selected_tab {
            if !self.has_other_modal() && !self.busy() &&
                self.requested_tab.is_none() {
                let next=FreightTab::ALL[index];
                if self.tab!=next {
                    if self.dirty() { self.requested_tab=Some(next); }
                    else {
                        self.rate_editor=None;
                        self.tab=next;
                    }
                }
            }
        }
        self.sync_tab_navigation();
        ui.push_id(("freight-navigation",self.tab as usize,self.tab_snapshots.epoch(self.tab as usize)),|ui|{
        let (Some(state), Some(projection)) = (self.state.as_ref(), self.projection.as_ref())
        else {
            // Initial loading/error state gets the SAME four KPI footprints
            // and principal-card top edge; only the real table contents await
            // the native state/projection. Never represent missing data as 0.
            crate::ui_layout::management_top_content(ui,|top|{
                top.horizontal_wrapped(|strip|{
                    crate::ui_layout::apply_spacing_role(strip,crate::ui_layout::SpacingRole::SummaryStrip);
                    for label in [
                        "등록 상품","그룹 지정 완료","그룹 미지정","배송 그룹"
                    ]{
                        crate::card::management_summary_card_with_state(strip,label,"—",theme::TextState::Pending);
                    }
                });
            });
            ui.add_space(theme::MANAGEMENT_AUXILIARY_BODY_GAP);
            crate::card::align_management_primary_card(ui,page_origin_y);
            crate::card::management_pending_primary_card(ui);
            return;
        };
        let display=self.display_cache.get(self.dispatch_location.clone(),||{
            let shipping=&state["shipping"];
            let groups:Vec<Value>=rows(&shipping["groups"]).iter().filter(|g|active(g)&&
                bando_data_access::shipping_group_origin(g)==self.dispatch_location).cloned().collect();
            // A view of the selected location, never a catalog write.
            let catalog:Vec<Value>=rows(&state["products"]).iter().filter(|p|registered_product(p))
                .map(|p|{
                    let mut projected=p.clone();
                    projected["shippingGroupId"]=json!(bando_data_access::shipping_group_id_at(p,shipping,&self.dispatch_location));
                    projected
                }).collect();
            let products:Vec<&Value>=catalog.iter().collect();
            let category_paths=ProductCategoryPaths::new(state,&products);
            let group_ids:HashSet<&str>=groups.iter().map(|g|text(g,"id")).collect();
            let assigned=products.iter().filter(|p|{
                let id=text(p,"shippingGroupId");
                !id.is_empty()&&group_ids.contains(id)
            }).count();
            (groups,catalog,category_paths,assigned)
        });
        let groups=&display.0;
        let products:Vec<&Value>=display.1.iter().collect();
        let category_paths=&display.2;
        let assigned=display.3;
        let shipping=&state["shipping"];
        {
            crate::ui_layout::management_top_content(ui,|top|{
                top.horizontal_wrapped(|strip|{
                    crate::ui_layout::apply_spacing_role(strip,crate::ui_layout::SpacingRole::SummaryStrip);
                    summary(strip,"등록 상품",products.len());
                    summary(strip,"그룹 지정 완료",assigned);
                    summary(strip,"그룹 미지정",products.len()-assigned);
                    summary(strip,"배송 그룹",groups.len());
                });
            });
            ui.add_space(theme::MANAGEMENT_AUXILIARY_BODY_GAP);
            crate::card::align_management_primary_card(ui,page_origin_y);
        }
        let enabled=self.gateway.shipping_write_enabled()&&!self.refresh_job.required()&&self.write_receiver.is_none()&&
            bando_data_access::active_dispatch_location(state,&self.dispatch_location);
        let mut action:Option<(String,Value)>=None;
        // The assignment tab owns its own scrollable *rows*. Do not wrap
        // the heading in a second page-wide vertical scroll, which previously
        // pushed the column headings offscreen with the product list.
        if self.tab == FreightTab::Groups {
            Self::show_groups(
                ui, &groups, &products, &category_paths, &mut self.assignment_cache,
                &mut self.search, &mut self.group_filter, &mut self.sort,
                &mut self.pending, &mut self.selected,
                &mut self.bulk_group, &mut self.bulk_feedback,
                &mut self.rate_editor, &mut self.product_reset_target,
                &mut self.error, &self.gateway, &projection["productViews"],
                &self.dispatch_location,enabled, &mut action
            );
        }else{
            match self.tab {
                // Management's table scrolls its rows only. A page-wide outer
                // scroll used to move the header away with the old duplicate list.
                FreightTab::Rates => Self::show_rates(
                    ui,&groups,&products,projection,
                    &mut self.create_group_open,&mut self.rate_editor,
                    &mut self.rate_sort,
                    &mut self.rate_search,&mut self.error,enabled
                ),
                FreightTab::History => {
                    let origin=&self.dispatch_location;
                    let mut open_basis=false;
                    if SHOW_PREVIOUS_GROUP_FREIGHT_HISTORY {
                        // Only a deliberately restored multi-card report may
                        // scroll the full page. This feature is currently off.
                        crate::ui_layout::management_scroll_page(
                            ui,("freight-management",self.tab as u8),|scroll|Self::show_history(
                                scroll,shipping,projection,
                                &mut self.exception_target,&mut self.history_sort,
                                origin,enabled,&mut open_basis
                            ));
                    }else{
                        // One visible table: its HEADER stays fixed and
                        // only virtual data rows scroll, as in assignment.
                        Self::show_history(
                            ui,shipping,projection,
                            &mut self.exception_target,&mut self.history_sort,
                            origin,enabled,&mut open_basis
                        );
                    }
                    if open_basis&&self.basis_target.is_none(){
                        let name=freight_dispatch_locations(state).into_iter()
                            .find(|(id,_)|id==origin).map(|(_,name)|name).unwrap_or_else(||origin.clone());
                        self.basis_target=Some(BasisChooser{origin:origin.clone(),name,
                            selected:bando_data_access::dispatch_basis(shipping,origin),periods:None});
                    }
                }
                FreightTab::Groups => {}
            }
        }
        if self.tab==FreightTab::Groups || self.tab==FreightTab::Rates {
            // Group rename/delete confirmations belong to the management
            // tab, while individual product reset stays on assignment.
            let area=ui.max_rect();
            let ctx=ui.ctx();
            let mut close_create=false;
            let mut close_delete=false;
            let mut close_product_reset=false;
            if self.tab==FreightTab::Rates && self.create_group_open {
                crate::popup::modal_backdrop(ctx,"freight-create-backdrop",false);
                let origin=crate::display_format::dispatch_location_label(&state["settings"],&self.dispatch_location);
                let decision=crate::popup::show_name_confirmation_with_fields(
                    ctx,area,"freight-create","배송 그룹 추가",
                    "배송 그룹명",&mut self.new_name,"그룹 이름 입력","배송 그룹 추가",self.write_receiver.is_none(),enabled,&["출고지"],|body|{
                        crate::popup::modal_labeled_row(body,"출고지",|row|{
                            crate::ui_primitives::form_value(row,&origin);
                        });
                    }
                );
                match decision{
                    crate::popup::ConfirmDecision::Cancel=>close_create=true,
                    crate::popup::ConfirmDecision::Confirm=>action=Some(("create_group".into(),json!({
                        "name":self.new_name.trim()
                    }))),
                    crate::popup::ConfirmDecision::Pending=>{}
                }
            }else if let Some(id)=self.delete_target.as_ref(){
                let affected=products.iter().copied().filter(|p|
                    bando_data_access::shipping_group_id_at(p,shipping,&self.dispatch_location)==id.as_str()).collect::<Vec<_>>();
                let name=group_name(&groups,id);
                crate::popup::modal_backdrop(ctx,"freight-delete-backdrop",false);
                let decision=crate::popup::show_delete_confirmation(
                    ctx,area,"freight-delete","배송 그룹 삭제",
                    if !affected.is_empty(){"상품 연결을 미지정으로 변경하고 삭제"}else{"그룹 삭제"},
                    self.write_receiver.is_none(),enabled,crate::popup::DeleteBody::Framed,|workspace|{
                let body_top=workspace.min_rect().top();
                crate::popup::modal_master_body_section(
                    workspace,"삭제 대상",|details|{
                    details.label(typography::section_heading(name));
                    if !affected.is_empty(){
                        details.add(egui::Label::new(typography::status(
                            "그룹을 삭제하면 연결된 상품의 배송 그룹이 미지정으로 변경됩니다.",
                            theme::selected_palette().border
                        )).wrap());
                        let height=crate::popup::modal_compact_table_height(
                            details,area.height(),body_top,affected.len(),10
                        );
                        crate::table::registry_table(
                            details,"freight-delete-affected-products",
                            ["연결 상품"],[240.0],height,affected.len(),|_|false,
                            |row,cells,index,_|{
                                let product=affected[index];
                                let first=rows(&product["variants"]).first();
                                let color=first.map(|v|variant_label(product,v))
                                    .unwrap_or_default();
                                let label=if color.is_empty(){
                                    model_label(text(product,"name")).to_owned()
                                }else{
                                    format!("{} / {}",model_label(text(product,"name")),color)
                                };
                                crate::table::registry_cell(
                                    row,cells[0],&label,
                                    typography::ManagementTableCellRole::ProductName,false,
                                    ("freight-delete-product",text(product,"id"))
                                );
                            }
                        );
                    }else{
                        details.label(typography::body(
                            "연결된 현재 상품이 없습니다. 과거 운임과 주문 기록은 보존합니다."
                        ));
                    }
                });
                    }
                );
                match decision{
                    crate::popup::ConfirmDecision::Cancel=>close_delete=true,
                    crate::popup::ConfirmDecision::Confirm=>action=Some(("delete_group".into(),json!({
                        "groupId":id,"detach":!affected.is_empty()
                    }))),
                    crate::popup::ConfirmDecision::Pending=>{}
                }
            }else if let Some(pid)=self.product_reset_target.as_ref(){
                crate::popup::modal_backdrop(ctx,"freight-reset-backdrop",false);
                crate::popup::show_decision_window(ctx,"운임 기준 변경","freight-product-reset",area,|dialog|{
                    crate::popup::decision_workspace(dialog,|decision|{
                        if decision.header("운임 기준 변경","취소",self.write_receiver.is_none()
                        ){close_product_reset=true;}
                        decision.body(|dialog|{
                            dialog.label(typography::body(
                                "이 상품의 새 운임 기준을 시작하고 이전 자동 추천을 중단할까요?"
                            ));
                        });
                        decision.actions(|bar|{
                            if crate::button::action(bar,"기준 변경",
                                theme::ButtonRole::Danger,enabled).clicked(){
                                action=Some(("reset_product_freight_rule".into(),
                                    json!({"productId":pid})));
                            }
                        });
                    });
                });
            }
            if close_create{
                self.create_group_open=false;
                self.new_name.clear();

            }
            if close_delete{self.delete_target=None;}
            if close_product_reset{self.product_reset_target=None;}
        }
        if self.rate_editor.is_some() || self.basis_target.is_some() ||
            self.tab==FreightTab::Rates {
            let area=ui.max_rect();
            let ctx=ui.ctx();
            let mut close_editor=false;
            let mut close_basis=false;
            let confirmation_open=self.delete_target.is_some()||self.basis_target.is_some();
            if let Some(editor)=self.rate_editor.as_mut().filter(|_|!confirmation_open){
                let members=rate_editor_members(&mut self.rate_members_cache,Some(state),
                    (!editor.product).then_some(editor.id.as_str()));
                let (close,request_delete)=Self::render_rate_editor(
                    ctx,area,editor,members.as_deref().map(Vec::as_slice).unwrap_or(&[]),
                    enabled,self.write_receiver.is_some(),true,&mut action);
                close_editor=close;
                if request_delete{self.delete_target=Some(editor.id.clone());}
            }else if let Some(target)=self.basis_target.as_mut(){
                close_basis=Self::show_basis_chooser(ctx,area,shipping,target,
                    enabled,self.write_receiver.is_some(),&mut action);
            }
            if close_editor{self.rate_editor=None;}
            if close_basis{self.basis_target=None;}
        }
        if self.tab==FreightTab::History {
            if let Some((id,amount))=self.exception_target.as_mut(){
                let record=rows(&shipping["combinations"]).iter().find(|r|text(r,"id")==id.as_str());
                let status=projection["currentCombinations"].get(id.as_str()).and_then(Value::as_bool);
                let editable=record.is_some_and(|r|r["dispatchBasis"].as_i64().unwrap_or(1)==
                    bando_data_access::dispatch_basis(shipping,&self.dispatch_location) &&
                    r["epoch"]==shipping["epoch"]);
                if Self::show_combination_modal(ui.ctx(),work_area,id,amount,record,rows(&state["products"]),
                    status,enabled&&editable,self.write_receiver.is_some(),&mut self.error,&mut action){
                    self.exception_target=None;
                }
            }
        }
        if let Some(next)=self.requested_tab {
            let can_save=self.can_save_dirty();
            let ctx=ui.ctx();
            crate::popup::modal_backdrop(ctx,"freight-tab-leave-backdrop",
                self.rate_editor.is_some());
            let decision=crate::popup::show_save_confirmation(
                ctx,ui.max_rect(),"freight-tab-leave","저장하지 않은 변경사항",
                "운임 관리에서 수정한 내용이 있습니다. 변경사항을 저장할까요?",
                "저장하고 이동",self.write_receiver.is_none(),can_save
            );
            let cancel=decision==crate::popup::ChangeDecision::Cancel;
            let discard=decision==crate::popup::ChangeDecision::Discard;
            let save=decision==crate::popup::ChangeDecision::Save;
            if cancel{self.requested_tab=None;}
            else if discard{
                self.discard_drafts();
                self.tab=next;
            }else if save{
                if self.save_dirty(ui.ctx().clone()){
                    self.saving_for_tab=true;
                }
            }
        }
        if let Some((kind,data))=action {
            self.write(kind,data,ui.ctx().clone());
        }
        crate::floating_notice::sync(
            ui.ctx(),"freight.bulk.feedback","freight.action",
            crate::floating_notice::Tone::Info,self.bulk_feedback.as_deref()
        );
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn show_groups(
        ui: &mut Ui, groups: &[Value], products: &[&Value],
        category_paths:&ProductCategoryPaths,
        assignment_cache:&mut crate::screen_refresh::ViewProjectionCache<(String,String,Option<FreightSort>),Vec<usize>>,
        search: &mut String, group_filter: &mut String,
        sort:&mut Option<FreightSort>,
        pending: &mut BTreeMap<String,String>, selected: &mut BTreeSet<String>,
        bulk_group: &mut Option<String>,
        bulk_feedback: &mut Option<String>,
        rate_editor: &mut Option<RateEditor>,
        reset_target: &mut Option<String>,
        error: &mut Option<String>,
        gateway: &Arc<dyn BandoGateway>,
        product_views: &Value, dispatch_location:&str,enabled:bool,
        action:&mut Option<(String,Value)>,
    ) {
        // Full-height SINGLE table: preserve 12pt padding on all four sides.
        // The data viewport AND the scrollbar rail stop above the same
        // bottom inset. Neither may reach the card's outer border.
        let card_min_height=crate::card::management_master_table_card_min_inner_height(ui);
        crate::card::measured_management_master_card(ui,|section| {
            crate::card::fill_management_primary_card(section,card_min_height);
            // Assignment is one continuous zebra table. The standard solid
            // scrollbar reserves 4pt of margin on EACH side of its rail,
            // creating a dark detached strip after the "설정" column.
            // Keep the 10pt thumb width but dock its rail flush with the
            // table rows. The 6pt inset on the last action cell still
            // separates clickable buttons from the scroll hit target.
            // Both Freight and Order History now reserve the toolbar, divider
            // and header with one common zero-implicit-gap layout path.
            let previous_table_spacing_y=crate::table::management_table_container_style(section);
            // The parent page title and active "배송 그룹 편성" tab already
            // establish context. Start directly with the search/bulk toolbar:
            // do not leave an empty title row or its implicit vertical gap.
            // Reserve a single toolbar rectangle. Left filters and right
            // bulk controls receive independent fixed-height child UIs.
            // Mixing left-to-right and right-to-left layouts in ONE row
            // previously advanced the second group's vertical origin.
            let toolbar_width=section.available_width();
            let (toolbar_rect,_) = section.shared_allocate_exact_size(
                egui::vec2(toolbar_width,theme::INPUT_HEIGHT),
                egui::Sense::hover()
            );
            // CONFLICT-001=C: the shared freight toolbar owns both card-inner slots.
            crate::ui_layout::freight_assignment_toolbar_slot(section,toolbar_rect,
                crate::ui_layout::ToolbarPart::Search,true,|tools|{
                    // Search stays at 36pt; the shared 34pt dropdown trigger
                    // is vertically centered within the same 36pt toolbar.

                crate::input::management_search_field(
                    tools,search,theme::MANAGEMENT_SEARCH_MIN_WIDTH,
                    "모델명 / 상품명 / 카테고리 검색"
                );
                let before_filter=group_filter.clone();
                crate::dropdown::management_dropdown(
                    tools,
                    if group_filter.is_empty() {
                        "전체 상품"
                    }else if group_filter.as_str()=="none" {
                        "그룹 미지정"
                    }else{group_name(groups,group_filter)},
                    theme::MANAGEMENT_FILTER_DROPDOWN_WIDTH,true,|menu|{
                        crate::dropdown::management_dropdown_option(
                            menu,group_filter,String::new(),"전체 상품"
                        );
                        crate::dropdown::management_dropdown_option(
                            menu,group_filter,"none".into(),"그룹 미지정만"
                        );
                        for group in groups {
                            crate::dropdown::management_dropdown_option(
                                menu,group_filter,text(group,"id").into(),
                                text(group,"name")
                            );
                        }
                    }
                );
                if before_filter!=*group_filter {
                    selected.clear();
                    *bulk_feedback=None;
                }
                // The filter menu already contains "그룹 미지정만".
                // A second checkbox is redundant and can contradict a chosen group.

                }
            );

                // Apply the current filters before drawing bulk selection.
                // This ensures "전체 선택" always targets the visible rows.
                let needle=search.to_lowercase().split_whitespace().collect::<String>();
                let group_ids:HashSet<&str>=groups.iter().map(|g|text(g,"id")).collect();
                let filtered=assignment_cache.get((search.clone(),group_filter.clone(),*sort),||{
                let mut filtered:Vec<usize>=products.iter().enumerate().filter(|(_,p)|{
                    let grouped=group_ids.contains(text(p,"shippingGroupId"));
                    (needle.is_empty()||[text(p,"code"),text(p,"name"),
                        text(p,"subtitle"),category_paths.for_product(p)]
                        .iter().any(|s|s.to_lowercase().split_whitespace()
                            .collect::<String>().contains(&needle)))
                    && (group_filter.is_empty()
                        || (group_filter.as_str()=="none" && !grouped)
                        || text(p,"shippingGroupId")==group_filter.as_str())
                }).map(|(i,_)|i).collect();
                // Apply the chosen column to the entire filtered set BEFORE
                // virtualizing; every page of the scroll area has one order.
                // Cached keys avoid repeated category traversal during sort.
                if let Some(active)=*sort {
                    filtered.sort_by_cached_key(|&i|
                        freight_sort_key(products[i],active.column,groups,category_paths)
                    );
                    if active.direction==FreightSortDirection::Descending {
                        filtered.reverse();
                    }
                } else if needle.is_empty() && group_filter.is_empty() {
                    // Original default: group-unassigned products first.
                    // Use committed membership to avoid shifting rows mid-edit.
                    filtered.sort_by_key(|&i|usize::from(group_ids.contains(text(products[i],"shippingGroupId"))));
                }
                filtered
                });

                // None = no target chosen; Some("") = explicit removal.
                if bulk_group.as_deref().is_some_and(|id|
                    !id.is_empty() && !group_ids.contains(id)
                ) {
                    *bulk_group=None;
                    *bulk_feedback=None;
                }
            let previous_group=bulk_group.clone();
            crate::ui_layout::freight_assignment_toolbar_slot(section,toolbar_rect,
                crate::ui_layout::ToolbarPart::Actions,enabled,|bulk|{
                    // Bulk selection uses the same 34pt split-chevron
                    // trigger as the filter and every product-row selector.

                        settings_help::icon(bulk,"배송 그룹 일괄 지정");
                        if crate::button::action(bulk,"선택 상품에 적용",
                            theme::ButtonRole::Standard,
                            enabled&&!selected.is_empty()&&bulk_group.is_some()
                        ).clicked(){
                            if let Some(target)=bulk_group.as_deref(){
                                let (mut newly,mut moved,mut removed,mut unchanged)=(0,0,0,0);
                                let mut assignments=serde_json::Map::new();
                                for product in products.iter().copied()
                                    .filter(|product|selected.contains(text(product,"id"))) {
                                    let id=text(product,"id");
                                    let original=text(product,"shippingGroupId");
                                    if original==target {
                                        pending.remove(id);
                                        unchanged+=1;
                                    }else{
                                        pending.insert(id.to_owned(),target.to_owned());
                                        assignments.insert(id.to_owned(),json!(target));
                                        if target.is_empty(){removed+=1;}
                                        else if original.is_empty(){newly+=1;}
                                        else{moved+=1;}
                                    }
                                }
                                *bulk_feedback=Some(if target.is_empty(){
                                    format!("그룹 해제 {removed}건 / 변경 없음 {unchanged}건")
                                }else{
                                    format!("신규 지정 {newly}건 / 그룹 변경 {moved}건 / 변경 없음 {unchanged}건")
                                });
                                // Bulk Apply IS the save action. No second
                                // '그룹 지정 저장' confirmation is required.
                                if !assignments.is_empty(){
                                    *action=Some(("assign_products".into(),json!({
                                        "assignments":assignments
                                    })));
                                }
                            }
                        }
                        crate::dropdown::management_dropdown(
                            bulk,
                            crate::dropdown::DropdownCaption::new(match bulk_group.as_deref(){
                                None=>"배송 그룹 선택",
                                Some("")=>"미지정으로 변경",
                                Some(id)=>group_name(groups,id),
                            },bulk_group.is_none()),
                            theme::FREIGHT_BULK_GROUP_WIDTH,
                            enabled,|menu|{
                                crate::dropdown::management_dropdown_option(
                                    menu,bulk_group,Some(String::new()),"미지정으로 변경"
                                );
                                for group in groups {
                                    crate::dropdown::management_dropdown_option(
                                        menu,bulk_group,Some(text(group,"id").to_owned()),
                                        text(group,"name")
                                    );
                                }
                            }
                        );
                        bulk.label(typography::field_label(&format!(
                            "{}개 선택",selected.len()
                        )));
                }
            );
            if *bulk_group!=previous_group {
                *bulk_feedback=None;
            }
            // Shared transition: 16pt after the 36pt toolbar, 1pt divider,
            // 4pt before the full-width sticky header, on the same cursor.
            crate::table::show(section,crate::table::Header::Sticky(theme::FREIGHT_ASSIGNMENT_TABLE_MIN_WIDTH),|section,table_header|{
            let table_width=table_header.table_width;
            let header_rect=table_header.header_rect;
            let header_content_rect=table_header.header_content_rect;
            // Read the approved 6-column widths and 64/36 extra-width
            // allocation from the single master specification in theme.rs.
            let widths=theme::FREIGHT_ASSIGNMENT_MASTER_TABLE.widths_for(table_width);
            let titles=[
                "",crate::table::ManagementTableColumnLabel::ProductName.text(),
                "색상/옵션","카테고리",
                "배송 그룹","설정"
            ];
            // Preserve the row viewport and card's full 16pt lower inset.
            // The rail connects to the header and extends 4pt past rows,
            // stopping 12pt short of the outer card border.
            let scroll_max_height=crate::scrollbar::management_single_list_scroll_height(
                section,card_min_height,0.0
            );
            let mut first_row_left=None;
            let scroll_output=crate::table::fixed_rows(
                section,crate::table::Viewport{width:table_width,height:scroll_max_height},
                "freight-assignment-rows",theme::FREIGHT_ASSIGNMENT_ROW_HEIGHT,filtered.len(),
                |table,visible_rows|{
                    // Rows outside the viewport keep their selections and
                    // pending assignments, but create no widget this frame.
                    // Absolute positioning is deliberate: nested egui
                    // scope_builder controls advance their PARENT cursor.
                    // When "기본 운임 설정" is absent, their measured
                    // footprints differ, so sequential row allocation
                    // compressed rows and left a large blank scroll area.
                    // A fixed rectangle based on the stable data index
                    // makes every row exactly 42pt, regardless of widgets.
                    let first_visible_row=visible_rows.start;
                    let row_origin=table.max_rect().min;
                    for row_index in visible_rows{
                        let product_id=text(products[filtered[row_index]],"id");
                        let row_rect=crate::table::fixed_row_rect(row_origin,row_index,first_visible_row,table_width,theme::FREIGHT_ASSIGNMENT_ROW_HEIGHT);
                        #[cfg(test)]
                        crate::ui_test_support::record("data row",row_rect);
                        first_row_left.get_or_insert(row_rect.left());
                        let tone=crate::table::RowTone::in_sequence(row_index,filtered.len(),|index|
                            crate::table::RowTone::SelectedIf(selected.contains(text(products[filtered[index]],"id"))));
                        crate::table::fixed_row(table,("freight-fixed-row",product_id),row_rect,row_index,&widths,theme::FREIGHT_ASSIGNMENT_COL_GAP,tone,|row,cells|{
                        let product=products[filtered[row_index]];
                        let id=text(product,"id");
                        let committed=text(product,"shippingGroupId");
                        let mut checked=selected.contains(id);
                        // Shared centered checkbox: same placement as Excel
                        // regardless of each table's first-column width.
                        if crate::checkbox::management_table_checkbox(
                            row,cells[0],cells[0],&mut checked,enabled,
                            ("freight-checkbox",id)
                        ).changed(){
                            if checked {selected.insert(id.to_owned());}
                            else {selected.remove(id);}
                            *bulk_feedback=None;
                        }

                        let model=model_label(text(product,"name"));
                        let subtitle=text(product,"subtitle").trim();
                        let product_title=if subtitle.is_empty()
                            || subtitle==text(product,"name") {
                            model.to_owned()
                        }else{format!("{model} / {subtitle}")};
                        crate::table::management_data_cell(
                            row,cells[1],&product_title,typography::ManagementTableCellRole::ProductName,
                            egui::Align2::LEFT_CENTER,("freight-cell",(id,1)),theme::TextState::Normal,crate::table::ManagementCellInset::SymmetricSix
                        );
                        // The narrow third column is color/option. The wide
                        // fourth column is the full canonical category path.
                        let colors=variant_colors(product);
                        crate::table::management_data_cell(
                            row,cells[2],&colors,typography::ManagementTableCellRole::Option,
                            egui::Align2::LEFT_CENTER,("freight-cell",(id,2)),theme::TextState::Normal,crate::table::ManagementCellInset::SymmetricSix
                        );
                        let category=category_paths.for_product(product);
                        let category=if category.trim().is_empty(){
                            "분류 미지정"
                        }else{category};
                        crate::table::management_category_cell(row,cells[3],category,("freight-cell",(id,3)));

                        // The group selector's own child UI shares the same
                        // left edge and vertical center as the painted cell.
                        let mut current=pending.get(id).cloned()
                            .unwrap_or_else(||committed.into());
                        let before_manual_edit=current.clone();
                        // A 34pt shared dropdown is centered exactly within
                        // the 42pt product row (4pt above and below).
                        // Its width is owned by the shipping-group cell;
                        // the popup does not change any table column width.
                        crate::table::freight_selector_cell(row,cells[4],("freight-selector",id),enabled,|control,selector_width|{
                                crate::dropdown::management_dropdown(
                                    control,
                                    crate::dropdown::DropdownCaption::new(if current.is_empty() {
                                        "그룹 선택"
                                    }else{group_name(groups,&current)},current.is_empty()),
                                    selector_width,enabled,|menu|{
                                        crate::dropdown::management_dropdown_option(
                                            menu,&mut current,String::new(),"그룹 선택"
                                        );
                                        for group in groups {
                                            crate::dropdown::management_dropdown_option(
                                                menu,&mut current,text(group,"id").into(),
                                                text(group,"name")
                                            );
                                        }
                                    }
                                );
                            }
                        );
                        if current!=before_manual_edit {
                            *bulk_feedback=None;
                            if current!=committed {
                                // A per-product change saves immediately.
                                // Retain the optimistic value only until Rust
                                // confirms success or reports a failure.
                                pending.insert(id.to_owned(),current.clone());
                                let mut assignment=serde_json::Map::new();
                                assignment.insert(id.to_owned(),json!(current));
                                *action=Some(("assign_products".into(),json!({
                                    "assignments":assignment
                                })));
                            }else{
                                pending.remove(id);
                            }
                        }

                        let changed=pending.contains_key(id);
                        let effective=product_views.get(id)
                            .filter(|entry|entry.is_object());
                        let rule=effective.map(|entry|&entry["rule"])
                            .unwrap_or(&Value::Null);
                        let ready=effective.is_some();
                        // Keep the standard action centered inside the equal table insets.
                        crate::table::freight_settings_cell(row,cells[5],("freight-actions",id),|actions|{
                                crate::ui_layout::apply_spacing_role(actions,crate::ui_layout::SpacingRole::Toolbar);
                                // Registration does not grant sale-dependent rate write eligibility.
                                let editable=enabled&&!changed&&ready&&product["active"]!=false;
                                // Only an unassigned product can edit its
                                // own base freight. Once a group is selected,
                                // freight belongs to that shipping group and
                                // the setting cell intentionally stays empty.
                                // Use current (including pending autosave) so
                                // the button hides immediately on selection.
                                let product_origin=text(product,"origin");
                                let own_origin=if product_origin.is_empty(){"FACTORY"}else{product_origin};
                                if current.is_empty()&&own_origin==dispatch_location{
                                    // Use the shared standard action surface (#292929).
                                    // Keep the existing visibility and 34pt geometry.
                                    if crate::button::action(actions,"기본 운임 설정",
                                        theme::ButtonRole::Standard,editable)

                                        .clicked(){
                                        let initial=effective
                                            .and_then(|entry|entry.get("editableRule"))
                                            .filter(|v|v.is_object()).cloned()
                                            .or_else(||{
                                                match gateway.execute(
                                                    ReadOperation::DefaultProductRule,
                                                    json!({
                                                        "action":"default_product_rule",
                                                        "versionId":"unsaved",
                                                        "now":chrono::Utc::now().to_rfc3339()
                                                    })
                                                ){
                                                    Ok(value)=>value.get("rule").cloned(),
                                                    Err(message)=>{
                                                        *error=Some(message);
                                                        None
                                                    }
                                                }
                                            });
                                        if let Some(initial)=initial {
                                            *rate_editor=Some(RateEditor::new_product(
                                                id,text(product,"name"),&initial
                                            ));
                                        }
                                    }
                                    if rule.is_object() &&
                                        crate::button::action(actions,"기준 변경",
                                            theme::ButtonRole::Quiet,editable).clicked(){
                                        *reset_target=Some(id.to_owned());
                                    }
                                }
                            }
                        );
                        // Shared 1pt dividers are drawn at the exact midpoint
                        // of the column gaps. No opacity multiplication:
                        // 0.30 × DIVIDER was darker than the row background,
                        // which made the separators effectively invisible.

                            }
                        );
                    }
                });
            if filtered.is_empty(){
                crate::status_notice::management_body_state_overlay(section,scroll_output.inner_rect,
                    Some(if products.is_empty(){"등록된 상품이 없습니다."}
                    else{"검색 조건에 맞는 상품이 없습니다."}));
            }
            // Limit the zero-gap setting to the header+rows block.
            crate::table::restore_management_table_style(section,previous_table_spacing_y);
            // Header and body use the shared column geometry AND the body
            // scroll origin, so no egui padding / Grid sizing can drift.
            let header_left=first_row_left.unwrap_or(
                header_rect.left()-scroll_output.state.offset.x
            );
            let header_cells=crate::table::management_table_cells(
                egui::pos2(header_left,header_rect.top()),
                &widths,header_rect.height(),theme::FREIGHT_ASSIGNMENT_COL_GAP);
            // Paint the header background through the complete table viewport,
            // including the scrollbar rail. Only text/checkbox interaction
            // stays inside the column content rect, not the scrollbar.
            let (header_text_rect,_)=crate::table::header_columns(section,header_rect,header_content_rect,&header_cells,theme::FREIGHT_ASSIGNMENT_COL_GAP,|section,header_text_rect|{
            for (i,title) in titles.iter().enumerate(){
                if !title.is_empty(){
                    let region=header_cells[i];
                    let label=typography::management_table_header_galley(section,title);
                    let indicator=FreightSort::column_at(i).map(|column|{
                        // Always display a sort affordance, including before
                        // any column is selected. Only one column is active.
                        let current=sort.filter(|value|value.column==column);
                        let (glyph,color)=match current.map(|state|state.direction){
                            Some(FreightSortDirection::Ascending)=>("▲",theme::icon_ink(theme::IconRole::SortIndicator,theme::VisualState::Selected)),
                            Some(FreightSortDirection::Descending)=>("▼",theme::icon_ink(theme::IconRole::SortIndicator,theme::VisualState::Selected)),
                            None=>("↕",theme::icon_ink(theme::IconRole::SortIndicator,theme::VisualState::Normal)),
                        };
                        let visible=region.intersect(header_text_rect);
                        if visible.width()>0.0 && visible.height()>0.0 {
                            let next=FreightSort::next(*sort,column);

                            if crate::table::sort_clicked(section,visible,("freight-sort-column",i)){
                                *sort=next;
                                section.ctx().request_repaint();
                            }
                        }
                        (typography::management_table_header_galley(section,glyph),color)
                    });
                    let alignment=if matches!(i,1|2|3){crate::table::HeadingAlign::Left(theme::MANAGEMENT_TABLE_TEXT_LEADING_INSET)}
                        else{crate::table::HeadingAlign::Center{min_left:None}};
                    crate::table::heading(section,region,header_text_rect,region.intersect(header_text_rect),alignment,label,indicator);
                }
            }

            // This shared painter preserves the exact master 2pt bottom band.

                ()
            });


            // This is the single "select all" control for the currently
            // filtered product list (not only the virtualized visible rows).
            // It replaces the redundant checkbox in the bulk-action toolbar.
            let mut all_filtered=!filtered.is_empty()
                && filtered.iter().all(|&i|selected.contains(text(products[i],"id")));
            if crate::checkbox::management_table_checkbox(
                section,header_cells[0],header_text_rect,
                &mut all_filtered,enabled&&!filtered.is_empty(),
                "freight-select-all-filtered"
            )
                .changed()
            {
                let current_ids: BTreeSet<&str>=filtered.iter()
                    .map(|&i|text(products[i],"id")).collect();
                // Keep selections outside the current filtered list.
                selected.retain(|id|!current_ids.contains(id.as_str()));
                if all_filtered{
                    selected.extend(current_ids.into_iter().map(str::to_owned));
                }
                *bulk_feedback=None;
            }
            // Assignment is persisted immediately from the product selector
            // or the single bulk Apply button above. Do not render a second
            // save footer, a redundant 'reset drafts' action, or guidance text.

            (scroll_output.geometry,())
        });
        });
    }

    /// Rate management has only the search field on the left and
    /// group creation on the right. Dispatch bases live in the history tab.
    fn rate_toolbar(
        section:&mut Ui,search:&mut String,enabled:bool
    )->(egui::Response,egui::Rect,Option<egui::Response>){
        let width=section.available_width().max(1.0);
        let (toolbar_rect,_)=section.shared_allocate_exact_size(
            egui::vec2(width,theme::INPUT_HEIGHT),egui::Sense::hover()
        );
        let create=crate::ui_layout::management_toolbar_slot(section,"freight-rate-toolbar-actions",
            toolbar_rect,egui::Layout::right_to_left(egui::Align::Center),false,true,|tools|{
                crate::button::action(
                    tools,"배송 그룹 추가",theme::ButtonRole::Primary,enabled
                )
            }
        );
        let room=(create.rect.left()-theme::SPACE_12-toolbar_rect.left())
            .max(0.0);
        let search_width=room.min(theme::MANAGEMENT_SEARCH_MIN_WIDTH);
        let search_response=if search_width>=60.0{
            let search_rect=egui::Rect::from_min_size(
                toolbar_rect.min,egui::vec2(search_width,theme::INPUT_HEIGHT)
            );
            Some(crate::ui_layout::management_toolbar_slot(section,"freight-rate-toolbar-search",
                search_rect,egui::Layout::left_to_right(egui::Align::Center),true,false,|field|{
                    crate::input::management_search_field(
                        field,search,search_width,"배송 그룹 검색"
                    )
                }
            ))
        }else{None};
        (create,toolbar_rect,search_response)
    }

    fn filtered_rate_groups<'a>(
        groups:&'a [Value],query:&str
    )->Vec<&'a Value>{
        let needle=query.trim().to_lowercase();
        groups.iter().filter(|group|
            needle.is_empty() ||
            text(group,"name").to_lowercase().contains(&needle)
        ).collect()
    }

    #[allow(clippy::too_many_arguments)]
    fn show_rates(
        ui: &mut Ui, groups: &[Value], products: &[&Value], projection: &Value,
        create_group_open: &mut bool,
        editor: &mut Option<RateEditor>,
        sort: &mut Option<RateSort>,search:&mut String,
        error: &mut Option<String>,enabled:bool,
    ) {
        let group_rules=&projection["editableRules"];
        // A single group table replaces the duplicate group cards + audit grid.
        // Its actions still use the original Rust write paths and modal editors.
        let card_min_height=crate::card::management_master_table_card_min_inner_height(ui);
        crate::card::measured_management_master_card(ui,|section| {
            crate::card::fill_management_primary_card(section,card_min_height);
            // Search and group creation share one fixed 36pt toolbar.
            // The global rate-basis action is now on the dedicated Basis tab.
            let old_gap=crate::table::management_table_container_style(section);
            let (create,_toolbar,_search)=
                Self::rate_toolbar(section,search,enabled);
            if create.clicked(){*create_group_open=true;}
            // Shared master: exactly 16pt + 1pt divider + 4pt before
            // the fixed 36pt rate-table header, irrespective of modal state.
            crate::table::show(section,crate::table::Header::Sticky(theme::FREIGHT_RATE_TABLE_MIN_WIDTH),|section,rate_layout|{
            let table_width=rate_layout.table_width;
            let widths=theme::management_weighted_columns(
                theme::FREIGHT_RATE_COL_WIDTHS,
                [0.0,0.0,1.0],
                table_width,theme::FREIGHT_ASSIGNMENT_COL_GAP
            );
            let titles=[
                "그룹명","묶음 한도","소속 상품"
            ];
            let mut ordered=Self::filtered_rate_groups(groups,search);
            if let Some(active)=*sort {
                ordered.sort_by_cached_key(|group|{
                    let key=match active.column {
                        RateSortColumn::Group=>text(group,"name").to_lowercase(),
                        RateSortColumn::Bundle=>group["current"]["maxBundle"]
                            .as_i64().filter(|_|group["current"]["maxConfirmed"]==true)
                            .map(|n|format!("{n:012}")).unwrap_or_default(),
                    };
                    (key,text(group,"id").to_owned())
                });
                if active.direction==FreightSortDirection::Descending{
                    ordered.reverse();
                }
            }
            let header_rect=rate_layout.header_rect;
            // No footer allocation for empty/search-miss states; their
            // persistent D-type message is painted in the data viewport.
            let scroll_max_height=crate::scrollbar::management_single_list_scroll_height(
                section,card_min_height,0.0
            );
            // Footer reservation determines viewport height, not rail offset.
            let by_group=group_product_labels(products);
            let mut first_row_left=None;
            let scroll_output=crate::table::fixed_rows(
                section,crate::table::Viewport{width:table_width,height:scroll_max_height},
                "freight-group-rates-rows",theme::FREIGHT_ASSIGNMENT_ROW_HEIGHT,ordered.len(),
                |table,visible_rows|{
                    let origin=table.max_rect().min;
                    let first_index=visible_rows.start;
                    for index in visible_rows {
                        let group=ordered[index];
                        let id=text(group,"id");
                        let row_rect=crate::table::fixed_row_rect(origin,index,first_index,table_width,theme::FREIGHT_ASSIGNMENT_ROW_HEIGHT);
                        #[cfg(test)]
                        crate::ui_test_support::record("data row",row_rect);
                        first_row_left.get_or_insert(row_rect.left());
                        crate::table::fixed_row(table,("freight-rate-row",id),row_rect,index,&widths,theme::FREIGHT_ASSIGNMENT_COL_GAP,crate::table::RowTone::Interactive(editor.is_none()&&!*create_group_open),|row,cells|{
                        // Name owns its own column. Membership is
                                // shown separately from the rate rule and
                                // matches the registered product assignments.
                                crate::table::management_data_cell(
                            row,cells[0],text(group,"name"),typography::ManagementTableCellRole::Text,
                            egui::Align2::LEFT_CENTER,("freight-rate-cell",(id,0)),theme::TextState::Normal,crate::table::ManagementCellInset::SymmetricSix
                        );
                                let current=&group["current"];
                                crate::table::management_data_cell(
                            row,cells[1],&group_bundle_summary(current),typography::ManagementTableCellRole::Quantity,
                            egui::Align2::RIGHT_CENTER,("freight-rate-cell",(id,1)),theme::TextState::Normal,crate::table::ManagementCellInset::SymmetricSix
                        );
                                let names=by_group.get(id).map(Vec::as_slice)
                                    .unwrap_or(&[]);
                                crate::table::management_membership_cell(row,cells[2],names,("freight-rate-cell",(id,2)));
                                if editor.is_none()&&!*create_group_open{
                                    let hit=crate::table::editable_cell_hit(row,row_rect.intersect(row.clip_rect()),
                                        row.make_persistent_id(("freight-group-detail",id)),true,
                                        egui::CursorIcon::PointingHand,false,"");
                                    if hit.clicked(){
                                        match group_rules.get(id).filter(|rule|rule.is_object()){
                                            Some(rule)=>*editor=Some(RateEditor::new(id,text(group,"name"),rule)),
                                            None=>*error=Some("그룹 운임 기준을 읽지 못했습니다. 새로고침 후 확인하세요.".into()),
                                        }
                                    }
                                }

                            }
                        );
                    }
                }
            );
            crate::table::restore_management_table_style(section,old_gap);
            let left=first_row_left.unwrap_or(
                header_rect.left()-scroll_output.state.offset.x
            );
            let header_cells=crate::table::management_table_cells(
                egui::pos2(left,header_rect.top()),&widths,header_rect.height(),theme::FREIGHT_ASSIGNMENT_COL_GAP);
            crate::table::header_columns(section,header_rect,rate_layout.header_content_rect,&header_cells,theme::FREIGHT_ASSIGNMENT_COL_GAP,|section,header_text_rect|{
            for (index,title) in titles.iter().enumerate(){
                let cell=header_cells[index];
                let galley=typography::management_table_header_galley(section,title);
                let sort_column=RateSort::column_at(index);
                let indicator=sort_column.map(|column|{
                    let selected=sort.filter(|current|current.column==column);
                    let (label,color)=match selected.map(|value|value.direction){
                        Some(FreightSortDirection::Ascending)=>("▲",theme::icon_ink(theme::IconRole::SortIndicator,theme::VisualState::Selected)),
                        Some(FreightSortDirection::Descending)=>("▼",theme::icon_ink(theme::IconRole::SortIndicator,theme::VisualState::Selected)),
                        None=>("↕",theme::icon_ink(theme::IconRole::SortIndicator,theme::VisualState::Normal)),
                    };
                    let hit=cell.intersect(header_text_rect);
                    if hit.width()>0.0 && hit.height()>0.0{
                        let next=RateSort::next(*sort,column);

                        if crate::table::sort_clicked(section,hit,("freight-rate-sort",index)){
                            *sort=next;
                            section.ctx().request_repaint();
                        }
                    }
                    (typography::management_table_header_galley(section,label),color)
                });
                let alignment=match index{
                    1=>crate::table::HeadingAlign::Right{inset:6.0,min_left:None},
                    _=>crate::table::HeadingAlign::Left(6.0),
                };
                crate::table::heading(section,cell,header_text_rect,cell.intersect(header_text_rect),alignment,galley,indicator);
            }


                ()
            });

            if ordered.is_empty(){
                let caption=if groups.is_empty(){
                    "등록된 배송 그룹이 없습니다."
                }else{
                    "검색 조건에 맞는 배송 그룹이 없습니다."
                };
                // Keep the master header and scrollbar geometry invariant:
                // empty/search states do not allocate a row below the table.
                let available=scroll_output.geometry.data_rect(rate_layout).intersect(section.clip_rect());
                crate::status_notice::management_body_state_overlay(section,available,Some(caption));
            }

            (scroll_output.geometry,())
        });
        });
    }

    fn render_rate_editor(ctx:&egui::Context,area:egui::Rect,editor:&mut RateEditor,
        members:&[String],enabled:bool,writing:bool,allow_admin:bool,
        action:&mut Option<(String,Value)>)->(bool,bool){
        let mut close_editor=false;
                crate::popup::modal_backdrop(ctx,"freight-rate-backdrop",false);
                let mut request_delete=false;
                let window=crate::popup::modal_window(ctx,
                    if editor.product{"기본 운임 설정"}else{"배송 그룹 관리"},
                    if editor.product{"freight-rate-modal"}else{"freight-group-rate-modal"},area);
                // The product editor keeps its compact content-driven width,
                // but must recover its normal minimum after a small viewport.
                // The group editor uses the shared wide modal width, capped
                // to the Kakao-safe area including the outer frame.
                let window=if editor.product{
                    window.min_width(crate::popup::modal_bounded_content_width(area.width(),340.0))
                }else{
                    let width=crate::popup::modal_wide_content_width(area.width());
                    window.default_width(width).min_width(width).max_width(width)
                };
                window.show(ctx,|modal|{

                        let title=if editor.product{
                            "기본 운임 설정"
                        }else{"배송 그룹 관리"};
                        crate::popup::modal_flow_workspace(modal,|workspace|{
                            if workspace.header(title,"닫기",!writing&&!editor.ask_discard
                            ){
                                if editor.dirty(){editor.ask_discard=true;}
                                else{close_editor=true;}
                            }
                            workspace.scroll_region("freight-rate-editor-scroll",crate::popup::modal_editor_body_max_height(area.height()),|body|{
                                if editor.product{
                                    Self::rate_dialog(body,editor,enabled);
                                }else{
                                    Self::group_rate_dialog(body,editor,members,enabled,allow_admin);
                                }
                            });
                            crate::floating_notice::sync(ctx,"freight.editor.validation","freight.action",
                                crate::floating_notice::Tone::Validation,editor.error.as_deref());
                            let group_editor=!editor.product;
                            let clean=!editor.dirty();
                            workspace.footer(
                                |left|{
                                    if group_editor&&allow_admin{
                                        request_delete=crate::button::action(left,"그룹 삭제",theme::ButtonRole::Danger,
                                            enabled&&clean).clicked();
                                    }
                                },
                                |right|{
                                    if crate::button::action(right,if editor.product{"확인한 운임 저장"}else{"변경사항 저장"},
                                        theme::ButtonRole::Primary,enabled&&editor.dirty()).clicked(){
                                        crate::floating_notice::dispatch_pointer(ctx,"freight.action");
                                        match editor.write_action(){
                                            Ok(command)=>{editor.error=None;*action=Some(command);}
                                            Err(message)=>editor.error=Some(message),
                                        }
                                    }
                                }
                            );
                        });
                    });
                if editor.ask_discard {
                    crate::popup::modal_backdrop(ctx,"freight-discard-backdrop",true);
                    match crate::popup::show_save_confirmation(
                        ctx,area,"freight-discard-confirm","저장하지 않은 운임",
                        "변경사항을 저장할까요?","저장하고 닫기",
                        !writing,enabled&&editor.dirty()
                    ){
                        crate::popup::ChangeDecision::Cancel=>editor.ask_discard=false,
                        crate::popup::ChangeDecision::Save=>{
                            match editor.write_action(){
                                Ok(command)=>{editor.error=None;*action=Some(command);}
                                Err(message)=>{editor.error=Some(message);editor.ask_discard=false;}
                            }
                        }
                        crate::popup::ChangeDecision::Discard=>close_editor=true,
                        crate::popup::ChangeDecision::Pending=>{}
                    }
                }

        (close_editor,request_delete)
    }

    fn group_rate_dialog(ui:&mut Ui,editor:&mut RateEditor,names:&[String],enabled:bool,allow_rename:bool){
        let preferred=crate::popup::measured_form_label_width(ui.ctx(),
            ["배송 그룹명","최대 묶음포장 수량","사용자 참고 메모"],false);
        crate::popup::measured_form_grid(ui,preferred,60.0,|ui|{
        // Both top controls occupy a shared row before either table starts.
        crate::popup::modal_body_pair(ui,editor,380.0,
            |left,editor|{
                crate::popup::modal_named_text_field(left,"배송 그룹명",&mut editor.name,"그룹 이름 입력",enabled&&allow_rename);
            },
            |right,editor|{
                crate::popup::modal_labeled_row(right,"최대 묶음포장 수량",|line|{
                    Self::max_bundle_field(line,editor,enabled);
                    settings_help::icon(line,"배송 그룹 운임 수정");
                });
            }
        );
        // Same section renderer, row count and top origin on both sides.
        crate::popup::modal_body_pair(ui,editor,380.0,
            |left,editor|{
                crate::popup::modal_master_body_section(left,"소속 상품",|list|{
                    crate::table::registry_table_min_rows(list,("freight-group-members",&editor.id),
                        ["상품명"],[320.0],10,names.len(),|_|false,|row,cells,index,_|{
                            crate::table::registry_cell(row,cells[0],&names[index],
                                typography::ManagementTableCellRole::ProductName,false,index);
                        });
                });
            },
            |right,editor|{
                crate::popup::modal_master_body_section(right,"수량별 운임",|table|{
                    Self::rate_worksheet(table,editor,enabled);
                });
            }
        );
        crate::popup::modal_named_memo_field(ui,"사용자 참고 메모",&mut editor.notes,"포장할 때 참고할 사항 (선택)",enabled);
        });
    }

    fn rate_dialog(
        ui:&mut Ui,editor:&mut RateEditor,enabled:bool,
    ){
        let preferred=crate::popup::measured_form_label_width(ui.ctx(),
            ["최대 묶음포장 수량","사용자 참고 메모"],false);
        crate::popup::measured_form_grid(ui,preferred,60.0,|ui|{
        crate::popup::modal_form_stack(ui,|form|{
        form.compact_group(|ui|{
        ui.horizontal(|title|{
            let heading=if editor.product{format!("{} 운임",editor.name)}else{"운임 설정".to_owned()};
            title.label(typography::subsection_heading(&heading));
            settings_help::icon(title,if editor.product {
                "상품별 운임"
            }else{
                "배송 그룹 운임 수정"
            });
        });
        crate::popup::modal_labeled_row(ui,"최대 묶음포장 수량",|line|{
            Self::max_bundle_field(line,editor,enabled);
        });
        });
        form.section("수량별 운임",|ui|{
            Self::rate_worksheet(ui,editor,enabled);
        });
        form.named_memo_field("사용자 참고 메모",&mut editor.notes,"포장할 때 참고할 사항 (선택)",enabled);
        });
        });
    }

    fn max_bundle_field(ui:&mut Ui,editor:&mut RateEditor,enabled:bool){
        let before=editor.max_bundle_text.clone();
        crate::input::bounded_quantity_field(
            ui,&mut editor.max_bundle_text,enabled,
            bando_data_access::shipping_action::MAX_BUNDLE_QUANTITY
        );
        if editor.max_bundle_text!=before{editor.sync_max_bundle();}
    }

    fn rate_worksheet(ui:&mut Ui,editor:&mut RateEditor,enabled:bool){
        let count=editor.visible_count();
        let fee_ids=(1..=count).map(|count|count.to_string()).collect::<Vec<_>>();
        let mut navigation=cell_navigation::WorksheetFocus::new(
            ui.make_persistent_id(("freight-rate-cells",editor.id.as_str(),editor.product)),
            cell_navigation::vertical_worksheet_cells(fee_ids.iter().map(String::as_str),enabled)
        );
        // Keep the ten-row worksheet visible from the first frame, including
        // an unset quantity. Only real fee rows own editable cells and focus.
            crate::table::registry_table_min_rows(
                ui,("freight-rate-worksheet",editor.id.as_str(),editor.product),
                ["묶음 수량","운임 (원)"],[92.0,140.0],
                10,count,|_|false,|row,cells,index,_|{
                    let quantity=index as i64+1;
                    crate::table::registry_cell(
                        row,cells[0],&format!("{quantity}개"),
                        typography::ManagementTableCellRole::Quantity,true,
                        ("freight-rate-quantity",quantity)
                    );
                    let id=&fee_ids[index];
                    let amount=editor.fees.entry(quantity).or_default();
                    let row_clip=row.clip_rect();
                    crate::table::worksheet_money_cell(row,("freight-rate-edit",id),cells[1],row_clip,enabled,|input|{
                        navigation.before(input.ctx(),id,amount);
                        let response=crate::input::money_field_with_unit(input,amount,true,"",theme::SPACE_8,typography::DataValueContext::Table);
                        navigation.record(id,response,amount);
                    });
                }
            );
            if count>0{navigation.finish(ui.ctx());}
    }

    fn show_combination_modal(ctx:&egui::Context,area:egui::Rect,id:&str,amount:&mut String,
        record:Option<&Value>,products:&[Value],status:Option<bool>,enabled:bool,writing:bool,
        error:&mut Option<String>,action:&mut Option<(String,Value)>)->bool{
        let mut close=false;
        let height=(crate::popup::modal_editor_body_max_height(area.height())
            -theme::SPACE_24-110.0).clamp(90.0,420.0);
        crate::popup::modal_backdrop(ctx,"freight-exception-backdrop",false);
        let window=crate::popup::bounded_modal_window(ctx,"배송 조합 상세 관리","freight-exception",area,540.0)
            .resizable(false).show(ctx,|dialog|{
                crate::popup::modal_flow_workspace(dialog,|workspace|{
                    if workspace.header("배송 조합 상세 관리","닫기",!writing){close=true;}
                    workspace.fixed_form_region("freight-combination-detail",height,|details|{
                        Self::show_combination_detail(details,record,products,status,height);
                    });
                    workspace.body_region(|body|{
                        if record.is_some(){
                            body.add_space(theme::SPACE_8);
                            crate::popup::modal_master_body_section(body,"예외 운임",|section|{
                                let label="새 청구 운임 (원)";
                                let preferred=crate::popup::measured_form_label_width(section.ctx(),[label],false);
                                crate::popup::measured_form_grid(section,preferred,60.0,|form|{
                                    crate::popup::modal_labeled_row(form,label,|line|{
                                        let field=crate::input::money_field(line,amount,enabled);
                                        #[cfg(test)]
                                        crate::ui_test_support::record("combination amount",field.rect);
                                        #[cfg(not(test))]
                                        let _=field;
                                    });
                                });
                            });
                        }
                    });
                    workspace.footer_single(|bar|{
                        let original=record.and_then(|r|r["charge"].as_i64());
                        let changed=crate::input::parse_money_input(amount)!=original;
                        let save=crate::button::action(bar,"예외 운임 변경",theme::ButtonRole::Primary,enabled&&record.is_some()&&changed);
                        #[cfg(test)]
                        crate::ui_test_support::record("combination save",save.rect);
                        if save.clicked(){
                            match crate::input::parse_money_input(amount){
                                Some(value)=>*action=Some(("revise_combination".into(),json!({"combinationId":id,"charge":value}))),
                                None=>*error=Some("올바른 운임을 입력하세요.".into())
                            }
                        }
                    });
                });
            });
        #[cfg(test)]
        if let Some(window)=window.as_ref(){
            crate::ui_test_support::record("combination window",window.response.rect);
        }
        #[cfg(not(test))]
        let _=window;
        close
    }

    fn show_combination_detail(ui:&mut Ui,record:Option<&Value>,products:&[Value],status:Option<bool>,height:f32){
        let Some(record)=record else{
            ui.label(typography::caption("조합 품목 미확인"));
            return;
        };
        ui.label(typography::caption(combination_status(status)));
        ui.add_space(theme::SPACE_8);
        crate::popup::modal_master_body_section(ui,"조합 상품",|section|{
            let items=combination_contents(record,products)
                .unwrap_or_else(||vec![vec!["조합 품목을 확인할 수 없음".into(),String::new()]]);
            crate::table::registry_table_reserved_rows_with_budget(
                section,("freight-combination-products",text(record,"id")),["상품명","수량"],
                crate::table::RegistryColumns::balanced_text([140.0,72.0],0).left_text_headings(),
                6,Some((height-170.0).clamp(68.0,240.0)),items.len(),None,
                |_|crate::table::RowTone::SelectedIf(false),
                |row,cells,index,_|{
                    let item=&items[index];
                    crate::table::registry_cell(row,cells[0],&item[0],
                        typography::ManagementTableCellRole::Text,false,("combination-name",index));
                    crate::table::registry_cell(row,cells[1],&item[1],
                        typography::ManagementTableCellRole::Quantity,true,("combination-qty",index));
                }
            );
        });
        ui.add_space(theme::SPACE_8);
        ui.columns(2,|columns|{
            for (column,(label,key)) in columns.iter_mut().zip([
                ("현재 청구 운임","charge"),("발생 운임","actual")
            ]){
                crate::card::measured_management_section_card(column,|metric|{
                    metric.add(crate::ui_primitives::truncated_label(typography::caption(label)));
                    metric.add(crate::ui_primitives::truncated_label(typography::data_value_text(&as_fee(&record[key]),typography::DataValueKind::Money,typography::DataValueContext::Summary)));
                });
            }
        });
        ui.add_space(theme::SPACE_8);
        let at=freight_korea_datetime(text(record,"at"),"%Y.%m.%d %H:%M")
            .or_else(||record["at"].as_str().filter(|s|!s.is_empty()).map(str::to_owned))
            .unwrap_or_else(||"미확인".into());
        let verified_at=text(record,"verifiedAt");
        let verification=if verified_at.is_empty(){"실배송 검증 기록 없음 (사용자 등록)".to_owned()}
            else{
                let date=freight_korea_datetime(verified_at,"%Y.%m.%d %H:%M").unwrap_or_else(||verified_at.to_owned());
                format!("{} / 실배송 검증 {}회",date,record["sampleCount"].as_u64().unwrap_or(1))
            };
        let labels=["등록일","검증 이력"];
        let preferred=crate::popup::measured_form_label_width(ui.ctx(),labels,false);
        crate::popup::measured_form_grid(ui,preferred,60.0,|form|{
            for (label,value) in labels.into_iter().zip([at,verification]){
                crate::popup::modal_labeled_row(form,label,|line|{
                    crate::ui_primitives::form_value(line,&value);
                });
            }
        });
    }

    fn show_basis_chooser(
        ctx:&egui::Context,area:egui::Rect,shipping:&Value,chooser:&mut BasisChooser,
        enabled:bool,writing:bool,action:&mut Option<(String,Value)>
    )->bool{
        let title=format!("{}에 적용할 운임 기준 선택",chooser.name);
        let list=bando_data_access::dispatch_basis_rows(shipping,&chooser.origin);
        let records=rows(&list);
        let active=bando_data_access::dispatch_basis(shipping,&chooser.origin);
        let history=chooser.periods.and_then(|id|records.iter().find(|r|r["id"]==id));
        let mut close=false;
        let mut next_history=chooser.periods;
        let mut select=chooser.selected;
        let window_id="freight-basis-chooser";
        crate::popup::modal_backdrop(ctx,"freight-basis-backdrop",false);
        let body_budget=crate::popup::modal_editor_body_max_height(area.height()).min(350.0);
        let window=crate::popup::bounded_modal_window(ctx,&title,window_id,area,820.0)
            .resizable(false).show(ctx,|dialog|{
                crate::popup::modal_flow_workspace(dialog,|workspace|{
                    if workspace.header(&title,"닫기",!writing){close=true;}
                    workspace.body_region(|host|crate::ui_layout::fixed_row(
                        host,egui::vec2(host.available_width(),body_budget),
                        egui::Layout::top_down(egui::Align::Min),|body|{
                        if let Some(history)=history{
                            let label=format!("기준 {} 사용 이력",history["id"]);
                            let periods=rows(&history["periods"]);
                            let periods=periods.iter().rev().collect::<Vec<_>>();
                            crate::popup::modal_master_body_section(body,&label,|section|{
                            let table_budget=section.available_height().min(215.0);
                            crate::table::registry_table_reserved_rows_with_budget(
                                section,"freight-basis-periods",["사용 시작","사용 종료"],
                                [108.0,108.0],5,Some(table_budget),periods.len(),None,
                                |_|crate::table::RowTone::SelectedIf(false),
                                |row,cells,index,_|{
                                    let period=periods[index];
                                    let until=if period["until"].is_null(){"현재".into()}else{basis_date(&period["until"])};
                                    for (col,value) in [basis_date(&period["from"]),until].iter().enumerate(){
                                        crate::table::registry_cell(row,cells[col],value,
                                            typography::ManagementTableCellRole::Text,true,(index,col));
                                    }
                                });
                            });
                            return;
                        }
                        body.add(egui::Label::new(typography::dialog_body(
                            "택배비가 오르거나 내려 지금 쓰는 운임표가 택배사 요금과 달라졌을 때 사용합니다."
                        )).wrap());
                        body.add_space(theme::SPACE_8);
                        let mut explanation=egui::text::LayoutJob::default();
                        for (line,bold) in [("별무리는 그동안 쌓인 ",false),("발생운임",true),
                            ("을 바탕으로 같은 상품 조합의 운임을 자동으로 불러옵니다.",false)]{
                            (if bold{typography::dialog_body(line).strong()}else{typography::dialog_body(line)}).append_to(
                                &mut explanation,body.style(),egui::FontSelection::Default,egui::Align::Center);
                        }
                        body.add(egui::Label::new(explanation).wrap());
                        body.add(egui::Label::new(typography::body_with_state(
                            "새 기준을 적용하면 기존 기록은 보관 처리하고, 더 이상 추천에 사용하지 않습니다.",
                            theme::TextState::ActionRequired).size(typography::FONT_CONTROL)).wrap());
                        body.add_space(theme::SPACE_12);
                        let table_budget=body.available_height().min(230.0);
                        crate::table::registry_table_reserved_rows_with_budget(
                            body,"freight-dispatch-basis-table",["선택","운임 기준","최초 등록일","사용 이력","상태"],
                            crate::table::RegistryColumns::balanced_text([42.0,64.0,96.0,326.0,72.0],3),
                            5,Some(table_budget),records.len(),None,
                            |i|crate::table::RowTone::SelectedIf(records[i]["id"].as_i64()==Some(chooser.selected)),
                            |row,cells,index,rect|{
                                let record=&records[index];
                                let id=record["id"].as_i64().unwrap_or(0);
                                let periods=rows(&record["periods"]);
                                let mut picked=chooser.selected==id;
                                if crate::checkbox::management_table_checkbox(row,cells[0],rect,&mut picked,
                                    !writing,("freight-basis-choice",id)).changed()&&picked{select=id;}
                                let more=periods.len().saturating_sub(1);
                                let mut period=periods.last().map(basis_period).unwrap_or_else(||"미사용".into());
                                if more>0{period.push_str(&format!("  외 {more}회"));}
                                let state=if active==id{"적용 중"}else if periods.is_empty(){"미적용"}else{"보관 중"};
                                for (col,value) in [(1,format!("기준 {id}")),(2,basis_date(&record["createdAt"])),
                                    (3,period),(4,state.into())]{
                                    crate::table::registry_cell(row,cells[col],&value,
                                        typography::ManagementTableCellRole::Text,true,(id,col));
                                }
                                if more>0&&crate::table::registry_row_hit(row,cells[3],
                                    row.make_persistent_id(("freight-more-periods",id)),!writing).clicked(){
                                    next_history=Some(id);
                                }
                            });
                    }));
                    let mut leave_history=false;
                    let mut create=false;
                    let mut apply=false;
                    let can_apply=enabled&&!writing&&select!=active&&records.iter().any(|r|r["id"]==select);
                    workspace.footer(|left|{
                        if history.is_none()&&crate::button::action(left,"새 기준 만들기",
                            theme::ButtonRole::Standard,enabled&&!writing).clicked(){
                            create=true;
                        }
                    },|right|{
                        if history.is_some(){
                            leave_history=crate::button::action(right,"기준 목록으로",theme::ButtonRole::Standard,!writing).clicked();
                        }else{
                            if crate::button::action(right,"선택한 기준 적용",theme::ButtonRole::Primary,can_apply).clicked(){
                                apply=true;
                            }
                            close|=crate::button::action(right,"취소",theme::ButtonRole::Standard,!writing).clicked();
                        }
                    });
                    if create{
                        *action=Some(("create_dispatch_basis".into(),json!({"dispatchLocationId":chooser.origin})));
                    }else if apply{
                        *action=Some(("apply_dispatch_basis".into(),json!({"dispatchLocationId":chooser.origin,"basisId":select})));
                    }
                    if leave_history{next_history=None;}
                });
            });
        if let Some(window)=window{
            crate::popup::modal_foreground_for_window(ctx,window_id);
            #[cfg(test)]
            crate::ui_test_support::record("freight basis chooser",window.response.rect);
            #[cfg(not(test))]
            let _=window;
        }
        chooser.selected=select;
        chooser.periods=next_history;
        close
    }

    /// Amount tariff registry and editor for sales path settings. Native FreightManager
    /// owns the read snapshot, CAS write, refresh and error handling.
    fn show_amount_editor_if_open(ctx:&egui::Context,area:egui::Rect,state:Option<&Value>,
        editor:&mut Option<AmountTariffEditor>,protected:&[String],enabled:bool,writing:bool,error:Option<&str>,
        action:&mut Option<(String,Value)>)->bool{
        if let Some(current)=editor.as_mut(){
            let record=state.and_then(|s|rows(&s["shipping"]["amountTariffs"]).iter()
                .find(|r|current.id.as_deref()==Some(text(r,"id"))));
            use bando_data_access::native_rules::amount_freight::{tariff_in_use,tariff_deletable};
            let active=record.is_some_and(|r|r["active"]!=false);
            let local_use=current.id.as_ref().is_some_and(|id|protected.contains(id));
            let used=local_use||state.zip(record).is_none_or(|(s,r)|tariff_in_use(s,r));
            let deletable=!local_use&&state.zip(record).is_some_and(|(s,r)|tariff_deletable(s,r));
            if current.confirm_delete{
                Self::show_amount_delete_confirmation(ctx,area,current,enabled&&deletable,writing,error,action);
            }else if Self::show_amount_tariff_editor(ctx,area,current,active,used,deletable,enabled,writing,error,action){
                *editor=None;
            }
            return true;
        }
        false
    }

    fn show_amount_registry(ctx:&egui::Context,area:egui::Rect,state:Option<&Value>,
        editor:&mut Option<AmountTariffEditor>,protected:&[String],enabled:bool,writing:bool,error:Option<&str>,
        action:&mut Option<(String,Value)>)->bool{
        if Self::show_amount_editor_if_open(ctx,area,state,editor,protected,enabled,writing,error,action){
            return false;
        }
        use bando_data_access::native_rules::amount_freight::registered_amount_tariff;
        let missing=Value::Null;
        let shipping=&state.unwrap_or(&missing)["shipping"];
        let records=rows(&shipping["amountTariffs"]);
        let ready=enabled&&shipping.is_object()&&!writing;
        let status=error.or(if !shipping.is_object(){Some("운임 정책을 불러오는 중입니다.")}else{None});
        let mut close=false;
        crate::popup::modal_backdrop(ctx,"amount-tariff-registry-backdrop",false);
        crate::popup::bounded_modal_window(ctx,"금액별 운임 관리","amount-tariff-registry",area,560.0).show(ctx,|ui|{
            crate::popup::modal_flow_workspace(ui,|workspace|{
                let actions=[("신규 등록",ready)];
                let (closed,event)=workspace.header_with_status_actions("금액별 운임 관리","닫기",!writing,status,&actions);
                close=closed;
                if event==Some(0){*editor=Some(AmountTariffEditor::create());}
                workspace.toolbar_body_region(area.height(),|body,body_budget|{
                    crate::table::registry_table_reserved_rows_with_budget(body,"amount-tariff-list",["정책명","기본 배송비","무료배송 기준","상태"],
                        crate::table::RegistryColumns::balanced_text([145.0,95.0,110.0,80.0],0).left_text_headings(),
                        10,Some(body_budget),records.len(),None,|_|crate::table::RowTone::SelectedIf(false),|row,cells,index,rect|{
                            let entry=&records[index];let id=text(entry,"id");
                            let values=[text(entry,"name").to_owned(),
                                as_fee(&entry["current"]["baseFee"]),as_fee(&entry["current"]["freeThreshold"]),
                                if entry["active"]==false{"사용 중지".into()}else{"사용 중".into()}];
                            let clicked=crate::table::registry_row_hit(row,rect,row.id().with("amount-tariff"),ready).clicked();
                            for (column,value) in values.iter().enumerate(){
                                crate::table::registry_cell(row,cells[column],value,if entry["active"]==false{typography::ManagementTableCellRole::Muted}else{typography::ManagementTableCellRole::Text},column>0,(id,column));
                            }
                            if clicked{
                                if let Ok(Some(rule))=registered_amount_tariff(shipping,id){
                                    *editor=Some(AmountTariffEditor::new(id,text(entry,"name"),rule));
                                }
                            }
                        });
                });
            });
        });
        close
    }
    pub(crate) fn channel_shipping_snapshot(&self)->Option<&Value>{
        if self.refresh_job.required(){return None;}
        self.state.as_ref().map(|state|&state["shipping"])
    }
    pub(crate) fn amount_policy_records(&self)->Option<&Value>{
        if self.refresh_job.required(){return None;}
        self.state.as_ref().map(|state|&state["shipping"]["amountTariffs"])
    }
    pub(crate) fn poll_amount_policies(&mut self,ctx:&egui::Context){self.poll(ctx.clone());}
    pub(crate) fn show_channel_amount_registry(&mut self,ctx:&egui::Context,area:egui::Rect,protected:&[String])->bool{
        self.poll(ctx.clone());
        let enabled=self.gateway.shipping_write_enabled()&&!self.refresh_job.required()&&!self.busy();
        let mut action=None;
        let close=Self::show_amount_registry(ctx,area,self.state.as_ref(),&mut self.amount_editor,protected,
            enabled,self.write_receiver.is_some(),self.error.as_deref(),&mut action);
        if let Some((kind,data))=action{self.write(kind,data,ctx.clone());}
        close
    }

    fn show_amount_delete_confirmation(ctx:&egui::Context,area:egui::Rect,editor:&mut AmountTariffEditor,
        enabled:bool,writing:bool,error:Option<&str>,action:&mut Option<(String,Value)>){
        // Same feedback signal for the freight page and channel-hosted registry.
        // A failed deletion must not insert a row or move the decision buttons.
        crate::floating_notice::sync(ctx,"freight.error","freight.action",
            crate::floating_notice::Tone::Error,error);
        crate::popup::modal_backdrop(ctx,"amount-tariff-delete-backdrop",false);
        let decision=crate::popup::show_delete_confirmation(
            ctx,area,"amount-tariff-delete","운임 정책 삭제","삭제",
            !writing,enabled&&!writing,crate::popup::DeleteBody::Plain,|body|{
                body.add(egui::Label::new(typography::body(&format!("'{}' 정책을 삭제할까요?",editor.name))).wrap());
                if !enabled&&!writing{body.label(typography::body("사용 중인 정책 또는 이력이 있는 정책은 삭제할 수 없습니다."));}
            });
        match decision{
            crate::popup::ConfirmDecision::Cancel=>editor.confirm_delete=false,
            crate::popup::ConfirmDecision::Confirm=>{
                if enabled&&!writing{
                    if let Some(id)=editor.id.as_ref(){*action=Some(("delete_amount_tariff".into(),json!({"tariffId":id})));}
                }
            }
            crate::popup::ConfirmDecision::Pending=>{}
        }
    }

    fn show_amount_tariff_editor(ctx:&egui::Context,area:egui::Rect,editor:&mut AmountTariffEditor,
        active:bool,used:bool,deletable:bool,enabled:bool,writing:bool,error:Option<&str>,action:&mut Option<(String,Value)>)->bool{
        use crate::settings_view::settings_layout::{self,DetailAction};
        use crate::ui_primitives::FormLabel;
        let width=crate::popup::modal_bounded_content_width(area.width(),420.0);
        let editing=editor.id.is_some();
        let height=crate::popup::maximum_fixed_form_body_height(area,width,theme::SPACE_24,|_|[(3,3.0*theme::INPUT_HEIGHT),if editing{(2,2.0*theme::INPUT_HEIGHT)}else{(0,0.0)}]);
        let mut cancel=false;
        let mut detail=None;
        crate::popup::modal_backdrop(ctx,"amount-tariff-backdrop",false);
        let close=crate::popup::fixed_form_editor_window(ctx,"금액별 운임 설정","amount-tariff-editor",area,width,height,!writing,|workspace|{
            crate::settings_view::settings_layout::editor_sections(workspace,"amount-tariff-body",height,enabled,true,editor,|sections,editor|{
                sections.section("운임 정책",|ui|{
                    crate::popup::modal_grid_row(ui,FormLabel::required("정책명",!editing&&editor.name.trim().is_empty()),|line|{
                        if editor.id.is_some(){crate::ui_primitives::form_value(line,&editor.name);}
                        else{let width=line.available_width();crate::input::flexible_text_field(line,&mut editor.name,width,"");}
                    });
                    crate::popup::modal_grid_row(ui,FormLabel::required("무료배송 기준",crate::input::parse_money_input(&editor.threshold).is_none()),|line|{
                        crate::input::money_field(line,&mut editor.threshold,enabled);
                    });
                    crate::popup::modal_grid_row(ui,FormLabel::required("기본 배송비",crate::input::parse_money_input(&editor.fee).is_none()),|line|{
                        crate::input::money_field(line,&mut editor.fee,enabled);
                    });
                });
                if editing{
                    sections.section("상세 관리",|ui|{
                        let blocked=editor.dirty().then_some("변경 내용을 저장하거나 취소한 후 실행하세요.");
                        let toggle=blocked.or((active&&used).then_some("연결된 운임 정책은 일시 중지할 수 없습니다."));
                        let delete=blocked.or((!deletable).then_some("사용 중이거나 이력이 있는 정책은 삭제할 수 없습니다."));
                        detail=settings_layout::detail_actions(ui,active,None,toggle,delete);
                    });
                }
                (error,theme::message_ink(theme::MessageInkRole::Danger))
            });
            workspace.footer(|left|{
                cancel=crate::button::action(left,"취소",theme::ButtonRole::Standard,!writing).clicked();
            },|right|{
                let rule=editor.rule();
                if crate::button::action(right,"저장",theme::ButtonRole::Primary,enabled&&rule.is_some()).clicked(){
                    if let Some(rule)=rule{*action=Some(editor.action(rule));}
                }
            });
        });
        if !cancel&&!close&&enabled&&!writing&&!editor.dirty(){
            match detail{
                Some(DetailAction::Toggle) if !active||!used=>{
                    if let Some(id)=editor.id.as_ref(){*action=Some(("set_amount_tariff_active".into(),json!({"tariffId":id,"active":!active})));}
                }
                Some(DetailAction::Delete) if deletable=>editor.confirm_delete=true,
                _=>{}
            }
        }
        cancel||close
    }

    fn show_history(
        ui: &mut Ui, shipping: &Value, projection: &Value,
        exception: &mut Option<(String,String)>,
        sort:&mut Option<HistorySort>,origin:&str,enabled:bool,open_basis:&mut bool,
    ) {
        // A single visible combination table must take the same full-height
        // primary card as the two freight master lists. When archived group
        // history is explicitly restored, retain the multi-card behavior.
        let single_list=!SHOW_PREVIOUS_GROUP_FREIGHT_HISTORY;
        let card_min_height=if single_list{
            crate::card::management_master_table_card_min_inner_height(ui)
        }else{0.0};
        let frame=if single_list{
            crate::card::management_master_table_frame()
        }else{crate::card::section_frame()};
        let _history_card=frame.show(ui, |section| {
            if single_list{
                crate::card::fill_management_primary_card(section,card_min_height);
            }
            let (toolbar,_)=section.shared_allocate_exact_size(
                egui::vec2(section.available_width(),theme::INPUT_HEIGHT),egui::Sense::hover());
            *open_basis=crate::ui_layout::management_toolbar_slot(section,"freight-basis-toolbar",toolbar,
                egui::Layout::right_to_left(egui::Align::Center),false,true,|tools|
                    crate::button::action(tools,"적용할 운임 기준 선택",theme::ButtonRole::Standard,enabled)
                ).clicked();
            let prior_gap=section.spacing().item_spacing.y;
            crate::ui_layout::apply_spacing_role(section,crate::ui_layout::SpacingRole::ExplicitVertical);
            let combinations=rows(&shipping["combinations"]);
            // Keep React's original newest-first order unless the user
            // explicitly sorts a meaningful column.
            let mut ordered:Vec<&Value>=combinations.iter().rev()
                .filter(|record|bando_data_access::combination_origin(record)==origin).collect();
            if let Some(active_sort)=*sort{
                ordered.sort_by_cached_key(|record|{
                    let key=match active_sort.column{
                        HistorySortColumn::Combination=>
                            text(record,"description").to_lowercase(),
                        HistorySortColumn::Charge=>record["charge"].as_i64()
                            .map(|n|format!("{n:020}")).unwrap_or_default(),
                        HistorySortColumn::Actual=>record["actual"].as_i64()
                            .map(|n|format!("{n:020}")).unwrap_or_default(),
                        HistorySortColumn::Basis=>match projection["currentCombinations"]
                            .get(text(record,"id")).and_then(Value::as_bool){
                                Some(true)=>"2",Some(false)=>"1",None=>"0"
                            }.to_owned(),
                    };
                    (key,text(record,"id").to_owned())
                });
                if active_sort.direction==FreightSortDirection::Descending{
                    ordered.reverse();
                }
            }
            freight_history_table(
                section,"freight-verified-combinations",
                ["조합","청구 운임","발생 운임","기준"],
                theme::FREIGHT_COMBINATION_HISTORY_COL_WIDTHS,
                [1.0,0.0,0.0,0.0],ordered.len(),Some(sort),
                if single_list{Some(card_min_height)}else{None},
                true,exception.is_none(),
                if ordered.is_empty(){
                    Some("등록된 배송 조합이 없습니다.")
                }else{None},
                |row,cells,index|{
                    let record=ordered[index];
                    let id=text(record,"id");
                    crate::table::management_shortened_data_cell(
                            row,cells[0],text(record,"description"),text(record,"description"),typography::ManagementTableCellRole::Text,
                            egui::Align2::LEFT_CENTER,("freight-history-cell",(id,0)),crate::table::ManagementCellInset::SymmetricSix
                        );
                    for (column,key) in [(1,"charge"),(2,"actual")]{
                        let fee=as_fee(&record[key]);
                        crate::table::management_shortened_data_cell(
                            row,cells[column],&fee,&fee,typography::ManagementTableCellRole::Money,
                            egui::Align2::RIGHT_CENTER,("freight-history-cell",(id,column)),crate::table::ManagementCellInset::SymmetricSix
                        );
                    }
                    let validity=projection["currentCombinations"]
                        .get(id).and_then(Value::as_bool);
                    let status=combination_status(validity);
                    crate::table::management_shortened_data_cell(
                            row,cells[3],status,status,typography::ManagementTableCellRole::Status,
                            egui::Align2::CENTER_CENTER,("freight-history-cell",(id,3)),crate::table::ManagementCellInset::SymmetricSix
                        );
                    if exception.is_none(){
                        let rect=cells.iter().copied().reduce(|a,b|a.union(b)).unwrap_or(egui::Rect::NOTHING);
                        let hit=crate::table::editable_cell_hit(row,rect.intersect(row.clip_rect()),
                            row.make_persistent_id(("freight-history-detail",id)),true,
                            egui::CursorIcon::PointingHand,false,"");
                        if hit.clicked(){
                            *exception=Some((id.to_owned(),record["charge"].as_i64()
                                .map(|n|n.to_string()).unwrap_or_default()));
                        }
                    }

                }
            );
            crate::table::restore_management_table_spacing(section,prior_gap);
        });
        #[cfg(test)]
        crate::ui_test_support::record(if single_list{"master card"}else{"section card"},_history_card.response.rect);
        // Hidden by user request; do not move the feature to group management
        // or disable Rust history persistence. The 12pt gap is also conditional
        // so no empty block remains below the combination table.
        if SHOW_PREVIOUS_GROUP_FREIGHT_HISTORY {
            ui.add_space(theme::SPACE_12);
            crate::card::measured_management_section_card(ui,|section| {
                section.label(typography::section_heading("이전 그룹 운임 기준"));
            crate::ui_primitives::section_divider(section);
            // Preserve the existing group-by-group expand/collapse behavior.
            // Expanded histories become one-row-per-version fixed tables,
            // rather than unaligned long sentences.
            for group in rows(&shipping["groups"]).iter().filter(|g|
                active(g)&&bando_data_access::shipping_group_origin(g)==origin){
                let group_id=text(group,"id");
                let history=rows(&group["history"]);
                crate::button::collapsing_header(format!(
                    "{} / {}개 기준",text(group,"name"),history.len()
                )).id_salt(("freight-history",group_id))
                    .show(section,|body|{
                        if history.is_empty(){
                            crate::ui_primitives::management_body_state_inline(body,"이전 기준이 없습니다.");
                            return;
                        }
                        let table_id=format!("freight-history-group-{group_id}");
                        freight_history_table(
                            body,&table_id,
                            ["기준 일자","최대 묶음 수량","수량별 배송비",
                             "기존 개당 기준","사용자 참고 메모","버전"],
                            theme::FREIGHT_GROUP_HISTORY_COL_WIDTHS,
                            [0.10,0.0,0.55,0.0,0.35,0.0],history.len(),None,
                            None,false,false,None,
                            |row,cells,index|{
                                let old=&history[index];
                                let at=text(old,"at");
                                let display_date=at.split('T').next()
                                    .filter(|date|!date.is_empty())
                                    .unwrap_or("날짜 미확인");
                                crate::table::management_shortened_data_cell(
                            row,cells[0],display_date,display_date,typography::ManagementTableCellRole::Text,
                            egui::Align2::LEFT_CENTER,("freight-history-cell",(group_id,index,0)),crate::table::ManagementCellInset::SymmetricSix
                        );
                                let bundle=group_bundle_summary(old);
                                crate::table::management_shortened_data_cell(
                            row,cells[1],&bundle,&bundle,typography::ManagementTableCellRole::Quantity,
                            egui::Align2::RIGHT_CENTER,("freight-history-cell",(group_id,index,1)),crate::table::ManagementCellInset::SymmetricSix
                        );
                                let fees=group_history_fee_summary(old);
                                crate::table::management_shortened_data_cell(
                            row,cells[2],&fees,&fees,typography::ManagementTableCellRole::Money,
                            egui::Align2::LEFT_CENTER,("freight-history-cell",(group_id,index,2)),crate::table::ManagementCellInset::SymmetricSix
                        );
                                let each=as_fee(&old["perItem"]);
                                crate::table::management_shortened_data_cell(
                            row,cells[3],&each,&each,typography::ManagementTableCellRole::Money,
                            egui::Align2::RIGHT_CENTER,("freight-history-cell",(group_id,index,3)),crate::table::ManagementCellInset::SymmetricSix
                        );
                                let note=text(old,"notes");
                                crate::table::management_shortened_data_cell(
                            row,cells[4],if note.is_empty(){"-"}else{note},note,typography::ManagementTableCellRole::Description,
                            egui::Align2::LEFT_CENTER,("freight-history-cell",(group_id,index,4)),crate::table::ManagementCellInset::SymmetricSix
                        );
                                let version=match old.get("version"){
                                    Some(Value::String(value))=>value.to_owned(),
                                    Some(value) if !value.is_null()=>value.to_string(),
                                    _=>"-".to_owned(),
                                };
                                crate::table::management_shortened_data_cell(
                            row,cells[5],&version,&version,typography::ManagementTableCellRole::Status,
                            egui::Align2::CENTER_CENTER,("freight-history-cell",(group_id,index,5)),crate::table::ManagementCellInset::SymmetricSix
                        );
                            }
                        );
                    });
            }
            });
        }
    }
}


fn group_history_fee_summary(rule:&Value)->String{
    // A historic null means "unconfirmed", not "missing". Zero is a
    // confirmed amount and must remain visible in the archived record.
    let ordered=rule["fees"].as_object().into_iter().flatten()
        .filter_map(|(key,fee)|Some((key.parse::<i64>().ok()?,fee)))
        .collect::<BTreeMap<_,_>>();
    let fees=ordered.into_iter().map(|(count,fee)|
        format!("{count}개 {}",if fee.is_null(){
            "미확정".to_owned()
        }else{as_fee(fee)})
    ).collect::<Vec<_>>();
    if fees.is_empty(){"운임 미등록".to_owned()}else{fees.join(" / ")}
}

/// Common freight history table geometry, shared between combination history
/// and expanded historical group versions. The fixed header is outside the
/// virtual row scroll, with the same column origins and gutter reservation.
#[allow(clippy::too_many_arguments)]
fn freight_history_table<const N:usize>(
    ui:&mut Ui,id:&str,titles:[&str;N],bases:[f32;N],shares:[f32;N],
    total_rows:usize,mut sort:Option<&mut Option<HistorySort>>,
    single_list_card_min_height:Option<f32>,
    follows_master_toolbar:bool,interactive:bool,empty_message:Option<&str>,
    mut render_row:impl FnMut(&mut Ui,&[egui::Rect;N],usize),
){
    let old_spacing=crate::table::management_table_container_style(ui);
    let minimum=bases.iter().sum::<f32>()
        +N.saturating_sub(1) as f32*theme::FREIGHT_ASSIGNMENT_COL_GAP;
    crate::table::show(ui,if follows_master_toolbar{crate::table::Header::WithoutToolbar(minimum)}else{crate::table::Header::List(minimum)},|ui,layout|{
    let width=layout.table_width;
    let widths=theme::management_weighted_columns(
        bases,shares,width,theme::FREIGHT_ASSIGNMENT_COL_GAP
    );
    let header_rect=layout.header_rect;
    let scroll_max_height=if let Some(card_min_height)=single_list_card_min_height{
        // Same remaining-card-height calculation used by assignment/rates.
        crate::scrollbar::management_single_list_scroll_height(
            ui,card_min_height,0.0
        )
    }else{
        // Only for deliberately enabled MULTI-card archived history.
        ui.ctx().content_rect().height()*theme::MANAGEMENT_TABLE_VIEWPORT_FRACTION
    };
    let mut first_row_left=None;
    let scroll=crate::table::fixed_rows(
                ui,crate::table::Viewport{width:width,height:scroll_max_height},
                id,theme::FREIGHT_ASSIGNMENT_ROW_HEIGHT,total_rows,
                |table,visible_rows|{
            let first=visible_rows.start;
            let origin=table.max_rect().min;
            for index in visible_rows {
                let row_rect=crate::table::fixed_row_rect(origin,index,first,width,theme::FREIGHT_ASSIGNMENT_ROW_HEIGHT);
                #[cfg(test)]
                crate::ui_test_support::record("data row",row_rect);
                first_row_left.get_or_insert(row_rect.left());
                crate::table::fixed_row(table,(id,index),row_rect,index,&widths,theme::FREIGHT_ASSIGNMENT_COL_GAP,crate::table::RowTone::Interactive(interactive),|row,cells|{
                        render_row(row,&cells,index);

                    }
                );
            }
        }
    );
    crate::table::restore_management_table_style(ui,old_spacing);
    let left=first_row_left.unwrap_or(
        header_rect.left()-scroll.state.offset.x
    );
    let columns=crate::table::management_table_cells(
        egui::pos2(left,header_rect.top()),&widths,header_rect.height(),theme::FREIGHT_ASSIGNMENT_COL_GAP);
    crate::table::header_columns(ui,header_rect,layout.header_content_rect,&columns,theme::FREIGHT_ASSIGNMENT_COL_GAP,|ui,header_text_rect|{
    for (index,title) in titles.iter().enumerate(){
        let cell=columns[index];
        let label=typography::management_table_header_galley(ui,title);
        let mut indicator=None;
        if let (Some(slot),Some(column))=(
            sort.as_mut(),HistorySort::column_at(index)
        ){
            let current=**slot;
            let (glyph,color)=match current
                .filter(|value|value.column==column)
                .map(|value|value.direction){
                    Some(FreightSortDirection::Ascending)=>
                        ("▲",theme::icon_ink(theme::IconRole::SortIndicator,theme::VisualState::Selected)),
                    Some(FreightSortDirection::Descending)=>
                        ("▼",theme::icon_ink(theme::IconRole::SortIndicator,theme::VisualState::Selected)),
                    None=>("↕",theme::icon_ink(theme::IconRole::SortIndicator,theme::VisualState::Normal)),
                };
            let hit=cell.intersect(header_text_rect);
            if hit.width()>0.0 && hit.height()>0.0{
                let next=HistorySort::next(current,column);

                if crate::table::sort_clicked(ui,hit,(id,"history-sort",index)){
                    **slot=next;
                    ui.ctx().request_repaint();
                }
            }
            indicator=Some((
                typography::management_table_header_galley(ui,glyph),color
            ));
        }
        let alignment=if sort.is_some(){
            match index{1|2=>crate::table::HeadingAlign::Right{inset:6.0,min_left:None},3|4=>crate::table::HeadingAlign::Center{min_left:None},_=>crate::table::HeadingAlign::Left(6.0)}
        }else{
            match index{2|3=>crate::table::HeadingAlign::Right{inset:6.0,min_left:None},4|5=>crate::table::HeadingAlign::Center{min_left:None},_=>crate::table::HeadingAlign::Left(6.0)}
        };
        crate::table::heading(ui,cell,header_text_rect,cell.intersect(header_text_rect),alignment,label,indicator);
    }


                ()
            });

    if total_rows==0 {
        if let Some(message)=empty_message {
            // D-type state paints in the body, with no extra title/footer
            // allocation that could raise or lower the fixed header.
            let body=scroll.geometry.data_rect(layout).intersect(ui.clip_rect());
            crate::status_notice::management_body_state_overlay(ui,body,Some(message));
        }
    }

            (scroll.geometry,())
        });
}

/// Only Freight management currently trials the 16pt page-title inset.
/// The heading, all three sub-tabs and four KPI cards share the same left
/// guide as the content INSIDE the 16pt section frame. This intentionally
/// leaves the section frame's OUTER border at the shared 59th-round anchor.
/// Keeping the inset local avoids moving Reception or other management pages.

/// Render one of four independent KPI cards. Visual hierarchy is deliberately
/// numeric-first: 28pt value, then a muted 13pt label, both centered.
/// The card itself stays fixed at 228pt wide, with proportional internal spacing.
fn summary(ui:&mut Ui,label:&str,count:usize){
    crate::card::management_summary_card(ui,label,count);
}


#[cfg(test)]
mod rate_toolbar_tests{
    use super::*;

    #[test]
    fn amount_tariff_required_labels_replace_inline_prompt_and_gate_save(){
        use crate::ui_test_support::painted_text_rects;
        let ctx=crate::ui_test_support::test_context();
        let screen=egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1000.0,800.0));
        let draw=|editor:&mut AmountTariffEditor,events:Vec<egui::Event>|{
            let mut action=None;
            let output=ctx.run(egui::RawInput{screen_rect:Some(screen),time:Some(ctx.input(|i|i.time)+0.05),
                events,..Default::default()},|ctx|{
                FreightManager::show_amount_tariff_editor(ctx,screen.shrink(12.0),editor,
                    true,false,true,true,false,None,&mut action);
            });
            (output,action)
        };
        let mut editor=AmountTariffEditor::create();
        for (name,threshold,fee,expected) in [
            ("","","",vec!["정책명","무료배송 기준","기본 배송비"]),
            ("검증 정책","x","0",vec!["무료배송 기준"]),
            ("검증 정책","0","0",vec![]),
        ]{
            editor.name=name.into();
            editor.threshold=threshold.into();
            editor.fee=fee.into();
            for _ in 0..3{let _=draw(&mut editor,vec![]);}
            let (out,_)=draw(&mut editor,vec![]);
            assert!(painted_text_rects(&out,"정책명과 올바른 금액을 입력하세요.").is_empty());
            // The asterisk is a symbol with its own ink box; a font line
            // rectangle does not express the visible star or label position.
            let labels=crate::ui_test_support::painted_labels(&out,screen);
            let stars:Vec<_>=labels.iter().filter(|paint|paint.text=="*").collect();
            assert_eq!(stars.len(),expected.len());
            for label in &expected{
                let label_rect=labels.iter().find(|paint|paint.text==*label).expect("required tariff label").ink;
                assert!(stars.iter().any(|star|star.ink.right()<=label_rect.left()+1.0
                    &&(star.ink.center().y-label_rect.center().y).abs()<3.0),"star must visibly precede {label}");
            }
            let save=painted_text_rects(&out,"저장").into_iter().next().expect("save action").0.center();
            assert!(draw(&mut editor,vec![egui::Event::PointerMoved(save)]).1.is_none());
            let mut saved=false;
            for pressed in [true,false]{
                let (_,action)=draw(&mut editor,vec![egui::Event::PointerButton{
                    pos:save,button:egui::PointerButton::Primary,pressed,modifiers:egui::Modifiers::NONE}]);
                if let Some((name,_))=action{assert_eq!(name,"create_amount_tariff");saved=true;}
            }
            assert_eq!(saved,expected.is_empty());
        }
    }

    #[test]
    fn amount_tariff_confirmation_preserves_protected_channel_draft_and_exact_delete_id(){
        use crate::ui_test_support::painted_text_rects;
        use bando_data_access::native_rules::amount_freight::AmountTariff;
        let ctx=crate::ui_test_support::test_context();
        let screen=egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1000.0,800.0));
        let area=screen.shrink(12.0);
        let state=json!({"settings":{"salesChannels":[]},"orders":[],"shipping":{"amountTariffs":[{
            "id":"test-tariff-a","name":"합성 운임","active":true,
            "current":{"version":"test-version-a","at":"2026-12-14","freeThreshold":80000,"baseFee":3000},
            "history":[]
        }]}});
        let before=state.clone();
        let mut editor=Some(AmountTariffEditor::new("test-tariff-a","합성 운임",AmountTariff{free_threshold:80000,base_fee:3000}));
        editor.as_mut().unwrap().confirm_delete=true;
        let draw=|editor:&mut Option<AmountTariffEditor>,protected:&[String],writing:bool,events:Vec<egui::Event>|{
            let mut action=None;
            let output=ctx.run(egui::RawInput{screen_rect:Some(screen),time:Some(ctx.input(|i|i.time)+0.05),
                predicted_dt:0.05,events,..Default::default()},|ctx|{
                egui::CentralPanel::default().show(ctx,|_|{});
                assert!(!FreightManager::show_amount_registry(ctx,area,Some(&state),editor,protected,true,writing,None,&mut action));
            });
            (output,action)
        };
        let click=|editor:&mut Option<AmountTariffEditor>,protected:&[String],writing:bool,label:&str|{
            for _ in 0..3{assert!(draw(editor,protected,writing,vec![]).1.is_none());}
            let (output,_)=draw(editor,protected,writing,vec![]);
            let pos=painted_text_rects(&output,label).into_iter()
                .find(|(rect,clip)|rect.is_positive()&&clip.expand(0.5).contains_rect(*rect))
                .unwrap_or_else(||panic!("unreachable tariff confirmation: {label}")).0.center();
            assert!(draw(editor,protected,writing,vec![egui::Event::PointerMoved(pos)]).1.is_none());
            let mut action=None;
            for pressed in [true,false]{
                let (_,event)=draw(editor,protected,writing,vec![egui::Event::PointerButton{
                    pos,button:egui::PointerButton::Primary,pressed,modifiers:egui::Modifiers::NONE}]);
                if event.is_some(){assert!(action.is_none());action=event;}
            }
            action
        };
        let protected=["test-tariff-a".to_owned()];
        assert!(click(&mut editor,&protected,false,"삭제").is_none());
        assert!(editor.as_ref().unwrap().confirm_delete);
        assert!(click(&mut editor,&[],true,"삭제").is_none());
        assert!(editor.as_ref().unwrap().confirm_delete);
        assert!(click(&mut editor,&protected,false,"취소").is_none());
        assert!(!editor.as_ref().unwrap().confirm_delete);
        editor.as_mut().unwrap().confirm_delete=true;
        assert_eq!(click(&mut editor,&[],false,"삭제"),
            Some(("delete_amount_tariff".to_owned(),json!({"tariffId":"test-tariff-a"}))));
        assert_eq!(state,before,"confirmation emits an intent, not a storage mutation");
    }

    #[test]
    fn group_editor_has_no_rate_basis_reset_action(){
        let source=include_str!("freight_manager.rs");
        let editor=source.split_once("    fn render_rate_editor(").unwrap().1
            .split_once("    fn group_rate_dialog(").unwrap().0;
        assert!(!editor.contains("\"기준 변경\""));
        assert!(!editor.contains("request_basis"));
        assert!(editor.contains("\"그룹 삭제\""));
        assert!(editor.contains("\"변경사항 저장\""));
        let history=source.lines().skip_while(|line|line.trim()!="fn show_history(")
            .skip(1).take_while(|line|*line!="    }").collect::<Vec<_>>().join("\n");
        assert!(history.contains("\"적용할 운임 기준 선택\""));
        assert!(!source.contains(&["전체 운임", " 기준 변경"].concat()));
    }

    #[test]
    fn freight_group_member_and_fee_tables_share_vertical_edges(){
        let ctx=crate::ui_test_support::test_context();
        let screen=egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1050.0,900.0));
        for (members,bundle) in [(0,0),(6,4),(14,12)]{
            let names=(0..members).map(|i|format!("검증 상품 {i}")).collect::<Vec<_>>();
            let mut editor=RateEditor::new("geometry-group","검증 그룹",&json!({"maxBundle":bundle,"fees":{},"notes":"검증 메모"}));
            for _ in 0..3{
                let _=ctx.run(egui::RawInput{screen_rect:Some(screen),..Default::default()},|ctx|{
                    crate::ui_test_support::TRACE.with(|trace|*trace.borrow_mut()=Some(Vec::new()));
                    egui::CentralPanel::default().show(ctx,|ui|{
                        FreightManager::group_rate_dialog(ui,&mut editor,&names,true,true);
                    });
                });
                let samples=crate::ui_test_support::TRACE.with(|trace|trace.borrow_mut().take().unwrap());
                for role in ["table header","table perimeter"]{
                    let mut rects=samples.iter().filter(|(name,_)|*name==role).map(|(_,rect)|*rect).collect::<Vec<_>>();
                    rects.sort_by(|a,b|a.left().total_cmp(&b.left()));
                    assert_eq!(rects.len(),2,"{role}: {rects:?}");
                    assert!((rects[0].top()-rects[1].top()).abs()<=0.5,"{role} top mismatch: {rects:?}");
                    assert!((rects[0].bottom()-rects[1].bottom()).abs()<=0.5,"{role} bottom mismatch: {rects:?}");
                    assert!(rects[0].right()<rects[1].left(),"table columns overlap: {rects:?}");
                }
            }
            assert_eq!(editor.notes,"검증 메모");
        }
    }

    #[test]
    fn history_header_matches_master_toolbar_origin_without_fake_toolbar(){
        let ctx=egui::Context::default();
        typography::install(&ctx);
        let mut input=egui::RawInput::default();
        input.screen_rect=Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,egui::vec2(1350.0,880.0)
        ));
        let mut measured=None;
        let _=ctx.run(input,|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                crate::card::management_master_table_frame().show(ui,|section|{
                    crate::ui_layout::apply_spacing_role(section,crate::ui_layout::SpacingRole::ExplicitVertical);
                    let top=section.cursor().top();
                    let layout=crate::table::management_sticky_table_header_without_toolbar(
                        section,theme::FREIGHT_COMBINATION_HISTORY_COL_WIDTHS
                            .iter().sum::<f32>()
                            +3.0*theme::FREIGHT_ASSIGNMENT_COL_GAP
                    );
                    measured=Some((top,layout.header_rect,layout.header_content_rect));
                });
            });
        });
        let (top,header,content)=measured.expect("history header measured");
        let expected_gap=theme::INPUT_HEIGHT+
            theme::SECTION_DIVIDER_GAP+
            theme::SOFT_DIVIDER_WIDTH+
            theme::SECTION_DIVIDER_GAP;
        assert!((expected_gap-61.0).abs()<0.01);
        assert!((header.top()-top-expected_gap).abs()<0.01,
            "history header must stay at master's 36pt + 25pt origin");
        assert!((header.height()-theme::MANAGEMENT_TABLE_HEADER_HEIGHT).abs()<0.01);
        assert!((content.height()-theme::MANAGEMENT_TABLE_HEADER_HEIGHT).abs()<0.01);
    }

    #[test]
    fn visible_combination_history_uses_one_master_height_table(){
        assert!(!SHOW_PREVIOUS_GROUP_FREIGHT_HISTORY,
            "the archived group section is deliberately hidden");
        // The single-list card chooses the common remaining-height helper,
        // while the 60% viewport cap is ONLY for a future multi-card report.
        let widths=theme::FREIGHT_COMBINATION_HISTORY_COL_WIDTHS;
        assert_eq!(widths.len(),4);
        assert_eq!(theme::MANAGEMENT_MASTER_TABLE_BOTTOM_PADDING,
            theme::SECTION_PADDING);
    }

    #[test]
    fn prior_group_freight_history_is_hidden_without_disabling_persistence(){
        // The UI flag must not be conflated with the Rust shipping history
        // actions. Those continue to preserve old rules for later access.
        assert!(!SHOW_PREVIOUS_GROUP_FREIGHT_HISTORY);
    }

    #[test]
    fn four_column_combination_history_preserves_existing_table_width(){
        let widths=theme::FREIGHT_COMBINATION_HISTORY_COL_WIDTHS;
        let gap=theme::FREIGHT_ASSIGNMENT_COL_GAP;
        assert_eq!(widths.len(),4);
        assert!((widths.iter().sum::<f32>()+3.0*gap-1229.0).abs()<0.01);
        assert!(matches!(
            HistorySort::column_at(0),Some(HistorySortColumn::Combination)
        ));
        assert!(matches!(
            HistorySort::column_at(1),Some(HistorySortColumn::Charge)
        ));
        assert!(matches!(
            HistorySort::column_at(2),Some(HistorySortColumn::Actual)
        ));
        assert!(matches!(
            HistorySort::column_at(3),Some(HistorySortColumn::Basis)
        ));
        assert!(HistorySort::column_at(4).is_none(),
            "no redundant action column remains");
        let expanded=theme::FREIGHT_GROUP_HISTORY_COL_WIDTHS;
        assert_eq!(expanded.len(),6,"archived group history retains its columns");
    }

    #[test]
    fn three_tabs_keep_basis_in_scoped_history(){
        assert_eq!(FreightTab::ALL.len(),3);
        assert!(matches!(FreightTab::ALL[2],FreightTab::History));
        assert_eq!(FreightTab::LABELS,["배송 그룹 편성","배송 그룹 관리","조합 / 기준 이력"]);
    }

    #[test]
    fn search_and_group_add_share_a_centered_master_toolbar(){
        let ctx=egui::Context::default();
        typography::install(&ctx);
        let mut input=egui::RawInput::default();
        input.screen_rect=Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,egui::vec2(1160.0,800.0)
        ));
        let mut measured=None;
        let _=ctx.run(input,|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                let mut search=String::new();
                let (add,toolbar,field)=
                    FreightManager::rate_toolbar(ui,&mut search,true);
                measured=Some((add.rect,toolbar,field.map(|r|r.rect)));
            });
        });
        let (add,toolbar,search)=measured.expect("rate toolbar rendered");
        let search=search.expect("search must be visible in desktop layout");
        assert!((toolbar.height()-theme::INPUT_HEIGHT).abs()<0.01);
        assert!((search.left()-toolbar.left()).abs()<0.01);
        assert!((search.center().y-toolbar.center().y).abs()<0.01);
        assert!((add.center().y-toolbar.center().y).abs()<0.01);
        assert!(search.right()+theme::SPACE_12<=add.left()+0.01,
            "search must not overlap group addition");
        assert!((add.right()-toolbar.right()).abs()<0.01);
    }

    #[test]
    fn rate_editor_members_reuse_snapshot_until_publication_and_skip_product_editor(){
        let mut cache=crate::screen_refresh::ViewProjectionCache::default();
        let mut state=json!({"shipping":{"groups":[{"id":"a"},{"id":"b"}]},"products":[
            {"id":"p1","name":"709","subtitle":"민판","shippingGroupId":"a"},
            {"id":"p2","name":"GT-1","shippingGroupId":"a"},
            {"id":"p3","name":"TS","shippingGroupId":"b"},
            {"id":"p4","name":"inactive","shippingGroupId":"a","active":false},
            {"id":"p5","name":"demo","shippingGroupId":"a","catalog":"DEMO"},
            {"id":"p6","name":"archived","shippingGroupId":"a","deletedAt":"2026-11-01"}
        ]});
        assert!(rate_editor_members(&mut cache,Some(&state),None).is_none());
        let first=rate_editor_members(&mut cache,Some(&state),Some("a")).unwrap();
        assert_eq!(&*first,&["709 / 민판","GT-1","inactive"]);
        for _ in 0..100{
            assert!(Arc::ptr_eq(&first,&rate_editor_members(&mut cache,Some(&state),Some("a")).unwrap()));
        }
        assert_eq!(&*rate_editor_members(&mut cache,Some(&state),Some("b")).unwrap(),&["TS"]);
        state["products"][0]["shippingGroupId"]=json!("b");
        cache.invalidate();
        assert_eq!(&*rate_editor_members(&mut cache,Some(&state),Some("a")).unwrap(),&["GT-1","inactive"]);
        assert_eq!(&*rate_editor_members(&mut cache,Some(&state),Some("b")).unwrap(),&["709 / 민판","TS"]);
    }

    #[test]
    fn freight_registered_ids_match_unfiltered_management_query(){
        let state=json!({"products":[
            {"id":"live","active":true},
            {"id":"inactive","active":false},
            {"id":"archived","deletedAt":"2026-11-01"},
            {"id":"superseded","supersededBy":"live"},
            {"id":"demo","catalog":"DEMO"},
            {"id":"demo-option","variants":[{"source":"DEMO"}]}
        ]});
        let freight_ids=rows(&state["products"]).iter()
            .filter(|p|registered_product(p))
            .map(|p|text(p,"id")).collect::<Vec<_>>();
        let ids=crate::catalog_query_bridge::management_products(&json!({"state":&state})).unwrap();
        assert_eq!(json!(freight_ids),ids);
        assert_eq!(ids,json!(["live","inactive"]));
    }
    #[test]
    fn registered_product_membership_uses_persisted_group_id(){
        let data=vec![
            serde_json::json!({
                "id":"p1","name":"709","subtitle":"민판",
                "shippingGroupId":"group-a"
            }),
            serde_json::json!({
                "id":"p2","name":"GT-1","shippingGroupId":"group-a"
            }),
            serde_json::json!({
                "id":"p3","name":"TS","shippingGroupId":"group-b"
            }),
            serde_json::json!({
                "id":"p4","name":"미지정"
            }),
        ];
        let products=data.iter().collect::<Vec<_>>();
        let indexed=group_product_labels(&products);
        assert_eq!(indexed["group-a"],vec!["709 / 민판","GT-1"]);
        assert_eq!(indexed["group-b"],vec!["TS"]);
        assert_eq!(indexed.len(),2);
        assert!(!indexed.contains_key(""));
    }

    #[test]
    fn three_column_rate_table_prioritizes_group_name_and_membership(){
        let base=theme::FREIGHT_RATE_COL_WIDTHS;
        let gap=theme::FREIGHT_ASSIGNMENT_COL_GAP;
        assert_eq!(base.len(),3);
        assert!((base.iter().sum::<f32>()+2.0*gap-
            theme::FREIGHT_RATE_TABLE_MIN_WIDTH).abs()<0.01);
        assert_eq!(base,[450.0,112.0,687.0]);
        assert!(base[0]>=450.0,"group name must be nearly twice as wide");
        assert!(base[1]<=120.0,"bundle limit needs only a compact column");
        assert!(base[2]>=500.0,"membership should display multiple names");
        let wide=theme::management_weighted_columns(
            base,[0.0,0.0,1.0],
            theme::FREIGHT_RATE_TABLE_MIN_WIDTH+120.0,gap
        );
        assert!((wide[2]-base[2]-120.0).abs()<0.01);
    }

    #[test]
    fn search_filters_only_group_names_case_insensitively(){
        let groups=vec![
            serde_json::json!({"name":"[TEST] 표준 배송 그룹"}),
            serde_json::json!({"name":"Express Group"}),
            serde_json::json!({"name":"이동형 그룹"})
        ];
        let find=|query:&str|FreightManager::filtered_rate_groups(&groups,query).len();
        assert_eq!(find(""),3);
        assert_eq!(find("  "),3);
        assert_eq!(find("배송"),1);
        assert_eq!(find("  group "),1);
        assert_eq!(find("이동형"),1);
        assert_eq!(find("존재하지 않는 이름"),0);
    }
}

#[cfg(test)]
impl FreightManager {
    pub(crate) fn geometry_fixture(gateway:Arc<dyn BandoGateway>,ctx:egui::Context,tab:usize,loaded:bool)->Self{
        let mut page=Self::new(gateway,ctx);
        page.refresh_job.reset(); page.tab=FreightTab::ALL[tab]; if loaded{page.state=Some(serde_json::json!({"revision":1,"products":[],"categories":[],"shipping":{"groups":[],"epoch":1}})); page.projection=Some(serde_json::json!({"productViews":[]}));}
        page
    }

    pub(crate) fn geometry_begin_read(&mut self)->Box<dyn FnOnce(Result<usize,String>)>{
        let finish=self.refresh_job.geometry_begin_read();
        self.error=None;
        Box::new(move |answer|{
            let result=answer.map(|count|{
                let products=(0..count).map(|i|serde_json::json!({"id":format!("geometry-p-{i}"),"name":format!("검증 상품 {i:03}"),"subtitle":"긴 상품명과 옵션 검증","active":true,"variants":[{"id":format!("v-{i}"),"color":"Black"}],"shippingGroupId":if i%2==0{"geometry-group"}else{""}})).collect::<Vec<_>>();
                let groups=(0..count).map(|i|serde_json::json!({"id":if i==0{"geometry-group".to_owned()}else{format!("geometry-g-{i}")},"name":format!("검증 그룹 {i}"),"active":true,"maxBundle":3})).collect::<Vec<_>>();
                let combinations=(0..count).map(|i|serde_json::json!({"id":format!("geometry-combo-{i}"),"description":format!("검증 배송 조합 {i}"),"charge":3000,"actual":2500,"active":true})).collect::<Vec<_>>();
                (serde_json::json!({"revision":1,"products":products,"categories":[],"shipping":{"groups":groups,"combinations":combinations,"epoch":1}}),serde_json::json!({"productViews":[],"editableRules":{},"currentCombinations":{}}))
            });
            finish(result);
        })
    }
    pub(crate) fn geometry_read_failed(&self)->bool{self.error.is_some()}
}

#[cfg(test)]
#[test]
fn freight_refresh_preserves_draft_and_publishes_only_current_revision(){
    let ctx=egui::Context::default();
    let gateway=Arc::new(crate::ui_test_support::PopupGeometryGateway{writable:true});
    let mut manager=FreightManager::geometry_fixture(gateway,ctx.clone(),0,true);
    manager.publish_snapshot(json!({"revision":2,"products":[{"id":"p"}]}),json!({"productViews":[{"id":"p"}]}));
    manager.refresh_job.require();
    assert!(manager.accept_refresh(json!({"revision":1}),json!({})).is_err());
    assert!(manager.refresh_job.required());
    assert_eq!(manager.state.as_ref().unwrap()["revision"],2);
    manager.new_name="보존할 입력".into();
    manager.accept_refresh(json!({"revision":3,"products":[]}),json!({"productViews":[]})).unwrap();
    assert_eq!(manager.new_name,"보존할 입력");
    assert!(manager.refresh_job.required());
    assert_eq!(manager.state.as_ref().unwrap()["revision"],2);
    assert_eq!(manager.projection.as_ref().unwrap()["productViews"][0]["id"],"p");
    manager.discard_drafts();
    manager.poll(ctx);
    assert_eq!(manager.state.as_ref().unwrap()["revision"],3);
    assert_eq!(manager.state.as_ref().unwrap()["products"],json!([]));
    assert_eq!(manager.projection.as_ref().unwrap()["productViews"],json!([]));
    assert!(!manager.refresh_job.required());
    assert!(manager.deferred_refresh.is_none());
}

#[cfg(test)]
#[test]
fn freight_combination_contents_use_keys_and_keep_exact_variant_quantities(){
    let products=vec![json!({"id":"p","name":"709","variants":[
        {"id":"clear","color":"Clear"},{"id":"black","color":"Black","option":"50cm"}
    ]})];
    let record=json!({"key":"FACTORY|p@clear:2|p@black:3|archived@v:4",
        "description":"가상 수취인 / 화면에 쓰지 않는 이력 문장"});
    assert_eq!(combination_contents(&record,&products).unwrap(),vec![
        vec!["709 / 클리어","2개"],vec!["709 / 블랙 / 50cm","3개"],
        vec!["등록 상품을 찾을 수 없음","4개"],
    ]);
    assert!(combination_contents(&json!({"description":"709 × 2"}),&products).is_none());
    assert!(combination_contents(&json!({"key":"FACTORY|p@clear:2|bad"}),&products).is_none());
    assert_eq!(combination_status(Some(false)),"과거 이력");
    assert_eq!(freight_basis_date(&json!({"epoch":1})).as_deref(),Some("2026.12.01"));
    assert_eq!(freight_basis_date(&json!({"epoch":2})),None);
}

#[cfg(test)]
#[test]
fn freight_combination_popup_keeps_exact_shell_input_and_footer_across_item_counts(){
    use crate::ui_test_support::{begin_component_geometry,finish_component_geometry,test_context,TRACE};
    for (width,height) in [(1280.0,800.0),(720.0,615.0),(480.0,465.0)]{
        let screen=egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(width,height));
        let ctx=test_context();
        let gateway=Arc::new(crate::ui_test_support::PopupGeometryGateway{writable:true});
        let mut manager=FreightManager::geometry_fixture(gateway,ctx.clone(),2,true);
        manager.exception_target=Some(("c".to_owned(),"5520".to_owned()));
        let mut baseline:Option<Vec<egui::Rect>>=None;
        for count in [1,10,50,1]{
            let products=(0..count).map(|i|json!({"id":format!("p{i}"),"name":if i==0{
                "709".to_owned()
            }else{format!("긴 검증 상품명과 옵션이 표시되는 상품 {i} 검증용 문구 검증용 문구")},
                "variants":[{"id":"v","color":"Clear"}]})).collect::<Vec<_>>();
            let key=format!("FACTORY|{}",(0..count).map(|i|format!("p{i}@v:2")).collect::<Vec<_>>().join("|"));
            manager.state=Some(json!({"revision":1,"products":products,"categories":[],
                "shipping":{"groups":[],"epoch":1,"combinations":[{"id":"c","key":key,
                    "description":"검증용 이력","charge":5520,"actual":5420,"at":"2026-11-20T10:14:00+09:00"}]}}));
            manager.projection=Some(json!({"productViews":[],"currentCombinations":{"c":true}}));
            let mut samples=Vec::new();
            let mut components=Vec::new();
            for _ in 0..4{
                let _=ctx.run(egui::RawInput{screen_rect:Some(screen),..Default::default()},|ctx|{
                    TRACE.with(|trace|*trace.borrow_mut()=Some(Vec::new()));
                    begin_component_geometry();
                    egui::CentralPanel::default().show(ctx,|ui|manager.show_page(ui));
                });
                samples=TRACE.with(|trace|trace.borrow_mut().take().unwrap());
                components=finish_component_geometry(screen);
            }
            let mut got=["combination window","combination amount","combination save"]
                .into_iter().map(|name|samples.iter().find(|(n,_)|*n==name)
                    .unwrap_or_else(||panic!("{name} missing at {width}x{height}, {count}")).1)
                .collect::<Vec<_>>();
            for role in ["registry grid row"]{
                got.push(components.iter().find(|sample|sample.role==role).expect(role).rect);
            }
            let viewport=components.iter().find(|sample|sample.role=="reserved registry viewport").unwrap().rect;
            // The native rail can appear as rows grow. Its space is outside the fixed row columns.
            got.push(egui::Rect::from_min_max(viewport.min,egui::pos2(viewport.left(),viewport.bottom())));
            assert!(screen.expand(1.0).contains_rect(got[0]),"{width}x{height} shell {:?}",got[0]);
            assert!(got[2].bottom()<=screen.bottom() && got[1].bottom()<got[2].top(),
                "fixed input or save outside viewport: {got:?}");
            if let Some(known)=&baseline{
                for (previous,new) in known.iter().zip(&got){
                    assert!((previous.min-new.min).length()<0.55 && (previous.max-new.max).length()<0.55,
                        "{width}x{height} {count} items changed {previous:?} to {new:?}");
                }
            }else{baseline=Some(got);}
        }
    }
}

#[cfg(test)]
#[test]
fn dispatch_basis_popup_has_separate_create_apply_and_period_history(){
    use crate::ui_test_support::{test_context,painted_text_rects};
    let screen=egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1920.0,1080.0));
    let ctx=test_context();
    let shipping=json!({"epoch":1,"dispatchBases":{"FACTORY":{"selected":2,"rows":[
        {"id":1,"createdAt":"2026-01-01T09:00:00+09:00","periods":[
            {"from":"2026-01-01T09:00:00+09:00","until":"2026-03-01T09:00:00+09:00"},
            {"from":"2026-04-01T09:00:00+09:00","until":"2026-06-01T09:00:00+09:00"}]},
        {"id":2,"createdAt":"2026-03-01T09:00:00+09:00","periods":[
            {"from":"2026-06-01T09:00:00+09:00","until":null}]},
        {"id":3,"createdAt":"2026-10-01T09:00:00+09:00","periods":[]}
    ]}}});
    let mut chooser=BasisChooser{origin:"FACTORY".into(),name:"공장".into(),selected:2,periods:None};
    let draw=|events,chooser:&mut BasisChooser,action:&mut Option<(String,Value)>|ctx.run(
        egui::RawInput{screen_rect:Some(screen),events,..Default::default()},|ctx|{
            FreightManager::show_basis_chooser(ctx,screen,&shipping,chooser,true,false,action);
        });
    let mut action=None;
    for _ in 0..4{let _=draw(vec![],&mut chooser,&mut action);}
    let out=draw(vec![],&mut chooser,&mut action);
    for label in ["공장에 적용할 운임 기준 선택","최초 등록일","사용 이력","미적용",
        "2026.04.01 ~ 2026.06.01  외 1회"]{
        assert!(painted_text_rects(&out,label).into_iter().any(|(paint,clip)|
            clip.expand(0.5).contains_rect(paint)),"missing or clipped: {label}");
    }
    let click=|label:&str,chooser:&mut BasisChooser,action:&mut Option<(String,Value)>|{
        let out=draw(vec![],chooser,action);
        let pos=painted_text_rects(&out,label)[0].0.center();
        let _=draw(vec![egui::Event::PointerMoved(pos)],chooser,action);
        for pressed in [true,false]{
            let _=draw(vec![egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,
                pressed,modifiers:egui::Modifiers::NONE}],chooser,action);
        }
    };
    click("선택한 기준 적용",&mut chooser,&mut action);
    assert!(action.is_none(),"the already active basis must not be written");
    click("새 기준 만들기",&mut chooser,&mut action);
    assert_eq!(action.take(),Some(("create_dispatch_basis".into(),json!({"dispatchLocationId":"FACTORY"}))));
    assert_eq!(chooser.selected,2);
    chooser.selected=1;
    click("선택한 기준 적용",&mut chooser,&mut action);
    assert_eq!(action.take(),Some(("apply_dispatch_basis".into(),json!({"dispatchLocationId":"FACTORY","basisId":1}))));
    chooser.periods=Some(1);
    let out=draw(vec![],&mut chooser,&mut action);
    assert!(!painted_text_rects(&out,"2026.01.01").is_empty());
    assert!(!painted_text_rects(&out,"2026.06.01").is_empty());
    assert!(painted_text_rects(&out,"선택한 기준 적용").is_empty());
}
