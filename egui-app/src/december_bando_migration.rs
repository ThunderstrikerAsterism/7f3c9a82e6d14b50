//! Temporary account confirmation for the 2026-12-05 store upgrade.
use eframe::egui;
use serde_json::{json,Value};
use crate::gateway::BandoGateway;

#[derive(Default)]
pub(crate) struct AccountReview {
    settings: Option<Value>,
    selected: String,
    error: Option<String>,
}

fn selectable(row:&Value)->bool {
    row["active"]!=false&&["id","bank","number","holder"].iter().all(|key|
        row[*key].as_str().is_some_and(|value|!value.trim().is_empty()))
}

impl AccountReview {
    pub(crate) fn at_startup(gateway:&dyn BandoGateway)->Self {
        let loaded=gateway.load_settings().ok();
        let settings=loaded.filter(|loaded|loaded["readOnly"]!=true&&
            bando_data_access::december_bando_pending_account_route(&loaded["settings"]).is_some())
            .map(|mut loaded|std::mem::take(&mut loaded["settings"]));
        Self{settings,..Self::default()}
    }

    pub(crate) fn show(&mut self,ctx:&egui::Context,work_area:egui::Rect,gateway:&dyn BandoGateway) {
        let Some(settings)=self.settings.as_ref()else{return;};
        let Some(route)=bando_data_access::december_bando_pending_account_route(settings)else{self.settings=None;return;};
        let choices:Vec<_>=settings["accounts"].as_array().into_iter()
            .flatten().filter(|row|selectable(row)).collect();
        let label=|row:&Value|format!("{} {} / {}",row["bank"].as_str().unwrap_or_default(),
            row["number"].as_str().unwrap_or_default(),row["holder"].as_str().unwrap_or_default());
        let title="직접발송 입금 계좌 확인";
        let mut save=false;
        let mut dismiss=false;
        crate::popup::modal_backdrop(ctx,"december-bando-account-backdrop",false);
        crate::popup::show_decision_window(ctx,title,"december-bando-account-review",work_area,|modal|{
            crate::popup::decision_workspace(modal,|decision|{
                dismiss=decision.header(title,"나중에",true);
                decision.body(|body|{
                    let display=choices.iter().find(|row|row["id"]==self.selected)
                        .map(|row|label(row)).unwrap_or_else(||if choices.is_empty(){
                            "등록된 계좌 없음".into()
                        }else{"등록된 계좌 선택".into()});
                    let preferred=crate::popup::measured_form_label_width(body.ctx(),["입금 계좌"],false);
                    crate::popup::measured_form_grid(body,preferred,60.0,|body|{
                        crate::popup::modal_grid_row(body,"입금 계좌",|line|{
                            let width=line.available_width();
                            crate::dropdown::management_dropdown(line,&display,width,!choices.is_empty(),|menu|{
                                for row in &choices{
                                    if let Some(id)=row["id"].as_str(){
                                        crate::dropdown::management_dropdown_option(menu,&mut self.selected,id.to_owned(),&label(row));
                                    }
                                }
                            });
                        });
                    });
                    crate::floating_notice::section(body.ctx(),"december.account",body.clip_rect());
                    crate::floating_notice::sync(body.ctx(),"december.account.error","december.account",
                        crate::floating_notice::Tone::Error,self.error.as_deref());
                });
                decision.actions(|bar|{
                    let valid=choices.iter().any(|row|row["id"]==self.selected);
                    save=crate::button::action(bar,"계좌 저장",crate::theme::ButtonRole::Primary,valid).clicked();
                    if save{crate::floating_notice::dispatch_pointer(ctx,"december.account");}
                });
            });
        });
        if dismiss||ctx.input(|input|input.key_pressed(egui::Key::Escape)){
            self.settings=None;
            self.error=None;
            return;
        }
        if save{
            {
                let original=&settings["salesChannels"];
                let mut next=original.clone();
                if let Some(row)=next.as_array_mut().into_iter().flatten()
                    .find(|row|row["id"]==route["id"]).and_then(Value::as_object_mut){
                    row.insert("accountId".into(),json!(self.selected));
                    row.remove("decemberBandoAccountReview");
                    match gateway.patch_settings(json!({"salesChannels":next}),json!({"salesChannels":original})){
                        Ok(saved) if bando_data_access::december_bando_pending_account_route(&saved["settings"]).is_none()=>{
                            self.settings=None;
                        }
                        Ok(_)=>self.error=Some("계좌 연결을 확인하지 못했습니다. 다시 선택해 주세요.".into()),
                        Err(error)=>{
                            self.error=Some(error);
                            // Refresh only after a failed compare-and-save so concurrent changes can be retried.
                            if let Ok(mut loaded)=gateway.load_settings(){self.settings=Some(std::mem::take(&mut loaded["settings"]));}
                        },
                    }
                }
            }
        }
    }
}
