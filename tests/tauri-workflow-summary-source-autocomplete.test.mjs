import assert from "node:assert/strict";
import test from "node:test";
import { readFileSync } from "node:fs";
const read = (path) => readFileSync(new URL("../" + path, import.meta.url), "utf8");

test("Rust workflow summary VAT labels", () => {
  const rust = read("crates/bando-data-access/src/business_core/rules/workflow_preview.rs");
  for (const label of ["부가세 포함", "부가세 별도", "부가세 일부 포함"]) assert.ok(rust.includes(label));
  const messages = read("crates/bando-data-access/src/business_core/output/messages.rs");
  for (const source of [rust, messages]) {
    assert.ok(source.includes("부가세 일부 포함"));
    assert.ok(!source.includes("부가세 포함/별도"));
  }
  for (const parser of ["crates/bando-data-access/src/business_core/rules/workflow_issues.rs", "egui-app/src/one_touch.rs"]) {
    const source = read(parser);
    for (const label of ["부가세 포함/별도", "부가세 일부 포함"]) assert.ok(source.includes(label));
  }
});
