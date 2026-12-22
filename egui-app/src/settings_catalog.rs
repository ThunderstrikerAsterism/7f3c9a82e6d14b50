//! The Settings slot formerly used by the business directory now owns catalog groups.
use super::{settings_registry,theme,typography,BandoGateway};
use eframe::egui::{self,Context,Ui};
use serde_json::{json,Value};
use std::sync::Arc;

#[derive(Default)]
pub(super) struct CatalogTab{
    rows:Value,
    revision:Option<u64>,
    scope:String,
    editor:Option<Value>,
    error:Option<String>,
    job:crate::latest_job::LatestJob<(Value,bool)>,
}

impl CatalogTab{
    pub(super) fn active(&self)->bool{self.editor.is_some()}

    pub(super) fn leave(&mut self){
        if !self.active(){
            self.job.invalidate();
            self.rows=Value::Null;
            self.revision=None;
            self.error=None;
        }
    }

    fn refresh(&mut self,ctx:&Context,gateway:Arc<dyn BandoGateway>){
        self.error=None;
        self.job.submit(ctx.clone(),move||gateway.load_product_catalog().map(|catalog|(catalog,false)));
    }

    pub(super) fn poll(&mut self)->bool{
        match self.job.poll(){
            Some(Ok((catalog,saved)))=>{
                let groups=bando_data_access::catalog_groups(&catalog);
                self.rows=json!(groups.into_iter().map(|(id,name)|json!({"id":id,"name":name})).collect::<Vec<_>>());
                self.revision=catalog["revision"].as_u64();
                self.scope=bando_data_access::management_scope_token(&catalog,"categories");
                self.error=None;
                if saved{self.editor=None;}
                saved
            }
            Some(Err(error))=>{self.error=Some(error);false}
            None=>false,
        }
    }

    pub(super) fn show_catalog_registry(&mut self,ui:&mut Ui,editable:bool,gateway:Arc<dyn BandoGateway>){
        crate::floating_notice::sync(ui.ctx(),"settings.catalog.error","settings.catalog",
            crate::floating_notice::Tone::Error,self.error.as_deref());
        if self.rows.is_null(){
            let load_failed=self.error.is_some();
            if !load_failed&&!self.job.pending(){self.refresh(ui.ctx(),Arc::clone(&gateway));}
            let retry=crate::button::action(ui,"다시 불러오기",theme::ButtonRole::Standard,load_failed).clicked();
            if retry{self.refresh(ui.ctx(),gateway);}
            crate::card::management_pending_primary_card(ui);
            return;
        }
        let editable=editable&&self.revision.is_some()&&gateway.product_write_enabled();
        let rows=self.rows.as_array().map(Vec::as_slice).unwrap_or(&[]);
        let mut open=None;
        settings_registry::show(ui,settings_registry::Role::Catalog,editable,rows.len(),|form,added|{
            if added{open=Some(json!({"id":"","name":""}));}
            settings_registry::detail_rows(form,settings_registry::Role::Catalog,"settings-catalog-groups",["상품군 이름"],
                crate::table::RegistryColumns::balanced_text([theme::SETTINGS_BUSINESS_COLUMNS[0]],0).left_text_headings(),
                rows.len(),editable,None,|ui,cells,i,clicked,_|{
                    let row=&rows[i];
                    let id=row["id"].as_str().unwrap_or("");
                    crate::table::registry_cell(ui,cells[0],row["name"].as_str().unwrap_or(""),
                        typography::ManagementTableCellRole::Text,false,id);
                    if clicked{open=Some(row.clone());}
                });
            None
        });
        if let Some(row)=open{self.editor=Some(row);}
    }

    pub(super) fn show_editor(&mut self,ctx:&Context,area:egui::Rect,gateway:Arc<dyn BandoGateway>){
        let Some(editor)=self.editor.as_mut()else{return;};
        let mut name=editor["name"].as_str().unwrap_or("").to_owned();
        let id=editor["id"].as_str().unwrap_or("").to_owned();
        let adding=id.is_empty();
        let title=if adding{"상품군 추가"}else{"상품군 이름 수정"};
        let busy=self.job.pending();
        let editable=self.revision.is_some()&&gateway.product_write_enabled()&&!busy;
        let mut close=false;
        let mut save=false;
        crate::popup::modal_backdrop(ctx,"settings-catalog-group-dim",false);
        crate::popup::show_decision_window(ctx,title,"settings-catalog-group-editor",area,|modal|{
            crate::popup::decision_workspace(modal,|decision|{
                close=decision.header(title,"취소",!busy);
                decision.body(|body|{
                    let width=body.available_width().max(1.0);
                    body.add_enabled_ui(editable,|input|{
                        crate::input::flexible_text_field(input,&mut name,width,"상품군 이름");
                    });
                });
                decision.actions(|row|{
                    save=crate::button::action(row,"저장",theme::ButtonRole::Primary,editable&&!name.trim().is_empty()).clicked();
                });
            });
        });
        editor["name"]=json!(name);
        if close||(!busy&&ctx.input(|input|input.key_pressed(egui::Key::Escape))){
            self.editor=None;
            if self.error.take().is_some(){self.refresh(ctx,gateway);}
        }else if save{
            let Some(revision)=self.revision else{return;};
            let request=group_request(&id,&name,&self.scope);
            self.error=None;
            self.job.submit(ctx.clone(),move||gateway.mutate_product(revision,"change_category",request).map(|catalog|(catalog,true)));
        }
    }

    #[cfg(test)]
    pub(super) fn geometry_fixture(&mut self,count:usize){
        self.rows=json!((0..count).map(|i|json!({"id":format!("catalog-{i}"),"name":format!("합성 상품군 {i}")})).collect::<Vec<_>>());
        self.revision=Some(1);
    }

    #[cfg(test)]
    pub(super) fn geometry_state(&self)->(&Value,Option<&Value>){(&self.rows,self.editor.as_ref())}
}

fn group_request(id:&str,name:&str,scope:&str)->Value{
    let category=if id.is_empty(){String::new()}else{bando_data_access::category_root_id(id)};
    json!({"catalogGroup":true,"categoryId":category,"name":name.trim(),"expectedScope":scope})
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn group_editor_uses_catalog_contract_for_add_and_rename(){
        assert_eq!(group_request(""," 신규 ","present"),json!({
            "catalogGroup":true,"categoryId":"","name":"신규","expectedScope":"present"
        }));
        assert_eq!(group_request("legacy"," 이름 변경 ","present"),json!({
            "catalogGroup":true,"categoryId":"catalog-root:legacy","name":"이름 변경","expectedScope":"present"
        }));
    }
}
