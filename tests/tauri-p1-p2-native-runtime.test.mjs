import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
const read = p => readFileSync(new URL("../" + p, import.meta.url), "utf8");

test("factory history alone uses native review and conflict projection", () => {
  const history = read("src/FactoryReplyHistory.tsx");
  const notices = read("src/FactoryNotifications.tsx");
  const app = read("src/App.tsx");
  // Global alerts are critical-only. The factory reply history is the sole
  // approval surface and preserves the Rust read snapshot identity.
  assert.match(app, /priority: "critical"/);
  assert.doesNotMatch(app, /"rules", "factory_reply_review_statuses"|replyNeedsReview\(/);
  const native = read("src/native-factory-conflict-review.ts");
  const rules = read("crates/bando-data-access/src/business_core/rules/factory_reply.rs");
  assert.match(history,/"rules", "factory_reply_review_statuses"/);
  assert.match(history,/nativeReview\?\.source === reviewSource/);
  assert.match(history,/nativeFactoryConflictConfirmation\(state, id, row\)/);
  assert.match(history,/approveFactoryConflict\(id, row, state\.revision \?\? 0\)/);
  assert.match(notices,/isActionRequiredNotification/);
  assert.doesNotMatch(notices,/factory_reply_review_statuses|nativeFactoryConflictConfirmation/);
  assert.match(native,/"rules", "factory_conflict_confirmation"/);
  assert.match(rules,/fn resolved_row\(state:&Value,record:&Value,row:&Value\)/);
  assert.doesNotMatch(history,/replyNeedsReview\(/);
  assert.doesNotMatch(history,/factoryConflictConfirmation\(/);
  assert.match(history,/statuses\?\.\[r.id\]\?\.needsReview === false \? "반영 완료" : "확인 중"/);
});

test("product-freight display and reset do not compute current rule in TS", () => {
  const panel = read("src/ProductFreightPanel.tsx");
  const shipping = read("crates/bando-data-access/src/business_core/rules/shipping.rs");
  assert.match(panel,/action: "product_freight_view", state/);
  assert.match(panel,/action: "default_product_rule"/);
  assert.match(panel,/action: "reset_product_freight_rule", state/);
  assert.doesNotMatch(panel,/effectiveShippingRule\(/);
  assert.doesNotMatch(panel,/editableShippingRule\(/);
  assert.doesNotMatch(panel,/emptyProductRule\(/);
  assert.match(shipping,/"product_freight_view" =>/);
  assert.match(shipping,/"reset_product_freight_rule" =>/);
  assert.match(shipping,/group_reset_keeps_historical_rate_and_unrelated_orders/);
});

test("catalog item construction in item editor and retail intake is native owned", () => {
  const editor = read("src/OrderItemEditor.tsx");
  const retail = read("src/orders/RetailOrderDialog.tsx");
  assert.match(editor,/"rules", "create_catalog_item"/);
  assert.match(retail,/"rules", "apply_retail_action"/);
  assert.match(retail,/action: "create_retail_item"/);
  // Retail item construction now *also* obtains the company-client pricing
  // identity from Rust, instead of constructing it in React and sending it
  // to the ordinary catalog action.
  assert.doesNotMatch(retail,/companyClient\(/);
  const nativeRetail = read("crates/bando-data-access/src/business_core/rules/retail_operations.rs");
  assert.match(nativeRetail,/"create_retail_item"=>/);
  assert.match(nativeRetail,/super::reconciliation::company_client\(req\(payload,"state"\)\?\)/);
  assert.match(nativeRetail,/super::catalog_item::make\(&input\)/);
  for (const source of [editor,retail])
    assert.doesNotMatch(source,/itemFromProduct\(/);
  const catalog = read("crates/bando-data-access/src/business_core/rules/catalog_item.rs");
  assert.match(catalog,/pub\(super\) fn make\(payload:&Value\)/);
});

test("product-specific message notices are validated by Rust before settings patch and backup", () => {
  const manager = read("src/ProvisionalProductNoticeManager.tsx");
  const core = read("crates/bando-data-access/src/business_core/rules/message_template_validation.rs");
  const parity = read("tests/rust-migration/rules/parity/compare.mts");
  assert.match(manager,/"rules", "validate_provisional_product_notices"/);
  assert.doesNotMatch(manager,/validateProvisionalProductNotices\(/);
  assert.ok(manager.indexOf('"validate_provisional_product_notices"') <
    manager.indexOf("await window.bando.backup()"));
  assert.match(core,/pub\(super\) fn validate_provisional/);
  assert.match(parity,/provisional notice validation: /);
});
