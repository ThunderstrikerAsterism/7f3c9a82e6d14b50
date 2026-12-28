import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
const read = (path) => readFileSync(new URL("../" + path, import.meta.url), "utf8");

test("manual final application is Rust-owned and failure preserves draft", () => {
  const view = read("src/orders/ManualClassification.tsx");
  const router = read("crates/bando-data-access/src/business_core/rules/mod.rs");
  assert.match(view, /"rules", "apply_manual_classification"/);
  assert.match(view, /latestInputs\.current\.order !== submittedOrder/);
  assert.match(view, /latestInputs\.current\.model !== submittedModel/);
  assert.doesNotMatch(view, /\bapplyManual\(/);
  assert.match(router, /"apply_manual_classification" => match str_field/);
  assert.match(router, /manual_draft::execute/);
  assert.match(router, /_ => manual_classification::apply/);
  const parity = read("tests/rust-migration/rules/parity/compare.mts");
  assert.match(parity, /manual classification: /);
  assert.match(parity, /order:applyManual\(o,m\)/);
});

test("historical billing snapshot uses first edit metadata and native saved original", () => {
  const editor = read("src/orders/useOrderDesk.tsx");
  const save = read("crates/bando-data-access/src/business_core/rules/order_save.rs");
  const types = read("src/types.ts");
  assert.doesNotMatch(editor, /\bbillingSnapshot\(/);
  assert.match(editor, /next\.pendingNativeEdit = firstIntent/);
  const nativeEdit = read("crates/bando-data-access/src/business_core/rules/order_edit.rs");
  assert.match(nativeEdit, /set\(order,"pendingBillingSnapshot"/);
  assert.match(nativeEdit, /"prepare_order_edit" => prepare_edit\(payload\)/);
  assert.match(save, /super::reply_rules::billing\(previous,state,reason,at\)/);
  assert.match(save, /remove\("pendingBillingSnapshot"\)/);
  assert.match(save, /!flag\(ship,"legacyArchived"\)/);
  assert.match(types, /pendingBillingSnapshot\?: \{ at: string; reason: string \}/);
  assert.match(read("tests/rust-migration/rules/order-save-parity.test.mjs"),
    /frozen history append preserves pre-existing snapshots/);
});

test("shipping manager reads editable tariff and current combination from Rust", () => {
  const manager = read("src/ShippingManager.tsx");
  const hook = read("src/useNativeShippingRead.ts");
  const router = read("crates/bando-data-access/src/business_core/rules/mod.rs");
  assert.match(manager, /useNativeShippingRead\(effectiveState\)/);
  assert.match(manager, /freightRead\.combination\(c\.id\)/);
  assert.match(manager, /freightRead\.group\(g\.id\)\?\.editableRule/);
  assert.match(hook, /"rules", "shipping_read"/);
  assert.doesNotMatch(manager, /\bcombinationCurrent\(/);
  assert.doesNotMatch(manager, /\beditableShippingRule\(/);
  assert.match(router, /"shipping_read" => shipping_read::project/);
});

test("factory history reviews and correction copy are native; critical-only modal avoids stale TS status", () => {
  const notifications = read("src/FactoryNotifications.tsx");
  const history = read("src/FactoryReplyHistory.tsx");
  const correction = read("src/CorrectionPanel.tsx");
  assert.match(history, /"rules", "factory_reply_review_statuses"/);
  assert.match(history, /resolvedRows\.find\(/);
  assert.match(history, /nativeReview\?\.source === reviewSource/);
  assert.match(history, /\[state\.factoryReplies\]/);
  assert.match(notifications, /isActionRequiredNotification/);
  assert.doesNotMatch(notifications, /replyNeedsReview\(|"factory_reply_review_statuses"/);
  assert.match(correction, /"output", "render_correction_summaries"/);
  assert.doesNotMatch(correction, /\bcorrectionMessage\(/);
  assert.doesNotMatch(correction, /\bcorrectionStatus\(/);
  assert.match(correction, /correctionsView\?\.source === state/);
});

test("automatic message template validation is native before backup or SQLite patch", () => {
  const editor = read("src/AutomaticMessageTemplateManager.tsx");
  const native = read("crates/bando-data-access/src/business_core/rules/message_template_validation.rs");
  const parity = read("tests/rust-migration/rules/parity/compare.mts");
  assert.match(editor, /"rules", "validate_automatic_templates"/);
  assert.doesNotMatch(editor, /\bvalidateAutomaticMessageTemplates\(/);
  assert.ok(editor.indexOf('"validate_automatic_templates"') < editor.indexOf("window.bando.backup()"));
  assert.ok(editor.indexOf("window.bando.backup()") < editor.indexOf("window.bando.patchSettings("));
  assert.match(native, /text\.encode_utf16\(\)\.count\(\)>2000/);
  assert.match(parity, /message template validation: /);
});

test("selected catalog items in reception and correction come from Rust", () => {
  const desk = read("src/orders/useOrderDesk.tsx");
  const correction = read("src/CorrectionPanel.tsx");
  const router = read("crates/bando-data-access/src/business_core/rules/mod.rs");
  const parity = read("tests/rust-migration/rules/parity/compare.mts");
  for (const source of [desk, correction]) {
    assert.match(source, /"rules", "create_catalog_item"/);
    assert.doesNotMatch(source, /\bitemFromProduct\(/);
  }
  assert.match(desk, /quantity: currentQuantity/);
  assert.match(correction, /quantity: item\.quantity/);
  assert.match(router, /"create_catalog_item" => catalog_item::make/);
  assert.match(parity, /catalog item: /);
  assert.match(parity, /itemFromProduct\(p,c,color,quantity,vid\)/);
});

test("reception no longer runs dead TypeScript shared-color eligibility per render", () => {
  const desk = read("src/orders/useOrderDesk.tsx");
  assert.doesNotMatch(desk, /\bnormalizeColor\s*\(/);
  assert.doesNotMatch(desk, /\bselectedItems\b|\bsetSelected\b/);
  assert.match(desk, /"rules", "create_catalog_item"/);
  assert.match(desk, /"rules", "should_refresh_pricing"/);
});

test("reception demo-product eligibility is Rust-owned before matching", () => {
  const desk = read("src/orders/useOrderDesk.tsx");
  const rust = read("crates/bando-data-access/src/business_core/recognition/mod.rs");
  assert.ok(desk.includes('"recognition", "analyze_order"'));
  assert.ok(!desk.includes('products: state.products.filter('));
  assert.ok(rust.includes('let mut reception = state.clone()'));
  assert.ok(rust.includes('product.get("catalog").and_then(Value::as_str)!=Some("DEMO")'));
  assert.ok(rust.includes('variant.get("source").and_then(Value::as_str)==Some("DEMO")'));
});

test("transferred or confirmed recipient repricing is Rust-owned", () => {
  const desk=read("src/orders/useOrderDesk.tsx");
  const rust=read("crates/bando-data-access/src/business_core/rules/pricing.rs");
  assert.ok(desk.includes('"rules", "reprice_order"'));
  assert.ok(!desk.includes('for (const r of next.recipients)'));
  assert.ok(rust.includes('let frozen:Vec<String>'));
  assert.ok(rust.includes('flag(ship,"transferred")'));
  assert.ok(rust.includes('step>=3'));
});
