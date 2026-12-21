//! Shared, explicitly invoked address chooser. Owns only temporary UI state.
//! The caller retains the edit draft and must validate the selection before
//! applying it. The shared chooser never saves a business record.
use crate::{button,input,overlay,popup,theme,ui_layout};
use crate::latest_job::LatestJob;
use crate::address_search::{self,Candidate,SearchResult};
use eframe::egui::{self,Align,Context,Id,Rect,Ui,Vec2};
use serde_json::Value;
use std::time::{Duration,Instant};

const WINDOW:&str="shared-address-search";
const DEBOUNCE:Duration=Duration::from_millis(150);
const PREFERRED_HEIGHT:f32=620.0;

pub(crate) enum Choice{Cancelled,Selected(Value)}
#[derive(Clone,Copy,PartialEq,Eq)]
enum Request{First,Verify}
enum Answer{Search(SearchResult),Verified(Value)}

#[derive(Clone,Copy,Debug,PartialEq,Eq,Hash)]
enum AddressForm{Road,Lot,Related}
impl AddressForm{
    fn code(self)->&'static str{
        match self{Self::Road=>"ROAD",Self::Lot=>"LOT",Self::Related=>"RELATED"}
    }
    fn label(self)->&'static str{
        match self{Self::Road=>"도로명",Self::Lot=>"지번",Self::Related=>"일치 지번"}
    }
    fn address(self,item:&Candidate)->Option<&str>{
        let value=match self{
            Self::Road=>item.road.as_str(),
            Self::Lot=>item.jibun.as_str(),
            Self::Related if item.related!=item.jibun=>item.related.as_str(),
            Self::Related=>return None,
        };
        (!value.is_empty()).then_some(value)
    }
}
fn available_forms(item:&Candidate)->impl Iterator<Item=AddressForm>+'_{
    [AddressForm::Road,AddressForm::Lot,AddressForm::Related].into_iter()
        .filter(move |form|form.address(item).is_some())
}
type ResultTarget=(usize,AddressForm);

pub(crate) struct AddressSearchPopup{
    query:String,
    original:String,
    original_detail:Option<String>,
    original_base:Option<String>,
    form:AddressForm,
    cursor:Option<ResultTarget>,
    detail_open:bool,
    focus_detail:bool,
    query_detail:String,
    detail_pending:bool,
    verified:Option<Value>,
    job:LatestJob<Answer>,
    request:Option<Request>,
    due:Option<Instant>,
    items:Vec<(u8,Candidate)>,
    selected:Option<usize>,
    data_date:String,
    archive_chain:String,
    detail_address:String,
    refine:bool,
    verify_error:Option<String>,
    error:Option<String>,
    focus_search:bool,
    composing:bool,
    scroll_selected:bool,
    list_epoch:u64,
}
fn field<'a>(value:&'a Value,key:&str)->&'a str{value[key].as_str().unwrap_or("")}
fn result_id(epoch:u64,target:ResultTarget)->Id{Id::new((WINDOW,"result",epoch,target))}
/// Editor-only split. Never infer a boundary in an unverified legacy string.
#[derive(Default)]
pub(crate) struct AddressParts{
    pub(crate) base:String,
    pub(crate) detail:String,
}
pub(crate) fn bound_address(row:&Value)->bool{
    let proof=&row["officialAddress"];
    let code=field(row,"postcode");
    !field(row,"address").is_empty() && field(proof,"verifiedAddress")==field(row,"address")
        && code.len()==5 && code.bytes().all(|b|b.is_ascii_digit()) && field(proof,"postcode")==code
}
pub(crate) fn base_address_caption(address:&str,has_verified_base:bool)->&'static str{
    if !address.trim().is_empty()&&!has_verified_base{"기존주소"}else{"기본주소"}
}

#[cfg(test)]
#[test]
fn unverified_legacy_address_is_not_labeled_as_an_official_base(){
    assert_eq!(base_address_caption("정문 맞은편 2층",false),"기존주소");
    assert_eq!(base_address_caption("세종대로 175",true),"기본주소");
    assert_eq!(base_address_caption("",false),"기본주소");
}

impl AddressParts{
    pub(crate) fn restore(row:&Value)->Option<Self>{
        if !bound_address(row){return None;}
        let proof=&row["officialAddress"];
        let base=field(proof,"matchedAddress");
        let detail=field(proof,"detailAddress");
        if base.is_empty()||address_search::combined_address(base,detail)!=field(row,"address"){return None;}
        Some(Self{base:base.to_owned(),detail:detail.to_owned()})
    }
    pub(crate) fn selected(row:&mut Value,result:&Value)->Self{
        for (key,source) in [("address","normalizedAddress"),("postcode","postcode"),("officialAddress","officialAddress")]{
            row[key]=result[source].clone();
        }
        Self{base:field(result,"baseAddress").to_owned(),detail:field(result,"detailAddress").to_owned()}
    }
    pub(crate) fn apply_detail(&self,row:&mut Value){
        if self.base.is_empty(){return;}
        let combined=address_search::combined_address(&self.base,&self.detail);
        if field(row,"address")==combined{return;}
        if bound_address(row)&&field(&row["officialAddress"],"matchedAddress")==self.base{
            // This draft is rechecked against the official identity by verify_master_address.
            row["officialAddress"]["verifiedAddress"]=Value::String(combined.clone());
            row["officialAddress"]["detailAddress"]=Value::String(self.detail.trim().to_owned());
        }
        row["address"]=Value::String(combined);
    }
    pub(crate) fn chooser(parts:Option<&Self>,row:&Value)->AddressSearchPopup{
        match parts{
            Some(p)=>AddressSearchPopup::new(&p.base,Some(&p.detail),&row["officialAddress"]),
            None=>AddressSearchPopup::new(field(row,"address"),None,&row["officialAddress"]),
        }
    }
}
impl AddressSearchPopup{
    /// For split forms, detail is Some (including an empty detail).
    /// For a combined address, only bound evidence may identify old detail.
    pub(crate) fn new(initial:&str,detail:Option<&str>,official:&Value)->Self{
        let base=if detail.is_some(){Some(initial.to_owned())}else if
            field(official,"verifiedAddress")==initial&&!field(official,"matchedAddress").is_empty(){
            Some(field(official,"matchedAddress").to_owned())
        }else{None};
        let old_detail=detail.map(str::to_owned).or_else(||base.as_ref().map(|_|field(official,"detailAddress").to_owned()));
        Self{query:base.clone().unwrap_or_else(||initial.to_owned()),original:initial.to_owned(),original_detail:old_detail,
            original_base:base,form:AddressForm::Road,cursor:None,detail_open:false,focus_detail:false,
            query_detail:String::new(),detail_pending:false,verified:None,
            job:LatestJob::default(),request:None,
            due:(!initial.trim().is_empty()).then(Instant::now),items:Vec::new(),
            selected:None,data_date:String::new(),archive_chain:String::new(),
            detail_address:String::new(),refine:false,verify_error:None,error:None,
            focus_search:true,composing:false,scroll_selected:false,list_epoch:0}
    }
    fn reset_results(&mut self){
        self.job.invalidate();
        self.request=None;self.due=None;self.items=Vec::new();self.selected=None;
        self.data_date.clear();self.archive_chain.clear();self.query_detail.clear();self.detail_address.clear();
        self.verify_error=None;self.refine=false;self.detail_pending=false;self.error=None;self.scroll_selected=false;
        self.form=AddressForm::Road;self.cursor=None;self.detail_open=false;self.focus_detail=false;self.verified=None;
        self.list_epoch=self.list_epoch.wrapping_add(1);
    }
    fn changed(&mut self){
        self.reset_results();
        if !self.query.trim().is_empty(){self.due=Some(Instant::now()+DEBOUNCE);}
    }
    fn search_now(&mut self,ctx:&Context){
        if self.selection_locked()||self.query.trim().is_empty()||self.job.pending(){return}
        self.reset_results();
        self.submit(ctx);
    }
    fn submit(&mut self,ctx:&Context){
        let query=self.query.clone();
        self.request=Some(Request::First);
        self.error=None;
        self.job.submit(ctx.clone(),move||address_search::search(&query).map(Answer::Search));
    }
    fn poll(&mut self){
        let Some(answer)=self.job.poll()else{return};
        let Some(request)=self.request.take()else{return};
        self.finish_request(request,answer);
    }
    fn finish_request(&mut self,request:Request,answer:Result<Answer,String>){
        match (request,answer){
            (Request::Verify,Err(error))=>{
                // Keep only this draft. Retry always revalidates the original snapshot.
                self.verify_error=Some(error);
                self.focus_detail=true;
            }
            (_,Err(error))=>{
                self.reset_results();self.error=Some(error);self.focus_search=true;
            }
            (Request::Verify,Ok(Answer::Verified(result)))=>{self.verified=Some(result);}
            (Request::First,Ok(Answer::Search(result)))=>{
                self.data_date=result.data_date;
                self.archive_chain=result.archive_chain;
                self.query_detail=result.detail_address;
                self.detail_pending=result.detail_pending;
                self.items=result.rows;
                self.refine=result.refine;
            }
            _=>{
                self.reset_results();self.focus_search=true;
                self.error=Some("주소 검색 결과를 확인하지 못했습니다.".into());
            }
        }
    }
    fn tick(&mut self,ctx:&Context,ime_guard:bool){
        if let Some(due)=self.due{
            if ime_guard{return}
            let now=Instant::now();
            if now>=due{
                self.due=None;self.submit(ctx);
            }else{ctx.request_repaint_after(due.saturating_duration_since(now));}
        }
    }
    fn status(&self)->String{
        if let Some(error)=&self.error{return error.clone()}
        if self.job.pending(){
            return if self.request==Some(Request::Verify){"선택 주소 확인 중…".into()}
                else{"주소 검색 중…".into()}
        }
        if self.due.is_some(){return "주소 검색 중…".into()}
        if self.data_date.is_empty(){return String::new()}
        if self.detail_pending{
            return if self.items.is_empty(){"기본주소와 상세주소를 확인하고 다시 검색하세요.".into()}
                else if self.detail_address.trim().is_empty(){
                    format!("{}건 표시 / 상세주소 입력 필요",self.items.len())
                }else{format!("{}건 표시 / 입력한 상세주소 확인",self.items.len())}
        }
        if self.refine{
            return if self.items.is_empty(){"지역명이나 건물번호를 추가해 주세요.".into()}
                else{format!("{}건 표시 / 지역명 추가 권장",self.items.len())}
        }
        if self.items.is_empty(){return "검색 결과가 없습니다.".into()}
        String::new()
    }
    // A known original suffix is only an initial value for the same
    // official address. Never infer a detail from an unrelated address.
    fn initial_detail(&self,item:&Candidate)->String{
        if self.detail_pending{return String::new()}
        if !self.query_detail.is_empty(){return self.query_detail.clone();}
        let bases=[item.road.as_str(),item.jibun.as_str(),item.related.as_str()];
        if let Some(base)=self.original_base.as_ref(){
            if !base.is_empty()&&bases.contains(&base.as_str()){
                return self.original_detail.clone().unwrap_or_default();
            }
            return String::new();
        }
        if self.query.trim()!=self.original.trim(){return String::new()}
        bases.into_iter().filter(|base|!base.is_empty())
            .filter_map(|base|self.original.strip_prefix(base)
                .filter(|tail|tail.is_empty()||tail.starts_with(char::is_whitespace))
                .map(|tail|(base.len(),tail)))
            .max_by_key(|(len,_)|*len)
            .map(|(_,tail)|tail.trim().to_owned()).unwrap_or_default()
    }
    fn selection_locked(&self)->bool{
        self.request==Some(Request::Verify)||self.verified.is_some()
    }
    fn results_ready(&self)->bool{
        self.due.is_none()&&!self.job.pending()&&self.error.is_none()
            &&!self.data_date.is_empty()&&!self.selection_locked()
    }
    fn selectable(&self)->bool{
        self.detail_open&&self.results_ready()
            &&self.selected.and_then(|i|self.items.get(i))
                .is_some_and(|(_,item)|self.form.address(item).is_some())
            &&(!self.detail_pending||!self.detail_address.trim().is_empty())
    }
    fn choose(&mut self,ctx:&Context){
        if !self.selectable(){return}
        let Some((score,item))=self.selected.and_then(|i|self.items.get(i))else{return};
        let candidate=item.json(*score);
        let detail=self.detail_address.clone();
        let date=self.data_date.clone();let chain=self.archive_chain.clone();let form=self.form.code();
        self.verify_error=None;
        self.request=Some(Request::Verify);
        self.job.submit(ctx.clone(),move||address_search::verify_selection(&candidate,&date,&chain,form,&detail).map(Answer::Verified));
    }
    fn choices(&self)->impl Iterator<Item=ResultTarget>+'_{
        self.items.iter().enumerate()
            .flat_map(|(index,(_,item))|available_forms(item).map(move |form|(index,form)))
    }
    fn select(&mut self,target:ResultTarget){
        let (index,form)=target;
        if !self.results_ready(){return}
        let Some((_,item))=self.items.get(index)else{return};
        if form.address(item).is_none(){return}
        if self.selected!=Some(index){
            self.verify_error=None;
            self.detail_address=if self.selected.is_none(){self.initial_detail(item)}else{String::new()};
        }
        self.form=form;
        self.selected=Some(index);
        self.cursor=Some(target);
        self.detail_open=true;self.focus_detail=true;self.focus_search=false;
        self.scroll_selected=false;
    }
    fn back_to_search(&mut self,ctx:&Context){
        if self.selection_locked(){return}
        if self.verify_error.is_some(){self.search_now(ctx);self.focus_search=true;return;}
        // Keep query, candidates, epoch, selected draft and native scroll ID.
        self.detail_open=false;self.focus_detail=false;self.focus_search=true;
        self.scroll_selected=false;
    }
    fn detail_controls(&mut self,ui:&mut Ui,detail_id:Id,ime_guard:bool,button_width:f32)->bool{
        let Some((_,item))=self.selected.and_then(|i|self.items.get(i))else{return false};
        let Some(base)=self.form.address(item)else{return false};
        let editable=!self.selection_locked();
        let required=self.detail_pending;
        let postcode=if item.postcode.is_empty(){"미등록"}else{item.postcode.as_str()};
        let (back,response)=ui_layout::search_detail_form(ui,postcode,base,item.building.as_str(),self.verify_error.as_deref(),
            &mut self.detail_address,detail_id,editable,ime_guard,required,button_width);
        if editable&&self.focus_detail{
            response.request_focus();
            response.scroll_to_me(None);
            self.focus_detail=false;
        }
        back
    }
    fn cancel(&mut self)->Choice{self.reset_results();Choice::Cancelled}
    fn navigate(&mut self,from:Option<ResultTarget>,down:bool){
        if !self.results_ready(){return}
        let choices=self.choices().collect::<Vec<_>>();
        if choices.is_empty(){return}
        let index=from.and_then(|target|choices.iter().position(|&choice|choice==target));
        let last=choices.len()-1;
        let next=match (index,down){
            (None,true)=>0,(None,false)=>last,
            (Some(i),true)=>(i+1).min(last),(Some(i),false)=>i.saturating_sub(1),
        };
        self.cursor=Some(choices[next]);
        self.scroll_selected=true;
    }

    /// Draw after the parent editor. In nested use, the caller must retain
    /// and lock the parent, including its Escape/save/close handlers.
    /// This is the same foreground policy as existing nested decisions;
    /// no extra full-screen Foreground Area is introduced.
    pub(crate) fn show(&mut self,ctx:&Context,work_area:Rect,nested:bool)->Option<Choice>{
        if !nested{popup::modal_backdrop(ctx,"shared-address-search-backdrop",false);}
        // A failed verification stays on the same editable draft.
        if self.detail_open{self.poll();}
        let detail_stage=self.detail_open;
        let width=if detail_stage{
            popup::modal_bounded_content_width(work_area.width(),theme::ADDRESS_DETAIL_MODAL_WIDTH)
        }else{popup::modal_wide_content_width(work_area.width())};
        let (body_height,detail_button_width)=if detail_stage{
            let (preferred,button_width)=ui_layout::search_detail_geometry(ctx,width);
            (preferred.min(popup::modal_editor_body_max_height(work_area.height())),button_width)
        }else{(popup::modal_editor_body_max_height(work_area.height().min(PREFERRED_HEIGHT)),0.0)};
        let height=body_height+theme::MODAL_HEADER_HEIGHT+
            theme::MODAL_MASTER_WORKSPACE_GAP+popup::modal_workspace_footer_reserve();
        let editor_id=Id::new((WINDOW,"query"));
        let detail_id=Id::new((WINDOW,"detail"));
        let mut cancel=false;
        let mut apply=false;
        let mut ime_guard=false;
        let mut back=false;
        let title=if detail_stage{"주소 확인"}else{"주소 검색"};
        let mut window=if nested{popup::nested_modal_window(ctx,title,WINDOW,work_area)}
            else{popup::modal_window(ctx,title,WINDOW,work_area)};
        window=window.fixed_size(Vec2::new(width,height));
        window.show(ctx,|ui|{
            popup::modal_flow_workspace(ui,|master|{
                cancel|=master.header(title,"닫기",true);
                let focused=!detail_stage&&(self.focus_search||ctx.memory(|m|m.has_focus(editor_id)));
                let detail_focused=detail_stage&&ctx.memory(|m|m.has_focus(detail_id));
                let (composing,guard)=input::suggestion_ime_state(ctx,focused||detail_focused,self.composing);
                self.composing=composing;ime_guard=guard;
                if detail_stage{
                    // The Enter used to select a result is consumed
                    // in the search phase. Held-key repeats and IME
                    // commits must not apply an address on entry.
                    if detail_focused&&!self.focus_detail&&!guard&&!self.selection_locked()
                        &&!egui::Popup::is_any_open(ctx)&&!ctx.input(|i|
                            i.events.iter().any(|e|matches!(e,egui::Event::Text(_)|egui::Event::Paste(_)|egui::Event::Cut|egui::Event::Ime(_)))){
                        ctx.input_mut(|i|i.events.retain(|event|{
                            if let egui::Event::Key{key:egui::Key::Enter,pressed:true,repeat,modifiers,..}=event{
                                if *modifiers==egui::Modifiers::NONE{
                                    apply|=!*repeat;
                                    return false
                                }
                            }
                            true
                        }));
                    }
                    back=master.fixed_form_region("address-detail",body_height,|form|
                        self.detail_controls(form,detail_id,guard,detail_button_width));
                }else{
                    master.body_region(|body|{
                        ui_layout::search_body(body,body_height,|body,list_height,button_width|{
                        let mut immediate=false;
                        let mut step=None;
                        let mut result_enter=false;
                        let key_epoch=self.list_epoch;
                        // Scan result focus only on a relevant keyboard event.
                        // Text/IME, left/right, Tab and undo stay native.
                        let handle_keys=!guard&&!self.selection_locked()
                            &&!egui::Popup::is_any_open(ctx)&&ctx.input(|i|{
                                !i.events.iter().any(|e|matches!(e,egui::Event::Text(_)|
                                    egui::Event::Paste(_)|egui::Event::Cut|egui::Event::Ime(_)))
                                &&i.events.iter().any(|e|matches!(e,
                                    egui::Event::Key{key:egui::Key::ArrowDown|egui::Key::ArrowUp|egui::Key::Enter,
                                        pressed:true,modifiers,..} if *modifiers==egui::Modifiers::NONE))
                            });
                        let focused_result=if handle_keys{
                            ctx.memory(|m|self.choices().find(|&target|
                                m.has_focus(result_id(key_epoch,target))))
                        }else{None};
                        let result_focused=focused_result.is_some();
                        if handle_keys&&(focused||result_focused){
                            ctx.input_mut(|i|{
                                i.events.retain(|event|{
                                    let egui::Event::Key{key,pressed:true,modifiers,..}=event else{return true};
                                    if *modifiers!=egui::Modifiers::NONE{return true}
                                    match key{
                                        egui::Key::ArrowDown|egui::Key::ArrowUp if !self.items.is_empty()=>{
                                            step=Some(*key==egui::Key::ArrowDown);false
                                        }
                                        egui::Key::Enter if focused=>{immediate=true;false}
                                        egui::Key::Enter if result_focused=>{result_enter=true;false}
                                        _=>true,
                                    }
                                });
                            });
                        }
                        let editable=!self.selection_locked();
                        let focus=self.focus_search;
                        immediate|=ui_layout::search_input_row(body,self,button_width,editor_id,editable,guard,focus,
                            |state|&mut state.query,|state,changed|{
                                state.focus_search=false;
                                if changed{
                                    state.changed();step=None;result_enter=false;
                                }
                            },|state|!state.selection_locked()&&!state.query.trim().is_empty()&&!guard&&!state.job.pending());
                        if immediate&&!guard{self.search_now(ctx);}
                        self.tick(ctx,guard);
                        // Poll after editing/invalidation so an old result
                        // cannot be rendered or selected on a new query.
                        self.poll();
                        // A reset or completed verification invalidates any
                        // navigation captured before the poll.
                        if key_epoch==self.list_epoch&&!self.selection_locked(){
                            if let Some(down)=step{
                                self.navigate(focused_result.or(self.cursor),down);
                            }
                            if result_enter{
                                if let Some(target)=focused_result{self.select(target);}
                            }
                        }
                        let status=self.status();
                        ui_layout::search_status_row(body,&status,self.error.is_some());
                        let epoch=self.list_epoch;
                        let enabled=self.results_ready()&&!guard;
                        let mut clicked=None;
                        let scroll_target=self.cursor.filter(|_|self.scroll_selected);
                        let rows=self.items.iter().enumerate().map(|(index,(score,item))|
                            (available_forms(item).count(),*score>=6,scroll_target.is_some_and(|(i,_)|i==index)));
                        let mut scrolled=false;
                        body.push_id(epoch,|body|{
                            ui_layout::search_result_viewport(body,list_height,rows,|list,index|{
                                let (score,item)=&self.items[index];
                                    let forms=available_forms(item).collect::<Vec<_>>();
                                    let lines=forms.iter().map(|&form|ui_layout::SearchResultLine{
                                        id:result_id(epoch,(index,form)),caption:form.label(),
                                        address:form.address(item).unwrap_or_default(),
                                        selected:self.selected==Some(index)&&self.form==form,
                                        primary:form==AddressForm::Road,
                                    }).collect::<Vec<_>>();
                                    let postcode=if item.postcode.is_empty(){"미등록"}else{item.postcode.as_str()};
                                    let responses=ui_layout::search_result_row(list,postcode,&item.building,*score>=6,&lines,enabled,index==0);
                                    for (form,response) in forms.into_iter().zip(responses){
                                        let target=(index,form);
                                        if response.clicked()&&enabled{clicked=Some(target);}
                                        if self.cursor==Some(target)&&scroll_target.is_some()&&enabled{
                                            if list.clip_rect().contains(response.rect.center()){
                                                response.request_focus();
                                                scrolled=true;
                                            }else{
                                                list.scroll_to_rect(response.rect,Some(Align::Center));
                                                list.ctx().request_repaint();
                                            }
                                        }
                                    }
                            });
                        });
                        if scrolled{self.scroll_selected=false;}
                        if let Some(target)=clicked{self.select(target);}
                        if self.detail_open{ctx.request_repaint();}
                        });
                    });
                }
                let enabled=self.selectable()&&!ime_guard;
                master.footer(|ui|{
                    cancel|=button::action(ui,"취소",theme::ButtonRole::Standard,true).clicked();
                },|ui|{
                    if detail_stage{apply|=button::action(ui,"적용",theme::ButtonRole::Primary,enabled).clicked();}
                });
            });
        });
        popup::modal_foreground_for_window(ctx,WINDOW);
        if !ime_guard&&overlay::take_modal_escape(ctx){cancel=true;}
        if cancel{return Some(self.cancel())}
        if let Some(result)=self.verified.take(){self.reset_results();return Some(Choice::Selected(result))}
        if back{self.back_to_search(ctx);ctx.request_repaint();}
        else if detail_stage&&apply&&!ime_guard{self.choose(ctx);}
        None
    }
}

#[cfg(test)]
mod address_popup_interaction_tests{
    #[test]
    fn idle_address_search_does_not_repeat_the_input_hint(){
        let mut popup=AddressSearchPopup::new("",None,&Value::Null);
        assert!(popup.status().is_empty());
        popup.error=Some("주소 검색 실패".into());
        assert_eq!(popup.status(),"주소 검색 실패");
        popup.error=None;popup.data_date="2026-12-18".into();
        assert_eq!(popup.status(),"검색 결과가 없습니다.");
    }
    use super::*;
    use crate::ui_test_support::{test_context,painted_text_rects};

    #[test]
    fn failed_verification_retains_only_the_selected_draft(){
        let mut chooser=AddressSearchPopup::new("",None,&Value::Null);
        chooser.data_date="test".into();
        chooser.items=vec![(0,Candidate::ui_test_fixture()),(0,Candidate::ui_test_fixture())];
        chooser.due=None;
        chooser.select((0,AddressForm::Road));
        chooser.detail_address="301호".into();
        chooser.finish_request(Request::Verify,Err("검증 실패".into()));
        assert!(chooser.detail_open && chooser.focus_detail && chooser.verified.is_none());
        assert_eq!(chooser.detail_address,"301호");
        assert_eq!(chooser.verify_error.as_deref(),Some("검증 실패"));
        chooser.select((1,AddressForm::Road));
        assert!(chooser.detail_address.is_empty());
        assert!(chooser.verify_error.is_none());
    }

    #[test]
    fn actual_popup_select_edit_ime_and_return_keep_draft(){
        let ctx=test_context();
        let area=Rect::from_min_size(egui::pos2(0.0,0.0),Vec2::new(1024.0,760.0));
        let mut chooser=AddressSearchPopup::new("",None,&Value::Null);
        chooser.query="경의로75번길".into();
        chooser.data_date="synthetic".into();
        chooser.items=vec![(0,Candidate::ui_test_fixture())];
        chooser.due=None;
        let draw=|chooser:&mut AddressSearchPopup,events:Vec<egui::Event>|{
            ctx.run(egui::RawInput{screen_rect:Some(area),events,..Default::default()},|ctx|{
                assert!(chooser.show(ctx,area,false).is_none());
            })
        };
        let visible_rect=|out:&egui::FullOutput,label:&str|{
            let painted=painted_text_rects(out,label);
            assert_eq!(painted.len(),1,"exactly one address-stage caption: {label}");
            let (rect,clip)=painted[0];
            assert!(rect.is_positive()&&clip.expand(0.5).contains_rect(rect),
                "address-stage caption must be fully readable: {label}: {rect:?}/{clip:?}");
            rect
        };
        let visible=|out:&egui::FullOutput,label:&str|visible_rect(out,label).center();
        let click=|chooser:&mut AddressSearchPopup,pos:egui::Pos2|{
            let _=draw(chooser,vec![egui::Event::PointerMoved(pos)]);
            for pressed in [true,false]{
                let _=draw(chooser,vec![egui::Event::PointerButton{
                    pos,button:egui::PointerButton::Primary,pressed,modifiers:egui::Modifiers::NONE}]);
            }
        };
        for _ in 0..4{let _=draw(&mut chooser,vec![]);}
        let out=draw(&mut chooser,vec![]);
        let road="경기도 의정부시 경의로75번길 54";
        let base=road;
        let postal_value=visible_rect(&out,"11652");
        let building_value=visible_rect(&out,"재훈빌라");
        let road_rect=visible_rect(&out,road);
        assert!(postal_value.right()<road_rect.left());
        assert!(road_rect.right()<building_value.left());
        assert!((postal_value.center().y-building_value.center().y).abs()<=0.5);
        assert!(postal_value.center().y>road_rect.center().y);
        assert!(painted_text_rects(&out,"더 보기").is_empty());
        assert!(painted_text_rects(&out,"적용").is_empty(),"search stage does not expose apply");
        assert!(painted_text_rects(&out,"다시 검색").is_empty());
        assert!(visible_rect(&out,"검색").bottom()<=visible_rect(&out,road).top()+1.0);
        click(&mut chooser,visible(&out,road));
        assert!(chooser.detail_open);
        for _ in 0..4{let _=draw(&mut chooser,vec![]);}
        assert!(ctx.memory(|m|m.has_focus(Id::new((WINDOW,"detail")))));
        let detail=draw(&mut chooser,vec![]);
        assert!(painted_text_rects(&detail,"검색").is_empty(),"detail stage must not retain search controls");
        let postcode=visible_rect(&detail,"11652");
        let address=visible_rect(&detail,base);
        let building=visible_rect(&detail,"재훈빌라");
        let label=visible_rect(&detail,"상세주소");
        assert!(building.bottom()<=label.top()+1.0);
        assert!(painted_text_rects(&detail,"주소 검색").is_empty());
        assert!(postcode.bottom()<=address.top()+1.0);
        assert!(address.bottom()<=building.top()+1.0);
        assert!((address.left()-building.left()).abs()<=1.0);
        assert!(building.bottom()<=visible_rect(&detail,"적용").top()+1.0);
        assert!(visible_rect(&detail,"다시 검색").bottom()<=address.top()+1.0);
        let _=draw(&mut chooser,vec![egui::Event::Text("101호".into())]);
        assert_eq!(chooser.detail_address,"101호");
        let _=draw(&mut chooser,vec![egui::Event::Ime(egui::ImeEvent::Enabled),
            egui::Event::Key{key:egui::Key::Enter,physical_key:None,pressed:true,repeat:false,
                modifiers:egui::Modifiers::NONE}]);
        assert!(chooser.detail_open&&chooser.request.is_none());
        let _=draw(&mut chooser,vec![egui::Event::Ime(egui::ImeEvent::Disabled)]);
        let out=draw(&mut chooser,vec![]);
        click(&mut chooser,visible(&out,"다시 검색"));
        assert!(!chooser.detail_open);
        assert_eq!(chooser.detail_address,"101호");
        for _ in 0..4{let _=draw(&mut chooser,vec![]);}
        let out=draw(&mut chooser,vec![]);
        assert!(painted_text_rects(&out,"적용").is_empty());
        assert!(painted_text_rects(&out,"상세주소").is_empty(),"returned search must not retain the detail editor");
        let _=visible_rect(&out,"검색");
        click(&mut chooser,visible(&out,road));
        assert!(chooser.detail_open);
        assert_eq!(chooser.detail_address,"101호");
        assert!(chooser.request.is_none());
    }

    #[test]
    fn long_search_scrolls_past_old_page_and_preserves_lot_selection(){
        let ctx=test_context();
        ctx.style_mut(|style|style.scroll_animation=egui::style::ScrollAnimation::none());
        let area=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(780.0,620.0));
        let mut chooser=AddressSearchPopup::new("",None,&Value::Null);
        chooser.finish_request(Request::First,Ok(Answer::Search(SearchResult{
            rows:(0..80).map(|i|{
                let mut item=Candidate::ui_test_fixture();
                item.road=format!("관측용 도로 {i}");
                item.jibun=format!("관측용 지번 {i}");
                (0,item)
            }).collect(),data_date:"fixture".into(),archive_chain:"fixture".into(),
            detail_address:String::new(),detail_pending:false,refine:false,
        })));
        let draw=|chooser:&mut AddressSearchPopup,events:Vec<egui::Event>|{
            ctx.run(egui::RawInput{screen_rect:Some(area),events,..Default::default()},|ctx|{
                assert!(chooser.show(ctx,area,false).is_none());
            })
        };
        let _=draw(&mut chooser,vec![]);
        let visible=draw(&mut chooser,vec![]);
        assert!(painted_text_rects(&visible,"관측용 도로 70").is_empty());
        assert!(painted_text_rects(&visible,"80건 표시").is_empty());
        assert!(painted_text_rects(&visible,"더 보기").is_empty());
        chooser.navigate(Some((70,AddressForm::Road)),true);
        for _ in 0..8{let _=draw(&mut chooser,vec![]);}
        let target=(70,AddressForm::Lot);
        assert!(ctx.memory(|m|m.has_focus(result_id(chooser.list_epoch,target))));
        let _=draw(&mut chooser,vec![egui::Event::Key{
            key:egui::Key::Enter,physical_key:None,pressed:true,repeat:false,
            modifiers:egui::Modifiers::NONE,
        }]);
        assert!(chooser.detail_open);
        assert_eq!(chooser.selected,Some(70));
        assert_eq!(chooser.form,AddressForm::Lot);
    }

    use serde_json::json;

    fn fixture()->Value{
        json!({"baseAddress":"세종대로 175","detailAddress":"3층",
          "normalizedAddress":"세종대로 175 3층","postcode":"03172",
          "officialAddress":{"matchedAddress":"세종대로 175","verifiedAddress":"세종대로 175 3층",
            "detailAddress":"3층","postcode":"03172","roadAddressManagementNo":"fixture-id"}})
    }

    #[test]
    fn detail_change_roundtrip_keeps_identity_and_clears_suffix(){
        let mut row=json!({"name":"합성"});
        let mut parts=AddressParts::selected(&mut row,&fixture());
        for (detail,expected) in [(" 5층  ","세종대로 175 5층"),("","세종대로 175")]{
            parts.detail=detail.to_owned();
            parts.apply_detail(&mut row);
            assert_eq!(row["address"],expected);
            assert_eq!(row["officialAddress"]["verifiedAddress"],expected);
            assert_eq!(row["officialAddress"]["roadAddressManagementNo"],"fixture-id");
            assert_eq!(row["postcode"],"03172");
            let saved=row.clone();
            parts=AddressParts::restore(&row).unwrap();
            assert_eq!(parts.detail,detail.trim());
            parts.apply_detail(&mut row);
            assert_eq!(row,saved);
        }
    }

    #[test]
    fn unverified_and_conflicting_rows_are_never_split(){
        let mut row=json!({"address":"원문 (본관)  102호"});
        assert!(AddressParts::restore(&row).is_none());
        AddressParts::selected(&mut row,&fixture());
        row["postcode"]=json!("01234");
        assert!(AddressParts::restore(&row).is_none());
        row["postcode"]=json!("03172");
        row["officialAddress"]["matchedAddress"]=json!("세종대로");
        assert!(AddressParts::restore(&row).is_none());
    }

    #[test]
    fn selection_without_postcode_does_not_inherit_evidence(){
        let mut row=json!({});
        AddressParts::selected(&mut row,&fixture());
        let mut result=fixture();
        result["postcode"]=json!("");
        result["officialAddress"]=Value::Null;
        let mut parts=AddressParts::selected(&mut row,&result);
        parts.detail="본관".into();
        parts.apply_detail(&mut row);
        assert_eq!(row["address"],"세종대로 175 본관");
        assert!(row["officialAddress"].is_null());
        assert_eq!(row["postcode"],"");
    }
}
