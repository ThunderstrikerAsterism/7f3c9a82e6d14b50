//! React ProductManager 상품 목록: Rust-owned catalog selection and a
//! read-only price/detail projection. Product and price writes must not target
//! the isolated egui preview DB or bypass Tauri's operational save boundary.
use crate::ui_layout::geometry::SharedAllocationExt as _;
use crate::{
    category_manager::CategoryManager,
    category_dropdown,
    cell_navigation::{self, CellNavigationCell},
    alias_manager::AliasManager,
    brand_manager::BrandManager,
    model_group_manager::ModelGroupManager,
    gateway::BandoGateway,
    management_queries::{self, ManagementProductRows},
    screen_refresh::ReadRefresh,
    product_excel_ui::ProductExcelUi,
    product_images::{self,ProductImageCache},
    theme, typography,
};
use crate::ui_layout::geometry::UiWidthPolicyExt;
#[cfg(test)]
use crate::cell_navigation::CellNavigationKey;
use eframe::egui::{self, Align, Context, Layout, Sense, Ui, Rect, Vec2};
use serde_json::{json, Value};
use std::{
    cmp::Ordering,
    collections::{HashMap,VecDeque},
    sync::{mpsc::{self, Receiver, TryRecvError}, Arc},
    time::{Duration, Instant},
};

fn field<'a>(row: &'a Value, key: &str) -> &'a str {
    row.get(key).and_then(Value::as_str).unwrap_or("")
}

/// React PriceCell selects the existing amount when a cell first receives
/// focus. Match that behavior so typing replaces the cell value instead of
/// unexpectedly inserting digits in the middle of the old amount.
fn select_all_price_text(ui:&Ui,response:&egui::Response,text:&str){
    if let Some(mut state)=egui::TextEdit::load_state(ui.ctx(),response.id){
        let mut range=state.cursor.char_range().unwrap_or_else(||
            egui::text::CCursorRange::one(egui::text::CCursor::new(0))
        );
        range.primary=egui::text::CCursor::new(text.chars().count());
        range.secondary=egui::text::CCursor::new(0);
        state.cursor.set_char_range(Some(range));
        state.store(ui.ctx(),response.id);
        ui.ctx().request_repaint();
    }
}

/// Match the current React sale-status contract. The catalog 'active' bit
/// denotes legacy activation, while 'saleStatus' holds the four user-facing
/// sales states; do not derive sold-out status from 'active'.
const SALE_STATES:[&str;4]=["판매중","품절","판매준비중","판매중지"];

fn displayed_sale_status(product:&Value)->&str{
    if product["active"].as_bool()==Some(false){return "판매중지";}
    match field(product,"saleStatus"){
        ""|"판매 표시"|"SELLING"|"판매중"=>"판매중",
        "등록 대기"=>"판매준비중",
        status=>status,
    }
}

fn sale_status_color(status:&str)->egui::Color32{
    use theme::SaleStatusRole;
    theme::sale_status_ink(match status{
        "판매중"=>SaleStatusRole::Selling,
        "품절"=>SaleStatusRole::SoldOut,
        "판매준비중"=>SaleStatusRole::Preparing,
        _=>SaleStatusRole::Stopped,
    })
}

fn set_sale_status(product:&mut Value,status:&str){
    product["saleStatus"]=json!(status);
    // Keep React ProductManager's explicit status edit semantics: choosing
    // a selling mode activates the catalog record, including '판매중지'.
    // The sale issue check still rejects any non-selling saleStatus.
    product["active"]=json!(true);
}
fn rows(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or(&[])
}

/// Search by the displayed brand name AND its catalog Korean name/aliases.
/// Selection continues to use the unchanged catalog ID.
fn brand_search_choices(
    brands:&[Value],empty_label:&str,include_unassigned_filter:bool
)->Vec<crate::dropdown::ManagementSearchChoice>{
    let mut choices=vec![crate::dropdown::ManagementSearchChoice::new(
        String::new(),empty_label.to_owned(),empty_label.to_owned()
    )];
    if include_unassigned_filter{
        choices.push(crate::dropdown::ManagementSearchChoice::new(
            crate::catalog_query_bridge::UNASSIGNED_BRAND_FILTER.to_owned(),
            "브랜드 미지정".to_owned(),"브랜드 미지정".to_owned()
        ));
    }
    for brand in brands{
        let id=field(brand,"id");
        if id.is_empty(){continue;}
        let name=field(brand,"name");
        let korean=field(brand,"korean");
        let aliases=rows(&brand["aliases"]).iter()
            .filter_map(Value::as_str).collect::<Vec<_>>().join(" ");
        choices.push(crate::dropdown::ManagementSearchChoice::new(
            id.to_owned(),name.to_owned(),
            format!("{name} {korean} {aliases}")
        ));
    }
    choices
}
fn price(value: &Value) -> String {
    value.as_i64().map(crate::display_format::display_won)
        .unwrap_or_else(|| "—".to_owned())
}
fn price_history_row(entry:&Value,settings:&Value)->Vec<String>{
    let raw_field=field(entry,"field");
    let id=raw_field.rsplit('.').next().unwrap_or(raw_field);
    let tier=if bando_data_access::price_tiers::IDS.contains(&id){product_tier_label(settings,id)}else{id.to_owned()};
    let raw_at=field(entry,"at");
    let at=chrono::DateTime::parse_from_rfc3339(raw_at)
        .map(|date|date.with_timezone(&chrono::Local).format("%Y.%m.%d %H:%M").to_string())
        .unwrap_or_else(|_|raw_at.to_owned());
    let amount=|value:&Value|if value.is_null(){"미등록".to_owned()}else{
        value.as_i64().map(crate::display_format::display_won).unwrap_or_else(||
            value.as_str().map(str::to_owned).unwrap_or_else(||value.to_string()))
    };
    let source=match field(entry,"source"){
        "MANUAL"=>"직접 수정","MANUAL_EXCEL"|"XLSX"=>"엑셀 수정",
        "OFFICIAL_URL"|"OFFICIAL"=>"공식 가격 갱신",""=>"—",other=>other,
    };
    vec![at,tier.to_owned(),amount(&entry["before"]),amount(&entry["after"]),source.to_owned()]
}
use crate::product_option_display::variant_label as option_text;

fn category_choices(catalog: &Value) -> Vec<(String,String)> {
    // These two virtual roots are also supplied by the original native
    // category query; they are choices, not catalog writes or new products.
    let categories=bando_data_access::catalog_categories(catalog);
    let by_id:HashMap<String,&Value> = categories.iter()
        .filter_map(|row|{
            let id=field(row,"id");
            (!id.is_empty()).then_some((id.to_owned(),row))
        }).collect();
    let mut choices=Vec::new();
    for category in &categories {
        let id=field(category,"id");
        if id.is_empty() { continue; }
        let mut names=Vec::new();
        let mut current=id;
        let mut seen=std::collections::HashSet::new();
        while !current.is_empty() && seen.insert(current.to_owned()) {
            let Some(row)=by_id.get(current) else { break; };
            names.push(field(row,"name").to_owned());
            current=field(row,"parentId");
        }
        names.reverse();
        choices.push((id.to_owned(),names.join(" > ")));
    }
    choices.sort_by(|a,b|a.1.cmp(&b.1));
    choices
}


// A presentation-only three-step sort; the Rust ManagementProducts command
// still owns the filtered membership and the default result order.
#[derive(Clone,Copy,PartialEq,Eq)]
enum ProductSortColumn { Name, Option, Wholesale, Semi, Retail, Price4, Price5 }
#[derive(Clone,Copy,PartialEq,Eq)]
enum ProductSortDirection { Ascending, Descending }
#[derive(Clone,Copy,PartialEq,Eq)]
struct ProductSort { column:ProductSortColumn, direction:ProductSortDirection }
impl ProductSort {
    fn column_at(index:usize,tiers:&[(&str,String)])->Option<ProductSortColumn>{
        match index{
            0=>Some(ProductSortColumn::Name),
            1=>Some(ProductSortColumn::Option),
            _=>match tiers.get(index-2)?.0{
                "wholesale"=>Some(ProductSortColumn::Wholesale),"retail"=>Some(ProductSortColumn::Retail),
                "semi"=>Some(ProductSortColumn::Semi),"price4"=>Some(ProductSortColumn::Price4),
                "price5"=>Some(ProductSortColumn::Price5),_=>None,
            },
        }
    }
    fn next(current:Option<Self>,column:ProductSortColumn)->Option<Self>{
        match current {
            Some(Self{column:c,direction:ProductSortDirection::Ascending})
                if c==column=>Some(Self{column,direction:ProductSortDirection::Descending}),
            Some(Self{column:c,direction:ProductSortDirection::Descending})
                if c==column=>None,
            _=>Some(Self{column,direction:ProductSortDirection::Ascending}),
        }
    }
}
/// The product table uses one column geometry in browse and price-edit mode.
fn product_tier_label(settings:&Value,id:&str)->String{
    bando_data_access::price_tiers::name(settings,id).to_owned()
}
fn product_tiers(settings:&Value)->Vec<(&'static str,String)>{
    bando_data_access::price_tiers::registered(settings).into_iter().map(|(id,_)|(id,product_tier_label(settings,id))).collect()
}
fn product_table_base_widths()->[f32;6]{
    [theme::PRODUCT_TABLE_NAME_MIN_WIDTH,theme::PRODUCT_TABLE_OPTION_WIDTH,
     theme::PRODUCT_TABLE_PRICE_WIDTH,theme::PRODUCT_TABLE_PRICE_WIDTH,
     theme::PRODUCT_TABLE_PRICE_WIDTH,theme::PRODUCT_TABLE_ACTION_WIDTH]
}

fn product_table_column_widths(data_width:f32)->[f32;6]{
    theme::management_single_stretch_columns(
        product_table_base_widths(),data_width,theme::SPACE_8,0
    )
}

/// Fit the read-only picker to the actual viewport, without changing the
/// management table's established browse/edit geometry.
fn product_picker_column_widths<const N:usize>(data_width:f32,mut base:[f32;N])->[f32;N]{
    base[N-1]=theme::PRODUCT_PICKER_LINK_WIDTH;
    let available=(data_width-(N-1) as f32*theme::SPACE_8).max(0.0);
    let total=base.iter().sum::<f32>();
    if available>=total{
        return theme::management_single_stretch_columns(base,data_width,theme::SPACE_8,0);
    }
    // Compress the two text columns first; preserve price and link space.
    // Only very narrow work areas need proportional compression of all cells.
    let fixed=base[2..].iter().sum::<f32>();
    let text_width=(available-fixed).max(0.0);
    let minimum_text=theme::PRODUCT_PICKER_MIN_TEXT_WIDTH;
    let name_share=base[0]/(base[0]+base[1]);
    if text_width>=minimum_text{
        base[0]=text_width*name_share;
        base[1]=text_width-base[0];
    }else{
        let ratio=available/(fixed+minimum_text);
        base[0]=minimum_text*ratio*name_share;
        base[1]=minimum_text*ratio-base[0];
        for width in &mut base[2..]{*width*=ratio;}
    }
    base
}

fn product_dispatch_caption(settings:&Value,product:&Value)->String{
    match field(product,"origin"){
        ""=>"판매 경로 기본".into(),
        id=>crate::display_format::dispatch_location_label(settings,id),
    }
}
fn product_channel_caption(channels:&[Value],product:&Value)->String{
    let labels=rows(&product["salesChannelIds"]).iter().filter_map(Value::as_str)
        .map(|id|channels.iter().find(|c|field(c,"id")==id).map(|channel|{
            let name=field(channel,"name");
            if channel["active"]==false{format!("{name} (중지)")}else{name.to_owned()}
        }).unwrap_or_else(||"확인 필요".to_owned())).collect::<Vec<_>>();
    if labels.is_empty(){"미지정".into()}else{labels.join(", ")}
}
fn product_scope_cell(row:&mut Ui,cell:Rect,label:&str,pid:&str,role:&str){
    crate::table::management_data_cell(row,cell,label,typography::ManagementTableCellRole::Option,
        egui::Align2::LEFT_CENTER,("product-scope",(pid,role)),theme::TextState::Normal,crate::table::ManagementCellInset::Standard);
}
fn product_grid_base(count:usize)->Vec<f32>{
    let mut widths=product_table_base_widths().to_vec();
    for _ in 3..count{widths.insert(widths.len()-1,theme::PRODUCT_TABLE_PRICE_WIDTH);}
    widths
}
fn product_grid_widths(base:&[f32],data_width:f32,selecting:bool)->Vec<f32>{
    fn columns<const N:usize>(base:[f32;N],width:f32,selecting:bool)->Vec<f32>{
        if selecting{product_picker_column_widths(width,base).to_vec()}
        else{theme::management_single_stretch_columns(base,width,theme::SPACE_8,0).to_vec()}
    }
    match base.len(){
        6 if !selecting=>product_table_column_widths(data_width).to_vec(),
        6=>columns::<6>(base.try_into().expect("six columns"),data_width,selecting),
        7=>columns::<7>(base.try_into().expect("seven columns"),data_width,selecting),
        8=>columns::<8>(base.try_into().expect("eight columns"),data_width,selecting),
        9=>columns::<9>(base.try_into().expect("nine columns"),data_width,selecting),
        10=>columns::<10>(base.try_into().expect("ten columns"),data_width,selecting),
        _=>unreachable!("registered price slot count"),
    }
}
fn product_grid_row(ui:&mut Ui,id:impl std::hash::Hash,rect:Rect,index:usize,widths:&[f32],tone:crate::table::RowTone,draw:impl FnOnce(&mut Ui,&[Rect])){
    match widths.len(){
        6=>crate::table::fixed_row(ui,id,rect,index,<&[f32;6]>::try_from(widths).unwrap(),theme::SPACE_8,tone,|row,cells|draw(row,&cells)),
        7=>crate::table::fixed_row(ui,id,rect,index,<&[f32;7]>::try_from(widths).unwrap(),theme::SPACE_8,tone,|row,cells|draw(row,&cells)),
        8=>crate::table::fixed_row(ui,id,rect,index,<&[f32;8]>::try_from(widths).unwrap(),theme::SPACE_8,tone,|row,cells|draw(row,&cells)),
        9=>crate::table::fixed_row(ui,id,rect,index,<&[f32;9]>::try_from(widths).unwrap(),theme::SPACE_8,tone,|row,cells|draw(row,&cells)),
        10=>crate::table::fixed_row(ui,id,rect,index,<&[f32;10]>::try_from(widths).unwrap(),theme::SPACE_8,tone,|row,cells|draw(row,&cells)),
        _=>unreachable!("registered price slot count"),
    }
}
fn product_grid_header(origin:egui::Pos2,widths:&[f32],height:f32)->Vec<Rect>{
    match widths.len(){
        6=>crate::table::management_table_cells(origin,<&[f32;6]>::try_from(widths).unwrap(),height,theme::SPACE_8).to_vec(),
        7=>crate::table::management_table_cells(origin,<&[f32;7]>::try_from(widths).unwrap(),height,theme::SPACE_8).to_vec(),
        8=>crate::table::management_table_cells(origin,<&[f32;8]>::try_from(widths).unwrap(),height,theme::SPACE_8).to_vec(),
        9=>crate::table::management_table_cells(origin,<&[f32;9]>::try_from(widths).unwrap(),height,theme::SPACE_8).to_vec(),
        10=>crate::table::management_table_cells(origin,<&[f32;10]>::try_from(widths).unwrap(),height,theme::SPACE_8).to_vec(),
        _=>unreachable!("registered price slot count"),
    }
}

fn displayed_variant<'a>(
    product:&'a Value,selected:&HashMap<String,String>
)->Option<&'a Value>{
    let variants=rows(&product["variants"]);
    let saved=selected.get(field(product,"id")).map(String::as_str);
    variants.iter().find(|v|saved==Some(field(v,"id"))).or_else(||variants.first())
}
fn product_sort_order(
    products:&[Value],selected:&HashMap<String,String>,sort:Option<ProductSort>
)->Vec<usize>{
    let mut order=(0..products.len()).collect::<Vec<_>>();
    if let Some(sort)=sort{
        order.sort_by(|&ai,&bi|{
            let (a,b)=(&products[ai],&products[bi]);
            let result=match sort.column{
                ProductSortColumn::Name=>field(a,"name").to_lowercase()
                    .cmp(&field(b,"name").to_lowercase()),
                ProductSortColumn::Option=>{
                    let left=displayed_variant(a,selected).map(|v|option_text(a,v)).unwrap_or_default();
                    let right=displayed_variant(b,selected).map(|v|option_text(b,v)).unwrap_or_default();
                    left.cmp(&right)
                },
                price_column=>{
                    let tier=match price_column{
                        ProductSortColumn::Wholesale=>"wholesale",
                        ProductSortColumn::Semi=>"semi",
                        ProductSortColumn::Retail=>"retail",
                        ProductSortColumn::Price4=>"price4",
                        ProductSortColumn::Price5=>"price5",
                        _=>unreachable!(),
                    };
                    let left=displayed_variant(a,selected).and_then(|v|v[tier].as_i64());
                    let right=displayed_variant(b,selected).and_then(|v|v[tier].as_i64());
                    left.cmp(&right)
                }
            };
            let result=if sort.direction==ProductSortDirection::Descending{
                result.reverse()
            }else{result};
            if result==Ordering::Equal{ai.cmp(&bi)}else{result}
        });
    }
    order
}

/// UI-only number conversion used by both table cells and detail editor.
/// The original React PriceCell explicitly maps 0 -> null; MoneyInput in
/// product detail does not. Native Rust remains the price mutation owner.
fn parse_product_price(raw:&str,field_name:&str,zero_unregistered:bool)
    ->Result<Option<i64>,String>{
    let input=raw.trim().replace(',', "");
    if input.is_empty(){return Ok(None);}
    let amount=input.parse::<i64>()
        .map_err(|_|format!("{field_name}은 숫자만 입력하세요."))?;
    if !(0..=9_007_199_254_740_991).contains(&amount){
        return Err("가격은 0원 이상 안전한 정수 범위로 입력하세요.".into());
    }
    if zero_unregistered && amount==0 {Ok(None)} else {Ok(Some(amount))}
}
fn accepts_catalog_revision(current:u64,incoming:u64)->bool{
    incoming>=current
}
struct PriceDraft {
    original:Option<i64>,
    input:String,
}
impl PriceDraft {
    /// The write has committed. Advance the comparison baseline immediately,
    /// before the asynchronous product-list query can repaint stale rows.
    fn mark_saved(&mut self,value:Option<i64>){
        self.original=value;
        self.input=value.map(|amount|amount.to_string()).unwrap_or_default();
    }
    /// When the edited text is numerically identical to the committed value,
    /// restore the canonical representation on blur (e.g. 0 on an empty cell
    /// means "unregistered", not a visible literal zero).
    fn reset_to_original(&mut self){
        self.input=self.original.map(|amount|amount.to_string())
            .unwrap_or_default();
    }
    fn normalize_if_unchanged(&mut self){
        if !self.dirty(){self.reset_to_original();}
    }
    fn dirty(&self)->bool{
        // Historic price rows may store literal 0. Their initial "0" must
        // stay pristine until an operator actually changes the field.
        let initial=self.original.map(|n|n.to_string()).unwrap_or_default();
        if self.input.trim().replace(',', "")==initial{return false;}
        match self.parse(){
            Ok(value)=>value!=self.original,
            Err(_)=>true,
        }
    }
    fn parse(&self)->Result<Option<i64>,String>{
        parse_product_price(&self.input,"금액",true)
    }
}

#[derive(Clone,Debug,PartialEq,Eq)]
struct PriceUpdate {
    product_id:String,
    variant_id:String,
    tier:String,
    value:Option<i64>,
}
impl PriceUpdate {
    fn from_payload(data:&Value)->Option<Self>{
        let product_id=data.get("productId")?.as_str()?.to_owned();
        let variant_id=data.get("variantId")?.as_str()?.to_owned();
        let tier=data.get("tier")?.as_str()?;
        if !bando_data_access::price_tiers::IDS.contains(&tier){return None;}
        let value=match data.get("price")?{
            Value::Null=>None,
            Value::Number(number)=>Some(number.as_i64()?),
            _=>return None,
        };
        Some(Self{product_id,variant_id,tier:tier.to_owned(),value})
    }
    /// Update the currently displayed query snapshot synchronously. The
    /// subsequent async query is still authoritative, but must not repaint
    /// the just-saved cell with its previous value in the meantime.
    fn apply_to_products(&self,products:&mut [Value])->bool{
        let Some(product)=products.iter_mut().find(|product|
            field(product,"id")==self.product_id
        )else{return false;};
        let Some(variant)=product["variants"].as_array_mut()
            .and_then(|variants|variants.iter_mut().find(|variant|
                field(variant,"id")==self.variant_id
            ))else{return false;};
        variant[self.tier.as_str()]=self.value.map_or(
            Value::Null,|amount|json!(amount)
        );
        true
    }
}
struct QueuedPriceWrite {
    key:String,
    data:Value,
}
impl QueuedPriceWrite {
    fn from_draft(key:&str,draft:&PriceDraft)->Result<Self,String>{
        let mut parts=key.splitn(3,':');
        let (Some(product_id),Some(variant_id),Some(tier))=
            (parts.next(),parts.next(),parts.next())else{
            return Err("수정할 가격을 찾을 수 없습니다.\n상품과 가격을 다시 선택해 주세요.".into());
        };
        if product_id.is_empty()||variant_id.is_empty()
            ||!bando_data_access::price_tiers::IDS.contains(&tier){
            return Err("수정할 가격을 찾을 수 없습니다.\n상품과 가격을 다시 선택해 주세요.".into());
        }
        let value=draft.parse()?;
        Ok(Self{key:key.to_owned(),data:json!({
            "productId":product_id,"variantId":variant_id,"tier":tier,
            "price":value,"expected":draft.original
        })})
    }
}
struct ProductWrite {
    kind:String,
    key:Option<String>,
    price_update:Option<PriceUpdate>,
    receiver:Receiver<Result<Value,String>>,
}

pub struct ProductManager {
    gateway:Arc<dyn BandoGateway>,
    selection_client:Option<String>,
    reference_selection:bool,
    reference_eligible:Option<std::collections::HashSet<String>>,
    reference_membership:HashMap<String,String>,
    reference_excluded:std::collections::HashSet<String>,
    selection_result:Option<Value>,
    selection_detail_ids:Vec<String>,
    focus_search:bool,
    catalog:Option<Value>,
    // Force an authoritative read while keeping the last projection visible.
    products:Vec<Value>,
    order_cache:crate::screen_refresh::ViewProjectionCache<Option<ProductSort>,Vec<usize>>,
    query:String,
    tab:usize,
    tab_snapshots:crate::view_state::NavigationSnapshots<5>,
    category_manager:CategoryManager,
    model_groups:ModelGroupManager,
    aliases:AliasManager,
    brands:BrandManager,
    category_next_tab:Option<usize>,
    category:String,
    brand:String,
    missing:bool,
    selected:Option<Value>,
    original_selected:Option<Value>,
    detail_prices:HashMap<String,String>,
    confirm_discard:bool,
    confirm_archive:bool,
    price_mode:bool,
    bulk_mode:bool,
    bulk_selected:std::collections::HashSet<String>,
    bulk_channel_filter:Option<String>,
    bulk_target:String,
    bulk_add:bool,
    bulk_dispatch:bool,
    bulk_dispatch_target:Option<String>,
    price_drafts:HashMap<String,PriceDraft>,
    price_write_queue:VecDeque<QueuedPriceWrite>,
    price_mode_exit_requested:bool,
    price_focus_target:Option<String>,
    // Track the actual final focus owner, not just egui's transient
    // lost_focus flag (which can miss a release between render passes).
    price_previous_focus:Option<egui::Id>,
    selected_variants:HashMap<String,String>,
    sort:Option<ProductSort>,
    excel:ProductExcelUi,
    photos:ProductImageCache,
    writing:Option<ProductWrite>,
    notice:Option<String>,
    result:ReadRefresh<(ManagementProductRows,Vec<String>)>,
    next_query:Option<Instant>,
    error:Option<String>,
}

fn selectable_order_product(product:&Value)->bool{
    product["active"]!=false && product["requiresOption"]!=true
        && rows(&product["variants"]).len()==1
}

fn selectable_reference_product(
    id:&str,eligible:Option<&std::collections::HashSet<String>>,
    membership:&HashMap<String,String>,excluded:&std::collections::HashSet<String>,
)->bool{
    !id.is_empty() && eligible.is_none_or(|ids|ids.contains(id))
        && !membership.contains_key(id) && !excluded.contains(id)
}

fn selected_product_snapshot(products:&[Value],selection:&Value)->Option<Value>{
    let id=field(selection,"productId");
    let variant_id=field(selection,"variantId");
    if id.is_empty()||variant_id.is_empty(){return None;}
    products.iter().find(|product|
        field(product,"id")==id && selectable_order_product(product)
        && rows(&product["variants"]).first().is_some_and(|v|field(v,"id")==variant_id)
    ).cloned()
}

#[cfg(test)]
mod selection_snapshot_tests{
    use super::*;
    use serde_json::json;

    #[test]
    fn reference_selection_keeps_product_membership_and_order_eligibility_separate(){
        let eligible=std::collections::HashSet::from(["p1".to_owned(),"p2".to_owned(),"p3".to_owned()]);
        let membership=HashMap::from([("p2".to_owned(),"other".to_owned())]);
        let excluded=std::collections::HashSet::from(["p3".to_owned()]);
        assert!(selectable_reference_product("p1",Some(&eligible),&membership,&excluded));
        for id in ["p2","p3","p4",""]{
            assert!(!selectable_reference_product(id,Some(&eligible),&membership,&excluded));
        }
        assert!(selectable_reference_product("p4",None,&HashMap::new(),&Default::default()));
    }

    #[test]
    fn common_chooser_skips_page_anchor_and_is_used_by_catalog_editors(){
        let products=include_str!("product_manager.rs");
        let alias=include_str!("alias_manager.rs");
        let family=include_str!("model_group_manager.rs");
        let page=products.split(concat!("pub fn ","show_page(")).nth(1).unwrap();
        assert!(page.contains("if !selecting{crate::card::align_management_primary_card(ui,page_origin_y);}"));
        for source in [alias,family]{
            assert!(source.contains("ProductManager::new_reference_selection("));
            assert!(source.contains(".show_selection_modal("));
        }
    }

    #[test]
    fn replacement_resolves_exact_independent_product_and_variant(){
        let product=json!({"id":"p1","name":"BD 709","active":true,
            "variants":[{"id":"v1","color":"Black","url":"https://example.com/product"}]});
        let rows=vec![product.clone(),
            json!({"id":"p2","active":false,"variants":[{"id":"v2"}]}),
            json!({"id":"p3","requiresOption":true,"variants":[{"id":"v3"}]}),
            json!({"id":"p4","variants":[{"id":"v4"},{"id":"v5"}]})];
        assert_eq!(selected_product_snapshot(&rows,&json!({"productId":"p1","variantId":"v1"})),Some(product));
        for (id,variant) in [("p1","wrong"),("p2","v2"),("p3","v3"),("p4","v4"),("missing","v1"),("p1","")]{
            assert!(selected_product_snapshot(&rows,&json!({"productId":id,"variantId":variant})).is_none());
        }
    }
}

fn product_summary_counts(catalog:Option<&Value>)->Option<[usize;4]>{
    let catalog=catalog?;
    Some([
        rows(&catalog["products"]).iter()
            .filter(|product|crate::catalog_query_bridge::registered_product(product)).count(),
        catalog["settings"]["colorGuidanceGroups"]
            .as_object().map_or(0,|groups|groups.len()),
        rows(&catalog["aliases"]).len(),
        rows(&catalog["brands"]).len()
    ])
}

impl ProductManager {
    pub fn active_tab_name(&self)->&'static str{
        ["상품 목록","카테고리 관리","모델군 관리","별칭 관리","브랜드 관리"]
            .get(self.tab).copied().unwrap_or("상품 관리")
    }
    fn new_unloaded(gateway:Arc<dyn BandoGateway>)->Self {
        Self {
            gateway,selection_client:None,reference_selection:false,reference_eligible:None,reference_membership:HashMap::new(),reference_excluded:Default::default(),selection_result:None,selection_detail_ids:Vec::new(),focus_search:false,
            catalog:None,products:Vec::new(),order_cache:Default::default(),
            query:String::new(),tab:0,tab_snapshots:crate::view_state::NavigationSnapshots::new(0),
            category_manager:CategoryManager::default(),
            model_groups:ModelGroupManager::default(),
            aliases:AliasManager::default(),
            brands:BrandManager::default(),category_next_tab:None,
            category:String::new(),
            brand:String::new(),missing:false,selected:None,
            original_selected:None,detail_prices:HashMap::new(),
            confirm_discard:false,confirm_archive:false,
            price_mode:false,bulk_mode:false,bulk_selected:Default::default(),
            bulk_channel_filter:None,bulk_target:String::new(),bulk_add:true,
            bulk_dispatch:false,bulk_dispatch_target:None,
            price_drafts:HashMap::new(),
            price_write_queue:VecDeque::new(),
            price_mode_exit_requested:false,
            price_focus_target:None,
            price_previous_focus:None,
            selected_variants:HashMap::new(),sort:None,
            excel:ProductExcelUi::default(),
            photos:ProductImageCache::default(),
            writing:None,notice:None,
            result:ReadRefresh::default(),next_query:None,error:None,
        }
    }
    pub fn new(gateway:Arc<dyn BandoGateway>,ctx:Context)->Self{
        let mut page=Self::new_unloaded(gateway);
        page.reload(ctx);
        page
    }
    pub fn new_selection(gateway:Arc<dyn BandoGateway>,ctx:Context,client_id:String)->Self{
        Self::new_selection_with_query(gateway,ctx,client_id,String::new())
    }
    pub(crate) fn new_selection_with_query(
        gateway:Arc<dyn BandoGateway>,ctx:Context,client_id:String,query:String
    )->Self{
        let mut page=Self::new_unloaded(gateway);
        page.selection_client=Some(client_id);
        page.query=query;
        page.focus_search=true;
        page.reload(ctx);
        page
    }
    /// Catalog references select a product, not an order sale unit.
    pub(crate) fn new_reference_selection(
        gateway:Arc<dyn BandoGateway>,ctx:Context,catalog:Value,
        eligible:Option<std::collections::HashSet<String>>,
        membership:HashMap<String,String>,excluded:std::collections::HashSet<String>,
    )->Self{
        let mut page=Self::new_unloaded(gateway);
        page.selection_client=Some(String::new());
        page.reference_selection=true;
        page.reference_eligible=eligible;
        page.reference_membership=membership;
        page.reference_excluded=excluded;
        page.catalog=Some(catalog);
        page.focus_search=true;
        page.reload(ctx);
        page
    }
    /// Resolve the exact selected independent catalog product for the staged
    /// item editor. Addition callers still receive only product/variant IDs.
    pub(crate) fn selection_product(&self,selection:&Value)->Option<Value>{
        selected_product_snapshot(&self.products,selection)
    }
    pub fn show_selection_modal(
        &mut self,ctx:&Context,work_area:Rect,window_id:&'static str
    )->(bool,Option<Value>){
        self.show_selection_modal_with_state(ctx,work_area,window_id,false,None)
    }
    pub(crate) fn show_selection_modal_with_state(
        &mut self,ctx:&Context,work_area:Rect,window_id:&'static str,
        busy:bool,feedback:Option<&str>
    )->(bool,Option<Value>){
        let mut cancelled=false;
        let width=crate::popup::modal_bounded_content_width(
            work_area.width(),theme::PRODUCT_PICKER_DIALOG_WIDTH
        );
        let height=crate::popup::modal_body_height_budget(work_area.height(),false).min(650.0);
        crate::popup::modal_window(ctx,"상품 선택",window_id,work_area)
            .default_width(width).min_width(width).max_width(width).show(ctx,|ui|{

                ui.apply_shared_width(crate::ui_layout::geometry::CardWidthPolicy::Fixed,width);
                crate::popup::modal_flow_workspace(ui,|workspace|{
                    cancelled=workspace.header("상품 선택","취소",!busy);
                    if busy{workspace.disable();}
                    workspace.body_region(|ui|{
                        ui.shared_allocate_ui_with_layout(
                            egui::vec2(ui.available_width(),height),Layout::top_down(Align::Min),
                            |body|{
                                #[cfg(test)]
                                crate::ui_test_support::record("product picker body",
                                    Rect::from_min_size(body.cursor().left_top(),Vec2::new(body.available_width(),height)));
                                self.show_catalog_surface(body,Some(height),feedback)
                            }
                        );
                    });
                });
            });
        crate::popup::modal_foreground_for_window(ctx,window_id);
        let escaped=crate::overlay::take_modal_escape(ctx);
        let cancelled=!busy && (cancelled || escaped);
        let chosen=self.take_selection();
        (cancelled,if cancelled || busy{None}else{chosen})
    }
    pub fn take_selection(&mut self)->Option<Value>{
        self.selection_result.take()
    }
    pub(crate) fn open_review_aliases(&mut self,query:String,ctx:Context){
        self.tab=3;
        self.sync_tab_navigation(ctx);
        self.aliases.set_review_query(query);
    }
    pub(crate) fn suspend_navigation(&mut self,now:Instant){
        self.tab_snapshots.suspend(now);
    }
    fn reset_bulk_mode(&mut self){
        self.bulk_mode=false;self.bulk_selected.clear();self.bulk_channel_filter=None;
        self.bulk_target.clear();self.bulk_add=true;
        self.bulk_dispatch=false; self.bulk_dispatch_target=None;
    }
    fn sync_tab_navigation(&mut self,ctx:Context){
        if !self.tab_snapshots.visit(self.tab,Instant::now()){return;}
        match self.tab{
            0=>{
                self.reset_bulk_mode();
                self.query.clear();self.category.clear();self.brand.clear();self.missing=false;
                self.sort=None;self.selected_variants.clear();self.order_cache.invalidate();self.price_mode=false;
                self.reload(ctx);
            }
            1=>self.category_manager.reset_navigation(),
            2=>self.model_groups.reset_navigation(),
            3=>self.aliases.reset_navigation(),
            4=>self.brands.reset_navigation(),
            _=>{}
        }
    }
    pub(crate) fn reset_navigation(&mut self,ctx:Context){
        if self.writing.is_some()||self.has_pending_prices()||self.excel.blocks_navigation()||self.selected.is_some(){return;}
        self.tab=0;self.tab_snapshots=crate::view_state::NavigationSnapshots::new(0);
        self.reset_bulk_mode();
        self.query.clear();self.category.clear();self.brand.clear();self.missing=false;
        self.sort=None;self.selected_variants.clear();self.order_cache.invalidate();self.price_mode=false;
        self.category_manager.reset_navigation();
        self.model_groups.reset_navigation();self.aliases.reset_navigation();self.brands.reset_navigation();
        self.refresh(ctx);
    }
    pub fn refresh(&mut self,ctx:Context) {
        // Keep verified view data during page re-entry; force the worker to
        // read the operating catalog instead of treating the display cache as fresh.
        if self.writing.is_some()||self.has_pending_prices()||self.selected.is_some(){return;}
        self.result.require();
        self.next_query=None;
        self.reload(ctx);
    }
    fn reload(&mut self,ctx:Context) {
        let gateway=Arc::clone(&self.gateway);
        let cached=if self.result.required(){None}else{self.catalog.clone()};
        let query=self.query.clone();
        let category=self.category.clone();
        let brand=self.brand.clone();
        let missing=self.missing;
        let channel=self.bulk_channel_filter.clone();
        if !self.has_pending_prices(){self.error=None;}
        let selection_client=self.selection_client.clone();
        let reference_selection=self.reference_selection;
        let eligible=self.reference_eligible.clone();
        let excluded=self.reference_excluded.clone();
        self.result.submit(ctx,move||{
            if reference_selection{
                let result=management_queries::query_reference_products(
                    gateway.as_ref(),cached,&query,&category,&brand,eligible.as_ref(),&excluded
                )?;
                Ok((ManagementProductRows{catalog:result.catalog,products:result.products},result.detail_ids))
            }else if let Some(client)=selection_client{
                let result=management_queries::query_manual_products(
                    gateway.as_ref(),cached,&query,&client,&category,&brand
                )?;
                Ok((ManagementProductRows{catalog:result.catalog,products:result.products},result.detail_ids))
            }else{
                let result=if channel.is_some(){
                    management_queries::query_management_products_with_channel(
                        gateway.as_ref(),cached,&query,&category,&brand,missing,channel.as_deref())
                }else{
                    management_queries::query_management_products(
                        gateway.as_ref(),cached,&query,&category,&brand,missing)
                };
                result.map(|result|(result,Vec::new()))
            }
        });
    }
    fn has_pending_prices(&self)->bool{
        self.price_drafts.values().any(PriceDraft::dirty)
    }
    #[cfg(test)]
    pub fn blocks_navigation(&self)->bool{
        self.selected.is_some() || self.has_pending_prices()
            || !self.price_write_queue.is_empty()
            || self.writing.is_some() || self.excel.blocks_navigation()
    }
    fn price_cell_busy(&self,key:&str)->bool{
        self.writing.as_ref().is_some_and(|job|
            job.kind=="set_price"&&job.key.as_deref()==Some(key)
        )||self.price_write_queue.iter().any(|queued|queued.key==key)
    }
    fn queue_dirty_price_writes(&mut self,ctx:Context)->Result<(),String>{
        let mut writes=Vec::new();
        for (key,draft) in &self.price_drafts{
            if draft.dirty()&&!self.price_cell_busy(key){
                writes.push(QueuedPriceWrite::from_draft(key,draft)?);
            }
        }
        for write in writes{
            self.start_write("set_price",write.data,Some(write.key),ctx.clone());
        }
        Ok(())
    }
    fn finish_price_mode_exit_if_ready(&mut self){
        if !self.price_mode_exit_requested||self.writing.is_some()
            ||!self.price_write_queue.is_empty(){return;}
        self.price_mode_exit_requested=false;
        if !self.has_pending_prices(){
            self.price_mode=false;
            self.price_focus_target=None;
            self.price_previous_focus=None;
            self.price_drafts.clear();
        }
    }
    fn start_write(
        &mut self,action:&str,mut data:Value,key:Option<String>,ctx:Context
    ){
        if matches!(action,"upsert_product"|"archive_product")&&data.get("expectedEntity").is_none(){
            data["expectedEntity"]=self.original_selected.as_ref()
                .filter(|row|!field(row,"id").is_empty()).cloned().unwrap_or(Value::Null);
        }
        if action=="set_price"{
            let Some(price_key)=key.as_deref()else{
                self.error=Some("수정할 가격을 찾을 수 없습니다.\n상품과 가격을 다시 선택해 주세요.".into());
                return;
            };
            if self.price_cell_busy(price_key){return;}
            if self.writing.is_some(){
                if self.writing.as_ref().is_some_and(|job|job.kind=="set_price"){
                    self.price_write_queue.push_back(QueuedPriceWrite{
                        key:price_key.to_owned(),data
                    });
                }
                return;
            }
        }else if self.writing.is_some(){return;}
        self.launch_write(action,data,key,ctx);
    }
    fn launch_next_price_write(&mut self,ctx:Context){
        if self.writing.is_some(){return;}
        if let Some(next)=self.price_write_queue.pop_front(){
            self.launch_write("set_price",next.data,Some(next.key),ctx);
        }
    }
    fn launch_write(
        &mut self,action:&str,data:Value,key:Option<String>,ctx:Context
    ){
        if self.result.required(){
            self.error=Some("최신 상품 정보를 확인한 뒤 저장해 주세요.".into());
            return;
        }
        if action!="set_price"{
            crate::floating_notice::dispatch_pointer(&ctx,"products.action");
        }
        let Some(revision)=self.catalog.as_ref()
            .and_then(|catalog|catalog["revision"].as_u64()) else{
            if action=="set_price"{
                self.price_write_queue.clear();
                self.price_mode_exit_requested=false;
            }
            self.error=Some("최신 상품 정보를 불러오지 못했습니다. 다시 조회해 주세요.".into());
            return;
        };
        if !self.gateway.product_write_enabled(){
            if action=="set_price"{
                self.price_write_queue.clear();
                self.price_mode_exit_requested=false;
            }
            self.error=Some("상품 변경 저장 권한이 없습니다.".into());
            return;
        }
        let price_update=if action=="set_price"{
            let Some(update)=PriceUpdate::from_payload(&data)else{
                self.price_write_queue.clear();
                self.price_mode_exit_requested=false;
                self.error=Some("가격 저장 여부를 확인할 수 없습니다. 상품을 다시 조회해 주세요.".into());
                return;
            };
            Some(update)
        }else{None};
        let gateway=Arc::clone(&self.gateway);
        let name=action.to_owned();
        let (tx,rx)=mpsc::channel();
        self.writing=Some(ProductWrite{
            kind:name.clone(),key,price_update,receiver:rx,
        });
        self.error=None;
        self.notice=None;
        std::thread::spawn(move||{
            let result=gateway.mutate_product(revision,&name,data);
            let _=tx.send(result);
            ctx.request_repaint();
        });
    }
    fn changed(&mut self,ctx:&Context) {
        if self.bulk_mode{
            self.bulk_selected.clear();
            self.result.cancel();
        }
        self.next_query=Some(Instant::now()+Duration::from_millis(150));
        ctx.request_repaint_after(Duration::from_millis(160));
    }
    fn poll(&mut self,ctx:&Context) {
        if let Some(catalog)=self.excel.poll(ctx){
            self.model_groups.set_catalog(&catalog,ctx);
            self.aliases.set_catalog(&catalog,ctx);
            if self.catalog.as_ref()!=Some(&catalog){self.category_manager.invalidate_map_cache();}
            self.catalog=Some(catalog);
            self.reload(ctx.clone());
        }
        if let Some(catalog)=self.model_groups.poll(ctx){
            self.model_groups.set_catalog(&catalog,ctx);
            self.aliases.set_catalog(&catalog,ctx);
            if self.catalog.as_ref()!=Some(&catalog){self.category_manager.invalidate_map_cache();}
            self.catalog=Some(catalog);
            self.reload(ctx.clone());
        }
        let written=self.writing.as_ref().map(|job|job.receiver.try_recv());
        match written {
            Some(Ok(Ok(mut catalog)))=>{
                if let Some(job)=self.writing.take(){
                    let bulk_notice=if job.kind=="change_product_sales_channels"{
                        self.bulk_selected.clear();
                        let result=catalog.as_object_mut().and_then(|map|map.remove("productSalesChannelResult"));
                        result.map(|r|format!("{} {}건, 변경 없음 {}건",
                            if r["operation"]=="add"{"연결"}else{"해제"},r["changed"],r["unchanged"]))
                    }else if job.kind=="change_product_dispatch_location"{
                        self.bulk_selected.clear();
                        catalog.as_object_mut().and_then(|map|map.remove("productDispatchLocationResult"))
                            .map(|r|format!("기본 출고지 변경 {}건, 변경 없음 {}건",r["changed"],r["unchanged"]))
                    }else{None};
                    let price_job=job.kind=="set_price";
                    if let Some(update)=job.price_update.as_ref(){
                        update.apply_to_products(&mut self.products);
                        self.order_cache.invalidate();
                        if let Some(key)=job.key.as_deref(){
                            self.price_drafts.entry(key.to_owned())
                                .and_modify(|draft|draft.mark_saved(update.value))
                                .or_insert_with(||PriceDraft{
                                    original:update.value,
                                    input:update.value.map(|amount|
                                        amount.to_string()
                                    ).unwrap_or_default()
                                });
                        }
                    }
                    if matches!(job.kind.as_str(),"save_alias"|"delete_alias") {
                        self.aliases.on_saved(&catalog);
                    }
                    if job.kind=="upsert_brand" {
                        self.brands.on_saved(&catalog);
                    }else if job.kind=="delete_brand"{
                        self.brands.on_deleted();
                        if !self.brand.is_empty()&&self.brand!=crate::catalog_query_bridge::UNASSIGNED_BRAND_FILTER&&!rows(&catalog["brands"]).iter().any(|b|field(b,"id")==self.brand){self.brand.clear();}
                    }
                    if job.kind=="upsert_product" || job.kind=="archive_product" {
                        self.selected=None;
                        self.original_selected=None;
                        self.detail_prices.clear();
                        self.confirm_archive=false;
                        self.confirm_discard=false;
                    }
                    if job.kind=="move_products_to_category"{self.category_manager.clear_product_selection();}
                    let category_notice=if matches!(
                        job.kind.as_str(),"change_category"|"delete_category"
                    ){
                        let notice=self.category_manager.on_saved(&job.kind,&catalog);
                        if self.category_manager.take_switch_to_list(){
                            self.tab=0;
                        }
                        Some(notice)
                    }else{None};
                    // Spreadsheet-style price edits commit silently per cell.
                    // A global toast for every blur would interrupt rapid entry;
                    // validation and write failures still use the error channel.
                    self.notice=if price_job{
                        None
                    }else if let Some(notice)=bulk_notice{
                        Some(notice)
                    }else{
                        Some(category_notice.unwrap_or(match job.kind.as_str(){
                            "upsert_product"=>"상품 정보를 저장했습니다.",
                            "move_products_to_category"=>"선택 상품의 카테고리를 변경했습니다.",
                            "archive_product"=>"상품을 삭제하고 과거 기록을 보존했습니다.",
                            "change_category"=>"카테고리 변경사항을 저장했습니다.",
                            "delete_category"=>"빈 분류를 삭제했습니다.",
                            "save_alias"=>"별칭을 저장했습니다.",
                            "delete_alias"=>"별칭을 삭제했습니다.",
                            "upsert_brand"=>"브랜드 정보를 저장했습니다. 기존 연결 상품은 유지됩니다.",
                            "delete_brand"=>"브랜드를 삭제했습니다. 연결 상품의 브랜드는 미지정으로 변경됩니다.",
                            _=>"상품 변경을 저장했습니다.",
                        }).into())
                    };
                    self.model_groups.set_catalog(&catalog,ctx);
                    self.aliases.set_catalog(&catalog,ctx);
                    if self.catalog.as_ref()!=Some(&catalog){self.category_manager.invalidate_map_cache();}
            self.catalog=Some(catalog);
                    if price_job&&!self.price_write_queue.is_empty(){
                        self.launch_next_price_write(ctx.clone());
                    }else{
                        self.reload(ctx.clone());
                        self.finish_price_mode_exit_if_ready();
                    }
                }
            }
            Some(Ok(Err(error)))=>{
                if let Some(job)=self.writing.take(){
                    if job.kind=="set_price"{
                        // Keep every cell draft for correction/retry, but
                        // discard queued snapshots so edits cannot go stale.
                        self.price_write_queue.clear();
                        self.price_mode_exit_requested=false;
                    }
                }
                if self.tab==1 && self.selected.is_none() {
                    self.category_manager.report_error(error.clone());
                }
                if self.tab==3 {
                    self.aliases.on_failed(error.clone());
                }
                if self.tab==4 {
                    self.brands.on_failed(error.clone());
                }
                self.error=Some(error);
            }
            Some(Err(TryRecvError::Disconnected))=>{
                let disconnected=self.writing.take();
                let brand_write=disconnected.as_ref()
                    .is_some_and(|job|matches!(job.kind.as_str(),"upsert_brand"|"delete_brand"));
                if disconnected.as_ref().is_some_and(|job|job.kind=="set_price"){
                    self.price_write_queue.clear();
                    self.price_mode_exit_requested=false;
                }
                let message="상품 저장 여부를 확인할 수 없습니다.\n상품을 다시 조회해 주세요.".to_owned();
                if brand_write{self.brands.on_failed(message.clone());}
                self.error=Some(message);
            }
            _=>{}
        }
        if let Some(at)=self.next_query {
            if Instant::now()>=at {
                self.next_query=None;
                self.reload(ctx.clone());
            }
        }
        if let Some(result)=self.result.poll(){
            match result{
                Ok((result,detail_ids))=>{
                    let current_revision=self.catalog.as_ref()
                        .and_then(|catalog|catalog["revision"].as_u64())
                        .unwrap_or(0);
                    let incoming_revision=result.catalog["revision"].as_u64()
                        .unwrap_or(0);
                    if accepts_catalog_revision(current_revision,incoming_revision){
                        self.model_groups.set_catalog(&result.catalog,ctx);
                        self.aliases.set_catalog(&result.catalog,ctx);
                        if self.catalog.as_ref()!=Some(&result.catalog){self.category_manager.invalidate_map_cache();}
                        self.catalog=Some(result.catalog);
                        self.result.verified();
                        self.products=result.products;self.selection_detail_ids=detail_ids;self.order_cache.invalidate();
                        if self.bulk_mode{
                            let current:std::collections::HashSet<&str>=self.products.iter()
                                .map(|p|field(p,"id")).collect();
                            self.bulk_selected.retain(|id|current.contains(id.as_str()));
                        }
                        if !self.has_pending_prices(){self.error=None;}
                    }else{
                        // A query started before a price write may finish
                        // after it. Never let that older snapshot repaint
                        // the newly committed price back to its prior value.
                        self.reload(ctx.clone());
                    }
                }
                Err(e)=>{
                    if self.bulk_mode{self.result.require();}
                    self.error=Some(e);
                },
            }
        }
        // Shared refresh coordinator requests a repaint on completion.
    }
    pub fn has_modal(&self)->bool {
        self.selected.is_some() || self.excel.has_modal() ||
            (self.tab==1 && self.category_manager.has_overlay()) ||
            (self.tab==2 && self.model_groups.has_overlay()) ||
            (self.tab==3 && self.aliases.has_overlay()) ||
            (self.tab==4 && self.brands.has_overlay())
    }
    pub fn close_detail(&mut self){
        self.selected=None;
        self.original_selected=None;
        self.detail_prices.clear();
        self.confirm_archive=false;
        self.confirm_discard=false;
    }
    pub fn allow_leave(&mut self)->bool{
        if self.excel.blocks_navigation(){
            self.error=Some("상품 Excel 검토 또는 저장을 마친 뒤 이동하세요.".into());
            return false;
        }
        if self.writing.is_some()||!self.price_write_queue.is_empty(){
            self.error=Some("상품 저장이 완료된 뒤 다른 화면으로 이동하세요.".into());
            return false;
        }
        if self.selected.is_some(){return false;}
        if self.has_pending_prices(){
            self.error=Some("가격 입력을 마치고 저장이 완료된 뒤 이동하세요.".into());
            return false;
        }
        if self.tab==1 {
            if let Some(catalog)=self.catalog.as_ref(){
                if !self.category_manager.request_global_leave(catalog){return false;}
            }
            self.category_manager.clear_for_leave();
        }
        if self.tab==2 && !self.model_groups.request_global_leave(){
            return false;
        }
        if self.tab==3 && !self.aliases.request_global_leave(){
            return false;
        }
        if self.tab==4 && !self.brands.request_global_leave(){
            return false;
        }
        self.reset_bulk_mode();
        true
    }
    pub fn take_category_global_leave(&mut self)->bool{
        self.category_manager.take_global_leave_approved()
            ||self.model_groups.take_global_approval()
            ||self.aliases.take_global_approval()
            ||self.brands.take_global_approval()
    }
    pub fn category_global_leave_in_progress(&self)->bool{
        self.category_manager.global_leave_in_progress()
            ||self.model_groups.global_leave_in_progress()
            ||self.aliases.global_leave_in_progress()
            ||self.brands.global_leave_in_progress()
    }
    fn begin_edit(&mut self,product:Value){
        if self.has_pending_prices(){
            self.error=Some("가격 입력 저장이 완료된 뒤 상품 상세를 열 수 있습니다.".into());
            return;
        }
        self.detail_prices.clear();
        if let Some(variant)=rows(&product["variants"]).first() {
            for (tier,_) in product_tiers(self.catalog.as_ref().map(|c|&c["settings"]).unwrap_or(&Value::Null)) {
                self.detail_prices.insert(tier.to_owned(),
                    variant[tier].as_i64().map(|v|v.to_string())
                    .unwrap_or_default());
            }
        }
        self.original_selected=Some(product.clone());
        self.selected=Some(product);
        self.confirm_discard=false;
        self.confirm_archive=false;
    }
    fn new_product(&mut self){
        let at=chrono::Utc::now().to_rfc3339();
        let catalog=self.catalog.as_ref().unwrap_or(&Value::Null);
        let groups=bando_data_access::catalog_groups(catalog);
        let group=bando_data_access::catalog_group_for_category(catalog,&self.category)
            .filter(|key|groups.iter().any(|(group,_)|group==key))
            .or_else(||(groups.len()==1).then(||groups[0].0.clone())).unwrap_or_default();
        self.begin_edit(json!({
            "id":"","code":"","name":"","subtitle":"",
            "category":"","categories":[],"catalog":group,
            "origin":"","defaultColor":"",
            "active":true,"saleStatus":"판매중","saleUnit":true,"colorStatus":"NOT_REQUIRED",
            "variants":[{
                "id":"","color":"","option":"",
                "wholesale":null,"semi":null,"retail":null,
                "url":"","source":"MANUAL"
            }],
            "createdAt":at,"updatedAt":at
        }));
    }

    pub fn show_page(&mut self,ui:&mut Ui){
        self.show_catalog_surface(ui,None,None);
    }

    // The caller supplies the bounded popup body height. Main tabs alone
    // use the management page's title, KPI anchor and remaining-page budget.
    fn show_catalog_surface(&mut self,ui:&mut Ui,modal_body_height:Option<f32>,feedback:Option<&str>){
        let page_origin_y=ui.cursor().top();
        self.poll(ui.ctx());
        // A pointer action supersedes any deferred keyboard focus target.
        if ui.input(|input|input.pointer.any_click()){
            self.price_focus_target=None;
        }
        let price_result=self.notice.as_deref().is_some_and(|msg|
            msg.starts_with("가격 변경"));
        crate::floating_notice::sync(
            ui.ctx(),"products.result",
            if price_result{"products.price"}else{"products.action"},
            crate::floating_notice::Tone::Success,self.notice.as_deref()
        );
        crate::floating_notice::sync(
            ui.ctx(),"products.error",
            if self.price_mode&&self.tab==0{"products.price"}else{"products.action"},
            crate::floating_notice::Tone::Error,self.error.as_deref().or(feedback)
        );
        let selecting=modal_body_height.is_some();
        if !selecting{
        let (pressed,_,_)=crate::ui_layout::management_page_header(ui,"상품 관리",&[
            ("상품 목록",self.tab==0,true),
            ("카테고리 관리",self.tab==1,true),
            ("모델군 관리",self.tab==2,true),
            ("별칭 관리",self.tab==3,true),
            ("브랜드 관리",self.tab==4,true),
        ],|_|{});
        if let Some(next)=pressed {
            if next!=self.tab && self.writing.is_none() &&
                self.selected.is_none() && !self.has_pending_prices(){
                let allowed=match self.tab{
                    1=>{
                        let proceed=self.catalog.as_ref()
                            .is_none_or(|c|self.category_manager.request_tab_leave(c));
                        if !proceed{self.category_next_tab=Some(next);}
                        proceed
                    }
                    2=>self.model_groups.request_tab_leave(next),
                    3=>self.aliases.request_tab_leave(next),
                    4=>self.brands.request_tab_leave(next),
                    _=>true,
                };
                if allowed{
                    if self.tab==1{
                        self.category_manager.clear_for_leave();
                    }
                    if self.tab==0{self.reset_bulk_mode();}
                    self.tab=next;
                                        self.reload(ui.ctx().clone());
                }
            }else if self.has_pending_prices(){
                self.error=Some("가격 입력 저장이 완료된 뒤 탭을 이동할 수 있습니다.".into());
            }
        }
        if self.category_manager.take_switch_to_list(){
            self.tab=self.category_next_tab.take().unwrap_or(0);
                        self.reload(ui.ctx().clone());
        }
        if let Some(next)=self.model_groups.take_tab_change(){
            self.tab=next;
                        self.reload(ui.ctx().clone());
        }
        if let Some(next)=self.aliases.take_tab(){
            self.tab=next;
                        self.reload(ui.ctx().clone());
        }
        if let Some(next)=self.brands.take_tab(){
            self.tab=next;
                        self.reload(ui.ctx().clone());
        }
        // The category editor keeps its distinct tree layout. The other
        // product tabs share Freight Assignment's actual four-card KPI strip.
        if self.tab!=1{
            let counts=product_summary_counts(self.catalog.as_ref());
            crate::ui_layout::management_top_content(ui,|top|{
                top.horizontal_wrapped(|strip|{
                    crate::ui_layout::apply_spacing_role(strip,crate::ui_layout::SpacingRole::SummaryStrip);
                    if let Some([products,model_groups,aliases,brands])=counts{
                        crate::card::management_summary_card(strip,"등록 상품",products);
                        crate::card::management_summary_card(strip,"모델군",model_groups);
                        crate::card::management_summary_card(strip,"별칭",aliases);
                        crate::card::management_summary_card(strip,"브랜드",brands);
                    }else{
                        for label in ["등록 상품","모델군","별칭","브랜드"]{
                            crate::card::management_summary_card_with_state(strip,label,"—",theme::TextState::Pending);
                        }
                    }
                });
            });
            ui.add_space(theme::MANAGEMENT_AUXILIARY_BODY_GAP);
        }
        }
        if !selecting{self.sync_tab_navigation(ui.ctx().clone());}
        ui.push_id(("product-navigation",self.tab,self.tab_snapshots.epoch(self.tab)),|ui|{
        let can_edit=!selecting && !self.result.required() && self.gateway.product_write_enabled()
            && self.catalog.as_ref().is_some_and(|c|c["revision"].as_u64().is_some());
        let saving=self.result.required()||self.writing.is_some()||self.excel.busy();
        let bulk_locked=self.writing.is_some()||self.excel.busy();
        let mut price_write:Option<(String,Value)>=None;
        let mut open_detail:Option<Value>=None;
        let mut picked:Option<Value>=None;
        let mut begin_new=false;
        let mut bulk_write=None;
        // Category/model/alias/brand views own one primary section each.
        // Only the product-list tab has extra actions above its table card.
        if !selecting && self.tab!=0 {
            crate::card::align_management_primary_card(ui,page_origin_y);
        }
        if !selecting && self.tab==4 {
            if let Some(catalog)=self.catalog.as_ref(){
                if let Some(data)=self.brands.show_page(ui,catalog,can_edit,saving){
                    self.start_write("upsert_brand",data,None,ui.ctx().clone());
                }
            }else{
                crate::card::management_pending_primary_card(ui);
            }
            return;
        }
        if !selecting && self.tab==3 {
            if let Some(catalog)=self.catalog.as_ref(){
                if let Some(data)=self.aliases.show_page(
                    ui,catalog,can_edit,saving
                ){
                    self.start_write("save_alias",data,None,ui.ctx().clone());
                }
            }else{
                crate::card::management_pending_primary_card(ui);
            }
            return;
        }
        if !selecting && self.tab==2 {
            if let Some(catalog)=self.catalog.as_ref(){
                ui.add_enabled_ui(!self.result.required(),|ui|{
                    self.model_groups.show_page(ui,catalog,Arc::clone(&self.gateway));
                });
            }else{
                crate::card::management_pending_primary_card(ui);
            }
            return;
        }
        if !selecting && self.tab==1 {
            if let Some(catalog)=self.catalog.as_ref(){
                let blocked=saving||self.selected.is_some()||self.category_manager.has_overlay();
                self.category_manager.show_page(ui,catalog,can_edit,blocked);
                let requested=self.category_manager.take_product_request();
                let move_request=self.category_manager.take_product_move();
                if let Some(requests)=move_request.filter(|_|can_edit&&!blocked){
                    let changes=requests.iter().map(|request|
                        Self::category_move_candidate(catalog,request).map(|original|
                            json!({"expectedEntity":original,"source":request.source,"target":request.target}))
                    ).collect::<Option<Vec<_>>>();
                    if let Some(changes)=changes.filter(|v|!v.is_empty()){
                        let scope=bando_data_access::management_scope_token(catalog,"categories");
                        self.start_write("move_products_to_category",json!({"changes":changes,"expectedScope":scope}),None,ui.ctx().clone());
                    }else{self.error=Some("선택 상품 또는 이동 대상이 변경되었습니다. 다시 확인해 주세요.".into());}
                }else if let Some(id)=requested.filter(|_|!blocked){
                    let product=rows(&catalog["products"]).iter().find(|product|
                        field(product,"id")==id.as_str()&&crate::catalog_query_bridge::registered_product(product)
                    ).cloned();
                    if let Some(product)=product{self.begin_edit(product);}
                }
            }else{
                crate::card::management_pending_primary_card(ui);
            }
            return;
        }
        // Product list starts at the exact Freight Assignment card anchor.
        // Actions and optional Excel/registration editors stay INSIDE the card.
        if !selecting{crate::card::align_management_primary_card(ui,page_origin_y);}
        let card_min_height=if let Some(height)=modal_body_height{
            // Same card border and insets, but the modal owns the budget.
            crate::card::management_card_min_height_for_insets(
                height,theme::SECTION_PADDING,theme::MANAGEMENT_MASTER_TABLE_BOTTOM_PADDING
            )
        }else{
            crate::card::management_master_table_card_min_inner_height(ui)
        };
        crate::card::measured_management_master_card(ui,|panel|{
            if selecting{
                let width=panel.available_width().max(1.0);
                panel.apply_shared_width(crate::ui_layout::geometry::CardWidthPolicy::FillAvailable,width);
                crate::card::apply_height_policy(panel,crate::card::CardHeightPolicy::FillAvailable,card_min_height);
            }else{
                crate::card::fill_management_primary_card(panel,card_min_height);
            }
            crate::ui_layout::apply_spacing_role(panel,crate::ui_layout::SpacingRole::ExplicitVertical);
            // Freight-style dual-slot toolbar at wide widths. Only when
            // product filters genuinely need the space do actions wrap onto
            // a second right-aligned row; never overlay a search selector.
            let toolbar_width=panel.available_width();
            let toolbar_rect=Rect::from_min_size(
                panel.cursor().left_top(),
                Vec2::new(toolbar_width,theme::INPUT_HEIGHT)
            );
            const EXCEL_CAPTION:&str="Excel 관리";
            const ADD_CAPTION:&str="상품 추가";
            const BULK_CAPTION:&str="일괄 수정 모드 켜기";
            const PRICE_START:&str="가격 수정 모드 켜기";
            const PRICE_END:&str="가격 수정 모드 종료";
            let excel_width=crate::dropdown::caption_trigger_width(panel,&[EXCEL_CAPTION],112.0);
            let action_width=|label,role|crate::button::navigation_intrinsic_width(panel,label,role);
            let trailing_width=excel_width
                +action_width(ADD_CAPTION,theme::ButtonRole::Primary)
                +action_width(BULK_CAPTION,theme::ButtonRole::Standard)
                +action_width(PRICE_START,theme::ButtonRole::Standard)
                    .max(action_width(PRICE_END,theme::ButtonRole::Primary))
                +3.0*theme::SPACE_8+theme::SPACE_2;
            let channels=self.catalog.as_ref().map(|c|rows(&c["settings"]["salesChannels"]).to_vec()).unwrap_or_default();
            let dispatch_settings=self.catalog.as_ref().map(|c|{
                json!({"dispatchLocations":c["settings"]["dispatchLocations"]})
            }).unwrap_or(Value::Null);
            let dispatch_options=if self.bulk_mode{
                self.catalog.as_ref().map(crate::freight_manager::freight_dispatch_locations).unwrap_or_default()
            }else{Vec::new()};
            let filters=panel.horizontal_wrapped(|filter|{
                    crate::ui_layout::apply_spacing_role(filter,crate::ui_layout::SpacingRole::Toolbar);
                    let before=self.query.clone();
                    let search_response=crate::input::management_search_field(
                        filter,&mut self.query,theme::MANAGEMENT_SEARCH_MIN_WIDTH,
                        if selecting{"상품명 / 모델 / 별칭 검색"}else{"모델명 또는 상품명 검색"}
                    );
                    if self.focus_search{
                        search_response.request_focus();
                        self.focus_search=false;
                    }
                    if search_response.changed(){
                        if self.has_pending_prices()||(self.bulk_mode&&bulk_locked){
                            self.query=before;
                            self.error=Some(if self.bulk_mode{"상품 저장이 완료된 뒤 검색 조건을 변경할 수 있습니다."}
                                else{"가격 입력 저장이 완료된 뒤 검색 조건을 변경할 수 있습니다."}.into());
                        }else{self.changed(filter.ctx());}
                    }
                    let category_nodes=self.catalog.as_ref()
                        .map(category_dropdown::nodes_from_catalog)
                        .unwrap_or_default();
                    let brands=self.catalog.as_ref().map(|catalog|
                        rows(&catalog["brands"]).to_vec()).unwrap_or_default();
                    let before_category=self.category.clone();
                    // Product list uses a 30%-wider 364pt trigger while
                    // retaining the shared 34pt control height. Category
                    // hierarchy popup width and other selectors stay unchanged.
                    category_dropdown::category_dropdown(
                        filter,&category_nodes,&mut self.category,
                        theme::PRODUCT_CATEGORY_FILTER_TRIGGER_WIDTH,
                        "전체 카테고리",true,true,false
                    );
                    if self.category!=before_category{
                        if self.has_pending_prices()||(self.bulk_mode&&bulk_locked){
                            self.category=before_category;
                            self.error=Some(if self.bulk_mode{"상품 저장이 완료된 뒤 검색 조건을 변경할 수 있습니다."}
                                else{"가격 입력 저장이 완료된 뒤 검색 조건을 변경할 수 있습니다."}.into());
                        }else{self.changed(filter.ctx());}
                    }
                    let before_brand=self.brand.clone();
                    let brand_text=if self.brand==crate::catalog_query_bridge::UNASSIGNED_BRAND_FILTER{
                        "브랜드 미지정"
                    }else{brands.iter().find(|b|field(b,"id")==self.brand)
                        .map(|b|field(b,"name")).unwrap_or("전체 브랜드")};
                    let brand_choices=brand_search_choices(&brands,"전체 브랜드",true);
                    crate::dropdown::management_searchable_dropdown(
                        filter,brand_text,theme::MANAGEMENT_FILTER_DROPDOWN_WIDTH,
                        true,&mut self.brand,&brand_choices,"브랜드 검색"
                    );
                    if self.brand!=before_brand{
                        if self.has_pending_prices()||(self.bulk_mode&&bulk_locked){
                            self.brand=before_brand;
                            self.error=Some(if self.bulk_mode{"상품 저장이 완료된 뒤 검색 조건을 변경할 수 있습니다."}
                                else{"가격 입력 저장이 완료된 뒤 검색 조건을 변경할 수 있습니다."}.into());
                        }else{self.changed(filter.ctx());}
                    }
                    if !selecting{
                    let before_missing=self.missing;
                    if crate::checkbox::checkbox(
                        filter,&mut self.missing,"가격 미등록만",true
                    ).changed(){
                        if self.has_pending_prices()||(self.bulk_mode&&bulk_locked){
                            self.missing=before_missing;
                            self.error=Some(if self.bulk_mode{"상품 저장이 완료된 뒤 검색 조건을 변경할 수 있습니다."}
                                else{"가격 입력 저장이 완료된 뒤 검색 조건을 변경할 수 있습니다."}.into());
                        }else{self.changed(filter.ctx());}
                    }
                    }
                    if self.bulk_mode&&!selecting{
                        let before=self.bulk_channel_filter.clone();
                        let caption=match before.as_deref(){
                            None=>"전체 판매 경로",Some("")=>"판매 경로 미지정",
                            Some(id)=>channels.iter().find(|c|field(c,"id")==id)
                                .map(|c|field(c,"name")).unwrap_or("판매 경로 미지정"),
                        };
                        crate::dropdown::management_dropdown(filter,caption,
                            theme::FREIGHT_BULK_GROUP_WIDTH,!bulk_locked,|menu|{
                                crate::dropdown::management_dropdown_option(menu,&mut self.bulk_channel_filter,None,"전체 판매 경로");
                                crate::dropdown::management_dropdown_option(menu,&mut self.bulk_channel_filter,Some(String::new()),"판매 경로 미지정");
                                for channel in &channels{
                                    crate::dropdown::management_dropdown_option(menu,&mut self.bulk_channel_filter,
                                        Some(field(channel,"id").to_owned()),field(channel,"name"));
                                }
                            });
                        if before!=self.bulk_channel_filter{self.changed(filter.ctx());}
                    }
                    filter.min_rect()
            }).inner;

            // The trailing slot ends at the CARD inner-right edge, without
            // subtracting the table-only scrollbar gutter (master contract).
            if !selecting{
            let trailing=crate::ui_layout::management_toolbar_trailing_rect(
                toolbar_rect,trailing_width,0.0,theme::INPUT_HEIGHT
            );
            let actions_rect=if toolbar_width>=1500.0&&!self.bulk_mode
                &&filters.bottom()<=toolbar_rect.bottom()+0.5
                &&filters.right()+theme::SPACE_8<=trailing.left(){
                trailing
            }else{
                panel.add_space(theme::SPACE_8);
                let (rect,_)=panel.shared_allocate_exact_size(
                    Vec2::new(panel.available_width(),theme::INPUT_HEIGHT),
                    Sense::hover()
                );
                rect
            };
            crate::ui_layout::management_toolbar_slot(panel,"product-master-actions",
                actions_rect,Layout::right_to_left(Align::Center),true,true,|actions|{
                    crate::ui_layout::apply_spacing_role(actions,crate::ui_layout::SpacingRole::Toolbar);
                    if self.bulk_mode{
                        if crate::button::action(actions,"일괄 수정 모드 종료",
                            theme::ButtonRole::Primary,!bulk_locked).clicked(){
                            self.reset_bulk_mode();
                            self.changed(actions.ctx());
                            self.result.cancel();
                        }
                        let ready=can_edit&&!saving&&!self.result.pending()&&self.next_query.is_none();
                        if self.bulk_dispatch{
                            let chosen=self.bulk_dispatch_target.as_deref();
                            let preview=match chosen{
                                None=>"출고지 선택",
                                Some("")=>"판매 경로 기본 출고지",
                                Some(id)=>dispatch_options.iter().find(|(key,_)|key==id)
                                    .map(|(_,name)|name.as_str()).unwrap_or("출고지 선택"),
                            };
                            let allowed=chosen.is_some_and(|id|id.is_empty()||dispatch_options.iter().any(|(key,_)|key==id));
                            if crate::button::action(actions,"선택 상품에 적용",theme::ButtonRole::Standard,
                                ready&&allowed&&!self.bulk_selected.is_empty()).clicked(){
                                let products=self.products.iter().filter(|p|self.bulk_selected.contains(field(p,"id")))
                                    .map(|p|json!({"productId":p["id"],"expectedOrigin":field(p,"origin")})).collect::<Vec<_>>();
                                bulk_write=Some(("change_product_dispatch_location",json!({
                                    "dispatchLocationId":chosen,"products":products
                                })));
                            }
                            crate::dropdown::management_dropdown(actions,preview,theme::FREIGHT_BULK_GROUP_WIDTH,!saving,|menu|{
                                crate::dropdown::management_dropdown_option(menu,&mut self.bulk_dispatch_target,
                                    Some(String::new()),"판매 경로 기본 출고지");
                                for (id,name) in &dispatch_options{
                                    crate::dropdown::management_dropdown_option(menu,&mut self.bulk_dispatch_target,Some(id.clone()),name);
                                }
                            });
                        }else{
                        let target=channels.iter().find(|c|field(c,"id")==self.bulk_target);
                        let target_ok=target.is_some_and(|c|!self.bulk_add||c["active"]!=false);
                        if crate::button::action(actions,"선택 상품에 적용",theme::ButtonRole::Standard,
                            ready&&target_ok&&!self.bulk_selected.is_empty()).clicked(){
                            let products=self.products.iter().filter(|p|self.bulk_selected.contains(field(p,"id")))
                                .map(|p|json!({"productId":p["id"],"expectedLinked":rows(&p["salesChannelIds"])
                                    .iter().any(|id|id.as_str()==Some(self.bulk_target.as_str()))})).collect::<Vec<_>>();
                            bulk_write=Some(("change_product_sales_channels",json!({"salesChannelId":self.bulk_target,
                                "operation":if self.bulk_add{"add"}else{"remove"},"products":products})));
                        }
                        crate::dropdown::management_dropdown(actions,if self.bulk_add{"연결"}else{"해제"},
                            theme::MANAGEMENT_FILTER_DROPDOWN_WIDTH,!saving,|menu|{
                                crate::dropdown::management_dropdown_option(menu,&mut self.bulk_add,true,"연결");
                                crate::dropdown::management_dropdown_option(menu,&mut self.bulk_add,false,"해제");
                            });
                        crate::dropdown::management_dropdown(actions,
                            crate::dropdown::DropdownCaption::new(target.map(|c|field(c,"name")).unwrap_or("판매 경로 선택"),
                                self.bulk_target.is_empty()),theme::FREIGHT_BULK_GROUP_WIDTH,!saving,|menu|{
                                for channel in &channels{
                                    let name=field(channel,"name");
                                    let label=if channel["active"]==false{format!("{name} (사용 중지)")}else{name.to_owned()};
                                    crate::dropdown::management_dropdown_option(menu,&mut self.bulk_target,
                                        field(channel,"id").to_owned(),&label);
                                }
                            });
                        }
                        crate::dropdown::management_dropdown(actions,if self.bulk_dispatch{"기본 출고지"}else{"판매 경로"},
                            theme::MANAGEMENT_FILTER_DROPDOWN_WIDTH,!saving,|menu|{
                                crate::dropdown::management_dropdown_option(menu,&mut self.bulk_dispatch,true,"기본 출고지");
                                crate::dropdown::management_dropdown_option(menu,&mut self.bulk_dispatch,false,"판매 경로");
                            });
                        actions.label(typography::caption(&format!("{}개 선택",self.bulk_selected.len())));
                        return;
                    }
                    if crate::button::action(actions,ADD_CAPTION,
                        theme::ButtonRole::Primary,can_edit&&!saving&&!self.has_pending_prices()
                    ).clicked(){
                        begin_new=true;
                    }
                    if crate::button::action(actions,BULK_CAPTION,theme::ButtonRole::Standard,
                        can_edit&&!saving&&!self.price_mode&&!self.has_pending_prices()
                            &&!self.result.pending()&&self.next_query.is_none()).clicked(){
                        self.bulk_mode=true;
                        self.bulk_selected.clear();
                        self.sort=None;self.order_cache.invalidate();
                    }
                    if crate::button::action(actions,
                        if self.price_mode{PRICE_END}else{PRICE_START},
                        if self.price_mode{theme::ButtonRole::Primary}
                        else{theme::ButtonRole::Standard},
                        can_edit&&!saving&&!self.bulk_mode
                    ).clicked(){
                        if self.price_mode{
                            // The table commits the focused cell first; all
                            // remaining dirty drafts are queued after render.
                            self.price_mode_exit_requested=true;
                        }else{
                            self.price_mode=true;
                            self.price_mode_exit_requested=false;
                            self.price_focus_target=None;
                        }
                    }
                    // Match the shared management dropdown and overlay layer.
                    let trigger=crate::dropdown::management_dropdown_trigger(
                        actions,EXCEL_CAPTION,excel_width,
                        !saving&&!self.has_pending_prices(),None
                    );
                    self.excel.show_menu(
                        actions,&trigger,Arc::clone(&self.gateway),
                        self.catalog.is_some()&&!self.result.required()&&self.writing.is_none()
                            &&!self.has_pending_prices(),
                        self.catalog.is_some()&&!self.result.required()&&self.writing.is_none()
                            &&!self.has_pending_prices()&&self.gateway.product_write_enabled()
                    );
                }
            );
            }
            // Product list geometry must NOT depend on transient fetch or
            // save state. Inline "loading/saving" strips used to shift the
            // sticky header and virtualized table whenever a filter changed.
            // Loading is represented by existing disabled-action state;
            // completed results and errors use their established channels.
            // Registration and Excel use floating dialogs/menus;
            // neither inserts a row or moves the table header.
            let original_spacing=crate::table::management_table_container_style(panel);
            // Fixed six-column geometry: editing changes only a cell's
            // contents, never its width, column origin or scroll range.
            let tiers=product_tiers(self.catalog.as_ref().map(|c|&c["settings"]).unwrap_or(&Value::Null));
            if self.sort.is_some_and(|s|match s.column{
                ProductSortColumn::Price4=>!tiers.iter().any(|(id,_)|*id=="price4"),
                ProductSortColumn::Price5=>!tiers.iter().any(|(id,_)|*id=="price5"),
                _=>false,
            }){self.sort=None;self.order_cache.invalidate();}
            let mut base=product_grid_base(tiers.len());
            let bulk_base=[44.0,theme::PRODUCT_TABLE_NAME_MIN_WIDTH,theme::PRODUCT_TABLE_OPTION_WIDTH,
                theme::PRODUCT_TABLE_DISPATCH_WIDTH,theme::PRODUCT_TABLE_CHANNEL_WIDTH,theme::PRODUCT_TABLE_ACTION_WIDTH];
            if !selecting{
                base.splice(base.len()-1..base.len()-1,[theme::PRODUCT_TABLE_DISPATCH_WIDTH,theme::PRODUCT_TABLE_CHANNEL_WIDTH]);
            }
            let active_base=if !selecting&&self.bulk_mode{bulk_base.as_slice()}else{base.as_slice()};
            let min_width=active_base.iter().sum::<f32>()+(active_base.len()-1) as f32*theme::SPACE_8;
            let min_table_width=if selecting{1.0}else{theme::PRODUCT_TABLE_MIN_WIDTH.max(min_width)};
            crate::table::show(panel,crate::table::Header::Sticky(min_table_width),|panel,layout|{
            let table_width=layout.table_width;
            let bulk=!selecting&&self.bulk_mode;
            let bulk_widths=theme::management_single_stretch_columns(
                bulk_base,table_width,theme::SPACE_8,4);
            let widths=product_grid_widths(&base,table_width,selecting);
            let mut headings=vec![crate::table::ManagementTableColumnLabel::ProductName.text(),"색상/옵션"];
            headings.extend(tiers.iter().map(|(_,name)|name.as_str()));
            let first_scope_column=tiers.len()+2;
            if !selecting{headings.extend(["기본 출고지","판매 경로"]);}
            headings.push(if selecting{"링크"}else{"판매 상태"});
            let headings=if bulk{&["","상품명","색상/옵션","기본 출고지","판매 경로","판매 상태"][..]}else{&headings[..]};
            let action_column=if selecting{first_scope_column}else{first_scope_column+2};
            let bulk_ready=bulk&&can_edit&&!saving&&!self.result.pending()&&self.next_query.is_none();
            let selection_locked=self.has_pending_prices();
            let selection_ready=selecting && self.next_query.is_none()
                && !self.result.pending() && self.error.is_none();
            let ordered=self.order_cache.get(self.sort,||
                product_sort_order(&self.products,&self.selected_variants,self.sort)
            );
            // Each selected variant contributes an explicit three-column row.
            // Busy cells remain in the map as disabled slots so coordinates
            // never shift when an asynchronous write is in flight.
            let mut price_order=Vec::new();
            let other_price_write_busy=self.writing.as_ref()
                .is_some_and(|job|job.kind!="set_price");
            if self.price_mode{for (row_index,product_index) in ordered.iter().enumerate(){
                let product=&self.products[*product_index];
                let product_id=field(product,"id");
                let variants=rows(&product["variants"]);
                let selected_id=self.selected_variants.get(product_id)
                    .filter(|selected|variants.iter().any(|variant|
                        field(variant,"id")==selected.as_str()
                    ))
                    .cloned()
                    .or_else(||variants.first().map(|variant|
                        field(variant,"id").to_owned()));
                if let Some(variant_id)=selected_id{
                    for (column,(tier,_)) in tiers.iter().enumerate(){
                        let key=format!("{}:{}:{}",product_id,variant_id,tier);
                        price_order.push(CellNavigationCell{
                            id:key.clone(),row:row_index,column,
                            order:row_index*tiers.len()+column,
                            enabled:!self.result.required() && !other_price_write_busy &&
                                !self.price_mode_exit_requested &&
                                !self.price_cell_busy(&key),
                        });
                    }
                }
            }}
            let header_rect=layout.header_rect;
            // Only optional add rows consume space; the Excel popup,
            // asynchronous loading, and saving never do.
            // Pending, empty and populated results share ONE table height.
            // Never subtract an empty-state row from the scroll viewport.
            let scroll_max_height=crate::scrollbar::management_single_list_scroll_height(
                panel,card_min_height,0.0
            );
            // The shared component owns the 7pt rail extension.
            let mut row_left=None;
            let products=&self.products;
            let scroll_keys=|i:usize|crate::scrollbar::row_key(field(&products[ordered[i]],"id"));
            let scroll_output=crate::table::fixed_rows_snapshot(
                panel,crate::table::Viewport{width:table_width,height:scroll_max_height},
                "egui-product-price-grid",theme::PRODUCT_TABLE_ROW_HEIGHT,ordered.len(),
                self.catalog.is_some()&&!self.result.pending()&&self.next_query.is_none(),Some(&scroll_keys),
                |table,visible_rows|{
                    let first=visible_rows.start;
                    let origin=table.max_rect().min;
                    for row_index in visible_rows {
                        let product=&self.products[ordered[row_index]];
                        let product_id=field(product,"id");
                        let row_rect=crate::table::fixed_row_rect(origin,row_index,first,table_width,theme::PRODUCT_TABLE_ROW_HEIGHT);
                        #[cfg(test)]
                        crate::ui_test_support::record("data row",row_rect);
                        row_left.get_or_insert(row_rect.left());
                        if bulk{
                            let tone=crate::table::RowTone::in_sequence(row_index,ordered.len(),|index|
                                crate::table::RowTone::SelectedIf(self.bulk_selected.contains(field(&products[ordered[index]],"id"))));
                            crate::table::fixed_row(table,("product-table-fixed-row",product_id),row_rect,row_index,
                                &bulk_widths,theme::SPACE_8,tone,|row,cells|{
                            let mut checked=self.bulk_selected.contains(product_id);
                            if crate::checkbox::management_table_checkbox(row,cells[0],cells[0],
                                &mut checked,bulk_ready,("product-bulk-checkbox",product_id)).changed(){
                                if checked{self.bulk_selected.insert(product_id.to_owned());}
                                else{self.bulk_selected.remove(product_id);}
                            }
                            let name=field(product,"name");
                            let subtitle=field(product,"subtitle");
                            let title=if subtitle.is_empty(){name.to_owned()}else{format!("{name} / {subtitle}")};
                            crate::table::management_data_cell(row,cells[1],&title,typography::ManagementTableCellRole::ProductName,
                            egui::Align2::LEFT_CENTER,("product-table-text",(product_id,0)),theme::TextState::Normal,crate::table::ManagementCellInset::Standard);
                            let option=displayed_variant(product,&self.selected_variants).map(|v|option_text(product,v)).unwrap_or_default();
                            crate::table::management_data_cell(row,cells[2],&option,typography::ManagementTableCellRole::Option,
                            egui::Align2::LEFT_CENTER,("product-table-text",(product_id,1)),theme::TextState::Normal,crate::table::ManagementCellInset::Standard);
                            product_scope_cell(row,cells[3],&product_dispatch_caption(&dispatch_settings,product),product_id,"dispatch");
                            product_scope_cell(row,cells[4],&product_channel_caption(&channels,product),product_id,"channels");
                            let status=displayed_sale_status(product);
                            crate::table::management_status_cell(row,cells[5],
                                status,sale_status_color(status),egui::Align2::CENTER_CENTER,("product-table-text",(product_id,5)));
                            });
                            continue;
                        }
                        let allowed=selecting && selection_ready && !saving && table.is_enabled()
                            && if self.reference_selection{
                                selectable_reference_product(product_id,self.reference_eligible.as_ref(),
                                    &self.reference_membership,&self.reference_excluded)
                            }else{
                                selectable_order_product(product)
                                    && rows(&product["variants"]).first().is_some_and(|v|!field(v,"id").is_empty())
                            };
                        product_grid_row(table,("product-table-fixed-row",product_id),row_rect,row_index,
                            &widths,crate::table::RowTone::Interactive(allowed||(!selecting&&!saving)),|row,cells|{
                        let row_clip=row.clip_rect();
                                let variants=rows(&product["variants"]);
                                let link=if selecting && selection_ready
                                    && self.selection_detail_ids.iter().any(|id|id==product_id){
                                    variants.first().map(|v|field(v,"url")).filter(|url|!url.is_empty())
                                }else{None};
                                let mut choose_row=false;
                                // Keep nested option controls and external links independent.
                                if allowed{
                                    for (column,cell) in cells.iter().enumerate(){
                                        if (column==1&&variants.len()>1)||(column==action_column&&link.is_some()){continue;}
                                        let hit=cell.expand2(Vec2::new(theme::SPACE_8/2.0,0.0))
                                            .intersect(row_clip).intersect(row_rect);
                                        if !hit.is_positive(){continue;}
                                        let response=crate::table::registry_row_hit(
                                            row,hit,row.make_persistent_id(("product-picker-row",column)),true
                                        ).on_hover_cursor(egui::CursorIcon::PointingHand);
                                        choose_row|=response.clicked();
                                    }
                                }
                                // Preserve management browsing and price editing.
                                if !selecting&&!saving{
                                    let has_variant_menu=rows(&product["variants"]).len()>1;
                                    let has_price_editor=self.price_mode&&!rows(&product["variants"]).is_empty();
                                    for (column,cell) in cells.iter().enumerate(){
                                        if (column==1&&has_variant_menu)||(has_price_editor&&(2..first_scope_column).contains(&column)){continue;}
                                        let hit=cell.expand2(Vec2::new(theme::SPACE_8/2.0,0.0))
                                            .intersect(row_clip).intersect(row_rect);
                                        if !hit.is_positive(){continue;}
                                        let response=row.interact(hit,row.make_persistent_id(("product-detail-row",column)),Sense::click())
                                            .on_hover_cursor(egui::CursorIcon::PointingHand);
                                        #[cfg(test)]
                                        crate::ui_test_support::record_control_response("product detail cell",&response,row.clip_rect(),None);
                                        if response.clicked(){open_detail=Some(product.clone());}
                                    }
                                }
                                let name=field(product,"name");
                                let subtitle=field(product,"subtitle");
                                let mut display=if subtitle.is_empty(){name.to_owned()}
                                    else{format!("{name} / {subtitle}")};
                                if let Some(group)=self.reference_membership.get(product_id){
                                    display.push_str(&format!(" / 소속 모델군: {group}"));
                                }
                                crate::table::management_data_cell(row,cells[0],&display,typography::ManagementTableCellRole::ProductName,
                            egui::Align2::LEFT_CENTER,("product-table-text",(product_id,0)),theme::TextState::Normal,crate::table::ManagementCellInset::Standard);
                                let mut selected_id=self.selected_variants
                                    .get(product_id).cloned().unwrap_or_default();
                                if !variants.iter().any(|v|
                                    field(v,"id")==selected_id.as_str()){
                                    selected_id=variants.first()
                                        .map(|v|field(v,"id").to_owned())
                                        .unwrap_or_default();
                                }
                                if variants.len()>1{
                                    let chosen=variants.iter().find(|v|
                                        field(v,"id")==selected_id.as_str())
                                        .unwrap_or(&variants[0]);
                                    let current_label=option_text(product,chosen);
                                    crate::table::product_variant_cell(row,("product-variant",product_id),cells[1],row_clip,
                                        !selection_locked,|controls,dropdown_width|{
                                            crate::dropdown::management_dropdown(
                                                controls,
                                                if current_label.is_empty(){"기본"}
                                                else{&current_label},
                                                dropdown_width,
                                                true,|choices|{
                                                    for variant in variants{
                                                        let label=option_text(product,variant);
                                                        crate::dropdown::management_dropdown_option(
                                                            choices,&mut selected_id,
                                                            field(variant,"id").to_owned(),
                                                            if label.is_empty(){"기본"}else{&label}
                                                        );
                                                    }
                                                });
                                        }
                                    );
                                }else if let Some(variant)=variants.first(){
                                    let label=option_text(product,variant);
                                    crate::table::management_data_cell(row,cells[1],&label,typography::ManagementTableCellRole::Option,
                            egui::Align2::LEFT_CENTER,("product-table-text",(product_id,1)),theme::TextState::Normal,crate::table::ManagementCellInset::Standard);
                                }else{
                                    crate::table::management_data_cell(row,cells[1],"",typography::ManagementTableCellRole::Option,
                            egui::Align2::LEFT_CENTER,("product-table-text",(product_id,1)),theme::TextState::Normal,crate::table::ManagementCellInset::Standard);
                                }
                                if self.selected_variants.get(product_id)!=Some(&selected_id){
                                    let changed=displayed_variant(product,&self.selected_variants)
                                        .is_some_and(|v|field(v,"id")!=selected_id);
                                    self.selected_variants.insert(product_id.to_owned(),selected_id.clone());
                                    if changed{self.order_cache.invalidate();}
                                }
                                let selected_variant=variants.iter().find(|v|
                                    field(v,"id")==selected_id.as_str()
                                );
                                for (offset,(tier,_)) in tiers.iter().enumerate(){
                                    if let Some(variant)=selected_variant{
                                        if self.price_mode {
                                            let key=format!(
                                                "{}:{}:{}",product_id,
                                                field(variant,"id"),tier
                                            );
                                            let original=variant[*tier].as_i64();
                                            let cell_busy=self.writing.as_ref().is_some_and(|job|
                                                job.kind=="set_price"&&job.key.as_deref()==Some(key.as_str())
                                            )||self.price_write_queue.iter().any(|queued|
                                                queued.key==key
                                            );
                                            let other_write_busy=saving&&!self.writing.as_ref()
                                                .is_some_and(|job|job.kind=="set_price");
                                            let entry=self.price_drafts.entry(key.clone())
                                                .or_insert_with(||PriceDraft{
                                                    original,
                                                    input:original.map(|v|v.to_string())
                                                        .unwrap_or_default()
                                                });
                                            crate::table::worksheet_money_cell(row,("product-price-edit",key.as_str()),
                                                cells[offset+2],row_clip,
                                                !(other_write_busy||cell_busy||self.price_mode_exit_requested),
                                                |inputs|{
                                                    inputs.push_id(
                                                        ("product-price-cell",product_id,
                                                         field(variant,"id"),tier),
                                                        |inputs|{
                                                            // Keep the numeric ending and the won
                                                            // suffix on the same right-hand anchor
                                                            // as the read-only "26,000원" cell.
                                                            // The field ends 2pt before its column,
                                                            // whereas display text ends 8pt before
                                                            // it: 8 - 2 = 6pt suffix inset.
                                                            // Capture and consume the current focused cell's
                                                            // arrows BEFORE TextEdit treats them as caret moves.
                                                            // Keep each variant/tier's IME state isolated.
                                                            let editor_slot=egui::Id::new((
                                                                "product-price-grid-editor",key.as_str()
                                                            ));
                                                            let navigation_key=cell_navigation::
                                                                consume_worksheet_navigation_before_editor(
                                                                    inputs.ctx(),editor_slot
                                                                );
                                                            let escape_pressed=crate::overlay::cell_escape_requested(inputs.ctx());
                                                            let response=crate::table::worksheet_money_field(
                                                                inputs,&mut entry.input
                                                            );
                                                            cell_navigation::remember_worksheet_editor(
                                                                inputs.ctx(),editor_slot,response.id
                                                            );
                                                            if response.gained_focus(){
                                                                select_all_price_text(
                                                                    inputs,&response,&entry.input
                                                                );
                                                            }
                                                            crate::floating_notice::sized_text_caret(
                                                                inputs,"products.price",&response,
                                                                &entry.input,typography::management_table_money_font(),
                                                                false,8.0
                                                            );
                                                            // Excel-style cell editing: blur commits
                                                            // automatically. Enter moves vertically,
                                                            // Tab moves horizontally, and Escape only
                                                            // restores this cell's last committed value.
                                                            if response.clicked(){
                                                                self.price_focus_target=None;
                                                            }
                                                            // egui can surrender TextEdit focus on Escape
                                                            // before producing the Response. The former
                                                            // focus owner must cancel, not enter blur-save.
                                                            let was_focused=self.price_previous_focus==Some(response.id);
                                                            let blurred=response.lost_focus()
                                                                ||(was_focused&&!response.has_focus());
                                                            let escape=escape_pressed&&(was_focused||response.lost_focus()
                                                                ||(response.has_focus()&&!response.gained_focus()))
                                                                && crate::overlay::take_cell_escape(&response,was_focused);
                                                            let navigation_target=navigation_key
                                                                .and_then(|navigation|
                                                                    cell_navigation::resolve_cell_navigation_target(
                                                                        &price_order,&key,navigation
                                                                    )
                                                                );
                                                            let arrow_edge=navigation_key.is_some_and(|key|
                                                                !key.commits_at_boundary())&&navigation_target.is_none();
                                                            let keyboard_commit=(response.has_focus()
                                                                ||response.lost_focus())
                                                                &&navigation_key.is_some()
                                                                &&!arrow_edge;
                                                            if escape{
                                                                entry.reset_to_original();
                                                                response.surrender_focus();
                                                                self.price_focus_target=None;
                                                                self.error=None;
                                                            }else if keyboard_commit{
                                                                match entry.parse(){
                                                                    Ok(value)=>{
                                                                        self.price_focus_target=navigation_target;
                                                                        response.surrender_focus();
                                                                        if entry.dirty()&&!cell_busy{
                                                                            price_write=Some((
                                                                                key.clone(),json!({
                                                                                    "productId":product_id,
                                                                                    "variantId":field(variant,"id"),
                                                                                    "tier":tier,"price":value,
                                                                                    "expected":entry.original
                                                                                })
                                                                            ));
                                                                        }
                                                                    }
                                                                    Err(message)=>{
                                                                        self.error=Some(message);
                                                                        self.price_focus_target=None;
                                                                        response.request_focus();
                                                                    }
                                                                }
                                                                if !entry.dirty(){
                                                                    entry.normalize_if_unchanged();
                                                                }
                                                            }else if blurred{
                                                                if entry.dirty()&&!cell_busy{
                                                                    match entry.parse(){
                                                                    Ok(value)=>{
                                                                        price_write=Some((
                                                                            key.clone(),json!({
                                                                                "productId":product_id,
                                                                                "variantId":field(variant,"id"),
                                                                                "tier":tier,"price":value,
                                                                                "expected":entry.original
                                                                            })
                                                                        ));
                                                                    }
                                                                        Err(message)=>self.error=Some(message),
                                                                    }
                                                                }else if !entry.dirty(){
                                                                    entry.normalize_if_unchanged();
                                                                }
                                                            }
                                                            if self.price_focus_target.as_deref()
                                                                ==Some(key.as_str()){
                                                                response.request_focus();
                                                                // Programmatic worksheet navigation must select the
                                                                // existing amount immediately, including a target
                                                                // rendered later in the same frame.
                                                                select_all_price_text(inputs,&response,&entry.input);
                                                                self.price_focus_target=None;
                                                            }
                                                            if response.changed(){self.error=None;}
                                                        }
                                                    );
                                                }
                                            );
                                        }else{
                                            crate::table::worksheet_money_text(
                                                row,cells[offset+2],&price(&variant[*tier]),
                                                theme::TextState::value(variant[*tier].as_i64().is_some())
                                            );
                                        }
                                    }else{
                                        crate::table::management_data_cell(row,cells[offset+2],"—",typography::ManagementTableCellRole::Money,
                            egui::Align2::LEFT_CENTER,("product-table-text",(product_id,offset+2)),theme::TextState::Unconfirmed,crate::table::ManagementCellInset::Standard);
                                    }
                                }
                                if selecting{
                                    if choose_row && allowed{
                                        picked=Some(if self.reference_selection{
                                            serde_json::json!({"productId":product_id})
                                        }else{serde_json::json!({
                                            "productId":product_id,"variantId":selected_id
                                        })});
                                    }
                                    if let Some(url)=link{
                                        crate::table::product_link_cell(row,("product-table-action",product_id),
                                            cells[action_column],row_clip,!saving,|actions|{
                                                if crate::button::action(actions,"링크",
                                                    theme::ButtonRole::TableSecondary,true
                                                ).clicked(){
                                                    actions.ctx().open_url(egui::OpenUrl::new_tab(url.to_owned()));
                                                }
                                            }
                                        );
                                    }
                                }else{
                                    product_scope_cell(row,cells[first_scope_column],&product_dispatch_caption(&dispatch_settings,product),product_id,"dispatch");
                                    product_scope_cell(row,cells[first_scope_column+1],&product_channel_caption(&channels,product),product_id,"channels");
                                    let status=displayed_sale_status(product);
                                    crate::table::management_status_cell(
                                        row,cells[action_column],
                                        status,sale_status_color(status),egui::Align2::CENTER_CENTER,
                                        ("product-table-text",(product_id,5))
                                    );
                                }
                                
                            }
                        );
                    }
                }
            );
            // Paint the same six-column geometry after the scroll output,
            // translating only the shared horizontal scroll offset.
            let header_left=row_left.unwrap_or(
                header_rect.left()-scroll_output.state.offset.x
            );
            let header_origin=egui::pos2(header_left,header_rect.top());
            let header_cells=if bulk{
                crate::table::management_table_cells(header_origin,&bulk_widths,header_rect.height(),theme::SPACE_8).to_vec()
            }else{
                product_grid_header(header_origin,&widths,header_rect.height())
            };
            // Master header owns the same 34pt text area and inset 2pt
            // bottom rule as Freight Assignment; no clipped 1pt edge stroke.
            let (_,clicked_sort)=crate::table::header_columns(panel,header_rect,layout.header_content_rect,&header_cells,theme::SPACE_8,|panel,header_text_rect|{
            let mut clicked_sort=None;
            for (index,title) in headings.iter().enumerate(){
                let rect=header_cells[index].intersect(header_text_rect);
                if rect.width()<=0.0{continue;}
                if bulk&&index==0{
                    let mut all=!self.products.is_empty()&&self.products.iter()
                        .all(|p|self.bulk_selected.contains(field(p,"id")));
                    if crate::checkbox::management_table_checkbox(panel,header_cells[0],header_text_rect,
                        &mut all,bulk_ready&&!self.products.is_empty(),"product-bulk-select-all").changed(){
                        self.bulk_selected.clear();
                        if all{self.bulk_selected.extend(self.products.iter().map(|p|field(p,"id").to_owned()));}
                    }
                    continue;
                }
                let column=if bulk{match index{1=>ProductSort::column_at(0,&tiers),2=>ProductSort::column_at(1,&tiers),_=>None}}
                    else{ProductSort::column_at(index,&tiers)};
                let title_galley=typography::management_table_header_galley(panel,title);
                let arrow=column.map(|column|{
                    let (text,color)=match self.sort
                        .filter(|state|state.column==column).map(|sort|sort.direction){
                        Some(ProductSortDirection::Ascending)=>("▲",theme::icon_ink(theme::IconRole::SortIndicator,theme::VisualState::Selected)),
                        Some(ProductSortDirection::Descending)=>("▼",theme::icon_ink(theme::IconRole::SortIndicator,theme::VisualState::Selected)),
                        None=>("↕",theme::icon_ink(theme::IconRole::SortIndicator,theme::VisualState::Normal)),
                    };
                    (typography::management_table_header_galley(panel,text),color)
                });
                let alignment=if bulk{
                    if index==5{crate::table::HeadingAlign::Center{min_left:None}}
                    else{crate::table::HeadingAlign::Left(theme::SPACE_8)}
                }else if (2..first_scope_column).contains(&index){crate::table::HeadingAlign::Right{inset:theme::SPACE_8,min_left:Some(theme::SPACE_8)}}
                    else if index==action_column{crate::table::HeadingAlign::Center{min_left:None}}
                    else{crate::table::HeadingAlign::Left(theme::SPACE_8)};
                crate::table::heading(panel,header_cells[index],header_text_rect,rect,alignment,title_galley,arrow);
                if let Some(column)=column{
                    if crate::table::sort_clicked(panel,rect,("product-price-sort",index)){
                        clicked_sort=Some(ProductSort::next(self.sort,column));
                    }
                }
            }
            
            
                clicked_sort
            });
            
            if let Some(next)=clicked_sort{
                self.sort=next;
                panel.ctx().request_repaint();
            }
            crate::table::restore_management_table_style(panel,original_spacing);
            let empty_state=if self.products.is_empty()
                && !self.result.pending() && self.error.is_none(){
                Some(if self.query.is_empty() && self.category.is_empty()
                    && self.brand.is_empty() && !self.missing&&self.bulk_channel_filter.is_none(){
                    "등록된 상품이 없습니다."
                }else{"조건에 맞는 상품이 없습니다."})
            }else{None};
            // Paint inside the preallocated body. An empty search result
            // must not add a row or change scrollbar/table geometry.
            let body_rect=scroll_output.geometry.data_rect(layout);
            crate::status_notice::management_body_state_overlay(
                panel,body_rect,empty_state
            );

            (scroll_output.geometry,())
        });
        });
        // Capture focus after the entire grid (including a later cell's
        // click or keyboard handoff) has been rendered. This identifies
        // exactly one prior owner if focus disappears between passes.
        self.price_previous_focus=if self.price_mode{
            ui.memory(|memory|memory.focused())
        }else{None};
        if let Some((key,data))=price_write {
            self.start_write("set_price",data,Some(key),ui.ctx().clone());
        }
        if let Some((kind,data))=bulk_write{
            self.start_write(kind,data,None,ui.ctx().clone());
        }
        if self.price_mode_exit_requested{
            if let Err(message)=self.queue_dirty_price_writes(ui.ctx().clone()){
                self.price_mode_exit_requested=false;
                self.error=Some(message);
            }
        }
        self.finish_price_mode_exit_if_ready();
        if let Some(product)=picked{
            self.selection_result=Some(product);
        }
        if let Some(product)=open_detail {
            self.begin_edit(product);
        }else if begin_new {
            self.new_product();
        }
        });
    }
    fn product_price_candidate(
        draft:&Value,inputs:&HashMap<String,String>,
    )->Result<Value,String>{
        let mut next=draft.clone();
        let variant=next["variants"].as_array_mut()
            .and_then(|rows|rows.first_mut())
            .ok_or("상품의 단일 판매 구성을 확인할 수 없습니다.")?;
        for tier in bando_data_access::price_tiers::IDS{
            if let Some(raw)=inputs.get(tier){variant[tier]=json!(parse_product_price(raw,"가격",false)?);}
            else if matches!(tier,"wholesale"|"semi"|"retail"){return Err("상품 가격 입력이 없습니다.".into());}
        }
        Ok(next)
    }
    /// egui Window width describes its inner content, not the outer frame.
    /// Keep the frame and the requested gutter within the Kakao-safe area.
    fn detail_modal_width(work_width:f32)->f32{
        let outer_reserve=2.0*(theme::MODAL_VIEWPORT_GUTTER
            +theme::MODAL_PANEL_PADDING_X+theme::FRAME_STROKE_WIDTH);
        theme::PRODUCT_DETAIL_MODAL_WIDTH.min((work_width-outer_reserve).max(1.0))
    }
    /// Keep the fixed image and allocate all remaining space to the overview.
    fn detail_columns(width:f32)->Option<(f32,f32)>{
        let inset=2.0*(theme::MODAL_SECTION_PADDING+theme::FRAME_STROKE_WIDTH);
        let image=theme::PRODUCT_DETAIL_IMAGE_SIZE+inset;
        crate::card::fixed_and_remaining_columns(width,image,theme::MODAL_MASTER_WORKSPACE_GAP,310.0)
            .map(|(fixed,remaining)|(remaining,fixed))
    }
    fn detail_image_size(available:f32)->f32{
        theme::PRODUCT_DETAIL_IMAGE_SIZE.min(available.max(1.0))
    }
    fn detail_history_widths(available:f32)->Vec<f32>{
        // Share the visible width without a 500pt minimum that creates an
        // unnecessary horizontal scroll. Tooltips retain full cell text.
        let usable=(available-4.0*theme::SPACE_8).max(5.0);
        [0.27,0.13,0.19,0.19,0.22].into_iter().map(|ratio|usable*ratio).collect()
    }
    fn detail_wide_text(
        ui:&mut Ui,draft:&mut Value,key:&str,label:&str,enabled:bool
    ){
        crate::popup::modal_labeled_row(ui,label,|line|{
            let mut value=field(draft,key).to_owned();
            line.add_enabled_ui(enabled,|input|{
                let width=input.available_width().max(1.0);
                if crate::input::flexible_text_field(
                    input,&mut value,width,label
                ).changed(){
                    draft[key]=json!(value);
                }
            });
        });
    }
    fn detail_image_column(
        &mut self,ui:&mut Ui,draft:&mut Value,
        editable:bool,busy:bool,photo_error:&mut Option<String>
    ){
        // The caller's shared modal_section owns the title and divider.
        // Keep 320pt whenever possible. Only a genuinely narrow stacked
        // workspace may reduce the square to its available card width.
        let size=Self::detail_image_size(ui.available_width());
        self.photos.photo(ui,draft,size);
        crate::ui_layout::wrapped_actions(ui,|actions|{
            if crate::button::action(
                actions,"이미지 등록",theme::ButtonRole::Standard,
                editable&&!busy
            ).clicked(){
                match product_images::choose_and_optimize_photo(){
                    Ok(Some(data))=>{
                        draft["imageData"]=json!(data);
                        draft["imageOverride"]=json!("MANUAL");
                        self.photos.clear();
                    }
                    Ok(None)=>{}
                    Err(error)=>*photo_error=Some(error),
                }
            }
            if crate::button::action(
                actions,"이미지 제거",theme::ButtonRole::Quiet,
                editable&&!busy
            ).clicked(){
                draft["imageData"]=Value::Null;
                draft["imageOverride"]=json!("HIDDEN");
                self.photos.clear();
            }
        });
    }
    fn assign_product_category(draft:&mut Value,id:&str,choices:&[(String,String)],nodes:&[category_dropdown::CategoryNode]){
        let index=category_dropdown::tree_index(nodes);
        let assigned=rows(&draft["categories"]).iter().filter_map(Value::as_str).map(str::to_owned).collect::<Vec<_>>();
        let mut leaves=assigned.iter().filter(|old|!assigned.iter().any(|other|
            other!=*old&&category_dropdown::chain(&index,other).iter().any(|ancestor|ancestor==*old)))
            .cloned().collect::<Vec<_>>();
        leaves.pop();
        if !id.is_empty()&&!leaves.iter().any(|old|old==id){leaves.push(id.to_owned());}
        let primary=leaves.last().map(String::as_str).unwrap_or("");
        draft["category"]=json!(choices.iter().find(|(key,_)|key==primary)
            .map(|(_,name)|name.as_str()).unwrap_or(""));
        draft["categories"]=json!(leaves);
    }

    fn category_move_candidate(catalog:&Value,request:&crate::category_tree::ProductMove)->Option<Value>{
        if request.id.is_empty()||request.source.is_empty()||request.target.is_empty()
            ||request.source==request.target{return None;}
        let choices=category_choices(catalog);
        if !choices.iter().any(|(id,_)|id==&request.target){return None;}
        if rows(&catalog["categories"]).iter().any(|c|
            field(c,"id")==request.target.as_str()&&c["active"]==false){return None;}
        let original=rows(&catalog["products"]).iter().find(|product|
            field(product,"id")==request.id.as_str()&&crate::catalog_query_bridge::registered_product(product)
                &&rows(&product["categories"]).iter().any(|id|id.as_str()==Some(request.source.as_str()))
        )?.clone();
        Some(original)
    }

    fn detail_overview_column(
        ui:&mut Ui,draft:&mut Value,
        brands:&[Value],categories:&[(String,String)],
        category_nodes:&[category_dropdown::CategoryNode],groups:&[(String,String)],
        editable:bool,busy:bool
    ){
        Self::detail_wide_text(ui,draft,"name","상품명",editable&&!busy);
        Self::detail_wide_text(
            ui,draft,"subtitle","상품 옵션",editable&&!busy
        );
        if field(draft,"id").is_empty(){
            crate::popup::modal_labeled_row(ui,"상품군",|row|{
                let before=field(draft,"catalog").to_owned();
                let mut selected=before.clone();
                let label=groups.iter().find(|(id,_)|id==&selected).map(|(_,name)|name.as_str()).unwrap_or("상품군 선택");
                row.add_enabled_ui(editable&&!busy,|input|{
                    let width=input.available_width().max(1.0);
                    crate::dropdown::management_dropdown(input,label,width,true,|options|{
                        for (key,name) in groups{
                            crate::dropdown::management_dropdown_option(options,&mut selected,key.clone(),name);
                        }
                    });
                });
                if selected!=before{
                    draft["catalog"]=json!(selected);
                    draft["categories"]=json!([]);
                    draft["category"]=json!("");
                }
            });
        }
        crate::popup::modal_labeled_row(ui,"카테고리",|row|{
            let before=draft["categories"].as_array()
                .and_then(|ids|ids.last())
                .and_then(Value::as_str).unwrap_or("").to_owned();
            let mut category_id=before.clone();
            row.add_enabled_ui(editable&&!busy,|input|{
                let width=input.available_width().max(1.0);
                category_dropdown::category_dropdown(
                    input,category_nodes,&mut category_id,width,
                    "카테고리 미지정",true,true,true
                );
            });
            if category_id!=before{
                let index=category_dropdown::tree_index(category_nodes);
                let chain=category_dropdown::chain(&index,&category_id);
                if !category_id.starts_with("catalog-root:"){
                    if field(draft,"id").is_empty(){
                        if let Some(key)=chain.first().and_then(|root|root.strip_prefix("catalog-root:")){
                            if groups.iter().any(|(group,_)|group==key){draft["catalog"]=json!(key);}
                        }
                    }
                    Self::assign_product_category(draft,&category_id,categories,category_nodes);
                }
            }
        });
        crate::popup::modal_labeled_row(ui,"브랜드",|row|{
            let before=field(draft,"brandId").to_owned();
            let mut brand_id=before.clone();
            let label=brands.iter().find(|b|field(b,"id")==brand_id)
                .map(|b|field(b,"name")).unwrap_or("브랜드 미지정");
            row.add_enabled_ui(editable&&!busy,|input|{
                let width=input.available_width().max(1.0);
                let brand_choices=brand_search_choices(brands,"브랜드 미지정",false);
                crate::dropdown::management_searchable_dropdown(
                    input,crate::dropdown::DropdownCaption::new(label,
                        !brands.iter().any(|b|!brand_id.is_empty()&&field(b,"id")==brand_id)),width,true,
                    &mut brand_id,&brand_choices,"브랜드 검색"
                );
            });
            if brand_id!=before{
                draft["brandId"]=if brand_id.is_empty(){
                    Value::Null
                }else{json!(brand_id)};
            }
        });
    }
    fn detail_price_column(
        ui:&mut Ui,draft:&mut Value,
        prices:&mut HashMap<String,String>,channels:&[Value],tiers:&[(&str,String)],editable:bool,busy:bool
    ){
        let price_width=crate::popup::modal_labeled_row(ui,"판매 상태",|line|{
            let width=(line.available_width()*0.5).max(1.0);
            let current=displayed_sale_status(draft);
            let mut selected=current.to_owned();
            line.add_enabled_ui(editable&&!busy,|input|{
                crate::dropdown::management_status_dropdown(
                    input,current,width,true,
                    sale_status_color(current),|options|{
                        for state in SALE_STATES{
                            crate::dropdown::management_status_dropdown_option(
                                options,&mut selected,state.to_owned(),
                                state,sale_status_color(state)
                            );
                        }
                    });
            });
            if selected!=current{set_sale_status(draft,&selected);}
            width
        });
        crate::popup::modal_labeled_row(ui,"판매 경로",|line|{
            let mut selected=rows(&draft["salesChannelIds"]).to_vec();
            let caption=match selected.as_slice(){
                []=>"미지정".to_owned(),
                [id]=>channels.iter().find(|channel|channel["id"]==*id)
                    .map(|channel|field(channel,"name").to_owned())
                    .unwrap_or_else(||"판매 경로 1개".to_owned()),
                _=>format!("판매 경로 {}개",selected.len()),
            };
            let before=selected.clone();
            let width=line.available_width().max(1.0);
            crate::dropdown::management_dropdown(
                line,crate::dropdown::DropdownCaption::new(&caption,selected.is_empty()),
                width,editable&&!busy,|menu|{
                    if channels.is_empty(){
                        crate::ui_primitives::management_body_state_inline(menu,"등록된 판매 경로가 없습니다.");
                    }
                    for channel in channels{
                        let id=field(channel,"id");
                        if id.is_empty(){continue;}
                        let value=json!(id);
                        let mut checked=selected.contains(&value);
                        let active=channel["active"]!=false;
                        let label=if active{field(channel,"name").to_owned()}
                            else{format!("{} (사용 중지)",field(channel,"name"))};
                        let enabled=active||checked;
                        if menu.push_id(id,|row|crate::checkbox::checkbox(
                            row,&mut checked,&label,enabled
                        )).inner.changed(){
                            if checked{selected.push(value);}
                            else{selected.retain(|existing|existing!=&value);}
                        }
                    }
                }
            );
            if selected!=before{draft["salesChannelIds"]=json!(selected);}
        });
        let mut navigation=cell_navigation::WorksheetFocus::new(
            ui.make_persistent_id("product-detail-price-cells"),
            cell_navigation::vertical_worksheet_cells(tiers.iter().map(|(id,_)|*id),editable&&!busy)
        );
        for (tier,label) in tiers{
            let tier=*tier;
            crate::popup::modal_labeled_row(ui,label,|line|{
                let value=prices.entry(tier.to_owned())
                    .or_insert_with(String::new);
                // All four controls share the half-width status trigger's
                // left/right anchors. The currency unit stays outside the input.
                navigation.before(line.ctx(),tier,value);
                let response=crate::input::money_field_sized(line,value,price_width,editable&&!busy);
                navigation.record(tier,response,value);
                line.label(typography::field_label("원"));
            });
        }
        navigation.finish(ui.ctx());
    }
    fn detail_form_label_width(ctx:&Context,tiers:&[(&str,String)])->f32{
        crate::popup::measured_form_label_width(ctx,
            ["상품명","상품 옵션","카테고리","브랜드","판매 상태","판매 경로",
             "배송 그룹","기본 출고지","홈페이지 상품 연결"].into_iter()
                .chain(tiers.iter().map(|(_,label)|label.as_str())),false)
    }
    fn detail_dispatch_settings(ui:&mut Ui,draft:&mut Value,shipping:&Value,groups:&[Value],
        locations:&[(String,String)],editable:bool){
        let preferred=crate::popup::measured_form_label_width(ui.ctx(),["기본 출고지","배송 그룹"],false);
        crate::popup::measured_form_grid(ui,preferred,120.0,|form|{
            let selector_id=form.make_persistent_id(("product-dispatch-group-location",field(draft,"id")));
            let mut preferred_group_location=form.ctx().data(|memory|memory.get_temp::<String>(selector_id));
            crate::popup::modal_labeled_row(form,"기본 출고지",|line|{
                let before=field(draft,"origin").to_owned();
                let mut chosen=before.clone();
                let caption=if chosen.is_empty(){"판매 경로 기본 출고지"}
                    else{locations.iter().find(|(id,_)|id==&chosen).map(|(_,name)|name.as_str()).unwrap_or(&chosen)}.to_owned();
                let width=line.available_width();
                crate::dropdown::management_dropdown(line,&caption,width,editable,|options|{
                    crate::dropdown::management_dropdown_option(options,&mut chosen,String::new(),"판매 경로 기본 출고지");
                    for (id,name) in locations{
                        crate::dropdown::management_dropdown_option(options,&mut chosen,id.clone(),name);
                    }
                });
                if chosen!=before{
                    preferred_group_location=(!chosen.is_empty()).then(||chosen.clone());
                    draft["origin"]=json!(chosen);
                }
            });
            crate::popup::modal_labeled_row(form,"배송 그룹",|line|{
                let default=field(draft,"origin");
                let mut scope=preferred_group_location.take().filter(|id|locations.iter().any(|(key,_)|key==id))
                    .or_else(||locations.iter().find(|(id,_)|id==default).map(|(id,_)|id.clone()))
                    .or_else(||locations.iter().find(|(id,_)|id=="FACTORY").map(|(id,_)|id.clone()))
                    .or_else(||locations.first().map(|(id,_)|id.clone())).unwrap_or_default();
                line.columns(2,|cols|{
                    let location_label=locations.iter().find(|(id,_)|id==&scope).map(|(_,name)|name.as_str()).unwrap_or("출고지 미지정");
                    let left=&mut cols[0];
                    let width=left.available_width();
                    crate::dropdown::management_dropdown(left,location_label,width,locations.len()>1,|options|{
                        for (id,name) in locations{
                            crate::dropdown::management_dropdown_option(options,&mut scope,id.clone(),name);
                        }
                    });
                    let old=bando_data_access::shipping_group_id_at(draft,shipping,&scope).to_owned();
                    let mut chosen=old.clone();
                    let caption=groups.iter().find(|g|field(g,"id")==chosen)
                        .map(|g|field(g,"name")).unwrap_or("미지정");
                    let right=&mut cols[1];
                    let width=right.available_width();
                    crate::dropdown::management_dropdown(right,caption,width,editable&&!scope.is_empty(),|options|{
                        crate::dropdown::management_dropdown_option(options,&mut chosen,String::new(),"미지정");
                        for group in groups.iter().filter(|g|bando_data_access::shipping_group_origin(g)==scope){
                            crate::dropdown::management_dropdown_option(options,&mut chosen,field(group,"id").to_owned(),field(group,"name"));
                        }
                    });
                    if old!=chosen {
                        bando_data_access::set_shipping_group_at(draft,&scope,&chosen)
                            .expect("product editor owns a product draft and selected dispatch id");
                    }
                });
                line.ctx().data_mut(|memory|memory.insert_temp(selector_id,scope));
            });
        });
    }
    fn detail_information_column(
        ui:&mut Ui,draft:&mut Value,prices:&mut HashMap<String,String>,
        brands:&[Value],categories:&[(String,String)],
        category_nodes:&[category_dropdown::CategoryNode],catalog_groups:&[(String,String)],channels:&[Value],tiers:&[(&str,String)],editable:bool,busy:bool
    ){
        let preferred=Self::detail_form_label_width(ui.ctx(),tiers);
        crate::popup::measured_form_grid(ui,preferred,120.0,|ui|{
            // The shared divider owns its full 12pt on each side; group scopes
            // own only their internal 8pt row gaps, not the structural gap.
            crate::popup::modal_master_controlled_spacing(ui);
            ui.scope(|group|{
                crate::popup::modal_form_row_spacing(group);
                Self::detail_overview_column(group,draft,brands,categories,category_nodes,catalog_groups,editable,busy);
            });
            crate::ui_primitives::section_divider(ui);
            ui.scope(|group|{
                crate::popup::modal_form_row_spacing(group);
                Self::detail_price_column(group,draft,prices,channels,tiers,editable,busy);
            });
        });
    }
    pub fn show_detail(&mut self,ctx:&Context,work_area:egui::Rect){
        if self.result.required(){return;}
        if self.tab==0 && self.excel.has_modal(){
            self.excel.show_review(
                ctx,work_area,Arc::clone(&self.gateway),
                self.gateway.product_write_enabled()&&!self.writing.is_some()
            );
            return;
        }
        if self.tab==4 {
            if let Some(catalog)=self.catalog.clone(){
                let editable=self.gateway.product_write_enabled()
                    && catalog["revision"].as_u64().is_some();
                if let Some(request)=self.brands.show_dialogs(
                    ctx,work_area,&catalog,editable,self.writing.is_some()
                ){
                    self.start_write(request.action,request.data,None,ctx.clone());
                }
            }
            return;
        }
        if self.tab==3 {
            if let Some(catalog)=self.catalog.clone(){
                let editable=self.gateway.product_write_enabled()
                    && catalog["revision"].as_u64().is_some();
                if let Some(request)=self.aliases.show_dialogs(
                    ctx,work_area,&catalog,editable,self.writing.is_some(),Arc::clone(&self.gateway)
                ){
                    self.start_write(request.action,request.data,None,ctx.clone());
                }
            }
            return;
        }
        if self.tab==2{
            if let Some(catalog)=self.catalog.clone(){
                self.model_groups.show_dialogs(ctx,work_area,&catalog,Arc::clone(&self.gateway));
            }
            return;
        }
        if self.tab==1 && self.selected.is_none() {
            if let Some(catalog)=self.catalog.clone(){
                let can_edit=self.gateway.product_write_enabled()
                    && catalog["revision"].as_u64().is_some();
                if let Some(request)=self.category_manager.show_overlays(
                    ctx,work_area,&catalog,can_edit,self.writing.is_some()
                ){
                    self.start_write(request.action,request.data,None,ctx.clone());
                }
            }
            return;
        }
        let Some(mut draft)=self.selected.clone()else{return};
        let original=self.original_selected.clone().unwrap_or_else(||draft.clone());
        let editable=self.gateway.product_write_enabled()
            && self.catalog.as_ref().is_some_and(|v|v["revision"].as_u64().is_some());
        let busy=self.writing.is_some();
        let is_new=field(&draft,"id").is_empty();
        let categories=self.catalog.as_ref().map(category_choices).unwrap_or_default();
        let category_nodes=self.catalog.as_ref()
            .map(category_dropdown::nodes_from_catalog).unwrap_or_default();
        let brands=self.catalog.as_ref().map(|state|
            rows(&state["brands"]).to_vec()).unwrap_or_default();
        let groups=self.catalog.as_ref().map(|state|
            rows(&state["shipping"]["groups"]).iter()
                .filter(|g|g.get("deletedAt").is_none_or(Value::is_null))
                .cloned().collect::<Vec<_>>()).unwrap_or_default();
        let shipping=json!({"groups":groups.clone()});
        let origin_settings=self.catalog.as_ref().map(|v|&v["settings"]).unwrap_or(&Value::Null);
        let catalog_groups=bando_data_access::catalog_groups(self.catalog.as_ref().unwrap_or(&Value::Null));
        let channels=rows(&origin_settings["salesChannels"]).to_vec();
        let tiers=product_tiers(origin_settings);
        let tier_settings=json!({"priceTiers":origin_settings["priceTiers"]});
        let origin_options=crate::freight_manager::freight_dispatch_locations(self.catalog.as_ref().unwrap_or(&Value::Null));
        let mut prices=self.detail_prices.clone();
        let mut request_close=false;
        let mut request_save=false;
        let mut request_archive=false;
        let mut photo_error=None;
        let modal_width=Self::detail_modal_width(work_area.width());
        let body_height=crate::popup::modal_editor_body_max_height(work_area.height());
        let shell_height=body_height+theme::MODAL_HEADER_HEIGHT+theme::MODAL_MASTER_WORKSPACE_GAP
            +crate::popup::modal_workspace_footer_reserve();
        crate::popup::modal_backdrop(ctx,"egui-product-detail-backdrop",false);
        crate::popup::modal_window(ctx,
            if is_new {"상품 등록"} else {"상품 상세 관리"},
            "egui-product-detail",work_area
        ).fixed_size(Vec2::new(modal_width,shell_height))
            .show(ctx,|modal|{
                let dialog_title=if is_new{"상품 등록"}else{"상품 상세 관리"};
                // One shared owner allocates the true header, scrolling
                // body, and footer. Every boundary can now be measured.
                let (closed,_,geometry)=crate::popup::modal_editor_workspace(
                    modal,dialog_title,"취소",!busy,|workspace|{
                        workspace.fixed_body(body_height,|body|{
                        let mut measured=crate::popup::ModalEditorBodyGeometry::default();
                        let content_width=body.available_width().max(1.0);
                        if let Some((overview_width,image_width))=
                            Self::detail_columns(content_width)
                        {
                            // Same-frame content measurement is owned by the shared card module.
                            // Render each interactive column exactly once; no cached height.
                            measured.cards=crate::popup::modal_parallel_sections(
                                body,&[("상품 이미지",image_width),("상품 개요",overview_width)],
                                crate::card::CardHeightPolicy::FitContent,
                                |index,content|{
                                    if index==0{
                                        self.detail_image_column(
                                            content,&mut draft,editable,busy,&mut photo_error
                                        );
                                    }else{
                                        Self::detail_information_column(
                                            content,&mut draft,&mut prices,&brands,&categories,
                                            &category_nodes,&catalog_groups,&channels,&tiers,editable,busy
                                        );
                                    }
                                }
                            );
                        }else{
                            body.vertical(|stack|{
                                let section=crate::popup::modal_section_measured(
                                    stack,"상품 이미지",|photos|{
                                        self.detail_image_column(
                                            photos,&mut draft,editable,busy,&mut photo_error
                                        );
                                    }
                                );
                                measured.cards.push(section.response.rect);
                                stack.add_space(theme::SPACE_12);
                                let section=crate::popup::modal_section_measured(
                                    stack,"상품 개요",|fields|{
                                        Self::detail_information_column(
                                            fields,&mut draft,&mut prices,&brands,&categories,
                                            &category_nodes,&catalog_groups,&channels,&tiers,editable,busy
                                        );
                                    }
                                );
                                measured.cards.push(section.response.rect);
                            });
                        }
                        body.add_space(theme::SPACE_12);
                        let dispatch_section=crate::popup::modal_section_measured(body,"출고지와 배송 그룹",|section|{
                            Self::detail_dispatch_settings(section,&mut draft,&shipping,&groups,&origin_options,editable&&!busy);
                        });
                        measured.lower_section=Some(dispatch_section.response.rect);
                        // Preserve the divider's gap above the advanced header.
                        measured.divider=Some(
                            crate::ui_primitives::section_divider(body)
                        );
                        let advanced=crate::button::collapsing_header(
                            "고급 정보"
                        )
                            .id_salt("product-detail-advanced")
                            .default_open(false)
                            .show(body,|advanced|{
                                crate::popup::modal_form_row_spacing(advanced);
                                let preferred=Self::detail_form_label_width(advanced.ctx(),&tiers);
                                crate::popup::measured_form_grid(advanced,preferred,120.0,|advanced|{
                                if let Some(variant)=draft["variants"].as_array_mut()
                                    .and_then(|variants|variants.first_mut()){
                                    Self::detail_wide_text(
                                        advanced,variant,"url","홈페이지 상품 연결",editable&&!busy
                                    );
                                }
                                });
                                if !is_new {
                                    let history=rows(&draft["priceHistory"]);
                                    crate::ui_primitives::section_title(advanced,
                                        &format!("가격 변경 이력 {}건",history.len())
                                    );
                                    if history.is_empty(){
                                        crate::ui_primitives::management_body_state_inline(advanced,"가격 변경 이력이 없습니다.");
                                    }else{
                                        let entries=history.iter().rev()
                                            .map(|entry|price_history_row(entry,&tier_settings)).collect::<Vec<_>>();
                                        let height=entries.len().min(5) as f32*
                                            theme::MANAGEMENT_COMPACT_ROW_HEIGHT;
                                        crate::table::management_readonly_table(
                                            advanced,"product-price-history",
                                            &["변경일시","항목","이전값","변경값","수정 경로"],
                                            &entries,height,&[2,3],Self::detail_history_widths
                                        );
                                    }
                                }
                            });
                        measured.advanced_header=Some(advanced.header_response.rect);
                        ((),measured)
                        });
                        workspace.footer(
                    |left|{
                        if !is_new && crate::button::action(
                            left,"상품 삭제",theme::ButtonRole::Danger,
                            editable&&!busy
                        ).clicked(){
                            request_archive=true;
                        }
                    },
                    |right|{
                        let price_changed=prices.iter().any(|(tier,raw)|{
                            let before=original["variants"].as_array()
                                .and_then(|v|v.first())
                                .and_then(|v|v.get(tier))
                                .and_then(Value::as_i64)
                                .map(|n|n.to_string()).unwrap_or_default();
                            raw.trim().replace(',', "")!=before
                        });
                        let label=if is_new {"상품 등록"} else {"변경사항 저장"};
                        if crate::button::action(right,label,
                            theme::ButtonRole::Primary,
                            editable&&!busy&&
                                (is_new || draft!=original || price_changed)
                        ).clicked(){request_save=true;}
                    }
                );
                    }
                );
                request_close=closed;
                #[cfg(test)]
                modal.ctx().data_mut(|data|data.insert_temp(
                    egui::Id::new("test-product-detail-geometry"),geometry.clone()
                ));
                // Capture actual egui allocation geometry each frame.
                // The common audit is also exercised with a headless Context.
                #[cfg(debug_assertions)]
                {
                    let mismatches=geometry.invalid_gaps(
                        1.0/modal.ctx().pixels_per_point().max(1.0)
                    );
                    if !mismatches.is_empty(){
                        // Store the latest diagnostic in egui temporary data
                        // instead of spamming a production log every frame.
                        modal.ctx().data_mut(|data|{
                            data.insert_temp(
                                egui::Id::new("product-detail-modal-layout-audit"),
                                mismatches.iter().map(|(label,actual)|
                                    format!("{label}: {actual:.1}pt")).collect::<Vec<_>>()
                            );
                        });
                    }
                }
                #[cfg(not(debug_assertions))]
                let _=geometry;
            });
        self.selected=Some(draft.clone());
        self.detail_prices=prices;
        if let Some(error)=photo_error{self.error=Some(error);}
        if request_save{
            match Self::product_price_candidate(&draft,&self.detail_prices){
                Ok(candidate)=>self.start_write(
                    "upsert_product",json!({"product":candidate}),None,ctx.clone()
                ),
                Err(message)=>self.error=Some(message),
            }
        }
        if request_archive {self.confirm_archive=true;}
        if request_close {
            let candidate=Self::product_price_candidate(&draft,&self.detail_prices).ok();
            if candidate.as_ref().is_some_and(|changed|changed!=&original){
                self.confirm_discard=true;
            }else{
                self.close_detail();
            }
        }
        if self.confirm_archive{
            crate::popup::modal_backdrop(ctx,"egui-product-archive-nested",true);
            let decision=crate::popup::show_delete_confirmation(
                ctx,work_area,"egui-product-archive-confirm","상품 삭제","상품 삭제",
                !busy,editable&&!busy,crate::popup::DeleteBody::Plain,|dialog|{
                    dialog.label(typography::body(
                        "등록된 상품을 삭제하시겠습니까?\n\n삭제 후에도 기존 주문내역과 가격 기록은 보존됩니다."
                    ));
                }
            );
            let cancel=decision==crate::popup::ConfirmDecision::Cancel;
            let archive=decision==crate::popup::ConfirmDecision::Confirm;
            if cancel{self.confirm_archive=false;}
            else if archive{
                self.confirm_archive=false;
                self.start_write("archive_product",
                    json!({"productId":field(&draft,"id")}),None,ctx.clone()
                );
            }
        }else if self.confirm_discard {
            crate::popup::modal_backdrop(ctx,"egui-product-discard-nested",true);
            match crate::popup::show_discard_confirmation(
                ctx,work_area,"egui-product-discard-confirm","저장하지 않은 상품",
                "상품 수정사항을 저장하지 않고 닫을까요?","취소","저장 안 함",!busy
            ){
                crate::popup::ChangeDecision::Cancel=>self.confirm_discard=false,
                crate::popup::ChangeDecision::Discard=>self.close_detail(),
                _=>{}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn category_product_drop_changes_only_category_and_checks_source_and_target(){
        let catalog=json!({"categories":[
            {"id":"from","name":"이전"},
            {"id":"to","name":"이동 대상"},
            {"id":"inactive","name":"비활성","active":false}
        ],"products":[
            {"id":"p1","name":"동명 상품","categories":["from"],"category":"이전",
                "variants":[{"id":"v1","wholesale":10000}]},
            {"id":"p2","name":"동명 상품","categories":["from"]},
            {"id":"p3","categories":["from"],"deletedAt":"2026-01-01"}
        ]});
        let change=|id:&str,source:&str,target:&str|
            ProductManager::category_move_candidate(&catalog,&crate::category_tree::ProductMove{
                id:id.into(),source:source.into(),target:target.into()
            });
        let original=change("p1","from","to").unwrap();
        assert_eq!(original,catalog["products"][0]);
        assert!(change("p1","from","from").is_none());
        assert!(change("p1","missing","to").is_none());
        assert!(change("p1","from","missing").is_none());
        assert!(change("p1","from","inactive").is_none());
        assert!(change("p3","from","to").is_none());
    }
    #[test]
    fn price_history_uses_korean_tier_and_won_without_internal_id(){
        let entry=json!({"at":"2026-11-26T01:00:00+09:00","field":"v1.semi",
            "before":null,"after":15000});
        let row=price_history_row(&entry,&Value::Null);
        assert_eq!(&row[1..4],["가격3","미등록","15,000원"]);
        assert!(row.iter().all(|value|!value.contains("v1")));
    }
    #[test]
    fn product_list_fetch_does_not_insert_transient_loading_strips(){
        let source=include_str!("product_manager.rs");
        let list=source.split("pub fn show_page(").nth(1).unwrap()
            .split("    fn product_price_candidate(").next().unwrap();
        assert!(!list.contains("상품 가격표 조회 중"));
        assert!(!list.contains("상품 변경 저장 중"));
        assert!(!list.contains("if self.result.pending(){\n                theme::management_list_strip_frame()"));
        assert!(list.contains("crate::table::Header::Sticky("));
        assert!(!list.contains(concat!("self.", "adding")));
        assert!(!list.contains(concat!("직접", " 등록")));
        assert!(!list.contains("components::management_list_table_header("));
        assert!(list.contains("const ADD_CAPTION:&str=\"상품 추가\";"));
        let add=list.split("crate::button::action(actions,ADD_CAPTION").nth(1).unwrap()
            .split("if crate::button::action(actions,").next().unwrap();
        assert!(add.contains("can_edit&&!saving&&!self.has_pending_prices()"));
        assert!(add.contains("begin_new=true;"));
        let registration=list.split_whitespace().collect::<String>();
        assert!(registration.contains("}elseifbegin_new{self.new_product();"));
        assert!(list.contains("self.excel.show_menu("));
        assert!(!list.contains("self.excel.show_panel("));
        assert!(!list.contains("self.excel.open()"));
        assert!(!list.contains("let empty_reserve=if self.products.is_empty(){"));
        assert!(list.contains("crate::status_notice::management_body_state_overlay("));
        assert!(list.contains("let scroll_max_height=crate::scrollbar::management_single_list_scroll_height("));
    }
    #[test]
    fn product_summary_distinguishes_unloaded_catalog_from_real_zero_counts(){
        let empty=json!({
            "products":[],
            "settings":{"colorGuidanceGroups":{}},
            "aliases":[],
            "brands":[]
        });
        assert_eq!(product_summary_counts(None),None);
        assert_eq!(product_summary_counts(Some(&empty)),Some([0,0,0,0]));
        let source=include_str!("product_manager.rs");
        let rendered=source.split("pub fn show_page(").nth(1).unwrap()
            .split("let can_edit=").next().unwrap();
        assert!(rendered.contains("product_summary_counts(self.catalog.as_ref())"));
        assert!(rendered.contains(
            "crate::card::management_summary_card_with_state(strip,label,\"—\",theme::TextState::Pending)"
        ));
        assert!(!rendered.contains("unwrap_or((0,0,0,0))"));
    }
    #[test]
    fn registered_product_summary_matches_unfiltered_native_management_ids(){
        let catalog=json!({"products":[
            {"id":"live","name":"Live","active":true},
            {"id":"inactive","name":"Inactive","active":false},
            {"id":"deleted1","name":"Old 1","deletedAt":"2026-11-01"},
            {"id":"deleted2","name":"Old 2","deletedAt":"2026-11-02"},
            {"id":"superseded","supersededBy":"live"},
            {"id":"demo","catalog":"DEMO"},
            {"id":"demo-option","variants":[{"source":"DEMO"}]}
        ]});
        let ids=crate::catalog_query_bridge::management_products(&json!({"state":&catalog})).unwrap();
        assert_eq!(ids,json!(["live","inactive"]));
        assert_eq!(product_summary_counts(Some(&catalog)).unwrap()[0],2);
        // Search narrows the displayed rows, never the total registered count.
        let search=crate::catalog_query_bridge::management_products(&json!({
            "state":&catalog,"query":"Inactive"
        })).unwrap();
        assert_eq!(search,json!(["inactive"]));
        assert_eq!(product_summary_counts(Some(&catalog)).unwrap()[0],2);
        assert_eq!(catalog["products"].as_array().unwrap().len(),7);
    }
    #[test]
    fn product_detail_uses_current_content_height_policy(){
        let source=include_str!("product_manager.rs");
        let composition=source.split("    pub fn show_detail(").nth(1).unwrap()
            .split("        self.selected=Some(draft.clone());").next().unwrap();
        assert!(composition.contains("crate::popup::modal_parallel_sections("));
        assert!(composition.contains("CardHeightPolicy::FitContent"));
        assert!(!composition.contains("CardHeightPolicy::MatchTallest"));
        assert!(!composition.contains("product-detail-paired-height"));
        assert!(!composition.contains("set_min_height("));
        assert_eq!(theme::PRODUCT_DETAIL_IMAGE_SIZE,320.0);
    }
    #[test]
    fn product_detail_modal_uses_one_shared_gap_and_exact_divider_spacing(){
        let source=include_str!("product_manager.rs");
        let composition=source.split("    pub fn show_detail(").nth(1).unwrap()
            .split("        self.selected=Some(draft.clone());").next().unwrap();
        assert!(!composition.contains("modal_header_with_workspace_gap("));
        assert!(composition.contains("crate::popup::modal_editor_workspace("));
        assert!(composition.contains("workspace.fixed_body("));
        assert!(composition.contains("workspace.footer("));
        assert!(composition.contains("ModalEditorBodyGeometry::default()"));
        assert!(composition.contains("section_divider(body)"));
        assert!(composition.contains("crate::popup::modal_parallel_sections("));
        assert!(!composition.contains("top.add_space(theme::SPACE_12)"));
        assert!(!composition.contains("modal.add_space(theme::SPACE_12)"));
        assert!(!composition.contains("crate::ui_primitives::soft_divider(body)"));
        assert_eq!(theme::MODAL_MASTER_WORKSPACE_GAP,12.0);
        assert_eq!(theme::MODAL_SECTION_PADDING,12.0);
        assert_eq!(theme::MODAL_SECTION_HEADER_RULE_GAP,12.0);
    }
    #[test]
    fn product_detail_narrow_media_and_history_fit_available_width(){
        assert_eq!(ProductManager::detail_image_size(400.0),320.0);
        assert_eq!(ProductManager::detail_image_size(240.0),240.0);
        for width in [260.0,400.0,520.0,800.0]{
            let columns=ProductManager::detail_history_widths(width);
            assert_eq!(columns.len(),5);
            assert!(columns.iter().all(|value|*value>0.0));
            assert!((columns.iter().sum::<f32>()+4.0*theme::SPACE_8-width).abs()<0.01);
        }
    }
    #[test]
    fn product_detail_modal_width_uses_compact_master_and_safe_frame(){
        assert_eq!(theme::PRODUCT_DETAIL_MODAL_WIDTH,880.0);
        assert_eq!(ProductManager::detail_modal_width(1760.0),880.0);
        let frame=2.0*(theme::MODAL_PANEL_PADDING_X+theme::FRAME_STROKE_WIDTH);
        let gutters=2.0*theme::MODAL_VIEWPORT_GUTTER;
        let width=ProductManager::detail_modal_width(800.0);
        assert!(width+frame+gutters<=800.0);
        assert_eq!(ProductManager::detail_modal_width(10.0),1.0);
        let body=880.0-2.0*theme::MODAL_MASTER_CONTENT_INSET;
        assert!(ProductManager::detail_columns(body).is_some());
    }
    #[test]
    fn product_detail_reacts_to_actual_kakao_safe_modal_width(){
        // The breakpoint follows the approved shared section padding and gap.
        let inset=2.0*(theme::MODAL_SECTION_PADDING+
            theme::FRAME_STROKE_WIDTH);
        let gap=theme::MODAL_MASTER_WORKSPACE_GAP;
        let minimum=theme::PRODUCT_DETAIL_IMAGE_SIZE+inset+gap+310.0;
        for width in [420.0,650.0,minimum-1.0]{
            assert!(ProductManager::detail_columns(width).is_none());
        }
        for width in [minimum,minimum+1.0,893.0,946.0,1100.0]{
            let (overview,image)=ProductManager::detail_columns(width).unwrap();
            assert_eq!(image,theme::PRODUCT_DETAIL_IMAGE_SIZE+inset);
            assert!(overview>=310.0);
            assert!((overview+image+gap-width).abs()<0.01,
                "boxed columns do not fit {width}pt");
        }
    }
    #[test]
    fn product_detail_visual_order_is_image_overview_price_in_both_layouts(){
        let source=include_str!("product_manager.rs");
        let composition=source.split("    pub fn show_detail(").nth(1).unwrap()
            .split("        self.selected=Some(draft.clone());").next().unwrap();
        let horizontal=composition.split("measured.cards=crate::popup::modal_parallel_sections(").nth(1).unwrap()
            .split("\n                        }else{").next().unwrap();
        let stacked=composition.split("body.vertical(|stack|{").nth(1).unwrap()
            .split("                        // A single shared structural separator").next().unwrap();
        for section in [horizontal,stacked]{
            let image=section.find("\"상품 이미지\"").unwrap();
            let overview=section.find("\"상품 개요\"").unwrap();
            assert!(image<overview);
            assert!(section.contains("Self::detail_information_column("));
            assert!(!section.contains("\"판매 / 가격\""));
        }
        assert_eq!(theme::PRODUCT_DETAIL_IMAGE_SIZE,320.0);
        assert!(horizontal.contains("CardHeightPolicy::FitContent"));
    }
    #[test]
    fn brand_selector_supports_korean_names_and_registered_aliases(){
        let brands=vec![json!({
            "id":"brand-1","name":"K&M","korean":"케이앤엠",
            "aliases":["독일브랜드","K and M"]
        })];
        let options=brand_search_choices(&brands,"전체 브랜드",true);
        assert_eq!(options.len(),3);
        assert_eq!(options[0].value,"");
        assert_eq!(options[0].label,"전체 브랜드");
        assert_eq!(options[1].value,crate::catalog_query_bridge::UNASSIGNED_BRAND_FILTER);
        assert_eq!(options[1].label,"브랜드 미지정");
        assert_eq!(options[2].value,"brand-1");
        assert_eq!(options[2].label,"K&M");
        for fragment in ["K&M","케이앤엠","독일브랜드","K and M"]{
            assert!(options[2].search_text.contains(fragment));
        }
        let detail=brand_search_choices(&brands,"브랜드 미지정",false);
        assert_eq!(detail.len(),2);
        assert_eq!(detail[0].value,"");
        assert_eq!(detail[0].label,"브랜드 미지정");
        assert_eq!(detail[1].value,"brand-1");
        let source=include_str!("product_manager.rs");
        let filter=source.split("let brand_choices=brand_search_choices(&brands").nth(1).unwrap()
            .split("let before_missing=").next().unwrap();
        assert!(filter.contains("management_searchable_dropdown("));
        let detail=source.split("let brand_choices=brand_search_choices(brands").nth(1).unwrap()
            .split("if brand_id!=before{").next().unwrap();
        assert!(detail.contains("management_searchable_dropdown("));
    }
    #[test]
    fn product_detail_cannot_reintroduce_stacked_fields_or_static_sales_label(){
        // Architecture gate: section/field composition must stay on the
        // approved shared components, not custom vertical label + TextEdit.
        let source=include_str!("product_manager.rs");
        let detail=source.split("    fn detail_columns(").nth(1).unwrap()
            .split("    pub fn show_detail(").next().unwrap();
        assert!(detail.contains("crate::popup::modal_labeled_row("));
        assert!(!detail.contains("ui.vertical(|row|"));
        assert!(!detail.contains("● 판매중"));
        assert!(detail.contains("crate::dropdown::management_status_dropdown("));
        for label in ["상품명","상품 옵션","카테고리","브랜드","판매 상태"]{
            assert!(detail.contains(label),"{label} missing from inline form");
        }
        let composition=source.split("    pub fn show_detail(").nth(1).unwrap()
            .split("        self.selected=Some(draft.clone());").next().unwrap();
        for heading in ["상품 개요","상품 이미지"]{
            assert!(composition.contains(&format!(
                "crate::popup::modal_section_measured("
            )) && composition.contains(heading));
        }
    }
    #[test]
    fn four_sales_states_restore_react_values_and_prevent_sold_out_mislabeling(){
        assert_eq!(SALE_STATES,["판매중","품절","판매준비중","판매중지"]);
        for (stored,expected) in [
            ("판매 표시","판매중"),
            ("SELLING","판매중"),
            ("등록 대기","판매준비중"),
            ("판매중","판매중"),
            ("품절","품절"),
            ("판매준비중","판매준비중"),
            ("판매중지","판매중지"),
        ]{
            let item=json!({"active":true,"saleStatus":stored});
            assert_eq!(displayed_sale_status(&item),expected, "{stored}");
        }
        assert_eq!(displayed_sale_status(&json!({"active":true})),"판매중");
        assert_eq!(displayed_sale_status(&json!({
            "active":false,"saleStatus":"품절"
        })),"판매중지");
        for state in SALE_STATES{
            let color=sale_status_color(state);
            assert_ne!(color,egui::Color32::TRANSPARENT);
        }
        assert_ne!(sale_status_color("품절"),sale_status_color("판매중"));
        assert_ne!(sale_status_color("판매준비중"),sale_status_color("판매중지"));
    }
    #[test]
    fn sales_status_colors_are_painted_in_trigger_options_and_table(){
        fn count_color(shape:&egui::Shape,label:&str,color:egui::Color32)->usize{
            match shape{
                egui::Shape::Text(text) if text.galley.text()==label
                    && text.galley.job.sections.iter().all(|section|section.format.color==color)=>1,
                egui::Shape::Vec(shapes)=>shapes.iter().map(|s|count_color(s,label,color)).sum(),
                _=>0,
            }
        }
        let ctx=crate::ui_test_support::test_context();
        for state in SALE_STATES{
            let color=sale_status_color(state);
            let mut selected=state.to_owned();
            let output=ctx.run(egui::RawInput{
                screen_rect:Some(Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(900.0,600.0))),
                ..Default::default()
            },|ctx|{
                egui::CentralPanel::default().show(ctx,|ui|{
                    crate::dropdown::management_status_dropdown(ui,state,220.0,true,color,|_|{});
                    crate::dropdown::management_status_dropdown_option(
                        ui,&mut selected,state.to_owned(),state,color);
                    let cell=ui.shared_allocate_exact_size(Vec2::new(220.0,42.0),Sense::hover()).0;
                    crate::table::management_status_cell(ui,cell,state,color,
                        egui::Align2::LEFT_CENTER,("status-test",state));
                });
            });
            let count:usize=output.shapes.iter().map(|s|count_color(&s.shape,state,color)).sum();
            assert_eq!(count,3,"{state}: trigger, option and table must paint the same ink");
        }
        let source=include_str!("product_manager.rs");
        let list=source.split("let status=displayed_sale_status(product);").nth(1).unwrap();
        assert!(list.contains("crate::table::management_status_cell("));
        assert!(list.contains("status,sale_status_color(status),egui::Align2::CENTER_CENTER"));
    }
    #[test]
    fn product_status_edit_persists_without_price_or_variant_loss(){
        for status in SALE_STATES {
            let mut item=json!({"id":"p1","active":false,"saleStatus":"판매 표시",
                "variants":[{"id":"v1","wholesale":500,"semi":700,"retail":1000}]
            });
            let original_variants=item["variants"].clone();
            set_sale_status(&mut item,status);
            assert_eq!(item["saleStatus"],json!(status));
            assert_eq!(item["active"],true);
            assert_eq!(item["variants"],original_variants);
            let inputs=HashMap::from([
                ("wholesale".to_owned(),"500".to_owned()),
                ("semi".to_owned(),"700".to_owned()),
                ("retail".to_owned(),"1,000".to_owned())
            ]);
            let candidate=ProductManager::product_price_candidate(&item,&inputs)
                .expect("valid product candidate");
            assert_eq!(candidate["saleStatus"],json!(status));
            assert_eq!(candidate["variants"],original_variants);
        }
    }
    #[test]
    fn product_active_flag_is_preserved_in_existing_catalog_write(){
        let original=json!({"id":"p1","active":false,"variants":[{
            "id":"v1","wholesale":1000,"semi":1200,"retail":1500
        }]});
        let mut prices=HashMap::new();
        prices.insert("wholesale".into(),"1,000".into());
        prices.insert("semi".into(),"1,200".into());
        prices.insert("retail".into(),"1,500".into());
        let candidate=ProductManager::product_price_candidate(&original,&prices)
            .expect("valid prices");
        assert_eq!(candidate["active"],json!(false));
    }
    #[test]
    fn price_draft_uses_react_price_cell_zero_as_unregistered(){
        let empty=PriceDraft{original:None,input:"0".into()};
        assert!(!empty.dirty());
        assert_eq!(empty.parse().unwrap(),None);
        let recorded=PriceDraft{original:Some(4500),input:"0".into()};
        assert!(recorded.dirty());
        assert_eq!(recorded.parse().unwrap(),None);
        assert_eq!(parse_product_price("0","가격",false).unwrap(),Some(0));
        let historical_zero=PriceDraft{original:Some(0),input:"0".into()};
        assert!(!historical_zero.dirty());
        assert_eq!(historical_zero.parse().unwrap(),None);
        assert_eq!(parse_product_price("4,500","금액",true).unwrap(),Some(4500));
        assert!(parse_product_price("-1","가격",false).is_err());
        assert!(parse_product_price("9007199254740992","가격",false).is_err());
    }
    #[test]
    fn clean_price_drafts_restore_react_display_value_after_blur(){
        let mut empty_zero=PriceDraft{original:None,input:"0".into()};
        assert!(!empty_zero.dirty());
        empty_zero.normalize_if_unchanged();
        assert_eq!(empty_zero.input,"");
        let mut same_amount=PriceDraft{original:Some(15000),input:"015000".into()};
        assert!(!same_amount.dirty());
        same_amount.normalize_if_unchanged();
        assert_eq!(same_amount.input,"15000");
        let mut historical_zero=PriceDraft{original:Some(0),input:"0".into()};
        historical_zero.normalize_if_unchanged();
        assert_eq!(historical_zero.input,"0");
        let mut cancelled=PriceDraft{original:Some(15000),input:"19000".into()};
        cancelled.reset_to_original();
        assert_eq!(cancelled.input,"15000");
    }
    #[test]
    fn committed_price_draft_advances_before_stale_query_rows_repaint(){
        let mut draft=PriceDraft{original:None,input:"15,000".into()};
        assert!(draft.dirty());
        draft.mark_saved(Some(15000));
        assert!(!draft.dirty());
        assert_eq!(draft.original,Some(15000));
        assert_eq!(draft.parse().unwrap(),Some(15000));
        // Explicitly clearing a previously registered price is a committed
        // null, not a new unsaved blank draft.
        draft.input.clear();
        assert!(draft.dirty());
        draft.mark_saved(None);
        assert!(!draft.dirty());
        assert_eq!(draft.parse().unwrap(),None);
    }
    #[test]
    fn price_write_updates_visible_rows_before_async_catalog_refresh(){
        let mut products=vec![json!({
            "id":"p1","variants":[
                {"id":"v1","wholesale":null,"semi":19000,"retail":26000}
            ]
        })];
        let update=PriceUpdate::from_payload(&json!({
            "productId":"p1","variantId":"v1","tier":"wholesale",
            "price":15000,"expected":null
        })).expect("price update payload");
        assert!(update.apply_to_products(&mut products));
        assert_eq!(products[0]["variants"][0]["wholesale"],json!(15000));
        let clear=PriceUpdate::from_payload(&json!({
            "productId":"p1","variantId":"v1","tier":"semi",
            "price":null,"expected":19000
        })).expect("explicit null price payload");
        assert!(clear.apply_to_products(&mut products));
        assert_eq!(products[0]["variants"][0]["semi"],Value::Null);
        assert_eq!(products[0]["variants"][0]["retail"],json!(26000));
    }
    // A controlled, in-memory transport for the real product manager.
    // No LocalGateway, files, SQLite, or operational credentials.
    struct PriceTestRequest{
        revision:u64,
        action:String,
        data:Value,
        reply:mpsc::Sender<Result<Value,String>>,
    }
    struct PriceTestGateway{
        requests:mpsc::Sender<PriceTestRequest>,
    }
    fn price_test_catalog(revision:u64,wholesale:Option<i64>,semi:Option<i64>)->Value{
        json!({
            "revision":revision,"products":[{"id":"p1","name":"Synthetic",
                "variants":[{"id":"v1","wholesale":wholesale,"semi":semi,"retail":26000}]}],
            "aliases":[],"brands":[],"categories":[],"settings":{"colorGuidanceGroups":{}}
        })
    }
    impl BandoGateway for PriceTestGateway{
        fn load_catalog(&self)->Result<Value,String>{
            Ok(price_test_catalog(1,None,Some(19000)))
        }
        fn load_working_source(&self)->Result<crate::preview_store::WorkingSource,String>{
            Err("working source not allowed in price test".into())
        }
        fn save_working_source(&self,_:&crate::preview_store::WorkingSource)->Result<u64,String>{
            Err("working source not allowed in price test".into())
        }
        fn execute(&self,operation:crate::gateway::ReadOperation,_:Value)->Result<Value,String>{
            match operation{
                crate::gateway::ReadOperation::ManagementProducts=>Ok(json!(["p1"])),
                _=>Err(format!("unexpected price-test read: {operation:?}"))
            }
        }
        fn product_write_enabled(&self)->bool{true}
        fn mutate_product(&self,revision:u64,action:&str,data:Value)->Result<Value,String>{
            let (reply,receiver)=mpsc::channel();
            self.requests.send(PriceTestRequest{revision,action:action.into(),data,reply})
                .map_err(|_|"price-test request channel closed".to_owned())?;
            receiver.recv_timeout(Duration::from_secs(10))
                .map_err(|_|"price-test reply timed out".to_owned())?
        }
    }
    fn poll_price_until(manager:&mut ProductManager,ctx:&Context,
        condition:impl Fn(&ProductManager)->bool){
        let deadline=Instant::now()+Duration::from_secs(10);
        loop{
            manager.poll(ctx);
            if condition(manager){return;}
            assert!(Instant::now()<deadline,"product manager did not settle");
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    fn price_test_manager()->(ProductManager,Context,Receiver<PriceTestRequest>){
        let (requests,receiver)=mpsc::channel();
        let ctx=crate::ui_test_support::test_context();
        let mut manager=ProductManager::new(Arc::new(PriceTestGateway{requests}),ctx.clone());
        poll_price_until(&mut manager,&ctx,|m|m.catalog.is_some()&&!m.result.pending());
        assert_eq!(manager.products.len(),1);
        manager.price_mode=true;
        (manager,ctx,receiver)
    }
    fn submit_test_price(manager:&mut ProductManager,ctx:&Context,key:&str){
        let write=QueuedPriceWrite::from_draft(key,&manager.price_drafts[key]).unwrap();
        manager.start_write("set_price",write.data,Some(write.key),ctx.clone());
    }
    fn next_price_request(receiver:&Receiver<PriceTestRequest>)->PriceTestRequest{
        let request=receiver.recv_timeout(Duration::from_secs(10)).expect("price request");
        assert_eq!(request.action,"set_price");
        request
    }

    #[test]
    fn failed_price_write_keeps_dirty_draft_available_for_retry(){
        let (mut manager,ctx,requests)=price_test_manager();
        let wholesale="p1:v1:wholesale";
        let semi="p1:v1:semi";
        manager.price_drafts.insert(wholesale.into(),PriceDraft{original:None,input:"15,000".into()});
        manager.price_drafts.insert(semi.into(),PriceDraft{original:Some(19000),input:String::new()});
        submit_test_price(&mut manager,&ctx,wholesale);
        let first=next_price_request(&requests);
        assert_eq!(first.revision,1);
        assert_eq!(first.data["price"],15000);
        assert_eq!(first.data["expected"],Value::Null);
        submit_test_price(&mut manager,&ctx,semi);
        assert!(manager.price_cell_busy(semi));
        assert_eq!(manager.price_write_queue.len(),1);
        assert!(requests.try_recv().is_err(),"queued cell must not write concurrently");
        manager.price_mode_exit_requested=true;

        first.reply.send(Err("synthetic save failure".into())).unwrap();
        poll_price_until(&mut manager,&ctx,|m|m.writing.is_none());
        assert_eq!(manager.error.as_deref(),Some("synthetic save failure"));
        assert!(manager.price_write_queue.is_empty());
        assert!(manager.price_mode);
        assert!(!manager.price_mode_exit_requested);
        assert!(manager.blocks_navigation());
        assert!(manager.price_drafts[wholesale].dirty());
        assert_eq!(manager.price_drafts[wholesale].input,"15,000");
        assert_eq!(manager.price_drafts[wholesale].original,None);
        assert!(manager.price_drafts[semi].dirty());
        assert_eq!(manager.price_drafts[semi].input,"");
        assert_eq!(manager.price_drafts[semi].original,Some(19000));
        assert_eq!(manager.products[0]["variants"][0]["wholesale"],Value::Null);
        assert_eq!(manager.products[0]["variants"][0]["semi"],19000);
        assert!(requests.try_recv().is_err(),"failure must discard stale queued payloads");

        // Retry uses the current draft, not the stale queued payload.
        manager.price_drafts.get_mut(wholesale).unwrap().input="16,000".into();
        manager.price_drafts.get_mut(semi).unwrap().input="20,000".into();
        manager.queue_dirty_price_writes(ctx.clone()).unwrap();
        let mut w=None;
        let mut s=Some(19000);
        let mut seen=std::collections::HashSet::new();
        for revision in 1..=2{
            let request=next_price_request(&requests);
            assert_eq!(request.revision,revision);
            assert_eq!(request.data["productId"],"p1");
            assert_eq!(request.data["variantId"],"v1");
            let tier=request.data["tier"].as_str().unwrap().to_owned();
            assert!(seen.insert(tier.clone()),"retry must save each cell once");
            match tier.as_str(){
                "wholesale"=>{
                    assert_eq!(request.data["price"],16000);
                    assert_eq!(request.data["expected"],Value::Null);
                    w=Some(16000);
                }
                "semi"=>{
                    assert_eq!(request.data["price"],20000);
                    assert_eq!(request.data["expected"],19000);
                    s=Some(20000);
                }
                _=>panic!("unexpected retry tier {tier}")
            }
            request.reply.send(Ok(price_test_catalog(revision+1,w,s))).unwrap();
            poll_price_until(&mut manager,&ctx,|m|m.catalog.as_ref()
                .and_then(|c|c["revision"].as_u64())==Some(revision+1));
            assert!(manager.notice.is_none());
        }
        assert!(!manager.has_pending_prices());
        assert!(!manager.blocks_navigation());
        assert!(manager.price_mode);
        assert!(manager.error.is_none());
        assert_eq!(manager.products[0]["variants"][0]["wholesale"],16000);
        assert_eq!(manager.products[0]["variants"][0]["semi"],20000);
    }
    #[test]
    fn stale_catalog_queries_cannot_overwrite_newer_price_revisions(){
        assert!(accepts_catalog_revision(12,12));
        assert!(accepts_catalog_revision(12,13));
        assert!(!accepts_catalog_revision(13,12));
    }
    // Exercise the production page and actual egui TextEdit/navigation path,
    // not a copy of the editor's logic. The transport is fully synthetic.
    fn render_price_grid_frame(manager:&mut ProductManager,ctx:&Context,events:Vec<egui::Event>){
        let _=ctx.run(egui::RawInput{
            screen_rect:Some(Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(1760.0,1000.0))),
            events,..Default::default()
        },|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|manager.show_page(ui));
        });
    }
    fn rendered_price_editor_id(ctx:&Context,key:&str)->egui::Id{
        ctx.data(|data|data.get_temp::<egui::Id>(
            egui::Id::new(("product-price-grid-editor",key))
        )).expect("production price editor must have been rendered")
    }
    #[test]
    fn rendered_price_grid_commits_typed_amount_and_moves_to_adjacent_cell(){
        let (mut manager,ctx,requests)=price_test_manager();
        let wholesale="p1:v1:wholesale";
        render_price_grid_frame(&mut manager,&ctx,vec![]);
        manager.price_focus_target=Some(wholesale.into());
        render_price_grid_frame(&mut manager,&ctx,vec![]);
        let editor=rendered_price_editor_id(&ctx,wholesale);
        let next_editor=rendered_price_editor_id(&ctx,"p1:v1:retail");
        assert_ne!(editor,next_editor);
        assert!(ctx.memory(|m|m.has_focus(editor)));
        render_price_grid_frame(&mut manager,&ctx,vec![egui::Event::Text("15000".into())]);
        assert_eq!(manager.price_drafts[wholesale].parse().unwrap(),Some(15000));
        assert!(manager.price_drafts[wholesale].dirty());
        assert!(requests.try_recv().is_err(),"typing alone must not write");
        render_price_grid_frame(&mut manager,&ctx,vec![egui::Event::Key{
            key:egui::Key::ArrowRight,physical_key:None,pressed:true,repeat:false,
            modifiers:egui::Modifiers::NONE
        }]);
        let request=next_price_request(&requests);
        assert_eq!(request.revision,1);
        assert_eq!(request.data["productId"],"p1");
        assert_eq!(request.data["variantId"],"v1");
        assert_eq!(request.data["tier"],"wholesale");
        assert_eq!(request.data["price"],15000);
        assert_eq!(request.data["expected"],Value::Null);
        assert!(ctx.memory(|m|m.has_focus(next_editor)),
            "Right must focus the adjacent price cell, not move the old caret");
        render_price_grid_frame(&mut manager,&ctx,vec![]);
        assert!(manager.price_write_queue.is_empty());
        assert!(requests.try_recv().is_err(),"blur after navigation must not duplicate the write");
        request.reply.send(Ok(price_test_catalog(2,Some(15000),Some(19000)))).unwrap();
        poll_price_until(&mut manager,&ctx,|m|m.writing.is_none());
        assert_eq!(manager.products[0]["variants"][0]["wholesale"],15000);
        assert_eq!(manager.products[0]["variants"][0]["semi"],19000);
        assert!(!manager.price_drafts[wholesale].dirty());
        assert!(manager.notice.is_none());
        assert!(manager.error.is_none());
        assert!(!manager.has_modal());
    }

    fn collect_product_text(shape:&egui::Shape,out:&mut Vec<(String,Rect)>){
        match shape{
            egui::Shape::Text(text)=>out.push((
                text.galley.text().to_owned(),
                Rect::from_min_size(text.pos,text.galley.size())
            )),
            egui::Shape::Vec(shapes)=>for shape in shapes{
                collect_product_text(shape,out);
            },
            _=>{}
        }
    }
    fn product_page_text(manager:&mut ProductManager,ctx:&Context)->Vec<(String,Rect)>{
        let mut text=Vec::new();
        for _ in 0..3{
            let output=ctx.run(egui::RawInput{
                screen_rect:Some(Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(1760.0,1000.0))),
                ..Default::default()
            },|ctx|{
                egui::CentralPanel::default().show(ctx,|ui|manager.show_page(ui));
            });
            text.clear();
            for shape in &output.shapes{collect_product_text(&shape.shape,&mut text);}
        }
        text
    }
    #[test]
    fn rendered_product_kpis_show_unknown_until_catalog_arrives(){
        let (mut manager,ctx,_requests)=price_test_manager();
        manager.price_mode=false;
        manager.catalog=None;
        manager.products.clear();
        let pending=product_page_text(&mut manager,&ctx);
        manager.catalog=Some(json!({"revision":1,"products":[],"categories":[],
            "brands":[],"aliases":[],"settings":{"colorGuidanceGroups":{}}}));
        let empty=product_page_text(&mut manager,&ctx);
        for label in ["등록 상품","모델군","별칭","브랜드"]{
            let locate=|text:&[(String,Rect)],value:&str|{
                let caption=text.iter().filter(|(s,_)|s==label)
                    .map(|(_,rect)|*rect).find(|caption|{
                        text.iter().any(|(s,rect)|s==value
                            &&(rect.center().x-caption.center().x).abs()<=1.0
                            &&rect.bottom()<=caption.top()
                            &&caption.top()-rect.bottom()<60.0)
                    }).unwrap_or_else(||panic!("missing KPI {label} value {value}"));
                caption
            };
            let before=locate(&pending,"—");
            let after=locate(&empty,"0");
            assert!((before.center()-after.center()).length()<=1.0,
                "KPI {label} shifted between unloaded and empty");
        }
        assert!(!pending.iter().any(|(s,_)|s=="상품 가격표 조회 중"));
        assert!(!empty.iter().any(|(s,_)|s=="상품 변경 저장 중"));
    }
    #[test]
    fn rendered_detail_price_fields_match_half_width_sale_status(){
        let ctx=crate::ui_test_support::test_context();
        let work=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(900.0,600.0));
        let mut draft=json!({"active":true,"saleStatus":"판매중"});
        let mut prices=HashMap::new();
        let tiers=product_tiers(&Value::Null);
        for _ in 0..3{
            let mut expected=0.0;
            crate::ui_test_support::begin_component_geometry();
            let _=ctx.run(egui::RawInput{screen_rect:Some(work),..Default::default()},|ctx|{
                egui::CentralPanel::default().show(ctx,|ui|{
                    ui.scope(|group|{
                        group.set_width(400.0);
                        crate::popup::modal_form_row_spacing(group);
                        let preferred=ProductManager::detail_form_label_width(ctx,&tiers);
                        crate::popup::measured_form_grid(group,preferred,120.0,|group|{
                            expected=(group.available_width()-preferred-theme::MODAL_FORM_GRID_GAP)*0.5;
                            ProductManager::detail_price_column(group,&mut draft,&mut prices,&[],&tiers,true,false);
                        });
                    });
                });
            });
            let trace=crate::ui_test_support::finish_component_geometry(work);
            let dropdown=trace.iter().find(|sample|sample.role=="dropdown").unwrap().rect;
            let inputs=trace.iter().filter(|sample|sample.role=="input").collect::<Vec<_>>();
            assert_eq!(inputs.len(),3);
            assert!((dropdown.width()-expected).abs()<=1.0,"status width: {dropdown:?}");
            for input in inputs{
                assert!((input.rect.left()-dropdown.left()).abs()<=1.0);
                assert!((input.rect.right()-dropdown.right()).abs()<=1.0);
            }
        }
    }
    #[test]
    fn actual_product_detail_keeps_rects_during_dirty_state_changes(){
        use crate::ui_test_support::assert_popup_transition_geometry;
        let (mut manager,ctx,_requests)=price_test_manager();
        manager.price_mode=false;
        manager.begin_edit(manager.products[0].clone());
        let work=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(1760.0,1000.0));
        let original=manager.detail_prices.clone();
        assert_popup_transition_geometry(&ctx,work,3,|ctx,phase|{
            manager.detail_prices=original.clone();
            if phase==1{manager.detail_prices.insert("wholesale".into(),"15,000".into());}
            manager.show_detail(ctx,work);
        });
    }
    // The existing CI's actual product-detail test also checks the read path
    // from real native price saves, not a fabricated priceHistory payload.
    fn native_price_history_reaches_expanded_detail(){
        struct IsolatedDb(std::path::PathBuf);
        impl Drop for IsolatedDb{
            fn drop(&mut self){let _=std::fs::remove_file(&self.0);}
        }
        struct HistoryGateway(std::path::PathBuf);
        impl BandoGateway for HistoryGateway{
            fn load_catalog(&self)->Result<Value,String>{
                let conn=rusqlite::Connection::open(&self.0).map_err(|e|e.to_string())?;
                bando_data_access::read_v2_catalog_snapshot(&conn)
            }
            fn load_working_source(&self)->Result<crate::preview_store::WorkingSource,String>{
                Err("working source not used in product history test".into())
            }
            fn save_working_source(&self,_:&crate::preview_store::WorkingSource)->Result<u64,String>{
                Err("working source not used in product history test".into())
            }
            fn execute(&self,operation:crate::gateway::ReadOperation,payload:Value)->Result<Value,String>{
                match operation{
                    crate::gateway::ReadOperation::ManagementProducts=>
                        crate::catalog_query_bridge::management_products(&payload),
                    _=>Err(format!("unexpected history-test read: {operation:?}"))
                }
            }
            fn product_write_enabled(&self)->bool{true}
        }
        let db=IsolatedDb(std::env::temp_dir().join(format!("asterism-product-history-{}.sqlite",uuid::Uuid::new_v4())));
        let mut conn=rusqlite::Connection::open(&db.0).unwrap();
        conn.execute_batch(include_str!("test_workspace_schema.sql")).unwrap();
        let root=json!({"revision":1,"settings":{"accounts":[]},
            "aliases":[],"brands":[],"queue":[],"exports":[],
            "categories":[{"id":"a","name":"QA category","parentId":"catalog-root:BANDOSTAND"}]});
        let product=json!({"id":"p1","name":"QA History","code":"QA-H1","active":true,
            "catalog":"BANDOSTAND","origin":"FACTORY","categories":["a"],"category":"QA category",
            "defaultColor":"Black","createdAt":"2026-12-01","updatedAt":"2026-12-01","priceHistory":[]});
        let variant=json!({"id":"v1","color":"Black","source":"MANUAL","url":"",
            "wholesale":9000,"semi":10000,"retail":11000});
        conn.execute("INSERT INTO app_state VALUES(1,?1)",[root.to_string()]).unwrap();
        conn.execute("INSERT INTO core_products VALUES('p1',0,'QA-H1','QA History',?1)",[product.to_string()]).unwrap();
        conn.execute("INSERT INTO core_product_prices VALUES('p1','v1','Black',9000,10000,11000,?1)",[variant.to_string()]).unwrap();
        conn.execute("INSERT INTO product_index VALUES('p1','QA-H1','QA History',?1)",[product.to_string()]).unwrap();
        let mut count=0usize;
        for target in [0usize,1,5]{
            while count<target{
                let before=bando_data_access::read_v2_snapshot(&conn).unwrap();
                let previous=before["products"][0]["variants"][0]["wholesale"].clone();
                count+=1;
                let after=9000+count as i64*1000;
                bando_data_access::patch_product_v2(&mut conn,&json!({"expectedRevision":before["revision"],
                    "action":"set_price","data":{"productId":"p1","variantId":"v1","tier":"wholesale",
                        "price":after,"expected":previous}})).unwrap();
            }
            drop(conn);
            conn=rusqlite::Connection::open(&db.0).unwrap();
            let persisted=bando_data_access::read_v2_catalog_snapshot(&conn).unwrap();
            assert_eq!(persisted["products"][0]["priceHistory"].as_array().unwrap().len(),target);
            for width in [1920.0,800.0]{
                let ctx=crate::ui_test_support::test_context();
                let mut manager=ProductManager::new(Arc::new(HistoryGateway(db.0.clone())),ctx.clone());
                poll_price_until(&mut manager,&ctx,|m|m.catalog.is_some()&&!m.result.pending());
                assert_eq!(manager.products.len(),1);
                assert_eq!(manager.products[0]["priceHistory"],persisted["products"][0]["priceHistory"]);
                manager.begin_edit(manager.products[0].clone());
                let work=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(width,1080.0));
                let mut frame=|events:Vec<egui::Event>|{
                    let time=ctx.input(|i|i.time)+0.1;
                    ctx.run(egui::RawInput{screen_rect:Some(work),time:Some(time),events,focused:true,
                        ..Default::default()},|ctx|manager.show_detail(ctx,work))
                };
                let visible=|out:&egui::FullOutput,label:&str|crate::ui_test_support::painted_text_rects(out,label)
                    .into_iter().find(|(r,clip)|clip.contains(r.center())&&work.contains(r.center())).map(|(r,_)|r);
                let mut output=frame(vec![]);
                for _ in 0..5{output=frame(vec![]);}
                let scroll=||vec![egui::Event::PointerMoved(work.center()),egui::Event::MouseWheel{
                    unit:egui::MouseWheelUnit::Point,delta:egui::vec2(0.0,-900.0),modifiers:egui::Modifiers::NONE}];
                for _ in 0..4{
                    if visible(&output,"고급 정보").is_some(){break;}
                    output=frame(scroll());
                }
                let p=visible(&output,"고급 정보").expect("actual advanced-information header").center();
                frame(vec![egui::Event::PointerMoved(p)]);
                for pressed in [true,false]{frame(vec![egui::Event::PointerButton{
                    pos:p,button:egui::PointerButton::Primary,pressed,modifiers:egui::Modifiers::NONE}]);}
                for _ in 0..8{output=frame(vec![]);}
                let label=format!("가격 변경 이력 {}건",target);
                for _ in 0..4{
                    if visible(&output,&label).is_some(){break;}
                    output=frame(scroll());
                }
                assert!(visible(&output,&label).is_some(),"price history count {target}, width {width}");
                if target==0{
                    assert!(visible(&output,"가격 변경 이력이 없습니다.").is_some());
                }else{
                    // The table has to display every saved before/after value,
                    // not merely the editable latest amount or the entry count.
                    let shown=|out:&egui::FullOutput,label:&str|{
                        crate::ui_test_support::painted_text_rects(out,label).into_iter()
                            .any(|(r,clip)|clip.expand(1.0).contains_rect(r)&&work.expand(1.0).contains_rect(r))
                    };
                    let values=(0..=target).map(|i|crate::display_format::display_won(9000+i as i64*1000))
                        .collect::<Vec<_>>();
                    let headers=["이전값","변경값","수정 경로"];
                    assert!(headers.iter().all(|v|shown(&output,v)),"history table headings not visible");
                    let mut seen=std::collections::HashSet::new();
                    let latest=values.last().unwrap();
                    let point=visible(&output,latest).expect("first visible latest history price").center();
                    frame(vec![egui::Event::PointerMoved(point)]);
                    for delta in [-4.0,4.0]{
                        for _ in 0..100{
                            for label in &values{if shown(&output,label){seen.insert(label.clone());}}
                            if seen.len()==values.len(){break;}
                            output=frame(vec![egui::Event::MouseWheel{
                                unit:egui::MouseWheelUnit::Point,delta:egui::vec2(0.0,delta),modifiers:egui::Modifiers::NONE}]);
                            for label in &values{if shown(&output,label){seen.insert(label.clone());}}
                            output=frame(vec![]);
                        }
                        if seen.len()==values.len(){break;}
                    }
                    assert_eq!(seen.len(),values.len(),"history table values inaccessible at {width}pt, {target} entries: {seen:?}");
                }
                println!("PRODUCT_HISTORY_RENDER: width={width}, height=1080, saved_entries={target}, passed");
            }
        }
    }

    #[test]
    fn rendered_product_detail_measures_real_card_order_and_master_gaps(){
        let (mut manager,ctx,_requests)=price_test_manager();
        manager.price_mode=false;
        manager.begin_edit(manager.products[0].clone());
        let work=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(1760.0,1000.0));
        let mut text=Vec::new();
        let mut last_components=Vec::new();
        for frame in 0..6{
            crate::ui_test_support::begin_component_geometry();
            let output=ctx.run(egui::RawInput{screen_rect:Some(work),..Default::default()},
                |ctx|manager.show_detail(ctx,work));
            let components=crate::ui_test_support::finish_component_geometry(work);
            if frame==5{crate::ui_test_support::assert_component_roles(&components,&["popup","button","input"]);}
            last_components=components;
            text.clear();
            for shape in &output.shapes{collect_product_text(&shape.shape,&mut text);}
        }
        let geometry=ctx.data(|data|data.get_temp::<crate::popup::ModalEditorGeometry>(
            egui::Id::new("test-product-detail-geometry")
        )).expect("actual product detail geometry");
        let header=geometry.header.expect("actual modal header");
        assert!((header.width()-theme::PRODUCT_DETAIL_MODAL_WIDTH).abs()<=1.0,
            "product detail must use the compact modal width: {}",header.width());
        let cards=&geometry.content.cards;
        assert_eq!(cards.len(),2);
        for (card,label) in cards.iter().zip(["상품 이미지","상품 개요"]){
            assert!(text.iter().any(|(s,rect)|s==label&&card.contains(rect.center())),
                "heading {label} is not in its measured card");
        }
        assert!(cards.windows(2).all(|pair|pair[0].right()<pair[1].left()));
        assert!((cards[0].top()-cards[1].top()).abs()<=1.0,
            "card tops must align: {cards:?}");
        // Independent card heights: no sibling-imposed blank tail.
        for label in ["상품명","상품 옵션","카테고리","브랜드","판매 상태","도매","가격3","소매"]{
            assert!(text.iter().any(|(s,rect)|s==label&&cards[1].contains(rect.center())),
                "field {label} must stay inside the compact overview");
        }
        // Actual control bounds, independently for each card. Text ink
        // alone does not measure the height of a button or a price editor.
        for (index,role) in ["button","input"].into_iter().enumerate(){
            let card=cards[index];
            let last=last_components.iter().filter(|sample|
                sample.role==role&&card.contains(sample.rect.center())
            ).map(|sample|sample.rect.bottom()).fold(f32::NEG_INFINITY,f32::max);
            assert!(last.is_finite(),"missing {role} in card {index}");
            let tail=card.bottom()-last;
            let expected=theme::MODAL_SECTION_PADDING+theme::FRAME_STROKE_WIDTH;
            assert!((tail-expected).abs()<=2.0,
                "card {index} tail {tail}pt, expected {expected}pt; card {card:?}, last {last}");
        }
        assert!(geometry.header.is_some()&&geometry.footer.is_some());
        assert!(geometry.content.divider.is_some()&&geometry.content.advanced_header.is_some());
        let gaps=geometry.gaps();
        for name in ["header_to_card","card_gap_1","card_to_rule",
            "rule_to_advanced","body_to_footer"]{
            assert!(gaps.iter().any(|(label,_)|*label==name),"missing {name}: {gaps:?}");
        }
        assert!(geometry.invalid_gaps(1.0).is_empty(),"actual product modal: {gaps:?}");
        native_price_history_reaches_expanded_detail();
    }
    #[test]
    fn rendered_price_grid_escape_cancels_and_blur_saves_only_current_cell(){
        let (mut manager,ctx,requests)=price_test_manager();
        let key="p1:v1:semi";
        render_price_grid_frame(&mut manager,&ctx,vec![]);
        manager.price_focus_target=Some(key.into());
        render_price_grid_frame(&mut manager,&ctx,vec![]);
        let editor=rendered_price_editor_id(&ctx,key);
        // Allow the real editor to receive focus and select the old amount.
        render_price_grid_frame(&mut manager,&ctx,vec![]);
        render_price_grid_frame(&mut manager,&ctx,vec![egui::Event::Text("21000".into())]);
        assert_eq!(manager.price_drafts[key].parse().unwrap(),Some(21000));
        render_price_grid_frame(&mut manager,&ctx,vec![egui::Event::Key{
            key:egui::Key::Escape,physical_key:None,pressed:true,repeat:false,
            modifiers:egui::Modifiers::NONE
        }]);
        assert!(!manager.price_drafts[key].dirty());
        assert_eq!(manager.price_drafts[key].parse().unwrap(),Some(19000));
        assert!(!ctx.memory(|m|m.has_focus(editor)));
        assert!(requests.try_recv().is_err());
        assert!(manager.error.is_none());
        manager.price_focus_target=Some(key.into());
        render_price_grid_frame(&mut manager,&ctx,vec![]);
        render_price_grid_frame(&mut manager,&ctx,vec![]);
        render_price_grid_frame(&mut manager,&ctx,vec![egui::Event::Text("22000".into())]);
        assert_eq!(manager.price_drafts[key].parse().unwrap(),Some(22000));
        assert_eq!(manager.price_previous_focus,Some(editor));
        ctx.memory_mut(|m|m.surrender_focus(editor));
        render_price_grid_frame(&mut manager,&ctx,vec![]);
        let request=next_price_request(&requests);
        assert_eq!(request.data["tier"],"semi");
        assert_eq!(request.data["expected"],19000);
        assert_eq!(request.data["price"],22000);
        request.reply.send(Ok(price_test_catalog(2,None,Some(22000)))).unwrap();
        poll_price_until(&mut manager,&ctx,|m|m.writing.is_none());
        assert_eq!(manager.products[0]["variants"][0]["semi"],22000);
        assert_eq!(manager.products[0]["variants"][0]["retail"],26000);
        assert!(requests.try_recv().is_err());
        assert!(!manager.has_pending_prices());
        assert!(manager.notice.is_none());
    }

    #[test]
    fn rendered_price_grid_escape_does_not_cancel_unfocused_dirty_cell(){
        let (mut manager,ctx,requests)=price_test_manager();
        let focused="p1:v1:semi";
        let other="p1:v1:retail";
        render_price_grid_frame(&mut manager,&ctx,vec![]);
        manager.price_focus_target=Some(focused.into());
        render_price_grid_frame(&mut manager,&ctx,vec![]);
        render_price_grid_frame(&mut manager,&ctx,vec![]);
        render_price_grid_frame(&mut manager,&ctx,vec![egui::Event::Text("21000".into())]);
        assert_eq!(manager.price_drafts[focused].parse().unwrap(),Some(21000));
        // An unrelated pending draft (for example, a failed earlier write)
        // must not be reset or committed by Escape in the focused cell.
        manager.price_drafts.get_mut(other).unwrap().input="27000".into();
        render_price_grid_frame(&mut manager,&ctx,vec![egui::Event::Key{
            key:egui::Key::Escape,physical_key:None,pressed:true,repeat:false,
            modifiers:egui::Modifiers::NONE
        }]);
        assert_eq!(manager.price_drafts[focused].parse().unwrap(),Some(19000));
        assert!(!manager.price_drafts[focused].dirty());
        assert_eq!(manager.price_drafts[other].parse().unwrap(),Some(27000));
        assert!(manager.price_drafts[other].dirty());
        assert!(requests.try_recv().is_err());
        assert!(manager.price_write_queue.is_empty());
    }

    #[test]
    fn price_cell_commit_contract_is_excel_style_without_action_popup(){
        let source=include_str!("product_manager.rs");
        // The live editor delegates Enter/Tab/arrows to the shared
        // focus-scoped worksheet navigator; inspect the current production
        // path rather than the retired local key-extraction implementation.
        let production=source.split("mod tests {").next().unwrap_or(source);
        let editor=production.split("let navigation_key=cell_navigation::").nth(1).unwrap()
            .split("crate::table::worksheet_money_text(").next().unwrap_or("");
        assert!(editor.contains("consume_worksheet_navigation_before_editor("));
        assert!(editor.contains("remember_worksheet_editor("));
        let shared_navigation=include_str!("cell_navigation.rs");
        for key in ["Key::ArrowLeft","Key::ArrowRight","Key::ArrowUp",
            "Key::ArrowDown","Key::Tab","Key::Enter"] {
            assert!(shared_navigation.contains(key),"shared navigation missing {key}");
        }
        assert!(editor.contains("response.lost_focus()"));
        assert!(editor.contains("response.gained_focus()"));
        assert!(editor.contains("select_all_price_text("));
        assert!(editor.contains("crate::overlay::take_cell_escape("));
        assert!(editor.contains("entry.reset_to_original()"));
        let escape_branch=editor.split("if escape{").nth(1).unwrap()
            .split("}else if keyboard_commit").next().unwrap_or("");
        assert!(escape_branch.contains("response.surrender_focus()"));
        assert!(editor.contains("response.surrender_focus()"));
        assert!(editor.contains("response.request_focus()"));
        assert!(!editor.contains("Popup::"));
        assert!(!editor.contains("crate::button::action"));
        assert!(source.contains("self.price_write_queue.push_back("));
        assert!(source.contains("self.launch_next_price_write(ctx.clone())"));
    }
    #[test]
    fn focused_price_cell_selects_existing_amount_for_direct_replacement(){
        let ctx=Context::default();
        let mut value="15,000".to_owned();
        let mut id=None;
        let _=ctx.run(egui::RawInput::default(),|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                let response=ui.add(egui::TextEdit::singleline(&mut value));
                id=Some(response.id);
                select_all_price_text(ui,&response,&value);
            });
        });
        let state=egui::TextEdit::load_state(&ctx,id.unwrap()).unwrap();
        let range=state.cursor.char_range().unwrap();
        assert_eq!(range.primary.index,value.chars().count());
        assert_eq!(range.secondary.index,0);
    }
    #[test]
    fn spreadsheet_price_commits_do_not_show_per_cell_success_popup(){
        let (mut manager,ctx,requests)=price_test_manager();
        let wholesale="p1:v1:wholesale";
        let semi="p1:v1:semi";
        manager.price_drafts.insert(wholesale.into(),PriceDraft{original:None,input:"15000".into()});
        manager.price_drafts.insert(semi.into(),PriceDraft{original:Some(19000),input:String::new()});
        submit_test_price(&mut manager,&ctx,wholesale);
        let first=next_price_request(&requests);
        submit_test_price(&mut manager,&ctx,semi);
        manager.price_mode_exit_requested=true;
        manager.finish_price_mode_exit_if_ready();
        assert!(manager.price_mode,"do not leave price mode while writes are pending");
        first.reply.send(Ok(price_test_catalog(2,Some(15000),Some(19000)))).unwrap();
        poll_price_until(&mut manager,&ctx,|m|m.catalog.as_ref()
            .and_then(|c|c["revision"].as_u64())==Some(2));
        let second=next_price_request(&requests);
        assert_eq!(second.revision,2);
        assert_eq!(second.data["price"],Value::Null);
        assert_eq!(second.data["expected"],19000);
        assert!(manager.price_mode);
        assert!(manager.price_mode_exit_requested);
        assert!(manager.notice.is_none());
        assert!(!manager.has_modal());
        assert!(!manager.price_drafts[wholesale].dirty());
        assert!(manager.price_drafts[semi].dirty());
        second.reply.send(Ok(price_test_catalog(3,Some(15000),None))).unwrap();
        poll_price_until(&mut manager,&ctx,|m|m.writing.is_none());
        assert_eq!(manager.catalog.as_ref().unwrap()["revision"],3);
        assert!(manager.notice.is_none());
        assert!(manager.error.is_none());
        assert!(!manager.has_modal());
        assert!(!manager.price_mode);
        assert!(!manager.price_mode_exit_requested);
        assert!(!manager.blocks_navigation());
        assert!(manager.price_drafts.is_empty());
        assert_eq!(manager.products[0]["variants"][0]["wholesale"],15000);
        assert_eq!(manager.products[0]["variants"][0]["semi"],Value::Null);
    }
    #[test]
    fn spreadsheet_navigation_keys_match_enter_tab_and_arrow_semantics(){
        use egui::{Event,Key,Modifiers};
        let read=|key,modifiers|{
            let mut ime=false;
            cell_navigation::worksheet_key_from_events(&[Event::Key{
                key,physical_key:None,pressed:true,repeat:false,modifiers
            }],&mut ime).map(|(_,_,navigation)|navigation)
        };
        assert_eq!(read(Key::Enter,Modifiers::NONE),Some(CellNavigationKey::EnterDown));
        assert_eq!(read(Key::Enter,Modifiers::SHIFT),Some(CellNavigationKey::EnterUp));
        assert_eq!(read(Key::Tab,Modifiers::NONE),Some(CellNavigationKey::Next));
        assert_eq!(read(Key::Tab,Modifiers::SHIFT),Some(CellNavigationKey::Previous));
        assert_eq!(read(Key::ArrowLeft,Modifiers::NONE),Some(CellNavigationKey::Left));
        assert_eq!(read(Key::ArrowRight,Modifiers::NONE),Some(CellNavigationKey::Right));
        assert_eq!(read(Key::ArrowUp,Modifiers::NONE),Some(CellNavigationKey::Up));
        assert_eq!(read(Key::ArrowDown,Modifiers::NONE),Some(CellNavigationKey::Down));
    }
    #[test]
    fn price_grid_keyboard_navigation_uses_explicit_rows_and_columns(){
        let order=vec![
            CellNavigationCell{id:"p1:w".into(),row:0,column:0,order:0,enabled:true},
            CellNavigationCell{id:"p1:s".into(),row:0,column:1,order:1,enabled:true},
            CellNavigationCell{id:"p1:r".into(),row:0,column:2,order:2,enabled:true},
            CellNavigationCell{id:"p2:w".into(),row:1,column:0,order:3,enabled:true},
            CellNavigationCell{id:"p2:s".into(),row:1,column:1,order:4,enabled:true},
            CellNavigationCell{id:"p2:r".into(),row:1,column:2,order:5,enabled:true},
        ];
        assert_eq!(cell_navigation::resolve_cell_navigation_target(&order,"p1:w",CellNavigationKey::Right).as_deref(),Some("p1:s"));
        assert_eq!(cell_navigation::resolve_cell_navigation_target(&order,"p1:r",CellNavigationKey::Left).as_deref(),Some("p1:s"));
        assert_eq!(cell_navigation::resolve_cell_navigation_target(&order,"p1:s",CellNavigationKey::Down).as_deref(),Some("p2:s"));
        assert_eq!(cell_navigation::resolve_cell_navigation_target(&order,"p2:s",CellNavigationKey::Up).as_deref(),Some("p1:s"));
        assert_eq!(cell_navigation::resolve_cell_navigation_target(&order,"p1:r",CellNavigationKey::Right),None);
        assert_eq!(cell_navigation::resolve_cell_navigation_target(&order,"p1:w",CellNavigationKey::Left),None);
    }
    #[test]
    fn excel_price_write_payload_commits_values_and_empty_as_null(){
        let new=PriceDraft{original:None,input:"15,000".into()};
        let write=QueuedPriceWrite::from_draft("p1:v1:wholesale",&new).unwrap();
        assert_eq!(write.data["price"],json!(15000));
        assert_eq!(write.data["expected"],Value::Null);
        let clear=PriceDraft{original:Some(19000),input:String::new()};
        let write=QueuedPriceWrite::from_draft("p1:v1:semi",&clear).unwrap();
        assert_eq!(write.data["price"],Value::Null);
        assert_eq!(write.data["expected"],json!(19000));
    }
    #[test]
    fn price_write_queue_preserves_order_and_cell_identity(){
        let (mut manager,ctx,requests)=price_test_manager();
        let wholesale="p1:v1:wholesale";
        let semi="p1:v1:semi";
        manager.price_drafts.insert(wholesale.into(),PriceDraft{original:None,input:"15000".into()});
        manager.price_drafts.insert(semi.into(),PriceDraft{original:Some(19000),input:"21000".into()});
        submit_test_price(&mut manager,&ctx,wholesale);
        let first=next_price_request(&requests);
        assert_eq!(first.data["tier"],"wholesale");
        assert_eq!(first.data["price"],15000);
        submit_test_price(&mut manager,&ctx,wholesale);
        submit_test_price(&mut manager,&ctx,semi);
        submit_test_price(&mut manager,&ctx,semi);
        assert_eq!(manager.price_write_queue.len(),1);
        assert!(requests.try_recv().is_err(),"queued writes must remain serialized");
        first.reply.send(Ok(price_test_catalog(2,Some(15000),Some(19000)))).unwrap();
        poll_price_until(&mut manager,&ctx,|m|m.catalog.as_ref()
            .and_then(|c|c["revision"].as_u64())==Some(2));
        let second=next_price_request(&requests);
        assert_eq!(second.revision,2);
        assert_eq!(second.data["productId"],"p1");
        assert_eq!(second.data["variantId"],"v1");
        assert_eq!(second.data["tier"],"semi");
        assert_eq!(second.data["expected"],19000);
        assert_eq!(second.data["price"],21000);
        second.reply.send(Ok(price_test_catalog(3,Some(15000),Some(21000)))).unwrap();
        poll_price_until(&mut manager,&ctx,|m|m.writing.is_none());
        assert!(manager.price_write_queue.is_empty());
        assert!(requests.try_recv().is_err(),"each cell must commit exactly once");
        assert_eq!(manager.products[0]["variants"][0]["wholesale"],15000);
        assert_eq!(manager.products[0]["variants"][0]["semi"],21000);
        assert_eq!(manager.products[0]["variants"][0]["retail"],26000);
        assert!(!manager.has_pending_prices());
    }
    #[test]
    fn catalog_options_do_not_create_mutable_catalog_entries(){
        let catalog=json!({"categories":[
            {"id":"a","name":"보면대","parentId":"catalog-root:BANDOSTAND"}]});
        let ids=category_choices(&catalog);
        assert!(ids.iter().any(|(id,name)|id=="a"&&name.contains("보면대")));
        assert!(ids.iter().any(|(id,_)|id=="catalog-root:BANDOSTAND"));
        assert!(catalog["categories"].as_array().is_some_and(|v|v.len()==1));
    }
    #[test]
    fn product_table_sort_cycles_without_changing_native_catalog_membership(){
        let catalog=vec![
            json!({"id":"two","name":"BD 702","variants":[{
                "id":"v2","color":"단일","wholesale":5500,"semi":6000,"retail":9000
            }]}),
            json!({"id":"one","name":"BD 701","variants":[{
                "id":"v1","color":"단일","wholesale":3500,"semi":5000,"retail":8000
            }]}),
        ];
        let original=catalog.clone();
        let selected=HashMap::new();
        assert_eq!(product_sort_order(&catalog,&selected,None),vec![0,1]);
        let asc=ProductSort::next(None,ProductSortColumn::Name).unwrap();
        assert_eq!(product_sort_order(&catalog,&selected,Some(asc)),vec![1,0]);
        let desc=ProductSort::next(Some(asc),ProductSortColumn::Name).unwrap();
        assert_eq!(product_sort_order(&catalog,&selected,Some(desc)),vec![0,1]);
        assert!(ProductSort::next(Some(desc),ProductSortColumn::Name).is_none());
        let asc_price=ProductSort::next(None,ProductSortColumn::Wholesale).unwrap();
        assert_eq!(product_sort_order(&catalog,&selected,Some(asc_price)),vec![1,0]);
        assert_eq!(catalog,original);
    }
    #[test]
    fn price_editor_focus_outline_is_inside_column_paint_clip(){
        let cell=Rect::from_min_size(
            egui::pos2(100.0,60.0),
            Vec2::new(theme::PRODUCT_TABLE_PRICE_WIDTH,
                theme::PRODUCT_TABLE_ROW_HEIGHT)
        );
        let viewport=Rect::from_min_max(
            egui::pos2(0.0,0.0),egui::pos2(900.0,900.0)
        );
        let (editor,clip)=crate::table::money_editor_rects(cell,viewport);
        assert_eq!(editor.width(),theme::WORKSHEET_MONEY_EDITOR_WIDTH);
        assert_eq!(editor.left()-cell.left(),2.0);
        assert_eq!(cell.right()-editor.right(),2.0);
        assert_eq!(editor.height(),36.0);
        assert_eq!(editor.top()-cell.top(),3.0);
        assert_eq!(cell.bottom()-editor.bottom(),3.0);
        // The complete native input perimeter must remain inside the
        // column clip, including rounding at both horizontal edges.
        assert!(clip.left()<=editor.left()-1.0);
        assert!(clip.right()>=editor.right()+1.0);
        assert_eq!(clip,cell);
        let partly_scrolled=Rect::from_min_max(
            egui::pos2(105.0,0.0),egui::pos2(900.0,900.0)
        );
        let (_,scrolled_clip)=crate::table::money_editor_rects(cell,partly_scrolled);
        assert_eq!(scrolled_clip.left(),105.0);
        assert_eq!(scrolled_clip.right(),cell.right());
    }
    #[test]
    fn rendered_price_grid_keeps_won_and_header_anchors(){
        let (mut manager,ctx,requests)=price_test_manager();
        // Unique nonempty amounts make all three rendered cells identifiable.
        manager.products[0]["variants"][0]["wholesale"]=json!(15000);
        manager.catalog.as_mut().unwrap()["products"][0]["variants"][0]["wholesale"]=json!(15000);
        manager.price_mode=false;
        let browse=product_page_text(&mut manager,&ctx);
        manager.price_mode=true;
        let edit=product_page_text(&mut manager,&ctx);
        let find=|text:&[(String,Rect)],label:&str|->Rect{
            text.iter().find(|(s,_)|s==label).map(|(_,rect)|*rect)
                .unwrap_or_else(||panic!("missing rendered product text {label}"))
        };
        let mut suffixes=edit.iter().filter(|(s,_)|s=="원")
            .map(|(_,rect)|*rect).collect::<Vec<_>>();
        suffixes.sort_by(|a,b|a.left().total_cmp(&b.left()));
        assert_eq!(suffixes.len(),3,"one non-editable won unit per price cell");
        for (i,(header,amount)) in [("도매","15,000"),("소매","26,000"),("가격3","19,000")]
            .into_iter().enumerate(){
            let normal=find(&browse,&format!("{amount}원"));
            let number=find(&edit,amount);
            let unit=suffixes[i];
            let before_header=find(&browse,header);
            let after_header=find(&edit,header);
            assert!((before_header.min-after_header.min).length()<=1.0,
                "column header {header} shifted: {before_header:?} -> {after_header:?}");
            assert!((normal.right()-unit.right()).abs()<=1.0,
                "won right anchor changed for {header}: {normal:?} -> {unit:?}");
            assert!((normal.center().y-unit.center().y).abs()<=1.0,
                "won vertical alignment changed for {header}");
            // The TextEdit margin rounds the reserved suffix width to a whole
            // point. Allow its rounding and the glyph-layout pixel rounding.
            assert!(number.right()<=unit.left()+1.0,
                "number overlaps its non-editable won suffix: {number:?} {unit:?}");
            assert!((number.center().y-unit.center().y).abs()<=1.0,
                "number and suffix are vertically misaligned for {header}");
        }
        for tier in ["wholesale","semi","retail"]{
            let draft=&manager.price_drafts[&format!("p1:v1:{tier}")];
            assert!(!draft.input.contains('원'));
            assert!(!draft.dirty());
        }
        assert!(requests.try_recv().is_err(),"switching display mode must not write");
    }

    // Use the real list filter or the real product-detail editor. Locate
    // controls from rendered text and deliver native egui pointer/key events.
    fn brand_test_frame(manager:&mut ProductManager,ctx:&Context,detail:bool,
        events:Vec<egui::Event>)->Vec<(String,Rect)>{
        let work=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(1760.0,1000.0));
        let time=ctx.input(|i|i.time)+0.1;
        let output=ctx.run(egui::RawInput{
            screen_rect:Some(work),time:Some(time),predicted_dt:0.1,
            events,..Default::default()
        },|ctx|{
            if detail{manager.show_detail(ctx,work);}
            else{egui::CentralPanel::default().show(ctx,|ui|manager.show_page(ui));}
        });
        let mut text=Vec::new();
        for shape in &output.shapes{collect_product_text(&shape.shape,&mut text);}
        text
    }
    fn brand_test_click(manager:&mut ProductManager,ctx:&Context,detail:bool,pos:egui::Pos2)
        ->Vec<(String,Rect)>{
        brand_test_frame(manager,ctx,detail,vec![egui::Event::PointerMoved(pos)]);
        for pressed in [true,false]{
            brand_test_frame(manager,ctx,detail,vec![egui::Event::PointerButton{
                pos,button:egui::PointerButton::Primary,pressed,
                modifiers:egui::Modifiers::NONE
            }]);
        }
        brand_test_frame(manager,ctx,detail,vec![])
    }
    fn brand_test_label(text:&[(String,Rect)],label:&str)->egui::Pos2{
        text.iter().rev().find(|(s,_)|s==label)
            .unwrap_or_else(||panic!("missing rendered brand control {label}")).1.center()
    }
    #[test]
    fn rendered_brand_search_selects_registered_id_in_list_and_detail(){
        for detail in [false,true]{
            for query in ["k&m","케이앤엠","독일브랜드","K AND M"]{
                let (mut manager,ctx,requests)=price_test_manager();
                manager.price_mode=false;
                manager.catalog.as_mut().unwrap()["brands"]=json!([
                    {"id":"brand-target","name":"K&M","korean":"케이앤엠",
                        "aliases":["독일브랜드","K and M"]},
                    {"id":"brand-other","name":"Other Brand","korean":"다른 브랜드","aliases":[]}
                ]);
                if detail{manager.begin_edit(manager.products[0].clone());}
                let mut text=Vec::new();
                for _ in 0..6{text=brand_test_frame(&mut manager,&ctx,detail,vec![]);}
                let trigger=brand_test_label(&text,if detail{"브랜드 미지정"}else{"전체 브랜드"});
                text=brand_test_click(&mut manager,&ctx,detail,trigger);
                assert!(text.iter().any(|(s,_)|s=="K&M"),"brand popup did not open");
                let search=brand_test_label(&text,"브랜드 검색");
                brand_test_click(&mut manager,&ctx,detail,search);
                text=brand_test_frame(&mut manager,&ctx,detail,
                    vec![egui::Event::Text(query.into())]);
                assert!(text.iter().any(|(s,_)|s=="K&M"),"query {query} missed its brand");
                assert!(!text.iter().any(|(s,_)|s=="Other Brand"),
                    "query {query} did not filter an unrelated option");
                if detail{
                    assert!(field(manager.selected.as_ref().unwrap(),"brandId").is_empty());
                }else{assert!(manager.brand.is_empty());}
                let option=brand_test_label(&text,"K&M");
                brand_test_click(&mut manager,&ctx,detail,option);
                if detail{
                    assert_eq!(manager.selected.as_ref().unwrap()["brandId"],"brand-target");
                    assert_eq!(manager.selected.as_ref().unwrap()["variants"],
                        manager.original_selected.as_ref().unwrap()["variants"]);
                    assert!(field(manager.original_selected.as_ref().unwrap(),"brandId").is_empty());
                }else{assert_eq!(manager.brand,"brand-target");}
                assert!(requests.try_recv().is_err(),"brand search/selection must not save a product");
            }
        }
    }


    #[test]
    fn basic_ui_product_category_keyboard_escape_and_commit_stay_with_owner(){
        use egui::{Event,Key,Modifiers,PointerButton};
        let key=|key,pressed|Event::Key{key,physical_key:Some(key),pressed,repeat:false,modifiers:Modifiers::NONE};
        let click=|pos,pressed|Event::PointerButton{pos,button:PointerButton::Primary,pressed,modifiers:Modifiers::NONE};
        for detail in [false,true]{
            for dpi in [1.0_f32,1.25,1.5]{
                let (mut manager,ctx,requests)=price_test_manager();
                manager.price_mode=false;
                manager.catalog.as_mut().unwrap()["categories"]=json!([
                    {"id":"cat-a","name":"Category Alpha"},
                    {"id":"cat-b","name":"Category Beta"}
                ]);
                if detail{manager.begin_edit(manager.products[0].clone());}
                let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(1760.0,1000.0));
                let draw=|manager:&mut ProductManager,events:Vec<Event>|{
                    let time=ctx.input(|i|i.time)+0.1;
                    let mut raw=egui::RawInput{screen_rect:Some(screen),time:Some(time),predicted_dt:0.1,
                        events,focused:true,..Default::default()};
                    raw.viewports.get_mut(&raw.viewport_id).unwrap().native_pixels_per_point=Some(dpi);
                    crate::ui_test_support::begin_component_geometry();
                    let output=ctx.run(raw,|ctx|{
                        crate::overlay::begin_frame(ctx);
                        if detail{manager.show_detail(ctx,screen);}
                        else{egui::CentralPanel::default().show(ctx,|ui|manager.show_page(ui));}
                        crate::overlay::finish_frame(ctx);
                    });
                    let trace=crate::ui_test_support::finish_component_geometry(screen);
                    let mut text=Vec::new();
                    for shape in &output.shapes{collect_product_text(&shape.shape,&mut text);}
                    (text,trace,ctx.memory(|m|m.focused()),egui::Popup::is_any_open(&ctx))
                };
                for _ in 0..5{let _=draw(&mut manager,vec![]);}
                let base=draw(&mut manager,vec![]);
                let caption=if detail{"카테고리 미지정"}else{"전체 카테고리"};
                let trigger_pos=brand_test_label(&base.0,caption);
                let trigger=base.1.iter().find(|s|s.role=="dropdown"&&s.rect.contains(trigger_pos))
                    .expect("actual category trigger");
                let id=trigger.control_id().unwrap();
                let original=manager.selected.clone();
                ctx.memory_mut(|m|m.request_focus(id));
                assert_eq!(draw(&mut manager,vec![]).2,Some(id));
                let _=draw(&mut manager,vec![key(Key::Enter,true)]);
                let _=draw(&mut manager,vec![key(Key::Enter,false)]);
                let open=draw(&mut manager,vec![]);
                assert!(open.3,"keyboard category popup must open detail={detail} dpi={dpi}");
                let search=brand_test_label(&open.0,"카테고리 이름 또는 경로 검색");
                let _=draw(&mut manager,vec![Event::PointerMoved(search)]);
                let _=draw(&mut manager,vec![click(search,true)]);
                let _=draw(&mut manager,vec![click(search,false)]);
                let filtered=draw(&mut manager,vec![Event::Text("Category Beta".into())]);
                assert!(filtered.0.iter().any(|(s,_)|s=="Category Beta"));
                assert!(!filtered.0.iter().any(|(s,_)|s=="Category Alpha"));
                let _=draw(&mut manager,vec![key(Key::Escape,true)]);
                let closed=draw(&mut manager,vec![key(Key::Escape,false)]);
                assert!(!closed.3);
                assert_eq!(closed.2,Some(id),"category cancellation must return original focus detail={detail} dpi={dpi}");
                assert_eq!(manager.selected,original,"Escape must not close detail or edit draft");
                assert!(manager.category.is_empty());
                assert!(requests.try_recv().is_err(),"category navigation/cancellation must not mutate product");
                let _=draw(&mut manager,vec![key(Key::Enter,true)]);
                let _=draw(&mut manager,vec![key(Key::Enter,false)]);
                let reopened=draw(&mut manager,vec![]);
                assert!(reopened.3);
                let option=brand_test_label(&reopened.0,"Category Beta");
                let _=draw(&mut manager,vec![Event::PointerMoved(option)]);
                let _=draw(&mut manager,vec![click(option,true)]);
                let _=draw(&mut manager,vec![click(option,false)]);
                for _ in 0..6{let _=draw(&mut manager,vec![]);}
                if detail{assert_eq!(manager.selected,original,"navigation must not change draft before Apply");}
                else{assert!(manager.category.is_empty());}
                let settled=draw(&mut manager,vec![]);
                let apply=brand_test_label(&settled.0,"적용");
                let _=draw(&mut manager,vec![Event::PointerMoved(apply)]);
                let _=draw(&mut manager,vec![click(apply,true)]);
                let _=draw(&mut manager,vec![click(apply,false)]);
                assert!(!draw(&mut manager,vec![]).3);
                if detail{
                    let draft=manager.selected.as_ref().unwrap();
                    assert_eq!(draft["categories"].as_array().unwrap().last().unwrap(),"cat-b");
                    assert_eq!(draft["variants"],original.as_ref().unwrap()["variants"]);
                    assert_eq!(manager.original_selected.as_ref().unwrap()["categories"],original.as_ref().unwrap()["categories"]);
                }else{assert_eq!(manager.category,"cat-b");}
                assert!(requests.try_recv().is_err(),"Apply changes filter or draft, not stored product");
            }
        }
    }

    #[test]
    fn price_editor_won_suffix_shares_read_only_right_alignment(){
        let cell=Rect::from_min_size(
            egui::pos2(10.0,10.0),
            Vec2::new(theme::PRODUCT_TABLE_PRICE_WIDTH,
                theme::PRODUCT_TABLE_ROW_HEIGHT)
        );
        let (editor,_) =crate::table::money_editor_rects(
            cell,Rect::from_min_size(egui::Pos2::ZERO,Vec2::splat(600.0))
        );
        let display_right=cell.right()-theme::SPACE_8;
        let suffix_inset=theme::SPACE_8-theme::SPACE_4/2.0;
        let edit_suffix_right=editor.right()-suffix_inset;
        assert!((display_right-edit_suffix_right).abs()<0.01,
            "normal and edit mode won units must share the exact x coordinate");
        assert_eq!(editor.center().y,cell.center().y,
            "editable numbers and read-only amounts must share vertical center");
        assert_eq!(typography::data_value_font(typography::DataValueKind::Money,typography::DataValueContext::Table),
            typography::management_table_money_font());
        let source=include_str!("product_manager.rs");
        let table=source.split("let selected_variant=variants.iter().find(")
            .nth(1).unwrap().split("crate::table::worksheet_money_text(")
            .next().unwrap();
        assert!(table.contains("crate::table::worksheet_money_field("));
        let owner=include_str!("table/mod.rs").split("fn worksheet_money_field(").nth(1).unwrap()
            .split("\n}").next().unwrap();
        assert!(owner.contains("crate::input::money_field_with_unit("));
        assert!(owner.contains("true,\"원\","));
        assert!(!table.contains("crate::input::money_field(\n"));
    }

    #[test]
    fn price_edit_mode_uses_exact_browse_column_positions_and_minimum_width(){
        // Price edit must never add 148pt per price column, as the former
        // inline Save/Cancel arrangement did (444pt across three columns).
        let base=product_table_base_widths();
        assert_eq!(base[2],theme::PRODUCT_TABLE_PRICE_WIDTH);
        assert_eq!(base[3],base[2]);
        assert_eq!(base[4],base[2]);
        assert_eq!(base[5],theme::PRODUCT_TABLE_ACTION_WIDTH);
        let min_width=theme::PRODUCT_TABLE_MIN_WIDTH.max(
            base.iter().sum::<f32>()+5.0*theme::SPACE_8
        );
        for viewport in [900.0_f32,1100.0,1300.0,1760.0]{
            let data_width=viewport.max(min_width);
            let browse=product_table_column_widths(data_width);
            let edit=product_table_column_widths(data_width);
            assert_eq!(browse,edit);
            let browse_rects=crate::table::management_table_cells(
                egui::pos2(0.0,0.0),&browse,theme::MANAGEMENT_TABLE_HEADER_HEIGHT,theme::SPACE_8);
            let edit_rects=crate::table::management_table_cells(
                egui::pos2(0.0,0.0),&edit,theme::PRODUCT_TABLE_ROW_HEIGHT,theme::SPACE_8);
            for i in 0..6{
                assert_eq!(browse_rects[i].left(),edit_rects[i].left());
                assert_eq!(browse_rects[i].right(),edit_rects[i].right());
            }
        }
        let source=include_str!("product_manager.rs");
        let table=source.split("let base=product_grid_base(tiers.len());")
            .nth(1).unwrap().split("let mut headings=vec!").next().unwrap();
        assert!(!table.contains("self.price_mode"));
        // Stop at the test module, not an earlier test-only import or helper.
        let production=source.split_once(concat!("mod ", "tests {")).expect("product tests module boundary").0;
        assert!(production.contains("self.excel.show_menu("));
        assert!(!production.contains("egui::Popup::"));
        let excel=include_str!("product_excel_ui.rs");
        let excel_menu=excel.split_once("    pub fn show_menu(").unwrap().1
            .split_once("    fn can_apply(").unwrap().0;
        assert!(excel_menu.contains("crate::popup::show_management_menu("));
        assert!(excel_menu.contains("crate::popup::ManagementMenuRole::Workbook"));
        assert!(!excel_menu.contains("egui::Popup::"));
        assert!(!excel_menu.contains("crate::overlay::show_menu("));
        let popup=include_str!("popup/mod.rs");
        let shared_menu=popup.split_once("pub(crate) fn show_management_menu<R>(").unwrap().1
            .split_once("fn modal_plain_body_region<R>(").unwrap().0;
        assert!(shared_menu.contains("crate::overlay::show_menu(owner,align,"));
        assert!(!table.contains("PRODUCT_TABLE_EDIT_PRICE_WIDTH"));
    }
    #[test]
    fn fixed_product_table_columns_share_identical_header_and_row_geometry(){
        let widths=[340.0,182.0,116.0,116.0,116.0,100.0];
        let start=egui::pos2(20.0,30.0);
        let header=crate::table::management_table_cells(start,&widths,theme::MANAGEMENT_TABLE_HEADER_HEIGHT,theme::SPACE_8);
        let row=crate::table::management_table_cells(
            egui::pos2(start.x,start.y+theme::MANAGEMENT_TABLE_HEADER_HEIGHT),
            &widths,theme::PRODUCT_TABLE_ROW_HEIGHT,theme::SPACE_8);
        for i in 0..widths.len(){
            assert_eq!(header[i].left(),row[i].left());
            assert_eq!(header[i].right(),row[i].right());
            assert_eq!(row[i].height(),theme::PRODUCT_TABLE_ROW_HEIGHT);
            if i>0{
                assert_eq!(row[i].left()-row[i-1].right(),theme::SPACE_8);
            }
        }
    }
}

#[cfg(test)]
mod reception_selection_tests{
    use super::selectable_order_product;
    use serde_json::json;
    #[test]
    fn picker_accepts_only_active_independent_catalog_sale_units(){
        let independent=json!({"id":"p","active":true,"variants":[{"id":"v"}]});
        assert!(selectable_order_product(&independent));
        let mut archived=independent.clone();
        archived["active"]=json!(false);
        assert!(!selectable_order_product(&archived));
        let mut undecided=independent.clone();
        undecided["requiresOption"]=json!(true);
        assert!(!selectable_order_product(&undecided));
        assert!(!selectable_order_product(&json!({"id":"p","variants":[]})));
        assert!(!selectable_order_product(&json!({"id":"p","variants":[{"id":"v1"},{"id":"v2"}]})));
    }
}

#[cfg(test)]
impl ProductManager {
    pub(crate) fn geometry_fixture(gateway:Arc<dyn BandoGateway>,ctx:egui::Context,tab:usize,loaded:bool)->Self{
        let mut page=Self::new(gateway,ctx);
        page.result=ReadRefresh::default(); page.next_query=None; page.tab=tab; if loaded{page.catalog=Some(serde_json::json!({"revision":1,"products":[],"categories":[],"brands":[],"aliases":[],"settings":{}}));}
        page
    }

    pub(crate) fn geometry_begin_read(&mut self)->Box<dyn FnOnce(Result<usize,String>)>{
        self.error=None;
        let finish=self.result.geometry_begin_read();
        Box::new(move |answer|finish(answer.map(|count|{
            let products=(0..count).map(|i|json!({"id":format!("geometry-p-{i}"),"name":format!("검증 상품 {i:03}"),"subtitle":"긴 이름과 옵션 검증","active":true,"variants":[{"id":format!("geometry-v-{i}"),"color":"Black","prices":{"wholesale":10000,"semi":12000,"retail":15000}}]})).collect::<Vec<_>>();
            let categories=(0..count).map(|i|json!({"id":format!("geometry-cat-{i}"),"name":format!("검증 분류 {i}"),"parentId":"catalog-root:BANDOSTAND"})).collect::<Vec<_>>();
            let brands=(0..count).map(|i|json!({"id":format!("geometry-brand-{i}"),"name":format!("검증 브랜드 {i}"),"korean":"합성","aliases":["검증 검색어"]})).collect::<Vec<_>>();
            let aliases=(0..count).map(|i|json!({"id":format!("geometry-alias-{i}"),"text":format!("검증 별칭 {i}"),"productId":format!("geometry-p-{i}")})).collect::<Vec<_>>();
            let groups=(0..count).map(|i|(format!("geometry-model-{i}"),json!({"name":format!("검증 모델군 {i}"),"productIds":[format!("geometry-p-{i}")],"representativeProductId":format!("geometry-p-{i}")}))).collect::<serde_json::Map<String,Value>>();
            (ManagementProductRows{catalog:json!({"revision":1,"products":products.clone(),"categories":categories,"brands":brands,"aliases":aliases,"settings":{"colorGuidanceGroups":groups}}),products},Vec::new())
        })))
    }
    pub(crate) fn geometry_read_failed(&self)->bool{self.error.is_some()}
}
