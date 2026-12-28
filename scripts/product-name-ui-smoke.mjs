import { installNativeBusinessFixture } from "./native-business-fixture.mjs";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { readFileSync } from "node:fs";
import { setTimeout as pause } from "node:timers/promises";
import { chromium } from "playwright";

// A freshly migrated SQLite state is represented by the curated 360-product
// snapshot. SQLite migration itself is independently exercised in Rust tests.
const state = JSON.parse(readFileSync(
  new URL("../crates/bando-data-access/resources/state-seed.json", import.meta.url), "utf8"));
state.settings.factoryReplyDirectory = "";
const sourceName = state.products.find(p => p.siteId === "246")?.originalName;
assert.equal(sourceName,
  "반도스탠드 BD Desk JS-3 Black 검정 (자바라 길이 43cm)");
const server = spawn(process.execPath,
  ["node_modules/vite/bin/vite.js", "--host", "127.0.0.1"],
  { cwd: new URL("../", import.meta.url), stdio:["ignore","pipe","pipe"] });
let output = "";
server.stdout.on("data", c => output += c.toString());
server.stderr.on("data", c => output += c.toString());
let browser;
try {
  let ready = false;
  for (let n = 0; n < 80; n++) {
    if (server.exitCode !== null) throw Error("Vite exited: " + output);
    try {
      if ((await fetch("http://127.0.0.1:5173/",
        {signal: AbortSignal.timeout(1200)})).ok) {
        ready = true; break;
      }
    } catch {}
    await pause(500);
  }
  assert.ok(ready, "Vite did not start: " + output);
  browser = await chromium.launch({ headless:true });
  const page = await browser.newPage({viewport:{width:1640,height:1040}});
  page.setDefaultTimeout(14000);
  const errors = [];
  page.on("pageerror", e => errors.push(e.message));
  await installNativeBusinessFixture(page);
  await page.addInitScript(({state}) => {
    window.__ciCalls = [];
    window.__TAURI_INTERNALS__ = { invoke: async (command, args) => {
      window.__ciCalls.push(command);
      switch(command) {
        case "workspace_mode": return false;
        case "startup_status": return {
          phase:"READY", error:null, attempts:1,
          databaseMs:10, readyMs:20, isTest:false,
        };
        case "startup_metrics": return {
          windowShownMs:null, databaseMs:10, dataMs:null, readyMs:20,
        };
        case "state_load": return structuredClone(state);
        case "business_core_call": {
          // A real management product list now comes from Rust catalog_clients.
          // The isolated browser smoke must emulate that native read instead of
          // silently showing zero products because the old mock rejects IPC.
          const {domain,operation,payload}=args??{};
          if(domain==="rules" && operation==="list_order_history")
            return []; // Empty, read-only fixture: no orders have been confirmed.
          if(domain==="output" && operation==="prepare_settlement") {
            // Native output returns a report even for a day without orders;
            // omitting this IPC previously left the table perpetually loading.
            const {state:input,date}=payload;
            const zero={date,revision:input.revision??0,
              orderRows:[],paymentRows:[],warnings:[],
              billedKnown:0,billedUnknown:0,productKnown:0,shippingKnown:0,
              vatKnown:0,paidCash:0,allocatedCash:0,unallocatedCash:0,
              postpaidKnown:0,outstandingKnown:0,outstandingUnknown:0,
              actualFreightKnown:0,freightUnknown:0,approvedPaymentKnown:0};
            return zero;
          }
          if(domain!=="catalog_clients" || operation!=="management_products")
            return window.__nativeBusinessFixture(args);
          const {state:input,category="",brand="",query="",missing=false}=payload;
          const needle=String(query).trim().toLocaleLowerCase();
          return (input.products??[]).filter(p=>
            !p.deletedAt && p.active!==false && !p.supersededBy &&
            Array.isArray(p.variants) && p.variants.length>0 &&
            (!category || p.category===category || p.categoryId===category) &&
            (!brand || p.brandId===brand) &&
            (!needle || [p.name,p.subtitle,p.code,p.modelKey].some(value=>
              String(value??"").toLocaleLowerCase().includes(needle))) &&
            (!missing || p.variants.some(v=>
              v.wholesale==null || v.semi==null || v.retail==null))
          ).map(p=>p.id);
        }
        case "dock_status_native": return {
          active:false, mode:"ORIGINAL", ratio:0.8,
        };
        case "dock_windows_native": return [];
        case "dock_region_native": return undefined;
        case "receipt_archive": return [];
        case "state_save": throw Error("Read-only UI test forbids native changes");
        default: throw Error("Unexpected native command: " + command);
      }
    }};
  }, {state});

  await page.goto("http://127.0.0.1:5173/");
  await page.getByRole("navigation",{name:"업무 메뉴"})
    .getByRole("button",{name:"상품 관리"}).click();
  await page.getByRole("textbox",{name:"상품 검색"}).fill("Desk JS-3");
  const table = page.locator("section.product-prices table");
  const rows = table.locator("tbody tr");
  await rows.filter({hasText:"BD Desk JS-3 / 블랙 / 자바라 길이 43cm"})
    .first().waitFor();
  await rows.filter({hasText:"BD Desk JS-3 / 실버 / 자바라 길이 43cm"})
    .first().waitFor();
  const content = await table.innerText();
  assert.ok(!content.includes("반도스탠드 BD Desk JS-3"));
  assert.ok(content.includes("BD Desk JS-3 / 블랙 / 자바라 길이 43cm"));
  assert.ok(content.includes("BD Desk JS-3 / 실버 / 자바라 길이 43cm"));
  await page.getByRole("textbox",{name:"상품 검색"}).fill("Desk TS-");
  for(const [model,length] of [["1","15"],["2","22"],["3","32"]]) {
    await rows.filter({hasText:`BD Desk TS-${model} / 실버 / Bar 길이 ${length}cm`})
      .first().waitFor();
  }
  let tableText = await table.innerText();
  assert.ok(!tableText.includes("미니형 마이크 스탠드"));
  assert.ok(!tableText.includes("색상 확인 필요"));
  console.log("PASS UI: TS lengths appear in products and no invented color prompt");

  for (const [query,expected] of [
    ["Desk IS-1","BD Desk IS-1 / 블랙 / Bar 길이 10cm"],
    ["Desk IS-3","BD Desk IS-3 / 블랙 / Bar 길이 26cm"],
    ["Desk JS-2","BD Desk JS-2 / 블랙 / 자바라 길이 35cm"],
    ["Desk-BTS","BD Desk-BTS / 블랙 / 높이 27cm"],
    ["FloorJS-2BK","BD FloorJS-2BK / 블랙 / 자바라 길이 35cm"],
    ["FloorJS-3BK","BD FloorJS-3BK / 블랙 / 자바라 길이 43cm"],
    ["FloorJS-4BK","BD FloorJS-4BK / 블랙 / 자바라 길이 60cm"],
    ["Floor TS-1","BD Floor TS-1 / 실버 / 높이 17cm"],
    ["Floor-BTS","BD Floor-BTS / 블랙 / 높이 27cm"],
  ]) {
    await page.getByRole("textbox",{name:"상품 검색"}).fill(query);
    await rows.filter({hasText:expected}).first().waitFor();
  }
  console.log("PASS UI: DESK/FLOOR reference models render normalized color and measured dimensions");

  await page.getByRole("textbox",{name:"상품 검색"}).fill("뮤직");
  await rows.filter({hasText:"뮤직 트레이 / 다크 그린"}).first().waitFor();
  await rows.filter({hasText:"뮤직 트레이 / 와인"}).first().waitFor();
  await rows.filter({hasText:"뮤직 트레이 / 그레이"}).first().waitFor();
  tableText = await table.innerText();
  assert.ok(!tableText.includes("뮤직트레이 / 다크그린"));
  assert.ok(!tableText.includes("뮤직트레이 / 와인"));
  assert.ok(!tableText.includes("다크그린, 와인, 그레이 옵션"));
  assert.ok(!tableText.includes("색상 확인 필요"));
  console.log("PASS UI: three separate music-tray colors and no duplicate dark-green/wine listings");

  await page.getByRole("textbox",{name:"상품 검색"}).fill("LED");
  const ledTitles=[
    ["BD LED-2S / Mighty Bright Light","31,000"],
    ["BD LED-3 / Mighty Bright Light","31,000"],
    ["BD LED-2W / Mighty Bright Wonderflex / 보면대등","38,000"],
    ["BD LED-3N / Mighty Bright Nuflex / 보면대등","45,000"],
  ];
  for (const [name,price] of ledTitles) {
    const row=rows.filter({hasText:name}).first();
    await row.waitFor();
    const label=await row.locator(".product-title-line b").innerText();
    assert.equal(label.trim(),name);
    assert.equal(await row.locator('input[data-price-cell]').last().inputValue(),price,name);
    assert.ok(!(await row.innerText()).includes("색상 확인 필요"),name);
  }
  const ledText=await table.innerText();
  assert.ok(!ledText.includes("Mighty Bright LED-2W Wonderflex"));
  assert.ok(!ledText.includes("Mighty Bright LED-3N Nuflex"));
  assert.ok(!ledText.includes("BD LED-2s"));
  console.log("PASS UI: four BD LED model-first names, correct retail price and no invented colors");

  // Computed styles are audited across every management screen in the browser.
  const navigation=page.getByRole("navigation",{name:"업무 메뉴"});
  // Compare each control and table to the page's full-width heading, not just
  // to each other. Otherwise uniformly shrunken content would still pass.
  const visualPages=[
    ["상품 관리",".product-prices > .management-search-toolbar",".product-prices table.management-data-table thead th",".product-prices"],
    ["주문 내역",".order-history-list > .management-search-toolbar",".order-history-list table.management-data-table thead th",".order-history-list"],
    ["엑셀 관리",".excel-list-panel > .management-search-toolbar",".excel-table-scroll table.management-data-table thead th",".excel-table-scroll"],
    ["일일 결산",".daily-settlement > .management-search-toolbar",".daily-settlement table.management-data-table thead th",".daily-settlement > section.card"],
    ["운임 관리",".shipping-product-list > .shipping-tools.management-search-toolbar",".shipping-product-list table.management-data-table thead th",".shipping-product-list"],
    ["거래처 관리",".client-list-panel > .management-search-toolbar",".client-list-workspace table.client-table thead th",".client-list-workspace > section.card"],
  ];
  for(const [menu, toolbarSelector, headingSelector, tableContainerSelector] of visualPages) {
    await navigation.getByRole("button",{name:menu}).click();
    await page.locator(toolbarSelector).first().waitFor();
    await page.locator(headingSelector).first().waitFor();
    await page.locator(tableContainerSelector).first().waitFor();
    const visual=await page.evaluate(({toolbarSelector,headingSelector,tableContainerSelector})=>{
      const toolbar=document.querySelector(toolbarSelector);
      const heading=document.querySelector(headingSelector);
      const control=toolbar.querySelector('input:not([type="checkbox"]), select');
      const bounds=(element)=>{
        const rect=element.getBoundingClientRect();
        return {left:rect.left,right:rect.right,width:rect.width};
      };
      return {
        toolbar:getComputedStyle(toolbar).backgroundColor,
        heading:getComputedStyle(heading).backgroundColor,
        control:control ? getComputedStyle(control).backgroundColor : null,
        edges:{
          title:bounds(document.querySelector(".management-container .page-heading")),
          search:bounds(toolbar),
          table:bounds(document.querySelector(tableContainerSelector)),
        },
      };
    },{toolbarSelector,headingSelector,tableContainerSelector});
    assert.equal(visual.toolbar,"rgb(32, 32, 32)",menu+" toolbar");
    assert.equal(visual.heading,"rgb(36, 36, 36)",menu+" table heading");
    assert.equal(visual.control,"rgb(41, 41, 41)",menu+" input");
    for(const target of ["search","table"]) {
      for(const edge of ["left","right"]) {
        assert.ok(Math.abs(visual.edges.title[edge]-visual.edges[target][edge])<=2,
          menu+" "+target+" must fill the page, "+edge+": "+JSON.stringify(visual.edges));
      }
    }
  }
  console.log("PASS UI: six management screens share colors and align search/table to full page heading width");

  await page.getByRole("navigation",{name:"거래처 관리 메뉴"})
    .getByRole("button",{name:"자동 메시지 편집"}).click();
  const templateEditor=page.getByRole("textbox",{name:"선택한 자동 메시지 편집"});
  await templateEditor.waitFor();
  assert.equal(await templateEditor.inputValue(),"{색상}으로 보내드릴게요.");
  await templateEditor.fill("지정하신 {색상}으로 보내드릴게요.");
  await page.getByText("지정하신 블랙으로 보내드릴게요.").waitFor();
  await page.getByRole("button",{name:"기본 문구 복원"}).click();
  assert.equal(await templateEditor.inputValue(),"{색상}으로 보내드릴게요.");
  console.log("PASS UI: client-management message editor tab previews and restores color notice without native writes");

  assert.deepEqual(errors, []);
  assert.ok(!await page.evaluate(() => window.__ciCalls.includes("state_save")));
  console.log("PASS UI: product manager shows curated names and preserves read-only state");
} finally {
  if (browser) await browser.close();
  server.kill("SIGTERM");
}
