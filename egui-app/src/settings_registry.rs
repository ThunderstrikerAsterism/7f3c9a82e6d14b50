//! Shared Settings registry composition, scoped to the Settings screen.
use crate::{theme,table};
use eframe::egui::{Rect,Response,Ui};

pub(super) const VISIBLE_ROWS:usize=10;
#[derive(Clone,Copy,PartialEq,Eq)]
pub(super) enum Role{Account,Dispatch,Business,Catalog,Channel,Sender}
impl Role{
    fn title(self)->&'static str{
        match self{Self::Account=>"입금 계좌",Self::Dispatch=>"입출고지 관리",
            Self::Business=>"사업자 관리",Self::Catalog=>"상품군 관리",Self::Channel=>"판매 경로 관리",Self::Sender=>"송하인 정보"}
    }
    fn add_label(self)->&'static str{
        match self{Self::Account=>"＋ 계좌 추가",Self::Dispatch=>"＋ 입출고지 추가",
            Self::Business=>"＋ 사업자 추가",Self::Catalog=>"＋ 상품군 추가",Self::Channel=>"＋ 판매 경로 추가",Self::Sender=>"＋ 송하인 추가"}
    }
    fn action_order(self)->&'static [ActionKind]{
        use ActionKind::{Delete,Transfer};
        // Right-to-left allocation; preserve the existing business order.
        match self{
            Self::Account=>&[Delete,Transfer],
            Self::Business|Self::Catalog|Self::Channel|Self::Sender|Self::Dispatch=>&[],
        }
    }
    fn action_width(self)->f32{
        match self{Self::Account=>theme::SETTINGS_ACCOUNT_ACTION_BUTTON_WIDTH,
            _=>theme::SETTINGS_DISPATCH_ACTION_BUTTON_WIDTH}
    }
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum ActionKind{Delete,Transfer}
impl ActionKind{
    fn caption(self)->&'static str{
        match self{Self::Delete=>"삭제",Self::Transfer=>"이전"}
    }
    fn button_role(self)->theme::ButtonRole{
        if self==Self::Delete{theme::ButtonRole::Danger}else{theme::ButtonRole::Standard}
    }
}
/// The same closed action set supplies both measurement and drawing.
fn measured_action_width(ui:&Ui,role:Role)->f32{
    let minimum=role.action_width();
    role.action_order().iter().copied().fold(minimum,|width,kind|{
        width.max(crate::button::registry_action_width(ui,kind.caption(),kind.button_role(),minimum))
    })
}
/// Existing add event is resolved before rendering the body.
pub(super) fn show(ui:&mut Ui,role:Role,editable:bool,count:usize,body:impl FnOnce(&mut Ui,bool)->Option<bool>)->bool{
    ui.scope(|ui|{
        super::settings_layout::card_surface(ui,|card|{
            let render_body=|form:&mut Ui|{
                let added=super::settings_layout::card_header(form,role.title(),Some(count),Some((role.add_label(),editable)));
                if role==Role::Account{
                    crate::ui_layout::apply_spacing_role(form,crate::ui_layout::SpacingRole::AccountFields);
                }
                body(form,added)
            };
            // Permission gates belong to mutating controls, not the native scroll host.
            let save=render_body(card);
            save.is_some_and(|enabled|super::settings_layout::card_save_footer(card,enabled))
        })
    }).inner
}
/// Single-use row token ties reservation to rendering. Screen callbacks
/// cannot substitute a smaller rectangle, width, or a different action role.
pub(super) struct RowActions{
    role:Role,width:f32,cell:Rect,
    #[cfg(test)]
    viewport:Rect,
    #[cfg(test)]
    index:usize,
}
/// Settings lists are not worksheets.
pub(super) fn rows<const N:usize>(ui:&mut Ui,role:Role,id:impl std::hash::Hash,labels:[&str;N],
    columns:table::RegistryColumns<N>,count:usize,reveal:Option<usize>,editable:bool,
    mut draw:impl FnMut(&mut Ui,[Rect;N],usize,Rect,RowActions))->Rect{
    assert!(role==Role::Account,"only account rows reserve inline actions");
    let width=measured_action_width(ui,role);
    let columns=columns.with_registry_action_minimum(width,role.action_order().len());
    table::registry_table_reserved_rows(ui,id,labels,columns,VISIBLE_ROWS,count,reveal,|_|table::RowTone::Alternating,
        |row,cells,index,rect|{
            // Keep the parent ScrollArea interactive in read-only/busy mode.
            // All editors and mutation buttons inherit the row permission.
            if !editable{row.disable();}
            let action_row=RowActions{role,width,cell:cells[N-1],
                #[cfg(test)]
                viewport:row.clip_rect(),
                #[cfg(test)]
                index,
            };
            draw(row,cells,index,rect,action_row);
        })
}
/// Detail lists retain the shared table, with one whole-row target.
pub(super) fn detail_rows<const N:usize>(ui:&mut Ui,role:Role,id:impl std::hash::Hash,labels:[&str;N],
    columns:table::RegistryColumns<N>,count:usize,enabled:bool,body_budget:Option<f32>,
    mut draw:impl FnMut(&mut Ui,[Rect;N],usize,bool,Option<Rect>))->Rect{
    assert!(role!=Role::Account,"account rows retain direct editing");
    let columns=if role==Role::Channel{
        assert_eq!(labels.last().copied(),Some(""),"channel management column is unlabelled");
        let width=crate::button::registry_action_width(ui,"관리",theme::ButtonRole::Standard,0.0);
        columns.with_registry_action_minimum(width,1)
    }else{columns};
    table::registry_table_reserved_rows_with_budget(ui,id,labels,columns,VISIBLE_ROWS,body_budget,count,None,
        |_|if enabled{table::RowTone::SelectedIf(false)}else{table::RowTone::Alternating},
        |row,cells,index,mut rect|{
            // Channel tables end in a dedicated action column, not a data cell.
            let trailing=(role==Role::Channel).then(||{
                let slot=cells[N-1];
                rect.max.x=slot.left();
                slot
            });
            let clicked=table::registry_row_hit(row,rect,row.id().with("detail"),enabled).clicked();
            #[cfg(test)]
            for cell in cells{
                crate::ui_test_support::record_component_geometry("registry detail cell",cell,row.clip_rect(),None);
            }
            draw(row,cells,index,clicked,trailing);
        })
}
/// No raw Ui, width, spacing, label or painter is exposed to the callback.
pub(super) struct Actions<'a>{ui:&'a mut Ui,row:RowActions,next:usize}
impl Actions<'_>{
    pub(super) fn delete(&mut self,enabled:bool)->Response{
        self.action(ActionKind::Delete,enabled)
    }
    pub(super) fn transfer(&mut self,enabled:bool)->Response{
        self.action(ActionKind::Transfer,enabled)
    }
    fn action(&mut self,kind:ActionKind,enabled:bool)->Response{
        assert_eq!(self.row.role.action_order().get(self.next),Some(&kind),
            "registry action must match the reserved role and order");
        self.next+=1;
        let label=kind.caption();
        let response=crate::button::action_with_min_width(self.ui,label,kind.button_role(),enabled,self.row.width);
        #[cfg(test)]
        crate::ui_test_support::record_registry_action(label,&response,self.row.cell,self.row.viewport,self.row.index);
        response
    }
}
pub(super) fn actions<R>(ui:&mut Ui,row:RowActions,draw:impl FnOnce(&mut Actions<'_>)->R)->R{
    let count=row.role.action_order().len();
    let span=count as f32*row.width+count.saturating_sub(1) as f32*theme::SPACE_8;
    table::registry_actions(ui,row.cell,span,|ui|{
        crate::ui_layout::apply_spacing_role(ui,crate::ui_layout::SpacingRole::Toolbar);
        let mut actions=Actions{ui,row,next:0};
        let result=draw(&mut actions);
        assert_eq!(actions.next,actions.row.role.action_order().len(),
            "all reserved registry actions must be drawn");
        result
    })
}
