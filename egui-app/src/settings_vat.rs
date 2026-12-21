//! Sales-channel VAT sentences and non-persistent calculation preview.
use crate::{button, input, table, theme, typography};
#[cfg(test)]
use crate::{dropdown, popup};
use crate::ui_layout::geometry::{CardWidthPolicy, UiWidthPolicyExt};
use eframe::egui::{self, Ui};
use serde_json::{json, Value};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct VatChoices {
    item_input_included: bool,
    freight_input_included: bool,
    item_default_included: bool,
    freight_default_included: bool,
}

impl VatChoices {
    fn from_policy(policy: &Value) -> Self {
        let retail = policy["transactionType"] == "B2C";
        let rules = &policy["vat"]["lineRules"];
        Self {
            item_input_included: rules["itemInputIncluded"].as_bool().unwrap_or(false),
            freight_input_included: rules["freightInputIncluded"].as_bool().unwrap_or(false),
            item_default_included: rules["itemDefaultIncluded"].as_bool().unwrap_or(retail),
            freight_default_included: rules["freightDefaultIncluded"].as_bool().unwrap_or(retail),
        }
    }

    fn write(self, policy: &mut Value) {
        policy["vat"]["lineRules"] = json!({
            "itemInputIncluded": self.item_input_included,
            "freightInputIncluded": self.freight_input_included,
            "itemDefaultIncluded": self.item_default_included,
            "freightDefaultIncluded": self.freight_default_included,
        });
    }
}

#[cfg(test)]
fn edit_choice(ui: &mut Ui, value: &mut bool, labels: [&str; 2], width: f32) -> bool {
    let mut selected = false;
    let caption = labels[usize::from(*value)];
    dropdown::management_dropdown(ui, caption, width, true, |menu| {
        for (index, label) in labels.into_iter().enumerate() {
            selected |= dropdown::management_dropdown_option(menu, value, index == 1, label).clicked();
        }
    });
    selected
}

#[cfg(test)]
fn sentence(ui: &mut Ui, id: &str, prefix: &str, value: &mut bool, options: [&str; 2], suffix: &str) -> bool {
    let choice_width = options.iter()
        .map(|label| typography::management_control_text_galley(
            ui, label, theme::text_ink(theme::TextRole::Value, theme::TextState::Normal)).size().x)
        .fold(0.0, f32::max) + 2.0 * theme::SPACE_24;
    ui.push_id(id, |ui| {
        let height = theme::ACTION_STANDARD_HEIGHT.max(ui.spacing().interact_size.y);
        ui.spacing_mut().interact_size.y = height;
        super::settings_layout::selection_sentence(ui, prefix, suffix,
            |line| edit_choice(line, value, options, choice_width))
    }).inner
}

#[cfg(test)]
fn vat_card(ui: &mut Ui, body: impl FnOnce(&mut Ui) -> bool) -> egui::InnerResponse<bool> {
    crate::card::measured_management_section_card(ui, |ui| {
        ui.apply_shared_width(CardWidthPolicy::FillAvailable, ui.available_width());
        body(ui)
    })
}

/// Existing routes remain byte-for-byte unchanged until an actual option changes.
#[cfg(test)]
fn controls(ui: &mut Ui, policy: &mut Value, preview: &mut VatExampleDisclosure) {
    let mut choices = VatChoices::from_policy(policy);
    popup::modal_form_row_spacing(ui);
    let input_labels = ["포함되지 않은", "포함된"];
    let trade_labels = ["별도로", "포함으로"];
    let mut configured = vat_card(ui, |ui| {
        ui.label(typography::subsection_heading("상품"));
        let input = sentence(ui, "vat-product-input", "가격표에 적힌 금액은 부가세가",
            &mut choices.item_input_included, input_labels, "금액입니다.");
        let trade = sentence(ui, "vat-product-trade", "이 판매경로에서는 주로 상품을 부가세",
            &mut choices.item_default_included, trade_labels, "거래합니다.");
        input || trade
    }).inner;
    ui.add_space(theme::SPACE_8);
    configured |= vat_card(ui, |ui| {
        ui.label(typography::subsection_heading("운임"));
        let input = sentence(ui, "vat-freight-input", "운임표에 적힌 금액은 부가세가",
            &mut choices.freight_input_included, input_labels, "금액입니다.");
        let trade = sentence(ui, "vat-freight-trade", "이 판매경로에서는 주로 운임을 부가세",
            &mut choices.freight_default_included, trade_labels, "청구합니다.");
        input || trade
    }).inner;
    if configured {
        choices.write(policy);
        preview.example = None;
    }
    ui.add_space(theme::SPACE_8);
    preview.show(ui, choices, policy["vat"]["rateBps"].as_i64().unwrap_or(1000),false,ExampleScope::Both);
}


#[derive(Clone,Copy)]
pub(super) struct InterviewAnswers{input:bool,charge:bool}
impl InterviewAnswers{
    pub(super) fn new(answered:bool)->Self{Self{input:answered,charge:answered}}
    pub(super) fn input_answered(self)->bool{self.input}
    pub(super) fn ready(self)->bool{self.input&&self.charge}
}

fn interview_boolean(ui:&mut Ui,id:&str,prefix:&str,question:&str,current:Option<bool>,labels:[String;2])->Option<bool>{
    let mut value=match current{Some(false)=>"no",Some(true)=>"yes",None=>""}.to_owned();
    super::interview_dropdown(ui,id,prefix,question,&mut value,&[("no".into(),labels[0].clone()),("yes".into(),labels[1].clone())],None);
    match value.as_str(){"no"=>Some(false),"yes"=>Some(true),_=>None}
}
pub(super) fn interview_input(ui:&mut Ui,policy:&mut Value,preview:&mut VatExampleDisclosure,answers:&mut InterviewAnswers,freight:bool,editing:bool){
    let mut choices=VatChoices::from_policy(policy);
    let (key,input)=if freight{
        ("vat-freight-input",&mut choices.freight_input_included)
    }else{
        ("vat-product-input",&mut choices.item_input_included)
    };
    let current=answers.input.then_some(*input);
    let prefix=if freight{"택배 운임표에 적힌 금액은"}else{"상품 가격표에 적힌 금액은"};
    let picked=interview_boolean(ui,key,prefix,if freight{"부가세가 포함된 금액인가요?"}else{"부가세가 포함된 가격인가요?"},current,
        ["부가세 별도 가격입니다.".into(),"부가세가 포함된 가격입니다.".into()]);
    if let Some(picked)=picked.filter(|picked|Some(*picked)!=current){
        if !editing{answers.charge=false;}
        *input=picked;
        answers.input=true;
        write_interview_choices(policy,preview,choices);
    }
}
pub(super) fn interview_charge(ui:&mut Ui,policy:&mut Value,preview:&mut VatExampleDisclosure,answers:&mut InterviewAnswers,freight:bool){
    let mut choices=VatChoices::from_policy(policy);
    let (key,table,subject,input,charge)=if freight{
        ("vat-freight-charge","운임표","택배비는",choices.freight_input_included,&mut choices.freight_default_included)
    }else{
        ("vat-product-charge","가격표","상품 가격은",choices.item_input_included,&mut choices.item_default_included)
    };
    let rate=policy["vat"]["rateBps"].as_i64().unwrap_or(1000) as f64/100.0;
    let labels=if input{
        [format!("{table}에서 부가세를 뺀 금액으로 청구합니다."),format!("{table} 금액 그대로 청구합니다.")]
    }else{
        [format!("{table} 금액만 청구합니다."),format!("{table} 금액 + 부가세 {rate}%를 청구합니다.")]
    };
    let current=answers.charge.then_some(*charge);
    let picked=interview_boolean(ui,key,&format!("거래처와 따로 정한 조건이 없으면 {subject}"),"어떻게 청구하나요?",current,labels);
    if let Some(picked)=picked.filter(|picked|Some(*picked)!=current){
        *charge=picked;
        answers.charge=true;
        write_interview_choices(policy,preview,choices);
    }
}
fn write_interview_choices(policy:&mut Value,preview:&mut VatExampleDisclosure,choices:VatChoices){
    choices.write(policy);
    policy["vat"]["lineRules"]["chargeByTradeMode"]=json!(true);
    preview.example=None;
}
pub(super) fn interview_preview_label(freight:bool)->&'static str{
    if freight{"상품 가격과 택배비 계산 예시 보기"}else{"상품 가격 계산 예시 보기"}
}
pub(super) fn interview_preview(ui:&mut Ui,policy:&Value,preview:&mut VatExampleDisclosure,freight:bool) {
    let scope=if freight{ExampleScope::Both}else{ExampleScope::Product};
    let trigger=button::action(ui,interview_preview_label(freight),crate::theme::ButtonRole::Standard,true);
    crate::overlay::show_menu(&trigger,None,|popup|{
        let width=(popup.ctx().content_rect().width()-theme::SPACE_24).clamp(1.0,700.0);
        popup.apply_shared_width(CardWidthPolicy::Fixed,width);
        preview.example.get_or_insert_with(||VatExample::configured(
            VatChoices::from_policy(policy),policy["vat"]["rateBps"].as_i64().unwrap_or(1000),
            policy["vat"]["lineRules"]["chargeByTradeMode"]==true
        )).show_table_scope(popup,scope);
    });
}
struct ExampleRow {
    input: String,
    input_included: bool,
    transaction_included: bool,
}

const MAX_EXAMPLE_INPUT: i64 = 999_999_999;

impl ExampleRow {
    fn new(input_included: bool, transaction_included: bool) -> Self {
        Self { input: "3,000".into(), input_included, transaction_included }
    }
    #[cfg(test)]
    fn quote(&self, rate: i64) -> Option<(i64, i64, i64)> {self.quote_by_mode(rate,false)}
    fn quote_by_mode(&self, rate:i64,charge_by_trade_mode:bool) -> Option<(i64, i64, i64)> {
        let amount = input::parse_money_input(&self.input).filter(|n| *n <= MAX_EXAMPLE_INPUT)?;
        let (_,tax,total)=if charge_by_trade_mode{
            bando_data_access::native_rules::line_vat_charge_amounts(amount,self.input_included,self.transaction_included,rate)
        }else{
            bando_data_access::native_rules::line_vat_amounts(amount,self.input_included,self.transaction_included,rate)
        }?;
        // The example displays tax separately, regardless of the trade-price convention.
        Some((total.checked_sub(tax)?,tax,total))
    }
}

/// Preview state is scoped to the channel editor and never saved into its policy.
#[derive(Default)]
pub(super) struct VatExampleDisclosure {
    #[cfg(test)]
    initialized: bool,
    example: Option<VatExample>,
}

#[derive(Clone,Copy,Hash)]
enum ExampleScope{Product,Both}
impl ExampleScope{
    fn indices(self)->&'static [usize]{
        match self{Self::Product=>&[0],Self::Both=>&[0,1]}
    }
}
#[cfg(test)]
impl VatExampleDisclosure {
    fn show(&mut self, ui: &mut Ui, choices: VatChoices, rate: i64,charge_by_trade_mode:bool,scope:ExampleScope) {
        let salt = ("channel-vat-example-disclosure",scope);
        if !self.initialized {
            let id = ui.make_persistent_id(salt);
            let mut state = egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, false);
            state.set_open(false);
            state.store(ui.ctx());
            self.initialized = true;
        }
        button::collapsing_header("계산 예시 보기")
            .id_salt(salt)
            .default_open(false)
            .show_unindented(ui, |ui| {
                self.example.get_or_insert_with(|| VatExample::configured(choices, rate,charge_by_trade_mode)).show_table_scope(ui,scope);
            });
    }
}

struct VatExample {
    rows: [ExampleRow; 2],
    rate: i64,
    charge_by_trade_mode:bool,
}

fn won(value: i64) -> String {
    format!("{}원", input::money_edit_text(value))
}

impl VatExample {
    #[cfg(test)]
    fn new(choices: VatChoices,rate:i64)->Self {Self::configured(choices,rate,false)}
    fn configured(choices: VatChoices, rate: i64,charge_by_trade_mode:bool) -> Self {
        Self {
            rows: [ExampleRow::new(choices.item_input_included, choices.item_default_included),
                ExampleRow::new(choices.freight_input_included, choices.freight_default_included)],
            rate,charge_by_trade_mode,
        }
    }

    #[cfg(test)]
    fn show_table(&mut self,ui:&mut Ui){self.show_table_scope(ui,ExampleScope::Both);}
    fn show_table_scope(&mut self, ui: &mut Ui,scope:ExampleScope) {
        let indices=scope.indices();
        use typography::ManagementTableCellRole::{Money,Text};
        let trade_labels = ["별도", "포함"];
        let mode_width = table::joined_choice_cell_min_width(ui, trade_labels);
        let amount_width = |amount:i64|
            typography::management_table_cell_galley(ui,&won(amount),Money).size().x.ceil()+theme::SPACE_8;
        let nine_digits=amount_width(MAX_EXAMPLE_INPUT);
        let total_width=amount_width(4*MAX_EXAMPLE_INPUT);
        let wide=[40.0,theme::PRODUCT_TABLE_PRICE_WIDTH,mode_width,nine_digits,nine_digits,total_width];
        let available=ui.available_rect_before_wrap().intersect(ui.clip_rect()).width();
        // Reserve from the viewport, not the live amount. Six columns fit at the
        // ordinary width by using the actual minimum of the joined choice.
        // In a wider viewport also reserve the longest amount in every column.
        let widths=if available>=wide.iter().sum::<f32>()+7.0*theme::SPACE_8{wide}
            else{[40.0,100.0,mode_width,109.0,100.0,nine_digits]};
        let columns = table::RegistryColumns::balanced_text(widths,1).left_text_headings();
        let mut gross_column = egui::Rect::NOTHING;
        let tax_heading=format!("부가세({}%)",self.rate as f64/100.0);
        table::registry_table_reserved_rows(ui, "channel-vat-example-rows",
            ["구분", "입력 금액", "거래 방식", "공급가액", tax_heading.as_str(), "합계"],
            columns, indices.len(), indices.len(), None, |_| table::RowTone::SelectedIf(false),
            |row, [name, amount, mode, transaction, tax, gross], row_index, rect| {
                let index = indices[row_index];
                gross_column = gross;
                let entry = &mut self.rows[index];
                table::registry_cell(row, name, ["상품", "운임"][index], Text, false, ("vat-example-name", index));
                table::worksheet_money_cell(row, ("vat-example-input", index), amount, rect, true, |editor| {
                    let before = entry.input.clone();
                    if table::worksheet_money_field(editor, &mut entry.input).changed()
                        && (entry.input.chars().filter(char::is_ascii_digit).count() > 9
                            || input::parse_money_input(&entry.input).is_some_and(|n| n > MAX_EXAMPLE_INPUT)) {
                        entry.input = before;
                    }
                });
                let options = [(trade_labels[0], !entry.transaction_included, true),
                    (trade_labels[1], entry.transaction_included, true)];
                if let Some(index) = table::joined_choice_cell(row, ("vat-example-mode", index), mode, rect, &options) {
                    entry.transaction_included = index == 1;
                }
                let values = entry.quote_by_mode(self.rate,self.charge_by_trade_mode).map(|(transaction, tax, gross)| [transaction, tax, gross]);
                for (index, cell) in [transaction, tax, gross].into_iter().enumerate() {
                    let amount = values.map(|values| won(values[index])).unwrap_or_else(|| "—".into());
                    table::worksheet_money_text(row, cell, &amount, theme::TextState::Normal);
                }
            });
        let total = indices.iter().try_fold(0_i64, |total, &index|
            total.checked_add(self.rows[index].quote_by_mode(self.rate, self.charge_by_trade_mode)?.2))
            .map(won).unwrap_or_else(|| "—".into());
        ui.add_space(theme::SPACE_8);
        let height = theme::MANAGEMENT_COMPACT_ROW_HEIGHT;
        let width = ui.available_width();
        crate::ui_layout::fixed_row(ui, egui::vec2(width, height),
            egui::Layout::left_to_right(egui::Align::Center), |line| {
                if !gross_column.is_positive() { return; }
                let bounds = line.max_rect();
                let total_left=(gross_column.right()-total_width).max(bounds.left());
                let amount_cell = egui::Rect::from_x_y_ranges(total_left..=gross_column.right(), bounds.y_range());
                let label_width = (amount_cell.left() - bounds.left() - theme::SPACE_8).max(0.0);
                crate::ui_layout::fixed_row(line, egui::vec2(label_width, height),
                    egui::Layout::right_to_left(egui::Align::Center), |label_slot| {
                        label_slot.label(typography::form_control_label("고객에게 청구하는 총 금액"));
                    });
                table::worksheet_money_text(line, amount_cell, &total, theme::TextState::Normal);
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vat_cards_fill_the_column_and_sentence_fragments_share_the_dropdown_center() {
        use crate::ui_test_support::{begin_component_geometry, finish_component_geometry, painted_labels, test_context};
        let ctx = test_context();
        for width in [625.0, 648.0] {
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width + 16.0, 800.0));
            let mut policy = json!({"transactionType":"B2B"});
            let mut preview = VatExampleDisclosure::default();
            let mut content = egui::Rect::NOTHING;
            let output = ctx.run(egui::RawInput { screen_rect:Some(screen), ..Default::default() }, |ctx| {
                begin_component_geometry();
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.set_max_width(width);
                    content = ui.available_rect_before_wrap();
                    controls(ui, &mut policy, &mut preview);
                });
            });
            let parts = finish_component_geometry(screen);
            let cards: Vec<_> = parts.iter().filter(|sample| sample.role=="card").collect();
            assert_eq!(cards.len(), 2);
            for card in cards {
                assert!((card.rect.left()-content.left()).abs()<=0.5 && (card.rect.right()-content.right()).abs()<=0.5,
                    "VAT card must align to both form edges: {:?} in {content:?}", card.rect);
            }
            let choices: Vec<_> = parts.iter().filter(|sample| sample.role=="dropdown").collect();
            assert_eq!(choices.len(), 4);
            let labels = painted_labels(&output,screen);
            for choice in &choices {
                let rect=choice.rect;
                for left in [true,false] {
                    let adjacent = labels.iter().filter(|label| if left { label.ink.right() <= rect.left()+0.5 }
                        else { label.ink.left() >= rect.right()-0.5 })
                        .min_by(|a,b|(a.rect.center().y-rect.center().y).abs().total_cmp(&(b.rect.center().y-rect.center().y).abs()))
                        .unwrap_or_else(|| panic!("sentence side left={left} not painted around {rect:?}: {labels:?}"));
                    assert!(rect.y_range().contains(adjacent.baseline),
                        "sentence baseline must stay inside the control row: {adjacent:?} at {rect:?}");
                }
            }
            for row in [0,1] {
                assert!((choices[row].rect.left()-choices[row+2].rect.left()).abs()<=0.5,
                    "corresponding product and freight selectors must align");
            }
        }
    }

    #[test]
    fn vat_sentences_align_painted_glyphs_with_dropdowns() {
        use crate::ui_test_support::{painted_labels, test_context};
        for scale in [1.0, 1.25, 1.5] {
            let ctx = test_context();
            ctx.set_pixels_per_point(scale);
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(664.0, 800.0));
            let mut policy = json!({"transactionType":"B2B"});
            let mut preview = VatExampleDisclosure::default();
            let output = ctx.run(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| controls(ui, &mut policy, &mut preview));
            });
            let labels = painted_labels(&output, screen);
            for (prefix, suffix) in [
                ("가격표에 적힌 금액은 부가세가", "금액입니다."),
                ("이 판매경로에서는 주로 상품을 부가세", "거래합니다."),
                ("운임표에 적힌 금액은 부가세가", "금액입니다."),
                ("이 판매경로에서는 주로 운임을 부가세", "청구합니다."),
            ] {
                let before = labels.iter().find(|l| l.text == prefix).expect(prefix);
                let choice = labels.iter().find(|l| {
                    matches!(l.text.as_str(), "포함되지 않은" | "포함된" | "별도로" | "포함으로")
                        && (l.rect.center().y - before.rect.center().y).abs() < 8.0
                }).expect("painted selector caption on sentence row");
                let after = labels.iter().filter(|l| l.text == suffix)
                    .min_by(|a, b| (a.baseline - before.baseline).abs()
                        .total_cmp(&(b.baseline - before.baseline).abs())).expect(suffix);
                for part in [before, choice, after] {
                    assert_eq!(part.font.as_ref(), Some(&egui::FontId::proportional(16.0)), "{scale}x: {}", part.text);
                    assert!((part.baseline - before.baseline).abs() * output.pixels_per_point <= 1.01,
                        "{scale}x: painted baselines differ for {prefix} and {}: {} vs {}",
                        part.text, before.baseline, part.baseline);
                }
                assert!(before.ink.right() < choice.ink.left() && choice.ink.right() < after.ink.left(),
                    "{scale}x: overlapping or reversed text in {prefix}");
            }
        }
    }

    #[test]
    fn delivery_sentences_keep_the_shared_baseline() {
        use crate::ui_test_support::{painted_labels,test_context};
        for scale in [1.0,1.25,1.5] {
            let ctx=test_context();
            ctx.set_pixels_per_point(scale);
            let screen=egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(664.0,800.0));
            let mut row=json!({"policy":{"freight":"DELIVERY_GROUP"}});
            let mut answered=false;
            let output=ctx.run(egui::RawInput{screen_rect:Some(screen),..Default::default()},|ctx|{
                egui::CentralPanel::default().show(ctx,|ui|{
                    popup::modal_form_row_spacing(ui);
                    let mut minimum_confirmed=false;
                    super::super::show_channel_free_parcel_controls(ui,&mut row,&mut answered,&mut minimum_confirmed);
                });
            });
            let labels=painted_labels(&output,screen);
            for (prefix, fragments) in [
                ("택배로 보낼 때", &["상품 합계가 일정 금액 이상이면 택배비가 무료인가요?"][..]),
            ] {
                let before=labels.iter().find(|l|l.text==prefix).expect(prefix);
                for fragment in fragments {
                    let part=labels.iter().find(|l|l.text==*fragment).expect(fragment);
                    assert_eq!(part.font.as_ref(),Some(&egui::FontId::proportional(16.0)));
                    assert!((part.baseline-before.baseline).abs()*output.pixels_per_point<=1.01,
                        "{scale}x: {prefix} and {fragment} do not share a baseline: {} / {}",
                        before.baseline,part.baseline);
                }
            }
        }
    }

    #[test]
    fn interview_product_and_freight_share_approved_charge_labels_for_tax_exclusive_rates() {
        use crate::ui_test_support::{painted_labels,test_context};
        for (freight, table, input_key, charge_key) in [
            (false, "가격표", "itemInputIncluded", "itemDefaultIncluded"),
            (true, "운임표", "freightInputIncluded", "freightDefaultIncluded"),
        ] {
            for (charge, rate, expected) in [
                (false, 1000, format!("{table} 금액만 청구합니다.")),
                (true, 1000, format!("{table} 금액 + 부가세 10%를 청구합니다.")),
                (true, 750, format!("{table} 금액 + 부가세 7.5%를 청구합니다.")),
            ] {
                let ctx=test_context();
                let screen=egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(700.0,600.0));
                let mut policy=json!({"vat":{"rateBps":rate,"lineRules":{}}});
                policy["vat"]["lineRules"][input_key]=json!(false);
                policy["vat"]["lineRules"][charge_key]=json!(charge);
                let before=policy.clone();
                let mut preview=VatExampleDisclosure::default();
                let mut answers=InterviewAnswers::new(true);
                let output=ctx.run(egui::RawInput{screen_rect:Some(screen),..Default::default()},|ctx|{
                    egui::CentralPanel::default().show(ctx,|ui|{
                        interview_charge(ui,&mut policy,&mut preview,&mut answers,freight);
                    });
                });
                assert!(painted_labels(&output,screen).iter().any(|l|l.text==expected), "{expected}");
                assert_eq!(policy,before);
            }
        }
    }

    #[test]
    fn rendered_example_trade_selectors_fit_inside_both_table_rows() {
        use crate::ui_test_support::{begin_component_geometry, finish_component_geometry, test_context};
        for scale in [1.0, 1.25, 1.5] {
            for width in [625.0, 639.0, 648.0] {
                let ctx = test_context();
                ctx.set_pixels_per_point(scale);
                let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width + 16.0, 800.0));
                let mut example = VatExample::new(VatChoices {
                    item_input_included: false, item_default_included: false,
                    freight_input_included: true, freight_default_included: true,
                }, 10);
                let _ = ctx.run(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ctx| {
                    begin_component_geometry();
                    egui::CentralPanel::default().show(ctx, |ui| {
                        ui.set_max_width(width);
                        example.show_table(ui);
                    });
                });
                let geometry = finish_component_geometry(screen);
                let groups: Vec<_> = geometry.iter().filter(|sample| sample.role == "segmented frame").collect();
                assert_eq!(groups.len(), 2);
                for group in groups {
                    assert!(group.clip.expand(0.25).contains_rect(group.rect),
                        "trade selector clipped at {scale}x, {width}pt: {:?} in {:?}", group.rect, group.clip);
                    assert!((group.rect.center().x-group.clip.center().x).abs() <= 1.0,
                        "trade selector must be centered in its slot");
                }
            }
        }
    }

    #[test]
    fn projecting_legacy_choices_does_not_enable_tax_or_rewrite_settings() {
        let mut policy = json!({"transactionType":"B2C","vat":{"enabled":false,"rateBps":0}});
        let saved = policy.clone();
        let choices = VatChoices::from_policy(&policy);
        assert!(choices.item_default_included && choices.freight_default_included);
        assert_eq!(policy, saved);
        VatChoices { item_input_included:true, freight_default_included:false, ..choices }.write(&mut policy);
        assert_eq!(policy["vat"]["rateBps"], 0);
        assert_eq!(policy["vat"]["enabled"], false);
        assert!(VatChoices::from_policy(&policy).item_input_included);
        assert!(!VatChoices::from_policy(&policy).freight_default_included);
    }

    #[test]
    fn rendered_example_total_has_fixed_right_edge_and_room_for_nine_digits() {
        use crate::ui_test_support::{painted_text_rects, test_context};
        let ctx = test_context();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(641.0, 680.0));
        let choices = VatChoices {
            item_input_included: false, freight_input_included: true,
            item_default_included: false, freight_default_included: true,
        };
        let mut example = VatExample::new(choices, 1000);
        let mut draw = |expected: &str| {
            let mut measured = None;
            for frame in 0..6 {
                let output = ctx.run(egui::RawInput { screen_rect:Some(screen), ..Default::default() }, |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        ui.set_max_width(625.0);
                        example.show_table(ui);
                    });
                });
                if frame == 5 {
                    let painted = painted_text_rects(&output, expected);
                    assert_eq!(painted.len(), 1, "total must be painted once: {expected}");
                    let (text, clip) = painted[0];
                    assert!(clip.expand(0.5).contains_rect(text), "total was clipped: {text:?} in {clip:?}");
                    let labels=crate::ui_test_support::painted_labels(&output,screen);
                    let heading=labels.iter().find(|item|item.text=="고객에게 청구하는 총 금액").expect("total caption");
                    assert_eq!(heading.font.as_ref().map(|font|font.size),Some(16.0));
                    let label=heading.ink;
                    assert!(painted_text_rects(&output,&heading.text)[0].1.expand(0.5).contains_rect(label));
                    assert!(label.right() + theme::SPACE_8 <= text.left());
                    assert!((label.center().y - text.center().y).abs() <= 3.0,
                        "total must sit on the same line as its label: {label:?}, {text:?}");
                    measured = Some(text.right());
                }
            }
            measured.unwrap()
        };
        let short = draw("6,300원");
        drop(draw);
        example.rows[0].input = "300,000,000".into();
        example.rows[1].input = "200,000,000".into();
        let mut right = None;
        for _ in 0..6 {
            let output = ctx.run(egui::RawInput { screen_rect:Some(screen), ..Default::default() }, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.set_max_width(625.0);
                    example.show_table(ui);
                });
            });
            let (text, clip) = painted_text_rects(&output, "530,000,000원")[0];
            assert!(clip.expand(0.5).contains_rect(text), "nine digits must be fully visible");
            for expected in ["\u{d569}\u{acc4}", "330,000,000\u{c6d0}", "200,000,000\u{c6d0}"] {
                let painted = painted_text_rects(&output, expected);
                assert!(!painted.is_empty(), "missing table heading or gross amount: {expected}");
                assert!(painted.iter().all(|(text, clip)| clip.expand(0.5).contains_rect(*text)),
                    "table heading or gross amount clipped: {expected}: {painted:?}");
            }
            right = Some(text.right());
        }
        assert!((short - right.unwrap()).abs() <= 0.5);
    }

    #[test]
    fn sales_settings_calculation_example_expands_inline_and_never_opens_a_window() {
        use crate::ui_test_support::{painted_text_rects, test_context};
        let ctx = test_context();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1920.0, 1080.0));
        let mut policy = json!({"transactionType":"B2B","vat":{"rateBps":1000}});
        let original = policy.clone();
        let mut preview = VatExampleDisclosure::default();
        let mut time = 0.0;
        let mut draw = |preview: &mut VatExampleDisclosure, events| {
            time += 0.05;
            ctx.run(egui::RawInput { screen_rect: Some(screen), time: Some(time), events, ..Default::default() }, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.set_max_width(625.0);
                    controls(ui, &mut policy, preview);
                    ui.label("다음 설정");
                });
            })
        };
        let initial = draw(&mut preview, vec![]);
        assert!(painted_text_rects(&initial, "거래 방식").is_empty());
        assert!(preview.example.is_none());
        let header = painted_text_rects(&initial, "계산 예시 보기")[0].0;
        let click = |pressed| egui::Event::PointerButton {
            pos: header.center(), button: egui::PointerButton::Primary,
            pressed, modifiers: egui::Modifiers::NONE,
        };
        let _ = draw(&mut preview, vec![egui::Event::PointerMoved(header.center()), click(true)]);
        let _ = draw(&mut preview, vec![click(false)]);
        let mut open = draw(&mut preview, vec![]);
        for _ in 0..10 { open = draw(&mut preview, vec![]); }
        let (table_heading, table_clip) = painted_text_rects(&open, "거래 방식")[0];
        let next = painted_text_rects(&open, "다음 설정")[0].0;
        assert!(table_clip.expand(0.5).contains_rect(table_heading));
        assert!(header.bottom() < table_heading.top() && table_heading.bottom() < next.top());
        assert!(painted_text_rects(&open, "닫기").is_empty(), "inline preview has no secondary dialog");
        let _ = draw(&mut preview, vec![click(true)]);
        let _ = draw(&mut preview, vec![click(false)]);
        let mut closed = draw(&mut preview, vec![]);
        for _ in 0..10 { closed = draw(&mut preview, vec![]); }
        assert!(painted_text_rects(&closed, "거래 방식").is_empty());
        assert!(preview.example.is_some(), "collapse keeps the temporary example draft");
        let mut reopened_editor = VatExampleDisclosure::default();
        let _ = draw(&mut reopened_editor, vec![]);
        assert!(reopened_editor.example.is_none());
        drop(draw);
        assert_eq!(policy, original);
    }

    #[test]
    fn interview_calculation_examples_show_product_or_both_without_moving_the_form() {
        use crate::ui_test_support::{assert_rect_geometry,painted_text_rects,test_context};
        for freight in [false,true]{
            let ctx=test_context();
            let screen=egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1920.0,1080.0));
            let mut preview=VatExampleDisclosure::default();
            let policy=json!({"transactionType":"B2B","vat":{"rateBps":1000,"lineRules":{
                "itemInputIncluded":true,"itemDefaultIncluded":true,
                "freightInputIncluded":false,"freightDefaultIncluded":true,"chargeByTradeMode":true
            }}});
            let mut time=0.0;
            let mut render=|events|{
                time+=0.05;
                ctx.run(egui::RawInput{screen_rect:Some(screen),time:Some(time),events,..Default::default()},|ctx|{
                    egui::CentralPanel::default().show(ctx,|ui|{
                        ui.label("앞 질문");
                        interview_preview(ui,&policy,&mut preview,freight);
                        ui.label("다음 질문");
                    });
                })
            };
            let closed=render(vec![]);
            assert!(painted_text_rects(&closed,"거래 방식").is_empty());
            let caption=if freight{"상품 가격과 택배비 계산 예시 보기"}else{"상품 가격 계산 예시 보기"};
            let button=painted_text_rects(&closed,caption)[0].0.center();
            let click=|pos,pressed|egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,
                pressed,modifiers:egui::Modifiers::NONE};
            let _=render(vec![egui::Event::PointerMoved(button),click(button,true)]);
            let _=render(vec![click(button,false)]);
            let mut open=render(vec![]);
            for _ in 0..4{open=render(vec![]);}
            for label in ["앞 질문","다음 질문",caption]{
                assert_rect_geometry(label,painted_text_rects(&closed,label)[0].0,
                    painted_text_rects(&open,label)[0].0,0.5);
            }
            assert!(!painted_text_rects(&open,"상품").is_empty());
            assert_eq!(!painted_text_rects(&open,"운임").is_empty(),freight);
            assert!(painted_text_rects(&open,"입력 금액 (원)").is_empty());
            for caption in ["입력 금액","공급가액","부가세(10%)","2,727원","273원"]{
                assert!(!painted_text_rects(&open,caption).is_empty(),"missing example label: {caption}");
            }
            let units=painted_text_rects(&open,"원");
            assert_eq!(units.len(),if freight{2}else{1});
            assert!(units.iter().all(|(unit,clip)|clip.expand(0.5).contains_rect(*unit)));

            let total = if freight {"6,300원"} else {"3,000원"};
            let footer = painted_text_rects(&open, total).into_iter()
                .max_by(|(a, _), (b, _)| a.center().y.total_cmp(&b.center().y)).unwrap();
            let gross = painted_text_rects(&open, "3,000원").into_iter()
                .filter(|(cell, _)| cell.center().y < footer.0.center().y)
                .map(|(cell, _)| cell.right()).fold(f32::NEG_INFINITY, f32::max);
            assert!((footer.0.right() - gross).abs() <= 0.5, "total must share the gross column right edge");
            assert!(footer.1.expand(0.5).contains_rect(footer.0), "total must not be clipped");
            let outside=egui::pos2(950.0,420.0);
            let _=render(vec![egui::Event::PointerMoved(outside),click(outside,true)]);
            let _=render(vec![click(outside,false)]);
            for _ in 0..4{open=render(vec![]);}
            assert!(painted_text_rects(&open,"거래 방식").is_empty());
        }
    }

    #[test]
    fn example_net_and_tax_add_up_in_both_price_modes(){
        for (raw,input_included) in [("10,000",false),("11,000",true)]{
            let mut row=ExampleRow::new(input_included,true);
            row.input=raw.into();
            for (charge,expected) in [(true,(10000,1000,11000)),(false,(10000,0,10000))]{
                row.transaction_included=charge;
                assert_eq!(row.quote_by_mode(1000,true),Some(expected));
            }
        }
    }

    #[test]
    fn example_separate_and_included_show_the_same_gross_with_independent_inputs() {
        let mut row = ExampleRow::new(false, false);
        assert_eq!(row.quote(1000), Some((3000,300,3300)));
        row.transaction_included = true;
        assert_eq!(row.quote(1000), Some((3000,300,3300)));
        row.input_included = true;
        assert_eq!(row.quote(1000), Some((2727,273,3000)));
        row.transaction_included = false;
        assert_eq!(row.quote(1000), Some((2727,273,3000)));
        row.input = "999,999,999".into();
        assert!(row.quote(1000).is_some());
        row.input = "1,000,000,000".into();
        assert!(row.quote(1000).is_none());
        row.input.clear();
        assert!(row.quote(1000).is_none());
    }
}
