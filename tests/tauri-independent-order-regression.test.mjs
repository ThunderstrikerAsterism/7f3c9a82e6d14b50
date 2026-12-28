import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { tsImport } from "tsx/esm/api";

// Baseline-only tests: do not mutate company data, the working branch, or SQLite.
// The deliberate KNOWN-ISSUE reproducers record observable legacy behavior;
// strict business-rule tests identify where current logic fails.
const read = (path) => JSON.parse(readFileSync(new URL("../" + path, import.meta.url), "utf8"));
const seed = read("crates/bando-data-access/resources/state-seed.json");
const { itemFromProduct, resolvePrice, validateProduct, unassignedClient } =
  await tsImport("../src/domain.ts", import.meta.url);
const { parseSmart, parseEvidence } = await tsImport("./rust-migration/oracles/legacy-parser.ts", import.meta.url);
const { applyOfficialProductPreview } =
  await tsImport("./rust-migration/oracles/official-product-import.ts", import.meta.url);
const { resolveHistoricalProductReference } =
  await tsImport("../src/historical-product-reference.ts", import.meta.url);
const client = {
  ...unassignedClient,
  id: "synthetic-order-test-client",
  name: "가상 테스트 거래처",
  tier: "retail",
  overrides: {},
};
const bySite = (site, phrase) => {
  const products = seed.products.filter((p) => p.siteId === site);
  return phrase ? products.find((p) => p.name.includes(phrase)) : products[0];
};
const itemsFor = (raw, state = seed) =>
  parseSmart(raw, client, state).flatMap((r) => r.items);
const itemFor = (raw, state = seed) => {
  const items = itemsFor(raw, state);
  assert.ok(items.length > 0, "No parsed order item for " + raw);
  return items[0];
};

test("T01: BD 709 quantity is extracted and resolved only to a valid product", () => {
  const item = itemFor("BD 709 3개");
  assert.equal(item.quantity, 3);
  if (item.productId) {
    const product = seed.products.find((p) => p.id === item.productId);
    assert.ok(product, "Selected product must exist");
    assert.equal(item.variantId, product.variants[0].id);
    assert.match(product.name, /709/);
  } else {
    assert.ok(item.issues.length > 0, "Uncertain product must require review");
  }
});

test("T02: wheel-included wording resolves to the included independent product", () => {
  const item = itemFor("BD Z-2 바퀴 포함 2개");
  assert.equal(item.quantity, 2);
  assert.equal(item.productId, bySite("136", "바퀴 포함").id);
});

test("T03: wheel-excluded wording resolves to the excluded independent product", () => {
  const item = itemFor("BD Z-2 바퀴 미포함 2개");
  assert.equal(item.quantity, 2);
  assert.equal(item.productId, bySite("136", "바퀴 미포함").id);
});

test("T04: bare shared model does not silently pick included or excluded wheels", () => {
  const item = itemFor("BD Z-2 2개");
  assert.equal(item.quantity, 2);
  assert.equal(item.productId, null, "Unspecified wheels need independent-product confirmation");
  assert.ok(item.issues.length > 0);
});

test("T05: A-type tabletop name resolves to A-type independent product", () => {
  const item = itemFor("BD LP-WB A타입 상판 1개");
  assert.equal(item.productId, bySite("201", "A타입").id);
});

test("T06: B-type tabletop name resolves to B-type independent product", () => {
  const item = itemFor("BD LP-WB B타입 상판 1개");
  assert.equal(item.productId, bySite("356", "B타입").id);
});

test("T07: explicit color resolves within multiple BD 700S color products", () => {
  const candidate = seed.products.find((p) => p.code === "BD 700S" && p.name.includes("화이트"));
  assert.ok(candidate, "White BD 700S product should be present in current seed");
  const item = itemFor("BD 700S 화이트 1개");
  assert.equal(item.productId, candidate.id);
  assert.equal(item.variantId, candidate.variants[0].id);
});

test("T08: explicit choice of one valid product binds its sole price record", () => {
  const product = bySite("48", "타공 상판");
  const item = itemFromProduct(product, client, product.variants[0].color, 1, product.variants[0].id);
  assert.equal(item.productId, product.id);
  assert.equal(item.variantId, product.variants[0].id);
  assert.equal(item.unitPrice, product.variants[0].retail);
  assert.equal(item.name, product.name);
});

test("T09: replacing an item with another independent product updates ID and price", () => {
  const original = bySite("48", "타공 상판");
  const replacement = bySite("48", "비타공 상판");
  const before = itemFromProduct(original, client, original.variants[0].color, 4, original.variants[0].id);
  const after = itemFromProduct(replacement, client, replacement.variants[0].color,
    before.quantity, replacement.variants[0].id);
  assert.equal(after.quantity, 4);
  assert.equal(after.productId, replacement.id);
  assert.equal(after.variantId, replacement.variants[0].id);
  assert.equal(after.unitPrice, replacement.variants[0].retail);
  assert.notEqual(before.productId, after.productId);
});

test("T10: unresolved source configuration cannot be manually linked to a price record", () => {
  const product = structuredClone(bySite("48", "타공 상판"));
  product.requiresOption = true;
  assert.equal(product.variants.length, 1);
  const item = itemFromProduct(product, client, product.variants[0].color, 2);
  assert.equal(item.variantId, null);
  assert.equal(item.unitPrice, null);
  assert.ok(item.issues.some((issue) => issue.includes("상품 구성 미확정")));
  assert.equal(item.productId, product.id);
  const explicit = itemFromProduct(product, client, product.variants[0].color, 2, product.variants[0].id);
  assert.equal(explicit.variantId, null, "An explicit internal ID must not bypass source review");
  assert.equal(explicit.unitPrice, null);
});

test("T11: a product with zero or two price records is rejected by validation", () => {
  const original = bySite("48", "타공 상판");
  for (const records of [[], [original.variants[0], {...original.variants[0], id:"extra-price"}]]) {
    const product = {...structuredClone(original), variants: records};
    assert.throws(() => validateProduct(product, []));
  }
});

test("T12: special dealer price uses the sole price-record identifier", () => {
  const product = bySite("48", "타공 상판");
  const vid = product.variants[0].id;
  const special = {...client, tier: "special", overrides: {[vid]: 43210}};
  assert.equal(resolvePrice(product, vid, special), 43210);
  const item = itemFromProduct(product, special, product.variants[0].color, 1, vid);
  assert.equal(item.unitPrice, 43210);
});

test("T13: automatic parse honors the same unresolved-product guard as manual entry", () => {
  const product = structuredClone(bySite("48", "타공 상판"));
  product.id = "synthetic-unique-product";
  product.code = "BD 987XY";
  product.name = "BD 987XY / 블랙 / 바퀴 포함";
  product.variants[0].id = "synthetic-unique-price";
  product.variants[0].color = "Black";
  product.defaultColor = "Black";
  product.requiresOption = true;
  product.saleUnit = true;
  product.familyKey = "synthetic-unique-family";
  const state = {...structuredClone(seed), products: [product], aliases: []};
  const manual = itemFromProduct(product, client, product.variants[0].color, 1);
  const automatically = itemsFor("BD 987XY 1개", state)[0];
  assert.ok(automatically, "Synthetic order should produce an item for comparison");
  assert.equal(manual.variantId, null);
  assert.equal(automatically.variantId, null, "Parser must not bypass unresolved configuration");
  assert.equal(automatically.unitPrice, null);
  assert.ok(automatically.issues.length > 0);
  assert.ok(automatically.issues.some((issue) => issue.includes("미확정") || issue.includes("다시 선택")));
});

test("T14: ambiguous official-page options are refused before write", () => {
  const product = structuredClone(bySite("48", "타공 상판"));
  product.requiresOption = true;
  const preview = {
    product, canApply: true, optionEvidence: [{group: "구성",kind: "SELECT",values: [{label:"포함"}]}],
    revision: seed.revision ?? 0, sourceUrl: "https://www.bandostand.com/product/test/48/",
    existingId: null,
  };
  assert.throws(() => applyOfficialProductPreview(seed, preview), /옵션|모델/);
});

test("T15: historical source IDs map without modifying a confirmed order", () => {
  const productId = "bando-site-351";
  const priceRecordId = "bando-351-P00000NN000B";
  const order = {id: "synthetic-locked-order", recipients: [{
    id: "recipient", items: [{
      id: "item", productId, variantId: priceRecordId,
      name: "과거 확정 당시 상품명", quantity: 2, unitPrice: 123456,
    }],
  }]};
  const before = JSON.stringify(order);
  const resolved = resolveHistoricalProductReference(seed, productId, priceRecordId);
  assert.equal(resolved.via, "HISTORICAL");
  assert.equal(resolved.product.variants[0].id, priceRecordId);
  assert.equal(JSON.stringify(order), before);
});

test("T22: Cart-10 is recognized by its registered name, not Cafe24 code", () => {
  const item = itemFor("보면대카트 Cart-10 2개");
  assert.equal(item.productId, bySite("83").id);
  assert.equal(item.quantity, 2);
});
test("T23: Cart-20 remains a distinct registered product", () => {
  assert.equal(itemFor("보면대카트 Cart-20 1개").productId, bySite("84").id);
});
test("T24: bare cart name never randomly chooses a model", () => {
  const item = itemFor("보면대카트 2개");
  assert.equal(item.productId, null);
});
test("T25: an unverified 709 민판 never silently selects the perforated 709", () => {
  const item = itemFor("BD 709 민판 1개");
  const found = seed.products.find(p=>p.id===item.productId);
  assert.ok(!found || !/타공 상판/.test(found.name) || /비타공|무타공/.test(found.name));
});


test("T26: 민판 709 resolves to the separately registered 709-1 unperforated stand", () => {
  const candidate = bySite("48", "709-1 / 블랙");
  assert.ok(candidate);
  for (const raw of ["BD 709 민판 1개", "반도 709 민판 한개",
    "BD 709 무타공 1개", "BD 709 비타공 상판 1개"]) {
    const item = itemFor(raw);
    assert.equal(item.productId, candidate.id, raw);
    assert.equal(item.quantity, 1, raw);
  }
});
test("T27: -1 is NOT a perforation flag on non-score GT, SS and Desk stands", async () => {
  const {scoreStandTop} = await tsImport("../src/product-name-match.ts", import.meta.url);
  const score = seed.products.filter(p=>p.category.startsWith("보면대"));
  const controls = seed.products.filter(p=>/^(?:BD )?(?:GT-1|SS-1|Desk TS-1)\b/i.test(p.name));
  assert.ok(controls.length > 0);
  assert.ok(score.some(p=>p.name.startsWith("BD 709-1")));
  for (const p of controls) {
    assert.ok(!p.category.startsWith("보면대"));
    assert.equal(scoreStandTop(p), null);
  }
  assert.equal(scoreStandTop(score.find(p=>p.name.startsWith("BD 709-1 /"))),"UNPERFORATED");
  assert.equal(scoreStandTop(score.find(p=>p.name.startsWith("BD 709 /"))),"PERFORATED");
});
test("T28: common hyphen/space variants and text-only model names resolve", () => {
  const samples = [
    ["BD-950 *2개", "BD 950"],
    ["반도스탠드 BD Boss101 수량 : 2개", "Boss101"],
    ["모델명 : BD-LP-WA A타입 수량 : 1ea", "BD LP-WA / A타입"],
    ["BD CONDUCTOR (1ea)", "BD Conductor"],
  ];
  for (const [raw, expected] of samples) {
    const item = itemFor(raw);
    assert.ok(item.productId, raw);
    assert.ok(seed.products.find(p=>p.id===item.productId)?.name.startsWith(expected), raw);
  }
});

test("T29: Bando brand prefix inside a product line must not create a recipient", () => {
  const raw = [
    "박가상", "010-2345-6789",
    "전라남도 순천시 팔마1길 25 (연향동, 가상아파트) 101동 1003호",
    "반도 뮤직트레이 그레이 1개",
    "메모 문 앞에 놓아주세요",
  ].join("\n");
  const rows = parseEvidence(raw, client, seed).recipients;
  assert.equal(rows.length, 1);
  assert.equal(rows[0].name, "박가상");
  assert.ok(!rows.some(row=>row.name==="반도"));
});
