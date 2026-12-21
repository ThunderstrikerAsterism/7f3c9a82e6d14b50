//! Native CategoryManager: tree presentation is owned by category_tree::category_tree_row.
//! Category selection, search, expansion and operations remain in this manager.
//! All add/rename/move/delete decisions are delegated to catalog_clients.
use crate::ui_layout::geometry::SharedUiClipExt as _;
use crate::ui_layout::geometry::SharedPainterClipExt as _;
use crate::ui_layout::geometry::SharedAllocationExt as _;
use crate::ui_layout::geometry::AlignedUiBuilderExt as _;
use crate::{category_dropdown,category_tree,theme,typography,ui_effects};
use crate::catalog_query_bridge::registered_product;
use eframe::egui::{self,Align,Context,Layout,Rect,Sense,Ui,Vec2};
use serde_json::{json,Value};
use std::collections::{HashMap,HashSet};
#[derive(Clone,Debug)]
struct TreeMotion{id:String,opening:bool,started:f64,duration:f64}
#[derive(Clone,Debug)]
struct NavMotion{from:Vec<String>,started:f64,duration:f64}
#[derive(Clone,Debug)]
struct ModeMotion{target:bool,started:f64,duration:f64}
impl ModeMotion{
    // Match the shared breadcrumb transition: fade the old view out, then
    // fade the destination in, without moving the fixed toolbar.
    fn phase(&self,now:f64)->(bool,f32,bool){
        let t=ui_effects::progress(now,self.started,self.duration);
        if t<0.5{(!self.target,1.0-ui_effects::ease_out_cubic(t*2.0),false)}
        else{(self.target,ui_effects::ease_out_cubic((t-0.5)*2.0),t>=1.0)}
    }
}
impl TreeMotion{
    fn progress(&self,now:f64)->f32{ui_effects::ease_out_cubic(ui_effects::progress(now,self.started,self.duration))}
}

pub(crate) const ROOTS:[(&str,&str);2]=[
    ("catalog-root:BANDOSTAND","반도스탠드"),
    ("catalog-root:BANDOMALL","반도몰"),
];

#[derive(Clone)]
struct Category {
    id:String,
    name:String,
    parent:String,
    active:bool,
}
#[derive(Clone,Copy,PartialEq,Eq)]
enum Operation {Add,Move,Delete}
#[derive(Clone,Copy,PartialEq,Eq)]
enum Confirm {CloseEditor,CloseOperation,SwitchTab,GlobalLeave}

pub struct CategoryWrite {
    pub action:&'static str,
    pub data:Value,
}
struct FolderConfirmation{
    request:category_tree::FolderMove,
    scope:String,
    name:String,
    before_path:String,
    after_path:String,
    folders:usize,
    products:usize,
    target_products:usize,
    new_product_category:String,
}
fn folder_confirmation(cats:&[Category],catalog:&Value,request:category_tree::FolderMove)->Option<FolderConfirmation>{
    let source=cats.iter().find(|c|c.id==request.id)?;
    let target=cats.iter().find(|c|c.id==request.target)?;
    if is_root(&source.id)||!source.active||source.parent!=request.parent||source.parent==target.id
        ||!can_move_folder(cats,catalog,&source.id,&target.id)
        ||source.id==target.id||under(cats,&target.id,&source.id)
        ||path(cats,&target.id).iter().any(|c|!c.active)
        ||cats.iter().any(|c|c.id!=source.id&&c.parent==target.id&&c.name==source.name){
        return None;
    }
    let folders=cats.iter().filter(|c|c.id!=source.id&&under(cats,&c.id,&source.id)).count();
    let index=CategoryMapIndex::new(cats,catalog,"");
    Some(FolderConfirmation{scope:bando_data_access::management_scope_token(catalog,"categories"),
        name:source.name.clone(),before_path:path_text(cats,&source.id),
        after_path:format!("{} > {}",path_text(cats,&target.id),source.name),
        folders,products:index.total(&source.id),target_products:direct_placement_count(cats,catalog,&target.id),
        new_product_category:String::new(),request})
}
fn direct_placement_count(cats:&[Category],catalog:&Value,id:&str)->usize{
    CategoryMapIndex::build(cats,catalog,"",true).products(id).len()
}
fn valid_product_category_name(cats:&[Category],target:&str,moving_name:&str,name:&str)->bool{
    let name=name.trim();
    !name.is_empty()&&name!=moving_name.trim()&&
        !cats.iter().any(|c|c.parent==target&&c.name.trim()==name)
}
fn category_move_write(id:&str,name:&str,target:&str)->CategoryWrite{
    CategoryWrite{action:"change_category",data:json!({
        "categoryId":id,"name":name,"parentId":target,"transfer":false,
        "guardCatalogMove":true,
        "guardError":"이 분류에는 이동할 최상위 구분과 다른 상품이 연결되어 있습니다. 상품 소속을 먼저 확인하세요."
    })}
}
/// Shared input section for the drag confirmation and existing move dialog.
fn product_category_creation_fields(ui:&mut Ui,count:usize,name:&mut String,enabled:bool){
    ui.label(typography::body(&format!("상품은 최하위 분류에만 배정할 수 있습니다. 이동 대상에 직접 연결된 상품 {count}개를 이전할 새 하위 분류를 생성해야 합니다.")));
    crate::popup::modal_labeled_row(ui,"새 분류 이름",|line|{
        let width=line.available_width().max(1.0);
        line.add_enabled_ui(enabled,|input|{
            crate::input::flexible_text_field(input,name,width,"기존 상품을 이전할 하위 분류 이름");
        });
    });
}
pub struct CategoryManager {
    selected:String,
    expanded:HashSet<String>,
    initial_roots_expanded:bool,
    query:String,
    focused:bool,
    focus:category_dropdown::ExplorerState,
    tree_motion:Option<TreeMotion>,
    nav_motion:Option<NavMotion>,
    mode_motion:Option<ModeMotion>,
    map_cache:Option<(u64,String,std::sync::Arc<CategoryMapIndex>)>,
    node_cache:crate::screen_refresh::ViewProjectionCache<Option<u64>,(Vec<Category>,Vec<category_dropdown::CategoryNode>)>,
    scroll_epoch:u64,
    scroll_to:Option<String>,
    product_request:Option<String>,
    product_move:Option<Vec<category_tree::ProductMove>>,
    product_selection:category_tree::ProductSelection,
    folder_drop:Option<category_tree::FolderMove>,
    folder_confirmation:Option<FolderConfirmation>,
    drag_hover:category_tree::CategoryDragHover,
    name:String,
    editor:bool,
    expected_scope:Option<String>,
    operation:Option<Operation>,
    new_group:Option<String>,
    new_name:String,
    target:String,
    transfer:bool,
    confirm:Option<Confirm>,
    after_save:Option<Confirm>,
    switch_to_list:bool,
    global_leave_approved:bool,
    delete_parent:Option<String>,
    error:Option<String>,
}
impl Default for CategoryManager {
    fn default()->Self{
        Self{
            selected:String::new(),
            expanded:HashSet::new(),
            initial_roots_expanded:false,
            query:String::new(),focused:false,focus:Default::default(),
            tree_motion:None,nav_motion:None,mode_motion:None,map_cache:None,node_cache:Default::default(),scroll_epoch:0,scroll_to:None,
            product_request:None,product_move:None,drag_hover:Default::default(),product_selection:Default::default(),folder_drop:None,folder_confirmation:None,
            name:String::new(),editor:false,expected_scope:None,
            operation:None,new_group:None,new_name:String::new(),target:String::new(),
            transfer:false,confirm:None,after_save:None,
            switch_to_list:false,global_leave_approved:false,
            delete_parent:None,error:None,
        }
    }
}
fn field<'a>(value:&'a Value,key:&str)->&'a str{
    value.get(key).and_then(Value::as_str).unwrap_or("")
}
fn items<'a>(value:&'a Value,key:&str)->&'a [Value]{
    value.get(key).and_then(Value::as_array)
        .map(Vec::as_slice).unwrap_or(&[])
}
fn categories(catalog:&Value)->Vec<Category>{
    bando_data_access::catalog_categories(catalog).iter().map(|row|Category{
        id:field(row,"id").to_owned(),
        name:field(row,"name").to_owned(),
        parent:field(row,"parentId").to_owned(),
        active:row["active"]!=false,
    }).collect()
}
fn is_root(id:&str)->bool{id.starts_with("catalog-root:")}

/// Same display name is not the same catalog owner. Preserve every identity
/// and distinguish an unlinked historical root from a newly registered one.
fn root_origin_label(cats:&[Category],item:&Category)->Option<&'static str>{
    if !is_root(&item.id)||!item.parent.is_empty()||!cats.iter().any(|other|
        other.id!=item.id&&other.parent.is_empty()&&is_root(&other.id)&&other.name==item.name){return None;}
    Some(if ROOTS.iter().any(|(id,_)|*id==item.id){"기존 상품군"}else{"등록 상품군"})
}
fn first_root(cats:&[Category])->String{
    cats.iter().find(|c|is_root(&c.id)&&c.parent.is_empty()).map(|c|c.id.clone()).unwrap_or_default()
}
fn category_depth(cats:&[Category],id:&str)->usize{
    let chain=path(cats,id);
    chain.len().saturating_sub(usize::from(chain.first().is_some_and(|c|is_root(&c.id))))
}
fn can_add_child(cats:&[Category],_catalog:&Value,id:&str)->bool{
    category_depth(cats,id)<bando_data_access::MAX_CATEGORY_DEPTH
        &&path(cats,id).iter().all(|c|c.active)
}
fn can_move_folder(cats:&[Category],catalog:&Value,source:&str,target:&str)->bool{
    if !can_add_child(cats,catalog,target){return false;}
    let source_depth=category_depth(cats,source);
    let target_depth=category_depth(cats,target);
    let destination=bando_data_access::catalog_group_for_category(catalog,target);
    let origin=bando_data_access::catalog_group_for_category(catalog,source);
    if origin.is_some()&&destination.is_some()&&origin!=destination{return false;}
    cats.iter().filter(|c|c.id==source||under(cats,&c.id,source)).all(|c|{
        let old=category_depth(cats,&c.id);
        let next=target_depth+1+old.saturating_sub(source_depth);
        next<=bando_data_access::MAX_CATEGORY_DEPTH
    })
}
fn path(cats:&[Category],id:&str)->Vec<Category>{
    let mut result=Vec::new();
    let mut current=id;
    let mut visited=HashSet::new();
    while !current.is_empty()&&visited.insert(current.to_owned()){
        let Some(row)=cats.iter().find(|row|row.id==current)else{break};
        result.insert(0,row.clone());
        current=&row.parent;
    }
    result
}
fn path_text(cats:&[Category],id:&str)->String{
    path(cats,id).iter().map(|c|c.name.as_str()).collect::<Vec<_>>().join(" > ")
}

/// Read-only, ID-based full category paths for management tables.
/// Use the same parentId tree (including virtual BANDOSTAND/BANDOMALL roots)
/// as the category map; do not trust the denormalized product.category label
/// when category IDs can resolve the current hierarchy.
pub(crate) struct ProductCategoryPaths {
    by_product: HashMap<String,String>,
}
impl ProductCategoryPaths {
    pub(crate) fn new(state:&Value,products:&[&Value])->Self{
        let cats=categories(state);
        let by_id=cats.iter().map(|c|(c.id.as_str(),c))
            .collect::<HashMap<_,_>>();
        let mut by_product=HashMap::new();
        for product in products{
            // The product editor and Rust category mutation use the final
            // category ID as the leaf of the current category path.
            let leaf=items(product,"categories").iter().rev()
                .filter_map(Value::as_str).find(|id|by_id.contains_key(id));
            let display=if let Some(id)=leaf{
                // Identical ancestor traversal to the Category Map.
                let mut names=Vec::new();
                let mut seen=HashSet::new();
                let mut cursor=id;
                while !cursor.is_empty()&&seen.insert(cursor){
                    let Some(node)=by_id.get(cursor)else{break;};
                    names.push(node.name.as_str());
                    cursor=node.parent.as_str();
                }
                names.reverse();names.join(" > ")
            }else{
                // Legacy records without a valid category ID are not silently
                // assigned to a root: keep their stored display as fallback.
                field(product,"category").to_owned()
            };
            by_product.insert(field(product,"id").to_owned(),display);
        }
        Self{by_product}
    }
    pub(crate) fn for_product<'a>(&'a self,product:&Value)->&'a str{
        self.by_product.get(field(product,"id"))
            .map(String::as_str).unwrap_or("")
    }
}
fn under(cats:&[Category],id:&str,ancestor:&str)->bool{
    path(cats,id).iter().any(|part|part.id==ancestor)
}
fn children<'a>(cats:&'a[Category],id:&str)->Vec<&'a Category>{
    cats.iter().filter(|c|c.parent==id).collect()
}
// Structural changes must still account for every non-archived stored link,
// including demo records. The registered count is only the management view.
fn direct_link_count(catalog:&Value,id:&str)->usize{
    items(catalog,"products").iter()
        .filter(|p|field(p,"deletedAt").is_empty()&&field(p,"supersededBy").is_empty())
        .filter(|p|items(p,"categories").iter().any(|cat|cat.as_str()==Some(id)))
        .count()
}
fn direct_count(catalog:&Value,id:&str)->usize{
    items(catalog,"products").iter().filter(|p|registered_product(p))
        .filter(|p|items(p,"categories").iter().any(|cat|cat.as_str()==Some(id)))
        .count()
}
/// Build the category tree's child links, deduplicated product totals and
/// search visibility ONCE per map render. The old row renderer scanned every
/// product and walked its entire category ancestry for EACH visible row,
/// multiplying the work by the number of expanded categories every frame.
#[derive(Clone)]
struct CategoryMapIndex {
    children:std::sync::Arc<HashMap<String,Vec<usize>>>,
    totals:std::sync::Arc<HashMap<String,usize>>,
    products:std::sync::Arc<HashMap<String,Vec<(String,String)>>>,
    active_folders:std::sync::Arc<HashSet<String>>,
    visible:Option<HashSet<String>>,
}
impl CategoryMapIndex {
    fn new(cats:&[Category],catalog:&Value,query:&str)->Self{
        Self::build(cats,catalog,query,false)
    }
    // Structural placement checks use all non-archived links; visible
    // registered counts use the shared catalog membership predicate.
    fn build(cats:&[Category],catalog:&Value,query:&str,structural:bool)->Self{
        let mut children:HashMap<String,Vec<usize>>=HashMap::new();
        let mut by_id:HashMap<&str,usize>=HashMap::new();
        for (index,item) in cats.iter().enumerate(){
            children.entry(item.parent.clone()).or_default().push(index);
            // Match path()'s first-ID-wins lookup if catalog data is malformed.
            by_id.entry(item.id.as_str()).or_insert(index);
        }
        let mut totals=HashMap::new();
        let mut products:HashMap<String,Vec<(String,String)>>=HashMap::new();
        // A product contributes at most once to any ancestor even when it
        // belongs to multiple nested categories. The management view
        // follows the same registration rule as product and freight management.
        let mut counted=HashSet::new();
        let mut walked=HashSet::new();
        for product in items(catalog,"products").iter().filter(|p|
            if structural{field(p,"deletedAt").is_empty()&&field(p,"supersededBy").is_empty()}
            else{registered_product(p)}
        ){
            counted.clear();
            let mut assigned=HashSet::new();
            let mut parents=HashSet::new();
            for category in items(product,"categories").iter()
                .filter_map(Value::as_str){
                walked.clear();
                let Some(&leaf)=by_id.get(category)else{continue;};
                assigned.insert(leaf);
                let mut cursor=category;
                while let Some(&index)=by_id.get(cursor){
                    if !walked.insert(index){break;}
                    if index!=leaf{parents.insert(index);}
                    if counted.insert(index){
                        *totals.entry(cats[index].id.clone()).or_insert(0_usize)+=1;
                    }
                    cursor=cats[index].parent.as_str();
                }
            }
            // An explicit parent in the stored path is not another product
            // placement. Independent deepest memberships remain visible.
            let name=field(product,"name");
            let name=if name.is_empty(){field(product,"id")}else{name};
            for leaf in assigned.difference(&parents){
                products.entry(cats[*leaf].id.clone()).or_default()
                    .push((field(product,"id").to_owned(),name.to_owned()));
            }
        }
        let active_folders=cats.iter().filter(|item|{
            let mut current=item.id.as_str();
            let mut seen=HashSet::new();
            while !current.is_empty(){
                if !seen.insert(current){return false;}
                let Some(&index)=by_id.get(current)else{return false;};
                if !cats[index].active{return false;}
                current=cats[index].parent.as_str();
            }
            true
        }).map(|item|item.id.clone()).collect();
        Self{children:std::sync::Arc::new(children),totals:std::sync::Arc::new(totals),
            products:std::sync::Arc::new(products),active_folders:std::sync::Arc::new(active_folders),visible:Self::visibility(cats,query)}
    }
    fn visibility(cats:&[Category],query:&str)->Option<HashSet<String>>{
        let q=query.trim().to_lowercase();
        if q.is_empty(){return None;}
        let mut by_id=HashMap::new();
        for item in cats{by_id.entry(item.id.as_str()).or_insert(item);}
        let mut visible=HashSet::new();
        for item in cats{
            let mut ancestors=Vec::new();
            let mut seen=HashSet::new();
            let mut current=item.id.as_str();
            while !current.is_empty()&&seen.insert(current){
                let Some(node)=by_id.get(current)else{break;};
                ancestors.push(*node);
                current=node.parent.as_str();
            }
            if ancestors.iter().rev().map(|c|c.name.as_str()).collect::<Vec<_>>()
                .join(" > ").to_lowercase().contains(&q){
                visible.extend(ancestors.iter().map(|c|c.id.clone()));
            }
        }
        Some(visible)
    }
    fn branches(&self,id:&str)->&[usize]{
        self.children.get(id).map(Vec::as_slice).unwrap_or(&[])
    }
    fn products(&self,id:&str)->&[(String,String)]{
        self.products.get(id).map(Vec::as_slice).unwrap_or(&[])
    }
    fn total(&self,id:&str)->usize{
        self.totals.get(id).copied().unwrap_or(0)
    }
    fn shows(&self,id:&str)->bool{
        self.visible.as_ref().is_none_or(|visible|visible.contains(id))
    }
}
impl CategoryManager {
    fn current(&self,cats:&[Category])->Option<Category>{
        cats.iter().find(|row|row.id==self.selected).cloned()
    }
    fn rename_dirty(&self,cats:&[Category])->bool{
        self.editor && self.current(cats).is_some_and(|current|
            self.name.trim()!=current.name.trim())
    }
    fn operation_dirty(&self,cats:&[Category])->bool{
        let Some(current)=self.current(cats)else{return false};
        match self.operation {
            Some(Operation::Add)=>!self.new_name.trim().is_empty(),
            Some(Operation::Move)=>!self.target.is_empty()
                && self.target!=if current.parent.is_empty(){
                    ""
                }else{current.parent.as_str()},
            _=>false,
        }
    }
    pub fn dirty(&self,catalog:&Value)->bool{
        let cats=categories(catalog);
        self.rename_dirty(&cats)||self.operation_dirty(&cats)
    }
    pub fn has_overlay(&self)->bool{
        self.editor||self.new_group.is_some()||self.operation.is_some()||self.confirm.is_some()||self.folder_confirmation.is_some()
    }
    pub fn request_tab_leave(&mut self,catalog:&Value)->bool{
        if self.new_group.is_some()||self.folder_confirmation.is_some(){return false;}
        if self.dirty(catalog){
            self.confirm=Some(Confirm::SwitchTab);
            false
        }else{true}
    }
    pub fn request_global_leave(&mut self,catalog:&Value)->bool{
        if self.new_group.is_some()||self.folder_confirmation.is_some(){return false;}
        if self.dirty(catalog){
            self.confirm=Some(Confirm::GlobalLeave);
            false
        }else{true}
    }
    pub(crate) fn take_product_request(&mut self)->Option<String>{
        self.product_request.take()
    }
    pub(crate) fn take_product_move(&mut self)->Option<Vec<category_tree::ProductMove>>{
        self.product_move.take()
    }
    pub(crate) fn clear_product_selection(&mut self){self.product_selection.clear();}
    pub fn take_switch_to_list(&mut self)->bool{
        std::mem::take(&mut self.switch_to_list)
    }
    pub fn take_global_leave_approved(&mut self)->bool{
        std::mem::take(&mut self.global_leave_approved)
    }
    pub fn global_leave_in_progress(&self)->bool{
        self.confirm==Some(Confirm::GlobalLeave)
            || self.after_save==Some(Confirm::GlobalLeave)
    }
    pub fn report_error(&mut self,message:String){self.error=Some(message);}

    pub fn clear_for_leave(&mut self){
        self.folder_drop=None;self.folder_confirmation=None;
        self.product_selection.clear();
        self.drag_hover=Default::default();
        if self.focused&&self.focus.moving(){
            self.focus.finish_motion();self.selected=self.focus.path.last().cloned().unwrap_or_default();
        }
        self.tree_motion=None;self.nav_motion=None;
        self.editor=false;
        self.operation=None;
        self.new_group=None;
        self.confirm=None;
        self.after_save=None;
    }
    fn discard(&mut self,cats:&[Category]){
        self.name=self.current(cats).map(|c|c.name).unwrap_or_default();
        self.new_name.clear();
        self.transfer=false;
        self.target.clear();
        self.operation=None;
    }
    fn begin_operation(&mut self,cats:&[Category],catalog:&Value,op:Operation){
        let Some(current)=self.current(cats)else{return};
        if op!=Operation::Add && is_root(&current.id){return}
        if op==Operation::Add&&!can_add_child(cats,catalog,&current.id){return;}
        if op==Operation::Delete &&
            (direct_link_count(catalog,&current.id)>0||!children(cats,&current.id).is_empty()){
            self.error=Some("연결된 상품이나 하위 분류를 먼저 다른 분류로 옮겨 주세요.".into());
            return;
        }
        if !self.editor || self.expected_scope.is_none(){
            self.expected_scope=Some(bando_data_access::management_scope_token(catalog,"categories"));
        }
        self.operation=Some(op);
        if op==Operation::Delete {
            self.delete_parent=Some(if current.parent.is_empty(){first_root(cats)}
                else{current.parent.clone()});
        }
        self.new_name.clear();
        self.transfer=false;
        self.target=current.parent;
        self.error=None;
    }
    fn request_close_editor(&mut self,cats:&[Category]){
        if self.rename_dirty(cats){
            self.confirm=Some(Confirm::CloseEditor);
        }else{self.editor=false;}
    }
    fn request_close_operation(&mut self,cats:&[Category]){
        if self.operation_dirty(cats){
            self.confirm=Some(Confirm::CloseOperation);
        }else{self.operation=None;}
    }
    fn write_request(&self,cats:&[Category],catalog:&Value)
        ->Result<CategoryWrite,String>{
        let current=self.current(cats).ok_or("분류가 선택되지 않았습니다.")?;
        let mut request:CategoryWrite=match self.operation {
            Some(Operation::Add)=>{
                if !can_add_child(cats,catalog,&current.id){return Err("카테고리는 최대 4단계까지 등록할 수 있습니다.".into());}
                if self.new_name.trim().is_empty() ||
                   (direct_placement_count(cats,catalog,&current.id)>0 && !self.transfer){
                    return Err("분류 이름과 상품 이전 확인을 완료해 주세요.".into());
                }
                Ok::<CategoryWrite,String>(CategoryWrite{
                    action:"change_category",
                    data:json!({
                        "categoryId":"","name":self.new_name.trim(),
                        "parentId":current.id,
                        "transfer":self.transfer,
                    }),
                })
            }
            Some(Operation::Move)=>{
                if self.target.is_empty(){return Err("이동할 상위 분류를 선택하세요.".into());}
                if !can_move_folder(cats,catalog,&current.id,&self.target){return Err("이동할 분류의 소속 또는 최대 4단계 제한을 확인하세요.".into());}
                let mut request=category_move_write(&current.id,&current.name,&self.target);
                if direct_placement_count(cats,catalog,&self.target)>0{
                    if !valid_product_category_name(cats,&self.target,&current.name,&self.new_name){
                        return Err("기존 상품을 이전할 새 하위 분류 이름을 입력하세요.".into());
                    }
                    request.data["newProductCategoryName"]=json!(self.new_name.trim());
                }
                Ok::<CategoryWrite,String>(request)
            }
            Some(Operation::Delete)=>{
                Ok::<CategoryWrite,String>(CategoryWrite{
                    action:"delete_category",
                    data:json!({"categoryId":current.id}),
                })
            }
            None=>{
                if !self.rename_dirty(cats){return Err("저장할 분류 변경사항이 없습니다.".into());}
                Ok::<CategoryWrite,String>(CategoryWrite{
                    action:"change_category",
                    data:json!({
                        "catalogGroup":is_root(&current.id),
                        "categoryId":current.id,
                        "name":self.name.trim(),
                        "parentId":if current.parent.is_empty(){
                            Value::Null
                        }else{json!(current.parent)},
                    }),
                })
            }
        }?;
        if let Some(token)=self.expected_scope.as_ref(){request.data["expectedScope"]=json!(token);}
        Ok(request)
    }
    pub fn on_saved(&mut self,kind:&str,catalog:&Value)->&'static str{
        self.expected_scope=Some(bando_data_access::management_scope_token(catalog,"categories"));
        if kind=="change_category"&&self.new_group.take().is_some(){
            self.error=None;
            self.invalidate_map_cache();
            return "상품군을 추가했습니다.";
        }
        if kind=="change_category"&&self.folder_confirmation.take().is_some(){
            self.error=None;self.invalidate_map_cache();
            return "분류 위치를 변경했습니다.";
        }
        let success=match (kind,self.operation){
            ("delete_category",_)=>"빈 분류를 삭제했습니다.",
            ("change_category",Some(Operation::Add))=>"하위 분류를 추가했습니다.",
            ("change_category",Some(Operation::Move))=>"분류 위치를 변경했습니다.",
            _=>"분류 이름을 변경했습니다.",
        };
        let cats=categories(catalog);
        if kind=="delete_category"{
            self.selected=self.delete_parent.take()
                .unwrap_or_else(||first_root(&cats));
            self.editor=false;
        } else if self.operation.is_none() {
            self.editor=false;
        }
        let operation_was_open=self.operation.is_some();
        self.operation=None;
        self.confirm=None;
        // React keeps the inline rename draft when an unrelated add/move
        // operation succeeds; it must not be silently overwritten by refresh.
        if !operation_was_open || kind=="delete_category"{
            self.name=self.current(&cats).map(|c|c.name).unwrap_or_default();
        }
        self.new_name.clear();
        self.transfer=false;
        self.error=None;
        if let Some(next)=self.after_save.take(){
            self.apply_confirm(next,&cats);
        }
        success
    }
    fn apply_confirm(&mut self,intent:Confirm,cats:&[Category]){
        match intent{
            Confirm::CloseEditor=>{
                self.editor=false;
                self.name=self.current(cats).map(|c|c.name).unwrap_or_default();
            }
            Confirm::CloseOperation=>{
                // React closeOperation discards only the operation draft.
                // Do not erase an unrelated unsaved inline rename.
                self.operation=None;
                self.new_name.clear();
                self.target.clear();
                self.transfer=false;
            }
            Confirm::SwitchTab=>{
                self.clear_for_leave();
                self.switch_to_list=true;
            }
            Confirm::GlobalLeave=>{
                self.clear_for_leave();
                self.global_leave_approved=true;
            }
        }
        self.confirm=None;
    }
    pub(crate) fn reset_navigation(&mut self){
        self.folder_drop=None;self.folder_confirmation=None;
        self.product_selection.clear();
        self.drag_hover=Default::default();
        let epoch=self.scroll_epoch.wrapping_add(1);
        self.selected.clear();
        self.expanded.clear();
        self.initial_roots_expanded=false;
        self.query.clear();self.focused=false;self.focus=Default::default();
        self.scroll_epoch=epoch;self.focus.scroll_epoch=epoch;self.tree_motion=None;self.nav_motion=None;self.mode_motion=None;self.scroll_to=None;
        self.invalidate_map_cache();
    }
    pub(crate) fn invalidate_map_cache(&mut self){self.map_cache=None;self.node_cache.invalidate();}
    fn map_index(&mut self,cats:&[Category],catalog:&Value)->std::sync::Arc<CategoryMapIndex>{
        let Some(revision)=catalog["revision"].as_u64()else{
            return std::sync::Arc::new(CategoryMapIndex::new(cats,catalog,&self.query));
        };
        if let Some((cached,query,index))=&mut self.map_cache{
            if *cached==revision{
                if *query!=self.query{
                    let mut updated=index.as_ref().clone();
                    updated.visible=CategoryMapIndex::visibility(cats,&self.query);
                    *index=std::sync::Arc::new(updated);
                    query.clone_from(&self.query);
                }
                return std::sync::Arc::clone(index);
            }
        }
        let index=std::sync::Arc::new(CategoryMapIndex::new(cats,catalog,&self.query));
        self.map_cache=Some((revision,self.query.clone(),std::sync::Arc::clone(&index)));
        index
    }
    fn select_map(&mut self,cats:&[Category],target:&str,now:f64,animate:bool){
        if self.selected==target{return;}
        self.nav_motion=if animate{
            let from=path(cats,&self.selected).into_iter().map(|c|c.id).collect::<Vec<_>>();
            let to=path(cats,target).into_iter().map(|c|c.id).collect::<Vec<_>>();
            let reverse=from.starts_with(&to);
            let depth=if reverse{from.len().saturating_sub(to.len())}else{1};
            Some(NavMotion{from,started:now,duration:ui_effects::category_motion_ms(depth)/1000.0})
        }else{None};
        self.selected=target.to_owned();
        self.name=self.current(cats).map(|c|c.name).unwrap_or_default();
    }
    fn start_fold(&mut self,id:&str,opening:bool,now:f64,depth:usize,animate:bool){
        if opening{self.expanded.insert(id.to_owned());}else{self.expanded.remove(id);}
        self.tree_motion=animate.then(||TreeMotion{id:id.to_owned(),opening,started:now,duration:ui_effects::category_motion_ms(depth)/1000.0});
    }
    fn visible_descendants(&self,cats:&[Category],index:&CategoryMapIndex,id:&str,seen:&mut HashSet<String>)->usize{
        if !seen.insert(id.to_owned()){return 0;}
        index.products(id).len()+index.branches(id).iter().filter(|&&i|index.shows(&cats[i].id)).map(|&i|{
            let child=&cats[i];
            1+if self.expanded.contains(&child.id){self.visible_descendants(cats,index,&child.id,seen)}else{0}
        }).sum::<usize>()
    }
    fn node(&mut self,ui:&mut Ui,cats:&[Category],index:&CategoryMapIndex,
        item:&Category,depth:usize,ancestor_guides:&[bool],is_last:bool,ancestors:&mut HashSet<String>,product_enabled:bool,move_enabled:bool){
        if !ancestors.insert(item.id.clone()){return;}
        if !index.shows(&item.id){ancestors.remove(&item.id);return;}
        let branches=index.branches(&item.id);
        let products=index.products(&item.id);
        let has_children=!branches.is_empty()||!products.is_empty();
        let open=self.expanded.contains(&item.id)||!self.query.trim().is_empty();
        let motion=self.tree_motion.clone().filter(|m|m.id==item.id);
        let locked=self.tree_motion.is_some()||self.nav_motion.is_some()||self.mode_motion.is_some();
        let count=index.total(&item.id);
        let origin=match root_origin_label(cats,item){Some(label)=>format!("{label} / "),None=>String::new()};
        let summary=if branches.is_empty(){
            format!("({origin}상품 {count})")
        }else{
            format!("({origin}상품 {count} / 하위 분류 {})",branches.len())
        };
        let folder_enabled=product_enabled&&!locked;
        let response=ui.push_id(("category-folder",&item.id),|row|
            category_tree::draggable_folder_row(row,category_tree::CategoryTreeRow{
                name:&item.name,summary:&summary,depth,ancestor_guides,is_last,
                root:is_root(&item.id),has_children,open,
                selected:self.selected==item.id,
            },&item.id,&item.parent,folder_enabled,move_enabled&&index.active_folders.contains(&item.id)&&!is_root(&item.id))
        ).inner;
        #[cfg(test)]
        if item.id.starts_with("geometry-cat-"){
            crate::ui_test_support::record("catalog data row",response.rect);
        }
        if self.scroll_to.as_deref()==Some(item.id.as_str()){
            response.scroll_to_me(None);self.scroll_to=None;
        }
        let allow_drop=move_enabled&&product_enabled&&!locked&&item.active;
        if let Some(request)=category_tree::folder_drop_target(ui,&response,&item.id,
            allow_drop&&index.active_folders.contains(&item.id),|id|ancestors.contains(id)){
            self.folder_drop=Some(request);
        }else if let Some(request)=category_tree::product_drop_target(ui,&response,&item.id,allow_drop){
            self.product_move=Some(request);
        }else if self.drag_hover.observe(ui,&response,&item.id,allow_drop&&has_children&&!open,
            index.active_folders.contains(&item.id),|id|ancestors.contains(id)){
            // Expand without a disabling fold animation. Both native
            // drag payload kinds must remain active across the change.
            self.expanded.insert(item.id.clone());
            ui.ctx().request_repaint();
        }
        if response.clicked()&&folder_enabled&&self.product_move.is_none()&&self.folder_drop.is_none(){
            self.select_map(cats,&item.id,ui.input(|i|i.time),ui_effects::full_motion(ui.ctx()));
            ui.ctx().request_repaint();
            if has_children && self.query.trim().is_empty(){
                self.start_fold(&item.id,!open,ui.input(|i|i.time),1,ui_effects::full_motion(ui.ctx()));
                ui.ctx().request_repaint();
            }
        }
        if open||motion.is_some() {
            let visible_children=branches.iter()
                .copied().filter(|&child|index.shows(&cats[child].id))
                .collect::<Vec<_>>();
            let mut child_guides=ancestor_guides.to_vec();
            if depth>0{child_guides.push(!is_last);}
            let draw=|this:&mut Self,rows:&mut Ui,ancestors:&mut HashSet<String>|{
                for (position,&child) in visible_children.iter().enumerate(){
                    this.node(rows,cats,index,&cats[child],depth+1,&child_guides,
                        position+1==visible_children.len()&&products.is_empty(),ancestors,product_enabled,move_enabled);
                }
                for (position,(id,name)) in products.iter().enumerate(){
                    let enabled=product_enabled&&!locked&&!id.is_empty();
                    let response=rows.push_id(("category-product",&item.id,id),|row|
                        category_tree::product_tree_row(row,name,depth+1,&child_guides,
                            position+1==products.len(),enabled,move_enabled,this.product_selection.contains(id))).inner;
                    category_tree::start_product_drag(rows,&response,id,name,&item.id,enabled&&move_enabled,&this.product_selection);
                    if response.clicked(){
                        if move_enabled&&rows.input(|i|i.modifiers.ctrl){this.product_selection.toggle(id,&item.id);}
                        else{this.product_selection.clear();this.product_request=Some(id.clone());}
                    }
                }
            };
            if let Some(m)=motion{
                let t=m.progress(ui.input(|i|i.time));let fraction=if m.opening{t}else{1.0-t};
                let full=self.visible_descendants(cats,index,&item.id,&mut HashSet::new()) as f32*theme::CATALOG_TREE_ROW_HEIGHT;
                let (slot,_)=ui.shared_allocate_exact_size(Vec2::new(ui.available_width(),full*fraction),Sense::hover());
                let mut child=ui.new_child(egui::UiBuilder::new().id_salt(("animated-category",item.id.as_str()))
                    .aligned_max_rect(crate::ui_layout::geometry::aligned_rect(Rect::from_min_size(slot.min,Vec2::new(slot.width(),full))))
                    .layout(Layout::top_down(Align::Min)).disabled());
                child.restrict_shared_clip(slot.intersect(ui.clip_rect()));
                child.set_opacity(fraction);
                crate::category_tree::configure_tree_rows(&mut child);
                draw(self,&mut child,ancestors);
            }else{draw(self,ui,ancestors);}
        }
        ancestors.remove(&item.id);
    }
    /// Only action controls remain from the former title row. Both wide and
    /// narrow layouts render the same actions with the approved button roles.
    fn map_toolbar_actions(
        &mut self,actions:&mut Ui,cats:&[Category],catalog:&Value,
        editable:bool,busy:bool
    ){
        if crate::button::action(actions,"+ 상품군 추가",theme::ButtonRole::Standard,
            editable&&!busy && !self.editor && self.operation.is_none()).clicked(){
            self.expected_scope=Some(bando_data_access::management_scope_token(catalog,"categories"));
            self.new_group=Some(String::new());
            self.error=None;
        }
        if crate::button::action(actions,"+ 하위 분류 추가",
            theme::ButtonRole::Primary,editable&&!busy &&
                self.current(cats).is_some_and(|c|can_add_child(cats,catalog,&c.id))).clicked(){
            self.begin_operation(cats,catalog,Operation::Add);
        }
        if crate::button::action(actions,"선택 분류 편집",
            theme::ButtonRole::Standard,!busy &&
                self.current(cats).is_some()).clicked(){
            if let Some(current)=self.current(cats){
                self.name=current.name;
                self.editor=true;
                self.expected_scope=Some(bando_data_access::management_scope_token(catalog,"categories"));
            }
        }
        // This toolbar flows right-to-left: the checkbox is immediately
        // left of Edit, and uses the same shared control as other screens.
        let mut focused=self.mode_motion.as_ref().map(|m|m.target).unwrap_or(self.focused);
        if crate::checkbox::checkbox(actions,&mut focused,"집중 탐색",!busy).changed(){
            let depth=path(cats,&self.selected).len();
            self.mode_motion=Some(ModeMotion{target:focused,started:actions.input(|i|i.time),
                duration:if ui_effects::full_motion(actions.ctx()){ui_effects::category_motion_ms(depth)/1000.0}else{0.0}});
            actions.ctx().request_repaint();
        }
    }
    pub fn show_page(&mut self,ui:&mut Ui,catalog:&Value,editable:bool,busy:bool){
        self.product_request=None;
        self.product_move=None;
        self.folder_drop=None;
        self.drag_hover.begin_frame();
        if !busy&&ui.input(|i|i.key_pressed(egui::Key::Escape)){self.product_selection.clear();}
        let revision=catalog["revision"].as_u64();
        if revision.is_none(){self.node_cache.invalidate();}
        let projection=self.node_cache.get(revision,||{
            let cats=categories(catalog);
            let nodes=cats.iter().map(|c|category_dropdown::CategoryNode{
                id:c.id.clone(),name:c.name.clone(),parent:c.parent.clone()
            }).collect::<Vec<_>>();
            (cats,nodes)
        });
        let cats=&projection.0;
        // Preserve the initial expanded roots without reopening a user-collapsed branch.
        if !self.initial_roots_expanded{
            self.expanded.extend(cats.iter().filter(|c|is_root(&c.id)&&c.parent.is_empty()).map(|c|c.id.clone()));
            self.initial_roots_expanded=!self.expanded.is_empty();
        }
        if !ui_effects::full_motion(ui.ctx()){
            self.tree_motion=None;
            self.nav_motion=None;
            if self.focused&&self.focus.moving(){
                self.focus.finish_motion();
                self.selected=self.focus.path.last().cloned().unwrap_or_default();
                self.name=self.current(cats).map(|c|c.name).unwrap_or_default();
                self.query=self.focus.search.clone();
            }
            if let Some(motion)=self.mode_motion.as_mut(){motion.duration=0.0;}
        }
        if !self.selected.is_empty()&&!cats.iter().any(|c|c.id==self.selected){self.selected=first_root(cats);}
        if let Some(m)=&self.tree_motion{
            if ui.input(|i|i.time)>=m.started+m.duration{self.tree_motion=None;}
            else{ui.ctx().request_repaint();}
        }
        if let Some(n)=&self.nav_motion{
            if ui.input(|i|i.time)>=n.started+n.duration{self.nav_motion=None;}
            else{ui.ctx().request_repaint();}
        }
        let busy=busy||self.tree_motion.is_some()||self.nav_motion.is_some()||self.focus.moving()||self.mode_motion.is_some();
        let card_min_height=crate::card::management_primary_card_min_inner_height(
            ui,theme::SECTION_PADDING
        );
        crate::card::measured_management_section_card(ui,|panel|{
            crate::card::fill_management_primary_card(panel,card_min_height);
            // No vacated heading or help-text rows. Reserve one 36pt
            // search-and-actions toolbar, exactly as the management master.
            crate::category_tree::configure_tree_rows(panel);
            crate::ui_layout::management_toolbar_pair(panel,crate::ui_layout::ToolbarRole::Category,|slot,part|match part{
                crate::ui_layout::ToolbarPart::Search=>{
                    let width=theme::CATALOG_SEARCH_WIDTH.min(slot.available_width());
                    slot.add_enabled_ui(!busy,|search|crate::input::management_search_field(
                        search,&mut self.query,width,"카테고리 이름 또는 전체 경로 검색"));
                }
                crate::ui_layout::ToolbarPart::Actions=>self.map_toolbar_actions(slot,&cats,catalog,editable,busy),
            });
            // The search/actions toolbar and navigation each own one fixed row.
            // Use the same symmetric structural divider on both sides of navigation.
            crate::ui_primitives::section_divider(panel);
            // The mode switch and path both use the existing shared controls.
            let nodes=&projection.1;
            let node_index=category_dropdown::tree_index(&nodes);
            let busy=busy||self.mode_motion.is_some();
            if let Some(motion)=self.mode_motion.clone(){
                let (focused,alpha,done)=motion.phase(panel.input(|i|i.time));
                if focused!=self.focused{
                    self.focused=focused;
                    if focused{
                        category_dropdown::navigate(&mut self.focus,category_dropdown::chain(&node_index,&self.selected));
                        self.focus.search=self.query.clone();
                    }else{
                        for ancestor in path(&cats,&self.selected){self.expanded.insert(ancestor.id);}
                        self.scroll_to=Some(self.selected.clone());
                    }
                }
                panel.set_opacity(alpha);
                if done{self.mode_motion=None;}
                panel.ctx().request_repaint();
            }
            if self.focused{
                let index=self.map_index(&cats,catalog);
                if !self.focus.moving(){
                    let current=category_dropdown::chain(&node_index,&self.selected);
                    if self.focus.path!=current{category_dropdown::navigate(&mut self.focus,current);}
                    self.focus.search=self.query.clone();
                }
                let height=(panel.available_height()-theme::CATEGORY_EXPLORER_CRUMB_HEIGHT-theme::SECTION_DIVIDER_HEIGHT)
                    .max(theme::CATALOG_TREE_ROW_HEIGHT);
                let search_focused=panel.ctx().memory(|mem|mem.focused().is_some());
                let (request,product_move,folder_move)=category_dropdown::explorer_body(panel,&nodes,&node_index,&mut self.focus,
                    !busy,height,search_focused,Some(&index.totals),Some(&index.products),editable,
                    Some(&mut self.drag_hover),Some(&mut self.product_selection),Some(index.active_folders.as_ref()));
                self.product_request=request;
                self.product_move=product_move;
                self.folder_drop=folder_move;
                if !self.focus.moving(){
                    let new=self.focus.path.last().cloned().unwrap_or_default();
                    if self.selected!=new{
                        self.selected=new;
                        self.name=self.current(&cats).map(|c|c.name).unwrap_or_default();
                    }
                    self.query=self.focus.search.clone();
                }
            }else{
                let current=category_dropdown::chain(&node_index,&self.selected);
                let now=panel.input(|i|i.time);
                let (nav_path,alpha)=if let Some(n)=&self.nav_motion{
                    let t=ui_effects::progress(now,n.started,n.duration);
                    if t<0.5{(n.from.clone(),1.0-t*2.0)}
                    else{(current.clone(),(t-0.5)*2.0)}
                }else{(current.clone(),1.0)};
                if let Some(target)=category_dropdown::category_path_row(panel,&node_index,
                    &nav_path,!busy&&self.nav_motion.is_none(),alpha){
                    let depth=current.len().saturating_sub(target.len());
                    let branch=current.get(target.len()).cloned();
                    self.select_map(&cats,target.last().map(String::as_str).unwrap_or(""),now,ui_effects::full_motion(panel.ctx()));
                    panel.ctx().request_repaint();
                    self.query.clear();
                    for ancestor in &target{self.expanded.insert(ancestor.clone());}
                    if let Some(branch)=branch{
                        if self.expanded.contains(&branch){self.start_fold(&branch,false,panel.input(|i|i.time),depth,ui_effects::full_motion(panel.ctx()));}
                    }
                    self.scroll_to=Some(self.selected.clone());
                }
            // The same structural divider as Reception and management tables.
            crate::ui_primitives::section_divider(panel);
            let index=self.map_index(&cats,catalog);
            let viewport=Vec2::new(panel.available_width(),
                panel.available_height().max(theme::CATALOG_TREE_ROW_HEIGHT));
            crate::ui_layout::fixed_row(panel,viewport,Layout::top_down(Align::Min),|pane|{
                let output=crate::scrollbar::scroll_area(crate::scrollbar::ScrollAxes::Vertical)
                .id_salt(("category-map-tree",self.scroll_epoch))
                .auto_shrink([false,false])
                .max_height(viewport.y)
                .show(pane,|tree|{
                    // Adjacent rows must touch so parent/child guide lines
                    // form one continuous tree rather than broken dashes.
                    crate::category_tree::configure_tree_rows(tree);
                    let root=category_tree::category_tree_row(tree,category_tree::CategoryTreeRow{
                        name:"전체",summary:"",depth:0,ancestor_guides:&[],is_last:true,
                        root:true,has_children:true,open:true,selected:self.selected.is_empty(),
                    });
                    if root.clicked()&&!busy{
                        self.select_map(&cats,"",tree.input(|i|i.time),ui_effects::full_motion(tree.ctx()));tree.ctx().request_repaint();
                    }
                    if self.scroll_to.as_deref()==Some(""){root.scroll_to_me(Some(Align::Min));self.scroll_to=None;}
                    let roots=cats.iter().filter(|c|is_root(&c.id)&&c.parent.is_empty())
                        .filter(|c|index.shows(&c.id)).collect::<Vec<_>>();
                    for (i,current) in roots.iter().enumerate(){
                        self.node(tree,&cats,&index,current,1,&[],i+1==roots.len(),&mut HashSet::new(),!busy,editable);
                    }
                    let legacy=cats.iter().filter(|c|c.parent.is_empty()&&!is_root(&c.id))
                        .cloned().collect::<Vec<_>>();
                    if !legacy.is_empty(){
                        tree.add_space(theme::SPACE_12);
                        tree.label(typography::subsection_heading(
                            &format!("상위 분류 소속 확인 ({})",legacy.len())
                        ));
                        for row in &legacy{
                            self.node(tree,&cats,&index,row,0,&[],true,&mut HashSet::new(),!busy,editable);
                        }
                    }
                });
                crate::scrollbar::track_native(pane,&output);
            });
            }
        });
        self.drag_hover.end_frame();
        if editable&&!busy&&!self.has_overlay(){
            category_tree::paint_drag_preview(ui);
            if let Some(request)=self.folder_drop.take(){
                self.folder_confirmation=folder_confirmation(cats,catalog,request);
                if self.folder_confirmation.is_none(){self.error=Some("이 분류는 이동할 수 없습니다. 다른 분류를 선택해 주세요.".into());}
                ui.ctx().request_repaint();
            }
        }
    }
    fn show_folder_confirmation(&mut self,ctx:&Context,work_area:Rect,catalog:&Value,editable:bool,busy:bool)->Option<CategoryWrite>{
        let pending=self.folder_confirmation.as_mut()?;
        let cats=categories(catalog);
        let needs_category=pending.target_products>0;
        let title=if needs_category{"새 하위 분류 생성 및 이동 확인"}else{"분류 이동 확인"};
        let stale=pending.scope!=bando_data_access::management_scope_token(catalog,"categories");
        let mut cancel=false;
        let mut submit=false;
        crate::popup::modal_backdrop(ctx,"category-folder-move-dim",false);
        crate::popup::show_decision_window(ctx,title,"category-folder-move-confirm",work_area,|modal|{
            crate::popup::decision_workspace(modal,|decision|{
                cancel=decision.header(title,"취소",!busy);
                decision.body(|body|{
                    let label_width=crate::popup::measured_form_label_width(body.ctx(),["현재 경로","이동 후 경로","새 분류 이름"],false);
                    crate::popup::measured_form_grid(body,label_width,60.0,|body|{
                    body.label(typography::body("이 분류와 하위 분류를 함께 이동합니다. 연결된 상품은 유지되며 카테고리 경로가 변경됩니다."));
                    crate::ui_primitives::section_divider(body);
                    crate::popup::modal_labeled_row(body,"현재 경로",|line|{
                        line.label(typography::body(&pending.before_path));
                    });
                    crate::popup::modal_labeled_row(body,"이동 후 경로",|line|{
                        line.label(typography::body(&pending.after_path));
                    });
                    crate::ui_primitives::section_divider(body);
                    body.label(typography::body(&format!("하위 분류 {}개 / 연결 상품 {}개",pending.folders,pending.products)));
                    if needs_category{
                        crate::ui_primitives::section_divider(body);
                        product_category_creation_fields(body,pending.target_products,&mut pending.new_product_category,editable&&!busy&&!stale);
                    }
                    crate::floating_notice::section(body.ctx(),"category.folder.move",body.clip_rect());
                    let notice=if stale{Some("분류 또는 상품 소속이 변경되었습니다. 취소한 뒤 다시 이동해 주세요.")}else{self.error.as_deref()};
                    crate::floating_notice::sync(body.ctx(),"category.folder.move.error","category.folder.move",crate::floating_notice::Tone::Error,notice);
                    });
                });
                decision.actions(|right|{
                    let valid=!needs_category||valid_product_category_name(&cats,&pending.request.target,&pending.name,&pending.new_product_category);
                    submit=crate::button::action(right,if needs_category{"분류 생성 및 이동"}else{"위치 변경"},theme::ButtonRole::Primary,
                        editable&&!busy&&!stale&&valid).clicked();
                });
            });
        });
        if cancel||(!busy&&ctx.input(|i|i.key_pressed(egui::Key::Escape))){
            self.folder_confirmation=None;self.error=None;return None;
        }
        if submit{
            let mut write=category_move_write(&pending.request.id,&pending.name,&pending.request.target);
            write.data["expectedScope"]=json!(pending.scope);
            if needs_category{
                write.data["newProductCategoryName"]=json!(pending.new_product_category.trim());
            }
            return Some(write);
        }
        None
    }
    pub fn show_overlays(&mut self,ctx:&Context,work_area:Rect,
        catalog:&Value,editable:bool,busy:bool)->Option<CategoryWrite>{
        if self.folder_confirmation.is_some(){
            return self.show_folder_confirmation(ctx,work_area,catalog,editable,busy);
        }
        if let Some(name)=self.new_group.as_mut(){
            let mut close=false;
            let mut save=false;
            crate::popup::modal_backdrop(ctx,"catalog-group-add-dim",false);
            crate::popup::show_decision_window(ctx,"상품군 추가","catalog-group-add",work_area,|modal|{
                crate::popup::decision_workspace(modal,|decision|{
                    close=decision.header("상품군 추가","취소",!busy);
                    decision.body(|body|{
                        let width=body.available_width().max(1.0);
                        body.add_enabled_ui(editable&&!busy,|input|{
                            crate::input::flexible_text_field(input,name,width,"상품군 이름");
                        });
                        if let Some(error)=self.error.as_deref(){body.label(typography::body(error));}
                    });
                    decision.actions(|row|{
                        save=crate::button::action(row,"상품군 추가",theme::ButtonRole::Primary,
                            editable&&!busy&&!name.trim().is_empty()).clicked();
                    });
                });
            });
            if save{
                return Some(CategoryWrite{action:"change_category",data:json!({
                    "catalogGroup":true,"categoryId":"","name":name.trim(),"expectedScope":self.expected_scope
                })});
            }
            if close{self.new_group=None;}
            return None;
        }
        let cats=categories(catalog);
        let mut write=None;
        if self.editor{
            let nested_dialog=self.operation.is_some()||self.confirm.is_some();
            crate::popup::modal_backdrop(ctx,"category-editor-dim",false);
            // The category editor uses the same centered, Kakao-safe modal
            // geometry as other native dialogs, not a right-side drawer.
            crate::popup::bounded_modal_window(ctx,"선택 분류 편집","native-category-editor",work_area,theme::MODAL_DECISION_MAX_WIDTH)
                .show(ctx,|modal|{

                    crate::popup::modal_flow_workspace(modal,|workspace|{
                        if workspace.header("선택 분류 편집","취소",!busy&&!nested_dialog
                        ){
                            self.request_close_editor(&cats);
                        }
                        // Fixed compact form: context heading, two metadata lines,
                        // divider, two controls and the existing status slot.
                        let body_height=crate::popup::modal_editor_body_max_height(work_area.height())
                            .min(4.0*typography::METADATA_LINE_HEIGHT
                                +2.0*theme::INPUT_HEIGHT+theme::SECTION_DIVIDER_HEIGHT
                                +theme::SPACE_12+6.0*theme::SPACING);
                        workspace.body_region(|host|crate::ui_layout::fixed_result_viewport(
                            host,"native-category-editor-fields",body_height,|scroll|{
                                crate::popup::modal_form_row_spacing(scroll);
                                scroll.add_enabled_ui(!nested_dialog,|body|{
                                if let Some(current)=self.current(&cats){
                                    let name_display=typography::fit_category_path(
                                        body,&current.name,
                                        (body.available_width()-theme::CATEGORY_PARENT_ACTION_RESERVE_WIDTH)
                                            .max(0.0),
                                        typography::CategoryPathFont::Subsection
                                    );
                                    let name_response=body.add(crate::ui_primitives::label_for_explicit_tooltip(
                                        typography::subsection_heading(&name_display)
                                    ));
                                    crate::ui_primitives::overflow_tooltip(name_response,name_display!=current.name,&current.name);
                                    let breadcrumb=path_text(&cats,&current.id);
                                    let visible=typography::fit_category_path(
                                        body,&breadcrumb,body.available_width(),
                                        typography::CategoryPathFont::Metadata
                                    );
                                    let breadcrumb_response=body.add(crate::ui_primitives::label_for_explicit_tooltip(typography::caption(&visible)));
                                    crate::ui_primitives::overflow_tooltip(breadcrumb_response,visible!=breadcrumb,&breadcrumb);
                                    // Compact context for an editor, not KPI cards.
                                    // Keep a single divider between context and fields.
                                    body.label(typography::caption(&format!(
                                        "직접 연결 상품 {}개 / 하위 분류 {}개",
                                        direct_count(catalog,&current.id),
                                        children(&cats,&current.id).len()
                                    )));
                                    crate::ui_primitives::section_divider(body);
                                    let label_width=crate::popup::measured_form_label_width(body.ctx(),["분류 이름","상위 분류"],false);
                                    crate::popup::measured_form_grid(body,label_width,60.0,|body|{
                                    crate::popup::modal_labeled_row(body,"분류 이름",|row|{
                                        row.add_enabled_ui(
                                            editable && !busy,
                                            |field_ui|{
                                                let input_width=field_ui.available_width().max(1.0);
                                                crate::input::flexible_text_field(
                                                    field_ui,&mut self.name,input_width,"분류 이름"
                                                );
                                            }
                                        );
                                    });
                                    body.add_space(theme::SPACE_12);
                                    crate::popup::modal_labeled_row(body,"상위 분류",|location|{
                                        // Align category text to the button's vertical
                                        // center; keep them adjacent at a shared 8pt gap.
                                        crate::ui_layout::apply_spacing_role(location,crate::ui_layout::SpacingRole::Toolbar);
                                        let parent_label=if current.parent.is_empty(){
                                            if is_root(&current.id){
                                                "최상위".to_owned()
                                            }else{"소속 확인 필요".to_owned()}
                                        }else{path_text(&cats,&current.parent)};
                                        let name_width=(location.available_width()-
                                            theme::CATEGORY_PARENT_ACTION_RESERVE_WIDTH)
                                            .max(0.0);
                                        let visible=typography::fit_category_path(
                                            location,&parent_label,name_width,
                                            typography::CategoryPathFont::Body
                                        );
                                        let galley=typography::category_tree_name_galley(
                                            location,&visible,false
                                        );
                                        let (text_rect,text_response)=location.shared_allocate_exact_size(
                                            Vec2::new(galley.size().x.min(name_width),
                                                theme::ACTION_STANDARD_HEIGHT),
                                            Sense::hover()
                                        );
                                        location.painter().with_shared_clip(text_rect).galley(
                                            egui::pos2(text_rect.left(),
                                                text_rect.center().y-galley.size().y/2.0),
                                            galley,theme::text_ink(theme::TextRole::Value,theme::TextState::Normal)
                                        );
                                        crate::ui_primitives::overflow_tooltip(text_response,visible!=parent_label,&parent_label);
                                        if crate::button::action(location,"위치 변경",
                                            theme::ButtonRole::Standard,
                                            editable&&!busy&&!is_root(&current.id)
                                        ).clicked(){
                                            self.begin_operation(&cats,catalog,Operation::Move);
                                        }
                                    });
                                    });
                                    let legacy_notice=(!is_root(&current.id)
                                        &&current.parent.is_empty()).then_some(
                                        "현재 최상위로 남아 있는 기존 분류입니다. 상품군 아래로 옮기면 기존 분류 ID와 상품 연결은 유지됩니다."
                                    );
                                    crate::ui_layout::management_status_line(body,legacy_notice,legacy_notice,false);
                                }
                            });
                        }));
                        // The footer stays visible independently of form length.
                        // Capture intent before calling the existing state machine.
                        let can_delete=self.current(&cats).is_some_and(|cur|{
                            !is_root(&cur.id)
                                &&children(&cats,&cur.id).is_empty()
                                &&direct_link_count(catalog,&cur.id)==0
                        });
                        let can_save=self.current(&cats).is_some()
                            &&self.rename_dirty(&cats);
                        let mut request_delete=false;
                        let mut request_save=false;
                        workspace.footer(|left|{
                                request_delete=crate::button::action(left,"분류 삭제",
                                    theme::ButtonRole::Danger,
                                    editable&&!busy&&!nested_dialog&&can_delete
                                ).clicked();
                            },
                            |right|{
                                request_save=crate::button::action(right,"변경사항 저장",
                                    theme::ButtonRole::Primary,
                                    editable&&!busy&&!nested_dialog&&can_save
                                ).clicked();
                            }
                        );
                        if request_delete {
                            self.begin_operation(&cats,catalog,Operation::Delete);
                        }
                        if request_save {
                            match self.write_request(&cats,catalog){
                                Ok(req)=>write=Some(req),
                                Err(e)=>self.error=Some(e),
                            }
                        }
                    });
                });
        }
        if let Some(operation)=self.operation{
            let mut cancel=false;
            let mut submit=false;
            crate::popup::modal_backdrop(ctx,"category-operation-dim",self.editor);
            let title=match operation {
                Operation::Add=>"하위 카테고리 추가",
                Operation::Move=>"상위 카테고리 변경",
                Operation::Delete=>"분류 삭제 확인",
            };
            if operation==Operation::Delete{
                let decision=crate::popup::show_delete_confirmation(
                    ctx,work_area,"category-operation-modal",title,"분류 삭제",
                    !busy,editable&&!busy,crate::popup::DeleteBody::Plain,|modal|{
                        if let Some(current)=self.current(&cats){
                            modal.label(typography::body(&format!(
                                "{} 분류를 삭제할까요? 상품과 하위 분류가 없어야 삭제할 수 있습니다.",current.name
                            )));
                        }
                    }
                );
                cancel=decision==crate::popup::ConfirmDecision::Cancel;
                submit=decision==crate::popup::ConfirmDecision::Confirm;
            }else{
            crate::popup::show_decision_window(ctx,title,"category-operation-modal",work_area,|modal|{
                    crate::popup::decision_workspace(modal,|decision|{
                        cancel=decision.header(title,"취소",!busy);
                        decision.body(|modal|{
                            let label_width=crate::popup::measured_form_label_width(modal.ctx(),match operation{Operation::Add=>["생성 위치","새 분류 이름"],_=>["상위 분류","새 분류 이름"]},false);
                            crate::popup::measured_form_grid(modal,label_width,60.0,|modal|{
                            if let Some(current)=self.current(&cats){
                                match operation{
                                    Operation::Add=>{
                                        // Freight composition reference: identify the
                                        // target first, then group the actual input,
                                        // and keep the mandatory consent as its own
                                        // clearly separated information block.
                                        let location_path=path_text(&cats,&current.id);
                                        crate::popup::modal_labeled_row(
                                            modal,"생성 위치",|line|{
                                                let path_width=line.available_width().max(1.0);
                                                let visible=typography::fit_category_path(
                                                    line,&location_path,path_width,
                                                    typography::CategoryPathFont::Body
                                                );
                                                let response=line.shared_add_sized(
                                                    [path_width,theme::INPUT_HEIGHT],
                                                    crate::ui_primitives::truncated_label_for_explicit_tooltip(typography::body(&visible))
                                                );
                                                crate::ui_primitives::overflow_tooltip(response,visible!=location_path,&location_path);
                                            }
                                        );
                                        crate::ui_primitives::section_divider(modal);
                                        crate::popup::modal_labeled_row(
                                            modal,"새 분류 이름",|line|{
                                                let input_width=line.available_width().max(1.0);
                                                crate::input::flexible_text_field(
                                                    line,&mut self.new_name,input_width,
                                                    "새 하위 분류 이름"
                                                );
                                            }
                                        );
                                        let count=direct_placement_count(&cats,catalog,&current.id);
                                        if count>0{
                                            modal.add_space(theme::SPACE_12);
                                            crate::popup::modal_nested_role_frame(crate::popup::ModalNestedRole::Standard).show(modal,|notice|{
                                                let transfer_label=format!("직접 연결된 상품 {count}개를 새 하위 분류로 이전하는 데 동의합니다.");
                                                crate::checkbox::checkbox(
                                                    notice,&mut self.transfer,&transfer_label,true
                                                );
                                            });
                                        }
                                    }
                                    Operation::Move=>{
                                        modal.label(typography::body(
                                            "분류 ID와 기존 상품 연결은 유지하고 상위 분류만 변경합니다."
                                        ));
                                        let choices=cats.iter().filter(|row|{
                                            row.active && row.id!=current.id
                                            && !under(&cats,&row.id,&current.id)
                                            && path(&cats,&row.id).iter().all(|c|c.active)
                                            && can_move_folder(&cats,catalog,&current.id,&row.id)
                                        }).collect::<Vec<_>>();
                                        // A move can only target active categories
                                        // outside the current subtree. Reuse the
                                        // same hierarchical popup without inventing
                                        // an alternative category hierarchy.
                                        let allowed=choices.iter()
                                            .map(|row|row.id.as_str())
                                            .collect::<HashSet<_>>();
                                        let picker_nodes=
                                            category_dropdown::nodes_from_catalog(catalog)
                                            .into_iter()
                                            .filter(|node|allowed.contains(node.id.as_str()))
                                            .collect::<Vec<_>>();
                                        crate::popup::modal_labeled_row(
                                            modal,"상위 분류",|line|{
                                                let picker_width=line.available_width()
                                                    .min(theme::CATEGORY_PATH_PICKER_WIDTH).max(1.0);
                                                category_dropdown::category_dropdown(
                                                    line,&picker_nodes,&mut self.target,
                                                    picker_width,"상위 분류 선택",true,false,true
                                                );
                                            }
                                        );
                                        let count=direct_placement_count(&cats,catalog,&self.target);
                                        if count>0{
                                            crate::ui_primitives::section_divider(modal);
                                            product_category_creation_fields(modal,count,&mut self.new_name,editable&&!busy);
                                        }
                                    }
                                    Operation::Delete=>unreachable!("delete uses shared confirmation"),
                                };
                            }
                            });
                        });
                        decision.actions(|right|{
                            submit=crate::button::action(right,
                                match operation{
                                    Operation::Add=>"분류 생성",
                                    Operation::Move=>"위치 변경",
                                    Operation::Delete=>unreachable!("delete uses shared confirmation"),
                                },
                                theme::ButtonRole::Primary,
                                editable&&!busy && match operation{
                                    Operation::Add=>!self.new_name.trim().is_empty()
                                        &&self.current(&cats).is_some_and(|cur|can_add_child(&cats,catalog,&cur.id)
                                            &&(direct_placement_count(&cats,catalog,&cur.id)==0||self.transfer)),
                                    Operation::Move=>!self.target.is_empty()&&self.current(&cats).is_some_and(|cur|
                                        can_move_folder(&cats,catalog,&cur.id,&self.target)&&(
                                        direct_placement_count(&cats,catalog,&self.target)==0||
                                        valid_product_category_name(&cats,&self.target,&cur.name,&self.new_name))),
                                    Operation::Delete=>false,
                                }
                            ).clicked();
                        });
                    });
                });
            }
            if cancel{self.request_close_operation(&cats);}
            else if submit{
                match self.write_request(&cats,catalog){
                    Ok(req)=>write=Some(req),
                    Err(e)=>self.error=Some(e),
                }
            }
        }
        if let Some(intent)=self.confirm {
            crate::popup::modal_backdrop(ctx,"category-pending-dim",true);
            let decision=crate::popup::show_save_confirmation(
                ctx,work_area,"category-unsaved-confirm","저장하지 않은 카테고리",
                "카테고리 변경사항을 저장할까요?","저장하고 이동",!busy,editable&&!busy
            );
            let cancel=decision==crate::popup::ChangeDecision::Cancel;
            let discard=decision==crate::popup::ChangeDecision::Discard;
            let save=decision==crate::popup::ChangeDecision::Save;
            if cancel{self.confirm=None;}
            else if discard{
                if matches!(intent,Confirm::SwitchTab|Confirm::GlobalLeave){
                    self.discard(&cats);
                }
                self.apply_confirm(intent,&cats);
            }else if save{
                match self.write_request(&cats,catalog){
                    Ok(req)=>{
                        self.after_save=Some(intent);
                        self.confirm=None;
                        write=Some(req);
                    },
                    Err(e)=>self.error=Some(e),
                }
            }
        }
        write
    }
}

#[cfg(test)]
mod modal_layout_contract_tests{
    use super::*;
    #[test]
    fn actual_category_editor_keeps_rects_during_permission_and_busy_changes(){
        use crate::ui_test_support::{test_context,assert_popup_transition_geometry};
        let catalog=json!({"revision":1,"categories":[{"id":"synthetic-child","name":"검증 분류","parentId":ROOTS[0].0,"active":true}],"products":[]});
        let ctx=test_context();
        let work=Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1400.0,900.0));
        let mut manager=CategoryManager::default();
        manager.selected="synthetic-child".into();manager.editor=true;
        manager.name="검증 분류".into();
        assert_popup_transition_geometry(&ctx,work,4,|ctx,phase|{
            manager.show_overlays(ctx,work,&catalog,phase!=1,phase==2);
        });
    }

    #[test]
    fn navigation_reset_clears_cached_map_and_focus(){
        let mut manager=CategoryManager::default();
        manager.focused=true;manager.query="보면대".into();
        let catalog=json!({"revision":1,"products":[]});
        let cats=categories(&catalog);
        let first=manager.map_index(&cats,&catalog);
        let second=manager.map_index(&cats,&catalog);
        assert!(std::sync::Arc::ptr_eq(&first,&second));
        manager.query.clear();
        let changed=manager.map_index(&cats,&catalog);
        assert!(std::sync::Arc::ptr_eq(&first.totals,&changed.totals));
        manager.mode_motion=Some(ModeMotion{target:false,started:0.0,duration:0.45});
        manager.reset_navigation();
        assert!(manager.mode_motion.is_none());
        assert!(!manager.focused);assert!(manager.query.is_empty());
        assert!(manager.map_cache.is_none());
        assert_eq!(manager.scroll_epoch,1);
    }
    #[test]
    fn mode_transition_fades_out_then_in_for_both_directions(){
        for target in [true,false]{
            let m=ModeMotion{target,started:0.0,duration:1.0};
            assert_eq!(m.phase(0.0),(!target,1.0,false));
            assert!(m.phase(0.25).1<1.0);
            assert_eq!(m.phase(0.5),(target,0.0,false));
            assert!(m.phase(0.75).1>0.0);
            assert_eq!(m.phase(1.0),(target,1.0,true));
        }
    }
    #[test]
    fn category_map_focus_switch_is_in_the_shared_trailing_toolbar(){
        let source=include_str!("category_manager.rs");
        let toolbar=source.split("    fn map_toolbar_actions(").nth(1).unwrap()
            .split("    pub fn show_page(").next().unwrap();
        assert!(toolbar.find("선택 분류 편집").unwrap()<toolbar.find("crate::checkbox::checkbox(actions").unwrap());
        let page=source.split("    pub fn show_page(").nth(1).unwrap()
            .split("    pub fn show_overlays(").next().unwrap();
        assert!(!page.contains("crate::checkbox::checkbox("));
        assert!(page.contains("panel.set_opacity(alpha)"));
    }
    #[test]
    fn folder_drag_confirmation_rejects_cycles_roots_and_stale_source_and_counts_subtree(){
        let root="catalog-root:BANDOSTAND";
        let catalog=json!({"revision":1,"categories":[
            {"id":"catalog-root:BANDOMALL","name":"반도몰","parentId":null},
            {"id":"a","name":"원본","parentId":root},
            {"id":"b","name":"하위","parentId":"a"},
            {"id":"c","name":"대상","parentId":root},
            {"id":"d","name":"비활성","parentId":root,"active":false},
            {"id":"e","name":"원본","parentId":"c"},
            {"id":"f","name":"이동 대상","parentId":root}
        ],"products":[
            {"id":"p1","categories":["a","b"]},
            {"id":"p2","categories":["b"]},
            {"id":"p3","categories":["b"],"deletedAt":"2026-01-01"}
        ]});
        let cats=categories(&catalog);
        let prepare=|id:&str,parent:&str,target:&str|folder_confirmation(&cats,&catalog,
            category_tree::FolderMove{id:id.into(),parent:parent.into(),target:target.into()});
        let pending=prepare("a",root,"f").unwrap();
        assert_eq!(pending.folders,1);
        assert_eq!(pending.products,2);
        assert_eq!(pending.before_path,"반도스탠드 > 원본");
        assert_eq!(pending.after_path,"반도스탠드 > 이동 대상 > 원본");
        assert!(prepare("a",root,"a").is_none());
        assert!(prepare("a",root,"b").is_none());
        assert!(prepare("a",root,root).is_none());
        assert!(prepare("a",root,"c").is_none());
        assert!(prepare("a",root,"d").is_none());
        assert!(prepare("a","stale","f").is_none());
        assert!(prepare(root,"","f").is_none());
        assert!(prepare("a",root,"catalog-root:BANDOMALL").is_none());
        let mut manager=CategoryManager::default();
        manager.folder_confirmation=Some(pending);
        assert!(manager.has_overlay());
        assert!(!manager.request_tab_leave(&catalog));
        assert!(!manager.request_global_leave(&catalog));
        manager.clear_for_leave();
        assert!(!manager.has_overlay());
    }
    #[test]
    fn duplicate_root_names_keep_legacy_and_registered_catalogs_distinct(){
        let data=json!({"categories":[{"id":ROOTS[0].0,"name":ROOTS[0].1}],
            "settings":{"businessProfiles":[{"id":"legacy-bandostand","name":ROOTS[0].1}]}});
        let cats=categories(&data);
        assert_eq!(cats.len(),2);
        assert_eq!(root_origin_label(&cats,&cats[0]),Some("기존 상품군"));
        assert_eq!(root_origin_label(&cats,&cats[1]),Some("등록 상품군"));
        assert_eq!(data["categories"].as_array().unwrap().len(),1);
    }

    #[test]
    fn category_map_index_counts_each_product_once_per_ancestor(){
        let cats=categories(&json!({"categories":[
            {"id":"a","name":"악기","parentId":"catalog-root:BANDOSTAND"},
            {"id":"b","name":"보면대","parentId":"a"},
            {"id":"c","name":"접이식","parentId":"b"},
            {"id":"d","name":"고정식","parentId":"b"}
        ]}));
        let catalog=json!({"products":[
            {"id":"p1","categories":["b","c"]},
            {"id":"p2","categories":["c"]},
            {"id":"p3","categories":["d"]},
            {"id":"p4","categories":["c"],"deletedAt":"2026-01-01"},
            {"id":"p5","categories":["d"],"supersededBy":"p6"},
            {"id":"p6","categories":["missing"]},
            {"id":"demo","categories":["c"],"catalog":"DEMO"},
            {"id":"demo-option","categories":["d"],"variants":[{"source":"DEMO"}]}
        ]});
        let index=CategoryMapIndex::new(&cats,&catalog,"");
        for (id,expected) in [
            ("catalog-root:BANDOSTAND",3),
            ("catalog-root:BANDOMALL",0),
            ("a",3),("b",3),("c",2),("d",1)
        ]{
            assert_eq!(index.total(id),expected,"{id}");
        }
        assert_eq!(index.branches("b").len(),2);
        assert!(index.products("b").is_empty());
        assert_eq!(index.products("c"),&[("p1".to_owned(),"p1".to_owned()),("p2".to_owned(),"p2".to_owned())]);
        assert_eq!(index.products("d"),&[("p3".to_owned(),"p3".to_owned())]);
        assert!(index.shows("d"));
        assert_eq!(direct_count(&catalog,"c"),2);
        assert_eq!(direct_link_count(&catalog,"c"),3);
        assert_eq!(direct_placement_count(&cats,&catalog,"d"),2);
    }
    #[test]
    fn category_map_query_preserves_ancestor_and_descendant_visibility(){
        let cats=categories(&json!({"categories":[
            {"id":"a","name":"키보드","parentId":"catalog-root:BANDOSTAND"},
            {"id":"b","name":"X자형","parentId":"a"},
            {"id":"c","name":"Z자형","parentId":"a"},
            {"id":"d","name":"보면대","parentId":"catalog-root:BANDOSTAND"}
        ]}));
        let catalog=json!({"products":[]});
        let by_leaf=CategoryMapIndex::new(&cats,&catalog,"X자형");
        for id in ["catalog-root:BANDOSTAND","a","b"]{
            assert!(by_leaf.shows(id),"{id} must be visible");
        }
        for id in ["c","d","catalog-root:BANDOMALL"]{
            assert!(!by_leaf.shows(id),"{id} must be hidden");
        }
        let by_parent=CategoryMapIndex::new(&cats,&catalog,"키보드");
        for id in ["catalog-root:BANDOSTAND","a","b","c"]{
            assert!(by_parent.shows(id),"{id} must be visible");
        }
        assert!(!by_parent.shows("d"));
        let by_path=CategoryMapIndex::new(&cats,&catalog,"키보드 > Z자형");
        assert!(by_path.shows("c"));
        assert!(by_path.shows("a"));
        assert!(!by_path.shows("b"));
        assert!(CategoryMapIndex::new(&cats,&catalog," ").shows("d"));
    }
    #[test]
    fn category_map_does_not_scan_products_inside_each_tree_row(){
        let source=include_str!("category_manager.rs");
        let node=source.split("    fn node(").nth(1).unwrap()
            .split("    pub fn show_page(").next().unwrap();
        assert!(!node.contains("items(catalog,\"products\")"));
        assert!(!node.contains("total_count("));
        assert!(!node.contains("matches(cats"));
        assert!(node.contains("index.total(&item.id)"));
        // Look only at the rendered page: the test's own expected strings
        // must not trigger these negative assertions.
        let page=source.split("    pub fn show_page(").nth(1).unwrap()
            .split("    pub fn show_overlays(").next().unwrap();
        assert!(!page.contains("typography::section_heading(\"카테고리 맵\")"));
        assert!(!page.contains("분류 행을 클릭하면 하위 구성이 접히거나 펼쳐집니다."));
    }
    #[test]
    fn category_map_no_empty_title_row_and_toolbar_has_master_spacing(){
        let source=include_str!("category_manager.rs");
        let page=source.split("    pub fn show_page(").nth(1).unwrap()
            .split("    pub fn show_overlays(").next().unwrap();
        assert!(!page.contains("typography::section_heading("));
        assert!(!page.contains("분류 행을 클릭하면"));
        assert!(!page.contains("panel.horizontal(|header|"));
        assert!(!page.contains("panel.horizontal_wrapped(|search|"));
        assert!(page.contains("measured_management_section_card(ui"));
        assert!(page.contains("fill_management_primary_card(panel,card_min_height)"));
        assert!(page.contains("crate::category_tree::configure_tree_rows(panel);"));
        assert!(page.contains("management_toolbar_pair("));
        assert!(page.contains("crate::ui_layout::ToolbarRole::Category"));
        assert!(page.contains("self.map_toolbar_actions("));
        assert_eq!(page.matches("crate::ui_primitives::section_divider(panel)").count(),2);
        let toolbar_end=page.find("// The search/actions toolbar").unwrap();
        let mode_start=page.find("if self.focused{").unwrap();
        assert!(page[toolbar_end..mode_start].contains("crate::ui_primitives::section_divider(panel);"));
        assert!(page.contains("theme::CATEGORY_EXPLORER_CRUMB_HEIGHT-theme::SECTION_DIVIDER_HEIGHT"));
        assert!(!page.contains("panel.add_space(theme::SPACE_8);\n            panel.horizontal_wrapped"));
        // Management master: 12pt above and below the 1pt structural rule.
        // Measure the shared renderer in the same zero-spacing layout as
        // show_page, rather than keeping the obsolete 16/1/16pt expectation.
        assert_eq!(theme::SECTION_DIVIDER_HEIGHT,25.0);
        let ctx=egui::Context::default();
        let mut measured=None;
        let _=ctx.run(egui::RawInput::default(),|ctx|{
            egui::CentralPanel::default().show(ctx,|panel|{
                crate::category_tree::configure_tree_rows(panel);
                let strip=crate::ui_primitives::section_divider(panel);
                measured=Some(strip.height());
            });
        });
        assert_eq!(measured,Some(theme::SECTION_DIVIDER_HEIGHT));
    }
    #[test]
    fn category_editor_add_move_use_only_shared_inline_form_rows(){
        // The form contract covers all five labeled value/input slots:
        // edit name + parent, add target + name, and move parent selector.
        // Keep this source-level gate confined to the dialog UI, not to the
        // main category tree or the read-only decision/confirmation notices.
        let source=include_str!("category_manager.rs");
        let production=crate::ui_test_support::production_source_for_contract(source);
        let dialogs=production.split("    pub fn show_overlays(").nth(1).unwrap();
        let count=dialogs.matches("crate::popup::modal_labeled_row(").count();
        assert_eq!(count,5,"category modal has a nonstandard field stack");
        assert!(!dialogs.contains("body.label(typography::field_label("));
        assert!(!dialogs.contains("modal.label(typography::field_label("));
        assert!(dialogs.contains("category_dropdown::category_dropdown("));
        assert!(dialogs.contains("crate::popup::modal_flow_workspace("));
        assert!(dialogs.contains("workspace.footer("));
        assert!(dialogs.contains("crate::popup::decision_workspace("));
        assert!(dialogs.contains("decision.actions("));
        assert!(!dialogs.contains("components::modal_action_row_split("));
        assert!(!dialogs.contains("crate::popup::modal_action_row("));
    }
}
